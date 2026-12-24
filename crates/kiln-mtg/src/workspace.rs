//! Local managed commands. The synchronous runner owns its workspace until
//! exit; service clients use the jobs/sim commands instead.
use anyhow::Result;
use clap::{Args, Subcommand};
use kiln_protocol::workspace::{
    BillingRoute, ExecutionProfile, Id, Job, JobState, Retention, WorkspaceSummary,
};
use kiln_runtime::{
    Workspace,
    executor::{ManagedExecutor, RunControl},
};
use std::{path::PathBuf, process::ExitCode};

#[derive(Debug, Subcommand)]
pub enum WorkspaceCmd {
    /// Create/reopen a workspace identity and SQLite registry (no card DB required).
    Init {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Check a portable input export's files/spec/provenance (no workspace or card DB).
    VerifyInputs {
        directory: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Export frozen inputs to a new directory (requires exclusive workspace ownership).
    ExportInputs {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        /// New directory; its parent must exist. Existing paths are never replaced.
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Submit and run a local managed job synchronously (no model API calls).
    Run(Box<RunArgs>),
    /// Resume a stopped managed job using its frozen inputs and original ID.
    Resume(Box<ResumeArgs>),
}
#[derive(Debug, Args)]
pub struct RunArgs {
    spec: PathBuf,
    #[arg(long)]
    workspace: PathBuf,
    /// Stable idempotency key. Reuse it to recover the original submission.
    #[arg(long)]
    request_id: String,
    #[arg(long, default_value_t = 1)]
    workers: u32,
    /// Keep choices/replays but omit stored event rows; detailed is the default.
    #[arg(long)]
    compact: bool,
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    db: super::DbArgs,
}
#[derive(Debug, Args)]
pub struct ResumeArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    db: super::DbArgs,
}
pub fn run(command: WorkspaceCmd) -> Result<ExitCode> {
    match command {
        WorkspaceCmd::Init { workspace, json } => {
            let workspace = Workspace::open(&workspace)?;
            let _registry = workspace.registry()?;
            let summary = WorkspaceSummary {
                workspace_id: workspace.id(),
                canonical_path: workspace.root().display().to_string(),
                worker_budget: workspace.workers().capacity(),
                capabilities: Vec::new(),
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&summary)?);
            } else {
                println!(
                    "Workspace: {}\nIdentity: {}\nRegistry: initialized\nLocal managed runner: kiln workspace run\nBackground service: kiln service start --workspace PATH",
                    summary.canonical_path, summary.workspace_id
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        WorkspaceCmd::VerifyInputs { directory, json } => {
            let manifest = kiln_runtime::input_export::verify(&directory)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&manifest)?);
            } else {
                println!(
                    "Input export verified: {}\nSource run: {}\nFrozen input hash: {}",
                    directory.display(),
                    manifest.run_id,
                    manifest.input_hash
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        WorkspaceCmd::ExportInputs {
            run_id,
            workspace,
            output,
            json,
        } => {
            let workspace = Workspace::open_existing(&workspace)?;
            let manifest = kiln_runtime::input_export::export(&workspace, run_id, &output)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&manifest)?);
            } else {
                println!(
                    "Export: {}\nRun: {}\nSpec: spec.json\nCompletion marker: workspace-run.json",
                    output.display(),
                    manifest.run_id
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        WorkspaceCmd::Run(args) => {
            let workspace = Workspace::open(&args.workspace)?;
            workspace.registry()?.recover_interrupted_discard()?;
            let (db, _) = args.db.load()?;
            let library = super::card_library(&db)?;
            let executor = ManagedExecutor::new(&workspace, &db, &library);
            let spec = kiln_protocol::load_spec(&std::fs::read_to_string(&args.spec)?)?.spec;
            let submitted = executor.submit(
                "local-cli",
                &args.request_id,
                spec,
                args.spec
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new(".")),
                ExecutionProfile {
                    worker_slots: args.workers,
                    retention: if args.compact {
                        Retention::Compact
                    } else {
                        Retention::Detailed
                    },
                    billing_route: BillingRoute::LocalOrExternal,
                },
            )?;
            // Submission retries return their original response. Fetch current
            // state before deciding whether this invocation may execute.
            let current = workspace.registry()?.get(submitted.run_id)?;
            let job = if matches!(current.state, JobState::Queued | JobState::Complete) {
                execute(&executor, current.run_id)?
            } else {
                current
            };
            output(&job, args.json)
        }
        WorkspaceCmd::Resume(args) => {
            let workspace = Workspace::open_existing(&args.workspace)?;
            workspace.registry()?.recover_interrupted_discard()?;
            let (db, _) = args.db.load()?;
            let library = super::card_library(&db)?;
            let executor = ManagedExecutor::new(&workspace, &db, &library);
            executor.resume(args.run_id)?;
            let job = execute(&executor, args.run_id)?;
            output(&job, args.json)
        }
    }
}
fn execute(executor: &ManagedExecutor<'_>, run_id: Id) -> Result<Job> {
    Ok(executor.execute(run_id, &RunControl::default(), &|job| {
        eprintln!(
            "{}: {:?}, {}/{} committed",
            job.run_id, job.state, job.committed_games, job.planned_games
        );
    })?)
}
fn output(job: &Job, json: bool) -> Result<ExitCode> {
    if json {
        println!("{}", serde_json::to_string_pretty(job)?);
    } else {
        println!(
            "Run: {}\nState: {:?}\nCommitted: {}/{}\nReport: {:?}",
            job.run_id, job.state, job.committed_games, job.planned_games, job.report_status
        );
        if let Some(reason) = &job.reason {
            println!("Reason: {reason}");
        }
    }
    Ok(if job.state == JobState::Failed {
        ExitCode::from(4)
    } else {
        ExitCode::SUCCESS
    })
}
