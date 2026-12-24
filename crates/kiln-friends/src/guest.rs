//! Native-only guest actor. No workspace owner request or model provider is used.
use crate::{
    profiles::{Profile, ProfileError, ProfileSession, ProfileState, Registry, SessionError},
    vault::{CredentialId, CredentialStore, Vault, VaultError},
};
use kiln_protocol::workspace::*;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::JoinHandle,
};
use tokio::sync::{mpsc, oneshot, watch};
mod runner;
const QUEUE: usize = 8;
fn error(code: ErrorCode, text: &str) -> WorkspaceError {
    WorkspaceError::new(code, text)
}
fn cancelled() -> WorkspaceError {
    error(
        ErrorCode::OperationCancelled,
        "guest connection changed or closed; recover the original saved action",
    )
}
fn busy() -> WorkspaceError {
    let mut e = error(
        ErrorCode::ResourceLimit,
        "guest request queue is full; retry with bounded backoff",
    );
    e.retryable = true;
    e
}
fn storage(cause: SessionError) -> WorkspaceError {
    let code = match &cause {
        SessionError::Vault(VaultError::Locked | VaultError::Unavailable) => {
            ErrorCode::ResourceLimit
        }
        SessionError::Vault(VaultError::Denied) => ErrorCode::PermissionDenied,
        SessionError::Vault(VaultError::NativeRequestRejected) => ErrorCode::Internal,
        SessionError::Profile(ProfileError::Busy) => ErrorCode::ResourceLimit,
        SessionError::Profile(ProfileError::RecoveryRequired)
        | SessionError::Vault(VaultError::PendingMove) => ErrorCode::InvalidTransition,
        _ => ErrorCode::ValidationFailed,
    };
    let retryable = code == ErrorCode::ResourceLimit;
    let mut e = error(code, &cause.to_string());
    e.retryable = retryable;
    e
}
fn profile(row: &Profile) -> GuestProfile {
    GuestProfile {
        profile_id: row.id.clone(),
        session_id: row.session_id,
        address: row.address.clone(),
        root_sha256: row.root_sha256.clone(),
        preparing: row.current.is_none(),
        staged: row.staged.is_some(),
        retired: row.retired.is_some(),
        forgetting: row.state == ProfileState::Forgetting,
    }
}
struct Call {
    command: GuestCommand,
    reply: oneshot::Sender<Result<FriendWireResult, WorkspaceError>>,
}
struct Active {
    calls: mpsc::Sender<Call>,
    stop: watch::Sender<bool>,
    thread: Option<JoinHandle<()>>,
}
struct State {
    status: GuestStatus,
    active: Option<Active>,
}
struct Core {
    epoch: AtomicU64,
    running: std::sync::atomic::AtomicU32,
    state: Mutex<State>,
}
struct Running(Arc<Core>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::AcqRel);
    }
}
impl Core {
    fn update(&self, epoch: u64, change: impl FnOnce(&mut GuestStatus)) {
        if self.epoch.load(Ordering::Acquire) != epoch {
            return;
        }
        if let Ok(mut state) = self.state.lock()
            && self.epoch.load(Ordering::Acquire) == epoch
        {
            change(&mut state.status);
        }
    }
    fn failed(&self, epoch: u64, e: WorkspaceError) {
        self.update(epoch, |s| {
            s.connected = false;
            s.viewer = None;
            s.lobby = None;
            s.phase = GuestPhase::Failed;
            s.error = Some(e);
        });
    }
}
struct Owner<S: CredentialStore + 'static> {
    root: PathBuf,
    vault: Arc<Vault<S>>,
    core: Arc<Core>,
}
impl<S: CredentialStore> Drop for Owner<S> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.core.state.lock()
            && let Some(mut active) = state.active.take()
        {
            let _ = active.stop.send(true);
            if let Some(thread) = active.thread.take() {
                let _ = std::thread::Builder::new()
                    .name("kiln-guest-reap".into())
                    .spawn(move || {
                        let _ = thread.join();
                    });
            }
        }
    }
}
pub struct Manager<S: CredentialStore + 'static> {
    owner: Arc<Owner<S>>,
}
impl<S: CredentialStore> Clone for Manager<S> {
    fn clone(&self) -> Self {
        Self {
            owner: Arc::clone(&self.owner),
        }
    }
}
impl<S: CredentialStore> std::fmt::Debug for Manager<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeGuestManager([REDACTED])")
    }
}
impl<S: CredentialStore + 'static> Manager<S> {
    /// root comes from native app configuration, never renderer input.
    pub fn new(root: PathBuf, store: S) -> Self {
        let status = GuestStatus {
            generation: 0.into(),
            phase: GuestPhase::Disconnected,
            profile: None,
            connected: false,
            viewer: None,
            lobby: None,
            last_heartbeat_unix: None,
            pending_move: false,
            error: None,
        };
        Self {
            owner: Arc::new(Owner {
                root,
                vault: Arc::new(Vault::new(store)),
                core: Arc::new(Core {
                    epoch: AtomicU64::new(0),
                    running: std::sync::atomic::AtomicU32::new(0),
                    state: Mutex::new(State {
                        status,
                        active: None,
                    }),
                }),
            }),
        }
    }
    pub fn status(&self) -> Result<GuestStatus, WorkspaceError> {
        self.owner
            .core
            .state
            .lock()
            .map(|state| state.status.clone())
            .map_err(|_| error(ErrorCode::Internal, "guest status unavailable"))
    }
    pub fn profiles(&self) -> Result<Vec<GuestProfile>, WorkspaceError> {
        Registry::open(&self.owner.root)
            .and_then(|r| r.list())
            .map(|rows| rows.iter().map(profile).collect())
            .map_err(|e| storage(e.into()))
    }
    pub fn start(&self, action: GuestStart) -> Result<GuestStatus, WorkspaceError> {
        let core = Arc::clone(&self.owner.core);
        let mut state = core.state.lock().map_err(|_| cancelled())?;
        let epoch = core
            .epoch
            .load(Ordering::Acquire)
            .checked_add(1)
            .ok_or_else(busy)?;
        core.running
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .map_err(|_| busy())?;
        core.epoch.store(epoch, Ordering::Release);
        let previous = state.active.take();
        if let Some(active) = &previous {
            let _ = active.stop.send(true);
        }
        state.status = GuestStatus {
            generation: epoch.into(),
            phase: GuestPhase::Preparing,
            profile: None,
            connected: false,
            viewer: None,
            lobby: None,
            last_heartbeat_unix: None,
            pending_move: false,
            error: None,
        };
        let (calls, receiver) = mpsc::channel(QUEUE);
        let (stop, cancel) = watch::channel(false);
        let root = self.owner.root.clone();
        let vault = Arc::clone(&self.owner.vault);
        let actor_core = Arc::clone(&core);
        let actor_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kiln-guest".into())
            .spawn(move || {
                let _running = Running(Arc::clone(&actor_core));
                if let Some(mut previous) = previous
                    && let Some(thread) = previous.thread.take()
                {
                    let _ = thread.join();
                }
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    actor_core.failed(
                        epoch,
                        error(ErrorCode::Internal, "guest runtime unavailable"),
                    );
                    return;
                };
                runtime.block_on(runner::run(
                    root,
                    vault,
                    actor_core,
                    epoch,
                    action,
                    receiver,
                    (actor_stop, cancel),
                ));
                runtime.shutdown_background();
            })
            .map_err(|_| {
                core.running.fetch_sub(1, Ordering::AcqRel);
                state.status.phase = GuestPhase::Failed;
                state.status.error =
                    Some(error(ErrorCode::ResourceLimit, "guest thread unavailable"));
                busy()
            })?;
        state.active = Some(Active {
            calls,
            stop,
            thread: Some(thread),
        });
        Ok(state.status.clone())
    }
    pub fn leave(&self, generation: U64) -> Result<GuestStatus, WorkspaceError> {
        let mut state = self.owner.core.state.lock().map_err(|_| cancelled())?;
        if generation != state.status.generation {
            return Err(cancelled());
        }
        let next = self
            .owner
            .core
            .epoch
            .load(Ordering::Acquire)
            .checked_add(1)
            .ok_or_else(busy)?;
        self.owner.core.epoch.store(next, Ordering::Release);
        state.status.generation = next.into();
        if let Some(active) = &state.active {
            let _ = active.stop.send(true);
        }
        state.status.connected = false;
        state.status.viewer = None;
        state.status.lobby = None;
        state.status.phase = GuestPhase::Disconnected;
        state.status.error = None;
        Ok(state.status.clone())
    }
    pub async fn command(
        &self,
        generation: U64,
        command: GuestCommand,
    ) -> Result<FriendWireResult, WorkspaceError> {
        let (receive, reply) = {
            let state = self.owner.core.state.lock().map_err(|_| cancelled())?;
            if generation != state.status.generation || !state.status.connected {
                return Err(cancelled());
            }
            let active = state.active.as_ref().ok_or_else(cancelled)?;
            let (send, receive) = oneshot::channel();
            active
                .calls
                .try_send(Call {
                    command,
                    reply: send,
                })
                .map_err(|cause| match cause {
                    mpsc::error::TrySendError::Full(_) => busy(),
                    _ => cancelled(),
                })?;
            (receive, generation)
        };
        let result = receive.await.map_err(|_| cancelled())?;
        let state = self.owner.core.state.lock().map_err(|_| cancelled())?;
        if state.status.generation != reply || (!state.status.connected && result.is_ok()) {
            return Err(cancelled());
        }
        result
    }
}
