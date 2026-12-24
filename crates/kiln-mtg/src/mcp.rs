//! `kiln mcp serve`: the MCP server for AI agents (ADR-0008, M8 plan P6).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use clap::Subcommand;

use crate::{DbArgs, card_library};

#[derive(Debug, Subcommand)]
pub enum McpCmd {
    /// Serve the kiln MCP tools over stdio (for Claude Code, Claude Desktop
    /// and other MCP clients).
    Serve {
        /// Runs, imported decks and playbooks go under here; relative paths in
        /// specs start here. Default: `work/` in the repository (gitignored).
        #[arg(long)]
        workdir: Option<PathBuf>,
        /// Route job commands to the independent local workspace service.
        #[arg(long, conflicts_with = "live")]
        managed: bool,
        /// Direct-mode worker threads per run unless a call asks for more.
        #[arg(long, default_value_t = 2)]
        threads: usize,
        /// Also serve the live-play tools (kiln_live_start / _decide / _view):
        /// play a seat yourself, one decision at a time.
        #[arg(long)]
        live: bool,
        #[command(flatten)]
        db: DbArgs,
    },
    /// Print the commands that register this server with Claude Code, Codex
    /// and JSON-configured clients (absolute paths, so they work from anywhere).
    Setup {
        #[arg(long)]
        managed: bool,
        #[arg(long)]
        workdir: Option<PathBuf>,
    },
}

pub fn mcp(cmd: McpCmd) -> Result<ExitCode> {
    let (workdir, threads, live, managed, db) = match cmd {
        McpCmd::Serve {
            workdir,
            threads,
            live,
            managed,
            db,
        } => (workdir, threads, live, managed, db),
        McpCmd::Setup { managed, workdir } => return setup(managed, workdir),
    };
    let workdir = match workdir {
        Some(path) => path,
        None if managed => std::env::current_dir()?,
        None => kiln_testkit::real::repo_root().join("work"),
    };
    std::fs::create_dir_all(&workdir)?;
    if managed {
        #[cfg(unix)]
        {
            let workspace = std::fs::canonicalize(&workdir)?;
            eprintln!("kiln managed MCP: connecting to {}", workspace.display());
            let mut arguments = vec![];
            if let Some(path) = &db.db {
                arguments.extend([
                    std::ffi::OsString::from("--db"),
                    std::fs::canonicalize(path)?.into_os_string(),
                ]);
            }
            arguments.extend([
                std::ffi::OsString::from("--cache"),
                crate::cache_dir(&db.cache).into_os_string(),
            ]);
            let launcher = kiln_client::ServiceLauncher::kiln(
                &std::env::current_exe()?,
                &workspace,
                arguments,
            )?;
            kiln_client::Client::connect_or_launch(&workspace, "kiln-mcp", &launcher)?;
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?
                .block_on(kiln_mcp::serve_managed_stdio(workspace))?;
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(unix))]
        anyhow::bail!("managed service transport currently supports macOS/Linux");
    }
    // stdout carries the protocol: progress goes to stderr.
    eprintln!("kiln mcp: loading the card library…");
    let (db, _) = db.load()?;
    let lib = card_library(&db)?;
    let defs = kiln_cards::defs::load_dir(&kiln_testkit::real::repo_root().join("cards/defs"))?;
    let (scenario_pool, _) = kiln_testkit::real::real_pool(&db, &defs);
    let state = kiln_mcp::ServerState {
        db,
        lib,
        scenario_pool: Arc::new(scenario_pool),
        workdir: std::fs::canonicalize(&workdir).unwrap_or(workdir),
        default_threads: threads,
        live,
    };
    eprintln!("kiln mcp: serving on stdio");
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(kiln_mcp::serve_stdio(state))?;
    Ok(ExitCode::SUCCESS)
}

/// `kiln mcp setup`: ready-to-paste registration commands.
fn setup(managed: bool, workdir: Option<PathBuf>) -> Result<ExitCode> {
    if managed {
        let workspace = std::fs::canonicalize(workdir.unwrap_or(std::env::current_dir()?))?;
        let exe = std::fs::canonicalize(std::env::current_exe()?)?;
        let config = serde_json::json!({"mcpServers":{"kiln":{"command":exe,"args":["mcp","serve","--managed","--workdir",workspace]}}});
        println!(
            "Managed workspace MCP configuration:\n{}",
            serde_json::to_string_pretty(&config)?
        );
        // JSON argument arrays preserve paths exactly, including spaces and
        // shell metacharacters. Do not print interpolated executable shell code.
        println!(
            "\nStart the independent service with this argument array before connecting:\n{}",
            serde_json::to_string(&serde_json::json!([
                exe,
                "service",
                "start",
                "--workspace",
                workspace
            ]))?
        );
        println!(
            "\nThe terminal agent uses its own configured account. Kiln invokes local policies and does not read subscription quota or switch to a model API."
        );
        return Ok(ExitCode::SUCCESS);
    }
    let exe = std::fs::canonicalize(std::env::current_exe()?)?;
    let exe = exe.display();
    let work = kiln_testkit::real::repo_root().join("work");
    println!("Register the kiln MCP server (with the live-play tools):\n");
    println!("  Claude Code:  claude mcp add kiln -- \"{exe}\" mcp serve --live");
    println!("  Codex:        codex mcp add kiln -- \"{exe}\" mcp serve --live");
    println!("\nJSON clients (Claude Desktop and others):\n");
    let json = serde_json::json!({
        "mcpServers": { "kiln": { "command": exe.to_string(), "args": ["mcp", "serve", "--live"] } }
    });
    println!("{}", serde_json::to_string_pretty(&json)?);
    println!(
        "\nIt finds the card DB and card definitions from its own location, so it works from\n\
         any directory. Runs, decks, playbooks and live games go in {} (gitignored);\n\
         pass --workdir to use another folder. Start a new client session after adding it.",
        work.display()
    );
    Ok(ExitCode::SUCCESS)
}
