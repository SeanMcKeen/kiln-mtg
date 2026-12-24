//! Typed server-side friend data path. No owner Request, wire decoder or listener.
use crate::{
    friend_controls::ControlClient,
    unix::{PlayCall, admit_play, runtime_error},
};
use kiln_protocol::workspace::*;
use kiln_runtime::{
    Workspace,
    sessions::{
        Sessions,
        friends::{FriendActivity, FriendConnection, FriendRole, FriendToken},
    },
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering},
    mpsc::{self, SyncSender},
};

/// A future TLS handler constructs commands with its own server-held connection.
/// There is no owner command, arbitrary-seat input, policy or credential override.
pub enum FriendCommand {
    Join {
        session_id: Id,
        invitation: FriendToken,
        reconnect: FriendToken,
        protocol: String,
        identity: EngineIdentity,
    },
    Reconnect {
        session_id: Id,
        token: FriendToken,
        protocol: String,
        identity: EngineIdentity,
    },
    Lobby {
        connection: Arc<FriendConnection>,
        session_id: Id,
    },
    View {
        connection: Arc<FriendConnection>,
        params: FriendViewParams,
    },
    Options {
        connection: Arc<FriendConnection>,
        params: FriendOptionsParams,
    },
    Logs {
        connection: Arc<FriendConnection>,
        params: FriendLogsParams,
    },
    Ready {
        connection: Arc<FriendConnection>,
        params: FriendReadyParams,
    },
    Mutate {
        connection: Arc<FriendConnection>,
        params: FriendMutationParams,
    },
}
impl std::fmt::Debug for FriendCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendCommand([REDACTED])")
    }
}
/// Never serialize the connection variant. Only its safe viewer/lobby DTOs are
/// eligible for a handshake reply; retain the opaque Arc on that TLS socket.
pub enum FriendReply {
    Connected {
        connection: Arc<FriendConnection>,
        viewer: FriendViewer,
        lobby: FriendLobbyView,
    },
    Lobby(FriendLobbyView),
    View(Box<FriendView>),
    Options(Box<FriendOptions>),
    Logs(FriendLogsPage),
    Mutation(FriendMutationReceipt),
}
impl std::fmt::Debug for FriendReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendReply([REDACTED])")
    }
}
type Reply = std::result::Result<FriendReply, WorkspaceError>;
#[derive(Clone)]
pub struct FriendClient {
    sender: SyncSender<PlayCall>,
    pending: Arc<AtomicU32>,
    state: Arc<State>,
}
impl std::fmt::Debug for FriendClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendClient([HOST DATA QUEUE])")
    }
}
pub struct FriendTicket {
    receiver: Option<tokio::sync::oneshot::Receiver<Reply>>,
}
impl std::fmt::Debug for FriendTicket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendTicket([HOST DATA REPLY])")
    }
}
fn cancelled() -> WorkspaceError {
    WorkspaceError::new(
        ErrorCode::OperationCancelled,
        "friend actor/control worker unavailable; reconnect",
    )
}
fn busy(text: &str) -> WorkspaceError {
    let mut e = WorkspaceError::new(ErrorCode::ResourceLimit, text);
    e.retryable = true;
    e
}
pub(crate) struct State {
    actor: AtomicU8,
    activity: Mutex<Option<FriendActivity>>,
    stopping: Arc<AtomicBool>,
    controls: ControlClient,
}
pub(crate) struct ActorGuard {
    state: Arc<State>,
}
impl Drop for ActorGuard {
    fn drop(&mut self) {
        self.state.actor.store(2, Ordering::Release);
        if let Ok(mut activity) = self.state.activity.lock() {
            *activity = None;
        }
    }
}
impl State {
    fn check(&self) -> std::result::Result<(), WorkspaceError> {
        if self.stopping.load(Ordering::Acquire)
            || self.controls.is_stopped()
            || self.actor.load(Ordering::Acquire) == 2
        {
            return Err(cancelled());
        }
        if self.actor.load(Ordering::Acquire) != 1 || !self.controls.is_running() {
            return Err(busy(
                "friend actor/control worker is starting; retry with bounded backoff",
            ));
        }
        Ok(())
    }
    pub(crate) fn attach(self: &Arc<Self>, activity: FriendActivity) -> ActorGuard {
        if let Ok(mut slot) = self.activity.lock() {
            *slot = Some(activity);
            self.actor.store(1, Ordering::Release);
        } else {
            self.actor.store(2, Ordering::Release);
        }
        ActorGuard {
            state: Arc::clone(self),
        }
    }
}
pub(crate) fn client(
    sender: SyncSender<PlayCall>,
    pending: Arc<AtomicU32>,
    stopping: Arc<AtomicBool>,
    controls: ControlClient,
) -> (FriendClient, Arc<State>) {
    let state = Arc::new(State {
        actor: AtomicU8::new(0),
        activity: Mutex::new(None),
        stopping,
        controls,
    });
    (
        FriendClient {
            sender,
            pending,
            state: Arc::clone(&state),
        },
        state,
    )
}
impl FriendClient {
    pub(crate) fn check_ready(&self) -> std::result::Result<(), WorkspaceError> {
        self.state.check()
    }

    pub fn is_ready(&self) -> bool {
        self.state.check().is_ok()
    }
    /// Idle accounting only; stale revoked leases can persist until the bounded
    /// heartbeat TTL, but cannot authorize data or input.
    pub fn active_connections(&self) -> usize {
        self.state
            .activity
            .lock()
            .ok()
            .and_then(|a| a.as_ref().map(FriendActivity::active_count))
            .unwrap_or(0)
    }
    pub fn request(
        &self,
        command: FriendCommand,
    ) -> std::result::Result<FriendTicket, WorkspaceError> {
        self.enqueue(command, None)
    }
    pub(crate) fn controls(&self) -> &ControlClient {
        &self.state.controls
    }
    pub(crate) fn request_scoped(
        &self,
        command: FriendCommand,
        socket_stop: Arc<AtomicBool>,
        room_stop: Arc<AtomicBool>,
    ) -> std::result::Result<FriendTicket, WorkspaceError> {
        self.enqueue(command, Some((socket_stop, room_stop)))
    }
    fn enqueue(
        &self,
        command: FriendCommand,
        cancellation: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
    ) -> std::result::Result<FriendTicket, WorkspaceError> {
        self.state.check()?;
        if cancellation.as_ref().is_some_and(|(socket, room)| {
            socket.load(Ordering::Acquire) || room.load(Ordering::Acquire)
        }) {
            return Err(cancelled());
        }
        let (reply, receiver) = tokio::sync::oneshot::channel();
        let call = Call {
            command,
            reply,
            state: Arc::clone(&self.state),
            cancellation,
        };
        match self
            .sender
            .try_send(PlayCall::friend(call, Arc::clone(&self.pending)))
        {
            Ok(()) => Ok(FriendTicket {
                receiver: Some(receiver),
            }),
            Err(mpsc::TrySendError::Full(_)) => Err(busy(
                "native play queue is full; retain the original request and retry with bounded backoff",
            )),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(cancelled()),
        }
    }
}
impl FriendTicket {
    /// Cancellation-safe while borrowed: dropping this future preserves the ticket.
    pub async fn receive(&mut self) -> std::result::Result<FriendReply, WorkspaceError> {
        let receiver = self.receiver.as_mut().ok_or_else(|| {
            WorkspaceError::new(ErrorCode::InvalidTransition, "reply already consumed")
        })?;
        let result = receiver.await;
        self.receiver = None;
        result.map_err(|_| cancelled())?
    }

    pub fn poll(&mut self) -> std::result::Result<Option<FriendReply>, WorkspaceError> {
        let receiver = self.receiver.as_mut().ok_or_else(|| {
            WorkspaceError::new(
                ErrorCode::InvalidTransition,
                "friend reply already consumed",
            )
        })?;
        match receiver.try_recv() {
            Ok(result) => {
                self.receiver = None;
                result.map(Some)
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Ok(None),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.receiver = None;
                Err(cancelled())
            }
        }
    }
}
pub(crate) struct Call {
    command: FriendCommand,
    reply: tokio::sync::oneshot::Sender<Reply>,
    state: Arc<State>,
    cancellation: Option<(Arc<AtomicBool>, Arc<AtomicBool>)>,
}
impl Call {
    pub(crate) fn reject(self, error: WorkspaceError) {
        let _ = self.reply.send(Err(error));
    }
    pub(crate) fn process(self, sessions: &mut Sessions<'_>, workspace: &Workspace) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.state.check()?;
            if self.cancellation.as_ref().is_some_and(|(socket, room)| {
                socket.load(Ordering::Acquire) || room.load(Ordering::Acquire)
            }) {
                return Err(cancelled());
            }
            let _lease = admit_play(
                workspace.workers(),
                self.state.stopping.load(Ordering::Acquire),
            )?;
            dispatch(sessions, self.command).map_err(runtime_error)
        }))
        .unwrap_or_else(|_| {
            sessions.discard_cached();
            Err(WorkspaceError::new(
                ErrorCode::Internal,
                "friend actor failed; retain the original request/credentials for recovery",
            ))
        });
        let _ = self.reply.send(result);
    }
}
fn connected(
    sessions: &mut Sessions<'_>,
    principal: &kiln_runtime::sessions::friends::FriendPrincipal,
    connection: FriendConnection,
) -> kiln_runtime::Result<FriendReply> {
    let role = sessions.authorize_friend(principal, principal.session_id())?;
    let viewer = match role {
        FriendRole::Seat {
            seat,
            assignment_revision,
        } => FriendViewer::Seat {
            seat,
            assignment_revision,
        },
        FriendRole::Spectator => FriendViewer::Spectator {},
    };
    let connection = Arc::new(connection);
    let lobby = sessions.lobby_connected_friend(&connection, principal.session_id())?;
    Ok(FriendReply::Connected {
        connection,
        viewer,
        lobby,
    })
}
fn dispatch(
    sessions: &mut Sessions<'_>,
    command: FriendCommand,
) -> kiln_runtime::Result<FriendReply> {
    match command {
        FriendCommand::Join {
            session_id,
            invitation,
            reconnect,
            protocol,
            identity,
        } => {
            let (p, c) = sessions.join_connected_friend_for_session(
                session_id,
                &invitation,
                &reconnect,
                &protocol,
                &identity,
            )?;
            connected(sessions, &p, c)
        }
        FriendCommand::Reconnect {
            session_id,
            token,
            protocol,
            identity,
        } => {
            let p =
                sessions.reconnect_friend_for_session(session_id, &token, &protocol, &identity)?;
            let c = sessions.connect_friend(&p)?;
            connected(sessions, &p, c)
        }
        FriendCommand::Lobby {
            connection,
            session_id,
        } => sessions
            .lobby_connected_friend(&connection, session_id)
            .map(FriendReply::Lobby),
        FriendCommand::View { connection, params } => sessions
            .view_connected_friend(&connection, &params)
            .map(|v| FriendReply::View(Box::new(v))),
        FriendCommand::Options { connection, params } => sessions
            .options_connected_friend(&connection, &params)
            .map(|v| FriendReply::Options(Box::new(v))),
        FriendCommand::Logs { connection, params } => sessions
            .logs_connected_friend(&connection, &params)
            .map(FriendReply::Logs),
        FriendCommand::Ready { connection, params } => sessions
            .ready_friend(&connection, &params)
            .map(FriendReply::Lobby),
        FriendCommand::Mutate { connection, params } => sessions
            .mutate_connected_friend(&connection, &params)
            .map(FriendReply::Mutation),
    }
}
#[cfg(test)]
mod tests;
