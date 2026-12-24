//! Original evidence, publication faults and reconciliation, using the
//! repository's made-up card DB. No downloaded card data or provider calls.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, LazyLock, atomic::AtomicBool},
};

use kiln_data::{BuildInput, CardDb};
use kiln_engine::{CardPool, replay::pool_hash};
use kiln_protocol::{
    Outcome,
    workspace::{
        BillingRoute, EngineIdentity, ExecutionProfile, Job, JobState, ReportStatus, Retention,
        U64,
        artifacts::{EventIndex, ExecutionFailure, FailureKind},
    },
};
use kiln_runtime::{
    InputSnapshot, JobAction, JobMutation, SubmitJob, Workspace,
    artifacts::{ArtifactStore, SEGMENT_BYTES, SEGMENT_ROWS},
};
use kiln_sim::{
    experiment::{Experiment, Played, capture::CaptureTrace},
    library::Library,
};

static DATA: LazyLock<(CardDb, Library)> = LazyLock::new(|| {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cards-mini.jsonl");
    let (db, _) = kiln_data::build(&BuildInput {
        oracle_cards: &path,
        rulings: None,
        source: "fixture/cards-mini".into(),
        source_date: "2026-10-20".into(),
    })
    .expect("synthetic DB");
    let lib = Library::build(&db, &[], &Default::default());
    (db, lib)
});

fn experiment(turns: u32) -> Experiment {
    let text = serde_json::json!({
        "spec":"kiln-spec/1", "name":"artifact-test", "mode":"pod", "games":4, "seed":2026, "seating":"fixed",
        "limits":{"coverage":"allow","max_turns":turns,"max_decisions":20000},
        "decks":[
            {"id":"a","source":{"text":"Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n"}},
            {"id":"b","source":{"text":"Commander\n1 The Ninth Traveler\nDeck\n99 Emberfield\n"}}
        ],"policies":{"default":{"kind":"passive"}}
    }).to_string();
    Experiment::from_text(&text, Path::new("."), &DATA.0, &DATA.1).expect("synthetic experiment")
}

fn submission(exp: &Experiment, retention: Retention) -> SubmitJob {
    SubmitJob {
        name: "Original evidence fixture".into(),
        profile: ExecutionProfile {
            worker_slots: 1,
            retention,
            billing_route: BillingRoute::LocalOrExternal,
        },
        input: InputSnapshot {
            spec: exp.resolved.spec.clone(),
            decks: BTreeMap::new(),
            playbooks: BTreeMap::new(),
            identity: EngineIdentity {
                engine_version: env!("CARGO_PKG_VERSION").into(),
                build_hash: "artifact-fixture-build".into(),
                card_db_hash: exp.card_db.clone(),
                pool_hash: format!("{:016x}", pool_hash(exp.pool())),
            },
        },
    }
}

fn start(workspace: &Workspace, exp: &Experiment, retention: Retention) -> Job {
    let mut registry = workspace.registry().expect("registry");
    let queued = registry
        .submit("owner", "submit", &submission(exp, retention))
        .expect("submit");
    registry
        .act(
            "owner",
            "start",
            &JobMutation {
                run_id: queued.run_id,
                expected_revision: queued.revision,
                action: JobAction::Start,
            },
        )
        .expect("start")
}

fn original(exp: &Experiment, index: u64, retention: Retention) -> Played {
    let played = exp
        .play_captured(&exp.configs()[0], index, &AtomicBool::new(false), retention)
        .expect("original execution");
    assert!(played.capture.as_ref().expect("capture").failure.is_none());
    played
}

#[test]
fn original_bundle_roundtrips_logs_replay_and_compact_reconstruction() {
    let exp = experiment(8);
    for retention in [Retention::Detailed, Retention::Compact] {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::open(dir.path()).expect("workspace");
        let job = start(&workspace, &exp, retention);
        let played = original(&exp, 0, retention);
        let store = ArtifactStore::new(&workspace);
        let bundle = store.publish(&job, &played).expect("publish");
        assert_eq!(store.record(&bundle).expect("record"), played.record);
        assert_eq!(
            store.decisions(&bundle).expect("decisions"),
            played.capture.as_ref().expect("capture").decisions
        );
        let game = store
            .replay(&bundle, &job.identity, Arc::clone(exp.pool()))
            .expect("original replay");
        assert_eq!(
            game.state_hash(),
            played.replay.as_ref().expect("replay").final_hash
        );
        assert_eq!(game.events().len() as u64, bundle.manifest().event_count.0);
        if retention == Retention::Detailed {
            assert_eq!(
                store
                    .events(&bundle)
                    .expect("events")
                    .iter()
                    .map(|e| &e.payload)
                    .collect::<Vec<_>>(),
                game.events().iter().collect::<Vec<_>>()
            );
        } else {
            assert!(store.events(&bundle).is_err());
            assert!(!bundle.directory().join("events").exists());
        }
        let mut wrong = job.identity.clone();
        wrong.build_hash = "different-build".into();
        assert!(
            store
                .replay(&bundle, &wrong, Arc::clone(exp.pool()))
                .is_err()
        );
        assert!(
            store
                .replay(&bundle, &job.identity, Arc::new(CardPool::test_set()))
                .is_err()
        );
    }
}

#[test]
fn archived_capture_preserves_long_game_records_original_rows_and_replay() {
    use kiln_sim::experiment::capture::{CaptureSink, DecisionLog, EventLog};
    struct Tracking<'a> {
        inner: &'a mut kiln_runtime::artifacts::StreamingCapture,
        released: u64,
    }
    impl CaptureSink for Tracking<'_> {
        fn decision(&mut self, row: &DecisionLog) -> std::io::Result<()> {
            self.inner.decision(row)
        }
        fn event(&mut self, row: &EventLog) -> std::io::Result<()> {
            self.inner.event(row)
        }
        fn checkpoint(&mut self, game: &mut kiln_engine::Game) -> std::io::Result<()> {
            self.inner.checkpoint(game)?;
            self.released = self.released.max(game.retained_event_range().start);
            Ok(())
        }
        fn finish_replay(
            &mut self,
            metadata: &kiln_engine::replay::ReplayMetadata,
        ) -> std::io::Result<()> {
            self.inner.finish_replay(metadata)
        }
        fn fact_objects(
            &mut self,
        ) -> std::io::Result<Box<dyn kiln_sim::experiment::facts::ObjectFactStore>> {
            self.inner.fact_objects()
        }
    }
    let mut spec = experiment(400).resolved.spec.clone();
    for name in ["c", "d"] {
        let mut deck = spec.decks[0].clone();
        deck.id = name.into();
        spec.decks.push(deck);
    }
    spec.metrics.decision_stats = true;
    spec.metrics.per_card.enabled = true;
    spec.metrics.per_card.min_samples = 1;
    spec.metrics.mana = true;
    spec.metrics.interaction = true;
    let exp = Experiment::from_text(
        &serde_json::to_string(&spec).expect("spec"),
        Path::new("."),
        &DATA.0,
        &DATA.1,
    )
    .expect("metrics experiment");
    for retention in [Retention::Detailed, Retention::Compact] {
        let directory = tempfile::tempdir().expect("root");
        let workspace = Workspace::open(directory.path()).expect("workspace");
        let store = ArtifactStore::new(&workspace);
        let job = start(&workspace, &exp, retention);
        let reference = original(&exp, 0, retention);
        let mut capture = store
            .capture_with_archived_history(retention)
            .expect("capture");
        let mut tracking = Tracking {
            inner: &mut capture,
            released: 0,
        };
        let streamed = exp
            .play_captured_to(
                &exp.configs()[0],
                0,
                &AtomicBool::new(false),
                retention,
                &mut tracking,
            )
            .expect("archival play")
            .expect("finished");
        assert!(
            tracking.released >= 4096,
            "fixture did not exercise prefix release"
        );
        assert_eq!(streamed.played().record, reference.record);
        assert_eq!(
            streamed.replay().expect("metadata").final_hash,
            reference
                .replay
                .as_ref()
                .expect("reference replay")
                .final_hash
        );
        let bundle = store
            .prepare_streamed(&job, &streamed, capture)
            .expect("prepare")
            .publish()
            .expect("publish");
        assert_eq!(
            store.decisions(&bundle).expect("decisions"),
            reference.capture.as_ref().expect("trace").decisions
        );
        if retention == Retention::Detailed {
            assert_eq!(
                store.events(&bundle).expect("events"),
                reference.capture.as_ref().expect("trace").events
            );
        } else {
            assert!(store.events(&bundle).is_err());
        }
        let replayed = store
            .replay(&bundle, &job.identity, Arc::clone(exp.pool()))
            .expect("saved choice replay");
        assert_eq!(
            replayed.state_hash(),
            reference
                .replay
                .as_ref()
                .expect("reference replay")
                .final_hash
        );
    }
}

#[test]
fn preparation_is_invisible_and_publication_adopts_exactly_once() {
    let exp = experiment(4);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let played = original(&exp, 0, Retention::Detailed);
    let store = ArtifactStore::new(&workspace);
    let prepared = store.prepare(&job, &played).expect("prepare");
    assert!(prepared.partial_directory().join("commit.json").exists());
    assert!(store.scan_run(job.run_id).expect("scan").is_empty());
    let mut registry = workspace.registry().expect("registry");
    assert_eq!(
        registry
            .reconcile_artifacts(job.run_id)
            .expect("ignore partial")
            .job
            .committed_games,
        U64(0)
    );
    let bundle = prepared.publish().expect("atomic publication");
    assert_eq!(
        registry
            .get(job.run_id)
            .expect("before adoption")
            .committed_games,
        U64(0)
    );
    let adopted = registry.reconcile_artifacts(job.run_id).expect("adopt");
    assert_eq!(adopted.newly_indexed_games, 1);
    assert_eq!(adopted.job.committed_games, U64(1));
    let again = registry.reconcile_artifacts(job.run_id).expect("repeat");
    assert_eq!(again.newly_indexed_games, 0);
    assert_eq!(again.job, adopted.job);
    let duplicate = store.publish(&job, &played).expect("idempotent duplicate");
    assert_eq!(duplicate.manifest(), bundle.manifest());
    assert_eq!(duplicate.commit_hash(), bundle.commit_hash());
}

#[test]
fn conflicting_original_evidence_does_not_replace_a_committed_game() {
    let exp = experiment(4);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let played = original(&exp, 0, Retention::Detailed);
    let store = ArtifactStore::new(&workspace);
    let bundle = store.publish(&job, &played).expect("publish");
    let mut changed = played.clone();
    changed
        .replay
        .as_mut()
        .expect("replay")
        .annotations
        .push((0, "Different original reason".into()));
    assert!(store.publish(&job, &changed).is_err());
    assert_eq!(
        store
            .verify_directory(bundle.directory())
            .expect("still intact")
            .commit_hash(),
        bundle.commit_hash()
    );
}

#[test]
fn event_segments_are_independent_and_obey_row_and_byte_limits() {
    let exp = experiment(130);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let played = original(&exp, 0, Retention::Detailed);
    assert!(played.capture.as_ref().expect("capture").events.len() > SEGMENT_ROWS);
    let store = ArtifactStore::new(&workspace);
    let bundle = store.publish(&job, &played).expect("publish");
    let index: EventIndex = serde_json::from_slice(
        &std::fs::read(bundle.directory().join("events.index.json")).expect("index"),
    )
    .expect("JSON");
    assert!(index.segments.len() > 1);
    for segment in &index.segments {
        assert!(segment.rows as usize <= SEGMENT_ROWS);
        assert!(segment.decoded_bytes as usize <= SEGMENT_BYTES);
        let bytes = zstd::stream::decode_all(
            std::fs::File::open(bundle.directory().join(&segment.file)).expect("frame"),
        )
        .expect("independent decode");
        assert_eq!(bytes.len(), segment.decoded_bytes as usize);
    }
    assert_eq!(
        store.events(&bundle).expect("all original events"),
        played.capture.expect("capture").events
    );
}

#[test]
fn failures_are_preserved_without_becoming_statistical_observations() {
    let exp = experiment(4);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let mut failed = original(&exp, 0, Retention::Detailed);
    failed.record.outcome = Outcome::Capped;
    failed.record.decisions = 0;
    failed.record.turns = 0;
    failed.record.capped = Some("setup failed: synthetic fixture".into());
    failed.replay = None;
    failed.capture = Some(CaptureTrace {
        retention: Retention::Detailed,
        decisions: Vec::new(),
        events: Vec::new(),
        event_count: U64(0),
        failure: Some(ExecutionFailure {
            kind: FailureKind::Setup,
            message: "synthetic fixture".into(),
        }),
    });
    let store = ArtifactStore::new(&workspace);
    let bundle = store.publish(&job, &failed).expect("failure evidence");
    assert!(
        bundle
            .directory()
            .starts_with(store.run_directory(job.run_id).join("failures"))
    );
    assert!(!bundle.directory().join("replay.json").exists());
    let mut registry = workspace.registry().expect("registry");
    let result = registry
        .reconcile_artifacts(job.run_id)
        .expect("record failure");
    assert_eq!(result.failed_attempts, 1);
    assert_eq!(result.job.committed_games, U64(0));
    assert_eq!(result.job.state, JobState::Failed);
    assert!(!result.job.recoverable);
    assert_eq!(
        registry
            .reconcile_artifacts(job.run_id)
            .expect("repeat")
            .job,
        result.job
    );
}

#[test]
fn corruption_and_missing_indexed_evidence_fail_closed() {
    for missing in [false, true] {
        let exp = experiment(4);
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::open(dir.path()).expect("workspace");
        let job = start(&workspace, &exp, Retention::Detailed);
        let store = ArtifactStore::new(&workspace);
        let bundle = store
            .publish(&job, &original(&exp, 0, Retention::Detailed))
            .expect("publish");
        let mut registry = workspace.registry().expect("registry");
        registry.reconcile_artifacts(job.run_id).expect("index");
        if missing {
            std::fs::remove_dir_all(bundle.directory()).expect("remove own fixture evidence");
        } else {
            std::fs::write(bundle.directory().join("record.json"), b"corrupted")
                .expect("damage fixture");
        }
        assert!(registry.reconcile_artifacts(job.run_id).is_err());
        let failed = registry.get(job.run_id).expect("failed job");
        assert_eq!(failed.state, JobState::Failed);
        assert_eq!(failed.report_status, ReportStatus::Failed);
        assert!(registry.reconcile_artifacts(job.run_id).is_err());
        assert_eq!(registry.get(job.run_id).expect("stable error"), failed);
    }
}

#[test]
fn legacy_runs_are_not_silently_promoted_to_original_evidence() {
    let exp = experiment(4);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let legacy = exp
        .play(&exp.configs()[0], 0, &AtomicBool::new(false), true)
        .expect("legacy play");
    assert!(
        ArtifactStore::new(&workspace)
            .prepare(&job, &legacy)
            .is_err()
    );
}

#[test]
fn unsafe_inventory_and_symlinks_are_rejected() {
    let exp = experiment(4);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let store = ArtifactStore::new(&workspace);
    let bundle = store
        .publish(&job, &original(&exp, 0, Retention::Detailed))
        .expect("publish");
    let manifest = bundle.directory().join("commit.json");
    let original = std::fs::read(&manifest).expect("original manifest");
    let mut value: serde_json::Value = serde_json::from_slice(&original).expect("JSON");
    value["files"]["../../private"] = serde_json::json!({"bytes":"1","sha256":"untrusted"});
    std::fs::write(&manifest, serde_json::to_vec(&value).expect("JSON")).expect("mutate fixture");
    assert!(store.verify_directory(bundle.directory()).is_err());
    std::fs::write(&manifest, original).expect("restore fixture");
    #[cfg(unix)]
    {
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(bundle.directory(), &alias).expect("symlink");
        assert!(store.verify_directory(&alias).is_err());
    }
}

#[test]
#[ignore = "subprocess helper for publication_crash_boundaries_reconcile_exactly_once"]
fn artifact_crash_child() {
    let path = std::env::var_os("KILN_ARTIFACT_CRASH_WORKSPACE").expect("child workspace");
    let phase = std::env::var("KILN_ARTIFACT_CRASH_PHASE").expect("phase");
    let workspace = Workspace::open(Path::new(&path)).expect("workspace");
    let exp = experiment(4);
    let job = start(&workspace, &exp, Retention::Detailed);
    let store = ArtifactStore::new(&workspace);
    let prepared = store
        .prepare(&job, &original(&exp, 0, Retention::Detailed))
        .expect("prepare");
    if phase == "prepared" {
        std::process::exit(0);
    }
    let _published = prepared.publish().expect("publish");
    if phase == "published" {
        std::process::exit(0);
    }
    workspace
        .registry()
        .expect("registry")
        .reconcile_artifacts(job.run_id)
        .expect("index");
    std::process::exit(0);
}

#[test]
fn publication_crash_boundaries_reconcile_exactly_once() {
    for phase in ["prepared", "published", "indexed"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--ignored", "--exact", "artifact_crash_child"])
            .env("KILN_ARTIFACT_CRASH_WORKSPACE", dir.path())
            .env("KILN_ARTIFACT_CRASH_PHASE", phase)
            .output()
            .expect("subprocess");
        assert!(
            child.status.success(),
            "{phase}: {}",
            String::from_utf8_lossy(&child.stderr)
        );
        let workspace = Workspace::open(dir.path()).expect("released ownership");
        let mut registry = workspace.registry().expect("registry");
        let queued = registry
            .submit(
                "owner",
                "submit",
                &submission(&experiment(4), Retention::Detailed),
            )
            .expect("lost submit response");
        registry
            .recover_interrupted()
            .expect("interrupt old execution");
        let result = registry
            .reconcile_artifacts(queued.run_id)
            .expect("reconcile");
        assert_eq!(
            result.job.committed_games,
            U64(if phase == "prepared" { 0 } else { 1 })
        );
        let again = registry.reconcile_artifacts(queued.run_id).expect("repeat");
        assert_eq!(again.job, result.job);
        assert_eq!(again.newly_indexed_games, 0);
    }
}

#[test]
fn log_step_filters_page_original_rows_and_bind_cursors_in_both_retentions() {
    use kiln_protocol::workspace::{AnalysisViewer, ErrorCode, LogsPageParams};
    use kiln_runtime::{Error, queries::QueryIndex};
    let exp = experiment(4);
    for retention in [Retention::Detailed, Retention::Compact] {
        let dir = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::open(dir.path()).expect("workspace");
        let job = start(&workspace, &exp, retention);
        let played = original(&exp, 0, retention);
        let bundle = ArtifactStore::new(&workspace)
            .publish(&job, &played)
            .expect("publish");
        workspace
            .registry()
            .expect("registry")
            .reconcile_artifacts(job.run_id)
            .expect("adopt");
        let mut index = QueryIndex::open(&workspace).expect("index");
        index
            .sync_run(job.run_id)
            .expect("index committed original");
        let mut params: LogsPageParams = serde_json::from_value(serde_json::json!({
            "game": bundle.manifest().key,"viewer":"workspace_owner","page_size":500
        }))
        .expect("old client without step");
        assert_eq!(params.viewer, AnalysisViewer::WorkspaceOwner);
        let all = index.logs(&params).expect("unfiltered");
        assert!(
            all.next_cursor.is_none(),
            "small original fixture fits one page"
        );
        let step = all
            .rows
            .iter()
            .find(|row| row.step == "Upkeep")
            .expect("recorded upkeep")
            .step
            .clone();
        let expected: Vec<_> = all
            .rows
            .iter()
            .filter(|row| row.step == step)
            .cloned()
            .collect();
        assert!(expected.len() > 2);
        params.step = Some(step.clone());
        params.page_size = Some(2);
        let mut observed = Vec::new();
        let mut first_cursor = None;
        loop {
            let page = index.logs(&params).expect("filtered page");
            assert_eq!(page.total.0 as usize, expected.len());
            assert!(page.rows.iter().all(|row| row.step == step));
            observed.extend(page.rows);
            if first_cursor.is_none() {
                first_cursor = page.next_cursor.clone();
            }
            params.cursor = page.next_cursor;
            if params.cursor.is_none() {
                break;
            }
        }
        assert_eq!(observed, expected);
        let turn = expected[0].turn;
        params.cursor = None;
        params.page_size = Some(500);
        params.min_turn = Some(turn);
        params.max_turn = Some(turn);
        let combined = index.logs(&params).expect("step and turn");
        assert!(!combined.rows.is_empty());
        assert!(
            combined
                .rows
                .iter()
                .all(|row| row.turn == turn && row.step == step)
        );
        params.min_turn = None;
        params.max_turn = None;
        params.cursor = first_cursor;
        params.step = Some("Cleanup".into());
        assert!(
            matches!(index.logs(&params),Err(Error::Command(error)) if error.code == ErrorCode::CursorExpired)
        );
        params.cursor = None;
        params.step = Some("no such recorded step".into());
        assert_eq!(index.logs(&params).expect("empty step").total.0, 0);
        params.step = Some("α".repeat(129));
        assert!(
            matches!(index.logs(&params),Err(Error::Command(error)) if error.code == ErrorCode::ValidationFailed)
        );
    }
}

#[test]
fn exact_game_lookup_requires_committed_matching_evidence_and_honors_cancellation() {
    use kiln_protocol::workspace::{AnalysisViewer, ErrorCode, GameGetParams, U64};
    use kiln_runtime::{Error, queries::QueryIndex};
    use std::sync::atomic::AtomicBool;
    let exp = experiment(2);
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let bundle = ArtifactStore::new(&workspace)
        .publish(&job, &original(&exp, 0, Retention::Detailed))
        .expect("publish");
    let params = GameGetParams {
        game: bundle.manifest().key.clone(),
        viewer: AnalysisViewer::WorkspaceOwner,
    };
    let cancel = AtomicBool::new(false);
    let mut index = QueryIndex::open(&workspace).expect("index");
    assert!(
        matches!(index.game_controlled(&params, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::NotFound)
    );
    workspace
        .registry()
        .expect("registry")
        .reconcile_artifacts(job.run_id)
        .expect("adopt");
    assert!(
        matches!(index.game_controlled(&params, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::ResourceLimit && error.retryable)
    );
    index.sync_run(job.run_id).expect("sync");
    let row = index.game_controlled(&params, &cancel).expect("exact game");
    assert_eq!(row.key, params.game);
    let cache =
        rusqlite::Connection::open(workspace.root().join(".kiln/index.sqlite")).expect("cache");
    let original_hash: String = cache
        .query_row("SELECT commit_hash FROM games", [], |row| row.get(0))
        .expect("cached identity");
    cache
        .execute("UPDATE games SET commit_hash='invalid'", [])
        .expect("corrupt index only");
    assert!(
        matches!(index.game_controlled(&params, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::ArtifactCorrupt)
    );
    cache
        .execute("UPDATE games SET commit_hash=?1", [&original_hash])
        .expect("restore test cache identity");
    let original_view: String = cache
        .query_row("SELECT view FROM games", [], |row| row.get(0))
        .expect("cached row");
    cache
        .execute("UPDATE games SET view=?1", ["{"])
        .expect("malform disposable cache");
    assert!(
        matches!(index.game_controlled(&params, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::ArtifactCorrupt)
    );
    cache
        .execute(
            "UPDATE games SET view=?1",
            [" ".repeat(4 * 1024 * 1024 + 1)],
        )
        .expect("oversize disposable cache");
    assert!(
        matches!(index.game_controlled(&params, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::ResourceLimit)
    );
    cache
        .execute("UPDATE games SET view=?1", [&original_view])
        .expect("restore test row");
    let mut absent = params.clone();
    absent.game.game_index = U64(u64::MAX);
    assert!(
        matches!(index.game_controlled(&absent, &cancel), Err(Error::Command(error)) if error.code == ErrorCode::NotFound)
    );
    assert!(
        index
            .game_controlled(&params, &AtomicBool::new(true))
            .is_err()
    );
    assert_eq!(
        index
            .game_controlled(&params, &cancel)
            .expect("read after cancellation")
            .key,
        row.key
    );
}

#[test]
fn artifact_exports_pin_originals_preserve_bytes_and_recover_durable_success() {
    use kiln_protocol::workspace::{
        AnalysisViewer, ArtifactExportParams, ArtifactSelection, ErrorCode, OperationStatus,
    };
    use kiln_runtime::{
        Error,
        artifact_export::{ExportManifest, Exports, INVENTORY, MANIFEST},
    };
    use sha2::{Digest, Sha256};
    let exp = experiment(2);
    for retention in [Retention::Detailed, Retention::Compact] {
        let temp = tempfile::tempdir().expect("tempdir");
        let workspace = Workspace::open(&temp.path().join("workspace")).expect("workspace");
        let job = start(&workspace, &exp, retention);
        let store = ArtifactStore::new(&workspace);
        let first = store
            .publish(&job, &original(&exp, 0, retention))
            .expect("publish first");
        store
            .publish(&job, &original(&exp, 1, retention))
            .expect("publish second");
        let job = workspace
            .registry()
            .expect("registry")
            .reconcile_artifacts(job.run_id)
            .expect("adopt")
            .job;
        let params = ArtifactExportParams {
            selection: ArtifactSelection::Run { run_id: job.run_id },
            viewer: AnalysisViewer::WorkspaceOwner,
            expected_revision: job.revision,
            include_inputs: true,
            include_reports: false,
            destination: temp.path().join("export").to_string_lossy().into(),
            idempotency_key: "run export".into(),
        };
        let mut exports = Exports::open(&workspace).expect("journal");
        let accepted = exports.begin("owner", &params).expect("accepted");
        store
            .publish(&job, &original(&exp, 2, retention))
            .expect("future original");
        workspace
            .registry()
            .expect("registry")
            .reconcile_artifacts(job.run_id)
            .expect("future adoption");
        let complete = exports
            .execute(accepted.operation_id, &AtomicBool::new(false))
            .expect("execute");
        assert_eq!(complete.status, OperationStatus::Complete);
        assert_eq!(complete.games, U64(2));
        let root = Path::new(&params.destination);
        let manifest: ExportManifest =
            serde_json::from_slice(&std::fs::read(root.join(MANIFEST)).expect("completion"))
                .expect("manifest");
        assert_eq!(manifest.source_job, job);
        assert_eq!(manifest.result.games, U64(2));
        let inventory = std::fs::read(root.join(INVENTORY)).expect("inventory");
        assert_eq!(
            format!("{:x}", Sha256::digest(&inventory)),
            manifest.result.inventory_sha256
        );
        let mut files = 0;
        let mut bytes = 0;
        for line in inventory
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
        {
            let row: serde_json::Value = serde_json::from_slice(line).expect("row");
            let name = row["path"].as_str().expect("path");
            let copied = std::fs::read(root.join(name)).expect("file");
            assert_eq!(
                format!("{:x}", Sha256::digest(&copied)),
                row["digest"]["sha256"].as_str().expect("sha")
            );
            files += 1;
            bytes += copied.len() as u64;
        }
        assert_eq!(manifest.result.files, U64(files));
        assert_eq!(manifest.result.bytes, U64(bytes));
        assert!(root.join("inputs/workspace-run.json").is_file());
        let exported = root.join(format!(
            "games/{}/0/commit.json",
            first.manifest().key.config_id
        ));
        assert_eq!(
            std::fs::read(exported).expect("copy"),
            std::fs::read(first.directory().join("commit.json")).expect("original")
        );
        assert!(
            !root
                .join(format!("games/{}/2", first.manifest().key.config_id))
                .exists()
        );
        assert_eq!(
            exports
                .begin("owner", &params)
                .expect("same key after revision changed"),
            complete
        );
        let mut conflict = params.clone();
        conflict.destination.push_str("-other");
        assert!(
            matches!(exports.begin("owner",&conflict),Err(Error::Command(error)) if error.code==ErrorCode::IdempotencyConflict)
        );
        // Model death after marker publication but before completion state commit.
        let db = rusqlite::Connection::open(workspace.root().join(".kiln/exports.sqlite"))
            .expect("journal connection");
        db.execute("UPDATE exports SET status='running',view=json_set(view,'$.status','running') WHERE id=?1",[accepted.operation_id.to_string()]).expect("crash boundary");
        exports.recover().expect("recover");
        assert_eq!(
            exports.get(accepted.operation_id).expect("recovered"),
            complete
        );
    }
}

#[test]
fn artifact_export_rejections_cancellation_interruption_and_corruption_fail_closed() {
    use kiln_protocol::workspace::{
        AnalysisViewer, ArtifactExportParams, ArtifactSelection, ErrorCode, OperationStatus,
    };
    use kiln_runtime::{Error, artifact_export::Exports};
    let exp = experiment(2);
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(&temp.path().join("workspace")).expect("workspace");
    let job = start(&workspace, &exp, Retention::Detailed);
    let bundle = ArtifactStore::new(&workspace)
        .publish(&job, &original(&exp, 0, Retention::Detailed))
        .expect("publish");
    let job = workspace
        .registry()
        .expect("registry")
        .reconcile_artifacts(job.run_id)
        .expect("adopt")
        .job;
    let mut params = ArtifactExportParams {
        selection: ArtifactSelection::Game {
            game: bundle.manifest().key.clone(),
        },
        viewer: AnalysisViewer::WorkspaceOwner,
        expected_revision: job.revision,
        include_inputs: false,
        include_reports: false,
        destination: temp.path().join("export").to_string_lossy().into(),
        idempotency_key: "cancel".into(),
    };
    let mut exports = Exports::open(&workspace).expect("journal");
    let mut bad = params.clone();
    bad.expected_revision = U64(0);
    assert!(
        matches!(exports.begin("owner",&bad),Err(Error::Command(error)) if error.code==ErrorCode::RevisionConflict)
    );
    bad = params.clone();
    bad.destination = workspace
        .root()
        .join("runs/export")
        .to_string_lossy()
        .into();
    assert!(exports.begin("owner", &bad).is_err());
    std::fs::create_dir(&params.destination).expect("existing");
    std::fs::write(Path::new(&params.destination).join("unrelated"), "keep").expect("unrelated");
    assert!(exports.begin("owner", &params).is_err());
    assert_eq!(
        std::fs::read_to_string(Path::new(&params.destination).join("unrelated"))
            .expect("untouched"),
        "keep"
    );
    params.destination = temp.path().join("cancel").to_string_lossy().into();
    let accepted = exports.begin("owner", &params).expect("accept");
    exports.cancel(accepted.operation_id).expect("cancel");
    exports
        .progress(accepted.operation_id, 1, 5, 0)
        .expect("late progress");
    assert!(
        exports
            .get(accepted.operation_id)
            .expect("durable flag")
            .cancel_requested
    );
    let cancelled = exports
        .execute(accepted.operation_id, &AtomicBool::new(false))
        .expect("cancelled");
    assert_eq!(cancelled.status, OperationStatus::Failed);
    assert_eq!(
        cancelled.error.expect("error").code,
        ErrorCode::OperationCancelled
    );
    assert!(!Path::new(&params.destination).exists());
    params.idempotency_key = "interrupted".into();
    params.destination = temp.path().join("interrupted").to_string_lossy().into();
    let accepted = exports.begin("owner", &params).expect("accept");
    std::fs::create_dir(&params.destination).expect("partial");
    std::fs::write(Path::new(&params.destination).join("unrelated"), "keep").expect("unrelated");
    exports.recover().expect("interrupt recovery");
    assert_eq!(
        exports.get(accepted.operation_id).expect("status").status,
        OperationStatus::Failed
    );
    assert!(Path::new(&params.destination).join("unrelated").is_file());
    params.idempotency_key = "corrupt".into();
    params.destination = temp.path().join("corrupt").to_string_lossy().into();
    let accepted = exports.begin("owner", &params).expect("accept");
    std::fs::write(bundle.directory().join("record.json"), "{}").expect("fixture corruption");
    let failed = exports
        .execute(accepted.operation_id, &AtomicBool::new(false))
        .expect("failed");
    assert_eq!(failed.status, OperationStatus::Failed);
    assert_eq!(
        failed.error.expect("error").code,
        ErrorCode::ArtifactCorrupt
    );
    assert!(!Path::new(&params.destination).join("export.json").exists());
}
