//! Durable control intent and crash/retry behavior, using synthetic specs.
//! Fake executor actions never play a game or call a model.

use std::collections::BTreeMap;

use kiln_protocol::{
    spec::PolicySpec,
    workspace::{
        BillingRoute, EngineIdentity, ErrorCode, ExecutionProfile, Job, JobState, ReportStatus,
        Retention, U64,
    },
};
use kiln_runtime::{Error, InputSnapshot, JobAction, JobMutation, Registry, SubmitJob, Workspace};

fn input() -> SubmitJob {
    let spec = kiln_protocol::load_spec(
        r#"
spec: kiln-spec/1
name: synthetic
mode: goldfish
games: 4
seating: fixed
seed: 18446744073709551615
decks:
  - id: synthetic
    source: { text: "1 Synthetic card" }
"#,
    )
    .expect("synthetic spec")
    .spec;
    SubmitJob {
        name: "Synthetic registry job".into(),
        input: InputSnapshot {
            spec,
            decks: BTreeMap::new(),
            playbooks: BTreeMap::new(),
            identity: EngineIdentity {
                engine_version: "0.1.0".into(),
                build_hash: "test-build".into(),
                card_db_hash: "synthetic".into(),
                pool_hash: "test-pool".into(),
            },
        },
        profile: ExecutionProfile {
            worker_slots: 2,
            retention: Retention::Detailed,
            billing_route: BillingRoute::LocalOrExternal,
        },
    }
}

fn act(registry: &mut Registry<'_>, job: &Job, key: &str, action: JobAction) -> Job {
    registry
        .act(
            "owner",
            key,
            &JobMutation {
                run_id: job.run_id,
                expected_revision: job.revision,
                action,
            },
        )
        .expect("transition")
}

fn code(error: Error) -> ErrorCode {
    match error {
        Error::Command(e) => e.code,
        other => panic!("expected command error: {other}"),
    }
}

#[test]
fn duplicate_submission_and_lost_reply_are_durable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first;
    {
        let workspace = Workspace::open(dir.path()).expect("workspace");
        let mut registry = workspace.registry().expect("registry");
        first = registry
            .submit("owner", "submit-1", &input())
            .expect("submit");
        let running = act(&mut registry, &first, "start", JobAction::Start);
        assert_eq!(
            registry
                .submit("owner", "submit-1", &input())
                .expect("retry"),
            first
        );
        assert_eq!(registry.get(first.run_id).expect("read"), running);
        let mut edited = input();
        edited.name = "Changed request".into();
        assert_eq!(
            code(
                registry
                    .submit("owner", "submit-1", &edited)
                    .expect_err("key conflict")
            ),
            ErrorCode::IdempotencyConflict
        );
    }
    let workspace = Workspace::open(dir.path()).expect("reopen workspace");
    let mut registry = workspace.registry().expect("reopen registry");
    assert_eq!(
        registry
            .submit("owner", "submit-1", &input())
            .expect("durable retry"),
        first
    );
    assert_eq!(
        registry.inputs(first.run_id).expect("snapshot").spec.seed,
        u64::MAX
    );
    assert_eq!(
        registry.inputs(first.run_id).expect("snapshot"),
        input().input
    );
}

#[test]
fn concurrent_submit_connections_return_one_job() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let _registry = workspace.registry().expect("initialize");
    let jobs = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    workspace
                        .registry()
                        .expect("connection")
                        .submit("owner", "concurrent", &input())
                        .expect("submit")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("thread"))
            .collect::<Vec<_>>()
    });
    assert!(jobs.iter().all(|job| job == &jobs[0]));
}

#[test]
fn workspace_lock_releases_and_aliases_share_identity() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let id = workspace.id();
    assert_eq!(
        code(Workspace::open(&dir.path().join(".")).expect_err("busy")),
        ErrorCode::WorkspaceBusy
    );
    drop(workspace);
    assert_eq!(Workspace::open(dir.path()).expect("released").id(), id);
}

#[cfg(unix)]
#[test]
fn symlink_alias_cannot_open_a_second_owner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("real");
    let workspace = Workspace::open(&root).expect("workspace");
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&root, &alias).expect("symlink");
    assert_eq!(
        code(Workspace::open(&alias).expect_err("busy alias")),
        ErrorCode::WorkspaceBusy
    );
    drop(workspace);
    let via_alias = Workspace::open(&alias).expect("open alias");
    assert_eq!(
        via_alias.root(),
        std::fs::canonicalize(root).expect("canonical root")
    );
}

#[test]
fn stale_updates_and_incomplete_completion_do_not_mutate_job() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let mut registry = workspace.registry().expect("registry");
    let job = registry
        .submit("owner", "submit", &input())
        .expect("submit");
    let running = act(&mut registry, &job, "start", JobAction::Start);
    let stale = JobMutation {
        run_id: job.run_id,
        expected_revision: job.revision,
        action: JobAction::Cancel,
    };
    assert_eq!(
        code(registry.act("owner", "stale", &stale).expect_err("stale")),
        ErrorCode::RevisionConflict
    );
    let completion = JobMutation {
        run_id: job.run_id,
        expected_revision: running.revision,
        action: JobAction::Complete,
    };
    assert_eq!(
        code(
            registry
                .act("owner", "incomplete", &completion)
                .expect_err("unfinished")
        ),
        ErrorCode::InvalidTransition
    );
    assert_eq!(registry.get(job.run_id).expect("unchanged"), running);
}

#[test]
fn recovery_interrupts_once_and_resume_requires_matching_identity() {
    let dir = tempfile::tempdir().expect("tempdir");
    let job;
    {
        let workspace = Workspace::open(dir.path()).expect("workspace");
        let mut registry = workspace.registry().expect("registry");
        let queued = registry
            .submit("owner", "submit", &input())
            .expect("submit");
        let running = act(&mut registry, &queued, "start", JobAction::Start);
        job = act(
            &mut registry,
            &running,
            "progress",
            JobAction::Progress {
                committed_games: U64(2),
            },
        );
    }
    let workspace = Workspace::open(dir.path()).expect("reopen");
    let mut registry = workspace.registry().expect("registry");
    let recovered = registry.recover_interrupted().expect("recover");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].state, JobState::Interrupted);
    assert_eq!(recovered[0].committed_games, U64(2));
    assert!(
        registry
            .recover_interrupted()
            .expect("repeat recovery")
            .is_empty()
    );
    let mut wrong = job.identity.clone();
    wrong.build_hash = "different".into();
    let request = JobMutation {
        run_id: job.run_id,
        expected_revision: recovered[0].revision,
        action: JobAction::Resume { identity: wrong },
    };
    assert_eq!(
        code(
            registry
                .act("owner", "wrong-engine", &request)
                .expect_err("mismatch")
        ),
        ErrorCode::VersionMismatch
    );
    let resumed = act(
        &mut registry,
        &recovered[0],
        "resume",
        JobAction::Resume {
            identity: job.identity,
        },
    );
    assert_eq!(resumed.run_id, job.run_id);
    assert_eq!(resumed.committed_games, U64(2));
    assert_eq!(resumed.state, JobState::Queued);
}

#[test]
fn fake_executor_covers_pause_cancel_resume_complete_and_report_failure() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let mut registry = workspace.registry().expect("registry");
    let mut job = registry
        .submit("owner", "submit", &input())
        .expect("submit");
    job = act(&mut registry, &job, "start", JobAction::Start);
    job = act(&mut registry, &job, "pause", JobAction::Pause);
    assert_eq!(job.state, JobState::PauseRequested);
    job = act(&mut registry, &job, "drain", JobAction::Drained);
    assert_eq!(job.state, JobState::Paused);
    job = act(
        &mut registry,
        &job,
        "resume",
        JobAction::Resume {
            identity: job.identity.clone(),
        },
    );
    job = act(&mut registry, &job, "start-2", JobAction::Start);
    job = act(&mut registry, &job, "cancel", JobAction::Cancel);
    assert_eq!(job.state, JobState::Cancelling);
    job = act(&mut registry, &job, "stopped", JobAction::Stopped);
    job = act(
        &mut registry,
        &job,
        "resume-2",
        JobAction::Resume {
            identity: job.identity.clone(),
        },
    );
    job = act(&mut registry, &job, "start-3", JobAction::Start);
    job = act(
        &mut registry,
        &job,
        "all-progress",
        JobAction::Progress {
            committed_games: U64(4),
        },
    );
    job = act(&mut registry, &job, "complete", JobAction::Complete);
    job = act(
        &mut registry,
        &job,
        "report-build",
        JobAction::Report {
            status: ReportStatus::Building,
        },
    );
    job = act(
        &mut registry,
        &job,
        "report-fail",
        JobAction::Report {
            status: ReportStatus::Failed,
        },
    );
    assert_eq!(job.state, JobState::Complete);
    assert_eq!(job.committed_games, U64(4));
    let unchanged = act(&mut registry, &job, "late-cancel", JobAction::Cancel);
    assert_eq!(unchanged, job);
}

#[test]
fn snapshots_reject_missing_inputs_and_nested_paid_policies() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let mut registry = workspace.registry().expect("registry");
    let mut bad = input();
    let llm: PolicySpec =
        serde_json::from_value(serde_json::json!({"kind":"llm"})).expect("llm config");
    bad.input.spec.policies.insert(
        "default".into(),
        PolicySpec::Search {
            budget: Default::default(),
            guide: Some(Box::new(llm)),
        },
    );
    assert_eq!(
        code(registry.submit("owner", "paid", &bad).expect_err("paid")),
        ErrorCode::ValidationFailed
    );
    bad = input();
    bad.input.spec.decks[0].source = kiln_protocol::spec::DeckSource::File("missing.txt".into());
    assert_eq!(
        code(
            registry
                .submit("owner", "missing", &bad)
                .expect_err("snapshot")
        ),
        ErrorCode::ValidationFailed
    );
    // Failed requests did not reserve the idempotency key or create a job.
    assert!(registry.submit("owner", "missing", &input()).is_ok());
}

#[test]
fn backup_includes_wal_data_and_workspaces_remain_separate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let one = Workspace::open(&dir.path().join("one")).expect("first");
    let two = Workspace::open(&dir.path().join("two")).expect("second");
    assert_ne!(one.id(), two.id());
    let mut registry = one.registry().expect("registry");
    let job = registry
        .submit("owner", "submit", &input())
        .expect("submit");
    assert_eq!(
        code(
            two.registry()
                .expect("other registry")
                .get(job.run_id)
                .expect_err("isolated")
        ),
        ErrorCode::NotFound
    );
    let destination = dir.path().join("backup.sqlite");
    registry.backup(&destination).expect("live backup");
    let backup = rusqlite::Connection::open(destination).expect("backup connection");
    let count: i64 = backup
        .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
        .expect("backed-up job");
    assert_eq!(count, 1);
    assert!(
        registry
            .backup(&one.root().join(".kiln/registry.sqlite"))
            .is_err()
    );
    assert_eq!(
        registry.get(job.run_id).expect("source still readable"),
        job
    );
}

/// Runs in a subprocess so the parent can verify OS lock release and WAL
/// durability without any Rust/SQLite destructors running in the child.
#[test]
#[ignore = "subprocess helper for abrupt_process_exit_preserves_intent"]
fn registry_crash_child() {
    let path = std::env::var_os("KILN_REGISTRY_CRASH_WORKSPACE").expect("child workspace");
    let workspace = Workspace::open(std::path::Path::new(&path)).expect("workspace");
    let mut registry = workspace.registry().expect("registry");
    let job = registry
        .submit("owner", "crash-submit", &input())
        .expect("submit");
    let _running = act(&mut registry, &job, "crash-start", JobAction::Start);
    std::process::exit(0);
}

#[test]
fn abrupt_process_exit_preserves_intent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--ignored", "--exact", "registry_crash_child"])
        .env("KILN_REGISTRY_CRASH_WORKSPACE", dir.path())
        .output()
        .expect("subprocess");
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let workspace = Workspace::open(dir.path()).expect("OS released lock on exit");
    let mut registry = workspace.registry().expect("registry");
    let original = registry
        .submit("owner", "crash-submit", &input())
        .expect("lost reply retry");
    assert_eq!(original.state, JobState::Queued);
    assert_eq!(
        registry.get(original.run_id).expect("durable intent").state,
        JobState::Running
    );
    let recovered = registry.recover_interrupted().expect("recover");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].run_id, original.run_id);
}

#[test]
fn failures_require_explicit_recoverability_and_progress_never_regresses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let mut registry = workspace.registry().expect("registry");
    let job = registry
        .submit("owner", "submit", &input())
        .expect("submit");
    let running = act(&mut registry, &job, "start", JobAction::Start);
    let progress = act(
        &mut registry,
        &running,
        "progress",
        JobAction::Progress {
            committed_games: U64(3),
        },
    );
    let invalid = JobMutation {
        run_id: job.run_id,
        expected_revision: progress.revision,
        action: JobAction::Progress {
            committed_games: U64(2),
        },
    };
    assert!(registry.act("owner", "regression", &invalid).is_err());
    let failed = act(
        &mut registry,
        &progress,
        "fail",
        JobAction::Fail {
            reason: "synthetic failure".into(),
            recoverable: false,
        },
    );
    let resume = JobMutation {
        run_id: job.run_id,
        expected_revision: failed.revision,
        action: JobAction::Resume {
            identity: failed.identity.clone(),
        },
    };
    assert_eq!(
        code(
            registry
                .act("owner", "resume", &resume)
                .expect_err("not recoverable")
        ),
        ErrorCode::InvalidTransition
    );
    assert_eq!(registry.get(job.run_id).expect("unchanged"), failed);
    let mut changed_profile = input();
    changed_profile.profile.retention = Retention::Compact;
    assert_ne!(
        input().input_hash().expect("hash"),
        changed_profile.input_hash().expect("hash")
    );
}

#[test]
fn opening_hand_plans_count_each_deck_and_migrate_v1_metadata() {
    let dir = tempfile::tempdir().expect("tempdir");
    let workspace = Workspace::open(dir.path()).expect("workspace");
    let mut request = input();
    request.input.spec.mode = kiln_protocol::spec::Mode::OpeningHands;
    let mut second = request.input.spec.decks[0].clone();
    second.id = "second".into();
    request.input.spec.decks.push(second);
    let initial = {
        let mut registry = workspace.registry().expect("registry");
        registry
            .submit("owner", "opening-hands", &request)
            .expect("submit")
    };
    assert_eq!(initial.planned_games, U64(8));
    // Reproduce the prior registry layout/count using only our temporary DB.
    let connection = rusqlite::Connection::open(workspace.root().join(".kiln/registry.sqlite"))
        .expect("fixture DB");
    connection
        .execute_batch(
            "DROP TABLE committed_evidence; DROP TABLE failed_attempts; DROP TABLE validation_tokens; DROP TABLE job_progress; DROP INDEX transition_identity; ALTER TABLE job_transitions DROP COLUMN transition_id; PRAGMA user_version=1;",
        )
        .expect("v1 layout");
    let mut old = initial.clone();
    old.planned_games = U64(4);
    connection
        .execute(
            "UPDATE jobs SET data=?1 WHERE id=?2",
            rusqlite::params![
                serde_json::to_string(&old).expect("JSON"),
                old.run_id.to_string()
            ],
        )
        .expect("old count");
    drop(connection);
    let registry = workspace.registry().expect("migrate");
    let migrated = registry.get(initial.run_id).expect("same job");
    assert_eq!(migrated.planned_games, U64(8));
    assert!(migrated.revision > old.revision);
    assert_eq!(
        registry.inputs(initial.run_id).expect("unchanged inputs"),
        request.input
    );
}

#[test]
fn bundled_sqlite_contains_the_wal_reset_corruption_fix() {
    // SQLite documents the WAL-reset race through 3.51.2; bundled builds must
    // remain on the fixed 3.51.3+ mainline. Older backports are not our build target.
    let version = rusqlite::version_number();
    assert!(
        version >= 3_051_003,
        "SQLite {} predates the required WAL-reset fix",
        rusqlite::version()
    );
    let connection = rusqlite::Connection::open_in_memory().expect("SQLite");
    let queried: String = connection
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .expect("version");
    assert_eq!(
        queried,
        rusqlite::version(),
        "test the actual linked SQLite runtime, not only a header or lockfile"
    );
}
