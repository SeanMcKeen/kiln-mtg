//! Native WSS client. Pairing input must come from an approved trusted channel.
//! Reconnect credentials must be durably saved before calling join; no API fallback.
use crate::{Error, Result, tls};
use futures_util::{SinkExt, StreamExt};
use kiln_protocol::workspace::*;
use std::net::SocketAddr;
use tokio::{
    net::TcpStream,
    time::{Duration, Instant, timeout, timeout_at},
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message, client::IntoClientRequest, http::header::SEC_WEBSOCKET_PROTOCOL,
        protocol::WebSocketConfig,
    },
};
pub struct Client {
    socket: WebSocketStream<TlsStream<TcpStream>>,
    hello: FriendWireHello,
    next_seq: u64,
    usable: bool,
    joined: bool,
}
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendClient([CONNECTION REDACTED])")
    }
}
impl Client {
    pub async fn connect(info: &FriendHostingInfo) -> Result<Self> {
        let address: SocketAddr = info
            .address
            .parse()
            .map_err(|_| Error::Invalid("invalid direct host address"))?;
        tls::validate_address(address)?;
        if address.port() == 0 {
            return Err(Error::Invalid("host port is unavailable"));
        }
        let config = tls::client_config(&info.root_certificate, &info.root_sha256)?;
        let stream = timeout(Duration::from_secs(5), TcpStream::connect(address))
            .await
            .map_err(|_| Error::Invalid("host connection timed out"))??;
        stream.set_nodelay(true)?;
        let name = rustls::pki_types::ServerName::IpAddress(address.ip().into());
        let stream = timeout(
            Duration::from_secs(5),
            TlsConnector::from(config).connect(name, stream),
        )
        .await
        .map_err(|_| Error::Invalid("host TLS handshake timed out"))??;
        if stream.get_ref().1.alpn_protocol() != Some(b"http/1.1".as_slice()) {
            return Err(Error::Invalid("host TLS application protocol mismatch"));
        }
        let mut request = format!("wss://{address}{FRIEND_WS_PATH}").into_client_request()?;
        request.headers_mut().insert(
            SEC_WEBSOCKET_PROTOCOL,
            FRIEND_WS_PROTOCOL
                .parse()
                .map_err(|_| Error::Invalid("WebSocket protocol unavailable"))?,
        );
        let config = WebSocketConfig::default()
            .read_buffer_size(8192)
            .write_buffer_size(16384)
            .max_write_buffer_size(FRIEND_REQUEST_BYTES + 32768)
            .max_message_size(Some(FRIEND_RESPONSE_BYTES))
            .max_frame_size(Some(FRIEND_RESPONSE_BYTES));
        let (socket, response) = timeout(
            Duration::from_secs(5),
            tokio_tungstenite::client_async_with_config(request, stream, Some(config)),
        )
        .await
        .map_err(|_| Error::Invalid("host WebSocket handshake timed out"))??;
        if response
            .headers()
            .get(SEC_WEBSOCKET_PROTOCOL)
            .and_then(|v| v.to_str().ok())
            != Some(FRIEND_WS_PROTOCOL)
        {
            return Err(Error::Invalid("host WebSocket subprotocol mismatch"));
        }
        let placeholder = FriendWireHello {
            session_id: info.session_id,
            identity: EngineIdentity {
                engine_version: String::new(),
                build_hash: String::new(),
                card_db_hash: String::new(),
                pool_hash: String::new(),
            },
            root_sha256: info.root_sha256.clone(),
            request_bytes: 0.into(),
            response_bytes: 0.into(),
            heartbeat_seconds: 0,
            lease_seconds: 0,
        };
        let mut client = Self {
            socket,
            hello: placeholder,
            next_seq: 1,
            usable: true,
            joined: false,
        };
        let (request_id, seq) = client.frame();
        let result = client
            .exchange(FriendWireRequest::Hello {
                protocol: FriendWireProtocol::V1,
                request_id,
                seq,
                params: FriendEmptyParams {},
            })
            .await?;
        let FriendWireResult::Hello { hello } = result else {
            return Err(Error::Invalid("invalid host greeting"));
        };
        if hello.session_id != info.session_id
            || hello.root_sha256 != info.root_sha256
            || hello.request_bytes.0 != FRIEND_REQUEST_BYTES as u64
            || hello.response_bytes.0 != FRIEND_RESPONSE_BYTES as u64
            || hello.heartbeat_seconds != 30
            || hello.lease_seconds != 90
        {
            return Err(Error::Invalid(
                "host greeting does not match approved pairing",
            ));
        }
        client.hello = hello;
        Ok(client)
    }
    pub fn hello(&self) -> &FriendWireHello {
        &self.hello
    }
    fn saved_scope(&self, peer: &crate::vault::SavedPeer) -> Result<()> {
        if self.hello.session_id != peer.pairing().session_id
            || self.hello.root_sha256 != peer.pairing().root_sha256
        {
            return Err(Error::Invalid(
                "saved credentials do not match the approved host and session",
            ));
        }
        Ok(())
    }
    /// Native UI path: proof exists only after a validated credential read-back.
    pub async fn join_saved(&mut self, peer: &crate::vault::SavedPeer) -> Result<FriendWireResult> {
        self.saved_scope(peer)?;
        self.join(peer.invitation(), peer.reconnect()).await
    }
    pub async fn reconnect_saved(
        &mut self,
        peer: &crate::vault::SavedPeer,
    ) -> Result<FriendWireResult> {
        self.saved_scope(peer)?;
        self.reconnect(peer.reconnect()).await
    }
    #[cfg(feature = "profiles")]
    pub async fn join_published(
        &mut self,
        peer: &crate::profiles::PublishedPeer<'_>,
    ) -> Result<FriendWireResult> {
        self.join_saved(peer.peer()).await
    }
    #[cfg(feature = "profiles")]
    pub async fn reconnect_published(
        &mut self,
        peer: &crate::profiles::PublishedPeer<'_>,
    ) -> Result<FriendWireResult> {
        self.reconnect_saved(peer.peer()).await
    }
    /// Send only the exact pending request in a read-back and published OS record.
    #[cfg(feature = "profiles")]
    pub async fn mutate_published(
        &mut self,
        proof: &crate::profiles::PublishedPeer<'_>,
    ) -> Result<FriendWireResult> {
        let peer = proof.peer();
        self.saved_scope(peer)?;
        let request = peer
            .pending_move()
            .ok_or(Error::Invalid("no saved pending friend action"))?;
        self.mutate(request.clone()).await
    }
    fn frame(&self) -> (String, U64) {
        (uuid::Uuid::new_v4().to_string(), self.next_seq.into())
    }
    async fn exchange(&mut self, request: FriendWireRequest) -> Result<FriendWireResult> {
        if !self.usable {
            return Err(Error::Invalid(
                "connection outcome uncertain; reconnect with the original credentials and request key",
            ));
        }
        let next = self
            .next_seq
            .checked_add(1)
            .ok_or(Error::Invalid("connection sequence exhausted"))?;
        let data = serde_json::to_string(&request)
            .map_err(|_| Error::Invalid("friend request encoding failed"))?;
        if data.len() > FRIEND_REQUEST_BYTES {
            return Err(Error::Invalid("friend request exceeds message limit"));
        }
        self.usable = false;
        timeout(
            Duration::from_secs(5),
            self.socket.send(Message::Text(data.into())),
        )
        .await
        .map_err(|_| Error::Invalid("friend write timed out; retain original request key"))??;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let message = timeout_at(deadline, self.socket.next())
                .await
                .map_err(|_| Error::Invalid("friend reply timed out; retain original request key"))?
                .ok_or(Error::Invalid(
                    "friend connection closed; retain original request key",
                ))??;
            match message {
                Message::Text(text) => {
                    if text.len() > FRIEND_RESPONSE_BYTES {
                        return Err(Error::Invalid("friend response exceeds message limit"));
                    }
                    let response: FriendWireResponse = serde_json::from_str(&text)
                        .map_err(|_| Error::Invalid("invalid friend response"))?;
                    if response.request_id() != request.request_id()
                        || response.seq() != request.seq()
                    {
                        return Err(Error::Invalid("friend reply identity mismatch"));
                    }
                    self.next_seq = next;
                    self.usable = true;
                    return match response {
                        FriendWireResponse::Success { result, .. } => Ok(result),
                        FriendWireResponse::Error { error, .. } => Err(Error::Command(error)),
                    };
                }
                Message::Ping(_) => {
                    timeout_at(deadline, self.socket.flush())
                        .await
                        .map_err(|_| Error::Invalid("friend write timed out"))??;
                }
                Message::Pong(_) => {}
                _ => {
                    return Err(Error::Invalid(
                        "friend connection closed or sent unsupported data",
                    ));
                }
            }
        }
    }
    /// The caller must save reconnect in an OS credential store BEFORE this call.
    pub async fn join(
        &mut self,
        invitation: &FriendSecret,
        reconnect: &FriendSecret,
    ) -> Result<FriendWireResult> {
        if self.joined {
            return Err(Error::Invalid(
                "already joined; open a new connection to change membership",
            ));
        }
        let (request_id, seq) = self.frame();
        let result = self
            .exchange(FriendWireRequest::Join {
                protocol: FriendWireProtocol::V1,
                request_id,
                seq,
                params: FriendJoinParams {
                    invitation: invitation.clone(),
                    reconnect: reconnect.clone(),
                    identity: self.hello.identity.clone(),
                },
            })
            .await?;
        if !matches!(result, FriendWireResult::Joined { .. }) {
            self.usable = false;
            return Err(Error::Invalid("invalid join reply"));
        }
        self.joined = true;
        Ok(result)
    }
    pub async fn reconnect(&mut self, reconnect: &FriendSecret) -> Result<FriendWireResult> {
        if self.joined {
            return Err(Error::Invalid("already joined"));
        }
        let (request_id, seq) = self.frame();
        let result = self
            .exchange(FriendWireRequest::Reconnect {
                protocol: FriendWireProtocol::V1,
                request_id,
                seq,
                params: FriendReconnectParams {
                    reconnect: reconnect.clone(),
                    identity: self.hello.identity.clone(),
                },
            })
            .await?;
        if !matches!(result, FriendWireResult::Joined { .. }) {
            self.usable = false;
            return Err(Error::Invalid("invalid reconnect reply"));
        }
        self.joined = true;
        Ok(result)
    }
    fn require_joined(&self) -> Result<()> {
        if !self.joined {
            Err(Error::Invalid("join acknowledgement required"))
        } else {
            Ok(())
        }
    }
    pub async fn lobby(&mut self) -> Result<FriendWireResult> {
        self.require_joined()?;
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Lobby {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params: FriendViewParams {
                session_id: self.hello.session_id,
            },
        })
        .await
    }
    pub async fn view(&mut self) -> Result<FriendWireResult> {
        self.require_joined()?;
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::View {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params: FriendViewParams {
                session_id: self.hello.session_id,
            },
        })
        .await
    }
    pub async fn ready(&mut self, revision: U64, ready: bool) -> Result<FriendWireResult> {
        self.require_joined()?;
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Ready {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params: FriendReadyParams {
                session_id: self.hello.session_id,
                expected_lobby_revision: revision,
                ready,
            },
        })
        .await
    }
    pub async fn heartbeat(&mut self) -> Result<FriendWireResult> {
        self.require_joined()?;
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Heartbeat {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params: FriendEmptyParams {},
        })
        .await
    }
    pub async fn options(&mut self, params: FriendOptionsParams) -> Result<FriendWireResult> {
        self.require_joined()?;
        if params.session_id != self.hello.session_id {
            return Err(Error::Invalid("wrong session"));
        }
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Options {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params,
        })
        .await
    }
    pub async fn logs(&mut self, params: FriendLogsParams) -> Result<FriendWireResult> {
        self.require_joined()?;
        if params.session_id != self.hello.session_id {
            return Err(Error::Invalid("wrong session"));
        }
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Logs {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params,
        })
        .await
    }
    pub async fn mutate(&mut self, params: FriendMutationParams) -> Result<FriendWireResult> {
        self.require_joined()?;
        if params.session_id != self.hello.session_id {
            return Err(Error::Invalid("wrong session"));
        }
        let (request_id, seq) = self.frame();
        self.exchange(FriendWireRequest::Mutate {
            protocol: FriendWireProtocol::V1,
            request_id,
            seq,
            params,
        })
        .await
    }
    pub async fn close(&mut self) {
        self.usable = false;
        let _ = timeout(Duration::from_secs(1), self.socket.close(None)).await;
    }
}
