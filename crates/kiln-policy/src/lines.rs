//! Win lines (M13 13.3, ADR-0015): sets of cards that win together, which
//! the policies play toward (`lines.yaml`).
//!
//! The rules engine knows nothing of them: a line is policy knowledge, and
//! each one names a puzzle in `tests/puzzles/` that proves it wins in this
//! engine. A player's lines are read from what they may see of their own
//! cards: hand, battlefield, and their library's contents (their own
//! decklist, not its order).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use kiln_engine::{CardDef, PlayerView};
use kiln_types::CardType;
use serde::Deserialize;

/// A line: every slot filled wins (or, with an outlet, makes it unstoppable).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub name: String,
    pub slots: Vec<Slot>,
    /// Mana the player's nonland permanents must make together.
    #[serde(default)]
    pub nonland_mana: u32,
    /// The puzzle (`tests/puzzles/`) that proves it.
    pub puzzle: String,
}

/// Interchangeable cards for one part of a line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub cards: Vec<String>,
    /// Cards that do their part once, as they're cast or enter.
    #[serde(default)]
    pub one_shot: Vec<String>,
    /// The permanent this slot's card is exiled onto, not cast.
    #[serde(default)]
    pub imprint: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineFile {
    lines: Vec<Line>,
}

/// The parsed `lines.yaml` (empty if it doesn't parse: a test checks it does).
pub fn library() -> &'static [Line] {
    static LINES: OnceLock<Vec<Line>> = OnceLock::new();
    LINES.get_or_init(|| {
        yaml_serde::from_str::<LineFile>(include_str!("../lines.yaml"))
            .map(|f| f.lines)
            .unwrap_or_default()
    })
}

/// Card name → the (line, slot) pairs it fills.
fn index() -> &'static BTreeMap<String, Vec<(usize, usize)>> {
    static INDEX: OnceLock<BTreeMap<String, Vec<(usize, usize)>>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut m: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
        for (l, line) in library().iter().enumerate() {
            for (i, slot) in line.slots.iter().enumerate() {
                for c in &slot.cards {
                    m.entry(c.clone()).or_default().push((l, i));
                }
            }
        }
        m
    })
}

/// Where the player's best card for a slot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Have {
    Missing,
    Library,
    Hand,
    Battlefield,
}

/// One line as it stands for the viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineState {
    pub line: &'static Line,
    pub slots: Vec<Have>,
    /// Its nonland mana requirement is met on the battlefield.
    pub mana: bool,
}

impl LineState {
    /// The player owns a card for every slot (not in a graveyard or exile).
    pub fn live(&self) -> bool {
        !self.slots.contains(&Have::Missing)
    }

    /// Slots filled from hand or battlefield.
    pub fn assembled(&self) -> usize {
        self.slots.iter().filter(|h| **h >= Have::Hand).count()
    }

    /// Every slot but `except` is ready: on the battlefield, or in hand if
    /// that slot's cards are all one-shot (cast as part of the line); and
    /// the mana requirement is met.
    pub fn ready_but(&self, except: usize) -> bool {
        self.mana
            && self.slots.iter().enumerate().all(|(i, h)| {
                i == except
                    || *h == Have::Battlefield
                    || (*h == Have::Hand && slot_is_one_shot(&self.line.slots[i]))
            })
    }
}

fn slot_is_one_shot(s: &Slot) -> bool {
    s.cards.iter().all(|c| s.one_shot.contains(c))
}

/// The viewer's lines with a card for at least one slot, best first (most
/// slots assembled).
pub fn states(view: &PlayerView<'_>) -> Vec<LineState> {
    let me = view.me();
    let index = index();
    // Each slot's best card: one lookup per card the player can see of theirs.
    let mut have: Vec<Vec<Have>> = library()
        .iter()
        .map(|l| vec![Have::Missing; l.slots.len()])
        .collect();
    let mut note = |name: &str, h: Have| {
        if let Some(at) = index.get(name) {
            for &(l, i) in at {
                have[l][i] = have[l][i].max(h);
            }
        }
    };
    for id in view.battlefield() {
        if let (Some(o), Some(d)) = (view.object(*id), view.card(*id))
            && o.controller == me
        {
            note(&d.name, Have::Battlefield);
        }
    }
    for id in view.hand() {
        if let Some(d) = view.card(*id) {
            note(&d.name, Have::Hand);
        }
    }
    for def in view.own_library_contents() {
        note(&view.definition(def).name, Have::Library);
    }
    let nonland_mana: u32 = view
        .battlefield()
        .iter()
        .filter(|id| view.object(**id).is_some_and(|o| o.controller == me))
        .filter_map(|id| view.card(*id))
        .filter(|d| !d.is(CardType::Land))
        .map(made_by)
        .sum();
    let mut out: Vec<LineState> = library()
        .iter()
        .zip(have)
        .map(|(line, slots)| LineState {
            line,
            slots,
            mana: nonland_mana >= line.nonland_mana,
        })
        .filter(|s| s.slots.iter().any(|h| *h != Have::Missing))
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse((s.live(), s.assembled())));
    out
}

/// The most mana one activation of a permanent's mana abilities makes.
fn made_by(d: &CardDef) -> u32 {
    d.mana_abilities
        .iter()
        .flat_map(|m| m.bags.iter())
        .map(|b| b.iter().map(|n| u32::from(*n)).sum::<u32>())
        .max()
        .unwrap_or(0)
}

/// The slot of `line` that `name` fills, if any.
pub fn slot_of(line: &Line, name: &str) -> Option<usize> {
    line.slots
        .iter()
        .position(|s| s.cards.iter().any(|c| c == name))
}

/// What fetching `name` is worth to a live line it fills and the player
/// doesn't hold yet: more the closer the line is, most when it completes
/// it. 0 if it fills none.
pub fn tutor_value(states: &[LineState], name: &str) -> i64 {
    states
        .iter()
        .filter(|s| s.live())
        .filter_map(|s| {
            let i = slot_of(s.line, name)?;
            if s.slots[i] >= Have::Hand {
                return None;
            }
            let after = s.assembled() + 1;
            Some(if after == s.slots.len() {
                6000
            } else {
                2000 + 1000 * i64::try_from(after).unwrap_or(0)
            })
        })
        .max()
        .unwrap_or(0)
}

/// Whether casting `name` now would spend a one-shot piece of a live line
/// before the rest of the line is ready.
pub fn holds(states: &[LineState], name: &str) -> bool {
    states.iter().filter(|s| s.live()).any(|s| {
        slot_of(s.line, name).is_some_and(|i| {
            let slot = &s.line.slots[i];
            (slot.one_shot.iter().any(|c| c == name) && !s.ready_but(i)) || slot.imprint.is_some()
        })
    })
}

/// Whether `name` is a permanent piece of a live line (worth deploying early).
pub fn deploys(states: &[LineState], name: &str) -> bool {
    states.iter().filter(|s| s.live()).any(|s| {
        slot_of(s.line, name).is_some_and(|i| {
            let slot = &s.line.slots[i];
            !slot.one_shot.iter().any(|c| c == name) && slot.imprint.is_none()
        })
    })
}

/// Whether `name` is a piece of any line: an opponent's copy on the
/// battlefield is what leads them to a win, the target removal should hit
/// first (Kaylani, "cEDH Handbook: Threat Assessment"; Q46). Public: it
/// reads only the permanent's name.
pub fn is_piece(name: &str) -> bool {
    library().iter().any(|l| slot_of(l, name).is_some())
}

/// Whether `name` goes onto `source` (Dramatic Reversal on Isochron Scepter).
pub fn imprints_on(states: &[LineState], name: &str, source: &str) -> bool {
    states.iter().any(|s| {
        slot_of(s.line, name).is_some_and(|i| s.line.slots[i].imprint.as_deref() == Some(source))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_parses_and_every_card_is_named_once_per_line() {
        let lines = library();
        assert!(lines.len() >= 6, "{} lines", lines.len());
        for l in lines {
            assert!(l.slots.len() >= 2, "{}", l.name);
            assert!(l.puzzle.ends_with(".yaml"), "{}", l.name);
            let mut all: Vec<&String> = l.slots.iter().flat_map(|s| &s.cards).collect();
            let n = all.len();
            all.sort();
            all.dedup();
            assert_eq!(all.len(), n, "{}: a card in two slots", l.name);
            for s in &l.slots {
                assert!(
                    s.one_shot.iter().all(|c| s.cards.contains(c)),
                    "{}: one_shot names a card not in the slot",
                    l.name
                );
            }
        }
    }
}
