//! The tournament meta corpus (`tests/fixtures/meta/<snapshot>/`, M15): real
//! cEDH decklists from EDHTop16. Needs the card DB; skipped without it.
//!
//! Every list must stay legal. Each snapshot's `ready.list` is a ratchet: the
//! decks it names must stay fully verified (`experiment_ready`), and a deck
//! that becomes fully verified must be added to it, so progress is recorded
//! and can't silently regress.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kiln_sim::deck::{ValidateOptions, parse_deck, validate_with};
use kiln_sim::library::Library;
use kiln_testkit::real::{locate_db, repo_root, verify};

fn snapshots() -> Vec<PathBuf> {
    let root = repo_root().join("tests/fixtures/meta");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("{}: {e}", root.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn decklists(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "txt") && !p.ends_with("ready.list"))
        .collect();
    files.sort();
    files
}

/// Deck file names listed in `ready.list` (`#` starts a comment).
fn ready(dir: &Path) -> BTreeSet<String> {
    let path = dir.join("ready.list");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn meta_corpus_lists_are_legal_and_ready_decks_stay_verified() {
    let Some(db) = locate_db() else { return };
    let defs = kiln_cards::defs::load_dir(&repo_root().join("cards/defs"))
        .unwrap_or_else(|e| panic!("{e}"));
    let verified = verify(&db)
        .unwrap_or_else(|e| panic!("{e}"))
        .verified
        .into_keys()
        .collect();
    let lib = Library::build(&db, &defs, &verified);

    let snaps = snapshots();
    assert!(
        !snaps.is_empty(),
        "no snapshot folders under tests/fixtures/meta"
    );
    let mut problems = Vec::new();
    for dir in snaps {
        let listed = ready(&dir);
        let files = decklists(&dir);
        let names: BTreeSet<String> = files
            .iter()
            .filter_map(|f| f.file_name().and_then(|n| n.to_str()).map(str::to_owned))
            .collect();
        for r in listed.difference(&names) {
            problems.push(format!(
                "{}/ready.list names {r}, which isn't in the folder",
                dir.display()
            ));
        }
        for f in &files {
            let file = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let text =
                std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let report = validate_with(
                &db,
                &parse_deck(&text, Some(file)),
                &ValidateOptions::default(),
                &|c| lib.coverage(c.oracle_id),
            );
            if !report.legal || report.size != 100 {
                problems.push(format!(
                    "{file}: not a legal 100-card deck ({} cards): {:?}",
                    report.size,
                    report
                        .violations
                        .iter()
                        .map(|v| &v.message)
                        .collect::<Vec<_>>()
                ));
            }
            let is_ready = report.coverage.experiment_ready;
            match (listed.contains(file), is_ready) {
                (true, false) => problems.push(format!(
                    "{file} is in ready.list but has {} parsed and {} unsupported cards",
                    report.coverage.parsed, report.coverage.unsupported
                )),
                (false, true) => problems.push(format!(
                    "{file} is now fully verified: add it to {}/ready.list",
                    dir.display()
                )),
                _ => {}
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
