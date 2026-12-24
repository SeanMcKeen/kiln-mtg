//! Timed private pending-segment copies. Final segments remain canonical:
//! watching a game cannot change their row/byte boundaries or checksums.
use super::new_file;
use std::{
    fs,
    io::{self, Write},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(25);
// Leave scheduling/IO headroom within the 250 ms target, not a real-time claim.
const FLUSH_AFTER: Duration = Duration::from_millis(200);

#[derive(Debug, Default)]
pub(super) struct PendingSegment {
    pub bytes: Vec<u8>,
    dirty_since: Option<Instant>,
    closed: bool,
    failure: Option<(io::ErrorKind, String)>,
}
impl PendingSegment {
    pub fn check(&self) -> io::Result<()> {
        if let Some((kind, message)) = &self.failure {
            return Err(io::Error::new(*kind, message.clone()));
        }
        if self.closed {
            return Err(io::Error::other("event capture already closed"));
        }
        Ok(())
    }

    pub fn append(&mut self, line: &[u8]) -> io::Result<()> {
        self.check()?;
        self.bytes.extend_from_slice(line);
        self.dirty_since.get_or_insert_with(Instant::now);
        Ok(())
    }

    pub fn clear(&mut self) {
        self.bytes.clear();
        self.dirty_since = None;
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.check()?;
        self.closed = true;
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct FlushTarget {
    // Keeps private scratch alive while a timer pass owns this target.
    directory: Arc<tempfile::TempDir>,
    pub(super) selected: Arc<AtomicBool>,
    pending: Mutex<PendingSegment>,
}
impl FlushTarget {
    pub(super) fn new(directory: Arc<tempfile::TempDir>) -> Self {
        Self {
            directory,
            selected: Arc::new(AtomicBool::new(false)),
            pending: Mutex::new(PendingSegment::default()),
        }
    }

    pub(super) fn lock(&self) -> io::Result<MutexGuard<'_, PendingSegment>> {
        self.pending
            .lock()
            .map_err(|_| io::Error::other("pending event segment lock poisoned"))
    }

    fn flush_due(&self) {
        if !self.selected.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut pending) = self.lock() else { return };
        if pending.closed
            || pending.failure.is_some()
            || !pending
                .dirty_since
                .is_some_and(|t| t.elapsed() >= FLUSH_AFTER)
            || !self.selected.load(Ordering::Acquire)
        {
            return;
        }

        // Serialize with original segment cutting/finalization. Never hold the
        // observer or scheduler lock across IO. This buffer is at most 1 MiB.
        let result = (|| -> io::Result<()> {
            let temporary = self.directory.path().join(".live.events.partial");
            let destination = self.directory.path().join(".live.events.jsonl.zst");
            let mut file = new_file(&temporary).map_err(io::Error::other)?;
            file.write_all(&zstd::stream::encode_all(pending.bytes.as_slice(), 1)?)?;
            file.sync_all()?;
            drop(file);
            fs::rename(temporary, destination)?;
            Ok(())
        })();
        match result {
            Ok(()) => pending.dirty_since = None,
            Err(error) => {
                pending.failure = Some((
                    error.kind(),
                    format!("selected event flush failed: {error}"),
                ));
            }
        }
    }
}

#[derive(Debug, Default)]
struct State {
    closed: bool,
    targets: Vec<Weak<FlushTarget>>,
}
#[derive(Debug, Default)]
pub(crate) struct FlushScheduler {
    state: Arc<(Mutex<State>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl FlushScheduler {
    pub(crate) fn register(&self, target: &Arc<FlushTarget>) -> io::Result<()> {
        let mut worker = self
            .worker
            .lock()
            .map_err(|_| io::Error::other("log flush worker lock poisoned"))?;
        let mut state = self
            .state
            .0
            .lock()
            .map_err(|_| io::Error::other("log flush scheduler lock poisoned"))?;
        if state.closed {
            return Err(io::Error::other("log flush scheduler closed"));
        }
        if worker.is_none() {
            let state = self.state.clone();
            *worker = Some(
                std::thread::Builder::new()
                    .name("kiln-log-flush".into())
                    .spawn(move || run(&state))?,
            );
        }
        state.targets.retain(|w| w.strong_count() > 0);
        state.targets.push(Arc::downgrade(target));
        self.state.1.notify_one();
        Ok(())
    }

    pub(crate) fn close(&self) {
        {
            let mut state = self
                .state
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.closed = true;
            state.targets.clear();
            self.state.1.notify_one();
        }
        if let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = worker.join();
        }
    }
}

fn run(shared: &Arc<(Mutex<State>, Condvar)>) {
    loop {
        let targets = {
            let mut state = shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.closed {
                return;
            }
            state.targets.retain(|w| w.strong_count() > 0);
            state.targets.clone()
        };
        for target in targets {
            if let Some(target) = target.upgrade() {
                target.flush_due();
            }
        }
        let state = shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return;
        }
        if state.targets.is_empty() {
            drop(
                shared
                    .1
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        } else {
            drop(
                shared
                    .1
                    .wait_timeout(state, TICK)
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
        }
    }
}
