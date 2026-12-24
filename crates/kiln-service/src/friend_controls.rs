//! Server-side connection controls, deliberately outside the CPU-admitted game
//! actor. No request decoder, socket listener, owner command or game data lives here.
use kiln_protocol::workspace::{ErrorCode, WorkspaceError};
use kiln_runtime::sessions::friends::{FriendConnection, FriendControls};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};
const CAPACITY: usize = 64;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlReply {
    Heartbeat,
    Disconnected { removed: bool },
}
type Reply = std::result::Result<ControlReply, WorkspaceError>;
enum Action {
    Heartbeat,
    Disconnect,
}
struct Call {
    connection: Arc<FriendConnection>,
    action: Action,
    reply: tokio::sync::oneshot::Sender<Reply>,
}
/// Only server-created opaque handles can be enqueued. Never deserialize a handle
/// from a client message; a future TLS connection keeps its own Arc server-side.
#[derive(Clone)]
pub struct ControlClient {
    sender: SyncSender<Call>,
    status: Arc<AtomicU8>,
}
impl std::fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ControlClient([HOST CONTROL QUEUE])")
    }
}
pub struct ControlTicket {
    receiver: Option<tokio::sync::oneshot::Receiver<Reply>>,
}
impl std::fmt::Debug for ControlTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ControlTicket([HOST CONTROL REPLY])")
    }
}
fn stopped() -> WorkspaceError {
    WorkspaceError::new(
        ErrorCode::OperationCancelled,
        "friend control worker stopped; reconnect",
    )
}
impl ControlTicket {
    /// Cancellation-safe while borrowed: dropping this future preserves the ticket.
    pub async fn receive(&mut self) -> std::result::Result<ControlReply, WorkspaceError> {
        let receiver = self.receiver.as_mut().ok_or_else(|| {
            WorkspaceError::new(ErrorCode::InvalidTransition, "reply already consumed")
        })?;
        let result = receiver.await;
        self.receiver = None;
        result.map_err(|_| stopped())?
    }

    /// Nonblocking for an eventual async transport. Poll once more only while
    /// None is returned. A disconnected worker never looks like successful health.
    pub fn poll(&mut self) -> std::result::Result<Option<ControlReply>, WorkspaceError> {
        let receiver = self.receiver.as_mut().ok_or_else(|| {
            WorkspaceError::new(
                ErrorCode::InvalidTransition,
                "control reply already consumed",
            )
        })?;
        match receiver.try_recv() {
            Ok(reply) => {
                self.receiver = None;
                reply.map(Some)
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(None),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.receiver = None;
                Err(stopped())
            }
        }
    }
}
impl ControlClient {
    pub fn is_running(&self) -> bool {
        self.status.load(Ordering::Acquire) == 1
    }
    pub fn is_stopped(&self) -> bool {
        self.status.load(Ordering::Acquire) == 2
    }

    fn enqueue(
        &self,
        connection: Arc<FriendConnection>,
        action: Action,
    ) -> std::result::Result<ControlTicket, WorkspaceError> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        let call = Call {
            connection,
            action,
            reply,
        };
        match self.sender.try_send(call) {
            Ok(()) => Ok(ControlTicket {
                receiver: Some(receiver),
            }),
            Err(mpsc::TrySendError::Full(_)) => {
                let mut error = WorkspaceError::new(
                    ErrorCode::ResourceLimit,
                    "friend control queue is full; retry heartbeat with bounded backoff",
                );
                error.retryable = true;
                Err(error)
            }
            Err(mpsc::TrySendError::Disconnected(_)) => Err(stopped()),
        }
    }
    pub fn heartbeat(
        &self,
        connection: Arc<FriendConnection>,
    ) -> std::result::Result<ControlTicket, WorkspaceError> {
        self.enqueue(connection, Action::Heartbeat)
    }
    pub fn disconnect(
        &self,
        connection: Arc<FriendConnection>,
    ) -> std::result::Result<ControlTicket, WorkspaceError> {
        self.enqueue(connection, Action::Disconnect)
    }
}
pub(crate) struct Worker {
    receiver: Receiver<Call>,
    status: Arc<AtomicU8>,
}
pub(crate) fn channel() -> (ControlClient, Worker) {
    let (sender, receiver) = mpsc::sync_channel(CAPACITY);
    let status = Arc::new(AtomicU8::new(0));
    (
        ControlClient {
            sender,
            status: Arc::clone(&status),
        },
        Worker { receiver, status },
    )
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.status.store(2, Ordering::Release);
    }
}
impl Worker {
    pub(crate) fn run(self, mut controls: FriendControls, stopping: &AtomicBool) {
        if !stopping.load(Ordering::Acquire) && controls.is_active() {
            self.status.store(1, Ordering::Release);
        }
        while !stopping.load(Ordering::Acquire) && controls.is_active() {
            let call = match self.receiver.recv_timeout(Duration::from_millis(50)) {
                Ok(call) => call,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let result = if stopping.load(Ordering::Acquire) || !controls.is_active() {
                Err(stopped())
            } else {
                match call.action {
                    Action::Heartbeat => controls
                        .heartbeat(&call.connection)
                        .map(|()| ControlReply::Heartbeat)
                        .map_err(crate::unix::runtime_error),
                    Action::Disconnect => Ok(ControlReply::Disconnected {
                        removed: controls.disconnect(&call.connection),
                    }),
                }
            };
            // A dropped reply is not a reason to repeat a heartbeat or any action.
            let _ = call.reply.send(result);
        }
        // Dropping the bounded receiver rejects all pending tickets. Presence is
        // owned by Sessions and is invalidated when that actor is dropped.
    }
}
#[cfg(test)]
pub(crate) mod tests;
