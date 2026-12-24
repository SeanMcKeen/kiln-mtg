use super::*;
use crate::{
    friend_controls,
    friend_controls::tests::{DATA, setup},
    friend_data,
    unix::{PlayCall, PlayRequest},
};
use futures_util::{SinkExt, StreamExt};
use kiln_friends::client::Client;
use kiln_runtime::{
    Workspace,
    sessions::{
        Sessions,
        friends::{FriendRole, FriendToken},
    },
};
use std::{
    sync::{
        atomic::AtomicU32,
        mpsc::{Receiver, SyncSender},
    },
    time::Instant,
};
use tokio_tungstenite::tungstenite::{
    Message,
    client::IntoClientRequest,
    http::header::{ORIGIN, SEC_WEBSOCKET_PROTOCOL},
};
type RawSocket =
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;
enum Owner {
    Host(FriendHostParams, SyncSender<FriendLobbyView>),
    Block(SyncSender<()>, Receiver<()>),
}
struct Stop(Arc<AtomicBool>);
impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}
struct Fixture<'a> {
    workspace: &'a Workspace,
    session: PlaySession,
    credentials: (FriendSecret, FriendSecret),
    manager: Manager,
    owner: SyncSender<Owner>,
}
impl Fixture<'_> {
    fn start(&mut self) -> FriendHostingInfo {
        self.manager
            .start(&FriendListenParams {
                session_id: self.session.session_id,
                bind_address: "127.0.0.1:0".into(),
                expected_session_revision: self.session.revision,
                idempotency_key: "listen".into(),
            })
            .expect("listener")
    }
    fn ready_start(&self) {
        let (send, recv) = mpsc::sync_channel(1);
        self.owner
            .send(Owner::Host(
                FriendHostParams {
                    session_id: self.session.session_id,
                    expected_session_revision: self.session.revision,
                    expected_lobby_revision: Some(1.into()),
                    idempotency_key: "ready".into(),
                    input: FriendHostAction::Ready {
                        seat: 1,
                        assignment_revision: 1.into(),
                        ready: true,
                    },
                },
                send,
            ))
            .expect("owner ready");
        let lobby = recv
            .recv_timeout(Duration::from_secs(5))
            .expect("ready reply");
        let (send, recv) = mpsc::sync_channel(1);
        self.owner
            .send(Owner::Host(
                FriendHostParams {
                    session_id: self.session.session_id,
                    expected_session_revision: self.session.revision,
                    expected_lobby_revision: Some(lobby.lobby_revision),
                    idempotency_key: "start".into(),
                    input: FriendHostAction::Start {},
                },
                send,
            ))
            .expect("owner start");
        recv.recv_timeout(Duration::from_secs(5))
            .expect("start reply");
    }
    fn members(&self) -> u64 {
        rusqlite::Connection::open(self.workspace.root().join(".kiln/sessions.sqlite"))
            .expect("inspect")
            .query_row("SELECT COUNT(*) FROM friend_members", [], |r| r.get(0))
            .expect("count")
    }
}
fn fixture(test: impl FnOnce(&mut Fixture<'_>)) {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let invitation = sessions
        .invite_friend(
            s.session_id,
            FriendRole::Seat {
                seat: 0,
                assignment_revision: 1.into(),
            },
        )
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    let credentials = (
        FriendSecret::new(invitation.token.expose_secret()).expect("secret"),
        FriendSecret::new(reconnect.expose_secret()).expect("secret"),
    );
    let controls = sessions.friend_controls().expect("controls");
    let (control, worker) = friend_controls::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (p_tx, p_rx) = mpsc::sync_channel::<PlayCall>(32);
    let (client, state) = friend_data::client(
        p_tx,
        Arc::new(AtomicU32::new(0)),
        Arc::clone(&stop),
        control,
    );
    let actor = state.attach(sessions.friend_activity());
    let (owner, owners) = mpsc::sync_channel(8);
    std::thread::scope(|scope| {
        let _stop = Stop(Arc::clone(&stop));
        let control_stop = Arc::clone(&stop);
        scope.spawn(move || worker.run(controls, &control_stop));
        let game_stop = Arc::clone(&stop);
        let workspace = &w;
        scope.spawn(move || {
            let _actor = actor;
            while !game_stop.load(Ordering::Acquire) {
                if let Ok(command) = owners.try_recv() {
                    match command {
                        Owner::Host(params, reply) => {
                            let _ = reply.send(
                                sessions
                                    .host_friend_lobby("owner", &params)
                                    .expect("owner action"),
                            );
                        }
                        Owner::Block(entered, release) => {
                            entered.send(()).expect("blocked");
                            let _ = release.recv_timeout(Duration::from_secs(5));
                        }
                    }
                }
                match p_rx.recv_timeout(Duration::from_millis(2)) {
                    Ok(queued) => match queued.request {
                        PlayRequest::Friend(call) => call.process(&mut sessions, workspace),
                        PlayRequest::Owner(_) => panic!("fixture only pumps typed guest data"),
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_ready() {
            assert!(Instant::now() < deadline, "control startup");
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut f = Fixture {
            workspace: &w,
            session: s.clone(),
            credentials,
            manager: Manager::new(client, s.identity.clone()),
            owner,
        };
        test(&mut f);
        f.manager.stop_all();
    });
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}
async fn raw(info: &FriendHostingInfo, origin: bool) -> kiln_friends::Result<RawSocket> {
    let address: SocketAddr = info.address.parse().expect("address");
    let tcp = tokio::net::TcpStream::connect(address).await?;
    let config = tls::client_config(&info.root_certificate, &info.root_sha256)?;
    let tls = tokio_rustls::TlsConnector::from(config)
        .connect(rustls_name(address.ip()), tcp)
        .await?;
    let mut request = format!("wss://{address}{FRIEND_WS_PATH}").into_client_request()?;
    request.headers_mut().insert(
        SEC_WEBSOCKET_PROTOCOL,
        FRIEND_WS_PROTOCOL.parse().expect("protocol"),
    );
    if origin {
        request
            .headers_mut()
            .insert(ORIGIN, "https://example.com".parse().expect("origin"));
    }
    Ok(tokio_tungstenite::client_async(request, tls).await?.0)
}
fn rustls_name(ip: std::net::IpAddr) -> tokio_rustls::rustls::pki_types::ServerName<'static> {
    tokio_rustls::rustls::pki_types::ServerName::IpAddress(ip.into())
}
async fn frame(socket: &mut RawSocket, request: FriendWireRequest) -> FriendWireResponse {
    socket
        .send(Message::Text(
            serde_json::to_string(&request).expect("encode").into(),
        ))
        .await
        .expect("send");
    read(socket).await
}
async fn read(socket: &mut RawSocket) -> FriendWireResponse {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("deadline")
            .expect("open")
            .expect("frame");
        if let Message::Text(text) = message {
            return serde_json::from_str(&text).expect("response");
        }
    }
}
#[test]
fn actual_pinned_wss_join_privacy_ready_choice_logs_and_reconnect() {
    fixture(|f| {
        let info = f.start();
        runtime().block_on(async {
            let mut client = Client::connect(&info).await.expect("TLS/WSS hello");
            assert!(matches!(
                client
                    .join(&f.credentials.0, &f.credentials.1)
                    .await
                    .expect("join"),
                FriendWireResult::Joined {
                    viewer: FriendViewer::Seat { seat: 0, .. },
                    ..
                }
            ));
            assert!(client.view().await.is_err(), "game withheld before start");
            client.ready(1.into(), true).await.expect("ready");
            f.ready_start();
            let FriendWireResult::View { view } = client.view().await.expect("own view") else {
                panic!("view")
            };
            assert!(!view.players[0].hand.is_empty());
            assert!(view.players[1].hand.is_empty());
            let decision = view.decision.expect("own decision");
            let FriendWireResult::Options { options } = client
                .options(FriendOptionsParams {
                    session_id: info.session_id,
                    expected_revision: view.revision,
                    decision_id: decision.decision_id,
                    offset: 0.into(),
                    page_size: Some(1),
                    search: None,
                    number: None,
                    group: None,
                    reference: None,
                })
                .await
                .expect("options")
            else {
                panic!("options")
            };
            let params = FriendMutationParams {
                session_id: info.session_id,
                expected_revision: view.revision,
                idempotency_key: "wire-choice".into(),
                input: FriendInput::Choose {
                    decision_id: decision.decision_id,
                    option: options.options[0].index,
                },
            };
            let first = client.mutate(params.clone()).await.expect("choose");
            assert_eq!(client.mutate(params).await.expect("same key"), first);
            assert!(matches!(
                client
                    .logs(FriendLogsParams {
                        session_id: info.session_id,
                        cursor: None,
                        page_size: Some(5),
                        search: None
                    })
                    .await
                    .expect("logs"),
                FriendWireResult::Logs { .. }
            ));
            client.heartbeat().await.expect("heartbeat");
            client.close().await;
            let mut next = Client::connect(&info).await.expect("new TLS connection");
            next.reconnect(&f.credentials.1)
                .await
                .expect("same membership");
            next.heartbeat().await.expect("current handle");
            assert_eq!(f.members(), 1);
            next.close().await;
        });
    });
}
#[test]
fn wrong_root_and_wrong_ip_certificate_fail_before_credentials() {
    fixture(|f| {
        let info = f.start();
        runtime().block_on(async {
            let unrelated =
                HostIdentity::generate("127.0.0.1".parse().expect("ip")).expect("other identity");
            let mut wrong = info.clone();
            wrong.root_certificate = unrelated.root_certificate;
            wrong.root_sha256 = unrelated.root_sha256;
            assert!(Client::connect(&wrong).await.is_err());
            let address: SocketAddr = info.address.parse().expect("address");
            let tcp = tokio::net::TcpStream::connect(address).await.expect("TCP");
            let config =
                tls::client_config(&info.root_certificate, &info.root_sha256).expect("pin");
            assert!(
                tokio_rustls::TlsConnector::from(config)
                    .connect(rustls_name("127.0.0.2".parse().expect("wrong IP")), tcp)
                    .await
                    .is_err()
            );
            assert_eq!(f.members(), 0);
        });
    });
}
#[test]
fn browser_origin_owner_envelope_and_oversized_frames_are_rejected() {
    fixture(|f| {
        let info = f.start();
        runtime().block_on(async{
    assert!(raw(&info,true).await.is_err());
    for data in [serde_json::json!({"protocol":"kiln-workspace/1","request_id":"owner","method":"jobs.list","params":{}}).to_string(),"x".repeat(FRIEND_REQUEST_BYTES+1)]{
        let mut socket=raw(&info,false).await.expect("TLS/WSS");socket.send(Message::Text(data.into())).await.expect("send malformed");let closed=tokio::time::timeout(Duration::from_secs(5),socket.next()).await.expect("bounded rejection");assert!(!matches!(closed,Some(Ok(Message::Text(_)))));
    }assert_eq!(f.members(),0);
});
    });
}
#[test]
fn wrong_room_invitation_is_not_consumed_and_sequence_replay_closes() {
    fixture(|f| {
        let p = FriendListenParams {
            session_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("other room"),
            bind_address: "127.0.0.1:0".into(),
            expected_session_revision: 1.into(),
            idempotency_key: "other-room".into(),
        };
        let wrong = f.manager.start(&p).expect("test context");
        let info = f.start();
        runtime().block_on(async {
            let mut wrong_client = Client::connect(&wrong).await.expect("other context");
            assert!(
                wrong_client
                    .join(&f.credentials.0, &f.credentials.1)
                    .await
                    .is_err()
            );
            assert_eq!(f.members(), 0);
            wrong_client.close().await;
            let mut client = Client::connect(&info).await.expect("right context");
            client
                .join(&f.credentials.0, &f.credentials.1)
                .await
                .expect("original invitation usable");
            client.close().await;
            let mut socket = raw(&info, false).await.expect("raw");
            let request = FriendWireRequest::Hello {
                protocol: FriendWireProtocol::V1,
                request_id: "same".into(),
                seq: 1.into(),
                params: FriendEmptyParams {},
            };
            frame(&mut socket, request.clone()).await;
            socket
                .send(Message::Text(
                    serde_json::to_string(&request).expect("encode").into(),
                ))
                .await
                .expect("replay");
            assert!(!matches!(
                tokio::time::timeout(Duration::from_secs(5), socket.next())
                    .await
                    .expect("close"),
                Some(Ok(Message::Text(_)))
            ));
        });
    });
}
#[test]
fn heartbeat_reply_bypasses_a_blocked_native_actor() {
    fixture(|f| {
        let info = f.start();
        runtime().block_on(async {
            let mut socket = raw(&info, false).await.expect("raw");
            frame(
                &mut socket,
                FriendWireRequest::Hello {
                    protocol: FriendWireProtocol::V1,
                    request_id: "hello".into(),
                    seq: 1.into(),
                    params: FriendEmptyParams {},
                },
            )
            .await;
            frame(
                &mut socket,
                FriendWireRequest::Join {
                    protocol: FriendWireProtocol::V1,
                    request_id: "join".into(),
                    seq: 2.into(),
                    params: FriendJoinParams {
                        invitation: f.credentials.0.clone(),
                        reconnect: f.credentials.1.clone(),
                        identity: f.session.identity.clone(),
                    },
                },
            )
            .await;
            let (entered, blocked) = mpsc::sync_channel(1);
            let (release, wait) = mpsc::sync_channel(1);
            f.owner
                .send(Owner::Block(entered, wait))
                .expect("block actor");
            blocked
                .recv_timeout(Duration::from_secs(5))
                .expect("actor occupied");
            let data = FriendWireRequest::Lobby {
                protocol: FriendWireProtocol::V1,
                request_id: "data".into(),
                seq: 3.into(),
                params: FriendViewParams {
                    session_id: info.session_id,
                },
            };
            socket
                .send(Message::Text(
                    serde_json::to_string(&data).expect("encode").into(),
                ))
                .await
                .expect("data");
            let heartbeat = FriendWireRequest::Heartbeat {
                protocol: FriendWireProtocol::V1,
                request_id: "health".into(),
                seq: 4.into(),
                params: FriendEmptyParams {},
            };
            socket
                .send(Message::Text(
                    serde_json::to_string(&heartbeat).expect("encode").into(),
                ))
                .await
                .expect("health");
            let reply = read(&mut socket).await;
            assert_eq!(reply.request_id(), "health");
            assert!(matches!(
                reply,
                FriendWireResponse::Success {
                    result: FriendWireResult::Heartbeat {},
                    ..
                }
            ));
            release.send(()).expect("release");
            assert_eq!(read(&mut socket).await.request_id(), "data");
        });
    });
}
#[test]
fn hosting_retry_stale_stop_and_stop_disconnect_preserve_game() {
    fixture(|f| {
        let info = f.start();
        let p = FriendListenParams {
            session_id: f.session.session_id,
            bind_address: "127.0.0.1:0".into(),
            expected_session_revision: 1.into(),
            idempotency_key: "listen".into(),
        };
        assert_eq!(f.manager.start(&p).expect("retry"), info);
        let mut conflict = p;
        conflict.bind_address = "127.0.0.1:9999".into();
        assert_eq!(
            f.manager.start(&conflict).expect_err("conflict").code,
            ErrorCode::IdempotencyConflict
        );
        assert_eq!(
            f.manager
                .stop(&FriendListenStopParams {
                    session_id: info.session_id,
                    hosting_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("stale")
                })
                .expect_err("stale stop")
                .code,
            ErrorCode::RevisionConflict
        );
        runtime().block_on(async {
            let mut client = Client::connect(&info).await.expect("client");
            client
                .join(&f.credentials.0, &f.credentials.1)
                .await
                .expect("join");
            f.manager
                .stop(&FriendListenStopParams {
                    session_id: info.session_id,
                    hosting_id: info.hosting_id,
                })
                .expect("stop");
            assert!(client.heartbeat().await.is_err());
            assert!(Client::connect(&info).await.is_err());
        });
        let db = rusqlite::Connection::open(f.workspace.root().join(".kiln/sessions.sqlite"))
            .expect("inspect");
        let data: String = db
            .query_row(
                "SELECT data FROM play_sessions WHERE id=?1",
                [info.session_id.to_string()],
                |r| r.get(0),
            )
            .expect("session");
        let session: PlaySession = serde_json::from_str(&data).expect("decode");
        assert_eq!(session.state, SessionState::Running);
        assert_eq!(session.choice_offset.0, 0);
    });
}

#[test]
fn restarted_host_requires_new_pin_but_preserves_reconnect_membership() {
    fixture(|f| {
        let first = f.start();
        runtime().block_on(async {
            let mut c = Client::connect(&first).await.expect("connect");
            c.join(&f.credentials.0, &f.credentials.1)
                .await
                .expect("join");
            c.close().await;
        });
        f.manager
            .stop(&FriendListenStopParams {
                session_id: first.session_id,
                hosting_id: first.hosting_id,
            })
            .expect("stop");
        let second = f
            .manager
            .start(&FriendListenParams {
                session_id: first.session_id,
                bind_address: "127.0.0.1:0".into(),
                expected_session_revision: 1.into(),
                idempotency_key: "restart-listener".into(),
            })
            .expect("new listener");
        assert_ne!(first.root_sha256, second.root_sha256);
        assert!(second.ephemeral_identity);
        runtime().block_on(async {
            let mut old_pin = first;
            old_pin.address = second.address.clone();
            assert!(
                Client::connect(&old_pin).await.is_err(),
                "never silently accept rotated identity"
            );
            let mut c = Client::connect(&second)
                .await
                .expect("explicitly approved replacement pin");
            c.reconnect(&f.credentials.1)
                .await
                .expect("original member");
            assert_eq!(f.members(), 1);
            c.close().await;
        });
    });
}

#[test]
fn saved_credential_proof_gates_actual_tls_join_and_recovers_original_membership() {
    use kiln_friends::vault::{CredentialId, CredentialStore, SecretBytes, Vault, VaultError};
    #[derive(Default)]
    struct Store {
        rows: std::sync::Mutex<BTreeMap<CredentialId, SecretBytes>>,
        unavailable: bool,
    }
    impl CredentialStore for Store {
        fn create(&self, id: CredentialId, value: &[u8]) -> std::result::Result<(), VaultError> {
            if self.unavailable {
                return Err(VaultError::Unavailable);
            }
            let mut rows = self.rows.lock().expect("rows");
            match rows.entry(id) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(SecretBytes::new(value.to_vec()));
                    Ok(())
                }
                std::collections::btree_map::Entry::Occupied(_) => Err(VaultError::AlreadyExists),
            }
        }
        fn read(&self, id: CredentialId) -> std::result::Result<Option<SecretBytes>, VaultError> {
            Ok(self.rows.lock().expect("rows").get(&id).cloned())
        }
        fn delete(&self, id: CredentialId) -> std::result::Result<(), VaultError> {
            self.rows.lock().expect("rows").remove(&id);
            Ok(())
        }
    }
    fixture(|f| {
        use kiln_friends::profiles::{ProfileError, Registry};
        let directory = tempfile::tempdir().expect("native app profile directory");
        let mut registry = Registry::open(directory.path()).expect("registry");
        let lease = registry.lease(CredentialId::new()).expect("profile lease");
        let info = f.start();
        let id = CredentialId::new();
        let staged = registry
            .create(&lease, &info, id)
            .expect("stage reference before OS write");
        let unavailable = Vault::new(Store {
            unavailable: true,
            ..Store::default()
        });
        assert!(matches!(
            unavailable.prepare_peer(id, info.clone(), &info.root_sha256, f.credentials.0.clone()),
            Err(VaultError::Unavailable)
        ));
        assert_eq!(f.members(), 0);
        assert!(
            registry
                .get(lease.id())
                .expect("recover preparing")
                .current
                .is_none()
        );
        let vault = Vault::new(Store::default());
        let saved = vault
            .prepare_peer(id, info.clone(), &info.root_sha256, f.credentials.0.clone())
            .expect("saved before join");
        assert!(matches!(
            registry.published(&lease, &saved),
            Err(ProfileError::RecoveryRequired)
        ));
        let mut row = registry
            .promote(&lease, staged.revision, &saved)
            .expect("publish verified reference before Join");
        let mut other = info.clone();
        let root = HostIdentity::generate("127.0.0.1".parse().expect("ip")).expect("other root");
        other.root_sha256 = root.root_sha256;
        other.root_certificate = root.root_certificate;
        let wrong = vault
            .approve_replacement(
                CredentialId::new(),
                &saved,
                other.clone(),
                &other.root_sha256,
            )
            .expect("explicit other root approval");
        runtime().block_on(async {
            let mut client = Client::connect(&info).await.expect("TLS");
            assert!(client.join_saved(&wrong).await.is_err());
            assert_eq!(
                f.members(),
                0,
                "wrong saved root sends no credential request"
            );
            assert!(matches!(
                client
                    .join_published(&registry.published(&lease, &saved).expect("published"))
                    .await
                    .expect("join"),
                FriendWireResult::Joined { .. }
            ));
            assert_eq!(f.members(), 1);
            client.ready(1.into(), true).await.expect("ready");
            f.ready_start();
            let FriendWireResult::View { view } = client.view().await.expect("view") else {
                panic!("view")
            };
            let request = FriendMutationParams {
                session_id: info.session_id,
                expected_revision: view.revision,
                idempotency_key: "durably-stored-choice".into(),
                input: FriendInput::Choose {
                    decision_id: view.decision.expect("decision").decision_id,
                    option: 0.into(),
                },
            };
            let pending_id = CredentialId::new();
            row = registry
                .stage(&lease, row.revision, pending_id)
                .expect("stage move account");
            let pending = vault
                .checkpoint_move(pending_id, &saved, request.clone())
                .expect("save exact move");
            assert!(matches!(
                registry.published(&lease, &pending),
                Err(ProfileError::RecoveryRequired)
            ));
            row = registry
                .promote(&lease, row.revision, &pending)
                .expect("publish move before send");
            let first = client
                .mutate_published(
                    &registry
                        .published(&lease, &pending)
                        .expect("published pending"),
                )
                .await
                .expect("move");
            client.close().await;
            // Model losing the acknowledgement before clearing the durable pending record.
            let recovered = vault
                .recover_peer(pending_id)
                .expect("read original")
                .expect("saved");
            let mut next = Client::connect(recovered.pairing())
                .await
                .expect("TLS again");
            assert!(matches!(
                next.reconnect_published(
                    &registry
                        .published(&lease, &recovered)
                        .expect("published recovered")
                )
                .await
                .expect("reconnect original"),
                FriendWireResult::Joined { .. }
            ));
            assert_eq!(f.members(), 1);
            assert_eq!(recovered.pending_move(), Some(&request));
            assert_eq!(
                next.mutate_published(
                    &registry
                        .published(&lease, &recovered)
                        .expect("published original")
                )
                .await
                .expect("recover original move"),
                first
            );
            let FriendWireResult::Mutation { receipt } = first else {
                panic!("receipt")
            };
            assert_eq!(receipt.choice_offset.0, 1);
            vault.forget(id).expect("delete retired initial account");
            row = registry
                .retired_deleted(&lease, row.revision, id)
                .expect("record cleanup");
            let ack_id = CredentialId::new();
            row = registry
                .stage(&lease, row.revision, ack_id)
                .expect("stage acknowledgement");
            let acknowledged = vault
                .checkpoint_acknowledged(ack_id, &recovered, &receipt)
                .expect("save acknowledgement");
            registry
                .promote(&lease, row.revision, &acknowledged)
                .expect("publish acknowledgement");
            assert!(
                next.mutate_published(
                    &registry
                        .published(&lease, &acknowledged)
                        .expect("published acknowledged")
                )
                .await
                .is_err(),
                "no pending input cannot send another choice"
            );
            next.close().await;
        });
    });
}
