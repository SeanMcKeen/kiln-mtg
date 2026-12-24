use super::*;
use crate::{Error, client::Client, vault::SavedPeer};
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;

fn transport(cause: &Error) -> WorkspaceError {
    match cause {
        Error::Command(e) => e.clone(),
        Error::Invalid(message) => error(ErrorCode::InvalidTransition, message),
        _ => crate::transport_error(),
    }
}
fn fatal(cause: &Error) -> bool {
    !matches!(cause,Error::Command(e) if !matches!(e.code,ErrorCode::PermissionDenied|ErrorCode::VersionMismatch))
}
fn refresh<S: CredentialStore + 'static>(core: &Core, epoch: u64, session: &ProfileSession<S>) {
    if let Ok(row) = session.reference() {
        core.update(epoch, |s| {
            s.profile = Some(profile(&row));
            s.pending_move = row.current.is_some()
                && (row.staged.is_some()
                    || session
                        .peer()
                        .map(|peer| peer.pending_move().is_some())
                        .unwrap_or(true));
        });
    }
}
async fn stopped(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    let _ = cancel.changed().await;
}

async fn initialize<S: CredentialStore + 'static>(
    root: PathBuf,
    vault: Arc<Vault<S>>,
    core: &Core,
    epoch: u64,
    action: GuestStart,
) -> Result<Option<ProfileSession<S>>, WorkspaceError> {
    let mut session = match action {
        GuestStart::Join {
            info,
            approved_root_sha256,
            invitation,
        } => {
            SavedPeer::validate_input(&info, &approved_root_sha256, &invitation)
                .map_err(|e| storage(e.into()))?;
            let mut session = ProfileSession::create(&root, vault, &info).map_err(storage)?;
            refresh(core, epoch, &session);
            let result = session
                .prepare_initial(info, approved_root_sha256, invitation)
                .await;
            refresh(core, epoch, &session);
            result.map_err(storage)?;
            session
        }
        action => {
            let profile_id = match &action {
                GuestStart::Resume { profile_id }
                | GuestStart::RetryPreparation { profile_id, .. }
                | GuestStart::ReplacePin { profile_id, .. }
                | GuestStart::DiscardUnpublished { profile_id }
                | GuestStart::Forget { profile_id } => profile_id,
                GuestStart::Join { .. } => unreachable!(),
            };
            let id = CredentialId::parse(profile_id).map_err(|e| storage(e.into()))?;
            let mut session = ProfileSession::open(&root, vault, id).map_err(storage)?;
            refresh(core, epoch, &session);
            let result = match action {
                GuestStart::RetryPreparation {
                    info,
                    approved_root_sha256,
                    invitation,
                    ..
                } => {
                    session
                        .prepare_initial(info, approved_root_sha256, invitation)
                        .await
                }
                GuestStart::DiscardUnpublished { .. } => session.discard_unpublished().await,
                GuestStart::Forget { .. } => {
                    core.update(epoch, |s| s.phase = GuestPhase::Forgetting);
                    let result = session.forget().await;
                    if result.is_ok() {
                        core.update(epoch, |s| {
                            s.profile = None;
                            s.pending_move = false;
                            s.phase = GuestPhase::Disconnected;
                        });
                        return Ok(None);
                    }
                    result
                }
                GuestStart::ReplacePin {
                    info,
                    approved_root_sha256,
                    ..
                } => {
                    session.recover().await.map_err(storage)?;
                    session
                        .approve_replacement(info, approved_root_sha256)
                        .await
                }
                GuestStart::Resume { .. } => session.recover().await,
                GuestStart::Join { .. } => unreachable!(),
            };
            refresh(core, epoch, &session);
            result.map_err(storage)?;
            session
        }
    };
    session.cleanup_retired().await.map_err(storage)?;
    refresh(core, epoch, &session);
    Ok(Some(session))
}
async fn connect<S: CredentialStore + 'static>(
    session: &ProfileSession<S>,
) -> Result<(Client, FriendViewer, FriendLobbyView), Error> {
    let info = session
        .peer()
        .map_err(|_| Error::Invalid("saved profile recovery required"))?
        .pairing();
    let mut client = Client::connect(info).await?;
    let proof = session
        .published()
        .map_err(|_| Error::Invalid("saved profile publication required"))?;
    // Reconnect first recovers any committed membership, including a lost Join.
    // A bounded original Join retry cannot resurrect a revoked member: the host
    // retains reconnect-selector tombstones and rechecks the original invitation.
    let result = match client.reconnect_published(&proof).await {
        Ok(result) => result,
        Err(Error::Command(e)) if e.code == ErrorCode::PermissionDenied => {
            client.close().await;
            client = Client::connect(info).await?;
            client.join_published(&proof).await?
        }
        Err(error) => return Err(error),
    };
    let FriendWireResult::Joined { viewer, lobby } = result else {
        return Err(Error::Invalid("invalid guest membership acknowledgement"));
    };
    if lobby.session_id != info.session_id {
        return Err(Error::Invalid("guest session scope mismatch"));
    }
    Ok((client, viewer, lobby))
}
pub(super) async fn run<S: CredentialStore + 'static>(
    root: PathBuf,
    vault: Arc<Vault<S>>,
    core: Arc<Core>,
    epoch: u64,
    action: GuestStart,
    mut calls: mpsc::Receiver<Call>,
    lifecycle: (watch::Sender<bool>, watch::Receiver<bool>),
) {
    let (stop, mut cancel) = lifecycle;
    let prepared = tokio::select! {biased;_=stopped(&mut cancel)=>return,result=initialize(root,vault,&core,epoch,action)=>result};
    let mut session = match prepared {
        Ok(Some(session)) => session,
        Ok(None) => return,
        Err(error) => {
            core.failed(epoch, error);
            return;
        }
    };
    core.update(epoch, |s| s.phase = GuestPhase::Connecting);
    let connected =
        tokio::select! {biased;_=stopped(&mut cancel)=>return,result=connect(&session)=>result};
    let (client, viewer, lobby) = match connected {
        Ok(value) => value,
        Err(cause) => {
            core.failed(epoch, transport(&cause));
            return;
        }
    };
    core.update(epoch, |s| {
        s.phase = GuestPhase::Connected;
        s.connected = true;
        s.viewer = Some(viewer.clone());
        s.lobby = Some(lobby);
        s.error = None;
    });
    let client = Arc::new(AsyncMutex::new(client));
    let health = heartbeat(
        Arc::clone(&client),
        Arc::clone(&core),
        epoch,
        stop.clone(),
        cancel.clone(),
    );
    loop {
        let call = tokio::select! {biased;_=stopped(&mut cancel)=>break,call=calls.recv()=>{let Some(call)=call else{break};call}};
        if core.epoch.load(Ordering::Acquire) != epoch || *cancel.borrow() {
            break;
        }
        if matches!(
            &call.command,
            GuestCommand::Choose { .. }
                | GuestCommand::Concede { .. }
                | GuestCommand::RecoverMove {}
        ) {
            core.update(epoch, |s| s.pending_move = true);
        }
        let result = tokio::select! {biased;_=stopped(&mut cancel)=>break,result=execute(&mut session,&client,&viewer,call.command)=>result};
        refresh(&core, epoch, &session);
        let (result, disconnect) = match result {
            Ok(result) => (Ok(result), false),
            Err(Failure::Local(e)) => (Err(e), false),
            Err(Failure::Transport(cause)) => {
                let disconnect = fatal(&cause);
                (Err(transport(&cause)), disconnect)
            }
        };
        if let Ok(FriendWireResult::Lobby { lobby }) = &result {
            core.update(epoch, |s| s.lobby = Some(lobby.clone()));
        }
        let failure = result.as_ref().err().cloned();
        core.update(epoch, |s| s.error = failure);
        let _ = call.reply.send(result);
        if disconnect {
            let _ = stop.send(true);
            break;
        }
    }
    let _ = stop.send(true);
    health.abort();
    let _ = health.await;
    client.lock().await.close().await;
    core.update(epoch, |s| {
        s.connected = false;
        s.viewer = None;
        s.lobby = None;
        if s.phase != GuestPhase::Failed {
            s.phase = GuestPhase::Disconnected;
        }
    });
}
fn heartbeat(
    client: Arc<AsyncMutex<Client>>,
    core: Arc<Core>,
    epoch: u64,
    stop: watch::Sender<bool>,
    mut cancel: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(30));
        timer.tick().await;
        loop {
            tokio::select! {biased;_=stopped(&mut cancel)=>break,_=timer.tick()=>{}}
            let result = tokio::select! {biased;_=stopped(&mut cancel)=>break,result=async{client.lock().await.heartbeat().await}=>result};
            match result {
                Ok(FriendWireResult::Heartbeat {}) => {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_secs().into());
                    core.update(epoch, |s| s.last_heartbeat_unix = now);
                }
                result => {
                    let cause = result
                        .err()
                        .unwrap_or(Error::Invalid("invalid native heartbeat acknowledgement"));
                    core.failed(epoch, transport(&cause));
                    let _ = stop.send(true);
                    break;
                }
            }
        }
    })
}
enum Failure {
    Local(WorkspaceError),
    Transport(Error),
}
impl From<SessionError> for Failure {
    fn from(e: SessionError) -> Self {
        Self::Local(storage(e))
    }
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Transport(e)
    }
}
async fn pending<S: CredentialStore + 'static>(
    session: &mut ProfileSession<S>,
    client: &Arc<AsyncMutex<Client>>,
) -> Result<FriendWireResult, Failure> {
    if session.peer()?.pending_move().is_none() {
        return Err(Failure::Local(error(
            ErrorCode::InvalidTransition,
            "there is no saved pending action to recover",
        )));
    }
    let result = client
        .lock()
        .await
        .mutate_published(&session.published()?)
        .await;
    match result {
        Ok(FriendWireResult::Mutation { receipt }) => {
            session.acknowledge_move(receipt.clone()).await?;
            Ok(FriendWireResult::Mutation { receipt })
        }
        Ok(_) => Err(Error::Invalid("invalid original action acknowledgement").into()),
        Err(Error::Command(error)) => {
            // Only correlated server errors may prove rejection. Never convert a
            // local storage/transport failure into a definite server rejection.
            if !error.retryable
                && matches!(
                    error.code,
                    ErrorCode::ValidationFailed
                        | ErrorCode::RevisionConflict
                        | ErrorCode::StaleDecision
                        | ErrorCode::ControllerRequired
                        | ErrorCode::InvalidTransition
                )
            {
                session.reject_move(error.clone()).await?;
            }
            Err(Error::Command(error).into())
        }
        Err(error) => Err(error.into()),
    }
}
async fn execute<S: CredentialStore + 'static>(
    session: &mut ProfileSession<S>,
    client: &Arc<AsyncMutex<Client>>,
    viewer: &FriendViewer,
    command: GuestCommand,
) -> Result<FriendWireResult, Failure> {
    let sid = session.peer()?.pairing().session_id;
    let expected = match &command {
        GuestCommand::Lobby {} | GuestCommand::Ready { .. } => "lobby",
        GuestCommand::View {} => "view",
        GuestCommand::Options { .. } => "options",
        GuestCommand::Logs { .. } => "logs",
        _ => "mutation",
    };
    let result = match command {
        GuestCommand::Choose {
            expected_revision,
            decision_id,
            option,
        } => {
            if !matches!(viewer, FriendViewer::Seat { .. }) {
                return Err(Failure::Local(error(
                    ErrorCode::PermissionDenied,
                    "spectators cannot choose",
                )));
            }
            session
                .prepare_move(FriendMutationParams {
                    session_id: sid,
                    expected_revision,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                    input: FriendInput::Choose {
                        decision_id,
                        option,
                    },
                })
                .await?;
            return pending(session, client).await;
        }
        GuestCommand::Concede { expected_revision } => {
            if !matches!(viewer, FriendViewer::Seat { .. }) {
                return Err(Failure::Local(error(
                    ErrorCode::PermissionDenied,
                    "spectators cannot concede",
                )));
            }
            session
                .prepare_move(FriendMutationParams {
                    session_id: sid,
                    expected_revision,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                    input: FriendInput::Concede {},
                })
                .await?;
            return pending(session, client).await;
        }
        GuestCommand::RecoverMove {} => return pending(session, client).await,
        GuestCommand::Lobby {} => client.lock().await.lobby().await?,
        GuestCommand::Ready {
            expected_lobby_revision,
            ready,
        } => {
            client
                .lock()
                .await
                .ready(expected_lobby_revision, ready)
                .await?
        }
        GuestCommand::View {} => client.lock().await.view().await?,
        GuestCommand::Options {
            expected_revision,
            decision_id,
            offset,
            page_size,
            search,
            number,
            group,
            reference,
        } => {
            client
                .lock()
                .await
                .options(FriendOptionsParams {
                    session_id: sid,
                    expected_revision,
                    decision_id,
                    offset,
                    page_size,
                    search,
                    number,
                    group,
                    reference,
                })
                .await?
        }
        GuestCommand::Logs {
            cursor,
            page_size,
            search,
        } => {
            client
                .lock()
                .await
                .logs(FriendLogsParams {
                    session_id: sid,
                    cursor,
                    page_size,
                    search,
                })
                .await?
        }
    };
    let valid = match (expected, &result) {
        ("lobby", FriendWireResult::Lobby { lobby }) => lobby.session_id == sid,
        ("view", FriendWireResult::View { view }) => {
            view.session_id == sid && &view.viewer == viewer
        }
        ("options", FriendWireResult::Options { options }) => options.session_id == sid,
        ("logs", FriendWireResult::Logs { logs }) => {
            logs.session_id == sid && &logs.viewer == viewer
        }
        _ => false,
    };
    if !valid {
        return Err(Error::Invalid("guest response kind or scope mismatch").into());
    }
    Ok(result)
}
