//! Durable local play checks; only synthetic cards and local Rust pilots.
use kiln_protocol::workspace::*;
use kiln_runtime::{Workspace, executor::ManagedExecutor, sessions::Sessions};
use std::{fs, path::Path, sync::LazyLock};
static DATA: LazyLock<(kiln_data::CardDb, kiln_sim::library::Library)> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cards-mini.jsonl");
    // Goldfish/opening setup needs a real basic Island for passive opponents.
    // Extend only this private fixture; keep the shared mini corpus unchanged.
    let source = fs::read_to_string(&path).expect("mini cards");
    let mountain = source
        .lines()
        .find(|line| line.contains("Emberfield"))
        .expect("basic land");
    let mut island: serde_json::Value = serde_json::from_str(mountain).expect("land JSON");
    island["oracle_id"] = "00000000-0000-4000-8000-000000000099".into();
    island["name"] = "Island".into();
    island["type_line"] = "Basic Land — Island".into();
    island["oracle_text"] = "({T}: Add {U}.)".into();
    island["color_identity"] = serde_json::json!(["U"]);
    island["produced_mana"] = serde_json::json!(["U"]);
    let fixture = tempfile::tempdir().expect("fixture directory");
    let path = fixture.path().join("cards.jsonl");
    fs::write(&path, format!("{source}\n{island}\n")).expect("extended fixture");
    let (db, _) = kiln_data::build(&kiln_data::BuildInput {
        oracle_cards: &path,
        rulings: None,
        source: "fixture/cards-mini".into(),
        source_date: "2026-10-20".into(),
    })
    .expect("synthetic DB");
    let library = kiln_sim::library::Library::build(&db, &[], &Default::default());
    (db, library)
});
fn setup(root: &Path) -> (Workspace, Id) {
    let workspace = Workspace::open(root).expect("workspace");
    let text = "Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n";
    let value = serde_json::json!({"spec":"kiln-spec/1","name":"play","mode":"pod","games":1,"seed":18446744073709551615u64,"seating":"fixed","limits":{"coverage":"allow","max_turns":3},"decks":[{"id":"a","source":{"text":text}},{"id":"b","source":{"text":text}}],"policies":{"default":{"kind":"passive"}}});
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
        .expect("frozen setup");
    (workspace, job.run_id)
}
fn create(store: &mut Sessions<'_>, run_id: Id) -> PlaySession {
    store
        .create(
            "owner",
            &SessionCreateParams {
                run_id,
                game_index: 0.into(),
                controllers: vec![SeatController::Human, SeatController::RustPolicy],
                idempotency_key: "create".into(),
            },
        )
        .expect("create")
}
fn code(error: kiln_runtime::Error) -> ErrorCode {
    match error {
        kiln_runtime::Error::Command(e) => e.code,
        other => panic!("unexpected {other}"),
    }
}
#[test]
fn structured_choices_filter_groups_and_visible_objects_without_consuming_a_choice() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, run) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let mut session = create(&mut store, run);
    let initial = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("view");
    let decision = initial.decision.expect("decision");
    assert!(
        decision
            .context
            .as_ref()
            .expect("context")
            .prompt
            .contains("mulligan")
    );
    let mut query = SessionOptionsParams {
        group: None,
        reference: None,
        search: None,
        number: None,
        session_id: session.session_id,
        seat: 0,
        assignment_revision: session.assignments[0].revision,
        expected_revision: session.revision,
        decision_id: decision.decision_id,
        offset: U64(0),
        page_size: Some(50),
    };
    query.group = Some(PlayOptionGroup::Mulligan);
    let values = store.options(&query).expect("group");
    assert_eq!(values.options.len(), 1);
    assert_eq!(values.options[0].index, U64(1));
    assert_eq!(values.total, U64(2));
    assert_eq!(
        values.options[0]
            .presentation
            .as_ref()
            .expect("metadata")
            .group,
        PlayOptionGroup::Mulligan
    );
    query.search = Some("Keep".into());
    assert!(
        store
            .options(&query)
            .expect("intersection")
            .options
            .is_empty()
    );
    query.search = None;
    let public = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: None,
        })
        .expect("public");
    assert!(public.decision.is_none());
    assert!(public.players.iter().all(|player| player.hand.is_empty()));
    assert_eq!(public.session.choice_offset, U64(0));
    let mut other = query.clone();
    other.seat = 1;
    assert!(store.options(&other).is_err());
    for index in 0..20 {
        let visible = store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: Some(0),
            })
            .expect("view");
        if visible
            .decision
            .as_ref()
            .is_some_and(|value| value.kind == "priority")
            && visible.step == "PrecombatMain"
        {
            break;
        }
        let public = store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None,
            })
            .expect("view");
        let seat = public.controlling_seat.expect("controller");
        let decision = public.pending_decision_id.expect("pending");
        let input = if seat == 0 {
            SessionAction::Choose {
                seat,
                assignment_revision: session.assignments[seat as usize].revision,
                decision_id: decision,
                option: U64(0),
            }
        } else {
            SessionAction::Automate {
                seat,
                assignment_revision: session.assignments[seat as usize].revision,
                decision_id: decision,
            }
        };
        session = store
            .mutate(
                "owner",
                &SessionMutateParams {
                    session_id: session.session_id,
                    expected_revision: session.revision,
                    idempotency_key: format!("keep-{index}"),
                    input,
                },
            )
            .expect("advance");
    }
    let visible = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("priority");
    let decision = visible.decision.expect("decision");
    assert_eq!(decision.kind, "priority");
    assert_eq!(visible.priority_seat, Some(0));
    query.expected_revision = session.revision;
    query.decision_id = decision.decision_id;
    query.group = Some(PlayOptionGroup::PlayLand);
    let lands = store.options(&query).expect("lands");
    assert!(lands.options.len() > 1);
    let reference = lands.options[0]
        .presentation
        .as_ref()
        .expect("metadata")
        .source
        .as_ref()
        .expect("source")
        .id
        .clone();
    query.reference = Some(reference.clone());
    let filtered = store.options(&query).expect("card filter");
    assert_eq!(filtered.options.len(), 1);
    assert_eq!(filtered.options[0].index, lands.options[0].index);
    let before = session.choice_offset;
    let after = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: None,
        })
        .expect("unchanged");
    assert_eq!(after.session.revision, session.revision);
    assert_eq!(after.session.choice_offset, before);
    let chosen = store
        .mutate(
            "owner",
            &SessionMutateParams {
                session_id: session.session_id,
                expected_revision: session.revision,
                idempotency_key: "play-land".into(),
                input: SessionAction::Choose {
                    seat: 0,
                    assignment_revision: session.assignments[0].revision,
                    decision_id: decision.decision_id,
                    option: filtered.options[0].index,
                },
            },
        )
        .expect("play land");
    assert_eq!(
        code(store.options(&query).expect_err("old revision")),
        ErrorCode::RevisionConflict
    );
    let next = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("next");
    query.expected_revision = chosen.revision;
    query.decision_id = next.decision.expect("decision").decision_id;
    query.group = None;
    assert!(
        store
            .options(&query)
            .expect("old generation")
            .options
            .is_empty()
    );
    query.reference = Some(PlayReferenceId::Object {
        object_ref: "x".repeat(129),
    });
    assert_eq!(
        code(store.options(&query).expect_err("bounded reference")),
        ErrorCode::ValidationFailed
    );
}
#[test]
fn play_retries_recover_original_result_and_old_decision_cannot_apply() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, run) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let session = create(&mut store, run);
    assert_eq!(create(&mut store, run), session);
    let view = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("view");
    let decision = view.decision.expect("decision");
    assert!(!view.players[0].hand.is_empty());
    assert!(view.players[1].hand.is_empty());
    let public = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: None,
        })
        .expect("public");
    assert!(public.players.iter().all(|p| p.hand.is_empty()));
    assert!(public.decision.is_none());
    assert!(public.recent_events.is_empty());
    let p = SessionMutateParams {
        session_id: session.session_id,
        expected_revision: session.revision,
        idempotency_key: "choose".into(),
        input: SessionAction::Choose {
            seat: 0,
            assignment_revision: 1.into(),
            decision_id: decision.decision_id,
            option: 0.into(),
        },
    };
    let accepted = store.mutate("owner", &p).expect("choose");
    assert_eq!(accepted.choice_offset.0, 1);
    let trace = store
        .trace(&SessionTraceParams {
            session_id: session.session_id,
            after_revision: 0.into(),
            page_size: Some(1),
        })
        .expect("original trace");
    assert_eq!(trace.entries.len(), 1);
    assert_eq!(trace.entries[0].controller, Some(SeatController::Human));
    assert_eq!(trace.entries[0].label.as_deref(), Some("Keep"));
    assert!(trace.entries[0].post_hash.is_some());

    assert_eq!(store.mutate("owner", &p).expect("retry"), accepted);
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    assert_eq!(
        store.mutate("owner", &p).expect("recovered retry"),
        accepted
    );
    let mut stale = p.clone();
    stale.idempotency_key = "stale".into();
    assert_eq!(
        code(store.mutate("owner", &stale).expect_err("stale")),
        ErrorCode::RevisionConflict
    );
    let handoff = SessionMutateParams {
        session_id: session.session_id,
        expected_revision: accepted.revision,
        idempotency_key: "handoff".into(),
        input: SessionAction::Handoff {
            seat: 1,
            assignment_revision: 1.into(),
            controller: SeatController::Human,
        },
    };
    let changed = store.mutate("owner", &handoff).expect("handoff");
    assert_eq!(changed.assignments[1].revision.0, 2);
    let stale = SessionMutateParams {
        session_id: session.session_id,
        expected_revision: changed.revision,
        idempotency_key: "old-controller".into(),
        input: SessionAction::Concede {
            seat: 1,
            assignment_revision: 1.into(),
        },
    };
    assert_eq!(
        code(store.mutate("owner", &stale).expect_err("old assignment")),
        ErrorCode::ControllerRequired
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("reopen");
    let recovered = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(1),
        })
        .expect("recovered view");
    assert_eq!(recovered.session, changed);
}
#[test]
fn invalid_choices_leave_no_intent_and_end_never_invents_a_winner() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, run) = setup(root.path());
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("store");
    let session = create(&mut store, run);
    let view = store
        .view(&SessionViewParams {
            session_id: session.session_id,
            seat: Some(0),
        })
        .expect("view");
    let decision = view.decision.expect("decision");
    let invalid = SessionMutateParams {
        session_id: session.session_id,
        expected_revision: session.revision,
        idempotency_key: "bad".into(),
        input: SessionAction::Choose {
            seat: 0,
            assignment_revision: 1.into(),
            decision_id: decision.decision_id,
            option: u64::MAX.into(),
        },
    };
    assert_eq!(
        code(store.mutate("owner", &invalid).expect_err("bad option")),
        ErrorCode::ValidationFailed
    );
    let end = SessionMutateParams {
        session_id: session.session_id,
        expected_revision: session.revision,
        idempotency_key: "end".into(),
        input: SessionAction::End,
    };
    let abandoned = store.mutate("owner", &end).expect("end");
    assert_eq!(abandoned.state, SessionState::Abandoned);
    assert!(
        abandoned
            .result
            .as_deref()
            .expect("reason")
            .contains("no winner")
    );
    drop(store);
    let mut store = Sessions::open(&workspace, &DATA.0, &DATA.1).expect("recover");
    assert_eq!(
        store
            .view(&SessionViewParams {
                session_id: session.session_id,
                seat: None
            })
            .expect("view")
            .session,
        abandoned
    );
}

#[test]
fn owner_tools_preserve_provenance_zero_denominators_and_immutable_policies() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, _) = setup(root.path());
    let call = |p| kiln_runtime::tools::inspect(&workspace, &DATA.0, &DATA.1, p).expect("tool");
    let empty = call(ToolParams::Reference {
        label: "empty".into(),
        source: "fixture".into(),
        population: "synthetic".into(),
        wins: 0.into(),
        observations: 0.into(),
    });
    assert!(matches!(
        empty,
        ToolResult::Reference {
            estimate: None,
            ci95: None,
            ..
        }
    ));
    let counted = call(ToolParams::Reference {
        label: "counted".into(),
        source: "fixture".into(),
        population: "synthetic".into(),
        wins: 25.into(),
        observations: 100.into(),
    });
    assert!(
        matches!(counted,ToolResult::Reference{estimate:Some(value),ci95:Some(bounds),..} if value==0.25&&bounds[0]<value&&bounds[1]>value)
    );
    assert!(
        kiln_runtime::tools::inspect(
            &workspace,
            &DATA.0,
            &DATA.1,
            ToolParams::Reference {
                label: "bad".into(),
                source: "fixture".into(),
                population: "synthetic".into(),
                wins: 2.into(),
                observations: 1.into()
            }
        )
        .is_err()
    );
    let policy = ToolParams::Policy {
        name: "pilot".into(),
        text: "fn decide(view, decision) { 0 }".into(),
        publish: true,
    };
    let saved = call(policy.clone());
    let ToolResult::Policy {
        compiled: true,
        artifact: Some(path),
        ..
    } = saved
    else {
        panic!("compiled publication")
    };
    let original = fs::read(workspace.root().join(&path)).expect("artifact");
    assert!(matches!(call(policy),ToolResult::Policy{artifact:Some(second),..} if second==path));
    assert_eq!(
        fs::read(workspace.root().join(path)).expect("same artifact"),
        original
    );
    assert!(matches!(
        call(ToolParams::Policy {
            name: "bad".into(),
            text: "fn {".into(),
            publish: true
        }),
        ToolResult::Policy {
            compiled: false,
            line: Some(_),
            artifact: None,
            ..
        }
    ));
    let card = call(ToolParams::Card {
        name: "Emberfield".into(),
    });
    assert!(
        matches!(card,ToolResult::Card{name:Some(name),faces,..} if name=="Emberfield"&&!faces.is_empty())
    );
}
#[test]
fn isolated_judge_branches_restore_without_changing_source_or_run() {
    let root = tempfile::tempdir().expect("temp");
    let (workspace, run) = setup(root.path());
    let before = workspace
        .registry()
        .expect("registry")
        .get(run)
        .expect("run");
    let text = "scenario: kiln-scenario/1\nname: Isolated judge\nplayers:\n  - battlefield: [Test Bear]\n  - battlefield: [Test Knight]\nexpect: {}\n";
    let result = kiln_runtime::tools::inspect(
        &workspace,
        &DATA.0,
        &DATA.1,
        ToolParams::Scenario {
            text: text.into(),
            commands: vec![
                "view".into(),
                "branch".into(),
                "0".into(),
                "back".into(),
                "view".into(),
            ],
        },
    )
    .expect("judge");
    let ToolResult::Scenario {
        expectations_held: true,
        output,
        error: None,
        ..
    } = result
    else {
        panic!("successful judge")
    };
    assert_eq!(output.first(), output.last());
    assert_eq!(
        workspace
            .registry()
            .expect("registry")
            .get(run)
            .expect("run"),
        before
    );
}
