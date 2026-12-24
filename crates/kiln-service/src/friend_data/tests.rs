use super::*;
use crate::{
    friend_controls,
    friend_controls::tests::{DATA, setup},
    unix::PlayRequest,
};
use kiln_runtime::sessions::friends::{FRIEND_PROTOCOL, FriendRole};
use std::sync::mpsc::Receiver;
use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};
struct Harness {
    client: FriendClient,
    receiver: Receiver<PlayCall>,
    pending: Arc<AtomicU32>,
    actor: Option<ActorGuard>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Harness {
    fn new(sessions: &Sessions<'_>) -> Self {
        let (control, worker) = friend_controls::channel();
        let controls = sessions.friend_controls().expect("controls");
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || worker.run(controls, &thread_stop));
        let pending = Arc::new(AtomicU32::new(0));
        let (sender, receiver) = mpsc::sync_channel(32);
        let (client, state) = client(sender, Arc::clone(&pending), Arc::clone(&stop), control);
        let actor = state.attach(sessions.friend_activity());
        let deadline = Instant::now() + Duration::from_secs(5);
        while !client.is_ready() {
            assert!(Instant::now() < deadline, "control startup");
            std::thread::sleep(Duration::from_millis(1));
        }
        Self {
            client,
            receiver,
            pending,
            actor: Some(actor),
            stop,
            worker: Some(thread),
        }
    }
    fn pump(&self, sessions: &mut Sessions<'_>, workspace: &Workspace) {
        let queued = self
            .receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("queued request");
        match queued.request {
            PlayRequest::Friend(call) => call.process(sessions, workspace),
            PlayRequest::Owner(_) => panic!("fixture expects typed friend call"),
        }
    }
    fn call(
        &self,
        sessions: &mut Sessions<'_>,
        workspace: &Workspace,
        command: FriendCommand,
    ) -> Reply {
        let mut ticket = self.client.request(command)?;
        self.pump(sessions, workspace);
        assert_eq!(self.pending.load(Ordering::Acquire), 0);
        ticket
            .poll()?
            .ok_or_else(|| WorkspaceError::new(ErrorCode::Internal, "fixture missing reply"))
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.worker.take() {
            thread.join().expect("control exits");
        }
    }
}
fn credentials(sessions: &mut Sessions<'_>, s: &PlaySession, role: FriendRole) -> (String, String) {
    let invite = sessions.invite_friend(s.session_id, role).expect("invite");
    (
        invite.token.expose_secret(),
        FriendToken::new_reconnect().expect("token").expose_secret(),
    )
}
fn join_command(s: &PlaySession, credentials: &(String, String)) -> FriendCommand {
    FriendCommand::Join {
        session_id: s.session_id,
        invitation: FriendToken::parse_secret(&credentials.0).expect("invitation"),
        reconnect: FriendToken::parse_secret(&credentials.1).expect("reconnect"),
        protocol: FRIEND_PROTOCOL.into(),
        identity: s.identity.clone(),
    }
}
fn connected(reply: FriendReply) -> Arc<FriendConnection> {
    if let FriendReply::Connected {
        connection,
        viewer,
        lobby,
    } = reply
    {
        assert_eq!(
            viewer,
            FriendViewer::Seat {
                seat: 0,
                assignment_revision: 1.into()
            }
        );
        assert_eq!(lobby.phase, FriendLobbyPhase::Lobby);
        connection
    } else {
        panic!("connection reply")
    }
}
fn seat() -> FriendRole {
    FriendRole::Seat {
        seat: 0,
        assignment_revision: 1.into(),
    }
}
fn host_ready_start(sessions: &mut Sessions<'_>, s: &PlaySession) {
    let ready = sessions
        .host_friend_lobby(
            "owner",
            &FriendHostParams {
                session_id: s.session_id,
                expected_session_revision: s.revision,
                expected_lobby_revision: Some(1.into()),
                idempotency_key: "local-ready".into(),
                input: FriendHostAction::Ready {
                    seat: 1,
                    assignment_revision: 1.into(),
                    ready: true,
                },
            },
        )
        .expect("local ready");
    sessions
        .host_friend_lobby(
            "owner",
            &FriendHostParams {
                session_id: s.session_id,
                expected_session_revision: s.revision,
                expected_lobby_revision: Some(ready.lobby_revision),
                idempotency_key: "start".into(),
                input: FriendHostAction::Start {},
            },
        )
        .expect("start");
}
fn member_count(w: &Workspace) -> u64 {
    rusqlite::Connection::open(w.root().join(".kiln/sessions.sqlite"))
        .expect("inspect")
        .query_row("SELECT COUNT(*) FROM friend_members", [], |r| r.get(0))
        .expect("count")
}
#[test]
fn typed_join_ready_views_options_logs_and_same_key_choice_use_one_actor() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let debug = format!("{:?}", join_command(&s, &credentials));
    assert!(!debug.contains(&credentials.0) && !debug.contains(&credentials.1));
    let connection = connected(
        pipe.call(&mut sessions, &w, join_command(&s, &credentials))
            .expect("join"),
    );
    assert_eq!(pipe.client.active_connections(), 1);
    assert_eq!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::View {
                connection: Arc::clone(&connection),
                params: FriendViewParams {
                    session_id: s.session_id
                }
            }
        )
        .expect_err("before start")
        .code,
        ErrorCode::InvalidTransition
    );
    pipe.call(
        &mut sessions,
        &w,
        FriendCommand::Ready {
            connection: Arc::clone(&connection),
            params: FriendReadyParams {
                session_id: s.session_id,
                expected_lobby_revision: 1.into(),
                ready: true,
            },
        },
    )
    .expect("remote ready");
    host_ready_start(&mut sessions, &s);
    let FriendReply::View(view) = pipe
        .call(
            &mut sessions,
            &w,
            FriendCommand::View {
                connection: Arc::clone(&connection),
                params: FriendViewParams {
                    session_id: s.session_id,
                },
            },
        )
        .expect("view")
    else {
        panic!("view")
    };
    assert!(!view.players[0].hand.is_empty());
    assert!(view.players[1].hand.is_empty());
    let decision = view.decision.as_ref().expect("own decision");
    let encoded = serde_json::to_string(&view).expect("encode");
    for private in ["setup_hash", "source_run", "seed", "secret-deck"] {
        assert!(!encoded.contains(private));
    }
    let FriendReply::Options(options) = pipe
        .call(
            &mut sessions,
            &w,
            FriendCommand::Options {
                connection: Arc::clone(&connection),
                params: FriendOptionsParams {
                    session_id: s.session_id,
                    expected_revision: view.revision,
                    decision_id: decision.decision_id,
                    offset: 0.into(),
                    page_size: Some(1),
                    search: None,
                    number: None,
                    group: None,
                    reference: None,
                },
            },
        )
        .expect("options")
    else {
        panic!("options")
    };
    let params = FriendMutationParams {
        session_id: s.session_id,
        expected_revision: view.revision,
        idempotency_key: "original-choice".into(),
        input: FriendInput::Choose {
            decision_id: decision.decision_id,
            option: options.options[0].index,
        },
    };
    let FriendReply::Mutation(first) = pipe
        .call(
            &mut sessions,
            &w,
            FriendCommand::Mutate {
                connection: Arc::clone(&connection),
                params: params.clone(),
            },
        )
        .expect("choice")
    else {
        panic!("receipt")
    };
    let FriendReply::Mutation(recovered) = pipe
        .call(
            &mut sessions,
            &w,
            FriendCommand::Mutate {
                connection: Arc::clone(&connection),
                params,
            },
        )
        .expect("exact retry")
    else {
        panic!("receipt")
    };
    assert_eq!(first, recovered);
    assert_eq!(first.choice_offset.0, 1);
    assert!(matches!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::Logs {
                connection,
                params: FriendLogsParams {
                    session_id: s.session_id,
                    cursor: None,
                    page_size: Some(5),
                    search: None
                }
            }
        )
        .expect("logs"),
        FriendReply::Logs(_)
    ));
}
#[test]
fn startup_requires_live_actor_and_control_worker_and_loss_cancels() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let credentials = credentials(&mut sessions, &s, seat());
    let (control, worker) = friend_controls::channel();
    let pending = Arc::new(AtomicU32::new(0));
    let (sender, _receiver) = mpsc::sync_channel(32);
    let (client, state) = client(
        sender,
        Arc::clone(&pending),
        Arc::new(AtomicBool::new(false)),
        control,
    );
    assert!(!client.is_ready());
    let error = client
        .request(join_command(&s, &credentials))
        .expect_err("starting");
    assert_eq!(error.code, ErrorCode::ResourceLimit);
    assert!(error.retryable);
    let _actor = state.attach(sessions.friend_activity());
    assert!(client.request(join_command(&s, &credentials)).is_err());
    drop(worker);
    assert_eq!(
        client
            .request(join_command(&s, &credentials))
            .expect_err("control lost")
            .code,
        ErrorCode::OperationCancelled
    );
    assert_eq!(pending.load(Ordering::Acquire), 0);
    assert_eq!(member_count(&w), 0);
}
#[test]
fn cpu_busy_rejects_before_consuming_invitation_and_exact_credentials_retry() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let bulk = w
        .workers()
        .acquire(w.workers().capacity(), || false)
        .expect("lease")
        .expect("bulk");
    let error = pipe
        .call(&mut sessions, &w, join_command(&s, &credentials))
        .expect_err("busy before join");
    assert_eq!(error.code, ErrorCode::ResourceLimit);
    assert!(error.retryable);
    assert_eq!(member_count(&w), 0);
    drop(bulk);
    connected(
        pipe.call(&mut sessions, &w, join_command(&s, &credentials))
            .expect("original invitation still works"),
    );
    assert_eq!(member_count(&w), 1);
}
#[test]
fn lost_join_reply_and_reconnect_do_not_create_another_member_or_keep_old_handle() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let lost = pipe
        .client
        .request(join_command(&s, &credentials))
        .expect("enqueue");
    drop(lost);
    pipe.pump(&mut sessions, &w);
    assert_eq!(member_count(&w), 1);
    assert_eq!(pipe.pending.load(Ordering::Acquire), 0);
    let old = connected(
        pipe.call(&mut sessions, &w, join_command(&s, &credentials))
            .expect("recover join"),
    );
    let next = connected(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::Reconnect {
                session_id: s.session_id,
                token: FriendToken::parse_secret(&credentials.1).expect("token"),
                protocol: FRIEND_PROTOCOL.into(),
                identity: s.identity.clone(),
            },
        )
        .expect("reconnect"),
    );
    assert_eq!(member_count(&w), 1);
    assert_eq!(pipe.client.active_connections(), 1);
    assert_eq!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::Lobby {
                connection: old,
                session_id: s.session_id
            }
        )
        .expect_err("replaced connection")
        .code,
        ErrorCode::PermissionDenied
    );
    assert!(matches!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::Lobby {
                connection: next,
                session_id: s.session_id
            }
        )
        .expect("current connection"),
        FriendReply::Lobby(_)
    ));
}
#[test]
fn bounded_shared_queue_and_receiver_drop_release_every_pending_counter() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let connection = connected(
        pipe.call(&mut sessions, &w, join_command(&s, &credentials))
            .expect("join"),
    );
    let pending = Arc::new(AtomicU32::new(0));
    let (sender, receiver) = mpsc::sync_channel(32);
    let (client, state) = client(
        sender,
        Arc::clone(&pending),
        Arc::clone(&pipe.stop),
        pipe.client.state.controls.clone(),
    );
    let _actor = state.attach(sessions.friend_activity());
    let request = || FriendCommand::Lobby {
        connection: Arc::clone(&connection),
        session_id: s.session_id,
    };
    let mut tickets = Vec::new();
    for _ in 0..32 {
        tickets.push(client.request(request()).expect("bounded slot"));
    }
    assert_eq!(pending.load(Ordering::Acquire), 32);
    let error = client.request(request()).expect_err("full");
    assert_eq!(error.code, ErrorCode::ResourceLimit);
    assert!(error.retryable);
    assert_eq!(pending.load(Ordering::Acquire), 32);
    drop(receiver);
    assert_eq!(pending.load(Ordering::Acquire), 0);
    for mut ticket in tickets {
        assert_eq!(
            ticket.poll().expect_err("actor queue lost").code,
            ErrorCode::OperationCancelled
        );
    }
    assert_eq!(
        client.request(request()).expect_err("receiver lost").code,
        ErrorCode::OperationCancelled
    );
    assert_eq!(pending.load(Ordering::Acquire), 0);
}
#[test]
fn revoked_and_wrong_session_requests_fail_and_disconnect_updates_idle_activity() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let mut pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let connection = connected(
        pipe.call(&mut sessions, &w, join_command(&s, &credentials))
            .expect("join"),
    );
    let wrong = Id::from_uuid(uuid::Uuid::new_v4()).expect("id");
    assert_eq!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::View {
                connection: Arc::clone(&connection),
                params: FriendViewParams { session_id: wrong }
            }
        )
        .expect_err("wrong session")
        .code,
        ErrorCode::PermissionDenied
    );
    let db = rusqlite::Connection::open(w.root().join(".kiln/sessions.sqlite")).expect("inspect");
    let member: String = db
        .query_row("SELECT id FROM friend_members", [], |r| r.get(0))
        .expect("member");
    sessions
        .revoke_friend(s.session_id, member.parse().expect("id"))
        .expect("revoke");
    assert_eq!(
        pipe.call(
            &mut sessions,
            &w,
            FriendCommand::Lobby {
                connection: Arc::clone(&connection),
                session_id: s.session_id
            }
        )
        .expect_err("revoked")
        .code,
        ErrorCode::PermissionDenied
    );
    let mut ticket = pipe
        .client
        .state
        .controls
        .disconnect(Arc::clone(&connection))
        .expect("disconnect enqueue");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if ticket.poll().expect("disconnect").is_some() {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pipe.client.active_connections(), 0);
    assert!(pipe.client.state.controls.is_running());
    drop(pipe.actor.take());
    assert!(!pipe.client.is_ready());
    assert_eq!(
        pipe.client
            .request(join_command(&s, &credentials))
            .expect_err("actor ended independently of controls")
            .code,
        ErrorCode::OperationCancelled
    );
}
#[test]
fn queued_join_rechecks_shutdown_and_actor_drop_before_credentials_are_consumed() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let mut pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let mut ticket = pipe
        .client
        .request(join_command(&s, &credentials))
        .expect("queued");
    pipe.stop.store(true, Ordering::Release);
    pipe.pump(&mut sessions, &w);
    assert_eq!(
        ticket.poll().expect_err("drain").code,
        ErrorCode::OperationCancelled
    );
    assert_eq!(member_count(&w), 0);
    assert_eq!(pipe.pending.load(Ordering::Acquire), 0);
    drop(pipe.actor.take());
    assert!(!pipe.client.is_ready());
    assert_eq!(pipe.client.active_connections(), 0);
    assert_eq!(
        pipe.client
            .request(join_command(&s, &credentials))
            .expect_err("actor gone")
            .code,
        ErrorCode::OperationCancelled
    );
}

#[test]
fn room_or_socket_cancellation_prevents_queued_credential_consumption() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    for cancel_room in [false, true] {
        let socket = Arc::new(AtomicBool::new(false));
        let room = Arc::new(AtomicBool::new(false));
        let mut ticket = pipe
            .client
            .request_scoped(
                join_command(&s, &credentials),
                Arc::clone(&socket),
                Arc::clone(&room),
            )
            .expect("enqueue");
        if cancel_room {
            room.store(true, Ordering::Release);
        } else {
            socket.store(true, Ordering::Release);
        }
        pipe.pump(&mut sessions, &w);
        assert_eq!(
            ticket.poll().expect_err("cancelled before admission").code,
            ErrorCode::OperationCancelled
        );
        assert_eq!(member_count(&w), 0);
        assert_eq!(pipe.pending.load(Ordering::Acquire), 0);
    }
}
#[test]
fn cancelling_async_ticket_wait_preserves_later_original_reply() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let pipe = Harness::new(&sessions);
    let credentials = credentials(&mut sessions, &s, seat());
    let mut ticket = pipe
        .client
        .request(join_command(&s, &credentials))
        .expect("enqueue");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(async {
            assert!(
                tokio::time::timeout(Duration::from_millis(1), ticket.receive())
                    .await
                    .is_err()
            );
            pipe.pump(&mut sessions, &w);
            assert!(matches!(
                ticket.receive().await.expect("retained reply"),
                FriendReply::Connected { .. }
            ));
            assert_eq!(
                ticket.poll().expect_err("consumed once").code,
                ErrorCode::InvalidTransition
            );
        });
    assert_eq!(member_count(&w), 1);
}
