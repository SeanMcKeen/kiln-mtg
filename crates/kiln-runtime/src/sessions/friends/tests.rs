use super::*;
use crate::{Workspace, executor::ManagedExecutor};
use kiln_protocol::workspace::*;
use std::{path::Path, sync::LazyLock};
pub(super) static DATA: LazyLock<(kiln_data::CardDb, kiln_sim::library::Library)> =
    LazyLock::new(|| {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cards-mini.jsonl");
        let (db, _) = kiln_data::build(&kiln_data::BuildInput {
            oracle_cards: &path,
            rulings: None,
            source: "fixture/cards-mini".into(),
            source_date: "2026-10-20".into(),
        })
        .expect("fixture");
        let library = kiln_sim::library::Library::build(&db, &[], &Default::default());
        (db, library)
    });
pub(super) fn setup(root: &Path) -> (Workspace, PlaySession) {
    let workspace = Workspace::open(root).expect("workspace");
    let text = "Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n";
    let value = serde_json::json!({"spec":"kiln-spec/1","name":"private-host","mode":"pod","games":1,"seed":18446744073709551615u64,"seating":"fixed","limits":{"coverage":"allow","max_turns":3},"decks":[{"id":"secret-deck-a","source":{"text":text}},{"id":"secret-deck-b","source":{"text":text}}],"policies":{"default":{"kind":"passive"}}});
    let job = ManagedExecutor::new(&workspace, &DATA.0, &DATA.1)
        .submit(
            "owner",
            "setup",
            kiln_protocol::load_spec(&value.to_string())
                .expect("spec")
                .spec,
            root,
            ExecutionProfile {
                worker_slots: 1,
                retention: Retention::Detailed,
                billing_route: BillingRoute::LocalOrExternal,
            },
        )
        .expect("frozen");
    let session = Sessions::open(&workspace, &DATA.0, &DATA.1)
        .expect("store")
        .create(
            "owner",
            &SessionCreateParams {
                run_id: job.run_id,
                game_index: 0.into(),
                controllers: vec![SeatController::Human; 2],
                idempotency_key: "create".into(),
            },
        )
        .expect("session");
    (workspace, session)
}
pub(super) fn seat(session: &PlaySession, seat: u32) -> FriendRole {
    FriendRole::Seat {
        seat,
        assignment_revision: session.assignments[seat as usize].revision,
    }
}
pub(super) fn code<T: fmt::Debug>(result: Result<T>) -> ErrorCode {
    match result.expect_err("must reject") {
        crate::Error::Command(e) => e.code,
        other => panic!("unexpected error: {other}"),
    }
}
pub(super) fn join(
    store: &mut Sessions<'_>,
    session: &PlaySession,
    role: FriendRole,
) -> (FriendToken, FriendPrincipal) {
    let invitation = store
        .invite_friend_at(session.session_id, role, 1000)
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    let principal = store
        .join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1001,
        )
        .expect("join");
    (reconnect, principal)
}
fn choose(
    store: &mut Sessions<'_>,
    principal: &FriendPrincipal,
    session: &PlaySession,
    key: &str,
) -> FriendMutationParams {
    let FriendRole::Seat { seat, .. } = store
        .authorize_friend(principal, session.session_id)
        .expect("role")
    else {
        panic!("seat")
    };
    let view = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(seat),
        })
        .expect("owner fixture view");
    FriendMutationParams {
        session_id: session.session_id,
        expected_revision: session.revision,
        idempotency_key: key.into(),
        input: FriendInput::Choose {
            decision_id: view.decision.expect("own decision").decision_id,
            option: 0.into(),
        },
    }
}

#[test]
fn canonical_random_tokens_redact_debug_and_persist_only_hashes() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    let secret = invitation.token.expose_secret();
    let recovery = reconnect.expose_secret();
    assert_eq!(
        FriendToken::parse_secret(&secret)
            .expect("roundtrip")
            .expose_secret(),
        secret
    );
    assert_eq!(
        FriendToken::parse_secret(&recovery)
            .expect("roundtrip")
            .expose_secret(),
        recovery
    );
    assert_eq!(format!("{:?}", invitation.token), "FriendToken([REDACTED])");
    assert!(!format!("{invitation:?}").contains(&secret));
    let third = FriendToken::new_reconnect().expect("random");
    assert_ne!(reconnect.verifier, third.verifier);
    for bad in [secret.to_uppercase(),format!("{secret}:extra"),format!(" {secret}"),secret[..secret.len()-1].into(),"x".repeat(1000),format!("kiln-invite-1:{}:{}",Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),"g".repeat(64)),"kiln-invite-1:00000000-0000-0000-0000-000000000000:0000000000000000000000000000000000000000000000000000000000000000".into()] {
        let error=FriendToken::parse_secret(&bad).expect_err("invalid");assert!(!error.to_string().contains(&bad));
    }
    store
        .join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1001,
        )
        .expect("join");
    for suffix in ["", "-wal"] {
        let bytes = std::fs::read(
            workspace
                .root()
                .join(format!(".kiln/sessions.sqlite{suffix}")),
        )
        .expect("database");
        for token in [&invitation.token, &reconnect] {
            assert!(
                !bytes
                    .windows(token.verifier.len())
                    .any(|row| row == token.verifier)
            );
            assert!(
                !bytes
                    .windows(token.expose_secret().len())
                    .any(|row| row == token.expose_secret().as_bytes())
            );
        }
    }
}
#[test]
fn invitation_expiry_version_and_role_checks_do_not_consume_or_change_game() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    assert_eq!(invitation.expires_at_unix, 1900);
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &reconnect,
            "kiln-workspace/1",
            &session.identity,
            1001
        )),
        ErrorCode::VersionMismatch
    );
    let mut wrong = session.identity.clone();
    wrong.build_hash.push_str("-other");
    assert_eq!(
        code(store.join_friend_at(&invitation.token, &reconnect, FRIEND_PROTOCOL, &wrong, 1001)),
        ErrorCode::VersionMismatch
    );
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1900
        )),
        ErrorCode::PermissionDenied
    );
    let mut forged = FriendToken::parse_secret(&invitation.token.expose_secret()).expect("copy");
    forged.verifier[0] ^= 1;
    assert_eq!(
        code(store.join_friend_at(
            &forged,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1001
        )),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.join_friend_at(
            &reconnect,
            &invitation.token,
            FRIEND_PROTOCOL,
            &session.identity,
            1001
        )),
        ErrorCode::PermissionDenied
    );
    let principal = store
        .join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1899,
        )
        .expect("unconsumed");
    assert_eq!(
        store
            .authorize_friend(&principal, session.session_id)
            .expect("role"),
        seat(&session, 0)
    );
    assert_eq!(
        store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None
            })
            .expect("view")
            .session,
        session
    );
}
#[test]
fn uncertain_join_recovers_only_with_same_reconnect_verifier_across_restart() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    let first = store
        .join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1001,
        )
        .expect("join");
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let retry = store
        .join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1002,
        )
        .expect("same join");
    assert_eq!(first.participant_id(), retry.participant_id());
    assert_eq!(
        store
            .connection
            .query_row("SELECT COUNT(*) FROM friend_members", [], |r| r
                .get::<_, u64>(0))
            .expect("count"),
        1
    );
    let other = FriendToken::new_reconnect().expect("other");
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &other,
            FRIEND_PROTOCOL,
            &session.identity,
            1002
        )),
        ErrorCode::PermissionDenied
    );
    let mut same_selector = FriendToken::parse_secret(&reconnect.expose_secret()).expect("copy");
    same_selector.verifier[31] ^= 1;
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &same_selector,
            FRIEND_PROTOCOL,
            &session.identity,
            1002
        )),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1900
        )),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        store
            .reconnect_friend(&reconnect, FRIEND_PROTOCOL, &session.identity)
            .expect("reconnect after invitation expiry")
            .participant_id(),
        first.participant_id()
    );
}
#[test]
fn revoked_members_cached_principals_and_invitations_fail_after_restart() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("invite");
    let reconnect = FriendToken::new_reconnect().expect("reconnect");
    assert!(
        store
            .revoke_friend_invitation(session.session_id, invitation.invitation_id)
            .expect("revoke")
    );
    assert!(
        !store
            .revoke_friend_invitation(session.session_id, invitation.invitation_id)
            .expect("idempotent revoke")
    );
    assert_eq!(
        code(store.join_friend_at(
            &invitation.token,
            &reconnect,
            FRIEND_PROTOCOL,
            &session.identity,
            1001
        )),
        ErrorCode::PermissionDenied
    );
    let (token, principal) = join(&mut store, &session, seat(&session, 0));
    assert!(
        !store
            .revoke_friend(new_id(), principal.participant_id())
            .expect("wrong session")
    );
    assert!(
        store
            .revoke_friend(session.session_id, principal.participant_id())
            .expect("revoke")
    );
    assert_eq!(
        code(store.authorize_friend(&principal, session.session_id)),
        ErrorCode::PermissionDenied
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    assert_eq!(
        code(store.reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)),
        ErrorCode::PermissionDenied
    );
    let (_, replacement) = join(&mut store, &session, seat(&session, 0));
    assert_ne!(principal.participant_id(), replacement.participant_id());
}
#[test]
fn handoff_revokes_old_member_invitation_and_even_saved_mutation_receipt() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let unused = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("unused invite");
    let (token, principal) = join(&mut store, &session, seat(&session, 0));
    let input = choose(&mut store, &principal, &session, "first-choice");
    let receipt = store.mutate_friend(&principal, &input).expect("choose");
    let handed = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: session.session_id,
                expected_revision: receipt.revision,
                idempotency_key: "handoff".into(),
                input: SessionAction::Handoff {
                    seat: 0,
                    assignment_revision: session.assignments[0].revision,
                    controller: SeatController::Human,
                },
            },
        )
        .expect("handoff same controller still new assignment");
    assert_ne!(
        handed.assignments[0].revision,
        session.assignments[0].revision
    );
    assert_eq!(
        code(store.authorize_friend(&principal, session.session_id)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.mutate_friend(&principal, &input)),
        ErrorCode::PermissionDenied
    );
    let next = FriendToken::new_reconnect().expect("reconnect");
    assert_eq!(
        code(store.join_friend_at(
            &unused.token,
            &next,
            FRIEND_PROTOCOL,
            &session.identity,
            1002
        )),
        ErrorCode::PermissionDenied
    );
    let (_, replacement) = join(&mut store, &handed, seat(&handed, 0));
    assert_eq!(
        store
            .authorize_friend(&replacement, session.session_id)
            .expect("new role"),
        seat(&handed, 0)
    );
}
#[test]
fn scoped_inputs_deny_spectators_wrong_session_and_wrong_decider_without_mutation() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, observer) = join(&mut store, &session, FriendRole::Spectator);
    let (_, other) = join(&mut store, &session, seat(&session, 1));
    let (_, player) = join(&mut store, &session, seat(&session, 0));
    let input = choose(&mut store, &player, &session, "choice");
    assert_eq!(
        code(store.mutate_friend(&observer, &input)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.mutate_friend(&other, &input)),
        ErrorCode::StaleDecision
    );
    let mut wrong = input.clone();
    wrong.session_id = new_id();
    assert_eq!(
        code(store.mutate_friend(&player, &wrong)),
        ErrorCode::PermissionDenied
    );
    let root2 = tempfile::tempdir().expect("other root");
    let (other_workspace, _) = setup(root2.path());
    let mut other_store = Sessions::open(&other_workspace, &DATA.0, &DATA.1).expect("other store");
    assert_eq!(
        code(other_store.authorize_friend(&player, session.session_id)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None
            })
            .expect("view")
            .session,
        session
    );
    assert_eq!(
        store
            .authorize_friend(&observer, session.session_id)
            .expect("spectator"),
        FriendRole::Spectator
    );
}
#[test]
fn choice_receipts_recover_once_and_own_concession_works_outside_priority() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, player) = join(&mut store, &session, seat(&session, 0));
    let input = choose(&mut store, &player, &session, "choice");
    let receipt = store.mutate_friend(&player, &input).expect("choose");
    assert_eq!(receipt.choice_offset, U64(1));
    assert_eq!(
        store.mutate_friend(&player, &input).expect("retry"),
        receipt
    );
    let json = serde_json::to_value(&receipt).expect("receipt");
    assert_eq!(
        json.as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["choice_offset", "revision", "session_id", "state"]
    );
    for secret in [&session.setup_hash, "secret-deck-a", "secret-deck-b"] {
        assert!(!json.to_string().contains(secret));
    }
    assert!(!json.to_string().contains(&session.source_run.to_string()));
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let player = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("reconnect");
    assert_eq!(
        store.mutate_friend(&player, &input).expect("durable retry"),
        receipt
    );
    let mut changed = input.clone();
    changed.input = FriendInput::Concede {};
    assert_eq!(
        code(store.mutate_friend(&player, &changed)),
        ErrorCode::IdempotencyConflict
    );
    let concede = FriendMutationParams {
        session_id: session.session_id,
        expected_revision: receipt.revision,
        idempotency_key: "concede".into(),
        input: FriendInput::Concede {},
    };
    let ended = store
        .mutate_friend(&player, &concede)
        .expect("own concession while other seat deciding");
    assert_eq!(ended.state, SessionState::Complete);
    assert_eq!(
        store
            .mutate_friend(&player, &concede)
            .expect("concede retry"),
        ended
    );
    assert_eq!(
        store
            .mutate_friend(&player, &input)
            .expect("old success after ended"),
        receipt
    );
    assert_eq!(
        code(store.invite_friend_at(session.session_id, FriendRole::Spectator, 1001)),
        ErrorCode::InvalidTransition
    );
}
#[test]
fn competing_invitations_preserve_one_member_per_assignment_and_no_selector_reuse() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let first = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("first");
    let second = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("second");
    let a = FriendToken::new_reconnect().expect("a");
    let b = FriendToken::new_reconnect().expect("b");
    let principal = store
        .join_friend_at(&first.token, &a, FRIEND_PROTOCOL, &session.identity, 1001)
        .expect("first joins");
    assert_eq!(
        code(store.join_friend_at(&second.token, &b, FRIEND_PROTOCOL, &session.identity, 1001)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.invite_friend_at(session.session_id, seat(&session, 0), 1001)),
        ErrorCode::InvalidTransition
    );
    let spectator = store
        .invite_friend_at(session.session_id, FriendRole::Spectator, 1001)
        .expect("spectator");
    assert_eq!(
        code(store.join_friend_at(
            &spectator.token,
            &a,
            FRIEND_PROTOCOL,
            &session.identity,
            1002
        )),
        ErrorCode::PermissionDenied
    );
    store
        .revoke_friend(session.session_id, principal.participant_id())
        .expect("revoke");
    assert_eq!(
        code(store.join_friend_at(
            &spectator.token,
            &a,
            FRIEND_PROTOCOL,
            &session.identity,
            1002
        )),
        ErrorCode::PermissionDenied
    );
    store
        .join_friend_at(&second.token, &b, FRIEND_PROTOCOL, &session.identity, 1002)
        .expect("unused invite after vacancy");
}
#[test]
fn credential_schema_rejects_corruption_and_unknown_versions_without_repair() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, principal) = join(&mut store, &session, seat(&session, 0));
    assert!(
        store
            .connection
            .execute(
                "UPDATE friend_members SET assignment_revision=NULL WHERE id=?1",
                params![principal.participant_id().to_string()]
            )
            .is_err()
    );
    assert!(
        store
            .connection
            .execute(
                "UPDATE friend_members SET token_hash=?1",
                params![[0u8; 31].as_slice()]
            )
            .is_err()
    );
    store
        .connection
        .execute_batch("UPDATE friend_format SET version=2; DROP TABLE friend_invitations;")
        .expect("future schema");
    drop(store);
    assert_eq!(
        code(Sessions::open(&workspace, &DATA.0, &DATA.1)),
        ErrorCode::VersionMismatch
    );
    let connection =
        Connection::open(workspace.root().join(".kiln/sessions.sqlite")).expect("connection");
    assert!(
        !connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='friend_invitations')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .expect("not repaired")
    );
}
#[test]
fn invitation_capacity_is_bounded_and_expired_rows_are_reclaimed() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let tx = store.connection.transaction().expect("tx");
    for _ in 0..MAX_PENDING_PER_SESSION {
        tx.execute(
            "INSERT INTO friend_invitations(id,session,token_hash,expires) VALUES(?1,?2,?3,1900)",
            params![
                new_id().to_string(),
                session.session_id.to_string(),
                [0u8; 32].as_slice()
            ],
        )
        .expect("seed bounded rows");
    }
    tx.commit().expect("commit");
    assert_eq!(
        code(store.invite_friend_at(session.session_id, FriendRole::Spectator, 1001)),
        ErrorCode::ResourceLimit
    );
    store
        .invite_friend_at(session.session_id, FriendRole::Spectator, 1900)
        .expect("expired rows reclaimed");
    assert_eq!(
        store
            .connection
            .query_row("SELECT COUNT(*) FROM friend_invitations", [], |r| r
                .get::<_, u64>(0))
            .expect("count"),
        1
    );
    assert_eq!(
        code(store.invite_friend_at(session.session_id, FriendRole::Spectator, u64::MAX)),
        ErrorCode::ValidationFailed
    );
}

#[test]
fn prepared_friend_choice_recovers_without_second_application_or_new_authority() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, principal) = join(&mut store, &session, seat(&session, 0));
    let input = choose(&mut store, &principal, &session, "prepared");
    store.fault_after_prepare = true;
    assert!(matches!(
        store.mutate_friend(&principal, &input),
        Err(crate::Error::Io(_))
    ));
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let principal = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("reconnect recovers actor");
    let receipt = store
        .mutate_friend(&principal, &input)
        .expect("prepared response recovery");
    assert_eq!(receipt.choice_offset, U64(1));
    assert_eq!(receipt.revision, U64(session.revision.0 + 1));
    assert_eq!(
        store
            .mutate_friend(&principal, &input)
            .expect("deduplicated"),
        receipt
    );
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM play_inputs WHERE session=?1",
                params![session.session_id.to_string()],
                |r| r.get::<_, u64>(0)
            )
            .expect("one input"),
        1
    );
}
#[test]
fn protocol_and_engine_mismatch_on_reconnect_never_establish_authority() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, principal) = join(&mut store, &session, seat(&session, 0));
    assert_eq!(
        code(store.reconnect_friend(&token, "kiln-workspace/1", &session.identity)),
        ErrorCode::VersionMismatch
    );
    let mut wrong = session.identity.clone();
    wrong.pool_hash.push('0');
    assert_eq!(
        code(store.reconnect_friend(&token, FRIEND_PROTOCOL, &wrong)),
        ErrorCode::VersionMismatch
    );
    assert_eq!(
        store
            .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
            .expect("valid reconnect")
            .participant_id(),
        principal.participant_id()
    );
    let handed = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: session.session_id,
                expected_revision: session.revision,
                idempotency_key: "rust-handoff".into(),
                input: SessionAction::Handoff {
                    seat: 1,
                    assignment_revision: session.assignments[1].revision,
                    controller: SeatController::RustPolicy,
                },
            },
        )
        .expect("handoff");
    assert_eq!(
        code(store.invite_friend_at(session.session_id, seat(&handed, 1), 1000)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.invite_friend_at(
            session.session_id,
            FriendRole::Seat {
                seat: 8,
                assignment_revision: 1.into()
            },
            1000
        )),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn simultaneous_joins_commit_one_winner_without_changing_session_revision() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let invitation = store
        .invite_friend_at(session.session_id, seat(&session, 0), 1000)
        .expect("invite");
    let invitation_text = invitation.token.expose_secret();
    drop(store);
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..2 {
            let workspace = &workspace;
            let session = &session;
            let barrier = &barrier;
            let invitation_text = &invitation_text;
            threads.push(scope.spawn(move || {
                let mut store =
                    Sessions::open(workspace, &DATA.0, &DATA.1).expect("independent connection");
                let invitation = FriendToken::parse_secret(invitation_text).expect("invitation");
                let reconnect = FriendToken::new_reconnect().expect("reconnect");
                barrier.wait();
                store.join_friend_at(
                    &invitation,
                    &reconnect,
                    FRIEND_PROTOCOL,
                    &session.identity,
                    1001,
                )
            }));
        }
        threads
            .into_iter()
            .map(|t| t.join().expect("worker"))
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    for result in results.into_iter().filter(Result::is_err) {
        assert_eq!(code(result), ErrorCode::PermissionDenied);
    }
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    assert_eq!(
        store
            .connection
            .query_row("SELECT COUNT(*) FROM friend_members", [], |r| r
                .get::<_, u64>(0))
            .expect("count"),
        1
    );
    assert_eq!(
        store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None
            })
            .expect("view")
            .session,
        session
    );
}
