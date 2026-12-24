use super::*;
use kiln_protocol::workspace::*;
use kiln_runtime::{
    Workspace,
    executor::ManagedExecutor,
    sessions::{
        Sessions,
        friends::{FRIEND_PROTOCOL, FriendRole, FriendToken},
    },
};
use std::{path::Path, sync::LazyLock, time::Instant};
pub(crate) static DATA: LazyLock<(kiln_data::CardDb, kiln_sim::library::Library)> =
    LazyLock::new(|| {
        let input =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cards-mini.jsonl");
        let (db, _) = kiln_data::build(&kiln_data::BuildInput {
            oracle_cards: &input,
            rulings: None,
            source: "fixture/control".into(),
            source_date: "2026-10-20".into(),
        })
        .expect("fixture");
        let library = kiln_sim::library::Library::build(&db, &[], &Default::default());
        (db, library)
    });
pub(crate) fn setup(path: &Path) -> (Workspace, PlaySession) {
    let workspace = Workspace::open(path).expect("workspace");
    let text = "Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n";
    let spec = serde_json::json!({"spec":"kiln-spec/1","name":"controls","mode":"pod","games":1,"seed":1,"seating":"fixed","limits":{"coverage":"allow","max_turns":3},"decks":[{"id":"a","source":{"text":text}},{"id":"b","source":{"text":text}}],"policies":{"default":{"kind":"passive"}}});
    let job = ManagedExecutor::new(&workspace, &DATA.0, &DATA.1)
        .submit(
            "owner",
            "setup",
            kiln_protocol::load_spec(&spec.to_string())
                .expect("spec")
                .spec,
            path,
            ExecutionProfile {
                worker_slots: 1,
                retention: Retention::Detailed,
                billing_route: BillingRoute::LocalOrExternal,
            },
        )
        .expect("frozen");
    let mut sessions = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("sessions");
    let session = sessions
        .create(
            "owner",
            &SessionCreateParams {
                run_id: job.run_id,
                game_index: 0.into(),
                controllers: vec![SeatController::Human; 2],
                idempotency_key: "create".into(),
            },
        )
        .expect("create");
    sessions
        .host_friend_lobby(
            "owner",
            &FriendHostParams {
                session_id: session.session_id,
                expected_session_revision: session.revision,
                expected_lobby_revision: None,
                idempotency_key: "open".into(),
                input: FriendHostAction::Open {
                    remote_seats: vec![0],
                },
            },
        )
        .expect("lobby");
    drop(sessions);
    (workspace, session)
}
fn connect(sessions: &mut Sessions<'_>, session: &PlaySession) -> Arc<FriendConnection> {
    let invite = sessions
        .invite_friend(
            session.session_id,
            FriendRole::Seat {
                seat: 0,
                assignment_revision: 1.into(),
            },
        )
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("token");
    let principal = sessions
        .join_friend(
            &invite.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
        )
        .expect("join");
    Arc::new(sessions.connect_friend(&principal).expect("connect"))
}
fn reply(ticket: &mut ControlTicket) -> std::result::Result<ControlReply, WorkspaceError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = ticket.poll()? {
            return Ok(value);
        }
        assert!(Instant::now() < deadline, "control worker did not reply");
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn independent_worker_heartbeats_and_disconnects_with_all_cpu_slots_held() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let connection = connect(&mut sessions, &s);
    let controls = sessions.friend_controls().expect("read-only controls");
    let (client, worker) = channel();
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&stopping);
    let thread = std::thread::spawn(move || worker.run(controls, &stop));
    let bulk = w
        .workers()
        .acquire(w.workers().capacity(), || false)
        .expect("lease")
        .expect("bulk owns all slots");
    sessions.discard_cached();
    assert_eq!(
        reply(&mut client.heartbeat(Arc::clone(&connection)).expect("enqueue")).expect("heartbeat"),
        ControlReply::Heartbeat
    );
    assert_eq!(
        reply(&mut client.disconnect(Arc::clone(&connection)).expect("enqueue"))
            .expect("disconnect"),
        ControlReply::Disconnected { removed: true }
    );
    assert_eq!(
        reply(&mut client.heartbeat(connection).expect("enqueue"))
            .expect_err("closed")
            .code,
        ErrorCode::PermissionDenied
    );
    stopping.store(true, Ordering::Release);
    thread.join().expect("worker stops");
    drop(bulk);
}
#[test]
fn queue_is_bounded_and_worker_loss_rejects_pending_tickets() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let connection = connect(&mut sessions, &s);
    let (client, worker) = channel();
    let mut pending = Vec::new();
    for _ in 0..CAPACITY {
        pending.push(
            client
                .heartbeat(Arc::clone(&connection))
                .expect("bounded slot"),
        );
    }
    let error = client.heartbeat(Arc::clone(&connection)).expect_err("full");
    assert_eq!(error.code, ErrorCode::ResourceLimit);
    assert!(error.retryable);
    drop(worker);
    for mut ticket in pending {
        assert_eq!(
            ticket.poll().expect_err("worker lost").code,
            ErrorCode::OperationCancelled
        );
    }
    assert_eq!(
        client.disconnect(connection).expect_err("closed").code,
        ErrorCode::OperationCancelled
    );
}
#[test]
fn stopping_and_actor_drop_reject_heartbeats_without_false_success() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut sessions = Sessions::open(&w, &DATA.0, &DATA.1).expect("sessions");
    let connection = connect(&mut sessions, &s);
    for stopped in [true, false] {
        let controls = sessions.friend_controls().expect("controls");
        let (client, worker) = channel();
        let mut ticket = client.heartbeat(Arc::clone(&connection)).expect("queued");
        if !stopped {
            drop(sessions);
            worker.run(controls, &AtomicBool::new(false));
            assert_eq!(
                ticket.poll().expect_err("actor dropped").code,
                ErrorCode::OperationCancelled
            );
            return;
        }
        worker.run(controls, &AtomicBool::new(true));
        assert_eq!(
            ticket.poll().expect_err("draining").code,
            ErrorCode::OperationCancelled
        );
    }
}
