//! Real-card verification (M3 plan, B-D13).
//!
//! A card is *verified* when it has an IR definition in `cards/defs/`, the
//! engine supports all of it, and CR-cited scenarios in
//! `tests/scenarios-real/` that list it under `verifies:` pass. Real cards'
//! characteristics come from the local card DB, which is never committed,
//! so this runs only where a DB exists (Q25).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiln_cards::defs::{CardFile, load_dir};
use kiln_data::{CardDb, NameMatch};
use kiln_engine::{CardDef, CardPool};
use serde::Serialize;

use crate::scenario;

/// The repository root, found at run time so a binary works from any
/// directory: the nearest directory above the executable (a binary in
/// `target/release` belongs to its checkout), then above the current
/// directory, that holds `cards/defs`; else the checkout it was built in.
pub fn repo_root() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let is_root = |d: &Path| d.join("cards/defs").is_dir() && d.join("Cargo.toml").is_file();
        let exe = std::env::current_exe()
            .ok()
            .and_then(|e| std::fs::canonicalize(e).ok());
        // macOS application bundles ship immutable engine definitions beside
        // the executable, independent of checkout paths or the launch cwd.
        if let Some(resources) = exe
            .as_ref()
            .and_then(|path| path.parent())
            .and_then(|path| path.parent())
            .map(|path| path.join("Resources"))
            && resources.join("cards/defs").is_dir()
            && resources.join("tests/scenarios-real").is_dir()
        {
            return resources;
        }
        let cwd = std::env::current_dir().ok();
        exe.iter()
            .chain(cwd.iter())
            .find_map(|start| {
                start
                    .ancestors()
                    .find(|d| is_root(d))
                    .map(Path::to_path_buf)
            })
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
    })
    .clone()
}

/// The local card DB: `KILN_CARD_DB`, else `data/cache/current`. `None` if there's none.
pub fn locate_db() -> Option<CardDb> {
    let explicit = std::env::var_os("KILN_CARD_DB").map(PathBuf::from);
    let path = CardDb::locate(explicit.as_deref(), &repo_root().join("data/cache")).ok()?;
    CardDb::load(&path).ok()
}

/// Lands built from the DB without IR definitions (their only abilities are
/// intrinsic, CR 305.6).
pub const PLAIN_LANDS: [&str; 15] = [
    "Plains",
    "Island",
    "Swamp",
    "Mountain",
    "Forest",
    "Tundra",
    "Underground Sea",
    "Badlands",
    "Taiga",
    "Savannah",
    "Scrubland",
    "Volcanic Island",
    "Bayou",
    "Plateau",
    "Tropical Island",
];

/// Why a defined card isn't in the pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejected {
    pub card: String,
    pub reason: String,
}

/// The synthetic M3 test set plus real cards: the plain lands and every
/// supported definition. Returns the pool and the definitions it couldn't use.
pub fn real_pool(db: &CardDb, defs: &[CardFile]) -> (CardPool, Vec<Rejected>) {
    add_real_cards(CardPool::m3_test_set(), db, defs)
}

/// Only real cards: the plain lands and every supported definition (for fuzzing decks of verified cards).
pub fn real_only_pool(db: &CardDb, defs: &[CardFile]) -> (CardPool, Vec<Rejected>) {
    add_real_cards(CardPool::new(), db, defs)
}

/// Runs `f` on a thread with room for the deepest card: parsing and the
/// rules interpreter recurse through card IR, debug frames are large, and
/// test threads (and async test runtimes) get 2 MiB.
fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    let slot = std::sync::Mutex::new(Some(f));
    let run = || slot.lock().ok().and_then(|mut g| g.take()).map(|f| f());
    std::thread::scope(|s| {
        match std::thread::Builder::new()
            .name("kiln-real".into())
            .stack_size(256 << 20)
            .spawn_scoped(s, run)
        {
            Ok(h) => h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
            // No thread to be had: run here.
            Err(_) => None,
        }
    })
    .or_else(run)
    .unwrap_or_else(|| unreachable!("on_big_stack ran nothing"))
}

fn add_real_cards(pool: CardPool, db: &CardDb, defs: &[CardFile]) -> (CardPool, Vec<Rejected>) {
    on_big_stack(|| add_real_cards_here(pool, db, defs))
}

fn add_real_cards_here(
    mut pool: CardPool,
    db: &CardDb,
    defs: &[CardFile],
) -> (CardPool, Vec<Rejected>) {
    let mut rejected = Vec::new();
    let record = |name: &str| match db.resolve(name, "commander") {
        NameMatch::Exact(i) => Ok(&db.cards()[i]),
        other => Err(format!("not found in the card DB: {other:?}")),
    };
    for name in PLAIN_LANDS {
        match record(name).and_then(|r| CardDef::from_record(r).map_err(|e| e.reason)) {
            Ok(def) => {
                pool.add(def);
            }
            Err(reason) => rejected.push(Rejected {
                card: name.into(),
                reason,
            }),
        }
    }
    for f in defs {
        let built = record(&f.card).and_then(|r| {
            let def = CardDef::from_record_faces(r, &f.faces).map_err(|e| e.reason)?;
            pool.try_add(def).map_err(|e| e.reason)
        });
        if let Err(reason) = built {
            rejected.push(Rejected {
                card: f.card.clone(),
                reason,
            });
        }
    }
    // ADR-0007: verified cards without a definition file are defined by the
    // parser, as `verify` defines them.
    let defined: std::collections::BTreeSet<&str> = defs.iter().map(|d| d.card.as_str()).collect();
    for name in scenario_verified_names() {
        if !defined.contains(name.as_str())
            && let Some(def) = parsed_def(db, &name)
        {
            let _ = pool.try_add(def);
        }
    }
    (pool, rejected)
}

/// Every card a real-card scenario names in `verifies:`.
fn scenario_verified_names() -> std::collections::BTreeSet<String> {
    let dir = repo_root().join("tests/scenarios-real");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return std::collections::BTreeSet::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|f| scenario::load(f).ok())
        .flat_map(|s| s.verifies)
        .collect()
}

/// The verification report.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub definitions: usize,
    /// Defined cards the engine can't run yet, with reasons.
    pub unsupported: Vec<Rejected>,
    /// Verified cards and the scenarios that verify them.
    pub verified: BTreeMap<String, Vec<String>>,
    /// Supported definitions no passing scenario verifies yet.
    pub unverified: Vec<String>,
    /// Scenario files that failed, with the error.
    pub failures: Vec<(String, String)>,
    /// Cards without a definition file that scenarios verify as the parser
    /// defines them (ADR-0007).
    pub parsed: Vec<String>,
}

/// The parser's definition of a single-faced card, if it parses completely
/// and passes the renderer lint (the library's rule, ADR-0007).
fn parsed_def(db: &CardDb, name: &str) -> Option<CardDef> {
    // The parser's creature types come from the card database (CR 205.3m).
    let mut types = std::collections::BTreeSet::new();
    for rec in db
        .cards()
        .iter()
        .filter(|_| !kiln_cards::parse::creature_types_known())
    {
        for face in &rec.faces {
            let tl = &face.type_line;
            if tl.has_type(kiln_types::CardType::Creature)
                || tl.has_type(kiln_types::CardType::Kindred)
            {
                types.extend(tl.subtypes.iter().map(|s| s.0.clone()));
            }
        }
    }
    kiln_cards::parse::set_creature_types(types);
    let rec = match db.resolve(name, "commander") {
        NameMatch::Exact(i) => &db.cards()[i],
        _ => return None,
    };
    if rec.faces.len() != 1 {
        let mut faces = Vec::new();
        for face in &rec.faces {
            let is_spell = face.type_line.has_type(kiln_types::CardType::Instant)
                || face.type_line.has_type(kiln_types::CardType::Sorcery);
            let parsed =
                kiln_cards::parse::parse_face_checked(&face.reminder_stripped, &rec.name, is_spell);
            if !parsed.complete() {
                return None;
            }
            faces.push(kiln_cards::ir::FaceIr {
                abilities: parsed.abilities,
            });
        }
        return CardDef::from_record_faces(rec, &faces).ok();
    }
    let front = rec.front();
    let is_spell = front.type_line.has_type(kiln_types::CardType::Instant)
        || front.type_line.has_type(kiln_types::CardType::Sorcery);
    let parsed =
        kiln_cards::parse::parse_face_checked(&front.reminder_stripped, &rec.name, is_spell);
    if !parsed.complete() {
        return None;
    }
    let face = kiln_cards::ir::FaceIr {
        abilities: parsed.abilities,
    };
    CardDef::from_record_ir(rec, &face).ok()
}

/// Loads `cards/defs/`, builds the real pool and runs every real-card scenario.
pub fn verify(db: &CardDb) -> Result<Report, String> {
    on_big_stack(|| verify_here(db))
}

fn verify_here(db: &CardDb) -> Result<Report, String> {
    let root = repo_root();
    let defs = load_dir(&root.join("cards/defs")).map_err(|e| e.to_string())?;
    let (mut pool, unsupported) = real_pool(db, &defs);
    let dir = root.join("tests/scenarios-real");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "yaml"))
        .collect();
    files.sort();
    let loaded: Vec<(PathBuf, Result<scenario::Scenario, scenario::ScenarioError>)> = files
        .iter()
        .map(|f| (f.clone(), scenario::load(f)))
        .collect();
    // ADR-0007: a card the parser handles needs no definition file; the
    // cards scenarios verify join the pool as the parser defines them.
    let defined: std::collections::BTreeSet<&str> = defs.iter().map(|d| d.card.as_str()).collect();
    let wanted: std::collections::BTreeSet<String> = loaded
        .iter()
        .filter_map(|(_, s)| s.as_ref().ok())
        .flat_map(|s| s.verifies.iter().cloned())
        .filter(|c| !defined.contains(c.as_str()))
        .collect();
    let mut parsed = Vec::new();
    for name in &wanted {
        if let Some(def) = parsed_def(db, name)
            && pool.try_add(def).is_ok()
        {
            parsed.push(name.clone());
        }
    }
    // Predefined tokens (CR 111.10) can start a scenario on the battlefield
    // by name ("Treasure"). Only scenario pools carry them, so fuzz decks
    // never draw a token as a card.
    for name in ["Treasure", "Gold", "Food", "Clue", "Blood", "Powerstone"] {
        if pool.by_name(name).is_none()
            && let Ok(def) =
                kiln_engine::card::token_def(&kiln_cards::ir::TokenSpec::Predefined(name.into()))
        {
            pool.add(def);
        }
    }
    let pool = Arc::new(pool);
    let mut report = Report {
        definitions: defs.len(),
        unsupported,
        parsed,
        ..Report::default()
    };
    for (f, loaded) in loaded {
        let label = f
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let result = loaded.and_then(|s| {
            if s.cr.is_empty() {
                return Err(scenario::ScenarioError::Setup("cites no CR rule".into()));
            }
            scenario::run(&s, &pool).map(|_| s)
        });
        match result {
            Ok(s) => {
                for card in s.verifies {
                    report.verified.entry(card).or_default().push(label.clone());
                }
            }
            Err(e) => report.failures.push((label, e.to_string())),
        }
    }
    let bad: Vec<&str> = report.unsupported.iter().map(|r| r.card.as_str()).collect();
    // Only supported cards count; a scenario can't verify a card the pool lacks.
    report
        .verified
        .retain(|card, _| pool.by_name(card).is_some() && !bad.contains(&card.as_str()));
    report.unverified = defs
        .iter()
        .map(|d| d.card.clone())
        .filter(|c| !bad.contains(&c.as_str()) && !report.verified.contains_key(c))
        .collect();
    Ok(report)
}
