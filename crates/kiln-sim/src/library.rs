//! The card library (ADR-0007, M3 plan C1): one definition per card from the
//! hybrid front-end.
//!
//! Precedence, per card:
//! 1. a YAML override in `cards/defs/` (provenance `override`);
//! 2. otherwise the Oracle-text parser, accepted only if every line parses,
//!    every parsed line passes the renderer lint, and the engine supports the
//!    result (provenance `parser`);
//! 3. otherwise `unsupported`, with every reason.
//!
//! A card is `verified` when its definition is supported and a real-card
//! scenario verifies it (supplied by the caller); otherwise `parsed`.

use std::collections::{BTreeMap, BTreeSet};

use kiln_cards::defs::CardFile;
use kiln_cards::ir::FaceIr;
use kiln_cards::parse::parse_face_checked;
use kiln_cards::{CardDefinition, Coverage, CoverageLevel, Provenance, UnsupportedSpan};
use kiln_data::{CardDb, CardRecord};
use kiln_engine::{CardDef, CardPool, DefId};
use kiln_types::{CardType, OracleId};
use serde::Serialize;

/// The parser's version, recorded in provenance.
pub const GRAMMAR_VERSION: &str = "m3-1";

/// One card's definition and engine form.
#[derive(Debug, Clone)]
pub struct LibraryCard {
    pub name: String,
    pub definition: CardDefinition,
    /// The engine definition, when the card is supported.
    pub def: Option<CardDef>,
}

/// Coverage counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub verified: u64,
    pub parsed: u64,
    pub unsupported: u64,
    /// Supported cards by provenance.
    pub from_overrides: u64,
    pub from_parser: u64,
    /// Verified cards verified by their constructs (ADR-0017), not by a
    /// scenario of their own.
    pub by_constructs: u64,
}

/// An IR construct no verified card uses, and the parsed cards waiting on
/// it (ADR-0017).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UncoveredConstruct {
    pub construct: String,
    /// Parsed cards that use it, by name.
    pub cards: Vec<String>,
    /// How many of them it's the only uncovered construct of: a scenario
    /// covering it verifies these.
    pub sole: u64,
}

/// Every deck card's definition.
#[derive(Debug, Clone, Default)]
pub struct Library {
    cards: BTreeMap<OracleId, LibraryCard>,
}

/// The marker in `Coverage::Verified::tests` for a card verified by its
/// constructs rather than by a scenario of its own (ADR-0017).
pub const CONSTRUCT_VERIFIED: &str = "constructs";

/// Fields whose string values are free text (names, types, mana symbols),
/// not IR choices: their presence is a construct, their value isn't.
const FREE_TEXT: [&str; 14] = [
    "name",
    "card",
    "named",
    "text",
    "types",
    "not_types",
    "subtypes",
    "not_subtypes",
    "supertypes",
    "not_supertypes",
    "chosen_subtype",
    "land_type",
    "creature_type",
    "spell_types",
];

/// The IR constructs `def` uses (ADR-0017): every field path of its
/// serialized abilities, with enum variants, flags and identifier values,
/// but not numbers or free text. Each path names its field with the two
/// fields above it (`cost_increase.spells/controller=you`), so a field means
/// one thing per construct. Two cards with the same constructs differ only
/// in amounts, names and types, which the engine handles generically.
pub fn constructs(def: &CardDef) -> BTreeSet<String> {
    fn ident(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 48
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }
    fn empty(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Null | serde_json::Value::Bool(false) => true,
            serde_json::Value::Array(a) => a.is_empty(),
            serde_json::Value::Object(m) => m.is_empty(),
            serde_json::Value::String(s) => s.is_empty(),
            _ => false,
        }
    }
    fn walk(ctx: &str, v: &serde_json::Value, out: &mut BTreeSet<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    if empty(x) {
                        continue;
                    }
                    out.insert(format!("{ctx}/{k}"));
                    let free = FREE_TEXT.contains(&k.as_str());
                    // Two levels of context: a field under a cost increase
                    // isn't the same construct as under a cost reduction.
                    let inner = format!("{}.{k}", ctx.rsplit('.').next().unwrap_or(ctx));
                    match x {
                        serde_json::Value::Bool(true) => {
                            out.insert(format!("{ctx}/{k}=true"));
                        }
                        serde_json::Value::String(s) if !free && ident(s) => {
                            out.insert(format!("{ctx}/{k}={s}"));
                        }
                        serde_json::Value::Array(a) if !free => {
                            for e in a {
                                match e {
                                    serde_json::Value::String(s) if ident(s) => {
                                        out.insert(format!("{ctx}/{k}={s}"));
                                    }
                                    _ => walk(&inner, e, out),
                                }
                            }
                        }
                        serde_json::Value::Object(_) => walk(&inner, x, out),
                        _ => {}
                    }
                }
            }
            serde_json::Value::Array(a) => {
                for e in a {
                    walk(ctx, e, out);
                }
            }
            serde_json::Value::String(s) if ident(s) => {
                out.insert(format!("{ctx}={s}"));
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    let faces = std::iter::once(def)
        .chain(def.back_face.as_deref())
        .chain(def.split_faces.iter())
        .chain(def.fused_face.as_deref());
    for d in faces {
        if let Ok(v) = serde_json::to_value(&d.abilities) {
            walk("ability", &v, &mut out);
        }
        if let Some(e) = &d.enchant
            && let Ok(v) = serde_json::to_value(e)
        {
            walk("enchant", &v, &mut out);
        }
    }
    out
}

fn unsupported(id: OracleId, reasons: Vec<UnsupportedSpan>) -> CardDefinition {
    CardDefinition {
        oracle_id: id,
        provenance: Provenance::None,
        coverage: Coverage::Unsupported { reasons },
    }
}

impl Library {
    /// Builds definitions for every deck card in `db`. `overrides` are the
    /// YAML definitions; `verified` names the cards real-card scenarios verify.
    pub fn build(db: &CardDb, overrides: &[CardFile], verified: &BTreeSet<String>) -> Library {
        set_parser_creature_types(db);
        let by_name: BTreeMap<&str, &CardFile> =
            overrides.iter().map(|f| (f.card.as_str(), f)).collect();
        let build = || {
            let mut cards = BTreeMap::new();
            for rec in db.cards().iter().filter(|c| c.layout.is_deck_card()) {
                let card = Self::define(rec, by_name.get(rec.name.as_str()).copied(), verified);
                cards.insert(rec.oracle_id, card);
            }
            let mut lib = Library { cards };
            lib.promote_by_constructs();
            lib
        };
        // The parser and the renderer lint recurse with the card's text; a
        // thread with room for the deepest card (debug frames are large, and
        // test threads get 2 MiB).
        std::thread::scope(|s| {
            match std::thread::Builder::new()
                .name("kiln-library".into())
                .stack_size(256 << 20)
                .spawn_scoped(s, build)
            {
                Ok(h) => h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
                // No thread to be had: build here.
                Err(_) => build(),
            }
        })
    }

    /// ADR-0017: a parser-built card whose IR (already matched against its
    /// Oracle text by the renderer lint) uses only constructs that some
    /// scenario-verified card uses is verified by those constructs.
    fn promote_by_constructs(&mut self) {
        let mut covered = BTreeSet::new();
        for c in self.cards.values() {
            if let (Coverage::Verified { .. }, Some(def)) = (&c.definition.coverage, &c.def) {
                covered.extend(constructs(def));
            }
        }
        for c in self.cards.values_mut() {
            if c.definition.coverage == Coverage::Parsed
                && matches!(c.definition.provenance, Provenance::Parser { .. })
                && let Some(def) = &c.def
                && constructs(def).is_subset(&covered)
            {
                c.definition.coverage = Coverage::Verified {
                    tests: vec![CONSTRUCT_VERIFIED.into()],
                    since: "ADR-0017".into(),
                };
            }
        }
    }

    fn define(
        rec: &CardRecord,
        over: Option<&CardFile>,
        verified: &BTreeSet<String>,
    ) -> LibraryCard {
        let id = rec.oracle_id;
        let done = |provenance: Provenance, def: CardDef| {
            // A scenario may name a two-faced card by its front face, as
            // decklists do (Beloved Beggar for Beloved Beggar // Generous Soul).
            let front_named = rec
                .name
                .split_once(" // ")
                .is_some_and(|(front, _)| verified.contains(front));
            let coverage = if verified.contains(&rec.name) || front_named {
                Coverage::Verified {
                    tests: Vec::new(),
                    since: "M3".into(),
                }
            } else {
                Coverage::Parsed
            };
            LibraryCard {
                name: rec.name.clone(),
                definition: CardDefinition {
                    oracle_id: id,
                    provenance,
                    coverage,
                },
                def: Some(def),
            }
        };
        let fail = |reasons: Vec<UnsupportedSpan>| LibraryCard {
            name: rec.name.clone(),
            definition: unsupported(id, reasons),
            def: None,
        };
        if let Some(f) = over {
            return match CardDef::from_record_faces(rec, &f.faces) {
                Ok(def) => done(
                    Provenance::Override {
                        file: format!("cards/defs/{}", f.card),
                        author: "repository".into(),
                    },
                    def,
                ),
                Err(e) => fail(vec![UnsupportedSpan::whole_card(e.reason)]),
            };
        }
        // Multi-face cards: every face parses, then the layout's own rules
        // (CR 709-712, 715) come from `from_record_faces`.
        if rec.faces.len() != 1 {
            let mut faces = Vec::new();
            let mut reasons = Vec::new();
            for (i, face) in rec.faces.iter().enumerate() {
                let is_spell = face.type_line.has_type(CardType::Instant)
                    || face.type_line.has_type(CardType::Sorcery);
                let parsed = parse_face_checked(&face.reminder_stripped, &rec.name, is_spell);
                for (line, _) in parsed.lines.iter().filter(|(_, ok)| !ok) {
                    reasons.push(UnsupportedSpan {
                        face: u8::try_from(i).ok(),
                        text: Some(line.clone()),
                        reason: if parsed.lint_failures.contains(line) {
                            "renderer lint mismatch".into()
                        } else {
                            "no parser template".into()
                        },
                    });
                }
                faces.push(FaceIr {
                    abilities: parsed.abilities,
                });
            }
            if !reasons.is_empty() {
                return fail(reasons);
            }
            return match CardDef::from_record_faces(rec, &faces) {
                Ok(def) => done(
                    Provenance::Parser {
                        grammar_version: GRAMMAR_VERSION.into(),
                    },
                    def,
                ),
                Err(e) => fail(vec![UnsupportedSpan::whole_card(e.reason)]),
            };
        }
        let front = rec.front();
        let is_spell = front.type_line.has_type(CardType::Instant)
            || front.type_line.has_type(CardType::Sorcery);
        let parsed = parse_face_checked(&front.reminder_stripped, &rec.name, is_spell);
        if !parsed.complete() {
            let reasons = parsed
                .lines
                .iter()
                .filter(|(_, ok)| !ok)
                .map(|(line, _)| UnsupportedSpan {
                    face: None,
                    text: Some(line.clone()),
                    reason: if parsed.lint_failures.contains(line) {
                        "renderer lint mismatch".into()
                    } else {
                        "no parser template".into()
                    },
                })
                .collect();
            return fail(reasons);
        }
        let face = FaceIr {
            abilities: parsed.abilities,
        };
        match CardDef::from_record_ir(rec, &face) {
            Ok(def) => done(
                Provenance::Parser {
                    grammar_version: GRAMMAR_VERSION.into(),
                },
                def,
            ),
            Err(e) => fail(vec![UnsupportedSpan::whole_card(e.reason)]),
        }
    }

    pub fn get(&self, id: OracleId) -> Option<&LibraryCard> {
        self.cards.get(&id)
    }

    /// The card's coverage; cards the library doesn't know are unsupported.
    pub fn coverage(&self, id: OracleId) -> Coverage {
        self.get(id).map_or_else(
            || Coverage::Unsupported {
                reasons: vec![UnsupportedSpan::whole_card("not a deck card")],
            },
            |c| c.definition.coverage.clone(),
        )
    }

    /// Counts over the cards `filter` accepts.
    pub fn counts(&self, db: &CardDb, filter: impl Fn(&CardRecord) -> bool) -> Counts {
        let mut n = Counts::default();
        for rec in db.cards().iter().filter(|c| filter(c)) {
            let Some(c) = self.get(rec.oracle_id) else {
                continue;
            };
            if let Coverage::Verified { tests, .. } = &c.definition.coverage
                && tests.iter().any(|t| t == CONSTRUCT_VERIFIED)
            {
                n.by_constructs += 1;
            }
            match c.definition.coverage.level() {
                CoverageLevel::Verified => n.verified += 1,
                CoverageLevel::Parsed => n.parsed += 1,
                CoverageLevel::Unsupported => n.unsupported += 1,
            }
            match c.definition.provenance {
                Provenance::Override { .. } => n.from_overrides += 1,
                Provenance::Parser { .. } => n.from_parser += 1,
                _ => {}
            }
        }
        n
    }

    /// The constructs that keep parser-built parsed cards from being
    /// verified (ADR-0017), most cards unlocked first.
    pub fn uncovered_constructs(
        &self,
        db: &CardDb,
        filter: impl Fn(&CardRecord) -> bool,
    ) -> Vec<UncoveredConstruct> {
        let mut covered = BTreeSet::new();
        for c in self.cards.values() {
            if let (Coverage::Verified { tests, .. }, Some(def)) = (&c.definition.coverage, &c.def)
                && !tests.iter().any(|t| t == CONSTRUCT_VERIFIED)
            {
                covered.extend(constructs(def));
            }
        }
        let mut by: BTreeMap<String, (BTreeSet<String>, u64)> = BTreeMap::new();
        for rec in db.cards().iter().filter(|c| filter(c)) {
            let Some(c) = self.get(rec.oracle_id) else {
                continue;
            };
            let Some(def) = &c.def else { continue };
            if c.definition.coverage != Coverage::Parsed
                || !matches!(c.definition.provenance, Provenance::Parser { .. })
            {
                continue;
            }
            let missing: Vec<String> = constructs(def).difference(&covered).cloned().collect();
            let sole = u64::from(missing.len() == 1);
            for m in missing {
                let e = by.entry(m).or_default();
                e.0.insert(c.name.clone());
                e.1 += sole;
            }
        }
        let mut v: Vec<UncoveredConstruct> = by
            .into_iter()
            .map(|(construct, (cards, sole))| UncoveredConstruct {
                construct,
                cards: cards.into_iter().collect(),
                sole,
            })
            .collect();
        v.sort_by(|a, b| {
            b.sole
                .cmp(&a.sole)
                .then(b.cards.len().cmp(&a.cards.len()))
                .then(a.construct.cmp(&b.construct))
        });
        v
    }

    /// The most common unsupported reasons over the cards `filter` accepts.
    pub fn top_reasons(
        &self,
        db: &CardDb,
        filter: impl Fn(&CardRecord) -> bool,
        limit: usize,
    ) -> Vec<(String, u64)> {
        let mut by: BTreeMap<String, u64> = BTreeMap::new();
        for rec in db.cards().iter().filter(|c| filter(c)) {
            if let Some(LibraryCard {
                definition:
                    CardDefinition {
                        coverage: Coverage::Unsupported { reasons },
                        ..
                    },
                ..
            }) = self.get(rec.oracle_id)
            {
                for r in reasons {
                    *by.entry(r.reason.clone()).or_default() += 1;
                }
            }
        }
        let mut v: Vec<(String, u64)> = by.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(limit);
        v
    }

    /// A pool of every supported card (tokens added as needed), and the
    /// pool ids by oracle id.
    pub fn pool(&self) -> (CardPool, BTreeMap<OracleId, DefId>) {
        let mut pool = CardPool::new();
        let mut ids = BTreeMap::new();
        for (oid, c) in &self.cards {
            if let Some(def) = &c.def
                && let Ok(id) = pool.try_add(def.clone())
            {
                ids.insert(*oid, id);
            }
        }
        (pool, ids)
    }
}

/// The creature types in a card database: subtypes on creature and kindred
/// faces (CR 205.3m), for the parser.
pub fn set_parser_creature_types(db: &kiln_data::CardDb) {
    if kiln_cards::parse::creature_types_known() {
        return;
    }
    let mut types = std::collections::BTreeSet::new();
    for rec in db.cards() {
        for face in &rec.faces {
            let tl = &face.type_line;
            if tl.has_type(CardType::Creature) || tl.has_type(CardType::Kindred) {
                for s in &tl.subtypes {
                    types.insert(s.0.clone());
                }
            }
        }
    }
    kiln_cards::parse::set_creature_types(types);
}
