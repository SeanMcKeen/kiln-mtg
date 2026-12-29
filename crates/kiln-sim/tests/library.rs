//! The card library's precedence (ADR-0007, M3 plan C1). Needs the local
//! card DB; skips without one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kiln_cards::{Coverage, Provenance};
use kiln_data::{CardDb, NameMatch};
use kiln_sim::library::Library;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn db() -> Option<CardDb> {
    let explicit = std::env::var_os("KILN_CARD_DB").map(PathBuf::from);
    let path = CardDb::locate(explicit.as_deref(), &root().join("data/cache")).ok()?;
    CardDb::load(&path).ok()
}

#[test]
fn overrides_win_parser_fills_in_and_gaps_are_named() {
    let Some(db) = db() else {
        eprintln!("skipping: no card DB");
        return;
    };
    let defs =
        kiln_cards::defs::load_dir(&root().join("cards/defs")).unwrap_or_else(|e| panic!("{e}"));
    let verified: BTreeSet<String> =
        ["Thassa's Oracle".to_owned(), "Beloved Beggar".to_owned()].into();
    let lib = Library::build(&db, &defs, &verified);
    let card = |name: &str| {
        let NameMatch::Exact(i) = db.resolve(name, "commander") else {
            panic!("{name} not in the DB");
        };
        lib.get(db.cards()[i].oracle_id)
            .unwrap_or_else(|| panic!("{name} not in the library"))
    };

    let oracle = card("Thassa's Oracle");
    assert!(matches!(
        oracle.definition.provenance,
        Provenance::Override { .. }
    ));
    assert!(oracle.definition.coverage.is_verified());
    assert!(oracle.def.is_some());

    // A scenario naming a two-faced card by its front face verifies it.
    let beggar = card("Beloved Beggar // Generous Soul");
    assert!(
        beggar.definition.coverage.is_verified(),
        "{:?}",
        beggar.definition.coverage
    );

    // A definition without a passing scenario is only parsed.
    let murder = card("Murder");
    assert_eq!(murder.definition.coverage, Coverage::Parsed);

    // A vanilla creature comes from the parser (no override exists).
    let giant = card("Hill Giant");
    assert!(
        matches!(giant.definition.provenance, Provenance::Parser { .. }),
        "{:?}",
        giant.definition
    );
    // It has no abilities, so it uses no construct a scenario must cover:
    // verified by its (empty) set of constructs (ADR-0017).
    assert_eq!(
        giant.definition.coverage,
        Coverage::Verified {
            tests: vec![kiln_sim::library::CONSTRUCT_VERIFIED.into()],
            since: "ADR-0017".into(),
        }
    );

    // A parser card using a construct no verified card uses stays parsed:
    // only Thassa's Oracle is verified here, and it has no mana ability.
    let elves = card("Llanowar Elves");
    assert!(
        matches!(elves.definition.provenance, Provenance::Parser { .. }),
        "{:?}",
        elves.definition
    );
    assert_eq!(elves.definition.coverage, Coverage::Parsed);

    // A card neither an override nor the parser covers stays unsupported,
    // and the reason says why.
    let doomsday = card("Shahrazad");
    let Coverage::Unsupported { reasons } = &doomsday.definition.coverage else {
        panic!("{:?}", doomsday.definition.coverage);
    };
    assert!(!reasons.is_empty(), "{reasons:?}");
    assert!(doomsday.def.is_none());
}
