use super::*;
use crate::sessions::friends::tests::{DATA, code, join, seat, setup};
fn open(store: &mut Sessions<'_>, s: &PlaySession) {
    store
        .host_friend_lobby(
            "owner",
            &FriendHostParams {
                session_id: s.session_id,
                expected_session_revision: s.revision,
                expected_lobby_revision: None,
                idempotency_key: "open".into(),
                input: FriendHostAction::Open {
                    remote_seats: vec![0],
                },
            },
        )
        .expect("lobby");
}
fn handoff(s: &PlaySession, seat: u32) -> SessionMutateParams {
    SessionMutateParams {
        session_id: s.session_id,
        expected_revision: s.revision,
        idempotency_key: format!("handoff-{seat}"),
        input: SessionAction::Handoff {
            seat,
            assignment_revision: 1.into(),
            controller: SeatController::Human,
        },
    }
}
fn pending(store: &Sessions<'_>, s: &PlaySession) -> Option<String> {
    store.connection.query_row("SELECT json_extract(data,'$.post_hash') FROM play_inputs WHERE session=?1 ORDER BY revision DESC LIMIT 1",[s.session_id.to_string()],|r|r.get(0)).expect("pending record")
}
#[test]
fn read_only_control_heartbeats_do_not_recover_cache_or_touch_journals() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connect");
    let mut controls = store.friend_controls().expect("controls");
    assert!(
        controls
            .connection
            .execute("UPDATE friend_members SET revoked=1", [])
            .is_err(),
        "read-only handle cannot mutate membership"
    );
    store.discard_cached();
    let before: (String, u64) = store
        .connection
        .query_row(
            "SELECT data,(SELECT COUNT(*) FROM friend_log_rows) FROM play_sessions WHERE id=?1",
            [s.session_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("before");
    controls.heartbeat(&c).expect("metadata heartbeat");
    store
        .heartbeat_friend(&c)
        .expect("same bounded actor helper");
    assert!(store.actors.is_empty());
    let after: (String, u64) = store
        .connection
        .query_row(
            "SELECT data,(SELECT COUNT(*) FROM friend_log_rows) FROM play_sessions WHERE id=?1",
            [s.session_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("after");
    assert_eq!(before, after);
}
#[test]
fn prepared_handoff_revokes_old_connection_without_running_native_recovery() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connect");
    let mut controls = store.friend_controls().expect("controls");
    store.fault_after_prepare = true;
    assert!(store.mutate("owner", &handoff(&s, 0)).is_err());
    assert!(store.actors.is_empty());
    assert_eq!(pending(&store, &s), None);
    assert_eq!(code(controls.heartbeat(&c)), ErrorCode::PermissionDenied);
    assert!(store.actors.is_empty());
    assert_eq!(pending(&store, &s), None);
    store.fault_after_prepare = false;
    assert_eq!(
        code(store.authorize_friend(&p, s.session_id)),
        ErrorCode::PermissionDenied
    );
    assert!(pending(&store, &s).is_some());
}
#[test]
fn prepared_choice_can_keep_connection_live_without_settling_or_reapplying_it() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connect");
    let ready = store
        .host_friend_lobby(
            "owner",
            &FriendHostParams {
                session_id: s.session_id,
                expected_session_revision: s.revision,
                expected_lobby_revision: Some(1.into()),
                idempotency_key: "ready-local".into(),
                input: FriendHostAction::Ready {
                    seat: 1,
                    assignment_revision: 1.into(),
                    ready: true,
                },
            },
        )
        .expect("local ready");
    store
        .ready_friend(
            &c,
            &FriendReadyParams {
                session_id: s.session_id,
                expected_lobby_revision: ready.lobby_revision,
                ready: true,
            },
        )
        .expect("remote ready");
    store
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
    let view = store
        .view(&SessionViewParams {
            session_id: s.session_id,
            seat: Some(0),
        })
        .expect("view");
    let d = view.decision.expect("decision");
    let mut controls = store.friend_controls().expect("controls");
    store.fault_after_prepare = true;
    let params = FriendMutationParams {
        session_id: s.session_id,
        expected_revision: s.revision,
        idempotency_key: "choose".into(),
        input: FriendInput::Choose {
            decision_id: d.decision_id,
            option: 0.into(),
        },
    };
    assert!(store.mutate_connected_friend(&c, &params).is_err());
    assert!(store.actors.is_empty());
    controls
        .heartbeat(&c)
        .expect("prepared choice does not revoke ownership");
    assert!(store.actors.is_empty());
    assert_eq!(pending(&store, &s), None);
    store.fault_after_prepare = false;
    let receipt = store
        .mutate_connected_friend(&c, &params)
        .expect("original choice recovery");
    assert_eq!(receipt.choice_offset.0, 1);
    assert_eq!(
        store
            .mutate_connected_friend(&c, &params)
            .expect("exact retry"),
        receipt
    );
    controls.heartbeat(&c).expect("current after recovery");
}
#[test]
fn replacement_revocation_and_stale_disconnect_apply_to_independent_controls() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let old = store.connect_friend(&p).expect("connect");
    let mut controls = store.friend_controls().expect("controls");
    let next = store.connect_friend(&p).expect("replace");
    assert_eq!(code(controls.heartbeat(&old)), ErrorCode::PermissionDenied);
    assert!(!controls.disconnect(&old));
    controls.heartbeat(&next).expect("replacement lives");
    store
        .revoke_friend(s.session_id, p.participant_id())
        .expect("revoke");
    assert_eq!(code(controls.heartbeat(&next)), ErrorCode::PermissionDenied);
    assert!(controls.disconnect(&next));
    assert!(!controls.disconnect(&next));
}
#[test]
fn expiration_and_actor_drop_cannot_be_renewed_by_a_surviving_handle() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connect");
    let mut controls = store.friend_controls().expect("controls");
    store
        .friend_connections
        .lock()
        .expect("presence")
        .get_mut(&p.participant_id())
        .expect("lease")
        .seen = Instant::now() - LEASE_TTL;
    assert_eq!(code(controls.heartbeat(&c)), ErrorCode::PermissionDenied);
    let current = store.connect_friend(&p).expect("fresh connection");
    controls.heartbeat(&current).expect("fresh");
    drop(store);
    assert!(!controls.is_active());
    assert_eq!(
        code(controls.heartbeat(&current)),
        ErrorCode::PermissionDenied
    );
    assert!(!controls.disconnect(&current));
    let mut restarted = Sessions::open(&w, &DATA.0, &DATA.1).expect("restart");
    assert_eq!(
        code(restarted.heartbeat_friend(&current)),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn wal_writer_and_saturated_cpu_budget_do_not_block_read_only_heartbeats() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = Arc::new(store.connect_friend(&p).expect("connect"));
    let mut controls = store.friend_controls().expect("controls");
    store.discard_cached();
    let _bulk = w
        .workers()
        .acquire(w.workers().capacity(), || false)
        .expect("budget")
        .expect("held");
    let transaction = store
        .connection
        .unchecked_transaction()
        .expect("transaction");
    transaction
        .execute("UPDATE friend_members SET revoked=revoked", [])
        .expect("uncommitted writer");
    let (sent, received) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::spawn(move || {
        sent.send(controls.heartbeat(&c)).expect("reply");
    });
    received
        .recv_timeout(Duration::from_secs(5))
        .expect("no dependency on actor/CPU/writer")
        .expect("heartbeat");
    thread.join().expect("control thread");
    transaction.rollback().expect("rollback");
    assert!(store.actors.is_empty());
}
#[test]
fn corrupt_or_missing_control_metadata_fails_closed_without_renewing_presence() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connect");
    let mut controls = store.friend_controls().expect("controls");
    let before = store.friend_connections.lock().expect("presence")[&p.participant_id()].seen;
    let original: String = store
        .connection
        .query_row(
            "SELECT data FROM play_sessions WHERE id=?1",
            [s.session_id.to_string()],
            |r| r.get(0),
        )
        .expect("metadata");
    store
        .connection
        .execute("UPDATE play_sessions SET data=?1", ["x".repeat(65537)])
        .expect("corrupt");
    assert_eq!(code(controls.heartbeat(&c)), ErrorCode::ArtifactCorrupt);
    assert_eq!(
        store.friend_connections.lock().expect("presence")[&p.participant_id()].seen,
        before
    );
    store
        .connection
        .execute("UPDATE play_sessions SET data=?1", [original])
        .expect("restore");
    store
        .connection
        .execute("DELETE FROM friend_lobbies", [])
        .expect("lose metadata");
    assert_eq!(code(controls.heartbeat(&c)), ErrorCode::ArtifactCorrupt);
    assert_eq!(
        store.friend_connections.lock().expect("presence")[&p.participant_id()].seen,
        before
    );
}
#[test]
fn other_seat_prepared_handoff_does_not_revoke_this_seat_or_spectator() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    let (_, spectator) = join(&mut store, &s, FriendRole::Spectator);
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("seat");
    let sc = store.connect_friend(&spectator).expect("spectator");
    let mut controls = store.friend_controls().expect("controls");
    store.fault_after_prepare = true;
    assert!(store.mutate("owner", &handoff(&s, 1)).is_err());
    controls.heartbeat(&c).expect("other seat");
    controls.heartbeat(&sc).expect("public spectator");
    assert_eq!(pending(&store, &s), None);
    assert!(store.actors.is_empty());
}

#[test]
fn control_handles_are_workspace_bound_even_for_identical_engine_data() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s);
    let c = store.connect_friend(&p).expect("connection");
    let second = tempfile::tempdir().expect("second");
    let (other, _) = setup(second.path());
    let other_store = Sessions::open(&other, &DATA.0, &DATA.1).expect("other store");
    let mut controls = other_store.friend_controls().expect("other controls");
    assert_eq!(code(controls.heartbeat(&c)), ErrorCode::PermissionDenied);
    assert!(!controls.disconnect(&c));
    store
        .heartbeat_friend(&c)
        .expect("original workspace remains live");
}
