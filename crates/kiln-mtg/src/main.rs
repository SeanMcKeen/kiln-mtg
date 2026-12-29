//! `kiln`: command-line interface (`docs/07 Interfaces/CLI & REPL.md`).
//!
//! Human-readable output by default; `--json` prints machine-readable JSON on
//! stdout. Exit codes: 0 = ok/legal, 1 = check failed (illegal deck, invalid
//! citations), 2 = usage or data error.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use kiln_data::{BuildInput, CardDb, DEFAULT_CACHE_DIR};
use kiln_sim::deck::{DeckReport, ValidateOptions, parse_deck, validate_with};
use serde::Serialize;

mod audit;
mod game;
mod judge;
mod managed_errors;
mod mcp;
mod playbook;
mod service;
mod sim;
mod workspace;

#[derive(Debug, Parser)]
#[command(name = "kiln", version, about = "MTG rules engine and simulation lab", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Independent local workbench service lifecycle.
    #[command(subcommand)]
    Service(service::ServiceCmd),
    /// Managed job status and lifecycle through the shared service.
    #[command(subcommand)]
    Jobs(service::JobsCmd),
    /// Local workbench workspace identity and durable registry.
    #[command(subcommand)]
    Workspace(workspace::WorkspaceCmd),
    /// Card data: fetch, build and inspect the card database.
    #[command(subcommand)]
    Data(DataCmd),
    /// Decklists: validate format legality and card coverage.
    #[command(subcommand)]
    Deck(DeckCmd),
    /// Developer tools.
    #[command(subcommand)]
    Dev(DevCmd),
    /// Experiments: run a spec, check progress, read reports.
    #[command(subcommand)]
    Sim(sim::SimCmd),
    /// Single games: replay a replay file, inspect a game of a run.
    #[command(subcommand)]
    Game(game::GameCmd),
    /// Playbooks: check an AI-written playbook against its deck.
    #[command(subcommand)]
    Playbook(playbook::PlaybookCmd),
    /// The MCP server for AI agents.
    #[command(subcommand)]
    Mcp(mcp::McpCmd),
    /// Rules judge: load a scenario, step through it, ask `why-not` and `why`.
    Judge(judge::JudgeArgs),
}

#[derive(Debug, Args)]
struct DbArgs {
    /// Card DB file (default: the `current` DB in the cache directory).
    #[arg(long)]
    db: Option<PathBuf>,
    /// Cache directory holding downloads and built DBs.
    #[arg(long, env = "KILN_CACHE_DIR", default_value = DEFAULT_CACHE_DIR)]
    cache: PathBuf,
}

/// A relative cache directory that doesn't exist here is the repository's
/// (so `kiln` works from any directory).
pub(crate) fn cache_dir(cache: &Path) -> PathBuf {
    if cache.is_relative() && !cache.exists() {
        kiln_testkit::real::repo_root().join(cache)
    } else {
        cache.to_path_buf()
    }
}

impl DbArgs {
    fn load(&self) -> Result<(CardDb, f64)> {
        let path = CardDb::locate(self.db.as_deref(), &cache_dir(&self.cache))?;
        let t = Instant::now();
        let db = CardDb::load(&path)?;
        Ok((db, t.elapsed().as_secs_f64() * 1000.0))
    }
}

#[derive(Debug, Subcommand)]
enum DataCmd {
    /// Download Scryfall bulk data (oracle_cards, and rulings with --rulings). Cached ≥ 24 h.
    #[cfg(feature = "fetch")]
    Fetch {
        #[arg(long, env = "KILN_CACHE_DIR", default_value = DEFAULT_CACHE_DIR)]
        cache: PathBuf,
        /// Download even if the cached copy is younger than 24 hours.
        #[arg(long)]
        force: bool,
        /// Also download the rulings bulk file.
        #[arg(long)]
        rulings: bool,
        #[arg(long)]
        json: bool,
    },
    /// Build the binary card DB from a bulk file (offline).
    Build {
        /// Scryfall oracle_cards file (JSONL or JSON, optionally .gz). Default: `<cache>/oracle_cards.jsonl`.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Scryfall rulings file to attach ruling counts. Default: `<cache>/rulings.json*` if present.
        #[arg(long)]
        rulings: Option<PathBuf>,
        /// Source date (YYYY-MM-DD). Default: from the download's metadata, else `unknown`.
        #[arg(long)]
        source_date: Option<String>,
        #[arg(long, env = "KILN_CACHE_DIR", default_value = DEFAULT_CACHE_DIR)]
        cache: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show the card DB's version, size and load time.
    Info {
        #[command(flatten)]
        db: DbArgs,
        #[arg(long)]
        json: bool,
    },
    /// Coverage summary for a format's legal cards, or for a deck.
    Coverage {
        #[arg(long, default_value = "commander")]
        format: String,
        /// Report coverage for this decklist instead of the whole format.
        #[arg(long)]
        deck: Option<PathBuf>,
        /// The full dashboard (M11): Game Changers, EDHREC tiers, keywords and
        /// the cards to verify next, as Markdown (or JSON with --json).
        #[arg(long)]
        dashboard: bool,
        /// With --dashboard: also weigh coverage by appearances in these
        /// decklists (a directory of .txt/.csv/.dec files).
        #[arg(long)]
        decklists: Option<PathBuf>,
        /// With --dashboard: how many next cards to list.
        #[arg(long, default_value_t = 50)]
        next: usize,
        /// With --dashboard: write the Markdown here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// List the IR constructs no scenario-verified card uses, with the
        /// parsed cards each would verify (ADR-0017).
        #[arg(long)]
        constructs: bool,
        #[command(flatten)]
        db: DbArgs,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DeckCmd {
    /// Validate a decklist: format legality plus per-card coverage.
    Check {
        /// Decklist file (text export or CSV).
        file: PathBuf,
        #[arg(long, default_value = "commander")]
        format: String,
        /// Commander name(s), if the list doesn't mark them. Repeat for partners.
        #[arg(long = "commander")]
        commanders: Vec<String>,
        /// List every card with its coverage in human output.
        #[arg(long)]
        cards: bool,
        #[command(flatten)]
        db: DbArgs,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DevCmd {
    /// Play a spec's games and judge every policy decision for follies
    /// (self-harm, abilities that do nothing, protection with nothing to
    /// protect against…), per deck. `--no-sense`: policies ignore the judge
    /// (the baseline), which still counts.
    Audit {
        spec: PathBuf,
        #[arg(long, default_value_t = 20)]
        games: u64,
        #[arg(long)]
        no_sense: bool,
        #[command(flatten)]
        db: DbArgs,
    },
    /// Verify real cards: build `cards/defs/` against the card DB and run
    /// `tests/scenarios-real/` (M3 plan, B-D13). Exit code 1 if a scenario fails.
    VerifyCards {
        #[command(flatten)]
        db: DbArgs,
        /// List every verified card with its scenarios.
        #[arg(long)]
        list: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run the puzzle suite (`tests/puzzles/`, M9): positions with a known
    /// answer, solved by greedy or the search AI. Prints solve rates by kind.
    Puzzles {
        #[command(flatten)]
        db: DbArgs,
        /// `greedy` or `search`.
        #[arg(long, default_value = "search")]
        policy: String,
        /// Search iterations per decision.
        #[arg(long, default_value_t = 32)]
        iterations: u32,
        /// Search playout depth (real choices).
        #[arg(long, default_value_t = 100)]
        depth: u32,
        #[arg(long, default_value = "tests/puzzles")]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run the blunder suite (`tests/blunders/`): single decisions with a
    /// move strong players never make. Prints which policy picks fail.
    Blunders {
        #[command(flatten)]
        db: DbArgs,
        /// `greedy` or `search`.
        #[arg(long, default_value = "search")]
        policy: String,
        /// Search iterations per decision.
        #[arg(long, default_value_t = 32)]
        iterations: u32,
        /// Search playout depth (real choices).
        #[arg(long, default_value_t = 100)]
        depth: u32,
        #[arg(long, default_value = "tests/blunders")]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Check every `CR x.y` citation in code and docs against the Comprehensive Rules.
    CrCheck {
        /// Normalized CR text (see CLAUDE.md for how to download it).
        #[arg(long, env = "KILN_CR_PATH", default_value = "docs/_external/cr-lf.txt")]
        cr: PathBuf,
        /// Files or directories to scan.
        #[arg(default_values = ["docs", "crates"])]
        paths: Vec<PathBuf>,
        /// Fail (exit 2) instead of skipping when the CR file is missing.
        #[arg(long)]
        require: bool,
        #[arg(long)]
        json: bool,
    },
    /// Fuzz the engine with random-policy games (M2 exit criterion).
    Fuzz(FuzzArgs),
    /// Measure the M3 card-definition spike: parser coverage, renderer lint, phase.rs comparison.
    CardSpike {
        #[arg(long, default_value_t = 1000)]
        sample: usize,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long, default_value = "cards/defs")]
        defs: PathBuf,
        #[arg(long, default_value = "tests/fixtures/spike/curated-pool.txt")]
        pool: PathBuf,
        /// phase.rs `coverage-data.json`, for comparison (not committed).
        #[arg(long)]
        phase_coverage: Option<PathBuf>,
        #[command(flatten)]
        db: DbArgs,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct FuzzArgs {
    #[arg(long, default_value_t = 1000)]
    games: u64,
    /// The first game index: `--first 207 --games 1` replays game 207 of a run.
    #[arg(long, default_value_t = 0)]
    first: u64,
    /// End a game (as aborted) once it has more permanents than this; random
    /// play can keep a repeatable combo going until each decision is slow.
    #[arg(long, default_value_t = 200)]
    permanent_limit: usize,
    #[arg(long, default_value_t = 4)]
    players: usize,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Worker threads (default: all cores).
    #[arg(long)]
    threads: Option<usize>,
    #[arg(long, default_value_t = 60)]
    deck_size: usize,
    /// Starting life (CR 103.4); default 20, or 40 with `--commander` (CR 103.4c).
    #[arg(long)]
    life: Option<i64>,
    /// Commander games: each seat gets a legendary creature from the pool
    /// that fits its deck's colors as its commander (CR 903).
    #[arg(long)]
    commander: bool,
    /// Random policy's chance to pass priority, per mille.
    #[arg(long, default_value_t = 500)]
    pass: u64,
    /// Harness turn limit (not a rule); games beyond it are reported as aborted.
    #[arg(long, default_value_t = 300)]
    turn_limit: u32,
    /// Check engine invariants after every decision.
    #[arg(long)]
    invariants: bool,
    /// Audit every seat's view for hidden-information leaks after every decision.
    #[arg(long)]
    views: bool,
    /// Re-run every k-th game from its replay and compare final hashes.
    #[arg(long)]
    replay_every: Option<u64>,
    /// Record the event log (slower); violations then show the last events.
    #[arg(long)]
    log_events: bool,
    /// Chance per mille, before each decision, that the deciding player concedes.
    #[arg(long, default_value_t = 0)]
    concede: u64,
    /// Harness guard (not a rule): a game still running after this many
    /// decisions is stopped and reported as a violation.
    #[arg(long, default_value_t = 200_000)]
    decision_limit: u64,
    /// Use real vanilla/French-vanilla cards and basic-type lands from the card DB
    /// instead of the synthetic test set.
    #[arg(long)]
    real: bool,
    /// Use the verified real cards (`cards/defs/` the engine supports) and
    /// lands from the card DB, in random two-color decks.
    #[arg(long, conflicts_with = "real")]
    verified: bool,
    /// Use every card the card library supports (verified and parser-produced)
    /// in random two-color decks.
    #[arg(long, conflicts_with_all = ["real", "verified"])]
    library: bool,
    /// Commander decklists (with `--verified`): in game g, seat i plays deck
    /// (i + g) mod n with its commanders. Each must be legal and fully verified.
    #[arg(long, num_args = 1.., requires = "verified")]
    decks: Vec<PathBuf>,
    /// Every seat's policy: `random`, `greedy`, or `mixed` (alternating seats,
    /// random first).
    #[arg(long, default_value = "random")]
    policy: String,
    #[command(flatten)]
    db: DbArgs,
    #[arg(long)]
    json: bool,
}

fn main() -> ExitCode {
    let matches = Cli::command().get_matches();
    let json_error = managed_errors::requested(&matches);
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            if json_error {
                eprintln!("{}", managed_errors::encode(&e));
            } else {
                eprintln!("error: {e:#}");
            }
            ExitCode::from(2)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Workspace(cmd) => workspace::run(cmd),
        Command::Service(cmd) => service::service(cmd),
        Command::Jobs(cmd) => service::jobs(cmd),
        #[cfg(feature = "fetch")]
        Command::Data(DataCmd::Fetch {
            cache,
            force,
            rulings,
            json,
        }) => data_fetch(&cache_dir(&cache), force, rulings, json),
        Command::Data(DataCmd::Build {
            input,
            rulings,
            source_date,
            cache,
            json,
        }) => data_build(input, rulings, source_date, &cache_dir(&cache), json),
        Command::Data(DataCmd::Info { db, json }) => data_info(&db, json),
        Command::Data(DataCmd::Coverage {
            format,
            dashboard: true,
            decklists,
            next,
            out,
            db,
            json,
            ..
        }) => {
            let (db, _) = db.load()?;
            let lib = card_library(&db)?;
            let d = kiln_sim::coverage::dashboard(&db, &lib, &format, decklists.as_deref(), next)
                .map_err(|e| anyhow::anyhow!(e))?;
            if json {
                print_json(&d)?;
            } else if let Some(out) = out {
                std::fs::write(&out, d.page())?;
                println!("wrote {}", out.display());
            } else {
                print!("{}", d.markdown());
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Data(DataCmd::Coverage {
            format,
            constructs: true,
            next,
            db,
            json,
            ..
        }) => {
            let (db, _) = db.load()?;
            let lib = card_library(&db)?;
            let legal = |c: &kiln_data::CardRecord| {
                c.layout.is_deck_card() && c.legality(&format) != kiln_data::Legality::NotLegal
            };
            let v = lib.uncovered_constructs(&db, legal);
            if json {
                print_json(&v)?;
            } else {
                println!(
                    "{} construct(s) no scenario-verified card uses (ADR-0017); sole = parsed cards a scenario for it verifies:",
                    v.len()
                );
                for u in v.iter().take(next) {
                    let names: Vec<&str> = u.cards.iter().take(4).map(String::as_str).collect();
                    println!(
                        "  sole {:>3}  cards {:>3}  {}  ({})",
                        u.sole,
                        u.cards.len(),
                        u.construct,
                        names.join(", ")
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Data(DataCmd::Coverage {
            format,
            deck,
            db,
            json,
            ..
        }) => data_coverage(&format, deck.as_deref(), &db, json),
        Command::Deck(DeckCmd::Check {
            file,
            format,
            commanders,
            cards,
            db,
            json,
        }) => deck_check(&file, format, commanders, cards, &db, json),
        Command::Dev(DevCmd::CrCheck {
            cr,
            paths,
            require,
            json,
        }) => cr_check(&cr, &paths, require, json),
        Command::Dev(DevCmd::Fuzz(args)) => fuzz(&args),
        Command::Dev(DevCmd::Audit {
            spec,
            games,
            no_sense,
            db,
        }) => audit::audit(&spec, games, no_sense, &db),
        Command::Sim(cmd) => sim::sim(cmd),
        Command::Game(cmd) => game::game(cmd),
        Command::Playbook(cmd) => playbook::playbook(cmd),
        Command::Mcp(cmd) => mcp::mcp(cmd),
        Command::Judge(args) => judge::judge(&args),
        Command::Dev(DevCmd::Puzzles {
            db,
            policy,
            iterations,
            depth,
            dir,
            json,
        }) => {
            let (pool, make) = suite_policy(&db, &policy, iterations, depth)?;
            let s = kiln_testkit::puzzle::run_suite(&dir, &pool, make.as_ref())
                .map_err(|e| anyhow::anyhow!(e))?;
            if json {
                print_json(&s)?;
            } else {
                println!("{}", s.policy);
                for r in &s.results {
                    println!(
                        "  {}  {:<36} {} ({} decisions)",
                        if r.solved { "solved" } else { "FAILED" },
                        r.file,
                        r.outcome,
                        r.decisions
                    );
                }
                for e in &s.errors {
                    println!("  ERROR  {e}");
                }
                println!(
                    "win now: {}/{}, stop the win: {}/{}",
                    s.win_now.0, s.win_now.1, s.stop_the_win.0, s.stop_the_win.1
                );
            }
            Ok(if s.errors.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            })
        }
        Command::Dev(DevCmd::Blunders {
            db,
            policy,
            iterations,
            depth,
            dir,
            json,
        }) => {
            let (pool, make) = suite_policy(&db, &policy, iterations, depth)?;
            let s = kiln_testkit::blunder::run_suite(&dir, &pool, make.as_ref())
                .map_err(|e| anyhow::anyhow!(e))?;
            if json {
                print_json(&s)?;
            } else {
                println!("{}", s.policy);
                for r in &s.results {
                    println!(
                        "  {}  {:<44} picked {}",
                        if r.passed { "ok    " } else { "BLUNDER" },
                        r.file,
                        r.picked
                    );
                    if let (false, Some(why)) = (r.passed, &r.rationale) {
                        println!("           {why}");
                    }
                }
                for e in &s.errors {
                    println!("  ERROR  {e}");
                }
                println!("avoided: {}/{}", s.passed, s.total);
            }
            Ok(if s.errors.is_empty() && s.passed == s.total {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            })
        }
        Command::Dev(DevCmd::VerifyCards { db, list, json }) => {
            let (db, _) = db.load()?;
            let r = kiln_testkit::real::verify(&db).map_err(|e| anyhow::anyhow!(e))?;
            if json {
                print_json(&r)?;
            } else {
                println!(
                    "{} definitions: {} verified, {} unsupported, {} unverified, {} failing scenario(s)",
                    r.definitions,
                    r.verified.len(),
                    r.unsupported.len(),
                    r.unverified.len(),
                    r.failures.len()
                );
                if list {
                    for (card, files) in &r.verified {
                        println!("  verified  {card}  ({})", files.join(", "));
                    }
                }
                for u in &r.unsupported {
                    println!("  unsupported  {}: {}", u.card, u.reason);
                }
                for c in &r.unverified {
                    println!("  unverified  {c}");
                }
                for (f, e) in &r.failures {
                    println!("  FAILED  {f}: {e}");
                }
            }
            Ok(if r.failures.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        Command::Dev(DevCmd::CardSpike {
            sample,
            seed,
            defs,
            pool,
            phase_coverage,
            db,
            json,
        }) => {
            let (db, _) = db.load()?;
            let r = spike::run(&db, sample, seed, &defs, &pool, phase_coverage.as_deref())?;
            if json {
                print_json(&r)?;
            } else {
                let pct = |a: usize, b: usize| {
                    if b == 0 {
                        0.0
                    } else {
                        100.0 * a as f64 / b as f64
                    }
                };
                for (label, s) in [
                    ("curated cEDH pool", &r.curated_pool),
                    ("1,000-card sample", &r.sample),
                    ("all Commander-legal", &r.all_commander_legal),
                ] {
                    println!(
                        "{label}: {}/{} cards fully parsed ({:.1}%), {}/{} lines ({:.1}%), {:.1}% of parsed lines round-trip",
                        s.cards_fully_parsed,
                        s.cards,
                        pct(s.cards_fully_parsed, s.cards),
                        s.lines_parsed,
                        s.lines,
                        pct(s.lines_parsed, s.lines),
                        pct(s.lines_round_trip, s.lines_parsed)
                    );
                }
                println!(
                    "lint: caught {}/{} injected mis-parses ({:.1}%) {:?}",
                    r.lint.caught,
                    r.lint.mutants,
                    pct(r.lint.caught, r.lint.mutants),
                    r.lint.by_kind
                );
                let ok = r.hand_authored.iter().filter(|d| d.matches_oracle).count();
                println!(
                    "hand-authored YAML: {ok}/{} render to their Oracle text",
                    r.hand_authored.len()
                );
                if let Some(p) = &r.phase_rs {
                    println!("phase.rs supported on the same sets: {p:?}");
                }
                println!("top unparsed line shapes:");
                for (s, n) in r.top_unparsed.iter().take(15) {
                    println!("  {n:>5}  {s}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

mod spike;

fn fuzz(a: &FuzzArgs) -> Result<ExitCode> {
    use std::sync::Arc;

    use kiln_engine::{CardPool, GameRules};
    use kiln_policy::{GreedyPolicy, Policy, RandomPolicy};
    use kiln_sim::runner::{BatchConfig, Checks, SeatDeck, run_batch_seats};

    if a.players < 2 {
        bail!("--players must be at least 2");
    }
    if !matches!(a.policy.as_str(), "random" | "greedy" | "mixed") {
        bail!("--policy must be random, greedy or mixed");
    }
    let commander = a.commander || !a.decks.is_empty();
    let (pool, source) = if a.real {
        let (db, _) = a.db.load()?;
        let (pool, rejected) = kiln_sim::vanilla::vanilla_pool(&db);
        if pool.is_empty() {
            bail!("no card in {} converts to the M2 card IR", db.id());
        }
        let label = format!(
            "{} ({} vanilla-convertible cards, {rejected} creatures/lands rejected)",
            db.id(),
            pool.len()
        );
        (pool, label)
    } else if a.verified {
        let (db, _) = a.db.load()?;
        let defs = kiln_cards::defs::load_dir(&kiln_testkit::real::repo_root().join("cards/defs"))?;
        let (pool, rejected) = kiln_testkit::real::real_only_pool(&db, &defs);
        let label = format!(
            "{} ({} cards incl. tokens and lands; {} definitions unsupported)",
            db.id(),
            pool.len(),
            rejected.len()
        );
        (pool, label)
    } else if a.library {
        let (db, _) = a.db.load()?;
        let lib = card_library(&db)?;
        let (pool, _) = lib.pool();
        let label = format!("{} ({} supported cards incl. tokens)", db.id(), pool.len());
        (pool, label)
    } else if a.commander {
        // The M3 synthetic cards include legendary creatures to command.
        (CardPool::m3_test_set(), "synthetic M3 test set".to_owned())
    } else {
        (CardPool::test_set(), "synthetic M2 test set".to_owned())
    };
    let pool = Arc::new(pool);
    let fixed: Vec<SeatDeck> = if a.decks.is_empty() {
        Vec::new()
    } else {
        let (db, _) = a.db.load()?;
        a.decks
            .iter()
            .map(|path| seat_deck(&db, &pool, path))
            .collect::<Result<_>>()?
    };
    let cfg = BatchConfig {
        games: a.games,
        first: a.first,
        seed: a.seed,
        rules: GameRules {
            starting_life: a.life.unwrap_or(if commander { 40 } else { 20 }),
            turn_limit: Some(a.turn_limit),
            log_events: a.log_events,
            ..GameRules::default()
        },
        checks: Checks {
            invariants: a.invariants,
            views: a.views,
            replay_every: a.replay_every,
            concede_per_mille: a.concede,
            decision_limit: Some(a.decision_limit),
            permanent_limit: Some(a.permanent_limit),
        },
        threads: a.threads,
        commanders: commander,
    };
    let (players, deck_size, real, seed) = (
        a.players,
        a.deck_size,
        a.real || a.verified || a.library,
        a.seed,
    );
    let pool_for_decks = Arc::clone(&pool);
    let decks = move |index: u64| -> Vec<SeatDeck> {
        (0..players)
            .map(|seat| {
                if !fixed.is_empty() {
                    let i = (seat + usize::try_from(index).unwrap_or(0)) % fixed.len();
                    return fixed[i].clone();
                }
                let deck = if real {
                    let s = kiln_engine::rng::splitmix64(
                        kiln_engine::rng::game_seed(seed, index) ^ (seat as u64 + 1),
                    );
                    kiln_sim::vanilla::random_deck(&pool_for_decks, s, deck_size)
                } else {
                    kiln_engine::decks::test_deck(
                        &pool_for_decks,
                        seat + usize::try_from(index % 5).unwrap_or(0),
                        deck_size,
                    )
                };
                SeatDeck {
                    deck,
                    commanders: Vec::new(),
                }
            })
            .collect()
    };
    let pass = a.pass;
    let policy = a.policy.clone();
    let policies = move |_| -> Vec<Box<dyn Policy>> {
        (0..players)
            .map(|seat| match (policy.as_str(), seat % 2) {
                ("greedy", _) | ("mixed", 1) => {
                    Box::new(GreedyPolicy::default()) as Box<dyn Policy>
                }
                _ => Box::new(RandomPolicy::new(pass)) as Box<dyn Policy>,
            })
            .collect()
    };
    let stats = run_batch_seats(&pool, &cfg, decks, policies);
    if a.json {
        print_json(
            &serde_json::json!({ "source": source, "players": players, "config": cfg, "stats": stats }),
        )?;
    } else {
        let secs = stats.elapsed_ms as f64 / 1000.0;
        println!(
            "Fuzzed {} {players}-player games on {source} in {secs:.1}s ({:.0} games/s)",
            stats.games,
            stats.games as f64 / secs.max(0.001)
        );
        println!(
            "  results: wins by seat {:?}, draws {}, aborted (turn limit) {}",
            stats.wins_by_seat, stats.draws, stats.aborted
        );
        let g = stats.games.max(1) as f64;
        println!(
            "  avg turns {:.1}, decisions/game {:.0}, policy calls/game {:.0}",
            stats.total_turns as f64 / g,
            stats.total_decisions as f64 / g,
            stats.total_policy_calls as f64 / g
        );
        println!(
            "  checks: invariants {}, views {}, replays verified {}",
            if a.invariants { "on" } else { "off" },
            if a.views { "on" } else { "off" },
            stats.replays_checked
        );
        let endings: Vec<String> = stats
            .endings
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect();
        println!("  endings: {}", endings.join(", "));
        println!(
            "  violations {}, replay divergences {}, panics {}",
            stats.violation_count, stats.replay_failure_count, stats.panic_count
        );
        for (i, s, m) in stats
            .violations
            .iter()
            .chain(&stats.replay_failures)
            .chain(&stats.panics)
            .take(10)
        {
            println!("    game {i} (seed {s:#x}): {m}");
        }
    }
    Ok(if stats.clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// A Commander decklist as one seat's deck: it must be legal and every card
/// verified (FR-S8), and every card in `pool`.
fn seat_deck(
    db: &CardDb,
    pool: &kiln_engine::CardPool,
    path: &Path,
) -> Result<kiln_sim::runner::SeatDeck> {
    let report = check_file(db, path, "commander".to_owned(), Vec::new())?;
    if !report.legal {
        bail!(
            "{} isn't a legal Commander deck: {:?}",
            path.display(),
            report.violations
        );
    }
    if !report.coverage.experiment_ready {
        bail!("{}: not every card is verified", path.display());
    }
    let mut seat = kiln_sim::runner::SeatDeck {
        deck: Vec::new(),
        commanders: Vec::new(),
    };
    for line in &report.cards {
        let def = pool
            .by_name(&line.name)
            .with_context(|| format!("{}: {} isn't in the pool", path.display(), line.name))?;
        let into = if line.commander {
            &mut seat.commanders
        } else {
            &mut seat.deck
        };
        for _ in 0..line.qty {
            into.push(def);
        }
    }
    Ok(seat)
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

#[cfg(feature = "fetch")]
fn data_fetch(cache: &Path, force: bool, rulings: bool, json: bool) -> Result<ExitCode> {
    use kiln_data::fetch::{Fetched, fetch_bulk};
    let mut kinds = vec!["oracle_cards"];
    if rulings {
        kinds.push("rulings");
    }
    let mut out = Vec::new();
    for kind in kinds {
        let r = fetch_bulk(kind, cache, force)?;
        let (status, path, meta, age) = match r {
            Fetched::Downloaded { path, meta } => ("downloaded", path, meta, None),
            Fetched::CachedFresh {
                path,
                meta,
                age_secs,
            } => ("cached", path, meta, Some(age_secs)),
        };
        if !json {
            match age {
                Some(a) => println!(
                    "{kind}: cached copy is {}h old (< 24h), not re-downloading; use --force to override\n  {}",
                    a / 3600,
                    path.display()
                ),
                None => println!(
                    "{kind}: downloaded {} bytes (Scryfall updated {})\n  {}",
                    meta.size,
                    meta.updated_at,
                    path.display()
                ),
            }
        }
        out.push(serde_json::json!({ "kind": kind, "status": status, "path": path, "meta": meta }));
    }
    if json {
        print_json(&out)?;
    } else {
        println!("next: kiln data build");
    }
    Ok(ExitCode::SUCCESS)
}

fn first_existing(cache: &Path, stem: &str) -> Option<PathBuf> {
    ["jsonl", "json", "jsonl.gz", "json.gz"]
        .iter()
        .map(|ext| cache.join(format!("{stem}.{ext}")))
        .find(|p| p.exists())
}

fn data_build(
    input: Option<PathBuf>,
    rulings: Option<PathBuf>,
    source_date: Option<String>,
    cache: &Path,
    json: bool,
) -> Result<ExitCode> {
    let Some(input) = input.or_else(|| first_existing(cache, "oracle_cards")) else {
        bail!(
            "no oracle_cards file in {}; run `kiln data fetch` or pass --input PATH",
            cache.display()
        );
    };
    let rulings = rulings.or_else(|| first_existing(cache, "rulings"));
    #[cfg(feature = "fetch")]
    let meta_date = kiln_data::fetch::FetchMeta::read(&input).map(|m| m.source_date());
    #[cfg(not(feature = "fetch"))]
    let meta_date: Option<String> = None;
    let source_date = source_date
        .or(meta_date)
        .unwrap_or_else(|| "unknown".into());
    let t = Instant::now();
    let (db, report) = kiln_data::build(&BuildInput {
        oracle_cards: &input,
        rulings: rulings.as_deref(),
        source: "scryfall/oracle_cards".into(),
        source_date,
    })
    .with_context(|| format!("building card DB from {}", input.display()))?;
    let build_ms = t.elapsed().as_millis();
    let path = db.write_to_dir(cache)?;
    let stem = path.with_extension("");
    let report_json = stem.with_file_name(format!(
        "{}-report.json",
        stem.file_name()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default()
    ));
    let report_md = report_json.with_extension("md");
    std::fs::write(&report_json, serde_json::to_string_pretty(&report)?)
        .with_context(|| format!("writing {}", report_json.display()))?;
    std::fs::write(&report_md, report.to_markdown())
        .with_context(|| format!("writing {}", report_md.display()))?;
    if json {
        print_json(
            &serde_json::json!({ "db": path, "report": report_json, "build_ms": build_ms, "summary": {
                "db_id": report.db_id, "cards": report.cards, "deck_cards": report.deck_cards,
                "unknown_layouts": report.unknown_layouts, "cards_with_issues": report.cards_with_issues,
                "color_identity_mismatches": report.color_identity_mismatches.len(), "duplicate_names": report.duplicate_names.len(),
            }}),
        )?;
    } else {
        println!("Built card DB {} in {build_ms} ms", report.db_id);
        println!(
            "  {} cards ({} deck-eligible), {} with data issues",
            report.cards, report.deck_cards, report.cards_with_issues
        );
        println!("  unknown layouts: {:?}", report.unknown_layouts);
        println!(
            "  color identity mismatches vs source: {}",
            report.color_identity_mismatches.len()
        );
        println!(
            "  duplicate deck-card names: {}",
            report.duplicate_names.len()
        );
        println!("  db:     {}", path.display());
        println!("  report: {}", report_md.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn data_info(args: &DbArgs, json: bool) -> Result<ExitCode> {
    let (db, load_ms) = args.load()?;
    let deck_cards = db
        .cards()
        .iter()
        .filter(|c| c.layout.is_deck_card())
        .count();
    if json {
        print_json(
            &serde_json::json!({ "db_id": db.id(), "version": db.version, "content_sha256": db.content_sha256, "cards": db.len(), "deck_cards": deck_cards, "load_ms": load_ms }),
        )?;
    } else {
        println!(
            "Card DB {}\n  {}\n  {} cards ({deck_cards} deck-eligible)\n  loaded in {load_ms:.0} ms",
            db.id(),
            db.version,
            db.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn data_coverage(format: &str, deck: Option<&Path>, args: &DbArgs, json: bool) -> Result<ExitCode> {
    let (db, _) = args.load()?;
    if let Some(path) = deck {
        let report = check_file(&db, path, format.to_owned(), Vec::new())?;
        if json {
            print_json(
                &serde_json::json!({ "deck": report.deck.as_ref().map(|d| &d.id), "card_db": report.card_db, "coverage": report.coverage, "cards": report.cards }),
            )?;
        } else {
            print_coverage(&report);
            for c in &report.cards {
                println!(
                    "  {:<12} {}{}",
                    format!("{:?}", c.coverage).to_lowercase(),
                    c.name,
                    if c.qty > 1 {
                        format!(" ×{}", c.qty)
                    } else {
                        String::new()
                    }
                );
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let lib = card_library(&db)?;
    let legal = |c: &kiln_data::CardRecord| {
        c.layout.is_deck_card() && c.legality(format) != kiln_data::Legality::NotLegal
    };
    let counts = lib.counts(&db, legal);
    let total = counts.verified + counts.parsed + counts.unsupported;
    let reasons = lib.top_reasons(&db, legal, 15);
    if json {
        print_json(
            &serde_json::json!({ "format": format, "card_db": db.id(), "cards": total, "coverage": counts, "top_unsupported_reasons": reasons }),
        )?;
    } else {
        println!("Coverage of {total} {format}-legal cards in {}:", db.id());
        println!(
            "  verified {} ({} by constructs, ADR-0017) · parsed {} · unsupported {}  (supported from overrides {}, from the parser {})",
            counts.verified,
            counts.by_constructs,
            counts.parsed,
            counts.unsupported,
            counts.from_overrides,
            counts.from_parser
        );
        println!("Most common reasons a card is unsupported:");
        for (r, n) in reasons {
            println!("  {n:>6}  {r}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn check_file(
    db: &CardDb,
    path: &Path,
    format: String,
    commanders: Vec<String>,
) -> Result<DeckReport> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading decklist {}", path.display()))?;
    let parsed = parse_deck(&text, path.file_name().and_then(|n| n.to_str()));
    let mut parsed = parsed;
    if parsed.name.is_none() {
        parsed.name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
    }
    let lib = card_library(db)?;
    Ok(validate_with(
        db,
        &parsed,
        &ValidateOptions { format, commanders },
        &|c| lib.coverage(c.oracle_id),
    ))
}

/// The card library (ADR-0007): overrides from `cards/defs/`, the parser for
/// the rest, and `verified` from the real-card scenarios.
fn card_library(db: &CardDb) -> Result<kiln_sim::library::Library> {
    let root = kiln_testkit::real::repo_root();
    let defs = kiln_cards::defs::load_dir(&root.join("cards/defs"))?;
    let verified: std::collections::BTreeSet<String> = kiln_testkit::real::verify(db)
        .map(|r| r.verified.into_keys().collect())
        .unwrap_or_default();
    Ok(kiln_sim::library::Library::build(db, &defs, &verified))
}

fn deck_check(
    file: &Path,
    format: String,
    commanders: Vec<String>,
    list_cards: bool,
    args: &DbArgs,
    json: bool,
) -> Result<ExitCode> {
    let (db, _) = args.load()?;
    let report = check_file(&db, file, format, commanders)?;
    if json {
        print_json(&report)?;
    } else {
        let name = report
            .deck
            .as_ref()
            .and_then(|d| d.name.clone())
            .unwrap_or_else(|| file.display().to_string());
        let id = report.deck.as_ref().map(|d| d.id.as_str()).unwrap_or("-");
        println!(
            "{name} (deck {id}): {}",
            if report.legal { "LEGAL" } else { "NOT LEGAL" }
        );
        println!("  format {} · card DB {}", report.format, report.card_db);
        println!(
            "  commander(s): {} · color identity: {} · size: {}",
            if report.commanders.is_empty() {
                "none".to_owned()
            } else {
                report.commanders.join(" + ")
            },
            report.color_identity.as_deref().unwrap_or("-"),
            report.size
        );
        if !report.violations.is_empty() {
            println!("Violations:");
            for v in &report.violations {
                let rule = v.rule.map(|r| format!("[CR {r}] ")).unwrap_or_default();
                println!("  ✗ {rule}{}", v.message);
                for c in v.cards.iter().take(20) {
                    println!("      - {c}");
                }
            }
        }
        if !report.warnings.is_empty() {
            println!("Warnings:");
            for w in &report.warnings {
                let rule = w.rule.map(|r| format!("[CR {r}] ")).unwrap_or_default();
                println!("  ! {rule}{}", w.message);
            }
        }
        print_coverage(&report);
        if list_cards {
            for c in &report.cards {
                let role = if c.commander { " (commander)" } else { "" };
                println!(
                    "  {:<12} {}{}{role}",
                    format!("{:?}", c.coverage).to_lowercase(),
                    c.name,
                    if c.qty > 1 {
                        format!(" ×{}", c.qty)
                    } else {
                        String::new()
                    }
                );
            }
        }
    }
    Ok(if report.legal {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn print_coverage(r: &DeckReport) {
    let c = &r.coverage;
    println!(
        "Coverage: {} verified · {} parsed · {} unsupported → {}",
        c.verified,
        c.parsed,
        c.unsupported,
        if c.experiment_ready {
            "experiment-ready"
        } else {
            "not experiment-ready (experiments refuse unverified cards)"
        }
    );
    for (reason, n) in &c.unsupported_reasons {
        println!("  {n} card(s): {reason}");
    }
}

fn cr_check(cr: &Path, paths: &[PathBuf], require: bool, json: bool) -> Result<ExitCode> {
    if !cr.exists() {
        let msg = format!(
            "CR text not found at {}; download it with the commands in CLAUDE.md",
            cr.display()
        );
        if require {
            bail!(msg);
        }
        eprintln!("skipping cr-check: {msg}");
        return Ok(ExitCode::SUCCESS);
    }
    let tree = kiln_testkit::RuleTree::load(cr)?;
    let (cites, problems) = kiln_testkit::check_tree(&tree, paths)?;
    if json {
        print_json(
            &serde_json::json!({ "cr": tree.effective, "rules": tree.len(), "citations": cites.len(), "problems": problems }),
        )?;
    } else {
        println!(
            "{} ({} rules): checked {} citations",
            tree.effective,
            tree.len(),
            cites.len()
        );
        for p in &problems {
            println!(
                "  ✗ {}:{} CR {}: {}",
                p.citation.file.display(),
                p.citation.line,
                p.citation.text,
                p.problem
            );
        }
        if problems.is_empty() {
            println!("  all citations valid");
        }
    }
    Ok(if problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// A policy maker for the puzzle and blunder suites, and the real-card pool.
type MakePolicy = Box<dyn Fn() -> Box<dyn kiln_policy::Policy>>;

fn suite_policy(
    db: &DbArgs,
    policy: &str,
    iterations: u32,
    depth: u32,
) -> anyhow::Result<(std::sync::Arc<kiln_engine::CardPool>, MakePolicy)> {
    let (db, _) = db.load()?;
    let defs = kiln_cards::defs::load_dir(&kiln_testkit::real::repo_root().join("cards/defs"))?;
    let pool = std::sync::Arc::new(kiln_testkit::real::real_pool(&db, &defs).0);
    let make: MakePolicy = match policy {
        "greedy" => Box::new(|| Box::new(kiln_policy::GreedyPolicy::piloting())),
        "search" => Box::new(move || {
            Box::new(kiln_search::SearchPolicy::greedy(
                kiln_search::SearchConfig {
                    iterations,
                    rollout_depth: depth,
                    ..kiln_search::SearchConfig::default()
                },
            ))
        }),
        other => anyhow::bail!("--policy must be greedy or search, not {other:?}"),
    };
    Ok((pool, make))
}
