//! Local workbench regression checks. Synthetic data only; never a provider.
use kiln_protocol::{spec::DeckSource, workspace::*};
use kiln_runtime::{
    Error, InputSnapshot, JobAction, JobMutation, SubmitJob, Workspace,
    executor::{ManagedExecutor, RunControl},
    input_export,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{LazyLock, atomic::AtomicBool},
};

fn workspace(path: &Path) -> Workspace {
    drop(Workspace::open(path).expect("initialize workspace"));
    fs::write(
        path.join(".kiln/storage.json"),
        r#"{"format":"kiln-storage-policy/1","reserve_bytes":"0"}"#,
    )
    .expect("test reserve policy");
    Workspace::open_existing(path).expect("existing workspace")
}
fn request() -> SubmitJob {
    let spec = kiln_protocol::load_spec(&serde_json::json!({
        "spec":"kiln-spec/1", "name":"portable", "mode":"goldfish", "games":4,
        "seed":u64::MAX, "seating":"fixed", "outputs":{"dir":"/original/output"},
        "decks":[{"id":"a", "source":{"file":"deleted/Deck α.txt"}}],
        "policies":{"default":{"kind":"compose","chain":[
            {"kind":"playbook","playbook":"source/策略.rhai","fallback":{"kind":"search","guide":{"kind":"playbook","playbook":"source/guide.rhai","fallback":{"kind":"greedy"}}}},
            {"kind":"greedy"}
        ]}}
    }).to_string()).expect("spec").spec;
    SubmitJob {
        name: "Portable job".into(),
        input: InputSnapshot {
            spec,
            decks: BTreeMap::from([("deleted/Deck α.txt".into(), "1 Synthetic card\n".into())]),
            playbooks: BTreeMap::from([
                ("source/策略.rhai".into(), "// α\n".into()),
                ("source/guide.rhai".into(), "// β\n".into()),
            ]),
            identity: EngineIdentity {
                engine_version: "test".into(),
                build_hash: "build".into(),
                card_db_hash: "cards".into(),
                pool_hash: "pool".into(),
            },
        },
        profile: ExecutionProfile {
            worker_slots: 1,
            retention: Retention::Detailed,
            billing_route: BillingRoute::LocalOrExternal,
        },
    }
}
fn code(error: Error) -> ErrorCode {
    match error {
        Error::Command(error) => error.code,
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn streaming_hash_preserves_old_bytes_and_input_guard_rejects_changes() {
    let root = tempfile::tempdir().expect("root");
    let workspace = workspace(root.path());
    let request = request();
    let old = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&request.input, &request.profile)).expect("old bytes"))
    );
    assert_eq!(request.input_hash().expect("streamed hash"), old);
    assert_eq!(
        request.input.content_hash().expect("content hash"),
        format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&request.input).expect("old snapshot bytes"))
        )
    );
    let job = workspace
        .registry()
        .expect("registry")
        .submit("test", "hash", &request)
        .expect("submit");
    request
        .input
        .check_job_controlled(&job, &AtomicBool::new(false))
        .expect("valid input");
    let mut changed = request.input.clone();
    changed.spec.seed -= 1;
    assert_eq!(
        code(
            changed
                .check_job_controlled(&job, &AtomicBool::new(false))
                .expect_err("changed seed")
        ),
        ErrorCode::ArtifactCorrupt
    );
    assert_eq!(
        code(
            request
                .input_hash_controlled(&AtomicBool::new(true))
                .expect_err("cancelled")
        ),
        ErrorCode::OperationCancelled
    );
}

#[test]
fn portable_inputs_roundtrip_without_source_paths_and_detect_corruption() {
    let root = tempfile::tempdir().expect("root");
    let workspace = workspace(root.path());
    let request = request();
    let job = workspace
        .registry()
        .expect("registry")
        .submit("test", "export", &request)
        .expect("submit");
    let output = root.path().join("export");
    let manifest = input_export::export(&workspace, job.run_id, &output).expect("export");
    let checked = input_export::verify(&output).expect("verify relocated inputs");
    assert_eq!(checked.input_hash, job.input_hash);
    assert_eq!(manifest.portable_spec_hash, checked.portable_spec_hash);
    let spec = kiln_protocol::load_spec(
        &fs::read_to_string(output.join("spec.json")).expect("portable JSON"),
    )
    .expect("load portable spec")
    .spec;
    assert_eq!(spec.seed, u64::MAX);
    assert_eq!(spec.outputs.dir.as_deref(), Some("runs/portable"));
    assert!(matches!(&spec.decks[0].source, DeckSource::File(path) if output.join(path).is_file()));
    for path in kiln_protocol::parse::playbook_paths(&spec) {
        assert!(output.join(path).is_file());
    }
    assert!(
        input_export::export(&workspace, job.run_id, &output).is_err(),
        "never replace an existing export"
    );
    assert!(
        input_export::export(&workspace, job.run_id, &root.path().join(".kiln/export")).is_err()
    );
    assert!(input_export::export(&workspace, job.run_id, &root.path().join("runs")).is_err());
    let deck = manifest.deck_bindings.values().next().expect("deck file");
    fs::write(output.join(deck), "modified").expect("corrupt copied file");
    assert_eq!(
        code(input_export::verify(&output).expect_err("checksum")),
        ErrorCode::ArtifactCorrupt
    );
    assert_eq!(
        workspace
            .registry()
            .expect("registry")
            .inputs(job.run_id)
            .expect("frozen original"),
        request.input
    );
}

#[test]
fn job_cursor_expires_after_restore_reuses_numeric_revision() {
    let root = tempfile::tempdir().expect("root");
    let workspace = workspace(root.path());
    let backup = root.path().join("registry-backup.sqlite");
    let cursor;
    let revision;
    {
        let mut registry = workspace.registry().expect("registry");
        let first = registry.submit("test", "first", &request()).expect("first");
        registry
            .submit("test", "second", &request())
            .expect("second");
        registry.backup(&backup).expect("backup");
        registry
            .act(
                "test",
                "branch-a",
                &JobMutation {
                    run_id: first.run_id,
                    expected_revision: first.revision,
                    action: JobAction::Fail {
                        reason: "branch A".into(),
                        recoverable: true,
                    },
                },
            )
            .expect("first branch");
        let page = registry
            .list(&JobsListParams {
                states: vec![],
                cursor: None,
                page_size: Some(1),
            })
            .expect("page");
        cursor = page.next_cursor.expect("second page");
        revision = page.revision;
    }
    drop(workspace);
    fs::copy(&backup, root.path().join(".kiln/registry.sqlite")).expect("restore closed registry");
    let workspace = Workspace::open_existing(root.path()).expect("reopen");
    let mut registry = workspace.registry().expect("registry");
    registry
        .submit("test", "branch-b", &request())
        .expect("different transition at same rowid");
    assert_eq!(
        registry
            .list(&JobsListParams {
                states: vec![],
                cursor: None,
                page_size: Some(1)
            })
            .expect("current page")
            .revision,
        revision
    );
    assert_eq!(
        code(
            registry
                .list(&JobsListParams {
                    states: vec![],
                    cursor: Some(cursor),
                    page_size: Some(1)
                })
                .expect_err("old branch cursor")
        ),
        ErrorCode::CursorExpired
    );
}

#[test]
fn byte_limited_job_pages_preserve_every_row_once() {
    let root = tempfile::tempdir().expect("root");
    let workspace = workspace(root.path());
    let mut registry = workspace.registry().expect("registry");
    let mut expected = Vec::new();
    for index in 0..4 {
        let job = registry
            .submit("test", &format!("submit-{index}"), &request())
            .expect("submit");
        registry
            .act(
                "test",
                &format!("fail-{index}"),
                &JobMutation {
                    run_id: job.run_id,
                    expected_revision: job.revision,
                    action: JobAction::Fail {
                        reason: "λ".repeat(550_000),
                        recoverable: true,
                    },
                },
            )
            .expect("large historical reason");
        expected.push(job.run_id);
    }
    expected.sort();
    let first = registry
        .list(&JobsListParams {
            states: vec![],
            cursor: None,
            page_size: Some(500),
        })
        .expect("first page");
    assert!(first.jobs.len() < 4 && !first.jobs.is_empty());
    let mut actual = first.jobs.iter().map(|job| job.run_id).collect::<Vec<_>>();
    let second = registry
        .list(&JobsListParams {
            states: vec![],
            cursor: first.next_cursor,
            page_size: Some(500),
        })
        .expect("remaining page");
    actual.extend(second.jobs.iter().map(|job| job.run_id));
    assert!(second.next_cursor.is_none());
    assert_eq!(actual, expected);
}

#[test]
fn existing_open_does_not_initialize_a_missing_root() {
    let root = tempfile::tempdir().expect("root");
    let missing = root.path().join("missing");
    assert!(Workspace::open_existing(&missing).is_err());
    assert!(!missing.exists());
}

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

#[test]
fn managed_reports_equal_legacy_builder_in_every_mode() {
    let root = tempfile::tempdir().expect("root");
    for mode in ["pod", "ab", "goldfish", "opening_hands"] {
        let workspace = workspace(&root.path().join(mode));
        let deck = serde_json::json!({"id":"a","source":{"text":"Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n"}});
        let mut decks = vec![deck.clone()];
        if mode == "pod" || mode == "ab" {
            let mut other = deck;
            other["id"] = "b".into();
            decks.push(other);
        }
        let mut value = serde_json::json!({"spec":"kiln-spec/1","name":format!("managed-{mode}"),"mode":mode,"games":4,"seed":2026,"seating":"fixed","limits":{"coverage":"allow","max_turns":3,"max_decisions":2000},"decks":decks,"policies":{"default":{"kind":"passive"}},"metrics":{"decision_stats":true,"per_card":{"enabled":true,"min_samples":1},"interaction":true,"mana":true}});
        if mode == "pod" || mode == "ab" {
            // Exercise nonzero win/card denominators and included paired games,
            // alongside the deliberately capped goldfish and hand-only cases.
            value["limits"]["max_turns"] = 220.into();
            value["limits"]["max_decisions"] = 20000.into();
        }
        if mode == "ab" {
            value["variants"] = serde_json::json!({"variant":{"base":"a","swap":{"out":["Emberfield"],"in":["Emberfield"]}}});
        }
        if mode == "opening_hands" {
            value["opening_hands"] =
                serde_json::json!({"features":{"basics":["Emberfield","emberfield"]}});
        }
        let spec = kiln_protocol::load_spec(&value.to_string())
            .expect("spec")
            .spec;
        let executor = ManagedExecutor::new(&workspace, &DATA.0, &DATA.1);
        let job = executor
            .submit(
                "test",
                "submit",
                spec,
                root.path(),
                ExecutionProfile {
                    worker_slots: 1,
                    retention: Retention::Detailed,
                    billing_route: BillingRoute::LocalOrExternal,
                },
            )
            .expect("submit actual managed experiment");
        let job = executor
            .execute(job.run_id, &RunControl::default(), &|_| {})
            .expect("execute");
        assert_eq!(job.state, JobState::Complete, "{mode}");
        assert_eq!(job.report_status, ReportStatus::Ready, "{mode}");
        let directory = workspace.root().join("runs").join(job.run_id.to_string());
        let input = workspace
            .registry()
            .expect("registry")
            .inputs(job.run_id)
            .expect("frozen inputs");
        let manifest = kiln_sim::experiment::store::read_manifest(&directory).expect("manifest");
        let records =
            kiln_sim::experiment::store::read_records(&directory).expect("original projection");
        let saved: kiln_protocol::Report =
            serde_json::from_slice(&fs::read(directory.join("report.json")).expect("saved report"))
                .expect("report JSON");
        if mode == "pod" || mode == "ab" {
            assert!(
                records
                    .iter()
                    .any(|record| record.outcome == kiln_protocol::Outcome::Win)
            );
        }
        if mode == "ab" {
            assert_eq!(saved.ab.len(), 1);
            assert_eq!(saved.ab[0].paired_games, 4);
        }
        assert_eq!(
            saved,
            kiln_sim::experiment::report::build(&input.spec, &manifest, &records),
            "{mode}"
        );
        let metadata: kiln_runtime::run_metadata::RunMetadata = serde_json::from_slice(
            &fs::read(directory.join("workspace-run.json")).expect("metadata"),
        )
        .expect("metadata JSON");
        assert_eq!(metadata.input_hash, job.input_hash);
        assert_eq!(metadata.input_authority, "registry_snapshot");
    }
}

#[test]
fn report_retry_preserves_originals_avoids_simulation_leases_and_excludes_second_executor() {
    use std::sync::atomic::Ordering;
    let root = tempfile::tempdir().expect("root");
    let workspace = workspace(root.path());
    let spec = kiln_protocol::load_spec(&serde_json::json!({
        "spec":"kiln-spec/1","name":"report-retry","mode":"pod","games":4,
        "seed":123,"seating":"fixed","limits":{"coverage":"allow","max_turns":3},
        "decks":[
            {"id":"a","source":{"text":"Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n"}},
            {"id":"b","source":{"text":"Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n"}}
        ],"policies":{"default":{"kind":"passive"}}
    }).to_string()).expect("spec").spec;
    let executor = ManagedExecutor::new(&workspace, &DATA.0, &DATA.1);
    let job = executor
        .submit(
            "test",
            "report-retry",
            spec,
            root.path(),
            ExecutionProfile {
                worker_slots: 1,
                retention: Retention::Detailed,
                billing_route: BillingRoute::LocalOrExternal,
            },
        )
        .expect("submit");
    let run_dir = root.path().join("runs").join(job.run_id.to_string());
    fs::create_dir_all(run_dir.join("report.json")).expect("inject projection destination failure");
    let checked = AtomicBool::new(false);
    let outcome = executor.execute(job.run_id, &RunControl::default(), &|current| {
        if current.state == JobState::Running && !checked.swap(true, Ordering::SeqCst) {
            let nested = executor.execute(job.run_id, &RunControl::default(), &|_| {});
            assert!(nested.is_err(), "second executor entered the same run");
        }
    });
    assert!(checked.load(Ordering::SeqCst));
    assert!(outcome.is_err(), "injected report destination must fail");
    let failed = workspace
        .registry()
        .expect("registry")
        .get(job.run_id)
        .expect("failed report");
    assert_eq!(failed.state, JobState::Complete);
    assert_eq!(failed.committed_games.0, 4);
    assert_eq!(failed.report_status, ReportStatus::Failed);
    assert!(failed.report_error.is_some());
    let store = kiln_runtime::artifacts::ArtifactStore::new(&workspace);
    let originals: Vec<_> = (0..4)
        .map(|index| {
            let directory = store.game_directory(&artifacts::GameKey {
                run_id: job.run_id,
                config_id: kiln_runtime::artifacts::configuration_id(job.run_id, "base"),
                game_index: U64(index),
            });
            (
                directory.clone(),
                fs::read(directory.join("commit.json")).expect("original marker"),
            )
        })
        .collect();
    fs::remove_dir(run_dir.join("report.json")).expect("remove injected empty destination");
    // A report rebuild must finish while all simulation slots are held.
    // Release before asserting timeout so a regression cannot deadlock teardown.
    let lease = workspace
        .workers()
        .acquire(workspace.workers().capacity(), || false)
        .expect("budget")
        .expect("held slots");
    let rebuilt = std::thread::scope(|scope| {
        let (sent, received) = std::sync::mpsc::sync_channel(1);
        let handle = scope.spawn(move || {
            sent.send(executor.retry_report(job.run_id))
                .expect("result");
        });
        let result = received.recv_timeout(std::time::Duration::from_secs(10));
        drop(lease);
        handle.join().expect("report thread");
        result
            .expect("report retry incorrectly waited for simulation capacity")
            .expect("rebuilt report")
    });
    assert_eq!(rebuilt.report_status, ReportStatus::Ready);
    assert!(rebuilt.report_error.is_none());
    assert_eq!(rebuilt.committed_games, failed.committed_games);
    for (directory, marker) in originals {
        assert_eq!(
            fs::read(directory.join("commit.json")).expect("unchanged marker"),
            marker
        );
        store
            .verify_directory(&directory)
            .expect("unchanged original inventory");
    }
}
