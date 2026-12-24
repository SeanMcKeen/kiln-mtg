use super::*;
use crate::sessions::friends::FRIEND_PROTOCOL;
use crate::sessions::friends::tests::{DATA, code, join, seat, setup};
use kiln_engine::{Action, CardPool, GameBuilder, PermanentOpts, decision::CardPurpose};
use std::sync::Arc;

fn fixture() -> Game {
    let pool = Arc::new(CardPool::test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let bear = pool.by_name("Test Bear").expect("bear");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let mut builder = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![forest, bear])
        .hand(PlayerId(1), vec![bolt])
        .library(PlayerId(0), vec![bolt; 10])
        .library(PlayerId(1), vec![bear; 10]);
    for _ in 0..4 {
        builder = builder.permanent(PlayerId(0), forest, PermanentOpts::default());
    }
    builder.build()
}
fn session() -> PlaySession {
    PlaySession {
        session_id: crate::new_id(),
        name: "PRIVATE SESSION NAME".into(),
        revision: 1.into(),
        state: SessionState::Running,
        identity: EngineIdentity {
            engine_version: "private-engine".into(),
            build_hash: "private-build".into(),
            card_db_hash: "private-data".into(),
            pool_hash: "private-pool".into(),
        },
        source_run: crate::new_id(),
        setup_hash: "PRIVATE SETUP HASH".into(),
        choice_offset: 0.into(),
        assignments: (0..2)
            .map(|seat| SeatAssignment {
                seat,
                controller: SeatController::Human,
                revision: 1.into(),
            })
            .collect(),
        result: None,
    }
}
fn role(seat: u32) -> FriendRole {
    FriendRole::Seat {
        seat,
        assignment_revision: 1.into(),
    }
}
fn no_raw_ids(game: &Game, json: &str) {
    for zone in [
        ZoneId::Hand(PlayerId(0)),
        ZoneId::Hand(PlayerId(1)),
        ZoneId::Library(PlayerId(0)),
        ZoneId::Library(PlayerId(1)),
        ZoneId::Battlefield,
        ZoneId::Exile,
        ZoneId::Stack,
    ] {
        for id in game.objects_in(zone) {
            assert!(!json.contains(&id.to_string()), "native ID leaked");
        }
    }
}
#[test]
fn separate_views_omit_owner_metadata_and_hide_other_hands_and_decisions() {
    let game = fixture();
    let session = session();
    let hash = game.state_hash();
    let own = project(&game, &session, role(0), &[1; 32]).expect("own");
    let other = project(&game, &session, role(1), &[2; 32]).expect("other");
    let spectator = project(&game, &session, FriendRole::Spectator, &[3; 32]).expect("public");
    assert_eq!(own.players[0].hand.len(), 2);
    assert!(own.players[1].hand.is_empty());
    assert!(own.decision.is_some());
    assert!(other.players[0].hand.is_empty());
    assert_eq!(other.players[1].hand.len(), 1);
    assert!(other.decision.is_none());
    assert!(
        spectator
            .players
            .iter()
            .all(|p| p.hand.is_empty() && p.known_library_top.is_none())
    );
    assert!(spectator.decision.is_none());
    assert_eq!(spectator.players[0].hand_count, U64(2));
    assert_eq!(spectator.players[1].library_count, U64(10));
    for view in [&own, &other, &spectator] {
        let text = serde_json::to_string(view).expect("JSON");
        no_raw_ids(&game, &text);
        for secret in [
            &session.name,
            &session.setup_hash,
            &session.source_run.to_string(),
            &session.identity.build_hash,
        ] {
            assert!(!text.contains(secret));
        }
        let json = serde_json::to_value(view).expect("JSON");
        for forbidden in [
            "session",
            "source_run",
            "setup_hash",
            "seed",
            "identity",
            "recent_events",
            "pending_decision_id",
            "assignments",
            "state_hash",
            "replay",
        ] {
            assert!(json.get(forbidden).is_none());
        }
        assert!(
            json["players"]
                .as_array()
                .expect("players")
                .iter()
                .all(|p| p.get("deck").is_none())
        );
    }
    let public_text = serde_json::to_string(&spectator).expect("public");
    assert!(!public_text.contains("Test Bear"));
    assert!(!public_text.contains("Test Bolt"));
    assert_eq!(game.state_hash(), hash);
}
#[test]
fn handles_are_viewer_scoped_stable_for_generation_and_change_after_zone_move() {
    let mut game = fixture();
    let mut session = session();
    let first = project(&game, &session, role(0), &[1; 32]).expect("first");
    let same = project(&game, &session, role(0), &[1; 32]).expect("repeat");
    assert_eq!(first, same);
    let other = project(&game, &session, role(1), &[2; 32]).expect("other");
    assert_ne!(
        first.battlefield[0].object_ref,
        other.battlefield[0].object_ref
    );
    let native = game.player_state(PlayerId(0)).hand[0];
    let old = first.players[0].hand[0].object_ref.clone();
    let DecisionKind::Priority { actions } = &game.pending().expect("priority").kind else {
        panic!("priority")
    };
    let index = actions
        .iter()
        .position(|a| matches!(a,Action::PlayLand(id) if *id==native))
        .expect("land");
    game.apply_option(index as u32).expect("land");
    session.revision.0 += 1;
    let next = project(&game, &session, role(0), &[1; 32]).expect("next");
    assert!(
        !next.players[0]
            .hand
            .iter()
            .chain(&next.battlefield)
            .any(|o| o.object_ref == old)
    );
    assert_eq!(
        next.battlefield[0].object_ref,
        first.battlefield[0].object_ref
    );
    assert!(
        next.battlefield
            .iter()
            .all(|o| o.object_ref.starts_with("obj-") && o.object_ref.len() == 68)
    );
    assert!(game.object(native).is_none());
}
#[test]
fn hidden_targets_are_explicitly_unavailable_and_never_debug_formatted() {
    let game = fixture();
    let session = session();
    let hidden = game.player_state(PlayerId(1)).hand[0];
    let refs = References::new(
        &game,
        Some(PlayerId(0)),
        session.session_id,
        session.revision,
        &[1; 32],
    )
    .expect("refs");
    assert_eq!(
        refs.target(&game, Target::Object(hidden)),
        FriendTarget::Unavailable {}
    );
    let public = References::new(&game, None, session.session_id, session.revision, &[3; 32])
        .expect("public");
    assert_eq!(
        public.target(&game, Target::Object(hidden)),
        FriendTarget::Unavailable {}
    );
    let own = References::new(
        &game,
        Some(PlayerId(1)),
        session.session_id,
        session.revision,
        &[2; 32],
    )
    .expect("own");
    assert!(matches!(
        own.target(&game, Target::Object(hidden)),
        FriendTarget::Object { .. }
    ));
    let text = serde_json::to_string(&refs.target(&game, Target::Object(hidden))).expect("JSON");
    assert_eq!(text, "{\"kind\":\"unavailable\"}");
    assert!(matches!(
        refs.target(&game, Target::Player(PlayerId(1))),
        FriendTarget::Player { seat: 1 }
    ));
}
fn cast(game: &mut Game, name: &str) {
    let DecisionKind::Priority { actions } = &game.pending().expect("priority").kind else {
        panic!("priority")
    };
    let index = actions
        .iter()
        .position(|a| matches!(a,Action::Cast(id) if game.object_name(*id)==Some(name)))
        .expect("cast");
    game.apply_option(index as u32).expect("cast");
    for _ in 0..20 {
        if matches!(
            game.pending().expect("casting").kind,
            DecisionKind::Priority { .. }
        ) {
            return;
        }
        game.apply_option(0).expect("native casting choice");
    }
    panic!("casting never finished")
}
#[test]
fn stack_spells_have_revision_scoped_occurrences_and_typed_targets() {
    let pool = Arc::new(CardPool::test_set());
    let mountain = pool.by_name("Test Mountain").expect("mountain");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let forest = pool.by_name("Test Forest").expect("forest");
    let mut game = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![bolt])
        .library(PlayerId(0), vec![forest; 10])
        .library(PlayerId(1), vec![forest; 10])
        .permanent(PlayerId(0), mountain, PermanentOpts::default())
        .build();
    cast(&mut game, "Test Bolt");
    assert_eq!(game.stack_items().len(), 1);
    let mut session = session();
    let public = project(&game, &session, FriendRole::Spectator, &[3; 32]).expect("public stack");
    assert_eq!(public.stack[0].name, "Test Bolt");
    assert_eq!(public.stack[0].targets.len(), 1);
    assert!(matches!(
        public.stack[0].targets[0],
        FriendTarget::Player { .. }
    ));
    assert!(public.stack[0].stack_ref.starts_with("stk-"));
    let refs =
        References::new(&game, None, session.session_id, session.revision, &[3; 32]).expect("refs");
    assert_eq!(
        refs.target(&game, Target::Object(game.stack_items()[0].object)),
        FriendTarget::Stack {
            stack_ref: public.stack[0].stack_ref.clone()
        }
    );
    no_raw_ids(&game, &serde_json::to_string(&public).expect("JSON"));
    session.revision.0 += 1;
    let next = project(&game, &session, FriendRole::Spectator, &[3; 32]).expect("next");
    assert_ne!(next.stack[0].stack_ref, public.stack[0].stack_ref);
}
#[test]
fn private_library_search_projects_names_only_for_authorized_decider() {
    let pool = Arc::new(CardPool::m3_test_set());
    let swamp = pool.by_name("Test Swamp").expect("swamp");
    let tutor = pool.by_name("Test Tutor").expect("tutor");
    let bear = pool.by_name("Test Bear").expect("bear");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let mut game = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![tutor])
        .library(PlayerId(0), vec![bear, bolt])
        .library(PlayerId(1), vec![swamp; 10])
        .permanent(PlayerId(0), swamp, PermanentOpts::default())
        .permanent(PlayerId(0), swamp, PermanentOpts::default())
        .build();
    cast(&mut game, "Test Tutor");
    for _ in 0..10 {
        if matches!(
            game.pending().expect("pending").kind,
            DecisionKind::ChooseCard {
                purpose: CardPurpose::Search,
                ..
            }
        ) {
            break;
        }
        game.apply_option(0).expect("pass");
    }
    let DecisionKind::ChooseCard {
        cards,
        purpose: CardPurpose::Search,
        ..
    } = &game.pending().expect("search").kind
    else {
        panic!("search")
    };
    let native = cards.iter().flatten().copied().collect::<Vec<_>>();
    assert!(!native.is_empty());
    let session = session();
    let hash = game.state_hash();
    let own = project(&game, &session, role(0), &[1; 32]).expect("own");
    assert_eq!(own.decision.expect("decision").kind, "choose_card");
    for role in [role(1), FriendRole::Spectator] {
        let view = project(&game, &session, role, &[2; 32]).expect("other");
        let text = serde_json::to_string(&view).expect("JSON");
        assert!(view.decision.is_none());
        assert!(!text.contains("Test Bear"));
        assert!(!text.contains("Test Bolt"));
        no_raw_ids(&game, &text);
    }
    let refs = References::new(
        &game,
        Some(PlayerId(0)),
        session.session_id,
        session.revision,
        &[1; 32],
    )
    .expect("refs");
    for (index, card) in cards.iter().enumerate() {
        let mut option = LegalOption {
            index: (index as u64).into(),
            label: game.view(PlayerId(0)).option_label(index).expect("label"),
            presentation: presentation::option(&game, PlayerId(0), session.revision, index),
        };
        refs.option(&mut option);
        let text = serde_json::to_string(&option).expect("JSON");
        no_raw_ids(&game, &text);
        if let Some(id) = card {
            assert!(option.label.contains(game.object_name(*id).expect("name")));
            assert!(!refs.objects.contains_key(&id.to_string()));
        }
    }
    assert_eq!(game.state_hash(), hash);
}
fn advance_to_main(store: &mut Sessions<'_>, session: Id, principals: &[FriendPrincipal; 2]) {
    for step in 0..40 {
        let view = store
            .view_friend(
                &principals[0],
                &FriendViewParams {
                    session_id: session,
                },
            )
            .expect("view");
        if view.step == "PrecombatMain" {
            return;
        }
        let p = &principals[view.waiting_for_seat.expect("decider") as usize];
        let own = store
            .view_friend(
                p,
                &FriendViewParams {
                    session_id: session,
                },
            )
            .expect("own view");
        store
            .mutate_friend(
                p,
                &FriendMutationParams {
                    session_id: session,
                    expected_revision: own.revision,
                    idempotency_key: format!("advance-{step}"),
                    input: FriendInput::Choose {
                        decision_id: own.decision.expect("decision").decision_id,
                        option: 0.into(),
                    },
                },
            )
            .expect("keep/pass");
    }
    panic!("main phase unreachable")
}
#[test]
fn real_scoped_options_filter_visible_handles_preserve_indices_and_reject_stale_inputs() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, p0) = join(&mut store, &session, seat(&session, 0));
    let (_, p1) = join(&mut store, &session, seat(&session, 1));
    let (_, spectator) = join(&mut store, &session, FriendRole::Spectator);
    let principals = [p0, p1];
    advance_to_main(&mut store, session.session_id, &principals);
    let view = store
        .view_friend(
            &principals[0],
            &FriendViewParams {
                session_id: session.session_id,
            },
        )
        .expect("view");
    let hand_ref = view.players[0].hand[0].object_ref.clone();
    let p = FriendOptionsParams {
        session_id: session.session_id,
        expected_revision: view.revision,
        decision_id: view.decision.expect("decision").decision_id,
        offset: 0.into(),
        page_size: Some(50),
        search: None,
        number: None,
        group: Some(PlayOptionGroup::PlayLand),
        reference: Some(PlayReferenceId::Object {
            object_ref: hand_ref.clone(),
        }),
    };
    let hash = store.actors[&session.session_id].game.state_hash();
    let options = store.options_friend(&principals[0], &p).expect("filtered");
    assert_eq!(options.options.len(), 1);
    assert_eq!(
        options.options[0]
            .presentation
            .as_ref()
            .expect("metadata")
            .source
            .as_ref()
            .expect("source")
            .id,
        PlayReferenceId::Object {
            object_ref: hand_ref
        }
    );
    let native = store
        .options(&SessionOptionsParams {
            session_id: p.session_id,
            seat: 0,
            assignment_revision: session.assignments[0].revision,
            expected_revision: p.expected_revision,
            decision_id: p.decision_id,
            offset: 0.into(),
            page_size: Some(50),
            search: None,
            number: None,
            group: p.group,
            reference: None,
        })
        .expect("native options");
    assert!(
        native
            .options
            .iter()
            .any(|o| o.index == options.options[0].index && o.label == options.options[0].label)
    );
    assert_eq!(store.actors[&session.session_id].game.state_hash(), hash);
    let mut bad = p.clone();
    bad.reference = Some(PlayReferenceId::Object {
        object_ref: store.actors[&session.session_id]
            .game
            .player_state(PlayerId(0))
            .hand[0]
            .to_string(),
    });
    assert_eq!(
        code(store.options_friend(&principals[0], &bad)),
        ErrorCode::ValidationFailed
    );
    let other = store
        .view_friend(
            &principals[1],
            &FriendViewParams {
                session_id: p.session_id,
            },
        )
        .expect("other");
    bad.reference = Some(PlayReferenceId::Object {
        object_ref: other.command[0].object_ref.clone(),
    });
    assert_eq!(
        code(store.options_friend(&principals[0], &bad)),
        ErrorCode::ValidationFailed
    );
    bad.reference = Some(PlayReferenceId::Player { seat: 8 });
    assert_eq!(
        code(store.options_friend(&principals[0], &bad)),
        ErrorCode::ValidationFailed
    );
    assert_eq!(
        code(store.options_friend(&spectator, &p)),
        ErrorCode::PermissionDenied
    );
    no_raw_ids(
        &store.actors[&session.session_id].game,
        &serde_json::to_string(&options).expect("JSON"),
    );
    store
        .mutate_friend(
            &principals[0],
            &FriendMutationParams {
                session_id: p.session_id,
                expected_revision: p.expected_revision,
                idempotency_key: "play-land".into(),
                input: FriendInput::Choose {
                    decision_id: p.decision_id,
                    option: options.options[0].index,
                },
            },
        )
        .expect("land");
    assert_eq!(
        code(store.options_friend(&principals[0], &p)),
        ErrorCode::RevisionConflict
    );
}
#[test]
fn reconnect_keeps_handles_but_revoked_connections_cannot_read_cached_projection() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (token, principal) = join(&mut store, &session, seat(&session, 0));
    let p = FriendViewParams {
        session_id: session.session_id,
    };
    let first = store.view_friend(&principal, &p).expect("first");
    let d = first.decision.as_ref().expect("decision");
    let options = FriendOptionsParams {
        session_id: p.session_id,
        expected_revision: first.revision,
        decision_id: d.decision_id,
        offset: 0.into(),
        page_size: Some(50),
        search: None,
        number: None,
        group: None,
        reference: None,
    };
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let principal = store
        .reconnect_friend(&token, FRIEND_PROTOCOL, &session.identity)
        .expect("reconnect");
    assert_eq!(store.view_friend(&principal, &p).expect("same view"), first);
    store
        .revoke_friend(p.session_id, principal.participant_id())
        .expect("revoke");
    assert_eq!(
        code(store.view_friend(&principal, &p)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.options_friend(&principal, &options)),
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        code(store.view_friend(
            &principal,
            &FriendViewParams {
                session_id: crate::new_id()
            }
        )),
        ErrorCode::PermissionDenied
    );
}
#[test]
fn projection_fails_closed_on_oversize_board_or_corrupt_secret_and_never_changes_game() {
    let pool = Arc::new(CardPool::test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let mut builder = GameBuilder::new(pool, 2)
        .library(PlayerId(0), vec![forest; 10])
        .library(PlayerId(1), vec![forest; 10]);
    for _ in 0..4097 {
        builder = builder.permanent(PlayerId(0), forest, PermanentOpts::default());
    }
    let game = builder.build();
    let hash = game.state_hash();
    assert_eq!(
        code(project(&game, &session(), FriendRole::Spectator, &[1; 32])),
        ErrorCode::ResourceLimit
    );
    assert_eq!(hash, game.state_hash());
    let root = tempfile::tempdir().expect("temp");
    let (workspace, session) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let (_, p) = join(&mut store, &session, seat(&session, 0));
    store
        .view_friend(
            &p,
            &FriendViewParams {
                session_id: session.session_id,
            },
        )
        .expect("key created");
    store
        .connection
        .execute_batch(
            "PRAGMA ignore_check_constraints=ON; UPDATE friend_projection_keys SET key=x'00';",
        )
        .expect("corrupt fixture");
    assert_eq!(
        code(store.view_friend(
            &p,
            &FriendViewParams {
                session_id: session.session_id
            }
        )),
        ErrorCode::ArtifactCorrupt
    );
}
#[test]
fn host_abandonment_is_explicit_without_inventing_winner_or_revealing_hands() {
    let game = fixture();
    let mut session = session();
    session.state = SessionState::Abandoned;
    session.result = Some("PRIVATE OWNER DIAGNOSTIC".into());
    let view = project(&game, &session, FriendRole::Spectator, &[3; 32]).expect("ended");
    assert_eq!(view.outcome, Some(FriendOutcome::Abandoned {}));
    assert!(view.waiting_for_seat.is_none());
    assert!(view.priority_seat.is_none());
    assert!(
        !serde_json::to_string(&view)
            .expect("JSON")
            .contains("PRIVATE OWNER")
    );
    assert!(view.players.iter().all(|p| p.hand.is_empty()));
}

#[test]
fn face_down_exile_is_count_only_after_real_native_resolution() {
    let pool = Arc::new(CardPool::m3_test_set());
    let swamp = pool.by_name("Test Swamp").expect("swamp");
    let seer = pool.by_name("Test Hoard Seer").expect("seer");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let mut game = GameBuilder::new(pool, 2)
        .hand(PlayerId(0), vec![seer])
        .library(PlayerId(0), vec![bolt, swamp])
        .library(PlayerId(1), vec![swamp; 10])
        .permanent(PlayerId(0), swamp, PermanentOpts::default())
        .build();
    cast(&mut game, "Test Hoard Seer");
    for _ in 0..10 {
        if game.stack_items().is_empty() {
            break;
        }
        game.apply_option(0).expect("resolve");
    }
    assert_eq!(game.view(PlayerId(0)).exile().len(), 1);
    let session = session();
    for role in [role(0), role(1), FriendRole::Spectator] {
        let view = project(&game, &session, role, &[3; 32]).expect("view");
        assert!(view.exile.is_empty());
        assert_eq!(view.hidden_exile_count, U64(1));
        let text = serde_json::to_string(&view).expect("JSON");
        assert!(!text.contains("Test Bolt"));
        no_raw_ids(&game, &text);
    }
}
#[test]
fn repeated_stack_abilities_use_distinct_occurrences_in_native_bottom_order() {
    let pool = Arc::new(CardPool::m3_test_set());
    let forest = pool.by_name("Test Forest").expect("forest");
    let battery = pool.by_name("Test Battery").expect("battery");
    let mut game = GameBuilder::new(pool, 2)
        .library(PlayerId(0), vec![forest; 10])
        .library(PlayerId(1), vec![forest; 10])
        .permanent(
            PlayerId(0),
            battery,
            PermanentOpts {
                counters: vec![(kiln_engine::ir::CounterKind::Charge, 3)],
                ..Default::default()
            },
        )
        .build();
    let source = game.view(PlayerId(0)).battlefield()[0];
    for _ in 0..3 {
        let DecisionKind::Priority { actions } = &game.pending().expect("priority").kind else {
            panic!("priority")
        };
        let index = actions
            .iter()
            .position(|a| matches!(a,Action::Activate{source:id,ability:1} if *id==source))
            .expect("activate charge removal");
        game.apply_option(index as u32).expect("activate");
        for _ in 0..10 {
            if matches!(
                game.pending().expect("pending").kind,
                DecisionKind::Priority { .. }
            ) {
                break;
            }
            game.apply_option(0).expect("cost choice");
        }
    }
    assert_eq!(game.stack_items().len(), 3);
    let session = session();
    let view = project(&game, &session, FriendRole::Spectator, &[3; 32]).expect("view");
    let refs =
        References::new(&game, None, session.session_id, session.revision, &[3; 32]).expect("refs");
    let ids = view
        .stack
        .iter()
        .map(|e| e.stack_ref.clone())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 3);
    for nth in 0..3 {
        assert_eq!(
            refs.target(
                &game,
                Target::StackAbility {
                    source,
                    ability: 1,
                    nth
                }
            ),
            FriendTarget::Stack {
                stack_ref: view.stack[2 - usize::from(nth)].stack_ref.clone()
            }
        );
    }
    assert_eq!(
        refs.target(
            &game,
            Target::StackAbility {
                source,
                ability: 1,
                nth: 3
            }
        ),
        FriendTarget::Unavailable {}
    );
}
#[test]
fn authorized_library_top_is_name_only_and_not_a_reference_or_public_fact() {
    use kiln_engine::ir::{Ability, RuleMod, StaticAbility, StaticEffect};
    let mut pool = CardPool::test_set();
    let forest = pool.by_name("Test Forest").expect("forest");
    let bolt = pool.by_name("Test Bolt").expect("bolt");
    let citadel = pool.add(
        kiln_engine::CardDef::new(
            kiln_engine::card::synthetic("Test Private Top", None, "Artifact", None),
            vec![Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::PlayFromTopPayingLife),
                condition: None,
            })],
        )
        .expect("synthetic definition"),
    );
    let game = GameBuilder::new(Arc::new(pool), 2)
        .library(PlayerId(0), vec![bolt, forest])
        .library(PlayerId(1), vec![forest; 10])
        .permanent(PlayerId(0), citadel, PermanentOpts::default())
        .build();
    let session = session();
    let own = project(&game, &session, role(0), &[1; 32]).expect("own");
    assert_eq!(
        own.players[0].known_library_top.as_deref(),
        Some("Test Bolt")
    );
    let refs = References::new(
        &game,
        Some(PlayerId(0)),
        session.session_id,
        session.revision,
        &[1; 32],
    )
    .expect("refs");
    for id in game.objects_in(ZoneId::Library(PlayerId(0))) {
        assert!(refs.object(id).is_none());
    }
    for role in [role(1), FriendRole::Spectator] {
        let view = project(&game, &session, role, &[3; 32]).expect("other");
        assert!(view.players[0].known_library_top.is_none());
        assert!(
            !serde_json::to_string(&view)
                .expect("JSON")
                .contains("Test Bolt")
        );
    }
    no_raw_ids(&game, &serde_json::to_string(&own).expect("JSON"));
}
