use super::*;
use crate::{
    friend_controls::{ControlClient, ControlReply, ControlTicket},
    friend_data::{FriendCommand, FriendReply, FriendTicket},
};
use futures_util::{SinkExt, StreamExt};
use kiln_runtime::sessions::friends::{FriendConnection, FriendToken};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
        http::{
            StatusCode,
            header::{ORIGIN, SEC_WEBSOCKET_PROTOCOL},
        },
        protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
    },
};
type Socket = WebSocketStream<tokio_rustls::server::TlsStream<TcpStream>>;
pub(super) struct Context {
    pub info: FriendHostingInfo,
    pub identity: EngineIdentity,
    pub data: FriendClient,
    pub stop: Arc<AtomicBool>,
    pub tls: tokio_rustls::TlsAcceptor,
}
pub(super) async fn listen(listener: TcpListener, context: Arc<Context>) {
    let connections = Arc::new(Semaphore::new(32));
    let handshakes = Arc::new(Semaphore::new(8));
    let mut tasks = JoinSet::new();
    let mut check = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            _=check.tick()=>{if context.stop.load(Ordering::Acquire)||!context.data.is_ready(){break;}},
            accepted=listener.accept()=>{
                let Ok((stream,_))=accepted else{break};let Ok(connection)=Arc::clone(&connections).try_acquire_owned()else{drop(stream);continue};let Ok(handshake)=Arc::clone(&handshakes).try_acquire_owned()else{drop(stream);continue};let context=Arc::clone(&context);
                tasks.spawn(async move{let _connection=connection;let _=serve(stream,context,handshake).await;});
            },
            _=tasks.join_next(),if !tasks.is_empty()=>{},
        }
    }
    context.stop.store(true, Ordering::Release);
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}
struct SocketGuard {
    connection: Option<Arc<FriendConnection>>,
    stop: Arc<AtomicBool>,
    controls: ControlClient,
}
impl Drop for SocketGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(connection) = self.connection.take() {
            let _ = self.controls.disconnect(connection);
        }
    }
}
struct PendingData {
    ticket: FriendTicket,
    id: String,
    seq: U64,
}
struct PendingControl {
    ticket: ControlTicket,
    id: String,
    seq: U64,
}
async fn wait_data(pending: &mut Option<PendingData>) -> Result<FriendReply, WorkspaceError> {
    match pending {
        Some(p) => p.ticket.receive().await,
        None => std::future::pending().await,
    }
}
async fn wait_control(
    pending: &mut Option<PendingControl>,
) -> Result<ControlReply, WorkspaceError> {
    match pending {
        Some(p) => p.ticket.receive().await,
        None => std::future::pending().await,
    }
}
fn error(code: ErrorCode, text: &str) -> WorkspaceError {
    WorkspaceError::new(code, text)
}
fn busy() -> WorkspaceError {
    let mut e = error(
        ErrorCode::ResourceLimit,
        "a friend request is already pending; retain its key and retry with bounded backoff",
    );
    e.retryable = true;
    e
}
fn response(
    id: String,
    seq: U64,
    result: Result<FriendWireResult, WorkspaceError>,
) -> FriendWireResponse {
    match result {
        Ok(result) => FriendWireResponse::Success {
            protocol: FriendWireProtocol::V1,
            request_id: id,
            seq,
            result,
        },
        Err(error) => FriendWireResponse::Error {
            protocol: FriendWireProtocol::V1,
            request_id: id,
            seq,
            error,
        },
    }
}
async fn send(
    socket: &mut Socket,
    id: String,
    seq: U64,
    result: Result<FriendWireResult, WorkspaceError>,
) -> Result<(), ()> {
    let mut data = serde_json::to_string(&response(id.clone(), seq, result)).map_err(|_| ())?;
    if data.len() > FRIEND_RESPONSE_BYTES {
        data = serde_json::to_string(&response(
            id,
            seq,
            Err(error(
                ErrorCode::ResourceLimit,
                "friend response exceeds message limit; narrow the query",
            )),
        ))
        .map_err(|_| ())?;
    }
    timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(data.into())),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}
async fn close(socket: &mut Socket, code: CloseCode, reason: &'static str) {
    let _ = timeout(
        Duration::from_secs(1),
        socket.close(Some(CloseFrame {
            code,
            reason: reason.into(),
        })),
    )
    .await;
}
async fn serve(
    stream: TcpStream,
    context: Arc<Context>,
    handshake: OwnedSemaphorePermit,
) -> Result<(), ()> {
    stream.set_nodelay(true).map_err(|_| ())?;
    let stream = timeout(Duration::from_secs(5), context.tls.accept(stream))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
    if stream.get_ref().1.alpn_protocol() != Some(b"http/1.1".as_slice()) {
        return Err(());
    }
    // Tungstenite requires this concrete HTTP error response in its callback trait.
    #[allow(clippy::result_large_err)]
    let callback = |request: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        if request.uri().path() != FRIEND_WS_PATH
            || request.uri().query().is_some()
            || request.headers().contains_key(ORIGIN)
            || request
                .headers()
                .get(SEC_WEBSOCKET_PROTOCOL)
                .and_then(|v| v.to_str().ok())
                != Some(FRIEND_WS_PROTOCOL)
        {
            let mut rejected =
                ErrorResponse::new(Some("unsupported private friend handshake".into()));
            *rejected.status_mut() = StatusCode::FORBIDDEN;
            return Err(rejected);
        }
        response.headers_mut().insert(
            SEC_WEBSOCKET_PROTOCOL,
            FRIEND_WS_PROTOCOL
                .parse()
                .map_err(|_| ErrorResponse::new(None))?,
        );
        Ok(response)
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(16384)
        .max_write_buffer_size(FRIEND_RESPONSE_BYTES + 32768)
        .max_message_size(Some(FRIEND_REQUEST_BYTES))
        .max_frame_size(Some(FRIEND_REQUEST_BYTES))
        .accept_unmasked_frames(false);
    let mut socket = timeout(
        Duration::from_secs(5),
        tokio_tungstenite::accept_hdr_async_with_config(stream, callback, Some(config)),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;
    let mut guard = SocketGuard {
        connection: None,
        stop: Arc::new(AtomicBool::new(false)),
        controls: context.data.controls().clone(),
    };
    let mut unauthenticated = Some(handshake);
    let mut hello = false;
    let mut next_seq = 1u64;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut data: Option<PendingData> = None;
    let mut control: Option<PendingControl> = None;
    let mut check = tokio::time::interval(Duration::from_millis(250));
    let mut window = Instant::now();
    let mut frames = 0u32;
    let mut last_heartbeat = Instant::now();
    loop {
        tokio::select! {
            _=check.tick()=>{
                if context.stop.load(Ordering::Acquire)||!context.data.is_ready(){break;}
                if guard.connection.is_none()&&Instant::now()>=deadline{close(&mut socket,CloseCode::Policy,"join deadline").await;break;}
                if guard.connection.is_some()&&last_heartbeat.elapsed()>=Duration::from_secs(90)&&control.is_none(){close(&mut socket,CloseCode::Policy,"heartbeat expired").await;break;}
            },
            result=wait_data(&mut data)=>{
                let pending=data.take().expect("pending data");let result=match result{
                    Ok(FriendReply::Connected{connection,viewer,lobby})=>{
                        if lobby.session_id!=context.info.session_id{return Err(())}guard.connection=Some(connection);unauthenticated.take();last_heartbeat=Instant::now();Ok(FriendWireResult::Joined{viewer,lobby})
                    },
                    Ok(FriendReply::Lobby(lobby))=>Ok(FriendWireResult::Lobby{lobby}),
                    Ok(FriendReply::View(view))=>Ok(FriendWireResult::View{view}),
                    Ok(FriendReply::Options(options))=>Ok(FriendWireResult::Options{options:*options}),
                    Ok(FriendReply::Logs(logs))=>Ok(FriendWireResult::Logs{logs}),
                    Ok(FriendReply::Mutation(receipt))=>Ok(FriendWireResult::Mutation{receipt}),
                    Err(error)=>Err(error),
                };let denied=result.as_ref().err().is_some_and(|e|e.code==ErrorCode::PermissionDenied);send(&mut socket,pending.id,pending.seq,result).await?;if denied{break;}
            },
            result=wait_control(&mut control)=>{
                let pending=control.take().expect("pending control");let result=match result{Ok(ControlReply::Heartbeat)=>{last_heartbeat=Instant::now();Ok(FriendWireResult::Heartbeat{})},Ok(_)=>return Err(()),Err(error)=>Err(error)};
                let denied=result.as_ref().err().is_some_and(|e|!e.retryable);send(&mut socket,pending.id,pending.seq,result).await?;if denied{break;}
            },
            message=socket.next()=>{
                let Some(Ok(message))=message else{break};
                if context.stop.load(Ordering::Acquire)||!context.data.is_ready(){break;}
                if window.elapsed()>=Duration::from_secs(1){window=Instant::now();frames=0;}frames+=1;if frames>32{close(&mut socket,CloseCode::Policy,"request rate limit").await;break;}
                let text=match message{Message::Text(text)=>text,Message::Ping(_)=>{timeout(Duration::from_secs(5),socket.flush()).await.map_err(|_|())?.map_err(|_|())?;continue},Message::Pong(_)=>continue,Message::Close(_)=>break,_=>{close(&mut socket,CloseCode::Unsupported,"text frames required").await;break;}};
                let Ok(request)=decode_friend_request(text.as_bytes()) else {close(&mut socket,CloseCode::Policy,"invalid friend request").await;break;};
                let id=request.request_id().to_owned();let seq=request.seq();if seq.0!=next_seq{close(&mut socket,CloseCode::Policy,"invalid request sequence").await;break;}let Some(next)=next_seq.checked_add(1)else{break};next_seq=next;
                if let FriendWireRequest::Hello{..}=request{
                    if hello{send(&mut socket,id,seq,Err(error(ErrorCode::InvalidTransition,"greeting already acknowledged"))).await?;continue;}
                    hello=true;let greeting=FriendWireHello{session_id:context.info.session_id,identity:context.identity.clone(),root_sha256:context.info.root_sha256.clone(),request_bytes:(FRIEND_REQUEST_BYTES as u64).into(),response_bytes:(FRIEND_RESPONSE_BYTES as u64).into(),heartbeat_seconds:30,lease_seconds:90};send(&mut socket,id,seq,Ok(FriendWireResult::Hello{hello:greeting})).await?;continue;
                }
                if !hello{close(&mut socket,CloseCode::Policy,"greeting required").await;break;}
                if let FriendWireRequest::Heartbeat{..}=request{
                    let Some(connection)=guard.connection.as_ref()else{send(&mut socket,id,seq,Err(error(ErrorCode::ControllerRequired,"join acknowledgement required"))).await?;continue;};
                    if control.is_some(){send(&mut socket,id,seq,Err(busy())).await?;continue;}
                    match guard.controls.heartbeat(Arc::clone(connection)){Ok(ticket)=>control=Some(PendingControl{ticket,id,seq}),Err(error)=>{send(&mut socket,id,seq,Err(error)).await?;}}continue;
                }
                if data.is_some(){send(&mut socket,id,seq,Err(busy())).await?;continue;}
                let command=match command(request,guard.connection.as_ref(),context.info.session_id){Ok(command)=>command,Err(error)=>{send(&mut socket,id,seq,Err(error)).await?;continue;}};
                match context.data.request_scoped(command,Arc::clone(&guard.stop),Arc::clone(&context.stop)){Ok(ticket)=>data=Some(PendingData{ticket,id,seq}),Err(error)=>{send(&mut socket,id,seq,Err(error)).await?;}}
            }
        }
    }
    Ok(())
}
fn command(
    request: FriendWireRequest,
    connection: Option<&Arc<FriendConnection>>,
    session_id: Id,
) -> Result<FriendCommand, WorkspaceError> {
    let denied = || {
        error(
            ErrorCode::PermissionDenied,
            "friend request is unavailable for this connection/session",
        )
    };
    match request {
        FriendWireRequest::Join { params, .. } if connection.is_none() => Ok(FriendCommand::Join {
            session_id,
            invitation: FriendToken::parse_secret(params.invitation.expose_secret())
                .map_err(|_| denied())?,
            reconnect: FriendToken::parse_secret(params.reconnect.expose_secret())
                .map_err(|_| denied())?,
            protocol: FRIEND_WIRE_VERSION.into(),
            identity: params.identity,
        }),
        FriendWireRequest::Reconnect { params, .. } if connection.is_none() => {
            Ok(FriendCommand::Reconnect {
                session_id,
                token: FriendToken::parse_secret(params.reconnect.expose_secret())
                    .map_err(|_| denied())?,
                protocol: FRIEND_WIRE_VERSION.into(),
                identity: params.identity,
            })
        }
        request => {
            let connection = Arc::clone(connection.ok_or_else(denied)?);
            match request {
                FriendWireRequest::Lobby { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::Lobby {
                        connection,
                        session_id,
                    })
                }
                FriendWireRequest::View { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::View { connection, params })
                }
                FriendWireRequest::Options { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::Options { connection, params })
                }
                FriendWireRequest::Logs { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::Logs { connection, params })
                }
                FriendWireRequest::Ready { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::Ready { connection, params })
                }
                FriendWireRequest::Mutate { params, .. } if params.session_id == session_id => {
                    Ok(FriendCommand::Mutate { connection, params })
                }
                _ => Err(denied()),
            }
        }
    }
}
