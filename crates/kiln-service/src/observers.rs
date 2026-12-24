//! Bounded independent owner observers. Backpressure expires one observer;
//! registry commits and simulation workers never wait for a subscriber.
use kiln_protocol::workspace::*;
use kiln_runtime::{
    Registry, Result, Workspace,
    live_logs::{
        LiveAttemptEnd, LiveAttemptSnapshot, LiveLogSubscription, LiveLogUpdate, LiveRowKind,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

const QUEUED_BYTES: usize = 4 * 1024 * 1024;
#[derive(Debug)]
pub(crate) struct Sink {
    pub connection: Id,
    pub closed: AtomicBool,
    pub query_cancel: Arc<AtomicBool>,
    pub expired: AtomicBool,
    pub subscribed: AtomicBool,
    bytes: AtomicUsize,
    messages: AtomicUsize,
    byte_limit: AtomicUsize,
    message_limit: AtomicUsize,
    sender: SyncSender<Vec<u8>>,
}
impl Sink {
    pub fn new(connection: Id) -> (Arc<Self>, Receiver<Vec<u8>>) {
        let (sender, receiver) = mpsc::sync_channel(1024);
        (
            Arc::new(Self {
                connection,
                closed: AtomicBool::new(false),
                query_cancel: Arc::new(AtomicBool::new(false)),
                expired: AtomicBool::new(false),
                subscribed: AtomicBool::new(false),
                bytes: AtomicUsize::new(0),
                messages: AtomicUsize::new(0),
                byte_limit: AtomicUsize::new(QUEUED_BYTES),
                message_limit: AtomicUsize::new(1024),
                sender,
            }),
            receiver,
        )
    }
    fn send(&self, notification: &impl Serialize) -> bool {
        if self.closed.load(Ordering::Acquire) || self.expired.load(Ordering::Acquire) {
            return false;
        }
        let limit = self.byte_limit.load(Ordering::Acquire);
        let Ok(bytes) = kiln_client::local::encode_frame_limited(notification, limit) else {
            self.expired.store(true, Ordering::Release);
            return false;
        };
        let length = bytes.len();
        if length > limit
            || self
                .bytes
                .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                    n.checked_add(length).filter(|next| *next <= limit)
                })
                .is_err()
        {
            self.expired.store(true, Ordering::Release);
            return false;
        }
        if self
            .messages
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(1)
                    .filter(|next| *next <= self.message_limit.load(Ordering::Acquire))
            })
            .is_err()
        {
            self.bytes.fetch_sub(length, Ordering::AcqRel);
            self.expired.store(true, Ordering::Release);
            return false;
        }
        if self.sender.try_send(bytes).is_err() {
            self.bytes.fetch_sub(length, Ordering::AcqRel);
            self.messages.fetch_sub(1, Ordering::AcqRel);
            self.expired.store(true, Ordering::Release);
            return false;
        }
        true
    }
    pub fn consumed(&self, bytes: usize) {
        self.bytes.fetch_sub(bytes, Ordering::AcqRel);
        self.messages.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Drop for Sink {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    workspace: Id,
    epoch: Id,
    topic: EventTopic,
    viewer: String,
    sequence: U64,
}
struct Observer {
    id: Id,
    sink: Arc<Sink>,
    sequence: U64,
}
struct LogObserver {
    id: Id,
    sink: Arc<Sink>,
    sequence: U64,
    game: artifacts::GameKey,
    stream: LiveLogSubscription,
}
pub(crate) struct Observers {
    workspace: Id,
    epoch: Id,
    viewer: String,
    entries: BTreeMap<Id, Observer>,
    logs: BTreeMap<Id, LogObserver>,
    emitted: Instant,
}
fn error(message: &str) -> kiln_runtime::Error {
    WorkspaceError::new(ErrorCode::CursorExpired, message).into()
}
impl Observers {
    pub fn new(workspace: Id, epoch: Id, viewer: String) -> Self {
        Self {
            workspace,
            epoch,
            viewer,
            entries: BTreeMap::new(),
            logs: BTreeMap::new(),
            emitted: Instant::now(),
        }
    }
    fn cursor(&self, sequence: U64) -> Result<String> {
        Ok(serde_json::to_string(&Cursor {
            workspace: self.workspace,
            epoch: self.epoch,
            topic: EventTopic::Jobs,
            viewer: self.viewer.clone(),
            sequence,
        })?)
    }
    pub fn subscribe(
        &mut self,
        registry: &mut Registry<'_>,
        workspace: &Workspace,
        params: &EventsSubscribeParams,
        sink: Arc<Sink>,
        subscription_id: Id,
    ) -> Result<ResultPayload> {
        if self.entries.contains_key(&sink.connection) || self.logs.contains_key(&sink.connection) {
            return Err(WorkspaceError::new(
                ErrorCode::ResourceLimit,
                "use a separate connection for an independent subscription",
            )
            .into());
        }
        if params.topic == EventTopic::GameLogs {
            if params.cursor.is_some() {
                return Err(error(
                    "provisional logs cannot replay cursors; discard old rows and request a fresh snapshot",
                ));
            }
            let game = params.game.clone().ok_or_else(|| {
                WorkspaceError::new(ErrorCode::ValidationFailed, "game_logs requires a game key")
            })?;
            registry.validate_game_key(&game)?;
            let stream = workspace.live_logs().subscribe(game.clone())?;
            let result = ResultPayload::LiveLogs(LiveLogSnapshot {
                kind: LiveLogSnapshotKind::GameLogs,
                subscription_id,
                service_epoch: self.epoch,
                topic_sequence: U64(0),
                game: game.clone(),
                attempt: stream.snapshot.as_ref().map(log_attempt),
            });
            // Together with the runtime stage, stay within the contract's
            // 1,024 messages / 4 MiB total queued payload budget.
            sink.byte_limit.store(2 * 1024 * 1024, Ordering::Release);
            sink.message_limit.store(512, Ordering::Release);
            sink.subscribed.store(true, Ordering::Release);
            self.logs.insert(
                sink.connection,
                LogObserver {
                    id: subscription_id,
                    sink,
                    sequence: U64(0),
                    game,
                    stream,
                },
            );
            return Ok(result);
        }
        if params.game.is_some() {
            return Err(WorkspaceError::new(
                ErrorCode::ValidationFailed,
                "jobs topic does not accept a game filter",
            )
            .into());
        }
        let page = registry.list(&JobsListParams {
            states: vec![],
            cursor: None,
            page_size: Some(100),
        })?;
        if let Some(value) = &params.cursor {
            if value.len() > 4096 {
                return Err(error("subscription cursor exceeds its canonical bound"));
            }
            let cursor: Cursor =
                serde_json::from_str(value).map_err(|_| error("invalid subscription cursor"))?;
            if cursor.workspace != self.workspace
                || cursor.epoch != self.epoch
                || cursor.topic != params.topic
                || cursor.viewer != self.viewer
                || cursor.sequence > page.revision
            {
                return Err(error(
                    "subscription scope/epoch changed; fetch a new snapshot",
                ));
            }
        }
        let sequence = page.revision;
        let result = ResultPayload::Subscription(SubscriptionSnapshot {
            subscription_id,
            service_epoch: self.epoch,
            topic_sequence: sequence,
            cursor: self.cursor(sequence)?,
            snapshot: page,
        });
        sink.subscribed.store(true, Ordering::Release);
        self.entries.insert(
            sink.connection,
            Observer {
                id: subscription_id,
                sink,
                sequence,
            },
        );
        Ok(result)
    }
    pub fn unsubscribe(&mut self, connection: Id, subscription: Id) -> Result<ResultPayload> {
        if self
            .logs
            .get(&connection)
            .is_some_and(|e| e.id == subscription)
        {
            if let Some(entry) = self.logs.remove(&connection) {
                entry.sink.subscribed.store(false, Ordering::Release);
            }
            return Ok(ResultPayload::Unsubscribed(Unsubscribed {
                subscription_id: subscription,
            }));
        }
        if !self
            .entries
            .get(&connection)
            .is_some_and(|entry| entry.id == subscription)
        {
            return Err(WorkspaceError::new(
                ErrorCode::NotFound,
                "subscription is not attached to this connection",
            )
            .into());
        }
        if let Some(entry) = self.entries.remove(&connection) {
            entry.sink.subscribed.store(false, Ordering::Release);
        }
        Ok(ResultPayload::Unsubscribed(Unsubscribed {
            subscription_id: subscription,
        }))
    }
    pub fn flush(&mut self, registry: &mut Registry<'_>, force: bool) -> Result<()> {
        self.flush_logs();
        self.entries.retain(|_, entry| {
            !entry.sink.closed.load(Ordering::Acquire)
                && !entry.sink.expired.load(Ordering::Acquire)
        });
        if !force && self.emitted.elapsed() < Duration::from_millis(250) {
            return Ok(());
        }
        self.emitted = Instant::now();
        let keys: Vec<_> = self.entries.keys().copied().collect();
        for key in keys {
            let sequence = self.entries[&key].sequence;
            let changes = registry.changes_after(sequence, 1025)?;
            if changes.len() > 1024 {
                self.entries[&key]
                    .sink
                    .expired
                    .store(true, Ordering::Release);
                continue;
            }
            for (sequence, job) in changes {
                let cursor = self.cursor(sequence)?;
                let entry = self
                    .entries
                    .get_mut(&key)
                    .ok_or_else(|| error("subscription disappeared"))?;
                if !entry.sink.send(&JobNotification {
                    protocol: Protocol::V1,
                    subscription_id: entry.id,
                    service_epoch: self.epoch,
                    topic_sequence: sequence,
                    resource_revision: job.revision,
                    cursor,
                    job,
                }) {
                    break;
                }
                entry.sequence = sequence;
            }
        }
        Ok(())
    }

    fn flush_logs(&mut self) {
        self.logs.retain(|_, entry| {
            !entry.sink.closed.load(Ordering::Acquire)
                && !entry.sink.expired.load(Ordering::Acquire)
        });
        for entry in self.logs.values_mut() {
            // Bound actor work per pass. Queue overflow expires only this view.
            for _ in 0..32 {
                let update = match entry.stream.try_recv() {
                    Ok(Some(update)) => update,
                    Ok(None) => break,
                    Err(_) => {
                        entry.sink.expired.store(true, Ordering::Release);
                        break;
                    }
                };
                let payload = match update {
                    LiveLogUpdate::Began(attempt) => LiveLogPayload::Began {
                        attempt: log_attempt(&attempt),
                    },
                    LiveLogUpdate::Row {
                        attempt_id,
                        kind,
                        line,
                    } => {
                        let Ok(jsonl) = String::from_utf8(line.to_vec()) else {
                            entry.sink.expired.store(true, Ordering::Release);
                            break;
                        };
                        LiveLogPayload::Row {
                            attempt_id,
                            category: match kind {
                                LiveRowKind::Decision => LiveLogRowKind::Decision,
                                LiveRowKind::Event => LiveLogRowKind::Event,
                            },
                            jsonl,
                            committed: false,
                        }
                    }
                    LiveLogUpdate::Ended { attempt_id, end } => {
                        let (status, bundle_hash, saved_attempt) = match end {
                            LiveAttemptEnd::Committed { bundle_hash } => {
                                (LiveLogEndStatus::Committed, Some(bundle_hash), None)
                            }
                            LiveAttemptEnd::Failed { bundle_hash } => {
                                (LiveLogEndStatus::Failed, Some(bundle_hash), None)
                            }
                            LiveAttemptEnd::Superseded { saved_attempt } => {
                                (LiveLogEndStatus::Superseded, None, Some(saved_attempt))
                            }
                            LiveAttemptEnd::Abandoned => (LiveLogEndStatus::Abandoned, None, None),
                        };
                        LiveLogPayload::Ended {
                            attempt_id,
                            status,
                            bundle_hash,
                            saved_attempt,
                        }
                    }
                };
                let Some(sequence) = entry.sequence.0.checked_add(1) else {
                    entry.sink.expired.store(true, Ordering::Release);
                    break;
                };
                entry.sequence = U64(sequence);
                if !entry.sink.send(&LiveLogNotification {
                    protocol: Protocol::V1,
                    subscription_id: entry.id,
                    service_epoch: self.epoch,
                    topic_sequence: entry.sequence,
                    game: entry.game.clone(),
                    payload,
                }) {
                    break;
                }
            }
        }
    }
}

fn log_attempt(attempt: &LiveAttemptSnapshot) -> LiveLogAttempt {
    LiveLogAttempt {
        attempt_id: attempt.attempt_id,
        retention: attempt.retention,
        next_decision: attempt.next_decision,
        next_event: attempt.next_event,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Id {
        Id::from_uuid(uuid::Uuid::new_v4()).expect("UUID")
    }
    struct Scratch(std::path::PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("kiln-observer-test-{}", id()));
            std::fs::create_dir(&path).expect("scratch");
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn params(cursor: Option<String>) -> EventsSubscribeParams {
        EventsSubscribeParams {
            topic: EventTopic::Jobs,
            cursor,
            game: None,
        }
    }
    fn request(name: &str) -> kiln_runtime::SubmitJob {
        kiln_runtime::SubmitJob {
            name: name.into(),
            input: kiln_runtime::InputSnapshot {
                spec: kiln_protocol::load_spec(
                    &serde_json::json!({
                        "spec":"kiln-spec/1","name":name,"mode":"goldfish","games":4,
                        "decks":[{"id":"a","source":{"text":"1 Synthetic card"}}]
                    })
                    .to_string(),
                )
                .expect("spec")
                .spec,
                decks: BTreeMap::new(),
                playbooks: BTreeMap::new(),
                identity: EngineIdentity {
                    engine_version: "test".into(),
                    build_hash: "test".into(),
                    card_db_hash: "test".into(),
                    pool_hash: "test".into(),
                },
            },
            profile: ExecutionProfile {
                worker_slots: 1,
                retention: Retention::Detailed,
                billing_route: BillingRoute::LocalOrExternal,
            },
        }
    }
    fn error_code(error: kiln_runtime::Error) -> ErrorCode {
        match error {
            kiln_runtime::Error::Command(error) => error.code,
            other => panic!("unexpected: {other}"),
        }
    }

    #[test]
    fn sink_limits_rollback_accounting_and_expire_without_blocking() {
        let (sink, receiver) = Sink::new(id());
        sink.byte_limit.store(32, Ordering::Release);
        sink.message_limit.store(1, Ordering::Release);
        assert!(sink.send(&"first"));
        let bytes = sink.bytes.load(Ordering::Acquire);
        assert!(!sink.send(&"second"));
        assert!(sink.expired.load(Ordering::Acquire));
        assert_eq!(sink.bytes.load(Ordering::Acquire), bytes);
        assert_eq!(sink.messages.load(Ordering::Acquire), 1);
        let message = receiver.try_recv().expect("first");
        sink.consumed(message.len());
        assert_eq!(sink.bytes.load(Ordering::Acquire), 0);
        assert_eq!(sink.messages.load(Ordering::Acquire), 0);
        assert!(!sink.send(&"must reconnect"));
        let (closed, receiver) = Sink::new(id());
        drop(receiver);
        assert!(!closed.send(&"disconnected"));
        assert_eq!(closed.bytes.load(Ordering::Acquire), 0);
        assert_eq!(closed.messages.load(Ordering::Acquire), 0);
        let (large, _receiver) = Sink::new(id());
        large.byte_limit.store(32, Ordering::Release);
        assert!(!large.send(&"策略".repeat(100)));
        assert_eq!(large.bytes.load(Ordering::Acquire), 0);
        let (closed, _receiver) = Sink::new(id());
        closed.closed.store(true, Ordering::Release);
        assert!(!closed.send(&"closed"));
        assert_eq!(closed.bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn slow_observer_expires_while_another_view_and_registry_continue() {
        let root = Scratch::new();
        let workspace = Workspace::open(&root.0).expect("workspace");
        let mut registry = workspace.registry().expect("registry");
        let mut observers = Observers::new(workspace.id(), id(), "owner".into());
        let (slow, slow_receiver) = Sink::new(id());
        slow.message_limit.store(1, Ordering::Release);
        let (fast, fast_receiver) = Sink::new(id());
        let fast_subscription = id();
        observers
            .subscribe(
                &mut registry,
                &workspace,
                &params(None),
                Arc::clone(&slow),
                id(),
            )
            .expect("slow snapshot");
        observers
            .subscribe(
                &mut registry,
                &workspace,
                &params(None),
                Arc::clone(&fast),
                fast_subscription,
            )
            .expect("fast snapshot");
        let mut notifications = Vec::new();
        for name in ["first", "second", "third"] {
            let job = registry
                .submit("test", name, &request(name))
                .expect("commit independent of observer");
            observers.flush(&mut registry, true).expect("flush");
            let bytes = fast_receiver.try_recv().expect("fast update");
            fast.consumed(bytes.len());
            let notification: JobNotification =
                serde_json::from_slice(&bytes).expect("notification");
            assert_eq!(notification.job.run_id, job.run_id);
            notifications.push(notification);
        }
        assert!(slow.expired.load(Ordering::Acquire));
        assert!(!fast.expired.load(Ordering::Acquire));
        assert_eq!(slow_receiver.try_iter().count(), 1);
        assert!(!observers.entries.contains_key(&slow.connection));
        assert!(
            notifications
                .windows(2)
                .all(|rows| rows[0].topic_sequence < rows[1].topic_sequence)
        );
        assert_eq!(
            registry
                .list(&JobsListParams {
                    states: vec![],
                    cursor: None,
                    page_size: Some(10)
                })
                .expect("jobs")
                .jobs
                .len(),
            3
        );
        assert_eq!(
            error_code(
                observers
                    .unsubscribe(id(), fast_subscription)
                    .expect_err("wrong connection")
            ),
            ErrorCode::NotFound
        );
        observers
            .unsubscribe(fast.connection, fast_subscription)
            .expect("unsubscribe own view");
        assert!(!fast.subscribed.load(Ordering::Acquire));
    }

    #[test]
    fn subscription_cursors_reject_epoch_scope_size_and_second_attachment() {
        let root = Scratch::new();
        let workspace = Workspace::open(&root.0).expect("workspace");
        let mut registry = workspace.registry().expect("registry");
        let mut observers = Observers::new(workspace.id(), id(), "owner".into());
        let (sink, _receiver) = Sink::new(id());
        let snapshot = observers
            .subscribe(
                &mut registry,
                &workspace,
                &params(None),
                Arc::clone(&sink),
                id(),
            )
            .expect("snapshot");
        assert_eq!(
            error_code(
                observers
                    .subscribe(&mut registry, &workspace, &params(None), sink, id())
                    .expect_err("second attachment")
            ),
            ErrorCode::ResourceLimit
        );
        let ResultPayload::Subscription(snapshot) = snapshot else {
            panic!("snapshot kind")
        };
        let mut invalid: Cursor = serde_json::from_str(&snapshot.cursor).expect("cursor");
        invalid.epoch = id();
        let mut bad = vec![
            serde_json::to_string(&invalid).expect("old epoch"),
            "x".repeat(4097),
        ];
        invalid.epoch = observers.epoch;
        invalid.viewer = "another owner".into();
        bad.push(serde_json::to_string(&invalid).expect("wrong scope"));
        for cursor in bad {
            let (sink, _receiver) = Sink::new(id());
            assert_eq!(
                error_code(
                    observers
                        .subscribe(
                            &mut registry,
                            &workspace,
                            &params(Some(cursor)),
                            Arc::clone(&sink),
                            id()
                        )
                        .expect_err("expired cursor")
                ),
                ErrorCode::CursorExpired
            );
            assert!(!sink.subscribed.load(Ordering::Acquire));
        }
        let (fresh, _receiver) = Sink::new(id());
        observers
            .subscribe(
                &mut registry,
                &workspace,
                &params(Some(snapshot.cursor)),
                fresh,
                id(),
            )
            .expect("same epoch fresh snapshot");
    }
}
