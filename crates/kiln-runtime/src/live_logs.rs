//! Private owner-only previews of original capture rows, never report evidence.
//! No filesystem reads, policy calls, or subscriber callbacks occur here.
use crate::{Result, artifacts::VerifiedBundle, new_id};
use kiln_protocol::workspace::{ErrorCode, Id, Retention, U64, WorkspaceError, artifacts::GameKey};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};

const MAX_OBSERVERS: usize = 32;
// Reserve half of the subscription budget for encoded transport frames.
const MAX_MESSAGES: usize = 512;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const CONTROL_BYTES: usize = 512;

#[derive(Debug, Clone)]
pub struct LiveAttemptSnapshot {
    pub key: GameKey,
    pub attempt_id: Id,
    pub retention: Retention,
    /// Rows before these offsets are not replayed by this provisional stream.
    /// Obtain complete committed history using logs.page after adoption.
    pub next_decision: U64,
    pub next_event: U64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRowKind {
    Decision,
    Event,
}

#[derive(Debug, Clone)]
pub enum LiveAttemptEnd {
    /// The exact original attempt is now in the registry's committed ledger.
    Committed { bundle_hash: String },
    /// A classified failure bundle was adopted, outside statistical results.
    Failed { bundle_hash: String },
    /// Publication found an already saved identical original instead.
    Superseded { saved_attempt: Id },
    /// Cancel, execution/storage error, or unwinding before adoption.
    Abandoned,
}

#[derive(Debug, Clone)]
pub enum LiveLogUpdate {
    Began(LiveAttemptSnapshot),
    /// Exact canonical JSONL bytes accepted by the original capture writer.
    /// Always provisional (committed:false); payloads contain hidden data.
    Row {
        attempt_id: Id,
        kind: LiveRowKind,
        line: Arc<[u8]>,
    },
    Ended {
        attempt_id: Id,
        end: LiveAttemptEnd,
    },
}
impl LiveLogUpdate {
    fn bytes(&self) -> usize {
        CONTROL_BYTES
            + match self {
                Self::Row { line, .. } => line.len(),
                _ => 0,
            }
    }
}

#[derive(Debug)]
struct Queue {
    sender: SyncSender<LiveLogUpdate>,
    bytes: AtomicUsize,
    expired: AtomicBool,
}
impl Queue {
    fn send(&self, update: LiveLogUpdate) {
        if self.expired.load(Ordering::Acquire) {
            return;
        }
        let bytes = update.bytes();
        if self
            .bytes
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= MAX_BYTES)
            })
            .is_err()
        {
            self.expired.store(true, Ordering::Release);
            return;
        }
        if self.sender.try_send(update).is_err() {
            self.bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.expired.store(true, Ordering::Release);
        }
    }
}

#[derive(Debug)]
struct Observer {
    key: GameKey,
    queue: Arc<Queue>,
}
#[derive(Debug, Default)]
struct State {
    closed: bool,
    active: BTreeMap<GameKey, Active>,
    observers: BTreeMap<Id, Observer>,
}
#[derive(Debug)]
struct Active {
    snapshot: LiveAttemptSnapshot,
    selected: Arc<AtomicBool>,
}
#[derive(Debug, Default, Clone)]
pub struct LiveLogs(Arc<Mutex<State>>);
impl LiveLogs {
    fn state(&self) -> MutexGuard<'_, State> {
        // No user code runs under this lock. Preserve cleanup during unwinding.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Owner analysis only. This is not a seat-safe or resumable transport.
    /// Registration and the initial snapshot share the producer lock, so the
    /// snapshot offsets and subsequent rows have no registration gap.
    pub fn subscribe(&self, key: GameKey) -> Result<LiveLogSubscription> {
        let mut state = self.state();
        if state.closed {
            return Err(
                WorkspaceError::new(ErrorCode::CursorExpired, "live log owner has closed").into(),
            );
        }
        state
            .observers
            .retain(|_, o| !o.queue.expired.load(Ordering::Acquire));
        for active in state.active.values() {
            active.selected.store(
                Self::selected(&state, &active.snapshot.key),
                Ordering::Release,
            );
        }
        if state.observers.len() >= MAX_OBSERVERS {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "live log observer limit reached",
            )
            .into());
        }
        let (sender, receiver) = mpsc::sync_channel(MAX_MESSAGES);
        let queue = Arc::new(Queue {
            sender,
            bytes: AtomicUsize::new(0),
            expired: AtomicBool::new(false),
        });
        let snapshot = state.active.get(&key).map(|active| {
            active.selected.store(true, Ordering::Release);
            active.snapshot.clone()
        });
        let id = new_id();
        state.observers.insert(
            id,
            Observer {
                key,
                queue: queue.clone(),
            },
        );
        Ok(LiveLogSubscription {
            hub: self.clone(),
            id,
            queue,
            receiver,
            snapshot,
        })
    }

    pub(crate) fn begin(
        &self,
        key: GameKey,
        attempt_id: Id,
        retention: Retention,
    ) -> Result<LiveAttempt> {
        let mut state = self.state();
        if state.closed {
            return Err(
                WorkspaceError::new(ErrorCode::CursorExpired, "live log owner has closed").into(),
            );
        }
        if state.active.contains_key(&key) {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "game already has an active capture",
            )
            .into());
        }
        let snapshot = LiveAttemptSnapshot {
            key: key.clone(),
            attempt_id,
            retention,
            next_decision: U64(0),
            next_event: U64(0),
        };
        Self::notify(&state, &key, &LiveLogUpdate::Began(snapshot.clone()));
        let selected = Arc::new(AtomicBool::new(Self::selected(&state, &key)));
        state.active.insert(
            key.clone(),
            Active {
                snapshot,
                selected: selected.clone(),
            },
        );
        Ok(LiveAttempt(Arc::new(Attempt {
            hub: self.clone(),
            key,
            id: attempt_id,
            ended: AtomicBool::new(false),
            selected,
        })))
    }

    fn notify(state: &State, key: &GameKey, update: &LiveLogUpdate) {
        for observer in state.observers.values().filter(|o| &o.key == key) {
            observer.queue.send(update.clone());
        }
    }

    fn selected(state: &State, key: &GameKey) -> bool {
        state
            .observers
            .values()
            .any(|o| &o.key == key && !o.queue.expired.load(Ordering::Acquire))
    }

    fn remove(&self, id: Id) {
        let mut state = self.state();
        if let Some(observer) = state.observers.remove(&id)
            && let Some(active) = state.active.get(&observer.key)
        {
            active
                .selected
                .store(Self::selected(&state, &observer.key), Ordering::Release);
        }
    }

    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        for observer in state.observers.values() {
            observer.queue.expired.store(true, Ordering::Release);
        }
        state.observers.clear();
        for active in state.active.values() {
            active.selected.store(false, Ordering::Release);
        }
        state.active.clear();
    }
}

/// Overflow invalidates the entire provisional view. Discard its rows and
/// subscribe again; simulation and authoritative evidence are unaffected.
#[derive(Debug)]
pub struct LiveLogSubscription {
    hub: LiveLogs,
    id: Id,
    queue: Arc<Queue>,
    receiver: Receiver<LiveLogUpdate>,
    pub snapshot: Option<LiveAttemptSnapshot>,
}
impl LiveLogSubscription {
    pub fn try_recv(&self) -> Result<Option<LiveLogUpdate>> {
        if self.queue.expired.load(Ordering::Acquire) {
            self.hub.remove(self.id);
            return Err(WorkspaceError::new(
                ErrorCode::CursorExpired,
                "live log observer expired or owner closed; discard provisional rows and subscribe again",
            )
            .into());
        }
        match self.receiver.try_recv() {
            Ok(update) => {
                self.queue.bytes.fetch_sub(update.bytes(), Ordering::AcqRel);
                Ok(Some(update))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(WorkspaceError::new(
                ErrorCode::CursorExpired,
                "live log observer disconnected",
            )
            .into()),
        }
    }
}
impl Drop for LiveLogSubscription {
    fn drop(&mut self) {
        self.hub.remove(self.id);
    }
}

#[derive(Debug)]
struct Attempt {
    hub: LiveLogs,
    key: GameKey,
    id: Id,
    ended: AtomicBool,
    selected: Arc<AtomicBool>,
}
impl Attempt {
    fn end(&self, end: LiveAttemptEnd) {
        let mut state = self.hub.state();
        if self.ended.swap(true, Ordering::AcqRel) {
            return;
        }
        state.active.remove(&self.key);
        self.selected.store(false, Ordering::Release);
        LiveLogs::notify(
            &state,
            &self.key,
            &LiveLogUpdate::Ended {
                attempt_id: self.id,
                end,
            },
        );
    }
}
impl Drop for Attempt {
    fn drop(&mut self) {
        self.end(LiveAttemptEnd::Abandoned);
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LiveAttempt(Arc<Attempt>);
impl LiveAttempt {
    pub(crate) fn selected(&self) -> Arc<AtomicBool> {
        self.0.selected.clone()
    }
    pub(crate) fn row(&self, kind: LiveRowKind, line: &[u8]) {
        let mut state = self.0.hub.state();
        let Some(active) = state.active.get_mut(&self.0.key) else {
            return;
        };
        let count = match kind {
            LiveRowKind::Decision => &mut active.snapshot.next_decision.0,
            LiveRowKind::Event => &mut active.snapshot.next_event.0,
        };
        *count += 1; // Original capture checked this increment before calling us.
        if state
            .observers
            .values()
            .any(|o| o.key == self.0.key && !o.queue.expired.load(Ordering::Acquire))
        {
            LiveLogs::notify(
                &state,
                &self.0.key,
                &LiveLogUpdate::Row {
                    attempt_id: self.0.id,
                    kind,
                    line: Arc::from(line),
                },
            );
        }
        self.0
            .selected
            .store(LiveLogs::selected(&state, &self.0.key), Ordering::Release);
    }

    /// Call only after registry adoption. Drop before this point abandons the
    /// preview even when an orphan bundle may later be recovered from disk.
    pub(crate) fn adopted(&self, bundle: &VerifiedBundle) {
        let end = if bundle.manifest().attempt_id != self.0.id {
            LiveAttemptEnd::Superseded {
                saved_attempt: bundle.manifest().attempt_id,
            }
        } else if bundle.manifest().failure.is_some() {
            LiveAttemptEnd::Failed {
                bundle_hash: bundle.commit_hash().into(),
            }
        } else {
            LiveAttemptEnd::Committed {
                bundle_hash: bundle.commit_hash().into(),
            }
        };
        self.0.end(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> GameKey {
        GameKey {
            run_id: new_id(),
            config_id: new_id(),
            game_index: U64(0),
        }
    }
    fn code(error: crate::Error) -> ErrorCode {
        match error {
            crate::Error::Command(error) => error.code,
            other => panic!("unexpected: {other}"),
        }
    }

    #[test]
    fn registration_snapshots_offsets_and_cloned_attempt_ends_exactly_once() {
        let hub = LiveLogs::default();
        let game = key();
        let attempt_id = new_id();
        let attempt = hub
            .begin(game.clone(), attempt_id, Retention::Detailed)
            .expect("begin");
        attempt.row(LiveRowKind::Decision, b"old decision\n");
        attempt.row(LiveRowKind::Event, b"old event\n");
        let first = hub.subscribe(game.clone()).expect("first");
        let second = hub.subscribe(game).expect("second");
        let unrelated = hub.subscribe(key()).expect("other game");
        let snapshot = first.snapshot.as_ref().expect("active snapshot");
        assert_eq!(snapshot.attempt_id, attempt_id);
        assert_eq!((snapshot.next_decision.0, snapshot.next_event.0), (1, 1));
        assert!(first.try_recv().expect("no past rows").is_none());
        attempt.row(LiveRowKind::Event, "策略 original\n".as_bytes());
        for subscription in [&first, &second] {
            let Some(LiveLogUpdate::Row {
                attempt_id: id,
                kind,
                line,
            }) = subscription.try_recv().expect("next row")
            else {
                panic!("row kind")
            };
            assert_eq!(id, attempt_id);
            assert_eq!(kind, LiveRowKind::Event);
            assert_eq!(&*line, "策略 original\n".as_bytes());
        }
        assert!(unrelated.try_recv().expect("unrelated").is_none());
        let clone = attempt.clone();
        drop(attempt);
        assert!(first.try_recv().expect("clone still active").is_none());
        drop(clone);
        for subscription in [&first, &second] {
            assert!(
                matches!(subscription.try_recv().expect("abandon"), Some(LiveLogUpdate::Ended { attempt_id:id, end:LiveAttemptEnd::Abandoned }) if id==attempt_id)
            );
            assert!(subscription.try_recv().expect("one end only").is_none());
        }
    }

    #[test]
    fn slow_live_reader_expires_without_advancing_another_reader() {
        let hub = LiveLogs::default();
        let game = key();
        let attempt = hub
            .begin(game.clone(), new_id(), Retention::Detailed)
            .expect("begin");
        let slow = hub.subscribe(game.clone()).expect("slow");
        let fast = hub.subscribe(game.clone()).expect("fast");
        let selected = attempt.selected();
        assert!(selected.load(Ordering::Acquire));
        for _ in 0..MAX_MESSAGES + 10 {
            attempt.row(LiveRowKind::Decision, b"{}\n");
            assert!(matches!(
                fast.try_recv().expect("fast row"),
                Some(LiveLogUpdate::Row { .. })
            ));
        }
        assert_eq!(
            code(slow.try_recv().expect_err("overflow requires resnapshot")),
            ErrorCode::CursorExpired
        );
        assert!(slow.queue.bytes.load(Ordering::Acquire) <= MAX_BYTES);
        assert!(
            selected.load(Ordering::Acquire),
            "fast viewer is still selected"
        );
        drop(fast);
        assert!(!selected.load(Ordering::Acquire));
        attempt.row(LiveRowKind::Decision, b"no subscriber\n");
        let fresh = hub.subscribe(game).expect("resnapshot");
        assert_eq!(
            fresh.snapshot.as_ref().expect("snapshot").next_decision.0,
            MAX_MESSAGES as u64 + 11
        );
        assert!(fresh.try_recv().expect("no fabricated backlog").is_none());
    }

    #[test]
    fn live_byte_limit_registration_limit_and_owner_close_are_explicit() {
        let hub = LiveLogs::default();
        let game = key();
        let attempt = hub
            .begin(game.clone(), new_id(), Retention::Detailed)
            .expect("begin");
        assert!(
            hub.begin(game.clone(), new_id(), Retention::Detailed)
                .is_err()
        );
        let subscription = hub.subscribe(game).expect("subscription");
        attempt.row(LiveRowKind::Event, &vec![b'x'; MAX_BYTES]);
        assert_eq!(
            code(subscription.try_recv().expect_err("byte overflow")),
            ErrorCode::CursorExpired
        );
        assert!(!attempt.selected().load(Ordering::Acquire));
        drop(subscription);
        let mut subscriptions = Vec::new();
        for _ in 0..MAX_OBSERVERS {
            subscriptions.push(hub.subscribe(key()).expect("bounded observer"));
        }
        assert_eq!(
            code(hub.subscribe(key()).expect_err("observer cap")),
            ErrorCode::ResourceLimit
        );
        subscriptions.pop();
        subscriptions.push(hub.subscribe(key()).expect("slot released"));
        hub.close();
        for subscription in subscriptions {
            assert_eq!(
                code(subscription.try_recv().expect_err("owner closed")),
                ErrorCode::CursorExpired
            );
        }
        assert_eq!(
            code(hub.subscribe(key()).expect_err("closed owner")),
            ErrorCode::CursorExpired
        );
        assert!(hub.begin(key(), new_id(), Retention::Compact).is_err());
    }
}
