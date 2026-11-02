//! The blunder suite (`tests/blunders/`): greedy piloting a seat must avoid
//! every blunder. Needs the real card DB (Q25); skips without it.

use std::sync::Arc;

use kiln_policy::{GreedyPolicy, Policy};

#[test]
fn greedy_avoids_every_blunder() {
    let Some(db) = kiln_testkit::real::locate_db() else {
        return;
    };
    let root = kiln_testkit::real::repo_root();
    let defs =
        kiln_cards::defs::load_dir(&root.join("cards/defs")).unwrap_or_else(|e| panic!("{e}"));
    let pool = Arc::new(kiln_testkit::real::real_pool(&db, &defs).0);
    let make = || Box::new(GreedyPolicy::piloting()) as Box<dyn Policy>;
    let s = kiln_testkit::blunder::run_suite(&root.join("tests/blunders"), &pool, &make)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    let failed: Vec<String> = s
        .results
        .iter()
        .filter(|r| !r.passed)
        .map(|r| format!("{} picked {}", r.file, r.picked))
        .collect();
    assert!(failed.is_empty(), "blunders: {failed:#?}");
}
