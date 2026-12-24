use super::*;
use crate::sessions::friends::tests::{DATA, code, join, seat, setup};
fn host(
    store: &mut Sessions<'_>,
    session: &PlaySession,
    revision: Option<U64>,
    input: FriendHostAction,
    key: &str,
) -> Result<FriendLobbyView> {
    store.host_friend_lobby(
        "host",
        &FriendHostParams {
            session_id: session.session_id,
            expected_session_revision: session.revision,
            expected_lobby_revision: revision,
            idempotency_key: key.into(),
            input,
        },
    )
}
fn open(store: &mut Sessions<'_>, session: &PlaySession, remote: Vec<u32>) -> FriendLobbyView {
    host(
        store,
        session,
        None,
        FriendHostAction::Open {
            remote_seats: remote,
        },
        "open",
    )
    .expect("open")
}
fn owner_choice(store: &mut Sessions<'_>, session: &PlaySession, key: &str) -> SessionMutateParams {
    let view = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("view");
    let d = view.decision.expect("pending");
    SessionMutateParams {
        session_id: session.session_id,
        expected_revision: session.revision,
        idempotency_key: key.into(),
        input: SessionAction::Choose {
            seat: d.controlling_seat,
            assignment_revision: session.assignments[d.controlling_seat as usize].revision,
            decision_id: d.decision_id,
            option: 0.into(),
        },
    }
}
fn ready_all(
    store: &mut Sessions<'_>,
    session: &PlaySession,
    connections: &[&FriendConnection],
) -> FriendLobbyView {
    let mut view = store.friend_lobby(session.session_id).expect("view");
    for s in view
        .seats
        .clone()
        .into_iter()
        .filter(|s| !s.remote && s.controller == SeatController::Human)
    {
        view = host(
            store,
            session,
            Some(view.lobby_revision),
            FriendHostAction::Ready {
                seat: s.seat,
                assignment_revision: s.assignment_revision,
                ready: true,
            },
            &format!("ready-{}", s.seat),
        )
        .expect("ready local");
    }
    for connection in connections {
        view = store
            .ready_friend(
                connection,
                &FriendReadyParams {
                    session_id: session.session_id,
                    expected_lobby_revision: view.lobby_revision,
                    ready: true,
                },
            )
            .expect("ready remote");
    }
    view
}
#[test]
fn lobby_blocks_choices_and_private_projection_until_explicit_all_ready_start() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    let view = open(&mut store, &s, vec![0]);
    let before = crate::sessions::hash(&store.actors[&s.session_id].game);
    assert_eq!(view.phase, FriendLobbyPhase::Lobby);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let choice = owner_choice(&mut store, &s, "premature");
    assert_eq!(
        code(store.mutate("owner", &choice)),
        ErrorCode::InvalidTransition
    );
    assert_eq!(
        code(store.view_friend(
            &p,
            &FriendViewParams {
                session_id: s.session_id
            }
        )),
        ErrorCode::InvalidTransition
    );
    assert_eq!(
        code(store.logs_friend(
            &p,
            &FriendLogsParams {
                session_id: s.session_id,
                cursor: None,
                page_size: None,
                search: None
            }
        )),
        ErrorCode::InvalidTransition
    );
    assert_eq!(
        code(host(
            &mut store,
            &s,
            Some(view.lobby_revision),
            FriendHostAction::Start {},
            "too-soon"
        )),
        ErrorCode::InvalidTransition
    );
    let ready = ready_all(&mut store, &s, &[&c]);
    assert!(ready.seats.iter().all(|s| s.ready));
    let started = host(
        &mut store,
        &s,
        Some(ready.lobby_revision),
        FriendHostAction::Start {},
        "start",
    )
    .expect("lobby fixture");
    assert_eq!(started.phase, FriendLobbyPhase::Started);
    assert_eq!(
        before,
        crate::sessions::hash(&store.actors[&s.session_id].game)
    );
    assert_eq!(store.actors[&s.session_id].session, s);
    assert!(
        !store
            .view_friend(
                &p,
                &FriendViewParams {
                    session_id: s.session_id
                }
            )
            .expect("lobby fixture")
            .players[0]
            .hand
            .is_empty()
    );
    assert_eq!(
        host(
            &mut store,
            &s,
            Some(ready.lobby_revision),
            FriendHostAction::Start {},
            "start"
        )
        .expect("lobby fixture"),
        started
    );
}
#[test]
fn replacing_connection_invalidates_old_handle_and_disconnect_cannot_remove_replacement() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let first = store.connect_friend(&p).expect("lobby fixture");
    let ready = ready_all(&mut store, &s, &[&first]);
    assert!(ready.seats[0].ready);
    let next = store.connect_friend(&p).expect("lobby fixture");
    assert!(
        !store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .seats[0]
            .ready
    );
    assert_eq!(format!("{next:?}"), "FriendConnection([REDACTED])");
    assert_eq!(
        code(store.heartbeat_friend(&first)),
        ErrorCode::PermissionDenied
    );
    assert!(!store.disconnect_friend(&first));
    store.heartbeat_friend(&next).expect("lobby fixture");
    assert!(store.disconnect_friend(&next));
    assert!(!store.disconnect_friend(&next));
    assert_eq!(
        code(store.heartbeat_friend(&next)),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn disconnect_waits_only_at_required_choice_and_reconnect_preserves_original_input_recovery() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let ready = ready_all(&mut store, &s, &[&c]);
    host(
        &mut store,
        &s,
        Some(ready.lobby_revision),
        FriendHostAction::Start {},
        "start",
    )
    .expect("lobby fixture");
    let choice = owner_choice(&mut store, &s, "choice");
    assert!(matches!(
        choice.input,
        SessionAction::Choose { seat: 0, .. }
    ));
    let SessionAction::Choose {
        decision_id,
        option,
        ..
    } = choice.input
    else {
        unreachable!()
    };
    let params = FriendMutationParams {
        session_id: s.session_id,
        expected_revision: s.revision,
        idempotency_key: "remote-choice".into(),
        input: FriendInput::Choose {
            decision_id,
            option,
        },
    };
    assert_eq!(
        code(store.mutate_friend(&p, &params)),
        ErrorCode::PermissionDenied
    );
    store.disconnect_friend(&c);
    assert_eq!(
        store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .waiting_for_seat,
        Some(0)
    );
    assert_eq!(
        code(store.mutate("owner", &choice)),
        ErrorCode::ControllerRequired
    );
    assert_eq!(store.actors[&s.session_id].session.choice_offset.0, 0);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let receipt = store
        .mutate_connected_friend(&c, &params)
        .expect("lobby fixture");
    assert_eq!(receipt.choice_offset.0, 1);
    assert_eq!(
        store
            .mutate_connected_friend(&c, &params)
            .expect("lobby fixture"),
        receipt
    );
    // The next decision belongs to seat one. Seat zero being offline cannot block it.
    store.disconnect_friend(&c);
    assert_eq!(
        store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .waiting_for_seat,
        None
    );
    assert_eq!(
        store.actors[&s.session_id].session.assignments,
        s.assignments
    );
}
#[test]
fn expired_revoked_and_spectator_connections_cannot_ready_or_keep_a_seat_live() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    let (_, spectator) = join(&mut store, &s, FriendRole::Spectator);
    open(&mut store, &s, vec![0]);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let spec = store.connect_friend(&spectator).expect("lobby fixture");
    let ready = ready_all(&mut store, &s, &[&c]);
    let params = FriendReadyParams {
        session_id: s.session_id,
        expected_lobby_revision: ready.lobby_revision,
        ready: true,
    };
    assert_eq!(
        code(store.ready_friend(&spec, &params)),
        ErrorCode::PermissionDenied
    );
    store
        .friend_connections
        .lock()
        .expect("presence")
        .get_mut(&p.participant_id)
        .expect("lobby fixture")
        .seen = Instant::now() - LEASE_TTL;
    assert_eq!(
        code(store.heartbeat_friend(&c)),
        ErrorCode::PermissionDenied
    );
    assert!(
        !store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .seats[0]
            .ready
    );
    let c = store.connect_friend(&p).expect("lobby fixture");
    store.ready_friend(&c, &params).expect("lobby fixture");
    store
        .revoke_friend(s.session_id, p.participant_id)
        .expect("lobby fixture");
    assert_eq!(
        code(store.heartbeat_friend(&c)),
        ErrorCode::PermissionDenied
    );
    assert!(
        !store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .seats[0]
            .connected
    );
}
#[test]
fn lobby_start_is_durable_but_connection_and_remote_readiness_do_not_survive_restart() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (token, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let ready = ready_all(&mut store, &s, &[&c]);
    drop(store);
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let view = store.friend_lobby(s.session_id).expect("lobby fixture");
    assert_eq!(view.phase, FriendLobbyPhase::Lobby);
    assert!(!view.seats[0].ready);
    assert!(view.seats[1].ready);
    assert_eq!(
        code(store.heartbeat_friend(&c)),
        ErrorCode::PermissionDenied
    );
    let p = store
        .reconnect_friend(&token, super::super::FRIEND_PROTOCOL, &s.identity)
        .expect("lobby fixture");
    let c = store.connect_friend(&p).expect("lobby fixture");
    store
        .ready_friend(
            &c,
            &FriendReadyParams {
                session_id: s.session_id,
                expected_lobby_revision: ready.lobby_revision,
                ready: true,
            },
        )
        .expect("lobby fixture");
    let started = host(
        &mut store,
        &s,
        Some(ready.lobby_revision),
        FriendHostAction::Start {},
        "start",
    )
    .expect("lobby fixture");
    drop(store);
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let view = store.friend_lobby(s.session_id).expect("lobby fixture");
    assert_eq!(view.phase, FriendLobbyPhase::Started);
    assert_eq!(view.waiting_for_seat, Some(0));
    assert_eq!(
        host(
            &mut store,
            &s,
            Some(ready.lobby_revision),
            FriendHostAction::Start {},
            "start"
        )
        .expect("lobby fixture"),
        started
    );
    assert_eq!(
        code(store.host_friend_lobby(
            "host",
            &FriendHostParams {
                session_id: s.session_id,
                expected_session_revision: s.revision,
                expected_lobby_revision: Some(ready.lobby_revision),
                idempotency_key: "start".into(),
                input: FriendHostAction::Ready {
                    seat: 1,
                    assignment_revision: 1.into(),
                    ready: true
                }
            }
        )),
        ErrorCode::IdempotencyConflict
    );
}
#[test]
fn handoff_invalidates_ready_and_principal_and_end_records_abandonment_without_winner() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let c = store.connect_friend(&p).expect("lobby fixture");
    let ready = ready_all(&mut store, &s, &[&c]);
    let changed = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: s.session_id,
                expected_revision: s.revision,
                idempotency_key: "handoff".into(),
                input: SessionAction::Handoff {
                    seat: 0,
                    assignment_revision: 1.into(),
                    controller: SeatController::Human,
                },
            },
        )
        .expect("lobby fixture");
    assert_eq!(
        code(store.heartbeat_friend(&c)),
        ErrorCode::PermissionDenied
    );
    assert!(
        !store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .seats[0]
            .ready
    );
    assert_eq!(
        code(host(
            &mut store,
            &s,
            Some(ready.lobby_revision),
            FriendHostAction::Start {},
            "stale-start"
        )),
        ErrorCode::RevisionConflict
    );
    assert_eq!(
        code(host(
            &mut store,
            &changed,
            Some(ready.lobby_revision),
            FriendHostAction::Start {},
            "not-ready"
        )),
        ErrorCode::InvalidTransition
    );
    let ended = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: s.session_id,
                expected_revision: changed.revision,
                idempotency_key: "end".into(),
                input: SessionAction::End,
            },
        )
        .expect("lobby fixture");
    assert_eq!(ended.state, SessionState::Abandoned);
    assert!(
        ended
            .result
            .as_deref()
            .expect("lobby fixture")
            .contains("no winner")
    );
    assert_eq!(
        store
            .friend_lobby(s.session_id)
            .expect("lobby fixture")
            .phase,
        FriendLobbyPhase::Ended
    );
    let serialized =
        serde_json::to_string(&store.friend_lobby(s.session_id).expect("lobby fixture"))
            .expect("lobby fixture");
    for private in [
        "setup_hash",
        "source_run",
        "seed",
        "participant_id",
        "secret-deck",
    ] {
        assert!(!serialized.contains(private));
    }
}
#[test]
fn only_untouched_sessions_and_distinct_human_remote_seats_can_be_hosted() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    for (key, remote) in [("duplicate", vec![0, 0]), ("range", vec![9])] {
        assert_eq!(
            code(host(
                &mut store,
                &s,
                None,
                FriendHostAction::Open {
                    remote_seats: remote
                },
                key
            )),
            ErrorCode::ValidationFailed
        );
    }
    let choice = owner_choice(&mut store, &s, "first");
    let changed = store.mutate("owner", &choice).expect("lobby fixture");
    assert_eq!(
        code(host(
            &mut store,
            &changed,
            None,
            FriendHostAction::Open {
                remote_seats: vec![0]
            },
            "late"
        )),
        ErrorCode::InvalidTransition
    );
}
#[test]
fn journal_corruption_and_unknown_format_fail_closed() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    open(&mut store, &s, vec![0]);
    let saved: (String, String) = store
        .connection
        .query_row(
            "SELECT data,checksum FROM friend_lobbies WHERE session=?1",
            [s.session_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .expect("saved metadata");
    store
        .connection
        .execute("UPDATE friend_lobbies SET checksum='bad'", [])
        .expect("lobby fixture");
    assert_eq!(
        code(store.friend_lobby(s.session_id)),
        ErrorCode::ArtifactCorrupt
    );
    let choice = owner_choice(&mut store, &s, "choice");
    assert_eq!(
        code(store.mutate("owner", &choice)),
        ErrorCode::ArtifactCorrupt
    );
    store
        .connection
        .execute("DELETE FROM friend_lobbies", [])
        .expect("lose head");
    assert_eq!(
        code(store.friend_lobby(s.session_id)),
        ErrorCode::ArtifactCorrupt
    );
    store
        .connection
        .execute(
            "INSERT INTO friend_lobbies VALUES(?1,?2,?3)",
            params![s.session_id.to_string(), saved.0, saved.1],
        )
        .expect("restore head");
    store
        .connection
        .execute("DELETE FROM friend_lobby_sessions", [])
        .expect("lose enrollment");
    assert_eq!(
        code(store.friend_lobby(s.session_id)),
        ErrorCode::ArtifactCorrupt
    );
    store
        .connection
        .execute("UPDATE friend_lobby_format SET version=2", [])
        .expect("lobby fixture");
    drop(store);
    assert_eq!(
        code(Sessions::open(&w, &DATA.0, &DATA.1)),
        ErrorCode::VersionMismatch
    );
}

#[test]
fn connection_capacity_reuses_existing_member_and_prunes_expired_slots() {
    let root = tempfile::tempdir().expect("lobby fixture");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("lobby fixture");
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    let (_, spectator) = join(&mut store, &s, FriendRole::Spectator);
    open(&mut store, &s, vec![0]);
    let _c = store.connect_friend(&p).expect("lobby fixture");
    // Seed the bounded in-memory admission structure, not real transport clients.
    while store.friend_connections.lock().expect("presence").len() < MAX_CONNECTIONS {
        store.friend_connections.lock().expect("presence").insert(
            new_id(),
            Lease {
                nonce: new_id(),
                session: s.session_id,
                role: FriendRole::Spectator,
                seen: Instant::now(),
                ready: false,
            },
        );
    }
    assert_eq!(
        code(store.connect_friend(&spectator)),
        ErrorCode::ResourceLimit
    );
    let c = store.connect_friend(&p).expect("lobby fixture");
    store.heartbeat_friend(&c).expect("lobby fixture");
    let expired = *store
        .friend_connections
        .lock()
        .expect("presence")
        .keys()
        .find(|id| **id != p.participant_id)
        .expect("lobby fixture");
    store
        .friend_connections
        .lock()
        .expect("presence")
        .get_mut(&expired)
        .expect("lobby fixture")
        .seen = Instant::now() - LEASE_TTL;
    store.connect_friend(&spectator).expect("lobby fixture");
    assert_eq!(
        store.friend_connections.lock().expect("presence").len(),
        MAX_CONNECTIONS
    );
}

#[test]
fn own_concession_can_recover_after_completion_and_reconnect_without_reapplying() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let (token, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let c = store.connect_friend(&p).expect("connect");
    let ready = ready_all(&mut store, &s, &[&c]);
    host(
        &mut store,
        &s,
        Some(ready.lobby_revision),
        FriendHostAction::Start {},
        "start",
    )
    .expect("start");
    let params = FriendMutationParams {
        session_id: s.session_id,
        expected_revision: s.revision,
        idempotency_key: "concede".into(),
        input: FriendInput::Concede {},
    };
    let receipt = store.mutate_connected_friend(&c, &params).expect("concede");
    assert_eq!(receipt.state, SessionState::Complete);
    assert_eq!(receipt.choice_offset.0, 0);
    drop(store);
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("restart");
    let p = store
        .reconnect_friend(&token, super::super::FRIEND_PROTOCOL, &s.identity)
        .expect("reconnect ended member");
    let c = store
        .connect_friend(&p)
        .expect("read/receipt connection to ended game");
    assert_eq!(
        store
            .mutate_connected_friend(&c, &params)
            .expect("same receipt"),
        receipt
    );
    let before = crate::sessions::hash(&store.actors[&s.session_id].game);
    let mut another = params.clone();
    another.idempotency_key = "new-concede".into();
    another.expected_revision = receipt.revision;
    assert_eq!(
        code(store.mutate_connected_friend(&c, &another)),
        ErrorCode::InvalidTransition
    );
    // Rejected mutations deliberately discard the cache; inspect recovered state.
    store
        .friend_lobby(s.session_id)
        .expect("recover after rejected input");
    assert_eq!(
        before,
        crate::sessions::hash(&store.actors[&s.session_id].game)
    );
    store.disconnect_friend(&c);
    assert_eq!(
        code(store.view_connected_friend(
            &c,
            &FriendViewParams {
                session_id: s.session_id
            }
        )),
        ErrorCode::PermissionDenied
    );
}

#[test]
fn transport_join_preflights_lobby_and_capacity_without_consuming_invitation() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend(s.session_id, seat(&s, 0))
        .expect("invite");
    let reconnect = super::super::FriendToken::new_reconnect().expect("reconnect");
    assert_eq!(
        code(store.join_connected_friend(
            &invitation.token,
            &reconnect,
            super::super::FRIEND_PROTOCOL,
            &s.identity
        )),
        ErrorCode::PermissionDenied
    );
    let unconsumed = || {
        store
            .connection
            .query_row(
                "SELECT consumed_by FROM friend_invitations WHERE id=?1",
                [invitation.invitation_id.to_string()],
                |r| r.get::<_, Option<String>>(0),
            )
            .expect("invite")
    };
    assert_eq!(unconsumed(), None);
    open(&mut store, &s, vec![0]);
    {
        let mut leases = store.friend_connections.lock().expect("presence");
        for _ in 0..MAX_CONNECTIONS {
            leases.insert(
                new_id(),
                Lease {
                    nonce: new_id(),
                    session: s.session_id,
                    role: FriendRole::Spectator,
                    seen: Instant::now(),
                    ready: false,
                },
            );
        }
    }
    assert_eq!(
        code(store.join_connected_friend(
            &invitation.token,
            &reconnect,
            super::super::FRIEND_PROTOCOL,
            &s.identity
        )),
        ErrorCode::ResourceLimit
    );
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT consumed_by FROM friend_invitations WHERE id=?1",
                [invitation.invitation_id.to_string()],
                |r| r.get::<_, Option<String>>(0)
            )
            .expect("not consumed"),
        None
    );
    store.friend_connections.lock().expect("presence").clear();
    let (_, connection) = store
        .join_connected_friend(
            &invitation.token,
            &reconnect,
            super::super::FRIEND_PROTOCOL,
            &s.identity,
        )
        .expect("same invitation remains usable");
    store
        .heartbeat_friend(&connection)
        .expect("live connection");
}
#[test]
fn activity_observer_tracks_disconnect_expiry_and_actor_lifetime_without_game_work() {
    let root = tempfile::tempdir().expect("temp");
    let (w, s) = setup(root.path());
    let mut store = Sessions::open(&w, &DATA.0, &DATA.1).expect("store");
    let activity = store.friend_activity();
    assert_eq!(activity.active_count(), 0);
    let (_, p) = join(&mut store, &s, seat(&s, 0));
    open(&mut store, &s, vec![0]);
    let connection = store.connect_friend(&p).expect("connect");
    assert_eq!(activity.active_count(), 1);
    store.discard_cached();
    assert_eq!(activity.active_count(), 1);
    assert!(store.actors.is_empty());
    assert!(store.disconnect_friend(&connection));
    assert_eq!(activity.active_count(), 0);
    let _connection = store.connect_friend(&p).expect("reconnect");
    store
        .friend_connections
        .lock()
        .expect("presence")
        .get_mut(&p.participant_id())
        .expect("lease")
        .seen = Instant::now() - LEASE_TTL;
    assert_eq!(activity.active_count(), 0);
    let _connection = store.connect_friend(&p).expect("fresh");
    assert_eq!(activity.active_count(), 1);
    drop(store);
    assert_eq!(activity.active_count(), 0);
}
