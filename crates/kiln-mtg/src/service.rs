//! Process lifecycle and typed managed CLI adapters. All commands connect to
//! the selected workspace; no adapter holds the runtime's ownership lock.
use anyhow::Result;
use clap::{Args, Subcommand};
use kiln_protocol::workspace::{Id, JobMutationParams, JobsListParams, Protocol, Request, U64};
use std::{path::PathBuf, process::ExitCode};

#[derive(Debug, Subcommand)]
pub enum ServiceCmd {
    /// Start an independent service, or connect to its existing owner.
    Start(Box<ServiceArgs>),
    /// Check the actual service connection and workspace handshake.
    Status {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Request a cooperative drain and stop (does not delete jobs or logs).
    Stop {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    Serve(Box<ServiceArgs>),
}
#[derive(Debug, Args)]
pub struct ServiceArgs {
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    worker_budget: Option<u32>,
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    db: crate::DbArgs,
}
#[derive(Debug, Subcommand)]
pub enum JobsCmd {
    /// Stream owner-only original artifacts to a new directory through the service.
    Export {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        request_id: String,
        #[arg(long, requires = "game_index")]
        config_id: Option<Id>,
        #[arg(long, requires = "config_id")]
        game_index: Option<u64>,
        #[arg(long)]
        without_inputs: bool,
        #[arg(long)]
        reports: bool,
        #[arg(long)]
        json: bool,
    },
    /// Start an owner-only board seek from saved original choices (no policy calls).
    Replay {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        config_id: Id,
        #[arg(long)]
        game_index: u64,
        /// Zero is setup; N is the boundary after N accepted original choices.
        #[arg(long)]
        choice_offset: u64,
        #[arg(long)]
        json: bool,
    },
    /// Poll preparation/replay work or a durable artifact export by operation ID.
    Operation {
        operation_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Request cancellation of replay, preparation or artifact export work.
    CancelOperation {
        operation_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Observe future original rows of one game attempt; owner/private data.
    WatchLogs {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        config_id: Id,
        #[arg(long)]
        game_index: u64,
        #[arg(long)]
        json: bool,
    },
    /// Observe owner job snapshots/updates; closing the client leaves jobs running.
    Watch {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Ensure the rebuildable game/log query index is caught up.
    Index {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        retry: bool,
        #[arg(long)]
        json: bool,
    },
    /// Read paged saved statistical summaries (no policy execution).
    Report {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        config_id: Option<Id>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = 100)]
        page_size: u32,
        #[arg(long)]
        json: bool,
    },
    /// Page durable operational active-time/count checkpoints for run graphs.
    Progress {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = 100)]
        page_size: u32,
        #[arg(long)]
        json: bool,
    },
    /// Page committed game summaries in game-index/configuration order.
    Games(Box<GameQueryArgs>),
    /// Page saved per-card rates and first-cast distributions.
    Cards(Box<CardQueryArgs>),
    /// Page saved policy provenance, mana and interaction statistics.
    DeckStats(Box<DeckQueryArgs>),
    /// Page original decision/event logs; compact mode has decisions only.
    Logs(Box<LogQueryArgs>),
    /// Aggregate outcomes, own-turn bins or deck/seat win rates with exact drilldowns.
    Chart {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        config_id: Id,
        #[arg(long, default_value = "outcome_counts")]
        kind: String,
        #[arg(long)]
        json: bool,
    },
    List {
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long = "state")]
        states: Vec<String>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, default_value_t = 100)]
        page_size: u32,
        #[arg(long)]
        json: bool,
    },
    Status {
        run_id: Id,
        #[arg(long)]
        workspace: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Pause(JobArgs),
    Cancel(JobArgs),
    Resume(JobArgs),
    /// Rebuild a completed job's pending/failed report from saved originals.
    RetryReport(JobArgs),
    /// Cancel report generation while preserving completed games.
    CancelReport(JobArgs),
}
#[derive(Debug, Args)]
pub struct CardQueryArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    config_id: Id,
    #[arg(long)]
    deck: Option<String>,
    #[arg(long)]
    search: Option<String>,
    #[arg(long)]
    cursor: Option<String>,
    #[arg(long, default_value_t = 100)]
    page_size: u32,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
pub struct DeckQueryArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    config_id: Id,
    #[arg(long)]
    deck: Option<String>,
    #[arg(long)]
    cursor: Option<String>,
    #[arg(long, default_value_t = 100)]
    page_size: u32,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
pub struct GameQueryArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    config_id: Option<Id>,
    #[arg(long = "outcome")]
    outcomes: Vec<String>,
    #[arg(long)]
    winner_deck: Option<String>,
    #[arg(long)]
    participant_deck: Option<String>,
    /// One-based seat occupied by the participating deck.
    #[arg(long)]
    participant_seat: Option<u32>,
    #[arg(long)]
    min_turn: Option<u32>,
    #[arg(long)]
    max_turn: Option<u32>,
    #[arg(long)]
    winner_own_turn: Option<u32>,
    #[arg(long)]
    cursor: Option<String>,
    #[arg(long, default_value_t = 100)]
    page_size: u32,
    #[arg(long)]
    json: bool,
}
#[derive(Debug, Args)]
pub struct LogQueryArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    #[arg(long)]
    config_id: Id,
    #[arg(long)]
    game_index: u64,
    #[arg(long)]
    category: Option<String>,
    #[arg(long)]
    kind: Option<String>,
    /// Exact recorded step name, such as Upkeep or PrecombatMain.
    #[arg(long)]
    step: Option<String>,
    #[arg(long)]
    search: Option<String>,
    #[arg(long)]
    min_turn: Option<u32>,
    #[arg(long)]
    max_turn: Option<u32>,
    #[arg(long)]
    cursor: Option<String>,
    #[arg(long, default_value_t = 100)]
    page_size: u32,
    #[arg(long)]
    json: bool,
}
#[derive(Debug, Args)]
pub struct JobArgs {
    run_id: Id,
    #[arg(long)]
    workspace: PathBuf,
    /// Required revision prevents a stale agent/UI command from overwriting intent.
    #[arg(long)]
    expected_revision: u64,
    /// Reuse this key and revision after an uncertain reply.
    #[arg(long)]
    request_id: String,
    #[arg(long)]
    json: bool,
}
#[cfg(not(unix))]
pub fn service(_command: ServiceCmd) -> Result<ExitCode> {
    anyhow::bail!(
        "local service transport currently supports macOS/Linux; Windows named pipes are pending"
    )
}
#[cfg(not(unix))]
pub fn jobs(_command: JobsCmd) -> Result<ExitCode> {
    anyhow::bail!("local service transport currently supports macOS/Linux")
}
#[cfg(unix)]
pub fn service(command: ServiceCmd) -> Result<ExitCode> {
    use kiln_client::Client;
    use kiln_protocol::workspace::ServiceStopParams;
    use std::{
        fs,
        os::unix::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    match command {
        ServiceCmd::Start(args) => {
            if let Ok(client) = Client::connect(&args.workspace, "kiln-cli") {
                return print(&client.descriptor, args.json);
            }
            fs::create_dir_all(&args.workspace)?;
            let workspace = fs::canonicalize(&args.workspace)?;
            let metadata = workspace.join(".kiln");
            kiln_client::local::ensure_private_directory(&metadata)?;
            // Resolve input paths before detaching; the child may outlive the
            // launching terminal and must not depend on its working directory.
            let db = fs::canonicalize(kiln_data::CardDb::locate(
                args.db.db.as_deref(),
                &crate::cache_dir(&args.db.cache),
            )?)?;
            let log_path = metadata.join("service.log");
            let log = kiln_client::local::private_append_log(&log_path)?;
            let mut command = Command::new(std::env::current_exe()?);
            command
                .args(["service", "serve", "--workspace"])
                .arg(&workspace)
                .arg("--db")
                .arg(db)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(log))
                .process_group(0);
            if let Some(budget) = args.worker_budget {
                command.arg("--worker-budget").arg(budget.to_string());
            }
            let mut child = command.spawn()?;
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut exit = None;
            loop {
                if let Ok(client) =
                    Client::connect_timeout(&workspace, "kiln-cli", Duration::from_millis(250))
                {
                    // A competing start won. Our child may still be waiting
                    // for its ownership lock; leaving it alive could resurrect
                    // a service after the winner is deliberately stopped.
                    // Only reap the exact child we spawned, never the owner.
                    if child.id() != client.descriptor.pid && child.try_wait()?.is_none() {
                        if let Err(error) = child.kill()
                            && child.try_wait()?.is_none()
                        {
                            return Err(error.into());
                        }
                        child.wait()?;
                    }
                    return print(&client.descriptor, args.json);
                }
                if exit.is_none() {
                    exit = child.try_wait()?;
                }
                if Instant::now() >= deadline {
                    return Err(kiln_protocol::workspace::WorkspaceError::new(
                        kiln_protocol::workspace::ErrorCode::ServiceStartFailed,
                        format!(
                            "could not connect within 10 s (child exit: {exit:?}); diagnostics: {}",
                            log_path.display()
                        ),
                    )
                    .into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        ServiceCmd::Serve(args) => {
            // A draining owner removes discovery before its last workspace
            // handle drops. Racing autostarts can see the same short overlap.
            // Only ownership contention is retryable; never hide bad metadata
            // or other initialization errors behind the startup deadline.
            let deadline = Instant::now() + Duration::from_secs(8);
            let workspace = loop {
                let opened = if let Some(capacity) = args.worker_budget {
                    kiln_runtime::Workspace::open_with_worker_budget(&args.workspace, capacity)
                } else {
                    kiln_runtime::Workspace::open(&args.workspace)
                };
                match opened {
                    Ok(workspace) => break workspace,
                    Err(kiln_runtime::Error::Command(ref error))
                        if error.code == kiln_protocol::workspace::ErrorCode::WorkspaceBusy
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            let (db, _) = args.db.load()?;
            let library = crate::card_library(&db)?;
            kiln_service::serve(workspace, db, library)?;
            Ok(ExitCode::SUCCESS)
        }
        ServiceCmd::Status { workspace, json } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let summary = client.workspace()?;
            if json {
                print(
                    &serde_json::json!({"service":client.descriptor,"workspace":summary}),
                    true,
                )
            } else {
                println!(
                    "Workspace: {}\nService: {}\nWorker budget: {}",
                    summary.canonical_path, client.descriptor.service_epoch, summary.worker_budget
                );
                Ok(ExitCode::SUCCESS)
            }
        }
        ServiceCmd::Stop { workspace, json } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::ServiceStop {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: ServiceStopParams {
                    service_epoch: client.descriptor.service_epoch,
                },
            })?;
            print(&result, json)
        }
    }
}
#[cfg(unix)]
pub fn jobs(command: JobsCmd) -> Result<ExitCode> {
    use kiln_client::Client;
    use kiln_protocol::workspace::JobGetParams;
    match command {
        JobsCmd::Export {
            run_id,
            workspace,
            output,
            expected_revision,
            request_id,
            config_id,
            game_index,
            without_inputs,
            reports,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            if !client
                .hello
                .capabilities
                .iter()
                .any(|value| value == "artifacts.export:owner_originals")
            {
                anyhow::bail!(
                    "service does not advertise owner artifact exports; drain and update it first"
                );
            }
            let selection = match (config_id, game_index) {
                (Some(config_id), Some(index)) => {
                    kiln_protocol::workspace::ArtifactSelection::Game {
                        game: kiln_protocol::workspace::artifacts::GameKey {
                            run_id,
                            config_id,
                            game_index: U64(index),
                        },
                    }
                }
                (None, None) => kiln_protocol::workspace::ArtifactSelection::Run { run_id },
                _ => anyhow::bail!("config-id and game-index must be supplied together"),
            };
            let result = client.request(&Request::ArtifactsExport {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ArtifactExportParams {
                    selection,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    expected_revision: U64(expected_revision),
                    include_inputs: !without_inputs,
                    include_reports: reports,
                    destination: output
                        .to_str()
                        .ok_or_else(|| anyhow::anyhow!("output path must be UTF-8"))?
                        .into(),
                    idempotency_key: request_id,
                },
            })?;
            print(&result, json)
        }

        JobsCmd::Replay {
            run_id,
            workspace,
            config_id,
            game_index,
            choice_offset,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::ReplaysSeek {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ReplaySeekParams {
                    game: kiln_protocol::workspace::artifacts::GameKey {
                        run_id,
                        config_id,
                        game_index: U64(game_index),
                    },
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    choice_offset: U64(choice_offset),
                },
            })?;
            print(&result, json)
        }
        JobsCmd::Operation {
            operation_id,
            workspace,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::OperationsGet {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::OperationGetParams { operation_id },
            })?;
            print(&result, json)
        }
        JobsCmd::CancelOperation {
            operation_id,
            workspace,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::OperationsCancel {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::OperationGetParams { operation_id },
            })?;
            print(&result, json)
        }
        JobsCmd::Watch { workspace, json } => watch(&workspace, json),
        JobsCmd::WatchLogs {
            run_id,
            workspace,
            config_id,
            game_index,
            json,
        } => watch_logs(
            &workspace,
            &kiln_protocol::workspace::artifacts::GameKey {
                run_id,
                config_id,
                game_index: U64(game_index),
            },
            json,
        ),
        JobsCmd::Index {
            run_id,
            workspace,
            retry,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::IndexesEnsure {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::IndexEnsureParams { run_id, retry },
            })?;
            print(&result, json)
        }
        JobsCmd::Report {
            run_id,
            workspace,
            config_id,
            cursor,
            page_size,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::ReportsGet {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ReportGetParams {
                    run_id,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    config_id,
                    cursor,
                    page_size: Some(page_size),
                },
            })?;
            print(&result, json)
        }
        JobsCmd::DeckStats(args) => {
            let mut client = Client::connect(&args.workspace, "kiln-cli")?;
            let result = client.request(&Request::ReportsDecks {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ReportDecksParams {
                    run_id: args.run_id,
                    config_id: args.config_id,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    deck: args.deck,
                    cursor: args.cursor,
                    page_size: Some(args.page_size),
                },
            })?;
            print(&result, args.json)
        }
        JobsCmd::Cards(args) => {
            let mut client = Client::connect(&args.workspace, "kiln-cli")?;
            let result = client.request(&Request::ReportsCards {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ReportCardsParams {
                    run_id: args.run_id,
                    config_id: args.config_id,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    deck: args.deck,
                    search: args.search,
                    cursor: args.cursor,
                    page_size: Some(args.page_size),
                },
            })?;
            print(&result, args.json)
        }
        JobsCmd::Progress {
            run_id,
            workspace,
            cursor,
            page_size,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::JobsProgress {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ProgressListParams {
                    run_id,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    cursor,
                    page_size: Some(page_size),
                },
            })?;
            print(&result, json)
        }
        JobsCmd::Games(args) => {
            let mut client = Client::connect(&args.workspace, "kiln-cli")?;
            let outcomes = args
                .outcomes
                .into_iter()
                .map(|s| serde_json::from_value(serde_json::Value::String(s)))
                .collect::<std::result::Result<_, _>>()?;
            let result = client.request(&Request::GamesList {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::GamesListParams {
                    run_id: args.run_id,
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    config_id: args.config_id,
                    outcomes,
                    winner_deck: args.winner_deck,
                    participant_deck: args.participant_deck,
                    participant_seat: args.participant_seat,
                    min_turn: args.min_turn,
                    max_turn: args.max_turn,
                    winner_own_turn: args.winner_own_turn,
                    cursor: args.cursor,
                    page_size: Some(args.page_size),
                },
            })?;
            print(&result, args.json)
        }
        JobsCmd::Logs(args) => {
            let mut client = Client::connect(&args.workspace, "kiln-cli")?;
            if args.step.is_some()
                && !client
                    .hello
                    .capabilities
                    .iter()
                    .any(|c| c == "logs.page:step_filter")
            {
                anyhow::bail!(
                    "service does not advertise logs.page:step_filter; drain and restart it with the newer engine"
                );
            }
            let category = args
                .category
                .map(|s| serde_json::from_value(serde_json::Value::String(s)))
                .transpose()?;
            let result = client.request(&Request::LogsPage {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::LogsPageParams {
                    game: kiln_protocol::workspace::artifacts::GameKey {
                        run_id: args.run_id,
                        config_id: args.config_id,
                        game_index: args.game_index.into(),
                    },
                    viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                    category,
                    kind: args.kind,
                    step: args.step,
                    search: args.search,
                    min_turn: args.min_turn,
                    max_turn: args.max_turn,
                    cursor: args.cursor,
                    page_size: Some(args.page_size),
                },
            })?;
            print(&result, args.json)
        }
        JobsCmd::Chart {
            run_id,
            workspace,
            config_id,
            kind,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let chart_id = serde_json::from_value(serde_json::Value::String(kind))?;
            let result = client.request(&Request::ChartsQuery {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: kiln_protocol::workspace::ChartQueryParams {
                    chart_id,
                    filters: kiln_protocol::workspace::GamesListParams {
                        run_id,
                        viewer: kiln_protocol::workspace::AnalysisViewer::WorkspaceOwner,
                        config_id: Some(config_id),
                        outcomes: vec![],
                        winner_deck: None,
                        participant_deck: None,
                        participant_seat: None,
                        min_turn: None,
                        max_turn: None,
                        winner_own_turn: None,
                        cursor: None,
                        page_size: None,
                    },
                    revision: None,
                },
            })?;
            print(&result, json)
        }
        JobsCmd::List {
            workspace,
            states,
            cursor,
            page_size,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let states = states
                .into_iter()
                .map(|s| serde_json::from_value(serde_json::Value::String(s)))
                .collect::<std::result::Result<_, _>>()?;
            let result = client.request(&Request::JobsList {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: JobsListParams {
                    states,
                    cursor,
                    page_size: Some(page_size),
                },
            })?;
            print(&result, json)
        }
        JobsCmd::Status {
            run_id,
            workspace,
            json,
        } => {
            let mut client = Client::connect(&workspace, "kiln-cli")?;
            let result = client.request(&Request::JobsGet {
                protocol: Protocol::V1,
                request_id: kiln_client::request_id(),
                params: JobGetParams { run_id },
            })?;
            print(&result, json)
        }
        JobsCmd::Pause(args) => mutate(args, "pause"),
        JobsCmd::Cancel(args) => mutate(args, "cancel"),
        JobsCmd::Resume(args) => mutate(args, "resume"),
        JobsCmd::RetryReport(args) => mutate(args, "report_retry"),
        JobsCmd::CancelReport(args) => mutate(args, "report_cancel"),
    }
}
#[cfg(unix)]
fn mutate(args: JobArgs, kind: &str) -> Result<ExitCode> {
    let mut client = kiln_client::Client::connect(&args.workspace, "kiln-cli")?;
    let params = JobMutationParams {
        run_id: args.run_id,
        expected_revision: U64(args.expected_revision),
        idempotency_key: args.request_id,
    };
    let request_id = kiln_client::request_id();
    let request = match kind {
        "pause" => Request::JobsPause {
            protocol: Protocol::V1,
            request_id,
            params,
        },
        "cancel" => Request::JobsCancel {
            protocol: Protocol::V1,
            request_id,
            params,
        },
        "report_cancel" => Request::ReportsCancel {
            protocol: Protocol::V1,
            request_id,
            params,
        },
        "report_retry" => Request::ReportsRetry {
            protocol: Protocol::V1,
            request_id,
            params,
        },
        _ => Request::JobsResume {
            protocol: Protocol::V1,
            request_id,
            params,
        },
    };
    let result = client.request(&request)?;
    print(&result, args.json)
}
#[cfg(unix)]
pub fn submit(
    spec: &std::path::Path,
    workspace: &std::path::Path,
    key: String,
    workers: u32,
    compact: bool,
    json: bool,
) -> Result<ExitCode> {
    use kiln_protocol::workspace::{
        BillingRoute, ExecutionProfile, JobSubmitParams, Retention, SpecValidateParams,
    };
    let launcher =
        kiln_client::ServiceLauncher::kiln(&std::env::current_exe()?, workspace, vec![])?;
    let mut client = kiln_client::Client::connect_or_launch(workspace, "kiln-cli", &launcher)?;
    let path = std::fs::canonicalize(spec)?;
    let validation = client.validate(SpecValidateParams {
        spec_text: std::fs::read_to_string(&path)?,
        source_directory: path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("spec has no parent directory"))?
            .display()
            .to_string(),
        profile: ExecutionProfile {
            worker_slots: workers,
            retention: if compact {
                Retention::Compact
            } else {
                Retention::Detailed
            },
            billing_route: BillingRoute::LocalOrExternal,
        },
    })?;
    let result = client.request(&Request::JobsSubmit {
        protocol: Protocol::V1,
        request_id: kiln_client::request_id(),
        params: JobSubmitParams {
            idempotency_key: key,
            validation_token: validation.validation_token,
            input_hash: validation.input_hash,
            profile: validation.profile,
        },
    })?;
    print(&result, json)
}
#[cfg(not(unix))]
pub fn submit(
    _spec: &std::path::Path,
    _workspace: &std::path::Path,
    _key: String,
    _workers: u32,
    _compact: bool,
    _json: bool,
) -> Result<ExitCode> {
    anyhow::bail!("local service transport currently supports macOS/Linux")
}
fn print(value: &impl serde::Serialize, json: bool) -> Result<ExitCode> {
    if json {
        println!("{}", serde_json::to_string(value)?);
    } else {
        println!("{}", serde_json::to_string_pretty(value)?);
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(unix)]
fn watch_logs(
    workspace: &std::path::Path,
    game: &kiln_protocol::workspace::artifacts::GameKey,
    json: bool,
) -> Result<ExitCode> {
    use kiln_protocol::workspace::{LiveLogEndStatus, LiveLogPayload};
    let mut subscription = kiln_client::Client::connect(workspace, "kiln-cli-watch-logs")?
        .into_log_subscription(game)?;
    print(
        &serde_json::json!({"type":"snapshot", "data":subscription.snapshot}),
        json,
    )?;
    loop {
        match subscription.poll() {
            Ok(Some(notification)) => {
                print(
                    &serde_json::json!({"type":"log", "data":notification}),
                    json,
                )?;
                if let LiveLogPayload::Ended { status, .. } = notification.payload {
                    return Ok(
                        if matches!(
                            status,
                            LiveLogEndStatus::Committed | LiveLogEndStatus::Superseded
                        ) {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        },
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                print(
                    &serde_json::json!({"type":"invalidated", "discard_provisional":true, "message":error.to_string()}),
                    json,
                )?;
                return Err(error.into());
            }
        }
    }
}

#[cfg(unix)]
fn watch(workspace: &std::path::Path, json: bool) -> Result<ExitCode> {
    use kiln_protocol::workspace::{EventTopic, EventsSubscribeParams};
    let mut subscription = kiln_client::Client::connect(workspace, "kiln-cli-watch")?
        .into_subscription(EventsSubscribeParams {
            topic: EventTopic::Jobs,
            cursor: None,
            game: None,
        })?;
    print(
        &serde_json::json!({"type":"snapshot","data":subscription.snapshot}),
        json,
    )?;
    loop {
        match subscription.poll() {
            Ok(Some(notification)) => {
                print(&serde_json::json!({"type":"job","data":notification}), json)?;
            }
            Ok(None) => {}
            Err(error)
                if error.is_transport_unavailable()
                    || matches!(&error,kiln_client::Error::Remote(e) if e.code==kiln_protocol::workspace::ErrorCode::CursorExpired) =>
            {
                eprintln!("Observer disconnected; refreshing its snapshot: {error}");
                let mut recovered = false;
                for delay in [250, 500, 1000, 2000, 5000] {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    match subscription.reconnect() {
                        Ok(snapshot) => {
                            print(
                                &serde_json::json!({"type":"snapshot","data":snapshot}),
                                json,
                            )?;
                            recovered = true;
                            break;
                        }
                        Err(error) if error.is_transport_unavailable() => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                if !recovered {
                    anyhow::bail!("observer could not reconnect; no job was stopped");
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}
