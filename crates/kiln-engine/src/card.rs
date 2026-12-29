//! Card definitions: characteristics plus card IR v1 abilities (M3 plan, B-D1).
//!
//! The engine never looks at card names; behaviour comes only from the
//! abilities in [`CardDef::abilities`], which are `kiln_cards::ir` values
//! produced by any front-end. A definition is built only if the engine can
//! execute every ability on it ([`crate::support`], B-D2); anything else is
//! a loud [`Unsupported`] error, never a blank card.

use std::collections::BTreeMap;
use std::fmt;

use kiln_cards::ir::{
    self, Ability, ActivatedAbility, CostPart, FaceIr, ManaSpec, Quantity, SpellAbility,
    TargetKind, TargetSpec,
};
use kiln_data::CardRecord;
use kiln_types::{
    CardType, Color, Colors, ManaCost, ManaSymbol, OracleId, PrintedStat, Supertype, TypeLine,
};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

/// Index of a definition in a [`CardPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DefId(pub u32);

/// The six types of mana (CR 106.1a/106.1b): five colors plus colorless.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ManaType {
    White,
    Blue,
    Black,
    Red,
    Green,
    Colorless,
}

impl ManaType {
    pub const ALL: [ManaType; 6] = [
        ManaType::White,
        ManaType::Blue,
        ManaType::Black,
        ManaType::Red,
        ManaType::Green,
        ManaType::Colorless,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn of_color(c: Color) -> Self {
        match c {
            Color::White => ManaType::White,
            Color::Blue => ManaType::Blue,
            Color::Black => ManaType::Black,
            Color::Red => ManaType::Red,
            Color::Green => ManaType::Green,
        }
    }

    pub fn symbol(self) -> &'static str {
        ["{W}", "{U}", "{B}", "{R}", "{G}", "{C}"][self.index()]
    }

    /// This type as a one-bit [`ManaUnit`] mask.
    pub fn bit(self) -> ManaUnit {
        1 << self.index()
    }
}

impl fmt::Display for ManaType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.symbol())
    }
}

/// One unit of mana an ability produces, as a mask of the [`ManaType`]s the
/// player may choose for it (bit = `ManaType::index`).
pub type ManaUnit = u8;

/// Any of the five colors (CR 105.1).
pub const ANY_COLOR: ManaUnit = 0b1_1111;

/// The basic land types landwalk names (CR 702.14c), in WUBRG order.
pub const LANDWALK_TYPES: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];

/// Keyword abilities the engine implements, as a bitset derived from the IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Keywords(u64);

impl Keywords {
    /// CR 702.2
    pub const DEATHTOUCH: Keywords = Keywords(1 << 0);
    /// CR 702.3
    pub const DEFENDER: Keywords = Keywords(1 << 1);
    /// CR 702.4
    pub const DOUBLE_STRIKE: Keywords = Keywords(1 << 2);
    /// CR 702.7
    pub const FIRST_STRIKE: Keywords = Keywords(1 << 3);
    /// CR 702.9
    pub const FLYING: Keywords = Keywords(1 << 4);
    /// CR 702.10
    pub const HASTE: Keywords = Keywords(1 << 5);
    /// CR 702.15
    pub const LIFELINK: Keywords = Keywords(1 << 6);
    /// CR 702.17
    pub const REACH: Keywords = Keywords(1 << 7);
    /// CR 702.19
    pub const TRAMPLE: Keywords = Keywords(1 << 8);
    /// CR 702.20
    pub const VIGILANCE: Keywords = Keywords(1 << 9);
    /// CR 702.111
    pub const MENACE: Keywords = Keywords(1 << 10);
    /// CR 702.8
    pub const FLASH: Keywords = Keywords(1 << 11);
    /// CR 702.11
    pub const HEXPROOF: Keywords = Keywords(1 << 12);
    /// CR 702.18
    pub const SHROUD: Keywords = Keywords(1 << 13);
    /// CR 702.12
    pub const INDESTRUCTIBLE: Keywords = Keywords(1 << 14);
    /// CR 702.11d: hexproof from each color (WUBRG order).
    pub const HEXPROOF_FROM: [Keywords; 5] = [
        Keywords(1 << 15),
        Keywords(1 << 16),
        Keywords(1 << 17),
        Keywords(1 << 18),
        Keywords(1 << 19),
    ];
    /// CR 509.1b: "can't be blocked" (an evasion restriction, not a keyword).
    pub const CANT_BE_BLOCKED: Keywords = Keywords(1 << 20);
    /// CR 702.36
    pub const FEAR: Keywords = Keywords(1 << 21);
    /// CR 702.13
    pub const INTIMIDATE: Keywords = Keywords(1 << 22);
    /// CR 702.28
    pub const SHADOW: Keywords = Keywords(1 << 23);
    /// CR 702.31
    pub const HORSEMANSHIP: Keywords = Keywords(1 << 24);
    /// CR 702.118
    pub const SKULK: Keywords = Keywords(1 << 25);
    /// CR 509.1a: "can't block".
    pub const CANT_BLOCK: Keywords = Keywords(1 << 26);
    /// CR 508.1a: "can't attack".
    pub const CANT_ATTACK: Keywords = Keywords(1 << 27);
    /// CR 509.1a: "can block only creatures with flying".
    pub const CAN_BLOCK_ONLY_FLYING: Keywords = Keywords(1 << 28);
    /// CR 509.1a: "can block an additional creature each combat".
    pub const CAN_BLOCK_ADDITIONAL: Keywords = Keywords(1 << 36);
    /// CR 509.1a: "can block any number of creatures".
    pub const CAN_BLOCK_ANY_NUMBER: Keywords = Keywords(1 << 37);
    /// CR 508.1d: "attacks each combat if able" (granted).
    pub const ATTACKS_EACH_COMBAT: Keywords = Keywords(1 << 38);
    /// CR 702.90
    pub const INFECT: Keywords = Keywords(1 << 34);
    /// CR 702.80
    pub const WITHER: Keywords = Keywords(1 << 35);
    /// CR 702.14c: landwalk for each basic land type, in [`LANDWALK_TYPES`] order.
    pub const LANDWALK: [Keywords; 5] = [
        Keywords(1 << 29),
        Keywords(1 << 30),
        Keywords(1 << 31),
        Keywords(1 << 32),
        Keywords(1 << 33),
    ];

    const NAMES: [(&'static str, Keywords); 34] = [
        ("infect", Self::INFECT),
        ("wither", Self::WITHER),
        ("deathtouch", Self::DEATHTOUCH),
        ("defender", Self::DEFENDER),
        ("double strike", Self::DOUBLE_STRIKE),
        ("first strike", Self::FIRST_STRIKE),
        ("flying", Self::FLYING),
        ("haste", Self::HASTE),
        ("lifelink", Self::LIFELINK),
        ("reach", Self::REACH),
        ("trample", Self::TRAMPLE),
        ("vigilance", Self::VIGILANCE),
        ("menace", Self::MENACE),
        ("flash", Self::FLASH),
        ("hexproof", Self::HEXPROOF),
        ("shroud", Self::SHROUD),
        ("indestructible", Self::INDESTRUCTIBLE),
        ("can't be blocked", Self::CANT_BE_BLOCKED),
        ("fear", Self::FEAR),
        ("intimidate", Self::INTIMIDATE),
        ("shadow", Self::SHADOW),
        ("horsemanship", Self::HORSEMANSHIP),
        ("skulk", Self::SKULK),
        ("can't block", Self::CANT_BLOCK),
        ("can't attack", Self::CANT_ATTACK),
        (
            "can block only creatures with flying",
            Self::CAN_BLOCK_ONLY_FLYING,
        ),
        (
            "can block an additional creature each combat",
            Self::CAN_BLOCK_ADDITIONAL,
        ),
        (
            "can block any number of creatures",
            Self::CAN_BLOCK_ANY_NUMBER,
        ),
        ("attacks each combat if able", Self::ATTACKS_EACH_COMBAT),
        ("plainswalk", Self::LANDWALK[0]),
        ("islandwalk", Self::LANDWALK[1]),
        ("swampwalk", Self::LANDWALK[2]),
        ("mountainwalk", Self::LANDWALK[3]),
        ("forestwalk", Self::LANDWALK[4]),
    ];

    pub fn has(self, k: Keywords) -> bool {
        self.0 & k.0 == k.0
    }

    pub fn with(self, k: Keywords) -> Keywords {
        Keywords(self.0 | k.0)
    }

    pub fn without(self, k: Keywords) -> Keywords {
        Keywords(self.0 & !k.0)
    }

    pub fn from_name(name: &str) -> Option<Keywords> {
        Self::NAMES
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, k)| *k)
    }

    pub fn names(self) -> impl Iterator<Item = &'static str> {
        Self::NAMES
            .iter()
            .filter(move |(_, k)| self.has(*k))
            .map(|(n, _)| *n)
    }

    /// The bit for an IR keyword, if it's one the bitset tracks.
    pub fn of_ir(k: &ir::Keyword) -> Option<Keywords> {
        use ir::Keyword as K;
        Some(match k {
            K::Deathtouch => Self::DEATHTOUCH,
            K::Defender => Self::DEFENDER,
            K::DoubleStrike => Self::DOUBLE_STRIKE,
            K::FirstStrike => Self::FIRST_STRIKE,
            K::Flying => Self::FLYING,
            K::Haste => Self::HASTE,
            K::Lifelink => Self::LIFELINK,
            K::Reach => Self::REACH,
            K::Trample => Self::TRAMPLE,
            K::Vigilance => Self::VIGILANCE,
            K::Menace => Self::MENACE,
            K::Flash => Self::FLASH,
            K::Hexproof => Self::HEXPROOF,
            K::Shroud => Self::SHROUD,
            K::Indestructible => Self::INDESTRUCTIBLE,
            K::CantBeBlocked => Self::CANT_BE_BLOCKED,
            K::Fear => Self::FEAR,
            K::Infect => Self::INFECT,
            K::Wither => Self::WITHER,
            K::Intimidate => Self::INTIMIDATE,
            K::Shadow => Self::SHADOW,
            K::Horsemanship => Self::HORSEMANSHIP,
            K::Skulk => Self::SKULK,
            K::CantBlock => Self::CANT_BLOCK,
            K::CantAttack => Self::CANT_ATTACK,
            K::CanBlockOnlyFlying => Self::CAN_BLOCK_ONLY_FLYING,
            K::CanBlockAdditional => Self::CAN_BLOCK_ADDITIONAL,
            K::CanBlockAnyNumber => Self::CAN_BLOCK_ANY_NUMBER,
            K::AttacksEachCombat => Self::ATTACKS_EACH_COMBAT,
            K::Landwalk(t) => {
                let i = LANDWALK_TYPES
                    .iter()
                    .position(|x| x.eq_ignore_ascii_case(t))?;
                Self::LANDWALK[i]
            }
            K::HexproofFrom(colors) => Color::ALL
                .iter()
                .enumerate()
                .filter(|(_, c)| colors.contains(**c))
                .fold(Keywords::default(), |k, (i, _)| {
                    k.with(Self::HEXPROOF_FROM[i])
                }),
            _ => return None,
        })
    }

    /// The IR keyword for a single bit.
    pub fn to_ir(self) -> Option<ir::Keyword> {
        use ir::Keyword as K;
        let all = [
            (Self::DEATHTOUCH, K::Deathtouch),
            (Self::DEFENDER, K::Defender),
            (Self::DOUBLE_STRIKE, K::DoubleStrike),
            (Self::FIRST_STRIKE, K::FirstStrike),
            (Self::FLYING, K::Flying),
            (Self::HASTE, K::Haste),
            (Self::LIFELINK, K::Lifelink),
            (Self::REACH, K::Reach),
            (Self::TRAMPLE, K::Trample),
            (Self::VIGILANCE, K::Vigilance),
            (Self::MENACE, K::Menace),
            (Self::FLASH, K::Flash),
            (Self::HEXPROOF, K::Hexproof),
            (Self::SHROUD, K::Shroud),
            (Self::INDESTRUCTIBLE, K::Indestructible),
            (Self::CANT_BE_BLOCKED, K::CantBeBlocked),
            (Self::FEAR, K::Fear),
            (Self::INFECT, K::Infect),
            (Self::WITHER, K::Wither),
            (Self::INTIMIDATE, K::Intimidate),
            (Self::SHADOW, K::Shadow),
            (Self::HORSEMANSHIP, K::Horsemanship),
            (Self::SKULK, K::Skulk),
            (Self::CANT_BLOCK, K::CantBlock),
            (Self::CANT_ATTACK, K::CantAttack),
            (Self::CAN_BLOCK_ONLY_FLYING, K::CanBlockOnlyFlying),
            (Self::CAN_BLOCK_ADDITIONAL, K::CanBlockAdditional),
            (Self::CAN_BLOCK_ANY_NUMBER, K::CanBlockAnyNumber),
            (Self::ATTACKS_EACH_COMBAT, K::AttacksEachCombat),
        ];
        if let Some(i) = Self::LANDWALK.iter().position(|b| *b == self) {
            return Some(K::Landwalk(LANDWALK_TYPES[i].into()));
        }
        all.into_iter().find(|(b, _)| *b == self).map(|(_, k)| k)
    }
}

/// Mana by [`ManaType`] index (W U B R G C).
pub type ManaBag = [u8; 6];

/// A mana ability (CR 605.1a) of a definition, with its output precomputed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManaAbility {
    /// Index into [`CardDef::abilities`].
    pub ability: u8,
    /// Every distinct outcome of one activation, in WUBRG order.
    pub bags: SmallVec<[ManaBag; 1]>,
    /// The cost is {T} (and perhaps life, [`ManaAbility::life`]) and the
    /// effect needs no choices besides the mana, so automatic payment plans
    /// and payability checks may use it (B-D8).
    pub tap_only: bool,
    /// Life paid as part of the cost (Mana Confluence: "{T}, Pay 1 life");
    /// plans pay it, and use the source only while the player can (CR 119.4).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub life: u32,
    /// Like `tap_only`, but its mana may be spent only on some spells (CR
    /// 106.6): plans use it for a spell its restriction allows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restricted: bool,
    /// Damage or life loss it deals its controller as it resolves (painlands,
    /// City of Brass): not a cost, but it comes out of the life that costs
    /// like `life` need.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pain: u32,
    /// The output depends on the game (the commander's color identity), so
    /// `bags` is a placeholder and the game computes it when asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dynamic: bool,
}

impl ManaAbility {
    /// The single mana type this ability makes, if it always makes exactly
    /// one mana of one type.
    pub fn single_type(&self) -> Option<ManaType> {
        match self.bags.as_slice() {
            [bag] if bag.iter().sum::<u8>() == 1 => {
                ManaType::ALL.into_iter().find(|t| bag[t.index()] == 1)
            }
            _ => None,
        }
    }

    /// Whether every outcome is exactly one mana.
    pub fn single_unit(&self) -> bool {
        self.bags.iter().all(|b| b.iter().sum::<u8>() == 1)
    }
}

/// Distinct outcome bags of mana alternatives, in WUBRG order.
pub(crate) fn expand_bags(alternatives: &ManaAlternatives) -> SmallVec<[ManaBag; 1]> {
    let mut out: Vec<ManaBag> = Vec::new();
    for alt in alternatives {
        let mut bags: Vec<ManaBag> = vec![[0; 6]];
        for unit in alt {
            let mut next = Vec::new();
            for bag in &bags {
                for t in ManaType::ALL {
                    if unit & t.bit() != 0 {
                        let mut b = *bag;
                        b[t.index()] += 1;
                        next.push(b);
                    }
                }
            }
            next.sort_unstable();
            next.dedup();
            bags = next;
        }
        out.extend(bags);
    }
    // Descending, so single-color outcomes come out in WUBRG order.
    out.sort_unstable_by(|a, b| b.cmp(a));
    out.dedup();
    out.into_iter().collect()
}

/// Printed characteristics (CR 109.3) other than abilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Characteristics {
    pub name: String,
    pub oracle_id: Option<OracleId>,
    /// `None` = no mana cost (CR 202.1b): can't be cast normally (lands aren't cast).
    pub mana_cost: Option<ManaCost>,
    pub type_line: TypeLine,
    pub colors: Colors,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// CR 903.4: from the card data. Made-up cards leave it empty and get
    /// their colors and their cost's colors.
    #[serde(default)]
    pub color_identity: Colors,
    /// A planeswalker's printed loyalty (CR 209.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loyalty: Option<i32>,
    /// A battle's printed defense (CR 310.4a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defense: Option<i32>,
}

/// A card definition: characteristics plus IR abilities, with derived indexes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardDef {
    pub name: String,
    pub oracle_id: Option<OracleId>,
    /// `None` = no mana cost (CR 202.1b): can't be cast normally (lands aren't cast).
    pub mana_cost: Option<ManaCost>,
    pub type_line: TypeLine,
    pub colors: Colors,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// CR 903.4: the card's color identity (Commander).
    #[serde(default)]
    pub color_identity: Colors,
    /// A planeswalker's printed loyalty (CR 209.1, 306.5b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loyalty: Option<i32>,
    /// A battle's printed defense (CR 310.4a-b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defense: Option<i32>,
    /// Abilities in printed order, then intrinsic ones (CR 305.6).
    pub abilities: Vec<Ability>,
    /// Derived: the keyword bitset, for fast combat checks.
    pub keywords: Keywords,
    /// Derived: the mana abilities (CR 605.1a), in ability order.
    pub mana_abilities: SmallVec<[ManaAbility; 2]>,
    /// Derived: for a modal spell, a bitmask per mode of the target slots it
    /// refers to (CR 601.2c: only the chosen modes' targets are required).
    pub mode_slots: SmallVec<[u32; 4]>,
    /// Derived: the same per modal triggered ability, by ability index (CR 700.2b).
    pub trigger_mode_slots: SmallVec<[(u8, SmallVec<[u32; 4]>); 1]>,
    /// A token's definition (CR 111): never in a deck, never a nameable card (CR 201.4).
    pub token: bool,
    /// The front face of a nonmodal (transforming) double-faced card: its
    /// back face is never cast or played (CR 712.2, 712.11).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nonmodal: bool,
    /// An adventurer card's normal characteristics (CR 715): its `back` is
    /// the Adventure, cast from the hand and exiled as it resolves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adventure: bool,
    /// A preparation card (CR 722): the back face is its prepare spell,
    /// never cast from the card itself (CR 722.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prepare: bool,
    /// An emblem's definition (CR 114): no characteristics but its ability,
    /// neither a card nor a permanent (CR 114.3, 114.5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub emblem: bool,
    /// Abilities from this index on aren't printed: they're the abilities
    /// its copy effects grant (CR 707.9a), stored here so they can be
    /// referenced. `None`: all abilities are printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_from: Option<u16>,
    /// An Aura's enchant ability as a target slot: Aura spells target what
    /// they'll enchant (CR 303.4a, 702.5a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enchant: Option<ir::TargetSpec>,
    /// A modal double-faced card's back face (CR 712.2), set by the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<DefId>,
    /// On a back face: the front face, what the card is outside the stack
    /// and battlefield (CR 712.8a, 712.14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub front: Option<DefId>,
    /// A card with bestow: its definition as a bestowed Aura (CR 702.103b),
    /// set by the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bestowed: Option<DefId>,
    /// On a bestowed definition: the card it is (CR 702.103e-f).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bestow_of: Option<DefId>,
    /// The card's full name when it has two faces ("A // B"); the pool
    /// finds the front face by it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_name: Option<String>,
    /// Before pooling: the back face's definition.
    #[serde(skip)]
    pub back_face: Option<Box<CardDef>>,
    /// On a back face: the front face's disturb cost, paid for the spell
    /// cast transformed (CR 702.146a), set by the pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disturb: Option<Vec<CostPart>>,
    /// A split card's two halves, set by the pool on the whole card
    /// (CR 709). Each half's `front` is the whole card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<[DefId; 2]>,
    /// Before pooling: a split card's halves.
    #[serde(skip)]
    pub split_faces: Vec<CardDef>,
    /// A fuse card's fused spell (CR 702.102), set by the pool on the whole
    /// card; its `front` is the whole card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fused: Option<DefId>,
    /// Before pooling: the fused spell's definition.
    #[serde(skip)]
    pub fused_face: Option<Box<CardDef>>,
    /// An aftermath half (CR 702.127a): cast only from its owner's
    /// graveyard, then exiled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aftermath: bool,
}

/// Bitmask of the target slots an effect refers to.
/// [`ir::Effect::Modal`] with `repeat`: every multiset of `max` modes as one
/// mode, its instances' target slots copied and renumbered (CR 700.2d).
fn expand_repeated_modes(s: &mut ir::SpellAbility) {
    let ir::Effect::Modal {
        min,
        max,
        modes,
        repeat: true,
        ..
    } = &s.effect
    else {
        return;
    };
    if min != max || modes.is_empty() {
        return;
    }
    let (k, n) = (*max as usize, modes.len());
    // Multisets of size k from 0..n, in nondecreasing order.
    let mut combos: Vec<Vec<usize>> = Vec::new();
    let mut cur = vec![0usize; k];
    loop {
        combos.push(cur.clone());
        let Some(i) = (0..k).rev().find(|&i| cur[i] + 1 < n) else {
            break;
        };
        cur[i] += 1;
        let v = cur[i];
        for x in &mut cur[i + 1..] {
            *x = v;
        }
    }
    let mut targets: Vec<ir::TargetSpec> = Vec::new();
    let mut out = Vec::new();
    for combo in combos {
        let mut seq = Vec::new();
        for &m in &combo {
            let mask = target_slots(&modes[m]);
            let mut map: Vec<(u64, u64)> = Vec::new();
            for slot in 0..32u64 {
                if mask & (1 << slot) != 0
                    && let Some(spec) = s.targets.get(slot as usize)
                {
                    map.push((slot, targets.len() as u64));
                    targets.push(spec.clone());
                }
            }
            seq.push(remap_targets(&modes[m], &map));
        }
        out.push(if seq.len() == 1 {
            seq.remove(0)
        } else {
            ir::Effect::Seq(seq)
        });
    }
    s.targets = targets;
    s.effect = ir::Effect::Modal {
        min: 1,
        max: 1,
        modes: out,
        max_if: None,
        mode_costs: Vec::new(),
        repeat: false,
    };
}

/// `e` with each `{"target": n}` reference renumbered per `map`.
fn remap_targets(e: &ir::Effect, map: &[(u64, u64)]) -> ir::Effect {
    fn walk(v: &mut serde_json::Value, map: &[(u64, u64)]) {
        match v {
            serde_json::Value::Object(m) => {
                if m.len() == 1
                    && let Some(n) = m.get("target").and_then(serde_json::Value::as_u64)
                    && let Some((_, to)) = map.iter().find(|(from, _)| *from == n)
                {
                    m.insert("target".into(), serde_json::Value::from(*to));
                    return;
                }
                for x in m.values_mut() {
                    walk(x, map);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    walk(x, map);
                }
            }
            _ => {}
        }
    }
    let Ok(mut v) = serde_json::to_value(e) else {
        return e.clone();
    };
    walk(&mut v, map);
    serde_json::from_value(v).unwrap_or_else(|_| e.clone())
}

pub(crate) fn target_slots(e: &ir::Effect) -> u32 {
    fn walk(v: &serde_json::Value, mask: &mut u32) {
        match v {
            serde_json::Value::Object(m) => {
                if m.len() == 1
                    && let Some(n) = m.get("target").and_then(serde_json::Value::as_u64)
                    && n < 32
                {
                    *mask |= 1 << n;
                }
                for x in m.values() {
                    walk(x, mask);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    walk(x, mask);
                }
            }
            _ => {}
        }
    }
    let mut mask = 0;
    if let Ok(v) = serde_json::to_value(e) {
        walk(&v, &mut mask);
    }
    mask
}

impl CardDef {
    /// Builds a definition and checks that the engine supports all of it (B-D2).
    pub fn new(
        mut ch: Characteristics,
        mut abilities: Vec<Ability>,
    ) -> Result<CardDef, Unsupported> {
        // CR 702.114a: devoid makes the object colorless everywhere.
        if abilities.contains(&Ability::Keyword(ir::Keyword::Devoid)) {
            ch.colors = Colors::COLORLESS;
        }
        let unsupported = |reason: String| Unsupported {
            name: ch.name.clone(),
            reason,
        };
        // CR 702.165a: backup N, granting the printed abilities below it
        // (CR 702.165c: only printed ones, so read before any expansion).
        let backups: Vec<Ability> = abilities
            .iter()
            .enumerate()
            .filter_map(|(i, a)| match a {
                Ability::Keyword(ir::Keyword::Backup(n)) => Some(backup(*n, &abilities[i + 1..])),
                _ => None,
            })
            .collect();
        abilities.extend(backups);
        // CR 702.44a: sunburst, +1/+1 counters if it enters as a creature
        // (ignoring type-changing effects, so by its printed types) and charge
        // counters otherwise, one for each color of mana spent to cast it.
        if abilities.contains(&Ability::Keyword(ir::Keyword::Sunburst)) {
            abilities.push(Ability::Replacement(ir::ReplacementAbility {
                event: ir::ReplaceEvent::WouldEnter(this_filter()),
                instead: ir::Effect::EntersWithCounters {
                    counter: if ch.type_line.has_type(CardType::Creature) {
                        ir::CounterKind::PlusOne
                    } else {
                        ir::CounterKind::Charge
                    },
                    amount: Quantity::Expr(ir::QuantityExpr::ColorsSpentToCast(
                        ir::ObjectRef::This,
                    )),
                },
                condition: None,
            }));
        }
        // CR 305.6: lands with basic land types have the matching mana abilities.
        if ch.type_line.has_type(CardType::Land) {
            for (_, color) in ch.type_line.basic_land_types() {
                abilities.push(tap_for(ManaType::of_color(color)));
            }
        }
        // CR 702.161a: living metal is "during your turn, this permanent is
        // an artifact creature in addition to its other types".
        if abilities.contains(&Ability::Keyword(ir::Keyword::LivingMetal)) {
            abilities.push(Ability::Static(ir::StaticAbility {
                effect: ir::StaticEffect::AddTypes {
                    affected: ir::ObjectFilter {
                        this: true,
                        ..ir::ObjectFilter::default()
                    },
                    types: vec!["artifact".into(), "creature".into()],
                    subtypes: Vec::new(),
                    outside: false,
                },
                condition: Some(ir::Condition::YourTurn),
            }));
        }
        // CR 702.40a: storm is a triggered ability that functions on the stack.
        if abilities.contains(&Ability::Keyword(ir::Keyword::Storm)) {
            abilities.push(storm());
        }
        // CR 702.153a: casualty's "when you cast this spell, if a casualty
        // cost was paid for it, copy it".
        // CR 702.78a: conspire's "when you conspire, copy it" is the same.
        if abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Keyword(ir::Keyword::Casualty(_) | ir::Keyword::Conspire)
            )
        }) {
            abilities.push(casualty_copy());
        }
        // CR 702.56a: replicate's copy trigger.
        if abilities
            .iter()
            .any(|a| matches!(a, Ability::Keyword(ir::Keyword::Replicate(_))))
        {
            abilities.push(replicate_copy());
        }
        // CR 702.24a: cumulative upkeep is a triggered ability.
        let upkeeps: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::CumulativeUpkeep(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        for cost in upkeeps {
            abilities.push(cumulative_upkeep(&cost).map_err(unsupported)?);
        }
        // CR 310.11b: "When the last defense counter is removed from this
        // permanent, exile it, then you may cast it transformed without
        // paying its mana cost."
        if ch.type_line.card_types.contains(&CardType::Battle)
            && ch.type_line.subtypes.iter().any(|s| s.0 == "Siege")
        {
            abilities.push(siege());
        }
        // CR 702.63a: vanishing's replacement and two triggered abilities.
        let vanishings: Vec<Option<u32>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Vanishing(n)) => Some(*n),
                _ => None,
            })
            .collect();
        for n in vanishings {
            abilities.extend(vanishing(n));
        }
        // CR 702.32a: fading's replacement and upkeep trigger.
        let fadings: Vec<u32> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Fading(n)) => Some(*n),
                _ => None,
            })
            .collect();
        for n in fadings {
            abilities.extend(fading(n));
        }
        let grafts: Vec<u32> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Graft(n)) => Some(*n),
                _ => None,
            })
            .collect();
        for n in grafts {
            abilities.extend(graft(n));
        }
        // CR 702.45a: bushido N; CR 702.68a: frenzy N; CR 702.25a: flanking.
        let extra: Vec<Ability> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Bushido(n)) => Some(bushido(*n)),
                Ability::Keyword(ir::Keyword::Frenzy(n)) => Some(frenzy(*n)),
                Ability::Keyword(ir::Keyword::Dethrone) => Some(dethrone()),
                Ability::Keyword(ir::Keyword::Increment) => Some(increment()),
                Ability::Keyword(ir::Keyword::Provoke) => provoke(),
                Ability::Keyword(ir::Keyword::Rampage(n)) => Some(rampage(*n)),
                Ability::Keyword(ir::Keyword::Myriad) => Some(myriad()),
                Ability::Keyword(ir::Keyword::Ingest) => Some(ingest()),
                Ability::Keyword(ir::Keyword::Dredge(n)) => Some(dredge(*n)),
                Ability::Keyword(ir::Keyword::ForMirrodin) => Some(for_mirrodin()),
                Ability::Keyword(ir::Keyword::Reinforce { n, cost }) => {
                    Some(reinforce(*n, cost.clone()))
                }
                Ability::Keyword(ir::Keyword::Flanking) => Some(flanking()),
                _ => None,
            })
            .collect();
        abilities.extend(extra);
        // CR 702.85a, 702.85c: each instance of cascade triggers separately.
        let cascades = abilities
            .iter()
            .filter(|a| **a == Ability::Keyword(ir::Keyword::Cascade))
            .count();
        for _ in 0..cascades {
            abilities.push(cascade());
        }
        // CR 702.93a, 702.79a: undying and persist.
        for (k, counter) in [
            (ir::Keyword::Undying, ir::CounterKind::PlusOne),
            (ir::Keyword::Persist, ir::CounterKind::MinusOne),
        ] {
            let n = abilities
                .iter()
                .filter(|a| **a == Ability::Keyword(k.clone()))
                .count();
            for _ in 0..n {
                abilities.push(return_with_counter(counter));
            }
        }
        // CR 702.83a, 702.83b: each instance of exalted triggers separately.
        let exalted = abilities
            .iter()
            .filter(|a| **a == Ability::Keyword(ir::Keyword::Exalted))
            .count();
        for _ in 0..exalted {
            abilities.push(exalted_trigger());
        }
        // CR 702.86a, 702.86b: each instance of annihilator triggers separately.
        let annihilators: Vec<u32> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Annihilator(n)) => Some(*n),
                _ => None,
            })
            .collect();
        for n in annihilators {
            abilities.push(annihilator_trigger(n));
        }
        // CR 702.136a riot, CR 702.98a unleash: an "as this enters" choice
        // (CR 614.12), the counter it may bring, and haste / "can't block".
        if abilities.contains(&Ability::Keyword(ir::Keyword::Riot)) {
            abilities.extend(enters_with_counter_choice(
                "riot",
                ["+1/+1 counter", "haste"],
                {
                    Ability::Static(ir::StaticAbility {
                        effect: ir::StaticEffect::Grant {
                            affected: this_filter(),
                            keyword: ir::Keyword::Haste,
                        },
                        condition: Some(ir::Condition::ChoiceIn {
                            store: "riot".into(),
                            indices: vec![1],
                        }),
                    })
                },
            ));
        }
        if abilities.contains(&Ability::Keyword(ir::Keyword::Unleash)) {
            abilities.extend(enters_with_counter_choice(
                "unleash",
                ["+1/+1 counter", "no counter"],
                Ability::Static(ir::StaticAbility {
                    effect: ir::StaticEffect::Grant {
                        affected: this_filter(),
                        keyword: ir::Keyword::CantBlock,
                    },
                    condition: Some(ir::Condition::AtLeast(
                        Quantity::Expr(ir::QuantityExpr::CountersOn {
                            what: ir::ObjectRef::This,
                            counter: ir::CounterKind::PlusOne,
                        }),
                        Quantity::Fixed(1),
                    )),
                }),
            ));
        }
        // CR 702.43a: modular's replacement and its dies trigger.
        let modulars: Vec<u32> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Modular(n)) => Some(*n),
                _ => None,
            })
            .collect();
        for n in modulars {
            abilities.extend(modular(n));
        }
        // CR 702.84a, 702.135a, 702.123a, 702.92a.
        let expansions: Vec<Ability> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Unearth(cost)) => Some(unearth(cost.clone())),
                Ability::Keyword(ir::Keyword::Encore(cost)) => Some(encore(cost.clone())),
                Ability::Keyword(ir::Keyword::Embalm(cost)) => Some(embalm(cost.clone(), false)),
                Ability::Keyword(ir::Keyword::Transfigure(cost)) => Some(transfigure(cost.clone())),
                Ability::Keyword(ir::Keyword::Eternalize(cost)) => Some(embalm(cost.clone(), true)),
                Ability::Keyword(ir::Keyword::Afterlife(n)) => Some(afterlife(*n)),
                Ability::Keyword(ir::Keyword::Mobilize(n)) => Some(mobilize(*n)),
                Ability::Keyword(ir::Keyword::Afflict(n)) => Some(afflict(*n)),
                Ability::Keyword(ir::Keyword::Training) => Some(training()),
                Ability::Keyword(ir::Keyword::Exploit) => Some(exploit()),
                Ability::Keyword(ir::Keyword::Melee) => Some(melee()),
                Ability::Keyword(ir::Keyword::Enlist) => Some(enlist()),
                Ability::Keyword(ir::Keyword::Renown(n)) => Some(renown(*n)),
                Ability::Keyword(ir::Keyword::Evolve) => Some(evolve()),
                Ability::Keyword(ir::Keyword::Mentor) => Some(mentor()),
                Ability::Keyword(ir::Keyword::Fabricate(n)) => Some(fabricate(*n)),
                Ability::Keyword(ir::Keyword::LivingWeapon) => Some(living_weapon()),
                Ability::Keyword(ir::Keyword::JobSelect) => Some(job_select()),
                Ability::Keyword(ir::Keyword::BattleCry) => Some(battle_cry()),
                Ability::Keyword(ir::Keyword::Bloodthirst(n)) => Some(bloodthirst(*n)),
                Ability::Keyword(ir::Keyword::Extort) => Some(extort()),
                Ability::Keyword(ir::Keyword::PartnerWith(name)) => Some(partner_with(name)),
                Ability::Keyword(ir::Keyword::Morph(c) | ir::Keyword::Disguise(c)) => {
                    Some(turn_face_up(c.clone(), false))
                }
                Ability::Keyword(ir::Keyword::Megamorph(c)) => Some(turn_face_up(c.clone(), true)),
                Ability::Keyword(ir::Keyword::Echo(cost)) => Some(echo(cost.clone())),
                Ability::Keyword(ir::Keyword::Soulshift(n)) => Some(soulshift(*n)),
                Ability::Keyword(ir::Keyword::Offspring(_)) => Some(offspring()),
                Ability::Keyword(ir::Keyword::Squad(_)) => Some(squad()),
                Ability::Keyword(ir::Keyword::Foretell(_)) => Some(foretell()),
                Ability::Keyword(ir::Keyword::Plot(c)) => Some(plot(c.clone())),
                Ability::Keyword(ir::Keyword::Ninjutsu(cost)) => Some(ninjutsu(cost.clone())),
                Ability::Keyword(ir::Keyword::Outlast(cost)) => Some(outlast(cost.clone())),
                Ability::Keyword(ir::Keyword::Suspend { time, cost }) => {
                    // CR 116.2f: when its owner could begin to cast it.
                    let any_time = ch.type_line.has_type(CardType::Instant)
                        || abilities.contains(&Ability::Keyword(ir::Keyword::Flash));
                    Some(suspend(*time, cost.clone(), any_time))
                }
                _ => None,
            })
            .collect();
        abilities.extend(expansions);
        // CR 702.108a: prowess is a triggered ability.
        if abilities.contains(&Ability::Keyword(ir::Keyword::Prowess)) {
            abilities.push(prowess());
        }
        // CR 702.133a: jump-start is flashback for the mana cost plus a discard
        // (exiled the same way).
        if abilities.contains(&Ability::Keyword(ir::Keyword::JumpStart))
            && let Some(mc) = &ch.mana_cost
        {
            abilities.push(Ability::Keyword(ir::Keyword::Flashback(vec![
                CostPart::Mana(mc.to_string()),
                CostPart::Discard(ir::DiscardSpec::Chosen {
                    count: Quantity::Fixed(1),
                    filter: ir::ObjectFilter::default(),
                }),
            ])));
        }
        // CR 702.97a: scavenge, from the graveyard; the counters are the
        // exiled card's power, which in the graveyard is its printed power.
        let scavenges: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Scavenge(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        for cost in scavenges {
            let has_cda = abilities.iter().any(|a| matches!(a, Ability::Static(_)));
            match ch.power {
                Some(p) if !has_cda => abilities.push(scavenge(cost, p)),
                _ => {
                    return Err(unsupported(
                        "scavenge on a card whose power isn't printed".to_owned(),
                    ));
                }
            }
        }
        // CR 702.29e: typecycling searches for its type.
        let typecyclings: Vec<(Vec<CostPart>, ir::ObjectFilter)> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Typecycling { cost, filter }) => {
                    Some((cost.clone(), filter.clone()))
                }
                _ => None,
            })
            .collect();
        for (cost, filter) in typecyclings {
            abilities.push(typecycling(cost, filter));
        }
        // CR 702.29a: cycling is an activated ability that works from the hand.
        let cyclings: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Cycling(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        for cost in cyclings {
            abilities.push(cycling(cost));
        }
        // CR 702.53a: transmute works from the hand, as a sorcery.
        let transmutes: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Transmute(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        let mv = ch.mana_cost.as_ref().map_or(0, ManaCost::mana_value);
        for cost in transmutes {
            abilities.push(transmute(cost, mv));
        }
        // CR 702.95a: soulbond's two triggered abilities.
        if abilities.contains(&Ability::Keyword(ir::Keyword::Soulbond)) {
            abilities.extend(soulbond());
        }
        // CR 702.6a: equip is an activated ability, as a sorcery.
        let equips: Vec<(Vec<CostPart>, bool)> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Equip(c)) => Some((c.clone(), false)),
                // "Activate only once each turn" (Leather Armor; CR 602.5b).
                Ability::Keyword(ir::Keyword::EquipOncePerTurn(c)) => Some((c.clone(), true)),
                _ => None,
            })
            .collect();
        abilities.extend(equips.into_iter().map(|(c, once)| {
            let mut a = equip(c);
            if let Ability::Activated(x) = &mut a {
                x.once_per_turn = once;
            }
            a
        }));
        // CR 702.6c, 700.16: "equip worthy" targets only a worthy creature.
        let worthy: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::EquipWorthy(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        abilities.extend(worthy.into_iter().map(equip_worthy));
        // CR 702.6c: "equip legendary creature" (Blackblade Reforged).
        let legendary: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::EquipLegendary(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        abilities.extend(legendary.into_iter().map(|cost| {
            let mut a = equip(cost);
            if let Ability::Activated(x) = &mut a
                && let Some(ir::TargetSpec {
                    what: ir::TargetKind::Object(f),
                    ..
                }) = x.targets.first_mut()
            {
                f.supertypes = vec!["legendary".into()];
            }
            a
        }));
        // CR 702.151a: reconfigure is two activated abilities, as a sorcery;
        // CR 702.151b: while attached it isn't a creature.
        let reconfigures: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Reconfigure(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        for cost in reconfigures {
            abilities.extend(reconfigure(cost));
        }
        let enchant = abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Enchant(k)) => Some(ir::TargetSpec {
                what: k.clone(),
                up_to: None,
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            }),
            _ => None,
        });
        // CR 702.21a: ward is a triggered ability.
        let wards: Vec<Vec<CostPart>> = abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Keyword(ir::Keyword::Ward(c)) => Some(c.clone()),
                _ => None,
            })
            .collect();
        abilities.extend(wards.into_iter().map(ward));
        // CR 707.9a: abilities a copy effect grants, kept after the printed ones.
        let printed = abilities.len();
        let granted = copy_exception_abilities(&abilities);
        let hidden_from = (!granted.is_empty())
            .then(|| u16::try_from(printed).map_err(|_| unsupported("too many abilities".into())))
            .transpose()?;
        let mut keywords = Keywords::default();
        let mut mana_abilities = SmallVec::new();
        for (i, a) in abilities.iter().enumerate() {
            match a {
                Ability::Keyword(k) => {
                    if let Some(bit) = Keywords::of_ir(k) {
                        keywords = keywords.with(bit);
                    }
                }
                Ability::Activated(x) if is_mana_ability(x) => {
                    // "{T}, remove x storage counters from ~: add x mana …"
                    // (Calciform Pools): X has to be announced when the mana
                    // ability is activated (CR 602.2b, 605.3a), which mana
                    // activation doesn't do yet.
                    if x.cost
                        .iter()
                        .any(|c| matches!(c, CostPart::RemoveXCounters { .. }))
                    {
                        return Err(unsupported(
                            "mana ability with an X cost (X isn't announced for mana abilities yet)"
                                .into(),
                        ));
                    }
                    let bags = expand_bags(&ability_mana_output(&x.effect).map_err(unsupported)?);
                    // {T}, or {T} and a fixed amount of life.
                    let life = match x.cost.as_slice() {
                        [CostPart::Tap] => Some(0),
                        [CostPart::Tap, CostPart::PayLife(ir::Quantity::Fixed(n))]
                        | [CostPart::PayLife(ir::Quantity::Fixed(n)), CostPart::Tap] => {
                            u32::try_from(*n).ok()
                        }
                        _ => None,
                    };
                    mana_abilities.push(ManaAbility {
                        ability: u8::try_from(i)
                            .map_err(|_| unsupported("more than 255 abilities".into()))?,
                        bags,
                        // Restricted mana (CR 106.6) isn't offered by payment plans:
                        // plans don't know what it may pay for.
                        tap_only: life.is_some()
                            && choice_free(&x.effect)
                            && !restricted_mana(&x.effect),
                        restricted: life.is_some()
                            && choice_free(&x.effect)
                            && restricted_mana(&x.effect),
                        life: life.unwrap_or(0),
                        pain: self_pain(&x.effect),
                        dynamic: dynamic_mana(&x.effect),
                    });
                }
                _ => {}
            }
        }
        abilities.extend(granted);
        // CR 700.2d: a spell whose modes may repeat is treated as if each
        // chosen mode appeared that many times in sequence: one mode per
        // choice of N modes (in printed order), each instance with its own
        // targets.
        for a in &mut abilities {
            if let Ability::Spell(s) = a {
                expand_repeated_modes(s);
            }
        }
        let mut mode_slots = SmallVec::new();
        let mut trigger_mode_slots = SmallVec::new();
        for (i, a) in abilities.iter().enumerate().take(printed) {
            match a {
                Ability::Spell(s) => {
                    if let ir::Effect::Modal { modes, .. } = &s.effect {
                        mode_slots.extend(modes.iter().map(target_slots));
                    }
                }
                // Modal triggered and activated abilities (CR 700.2a-b), by ability index.
                Ability::Triggered(ir::TriggeredAbility {
                    effect: ir::Effect::Modal { modes, .. },
                    ..
                })
                | Ability::Activated(ir::ActivatedAbility {
                    effect: ir::Effect::Modal { modes, .. },
                    ..
                }) => {
                    if let Ok(i) = u8::try_from(i) {
                        trigger_mode_slots.push((i, modes.iter().map(target_slots).collect()));
                    }
                }
                _ => {}
            }
        }
        let color_identity = ch.color_identity.union(ch.colors).union(
            ch.mana_cost
                .as_ref()
                .map_or(Colors::COLORLESS, ManaCost::colors),
        );
        let def = CardDef {
            name: ch.name,
            oracle_id: ch.oracle_id,
            mana_cost: ch.mana_cost,
            type_line: ch.type_line,
            colors: ch.colors,
            power: ch.power,
            toughness: ch.toughness,
            color_identity,
            loyalty: ch.loyalty,
            defense: ch.defense,
            abilities,
            keywords,
            mana_abilities,
            mode_slots,
            trigger_mode_slots,
            token: false,
            nonmodal: false,
            adventure: false,
            prepare: false,
            emblem: false,
            hidden_from,
            enchant,
            back: None,
            front: None,
            bestowed: None,
            bestow_of: None,
            card_name: None,
            back_face: None,
            disturb: None,
            split: None,
            split_faces: Vec::new(),
            fused: None,
            fused_face: None,
            aftermath: false,
        };
        crate::support::check(&def).map_err(|reason| Unsupported {
            name: def.name.clone(),
            reason,
        })?;
        Ok(def)
    }

    pub fn is(&self, t: CardType) -> bool {
        self.type_line.has_type(t)
    }

    pub fn is_permanent_card(&self) -> bool {
        // CR 110.4: artifact, battle, creature, enchantment, land, planeswalker.
        [
            CardType::Artifact,
            CardType::Battle,
            CardType::Creature,
            CardType::Enchantment,
            CardType::Land,
            CardType::Planeswalker,
        ]
        .iter()
        .any(|t| self.is(*t))
    }

    /// "You may cast this card from exile" (CR 113.6f).
    pub fn castable_from_exile(&self) -> bool {
        self.abilities.iter().any(|a| {
            matches!(a, Ability::Static(s)
                if s.effect == ir::StaticEffect::Rule(ir::RuleMod::MayCastFromExile)
                    || s.effect == ir::StaticEffect::Rule(ir::RuleMod::MayCastFromGraveyardOrExile))
        })
    }

    /// "You may cast this card from your graveyard" (CR 601.3).
    pub fn castable_from_graveyard(&self) -> bool {
        self.abilities.iter().any(|a| {
            matches!(a, Ability::Static(s)
                if s.effect == ir::StaticEffect::Rule(ir::RuleMod::MayCastFromGraveyard)
                    || s.effect == ir::StaticEffect::Rule(ir::RuleMod::MayCastFromGraveyardOrExile))
        })
    }

    /// Its madness cost (CR 702.35a), if it has one.
    pub fn madness_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Madness(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its dash cost (CR 702.109a), if it has one.
    /// Whether it can be cast face down (morph, megamorph, CR 702.37a-b;
    /// disguise, CR 702.168a), and whether the face-down 2/2 has ward {2}.
    pub fn face_down_kind(&self) -> Option<bool> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Morph(_) | ir::Keyword::Megamorph(_)) => Some(false),
            Ability::Keyword(ir::Keyword::Disguise(_)) => Some(true),
            _ => None,
        })
    }

    /// Its surge cost (CR 702.117a), if it has one.
    pub fn surge_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Surge(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// "This creature enters prepared" (CR 722.3a).
    pub fn enters_prepared(&self) -> bool {
        self.abilities
            .contains(&Ability::Keyword(ir::Keyword::EntersPrepared))
    }

    /// Whether it has phasing (CR 702.26a).
    pub fn has_phasing(&self) -> bool {
        self.abilities
            .contains(&Ability::Keyword(ir::Keyword::Phasing))
    }

    /// Its flashback cost (CR 702.34a).
    /// Its escape cost (CR 702.138a), if it has one.
    pub fn escape_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Escape(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    pub fn flashback_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Flashback(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// The harmonize cost (CR 702.180a).
    /// Its foretell cost (CR 702.143a), if it has one.
    pub fn foretell_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Foretell(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Whether it has retrace (CR 702.81a).
    pub fn has_retrace(&self) -> bool {
        self.abilities
            .contains(&Ability::Keyword(ir::Keyword::Retrace))
    }

    /// The spectacle cost (CR 702.137a).
    pub fn spectacle_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Spectacle(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// The emerge cost (CR 702.119a).
    pub fn emerge_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Emerge(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    pub fn harmonize_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Harmonize(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its sneak cost (CR 702.190a), if it has one.
    pub fn sneak_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Sneak(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its warp cost (CR 702.185a), if it has one.
    pub fn warp_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Warp(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its blitz cost (CR 702.152a), if it has one.
    pub fn blitz_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Blitz(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its disturb cost (CR 702.146a): the front face's keyword, or on the
    /// back face the copy the pool gave it.
    pub fn disturb_cost(&self) -> Option<&[CostPart]> {
        self.abilities
            .iter()
            .find_map(|a| match a {
                Ability::Keyword(ir::Keyword::Disturb(c)) => Some(c.as_slice()),
                _ => None,
            })
            .or(self.disturb.as_deref())
    }

    /// Its More Than Meets the Eye cost (CR 702.162a).
    pub fn mtmte_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::MoreThanMeetsTheEye(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    pub fn dash_cost(&self) -> Option<&[CostPart]> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Keyword(ir::Keyword::Dash(c)) => Some(c.as_slice()),
            _ => None,
        })
    }

    /// Its "as this enters, choose" ability (CR 614.12): what and under which name.
    pub fn as_enters(&self) -> Option<(&ir::ChoiceSpec, &str)> {
        self.abilities.iter().find_map(|a| match a {
            Ability::AsEnters { choose, store } => Some((choose, store.as_str())),
            _ => None,
        })
    }

    /// Its opening-hand action (CR 103.6), with its ability index.
    pub fn opening_hand(&self) -> Option<(u8, &ir::OpeningHand)> {
        self.abilities
            .iter()
            .enumerate()
            .find_map(|(i, a)| match a {
                Ability::OpeningHand(o) => Some((u8::try_from(i).ok()?, o)),
                _ => None,
            })
    }

    /// Whether some activated ability works from the hand (CR 113.6b).
    pub fn has_hand_abilities(&self) -> bool {
        self.abilities
            .iter()
            .any(|a| matches!(a, Ability::Activated(x) if x.zone == Some(ir::ZoneName::Hand)))
    }

    /// Whether some activated ability works from the graveyard (unearth,
    /// "return this card from your graveyard"; CR 113.6b).
    pub fn has_graveyard_abilities(&self) -> bool {
        self.abilities
            .iter()
            .any(|a| matches!(a, Ability::Activated(x) if x.zone == Some(ir::ZoneName::Graveyard)))
    }

    /// Activated abilities that work from the command zone (Derevi; CR 113.6c).
    pub fn has_command_abilities(&self) -> bool {
        self.abilities
            .iter()
            .any(|a| matches!(a, Ability::Activated(x) if x.zone == Some(ir::ZoneName::Command)))
    }

    pub fn is_legendary(&self) -> bool {
        self.type_line.has_supertype(Supertype::Legendary)
    }

    pub fn mana_value(&self) -> u32 {
        self.mana_cost.as_ref().map_or(0, ManaCost::mana_value)
    }

    /// The per-mode target masks of the spell (`None`) or of triggered
    /// ability `ability`; empty if it isn't modal.
    pub fn mode_masks(&self, ability: Option<u8>) -> &[u32] {
        match ability {
            None => &self.mode_slots,
            Some(i) => self
                .trigger_mode_slots
                .iter()
                .find(|(a, _)| *a == i)
                .map_or(&[], |(_, m)| m.as_slice()),
        }
    }

    /// "This spell can't be countered."
    pub fn cant_be_countered(&self) -> bool {
        self.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Static(ir::StaticAbility {
                    effect: ir::StaticEffect::Rule(ir::RuleMod::CantBeCountered),
                    ..
                })
            )
        })
    }

    /// The spell ability of an instant or sorcery (CR 113.3a).
    pub fn spell(&self) -> Option<&SpellAbility> {
        self.abilities.iter().find_map(|a| match a {
            Ability::Spell(s) => Some(s),
            _ => None,
        })
    }
}

/// CR 605.1a: an activated ability is a mana ability if it has no targets,
/// could add mana, and isn't a loyalty ability (Chandra, Flameshaper's +2).
pub fn is_mana_ability(a: &ActivatedAbility) -> bool {
    a.targets.is_empty()
        && could_add_mana(&a.effect)
        && !a
            .cost
            .iter()
            .any(|c| matches!(c, CostPart::Loyalty(_) | CostPart::LoyaltyX))
}

fn could_add_mana(e: &ir::Effect) -> bool {
    use ir::Effect as E;
    match e {
        E::AddMana { .. } => true,
        E::Seq(v) => v.iter().any(could_add_mana),
        // "Add X {G} or X {W}, where X is …" (Brigid, Doun's Mind).
        E::May(x) | E::WithX { effect: x, .. } => could_add_mana(x),
        E::If {
            then, otherwise, ..
        } => could_add_mana(then) || otherwise.as_deref().is_some_and(could_add_mana),
        _ => false,
    }
}

/// "Add A. If [condition], instead add B" (Gemstone Caverns): both branches add mana.
fn conditional_mana(e: &ir::Effect) -> bool {
    matches!(e, ir::Effect::If { then, otherwise: Some(o), .. }
        if matches!(**then, ir::Effect::AddMana { .. }) && matches!(**o, ir::Effect::AddMana { .. }))
}

/// Whether a mana ability's effect needs no choices once its mana is fixed:
/// the mana plus, at most, life or damage to its controller (Ancient Tomb,
/// Talismans).
fn choice_free(e: &ir::Effect) -> bool {
    use ir::{Effect as E, PlayerRef as P, Recipient as R};
    match e {
        E::AddMana { .. } => true,
        E::WithX { effect, .. } => choice_free(effect),
        E::Seq(v) => v.iter().all(choice_free),
        E::If {
            then, otherwise, ..
        } => choice_free(then) && otherwise.as_deref().is_none_or(choice_free),
        E::DealDamage {
            to: R::Player(P::You),
            ..
        }
        | E::LoseLife { who: P::You, .. }
        | E::GainLife { who: P::You, .. } => true,
        _ => false,
    }
}

/// Whether an effect adds mana with a spending restriction (CR 106.6).
fn restricted_mana(e: &ir::Effect) -> bool {
    let mut found = false;
    e.walk(&mut |x| {
        found |= matches!(
            x,
            ir::Effect::AddMana {
                spend_only_on: Some(_),
                ..
            }
        );
    });
    found
}

/// Whether an effect adds mana whose output depends on the game state.
fn dynamic_mana(e: &ir::Effect) -> bool {
    if conditional_mana(e) {
        return true;
    }
    let mut found = false;
    e.walk(&mut |x| {
        found |= matches!(x, ir::Effect::AddMana { mana, .. } if is_dynamic_spec(mana));
    });
    found
}

/// Mana specs the game computes when the mana is made: the output depends
/// on other objects, the commander, or an amount (M6 plan C10).
pub(crate) fn is_dynamic_spec(spec: &ManaSpec) -> bool {
    let variable = |q: &Quantity| !matches!(q, Quantity::Fixed(_));
    match spec {
        ManaSpec::CommanderIdentity
        | ManaSpec::ColorOf(_)
        | ManaSpec::ColorsAmong(_)
        | ManaSpec::EachColorAmong(_)
        | ManaSpec::OpponentLandColors
        | ManaSpec::YourLandTypes
        | ManaSpec::ChosenColor(_)
        | ManaSpec::FixedOrChosenColor { .. }
        | ManaSpec::NotedType(_)
        | ManaSpec::Times { .. }
        | ManaSpec::SameOfTimes { .. }
        | ManaSpec::DevotionOfChosen
        | ManaSpec::PerRevealed { .. }
        | ManaSpec::OneOfTimes { .. } => true,
        ManaSpec::AnyColor(q) | ManaSpec::AnyOneColor(q) | ManaSpec::Colorless(q) => variable(q),
        ManaSpec::Fixed(_) | ManaSpec::OneOf(_) | ManaSpec::TypeProducedByTrigger => false,
    }
}

/// Ways the mana of a mana ability or spell can come out.
pub type ManaAlternatives = SmallVec<[SmallVec<[ManaUnit; 2]>; 1]>;

/// The output of a mana ability's effect. Only a single unconditional
/// `AddMana` is supported so far.
fn ability_mana_output(e: &ir::Effect) -> Result<ManaAlternatives, String> {
    use ir::Effect as E;
    if conditional_mana(e) {
        // A placeholder: the game picks the branch (`ManaAbility::dynamic`).
        return Ok(smallvec::smallvec![SmallVec::from_elem(ANY_COLOR, 1)]);
    }
    let e = match e {
        E::WithX { effect, .. } => &**effect,
        other => other,
    };
    let adds: Vec<&ManaSpec> = match e {
        E::AddMana { mana, .. } => vec![mana],
        E::Seq(v) => v
            .iter()
            .filter_map(|x| match x {
                E::AddMana { mana, .. } => Some(mana),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let [spec] = adds.as_slice() else {
        return Err("mana ability that doesn't add mana exactly once, unconditionally".into());
    };
    mana_output(spec)
}

/// The alternatives a mana spec produces, for fixed amounts of 1 to 16 mana.
pub(crate) fn mana_output(spec: &ManaSpec) -> Result<ManaAlternatives, String> {
    let fixed = |q: &Quantity| match q {
        Quantity::Fixed(n) if (1..=16).contains(n) => usize::try_from(*n).ok(),
        _ => None,
    };
    let mut out = SmallVec::new();
    if is_dynamic_spec(spec) {
        // A placeholder: the game computes the real output (`ManaAbility::dynamic`).
        if let ManaSpec::Times { mana, .. } = spec {
            parse_mana_units(mana)?;
        }
        if let ManaSpec::OneOfTimes { options, .. } | ManaSpec::SameOfTimes { options, .. } = spec {
            for o in options {
                if parse_mana_units(o)?.len() != 1 {
                    return Err(format!("{o:?} isn't one mana symbol"));
                }
            }
        }
        out.push(SmallVec::from_elem(ANY_COLOR, 1));
        return Ok(out);
    }
    match spec {
        ManaSpec::Fixed(s) => out.push(parse_mana_units(s)?),
        ManaSpec::OneOf(v) => {
            for s in v {
                out.push(parse_mana_units(s)?);
            }
        }
        ManaSpec::AnyColor(q) => {
            let n = fixed(q).ok_or("variable amount of mana")?;
            out.push(SmallVec::from_elem(ANY_COLOR, n));
        }
        ManaSpec::AnyOneColor(q) => {
            let n = fixed(q).ok_or("variable amount of mana")?;
            for c in Color::ALL {
                out.push(SmallVec::from_elem(ManaType::of_color(c).bit(), n));
            }
        }
        ManaSpec::CommanderIdentity
        | ManaSpec::ColorOf(_)
        | ManaSpec::ColorsAmong(_)
        | ManaSpec::EachColorAmong(_)
        | ManaSpec::OpponentLandColors
        | ManaSpec::YourLandTypes
        | ManaSpec::ChosenColor(_)
        | ManaSpec::FixedOrChosenColor { .. }
        | ManaSpec::NotedType(_)
        | ManaSpec::Times { .. }
        | ManaSpec::SameOfTimes { .. }
        | ManaSpec::DevotionOfChosen
        | ManaSpec::PerRevealed { .. }
        | ManaSpec::OneOfTimes { .. } => unreachable!("dynamic specs return above"),
        ManaSpec::TypeProducedByTrigger => {
            return Err("mana of the triggering permanent's type outside a trigger".into());
        }
        ManaSpec::Colorless(q) => {
            let n = fixed(q).ok_or("variable amount of mana")?;
            out.push(SmallVec::from_elem(ManaType::Colorless.bit(), n));
        }
    }
    Ok(out)
}

/// Parses produced mana such as `{C}{C}` or `{B}{B}{B}` into units.
fn parse_mana_units(s: &str) -> Result<SmallVec<[ManaUnit; 2]>, String> {
    let cost: ManaCost = s.parse().map_err(|e| format!("mana {s:?}: {e}"))?;
    cost.symbols()
        .iter()
        .map(|sym| match sym {
            ManaSymbol::Colored(c) => Ok(ManaType::of_color(*c).bit()),
            ManaSymbol::Colorless => Ok(ManaType::Colorless.bit()),
            other => Err(format!("can't produce mana symbol {other:?}")),
        })
        .collect()
}

/// Mana symbols the engine can pay (CR 107.4): everything except snow and
/// non-tournament symbols.
pub(crate) fn payable_symbol(s: &ManaSymbol) -> bool {
    !matches!(s, ManaSymbol::Snow | ManaSymbol::Unsupported(_))
        && !matches!(s, ManaSymbol::Variable(c) if *c != 'X')
}

/// CR 702.40a: "When you cast this spell, copy it for each other spell that
/// was cast before it this turn. You may choose new targets for the copies."
fn storm() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            },
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::CopySpell {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            new_targets: true,
            count: Some(Quantity::Expr(ir::QuantityExpr::TriggeringAmount)),
            controller: None,
        },
    })
}

/// CR 702.153a: "When you cast this spell, if a casualty cost was paid for
/// it, copy it. If the spell has any targets, you may choose new targets for
/// the copy." (The paid cost is tracked as kicker's is.)
/// CR 702.56a: "When you cast this spell, if a replicate cost was paid for
/// it, copy it for each time its replicate cost was paid. If the spell has
/// any targets, you may choose new targets for any of the copies."
fn replicate_copy() -> Ability {
    let paid = ir::Quantity::Expr(ir::QuantityExpr::TimesKicked);
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: this_filter(),
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        condition: Some(ir::Condition::AtLeast(paid.clone(), ir::Quantity::Fixed(1))),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::CopySpell {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            new_targets: true,
            count: Some(paid),
            controller: None,
        },
    })
}

fn casualty_copy() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            },
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        condition: Some(ir::Condition::Kicked),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::CopySpell {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            new_targets: true,
            count: None,
            controller: None,
        },
    })
}

/// `{T}: Add <type>.`
pub fn tap_for(t: ManaType) -> Ability {
    Ability::Activated(ActivatedAbility {
        cost: vec![CostPart::Tap],
        targets: Vec::new(),
        effect: ir::Effect::AddMana {
            mana: ManaSpec::Fixed(t.symbol().to_owned()),
            spend_only_on: None,
            for_abilities: false,
            also_abilities: false,
            uncounterable: false,
            to: None,
            keep_until_end_of_turn: false,
        },
        timing: ir::Timing::Any,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: None,
        cost_reduction: None,
        x_min: None,
    })
}

/// Why a card can't be used by the engine yet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{name}: not supported by the engine yet: {reason}")]
pub struct Unsupported {
    pub name: String,
    pub reason: String,
}

impl Characteristics {
    /// Face `i` of a two-faced record (CR 712.2): its own name, cost, types
    /// and stats; the card's color identity covers both faces (CR 903.4).
    pub fn from_face(rec: &CardRecord, i: usize) -> Result<Characteristics, Unsupported> {
        let unsupported = |reason: &str| Unsupported {
            name: rec.name.clone(),
            reason: reason.to_owned(),
        };
        let f = rec
            .faces
            .get(i)
            .ok_or_else(|| unsupported("no such face"))?;
        if !f.type_line.other.is_empty() {
            return Err(unsupported("non-standard type line"));
        }
        if f.mana_cost
            .as_ref()
            .is_some_and(|c| !c.symbols().iter().all(payable_symbol))
        {
            return Err(unsupported("mana cost with snow or non-tournament symbols"));
        }
        let stat = |s: &Option<PrintedStat>| match s {
            Some(PrintedStat::Fixed(n)) => Ok(Some(*n)),
            // CR 208.2a: "*" is what a characteristic-defining ability sets
            // (a card without one has an unparsed line and isn't supported).
            Some(PrintedStat::Star { offset: 0 }) => Ok(Some(0)),
            None => Ok(None),
            Some(other) => Err(unsupported(&format!("printed stat {other}"))),
        };
        let power = stat(&f.power)?;
        let toughness = stat(&f.toughness)?;
        if f.type_line.has_type(CardType::Creature) && (power.is_none() || toughness.is_none()) {
            return Err(unsupported("creature without fixed power/toughness"));
        }
        Ok(Characteristics {
            name: f.name.clone(),
            oracle_id: Some(rec.oracle_id),
            mana_cost: f.mana_cost.clone(),
            type_line: f.type_line.clone(),
            colors: f.colors,
            power,
            toughness,
            color_identity: rec.color_identity,
            loyalty: match &f.loyalty {
                Some(PrintedStat::Fixed(n)) => Some(*n),
                _ => None,
            },
            defense: match &f.defense {
                Some(PrintedStat::Fixed(n)) => Some(*n),
                _ => None,
            },
        })
    }

    /// The front face's characteristics from an ingested record.
    pub fn from_record(rec: &CardRecord) -> Result<Characteristics, Unsupported> {
        let unsupported = |reason: &str| Unsupported {
            name: rec.name.clone(),
            reason: reason.to_owned(),
        };
        if rec.faces.len() != 1 {
            return Err(unsupported("multi-face layouts"));
        }
        let f = rec.front();
        if !f.type_line.other.is_empty() {
            return Err(unsupported("non-standard type line"));
        }
        if f.mana_cost
            .as_ref()
            .is_some_and(|c| !c.symbols().iter().all(payable_symbol))
        {
            return Err(unsupported("mana cost with snow or non-tournament symbols"));
        }
        let stat = |s: &Option<PrintedStat>| match s {
            Some(PrintedStat::Fixed(n)) => Ok(Some(*n)),
            // CR 208.2a: "*" is what a characteristic-defining ability sets
            // (a card without one has an unparsed line and isn't supported).
            Some(PrintedStat::Star { offset: 0 }) => Ok(Some(0)),
            None => Ok(None),
            Some(other) => Err(unsupported(&format!("printed stat {other}"))),
        };
        let power = stat(&f.power)?;
        let toughness = stat(&f.toughness)?;
        if f.type_line.has_type(CardType::Creature) && (power.is_none() || toughness.is_none()) {
            return Err(unsupported("creature without fixed power/toughness"));
        }
        Ok(Characteristics {
            name: rec.name.clone(),
            oracle_id: Some(rec.oracle_id),
            mana_cost: f.mana_cost.clone(),
            type_line: f.type_line.clone(),
            colors: f.colors,
            power,
            toughness,
            color_identity: rec.color_identity,
            loyalty: match &f.loyalty {
                Some(PrintedStat::Fixed(n)) => Some(*n),
                _ => None,
            },
            defense: match &f.defense {
                Some(PrintedStat::Fixed(n)) => Some(*n),
                _ => None,
            },
        })
    }
}

impl CardDef {
    /// Builds a definition from an ingested record whose rules text is only
    /// keywords the engine knows: basic-type lands, vanilla and French-vanilla
    /// creatures. Cards with other text need IR from a front-end
    /// ([`CardDef::from_record_ir`]).
    pub fn from_record(rec: &CardRecord) -> Result<CardDef, Unsupported> {
        let unsupported = |reason: &str| Unsupported {
            name: rec.name.clone(),
            reason: reason.to_owned(),
        };
        let ch = Characteristics::from_record(rec)?;
        let t = &ch.type_line;
        let is_land = t.has_type(CardType::Land);
        if is_land {
            if t.card_types.len() > 1 {
                return Err(unsupported("land with other card types"));
            }
            if t.basic_land_types().next().is_none() {
                return Err(unsupported("land without a basic land type"));
            }
        } else if !t.has_type(CardType::Creature) || t.card_types.len() > 1 {
            return Err(unsupported("only lands and creatures convert without IR"));
        }
        let mut abilities = Vec::new();
        for line in rec.front().reminder_stripped.lines() {
            for part in line.split(',') {
                let word = part.trim().trim_end_matches('.');
                match Keywords::from_name(word).and_then(Keywords::to_ir) {
                    Some(k) if !is_land => abilities.push(Ability::Keyword(k)),
                    _ => return Err(unsupported(&format!("rules text {line:?}"))),
                }
            }
        }
        CardDef::new(ch, abilities)
    }

    /// Builds a definition from an ingested record and IR for its front face.
    pub fn from_record_ir(rec: &CardRecord, face: &FaceIr) -> Result<CardDef, Unsupported> {
        CardDef::new(Characteristics::from_record(rec)?, face.abilities.clone())
    }

    /// A split card (CR 709): the whole card, whose characteristics are its
    /// halves' combined everywhere but the stack (CR 709.4), and its two
    /// halves, each cast on its own (CR 709.3).
    fn split_card(rec: &CardRecord, faces: &[FaceIr]) -> Result<CardDef, Unsupported> {
        let unsupported = |reason: &str| Unsupported {
            name: rec.name.clone(),
            reason: reason.to_owned(),
        };
        if rec.faces.len() != 2 || faces.len() != 2 {
            return Err(unsupported("a split card without two halves"));
        }
        // CR 702.102a: fuse is on both halves; it only adds the fused cast.
        let is_fuse = |a: &Ability| matches!(a, Ability::Keyword(ir::Keyword::Fuse));
        let fuse = faces.iter().all(|f| f.abilities.iter().any(is_fuse));
        // CR 702.127a: aftermath marks the half cast from a graveyard.
        let is_aftermath = |a: &Ability| matches!(a, Ability::Keyword(ir::Keyword::Aftermath));
        let half_abilities = |i: usize| -> Vec<Ability> {
            faces[i]
                .abilities
                .iter()
                .filter(|a| !(fuse && is_fuse(a)) && !is_aftermath(a))
                .cloned()
                .collect()
        };
        let mut halves = [
            CardDef::new(Characteristics::from_face(rec, 0)?, half_abilities(0))?,
            CardDef::new(Characteristics::from_face(rec, 1)?, half_abilities(1))?,
        ];
        for (h, f) in halves.iter_mut().zip(faces) {
            h.aftermath = f.abilities.iter().any(is_aftermath);
        }
        // CR 709.5: Rooms (split permanents) lock and unlock their halves.
        if halves
            .iter()
            .any(|h| !(h.is(CardType::Instant) || h.is(CardType::Sorcery)))
        {
            return Err(unsupported("split permanent cards (Rooms, CR 709.5)"));
        }
        // Fuse and aftermath change how the halves are cast (CR 702.102,
        // 702.127).
        if halves
            .iter()
            .any(|h| h.abilities.iter().any(|a| matches!(a, Ability::Keyword(_))))
        {
            return Err(unsupported(
                "split halves with keyword abilities (fuse, aftermath)",
            ));
        }
        let mut whole = halves[0].clone();
        whole.name = rec.name.clone();
        // CR 709.4b: the combined mana cost; its mana value is the sum.
        let mut generic = 0u32;
        let mut rest = Vec::new();
        for s in halves
            .iter()
            .filter_map(|h| h.mana_cost.as_ref())
            .flat_map(|c| c.symbols().iter().cloned())
        {
            match s {
                kiln_types::ManaSymbol::Generic(n) => generic += n,
                other => rest.push(other),
            }
        }
        let symbols = (generic > 0)
            .then_some(kiln_types::ManaSymbol::Generic(generic))
            .into_iter()
            .chain(rest);
        whole.mana_cost = Some(kiln_types::ManaCost::new(symbols));
        whole.colors = halves[0].colors.union(halves[1].colors);
        // CR 709.4c: each card type of either half.
        let mut types = halves[0].type_line.clone();
        for t in &halves[1].type_line.card_types {
            if !types.card_types.contains(t) {
                types.card_types.push(*t);
            }
        }
        for s in &halves[1].type_line.supertypes {
            if !types.supertypes.contains(s) {
                types.supertypes.push(*s);
            }
        }
        for s in &halves[1].type_line.subtypes {
            if !types.subtypes.contains(s) {
                types.subtypes.push(s.clone());
            }
        }
        whole.type_line = types;
        // CR 702.102b-d: the fused spell has the combined characteristics,
        // both halves' targets, and follows the left half, then the right.
        if fuse {
            let simple = |s: &ir::SpellAbility| {
                s.alternative_costs.is_empty()
                    && s.additional_costs.is_empty()
                    && s.additional_cost_options.is_empty()
                    && s.per_extra_target.is_empty()
                    && s.cost_reduction.is_none()
                    && s.cast_condition.is_none()
                    && s.flash_if_targets.is_none()
                    && !matches!(s.effect, ir::Effect::Modal { .. })
            };
            let (Some(a), Some(b)) = (halves[0].spell(), halves[1].spell()) else {
                return Err(unsupported("a fuse half without a spell ability"));
            };
            if !(simple(a) && simple(b)) {
                return Err(unsupported("fusing halves with extra costs or modes"));
            }
            let mut s = a.clone();
            let n = a.targets.len() as u64;
            let map: Vec<(u64, u64)> = (0..b.targets.len() as u64).map(|i| (i, i + n)).collect();
            s.targets.extend(b.targets.iter().cloned());
            s.effect = ir::Effect::Seq(vec![a.effect.clone(), remap_targets(&b.effect, &map)]);
            let mut f = CardDef::new(Characteristics::from_face(rec, 0)?, vec![Ability::Spell(s)])?;
            f.name = rec.name.clone();
            f.mana_cost = whole.mana_cost.clone();
            f.colors = whole.colors;
            f.type_line = whole.type_line.clone();
            whole.fused_face = Some(Box::new(f));
        }
        // The halves' spell abilities work only on the stack, as the half
        // being cast (CR 709.3b).
        whole.abilities = Vec::new();
        whole.keywords = Keywords::default();
        whole.mana_abilities = Default::default();
        whole.mode_slots = SmallVec::new();
        whole.trigger_mode_slots = SmallVec::new();
        whole.hidden_from = None;
        whole.enchant = None;
        whole.split_faces = halves.to_vec();
        Ok(whole)
    }

    /// Builds a definition from a record and IR for each of its faces: a
    /// modal or nonmodal (transforming) double-faced card gets both faces
    /// (CR 712.2-3); other layouts with several faces aren't supported yet.
    pub fn from_record_faces(rec: &CardRecord, faces: &[FaceIr]) -> Result<CardDef, Unsupported> {
        if rec.faces.len() == 1 {
            return CardDef::from_record_ir(rec, faces.first().unwrap_or(&FaceIr::default()));
        }
        if rec.layout == kiln_data::Layout::Split {
            return CardDef::split_card(rec, faces);
        }
        // CR 715.3: an adventurer card is cast normally or as its Adventure,
        // the way a modal double-faced card is cast by either face.
        let adventure = rec.layout == kiln_data::Layout::Adventure;
        let prepare = rec.layout == kiln_data::Layout::Prepare;
        let modal = rec.layout == kiln_data::Layout::ModalDfc || adventure;
        if !(modal || prepare || rec.layout == kiln_data::Layout::Transform)
            || rec.faces.len() != 2
            || faces.len() != 2
        {
            return Err(Unsupported {
                name: rec.name.clone(),
                reason: "multi-face layouts".into(),
            });
        }
        let mut front = CardDef::new(
            Characteristics::from_face(rec, 0)?,
            faces[0].abilities.clone(),
        )?;
        let back = CardDef::new(
            Characteristics::from_face(rec, 1)?,
            faces[1].abilities.clone(),
        )?;
        front.card_name = Some(rec.name.clone());
        front.nonmodal = !modal;
        front.adventure = adventure;
        front.prepare = prepare;
        front.back_face = Some(Box::new(back));
        Ok(front)
    }
}

/// An immutable set of definitions shared by every clone of a game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardPool {
    defs: Vec<CardDef>,
    by_name: BTreeMap<String, DefId>,
    /// Token definitions by [`token_key`] (CR 111): added for every token a
    /// card in the pool can create.
    #[serde(default)]
    tokens: BTreeMap<String, DefId>,
    /// Some definition has a triggered ability (or ward), so the engine must
    /// watch events for triggers; trigger-free games skip that work entirely.
    #[serde(default)]
    has_triggers: bool,
    /// Whether any definition has a replacement effect (CR 614); games
    /// without one never look for them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_replacements: bool,
    /// Whether any definition has a static ability the layers apply (CR 613);
    /// games without one read printed characteristics directly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_layer_statics: bool,
    /// Whether any definition has a type-changing static that also applies
    /// outside the battlefield (Encroaching Mycosynth; CR 611.3a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_outside_statics: bool,
    /// Whether any definition makes mana for cards revealed from its
    /// controller's hand (Metalworker; CR 701.20a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_reveal_mana: bool,
    /// Whether any definition is an Aura (SBA 704.5m checks).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_auras: bool,
    /// Whether any definition has a rule-modifying static ability that the
    /// engine checks while offering actions (can't cast, can't activate,
    /// Torpor Orb; CR 613.11).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_rule_statics: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_spells: bool,
    /// Whether some definition counts the creatures that died this turn
    /// (morbid); only then do games record deaths.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_deaths: bool,
    /// Whether some definition asks how much mana was spent to cast a spell
    /// (Vexing Bauble); only then do games record it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_mana_spent: bool,
    /// Whether some definition asks "if you cast it"; only then do games
    /// record which permanents were cast.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_cast: bool,
    /// Whether some "when this enters" ability refers to X; only then do
    /// games record the X a permanent spell was cast with (CR 107.3m).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_entered_x: bool,
    /// Whether some zone-change trigger finds the new object (CR 400.7e,
    /// `remembered: became`); only then do triggers record it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_became: bool,
    /// Whether some triggered ability works from its card's graveyard
    /// (Vivi's Persistence; CR 113.6m); only then are graveyards scanned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_graveyard_triggers: bool,
    /// Whether some triggered ability is a state trigger (CR 603.8); only
    /// then are they checked before each priority.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_state_triggers: bool,
    /// Whether some filter asks for "the creature it's blocking"; only then
    /// do games remember the blocks of blockers that left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_blocked_by: bool,
    /// Whether some definition has a power-up ability; only then do games
    /// record which permanents entered this turn (CR 702.193a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_power_up: bool,
    /// Whether some definition asks whether a permanent became tapped for
    /// the first time this turn; only then do games count tappings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_tapped: bool,
    /// Whether some definition targets a player a source dealt combat
    /// damage to this turn; only then do games record which sources did.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_combat_damage_by: bool,
    /// Whether some definition asks if an opponent was dealt damage this
    /// turn (bloodthirst); only then do games record it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_damaged: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_keyword_counters: bool,
    /// Whether some definition notes the mana spent on an activation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_ability_mana: bool,
    /// Whether some definition asks what counters a permanent had as it
    /// left (undying, persist); only then do games keep them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_left_counters: bool,
    /// Some definition has echo: each player's previous turn is recorded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_echo: bool,
    /// Some definition counts the life a player lost this turn (Rowan,
    /// Scion of War): games keep that tally.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_life_lost: bool,
    /// Some definition asks "if you attacked this turn" (raid): games keep
    /// the players who attacked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_attacked: bool,
    tracks_tokens_created: bool,
    tracks_damaged_by: bool,
    /// Some definition asks whether this is the turn's first combat phase
    /// (Raph & Leo): games count the combat phases that ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_combats: bool,
    /// Some definition has ascend (CR 702.131b).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_ascend: bool,
    /// Some definition asks whether a player gained life this turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_life_gained: bool,
    /// Whether any card has daybound or nightbound (CR 731).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_day_night: bool,
    /// Whether some characteristic-changing static depends on combat or
    /// tapped status ("as long as it's attacking", "attacking creatures you
    /// control have …"); then attacking, leaving combat and tapping
    /// recompute the layers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    state_sensitive_statics: bool,
    /// Some ability asks how many times it has resolved this turn.
    counts_resolutions: bool,
    /// Whether some definition cares whether mana came from an artifact;
    /// only then do games track it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    tracks_artifact_mana: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    has_zone_replacements: bool,
    /// Hidden definitions holding each land type's intrinsic mana ability
    /// (CR 305.6), for lands that gain the type (Blood Moon, Urborg).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    intrinsics: BTreeMap<String, DefId>,
    /// A hidden token definition for token copies: its copy effect supplies
    /// every characteristic (CR 707.2), the definition only makes it a token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy_token: Option<DefId>,
    /// The face-down 2/2 definitions (CR 708.2a): plain, and with ward {2}
    /// (disguise, CR 702.168b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face_down: Option<DefId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face_down_ward: Option<DefId>,
    /// Hidden definitions holding each ability a static or effect grants
    /// (CR 613.1f), keyed by the ability's IR.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    granted: BTreeMap<String, DefId>,
    /// Emblem definitions (CR 114), keyed by their ability's IR.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    emblems: BTreeMap<String, DefId>,
    /// The monarch's designation (CR 725.2), present once a card in the pool
    /// can make a player the monarch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    monarch: Option<DefId>,
    /// The designation carrying speed's inherent trigger (CR 702.179d),
    /// present once a card in the pool has start your engines!.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    speed: Option<DefId>,
    /// The Ring emblem (CR 701.54c), present once a card in the pool says
    /// "the Ring tempts you".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ring: Option<DefId>,
    /// The creature types on creature cards and tokens in the pool, sorted:
    /// the options for "choose a creature type" (CR 205.3m). Derived from
    /// the definitions, so it stays out of the serialized pool and its hash.
    #[serde(skip)]
    creature_types: Vec<String>,
    /// Definitions with changeling: they have every creature type the pool
    /// knows, kept up to date as definitions are added (CR 702.73a, 604.3).
    #[serde(skip)]
    changelings: Vec<DefId>,
}

/// Blitz's "When this permanent is put into a graveyard from the
/// battlefield, draw a card" (CR 702.152a), granted while its blitz cost
/// was paid.
pub(crate) fn blitz_draw() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Dies(ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        }),
        condition: None,
        targets: Vec::new(),
        effect: ir::Effect::Draw {
            who: ir::PlayerRef::You,
            amount: ir::Quantity::Fixed(1),
        },
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    })
}

/// The abilities these abilities grant to other objects (layer 6).
fn granted_abilities(abilities: &[Ability]) -> Vec<Ability> {
    fn statics(e: &ir::StaticEffect, out: &mut Vec<Ability>) {
        match e {
            ir::StaticEffect::GrantAbility { ability, .. } => out.push((**ability).clone()),
            ir::StaticEffect::Grant { keyword, .. } if keyword_via_grant(keyword) => {
                out.push(Ability::Keyword(keyword.clone()));
            }
            ir::StaticEffect::Multi(v) => v.iter().for_each(|e| statics(e, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for a in abilities {
        let root = match a {
            Ability::Static(s) => {
                statics(&s.effect, &mut out);
                continue;
            }
            Ability::Keyword(ir::Keyword::Blitz(_)) => {
                out.push(blitz_draw());
                continue;
            }
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            Ability::Replacement(r) => &r.instead,
            _ => continue,
        };
        root.walk(&mut |e| match e {
            ir::Effect::GainAbility { ability, .. } | ir::Effect::Reflexive(ability) => {
                out.push((**ability).clone());
            }
            ir::Effect::GainKeyword { keyword, .. }
            | ir::Effect::GainKeywordForever { keyword, .. }
                if keyword_via_grant(keyword) =>
            {
                out.push(Ability::Keyword(keyword.clone()));
            }
            // The color is chosen as it resolves: what each color gives.
            ir::Effect::ProtectionFromChosenColor { kind, .. } => {
                for c in kiln_types::Color::ALL {
                    out.push(chosen_color_ability(c, *kind));
                }
                if *kind == ir::ChosenColorKind::Protection {
                    out.push(protection_from_colorless());
                }
            }
            _ => {}
        });
    }
    out
}

/// A keyword the layers can't grant as a flag (protection from a quality,
/// ward, exalted, flanking…) but whose printed form works: granting it
/// grants that keyword ability (CR 613.1f).
pub(crate) fn keyword_via_grant(k: &ir::Keyword) -> bool {
    !is_flag_keyword(k) && granted_def(&Ability::Keyword(k.clone())).is_ok()
}

/// A keyword the layers grant as a flag (cheap; no definition is built).
pub(crate) fn is_flag_keyword(k: &ir::Keyword) -> bool {
    Keywords::of_ir(k).is_some_and(|b| crate::support::IMPLEMENTED_KEYWORDS.contains(&b))
        || matches!(k, ir::Keyword::HexproofFrom(_))
}

/// "Protection from [color]" (CR 702.16a).
pub(crate) fn protection_from_color(c: kiln_types::Color) -> Ability {
    Ability::Keyword(ir::Keyword::Protection(ir::ObjectFilter {
        color: Some(c.letter().to_string()),
        ..ir::ObjectFilter::default()
    }))
}

/// What a chosen color gives (Skrelv: hexproof from it, and "can't be
/// blocked by creatures of that color"; CR 702.11d, 509.1b).
pub(crate) fn chosen_color_ability(c: kiln_types::Color, kind: ir::ChosenColorKind) -> Ability {
    match kind {
        ir::ChosenColorKind::Protection => protection_from_color(c),
        ir::ChosenColorKind::Hexproof => {
            Ability::Keyword(ir::Keyword::HexproofFrom(kiln_types::Colors::single(c)))
        }
        ir::ChosenColorKind::CantBeBlockedBy => Ability::Static(ir::StaticAbility {
            effect: ir::StaticEffect::Rule(ir::RuleMod::CantBeBlockedBy(ir::ObjectFilter {
                types: vec!["creature".into()],
                color: Some(c.letter().to_string()),
                ..ir::ObjectFilter::default()
            })),
            condition: None,
        }),
    }
}

/// Protection from colorless (Giver of Runes; CR 105.2c, 702.16a).
pub(crate) fn protection_from_colorless() -> Ability {
    Ability::Keyword(ir::Keyword::Protection(ir::ObjectFilter {
        colorless: true,
        ..ir::ObjectFilter::default()
    }))
}

/// A hidden definition holding one granted ability (CR 613.1f): the layers
/// give its abilities to the affected objects. Building it checks the ability.
pub(crate) fn granted_def(a: &Ability) -> Result<CardDef, Unsupported> {
    CardDef::new(
        synthetic("Granted ability", None, "Artifact", None),
        vec![a.clone()],
    )
}

/// The pool key of a granted ability.
fn granted_key(a: &Ability) -> String {
    serde_json::to_string(a).unwrap_or_default()
}

/// The abilities of the emblems these abilities create (CR 114.2).
fn emblem_abilities(abilities: &[Ability]) -> Vec<Ability> {
    let mut out = Vec::new();
    for a in abilities {
        let root = match a {
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            _ => continue,
        };
        root.walk(&mut |e| {
            if let ir::Effect::CreateEmblem(ability) = e {
                out.push((**ability).clone());
            }
        });
    }
    out
}

/// Whether these abilities can make a player the monarch (CR 725.1).
fn makes_monarch(abilities: &[Ability]) -> bool {
    let mut found = false;
    for a in abilities {
        let root = match a {
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            Ability::Replacement(r) => &r.instead,
            _ => continue,
        };
        root.walk(&mut |e| found |= matches!(e, ir::Effect::BecomeMonarch(_)));
    }
    found
}

/// The monarch's designation (CR 725.2): an emblem-like command-zone object
/// the monarch controls, with the two inherent triggered abilities ("At the
/// beginning of the monarch's end step, that player draws a card" and
/// "Whenever a creature deals combat damage to the monarch, its controller
/// becomes the monarch"). CR 725.2 gives them no source; this object stands
/// in for one, controlled by the monarch as the rule requires.
fn monarch_def() -> Result<CardDef, Unsupported> {
    let triggered = |trigger, effect| {
        Ability::Triggered(ir::TriggeredAbility {
            trigger,
            condition: None,
            targets: Vec::new(),
            effect,
            resolves_anyway: false,
            once_each_turn: false,
            one_or_more: false,
        })
    };
    let mut d = CardDef::new(
        synthetic("The Monarch", None, "", None),
        vec![
            triggered(
                ir::Trigger::BeginningOf {
                    step: ir::StepName::End,
                    whose: ir::PlayerRel::You,
                },
                ir::Effect::Draw {
                    who: ir::PlayerRef::You,
                    amount: ir::Quantity::Fixed(1),
                },
            ),
            triggered(
                ir::Trigger::CombatDamageToPlayer {
                    one_or_more: false,
                    any_damage: false,
                    what: ir::ObjectFilter {
                        types: vec!["creature".into()],
                        ..ir::ObjectFilter::default()
                    },
                    to: ir::PlayerRel::You,
                },
                ir::Effect::BecomeMonarch(ir::PlayerRef::ControllerOf(ir::ObjectRef::Triggering)),
            ),
        ],
    )?;
    d.emblem = true;
    Ok(d)
}

/// The Ring emblem (CR 701.54c): "Your Ring-bearer is legendary and can't
/// be blocked by creatures with greater power." Its other three abilities
/// are there as long as the Ring has tempted its owner two, three or four
/// or more times; the tempt count only grows, so each is a triggered
/// ability with that condition.
fn ring_def() -> Result<CardDef, Unsupported> {
    const RING: &str = r#"[
        {"static":{"effect":{"add_supertype":{"affected":{"ring_bearer":true},"supertype":"legendary"}}}},
        {"static":{"effect":{"grant_ability":{"affected":{"ring_bearer":true},"ability":{"static":{"effect":{"rule":"cant_be_blocked_by_greater_power"}}}}}}},
        {"triggered":{"trigger":{"attacks":{"ring_bearer":true}},"condition":{"ring_tempted_at_least":2},
          "effect":{"seq":[{"draw":{"who":"you","amount":1}},{"discard":{"who":"you","what":{"chosen":{"count":1}}}}]}}},
        {"triggered":{"trigger":{"attacker_blocked_by":{"attacker":{"ring_bearer":true},"blocker":{"types":["creature"]}}},"condition":{"ring_tempted_at_least":3},
          "effect":{"delayed":{"at":{"beginning_of":{"step":"end_of_combat","whose":"any"}},
            "effect":{"sacrifice":{"who":{"controller_of":"triggering"},"what":{"one":"triggering"}}}}}}},
        {"triggered":{"trigger":{"deals_combat_damage_to_player":{"ring_bearer":true}},"condition":{"ring_tempted_at_least":4},
          "effect":{"for_each_player":{"players":"opponent","effect":{"lose_life":{"who":"each","amount":3}}}}}}
    ]"#;
    let abilities: Vec<Ability> = serde_json::from_str(RING).map_err(|e| Unsupported {
        name: "The Ring".into(),
        reason: format!("its abilities: {e}"),
    })?;
    let mut d = CardDef::new(synthetic("The Ring", None, "", None), abilities)?;
    d.emblem = true;
    Ok(d)
}

/// Speed's inherent triggered ability (CR 702.179d): "Whenever one or more
/// opponents lose life during your turn, if your speed is less than 4, your
/// speed increases by 1. This ability triggers only once each turn." It has
/// no source; a designation object in its player's command zone carries it,
/// as the monarch's does (CR 725.2).
fn speed_def() -> Result<CardDef, Unsupported> {
    use ir::Condition as C;
    let mut d = CardDef::new(
        synthetic("Speed", None, "", None),
        vec![Ability::Triggered(ir::TriggeredAbility {
            trigger: ir::Trigger::LosesLife {
                by: ir::PlayerRel::Opponent,
                exactly: None,
            },
            // During your turn, and your speed is less than 4.
            condition: Some(C::Not(Box::new(C::AnyOf(vec![
                C::Not(Box::new(C::YourTurn)),
                C::MaxSpeed,
            ])))),
            targets: Vec::new(),
            effect: ir::Effect::IncreaseSpeed(ir::PlayerRef::You),
            resolves_anyway: false,
            once_each_turn: true,
            one_or_more: false,
        })],
    )?;
    d.emblem = true;
    Ok(d)
}

/// An emblem's definition: no types, cost or color (CR 114.3).
fn emblem_def(a: &Ability) -> Result<CardDef, Unsupported> {
    let mut d = CardDef::new(synthetic("Emblem", None, "", None), vec![a.clone()])?;
    d.emblem = true;
    Ok(d)
}

/// Whether these abilities create token copies.
fn creates_token_copies(abilities: &[Ability]) -> bool {
    let mut found = false;
    for a in abilities {
        let root = match a {
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            Ability::Replacement(r) => &r.instead,
            _ => continue,
        };
        root.walk(&mut |e| found |= matches!(e, ir::Effect::CreateTokenCopy { .. }));
    }
    found
}

/// The abilities copy effects in these abilities grant (CR 707.9a).
fn copy_exception_abilities(abilities: &[Ability]) -> Vec<Ability> {
    let mut out = Vec::new();
    for a in abilities {
        let root = match a {
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            Ability::Replacement(r) => &r.instead,
            _ => continue,
        };
        root.walk(&mut |e| match e {
            ir::Effect::EnterAsCopy { except, .. } | ir::Effect::CreateTokenCopy { except, .. } => {
                out.extend(except.abilities.iter().cloned());
            }
            _ => {}
        });
    }
    out
}

impl CardDef {
    /// The abilities printed on the card (without copy-granted ones).
    /// A Saga's final chapter number (CR 714.2d): the greatest chapter
    /// among its abilities, `None` without any.
    pub fn final_chapter(&self) -> Option<u32> {
        self.abilities
            .iter()
            .filter_map(|a| match a {
                Ability::Triggered(ir::TriggeredAbility {
                    trigger: ir::Trigger::Chapter(n),
                    ..
                }) => Some(*n),
                _ => None,
            })
            .max()
    }

    pub fn printed_abilities(&self) -> &[Ability] {
        match self.hidden_from {
            Some(n) => &self.abilities[..usize::from(n)],
            None => &self.abilities,
        }
    }

    /// The index of a copy-granted ability equal to `a` (CR 707.9a).
    pub(crate) fn granted_index(&self, a: &Ability) -> Option<u8> {
        let from = usize::from(self.hidden_from?);
        self.abilities[from..]
            .iter()
            .position(|x| x == a)
            .and_then(|i| u8::try_from(from + i).ok())
    }
}

/// Land types a definition's static abilities give lands (CR 305.6, 305.7).
fn granted_land_types(abilities: &[Ability]) -> Vec<String> {
    fn walk(e: &ir::StaticEffect, out: &mut Vec<String>) {
        match e {
            ir::StaticEffect::LandType { land_type, .. } => out.push(land_type.clone()),
            // "… are Forest lands in addition to their other types" (Ashaya).
            ir::StaticEffect::AddTypes { subtypes, .. } => out.extend(
                subtypes
                    .iter()
                    .filter(|s| LANDWALK_TYPES.contains(&s.as_str()))
                    .cloned(),
            ),
            ir::StaticEffect::Multi(v) => v.iter().for_each(|e| walk(e, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for a in abilities {
        if let Ability::Static(s) = a {
            walk(&s.effect, &mut out);
        }
    }
    out
}

/// The pool key of a token spec.
pub fn token_key(spec: &ir::TokenSpec) -> String {
    serde_json::to_string(spec).unwrap_or_default()
}

/// Every token spec an ability list can create.
fn token_specs(abilities: &[Ability]) -> Vec<ir::TokenSpec> {
    let mut out = Vec::new();
    for a in abilities {
        // Academy Manufactor's Clues, Food and Treasures.
        if let Ability::Static(ir::StaticAbility {
            effect: ir::StaticEffect::Rule(ir::RuleMod::OneOfEach(kinds)),
            ..
        }) = a
        {
            out.extend(kinds.iter().cloned().map(ir::TokenSpec::Predefined));
            continue;
        }
        // Peregrin Took's extra Food.
        if let Ability::Static(ir::StaticAbility {
            effect: ir::StaticEffect::Rule(ir::RuleMod::ExtraTokenCreated(name)),
            ..
        }) = a
        {
            out.push(ir::TokenSpec::Predefined(name.clone()));
            continue;
        }
        let e = match a {
            Ability::Spell(s) => &s.effect,
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(t) => &t.effect,
            _ => continue,
        };
        e.walk(&mut |e| match e {
            ir::Effect::CreateRole { role, .. } => {
                out.push(ir::TokenSpec::Predefined(role.clone()));
            }
            ir::Effect::CreateTokenChoice(tokens) => out.extend(tokens.iter().cloned()),
            ir::Effect::CreateToken { token, .. } | ir::Effect::CreateTokenSized { token, .. } => {
                out.push(token.clone());
            }
            ir::Effect::Amass { subtype, .. } => out.push(amass_token(subtype)),
            _ => {}
        });
    }
    out
}

/// The Army token amass creates (CR 701.47a).
pub fn amass_token(subtype: &str) -> ir::TokenSpec {
    ir::TokenSpec::Creature {
        power: 0,
        toughness: 0,
        colors: "B".into(),
        subtypes: vec![subtype.to_owned(), "Army".into()],
        keywords: Vec::new(),
        name: None,
        types: Vec::new(),
        abilities: Vec::new(),
    }
}

/// CR 702.107a: "[Cost], {T}: Put a +1/+1 counter on this creature.
/// Activate only as a sorcery."
fn outlast(mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::Tap);
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            counter: ir::CounterKind::PlusOne,
            amount: ir::Quantity::Fixed(1),
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: None,
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.6a: "[Cost]: Attach to target creature you control. Equip only as a sorcery."
fn equip(cost: Vec<CostPart>) -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                types: vec!["creature".into()],
                controller: ir::PlayerRel::You,
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::Attach {
            what: None,
            to: ir::ObjectRef::Target(0),
            bound: false,
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: None,
        cost_reduction: None,
        x_min: None,
    })
}

/// "Equip worthy [cost]" (CR 702.6c): equip whose target is a worthy
/// creature you control: legendary, not a Villain, and red and/or white
/// (CR 700.16).
fn equip_worthy(cost: Vec<CostPart>) -> Ability {
    let mut a = equip(cost);
    if let Ability::Activated(x) = &mut a
        && let Some(ir::TargetSpec {
            what: ir::TargetKind::Object(f),
            ..
        }) = x.targets.first_mut()
    {
        f.supertypes = vec!["legendary".into()];
        f.not_subtypes = vec!["Villain".into()];
        f.color = Some("RW".into());
    }
    a
}

/// CR 702.151a: "[Cost]: Attach this permanent to another target creature
/// you control. Activate only as a sorcery" and "[Cost]: Unattach this
/// permanent. Activate only if this permanent is attached to a creature and
/// only as a sorcery"; CR 702.151b: attached, it isn't a creature.
fn reconfigure(cost: Vec<CostPart>) -> [Ability; 3] {
    let Ability::Activated(mut attach) = equip(cost.clone()) else {
        unreachable!("equip is an activated ability")
    };
    if let Some(ir::TargetSpec {
        what: ir::TargetKind::Object(f),
        ..
    }) = attach.targets.first_mut()
    {
        f.other = true;
    }
    let unattach = ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Unattach,
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: Some(ir::Condition::ThisAttached),
        zone: None,
        cost_reduction: None,
        x_min: None,
    };
    let not_creature = ir::StaticAbility {
        effect: ir::StaticEffect::RemoveTypes {
            affected: ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            },
            types: vec!["creature".into()],
        },
        condition: Some(ir::Condition::ThisAttached),
    };
    [
        Ability::Activated(attach),
        Ability::Activated(unattach),
        Ability::Static(not_creature),
    ]
}

/// CR 702.95a: "When this creature enters, if ... both are unpaired, you may
/// pair this creature with another unpaired creature you control" and
/// "Whenever another creature you control enters, if ... both are unpaired,
/// you may pair that creature with this creature."
fn soulbond() -> [Ability; 2] {
    let creature_you = |other: bool| ir::ObjectFilter {
        types: vec!["creature".into()],
        controller: ir::PlayerRel::You,
        other,
        unpaired: true,
        ..ir::ObjectFilter::default()
    };
    let mate = ir::Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        }),
        condition: Some(ir::Condition::ThisUnpaired),
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::ChoosePermanents {
                who: ir::PlayerRef::You,
                filter: creature_you(true),
                up_to: 1,
                remember: "soulbond".into(),
            },
            ir::Effect::Pair(ir::ObjectSet::One(ir::ObjectRef::Remembered(
                "soulbond".into(),
            ))),
        ]),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    });
    let joined = ir::Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(ir::ObjectFilter {
            types: vec!["creature".into()],
            controller: ir::PlayerRel::You,
            other: true,
            ..ir::ObjectFilter::default()
        }),
        condition: Some(ir::Condition::All(vec![
            ir::Condition::ThisUnpaired,
            ir::Condition::TriggeringMatches(creature_you(false)),
        ])),
        targets: Vec::new(),
        effect: ir::Effect::May(Box::new(ir::Effect::Pair(ir::ObjectSet::One(
            ir::ObjectRef::Triggering,
        )))),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    });
    [mate, joined]
}

/// CR 702.108a: "Whenever you cast a noncreature spell, this creature gets
/// +1/+1 until end of turn."
fn prowess() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter {
                not_types: vec!["creature".into()],
                ..ir::ObjectFilter::default()
            },
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: Quantity::Fixed(1),
            toughness: Quantity::Fixed(1),
        },
    })
}

/// CR 702.63a: "Vanishing N" means "This permanent enters with N time
/// counters on it", "At the beginning of your upkeep, if there is a time
/// counter on this permanent, remove a time counter from it" and "When the
/// last time counter is removed from this permanent, sacrifice it"; vanishing
/// without a number is just the two triggered abilities (CR 702.63b).
fn vanishing(n: Option<u32>) -> Vec<Ability> {
    let this = || ir::ObjectSet::One(ir::ObjectRef::This);
    let mut out = Vec::new();
    if let Some(n) = n {
        out.push(Ability::Replacement(ir::ReplacementAbility {
            event: ir::ReplaceEvent::WouldEnter(ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            }),
            instead: ir::Effect::EntersWithCounters {
                counter: ir::CounterKind::Time,
                amount: Quantity::Fixed(i64::from(n)),
            },
            condition: None,
        }));
    }
    out.push(Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::BeginningOf {
            step: ir::StepName::Upkeep,
            whose: ir::PlayerRel::You,
        },
        condition: Some(ir::Condition::AtLeast(
            Quantity::Expr(ir::QuantityExpr::CountersOn {
                what: ir::ObjectRef::This,
                counter: ir::CounterKind::Time,
            }),
            Quantity::Fixed(1),
        )),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::RemoveCounters {
            what: this(),
            counter: ir::CounterKind::Time,
            amount: Quantity::Fixed(1),
        },
    }));
    out.push(Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::LastCounterRemoved(ir::CounterKind::Time),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Sacrifice {
            who: ir::PlayerRef::You,
            what: this(),
        },
    }));
    out
}

/// CR 702.45a: "Whenever this creature blocks or becomes blocked, it gets
/// +N/+N until end of turn."
/// CR 702.58a: "This permanent enters with N +1/+1 counters on it" and
/// "Whenever another creature enters, if this permanent has a +1/+1 counter
/// on it, you may move a +1/+1 counter from this permanent onto that
/// creature" (the condition is checked again on resolution, CR 603.4).
fn graft(n: u32) -> [Ability; 2] {
    let plus = |what: ir::ObjectRef| (ir::ObjectSet::One(what), ir::CounterKind::PlusOne);
    let (this, counter) = plus(ir::ObjectRef::This);
    let (that, _) = plus(ir::ObjectRef::Triggering);
    [
        Ability::Replacement(ir::ReplacementAbility {
            event: ir::ReplaceEvent::WouldEnter(this_filter()),
            instead: ir::Effect::EntersWithCounters {
                counter,
                amount: Quantity::Fixed(i64::from(n)),
            },
            condition: None,
        }),
        Ability::Triggered(ir::TriggeredAbility {
            trigger: ir::Trigger::Enters(ir::ObjectFilter {
                types: vec!["creature".into()],
                other: true,
                ..ir::ObjectFilter::default()
            }),
            condition: Some(ir::Condition::AtLeast(
                Quantity::Expr(ir::QuantityExpr::CountersOn {
                    what: ir::ObjectRef::This,
                    counter,
                }),
                Quantity::Fixed(1),
            )),
            resolves_anyway: false,
            once_each_turn: false,
            one_or_more: false,
            targets: Vec::new(),
            effect: ir::Effect::May(Box::new(ir::Effect::Seq(vec![
                ir::Effect::RemoveCounters {
                    what: this,
                    counter,
                    amount: Quantity::Fixed(1),
                },
                ir::Effect::PutCounters {
                    what: that,
                    counter,
                    amount: Quantity::Fixed(1),
                },
            ]))),
        }),
    ]
}

/// CR 702.52a: "As long as you have at least N cards in your library, if
/// you would draw a card, you may instead mill N cards and return this card
/// from your graveyard to your hand" (only from the graveyard). Declining
/// draws the card; that draw carries this replacement as applied, so
/// another dredge card can still replace it (CR 616.1f).
fn dredge(n: u32) -> Ability {
    let n = Quantity::Fixed(i64::from(n));
    Ability::Replacement(ir::ReplacementAbility {
        event: ir::ReplaceEvent::WouldDraw {
            by: ir::PlayerRel::You,
            except_first_in_draw_step: false,
            from_graveyard: true,
        },
        instead: ir::Effect::IfDoes {
            who: ir::PlayerRef::You,
            action: Box::new(ir::Effect::Mill {
                who: ir::PlayerRef::You,
                count: n.clone(),
                remember: None,
            }),
            then: Box::new(ir::Effect::Move {
                what: ir::ObjectSet::One(ir::ObjectRef::This),
                to: ir::Destination::Hand,
                under_owners: false,
            }),
            otherwise: Some(Box::new(ir::Effect::Draw {
                who: ir::PlayerRef::You,
                amount: Quantity::Fixed(1),
            })),
        },
        // CR 702.52b: not with fewer than N cards in the library.
        condition: Some(ir::Condition::AtLeast(
            Quantity::Expr(ir::QuantityExpr::CardsInLibrary(ir::PlayerRef::You)),
            n,
        )),
    })
}

/// CR 702.105a: an intervening-if trigger on the attacked player's life
/// (checked again as it resolves, CR 603.4).
fn dethrone() -> Ability {
    let mut a = triggered(
        ir::Trigger::Attacks(this_filter()),
        ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        },
    );
    if let Ability::Triggered(t) = &mut a {
        t.condition = Some(ir::Condition::TriggeringPlayerMostLife);
    }
    a
}

/// CR 702.191a: an intervening-if cast trigger (CR 603.4) comparing the
/// mana spent to cast the spell (CR 601.2h) with this creature's power and
/// toughness.
fn increment() -> Ability {
    let spent = || Quantity::Expr(ir::QuantityExpr::ManaSpentToCast(ir::ObjectRef::Triggering));
    let above = |q: ir::QuantityExpr| {
        ir::Condition::AtLeast(
            spent(),
            Quantity::Expr(ir::QuantityExpr::Plus(Box::new(Quantity::Expr(q)), 1)),
        )
    };
    let mut a = triggered(
        ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter::default(),
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        },
    );
    if let Ability::Triggered(t) = &mut a {
        t.condition = Some(ir::Condition::All(vec![
            ir::Condition::AtLeast(
                Quantity::Expr(ir::QuantityExpr::Count(ir::ObjectFilter {
                    this: true,
                    types: vec!["creature".into()],
                    ..ir::ObjectFilter::default()
                })),
                Quantity::Fixed(1),
            ),
            ir::Condition::AnyOf(vec![
                above(ir::QuantityExpr::PowerOf(ir::ObjectRef::This)),
                above(ir::QuantityExpr::ToughnessOf(ir::ObjectRef::This)),
            ]),
        ]));
    }
    a
}

/// CR 702.39a, parsed from the rule's own wording so the target and the
/// optional "if you do" use the parser's shapes.
fn provoke() -> Option<Ability> {
    let p = kiln_cards::parse::parse_face(
        "whenever ~ attacks, you may have target creature defending player controls block ~ this combat if able. if you do, untap that creature.",
        "~",
        false,
    );
    p.complete()
        .then(|| p.abilities.into_iter().next())
        .flatten()
}

/// CR 702.68a: "Whenever this creature attacks and isn't blocked, it gets
/// +N/+0 until end of turn."
fn frenzy(n: u32) -> Ability {
    triggered(
        ir::Trigger::AttacksUnblocked(this_filter()),
        ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: Quantity::Fixed(i64::from(n)),
            toughness: Quantity::Fixed(0),
        },
    )
}

fn bushido(n: u32) -> Ability {
    let this = || ir::ObjectFilter {
        this: true,
        ..ir::ObjectFilter::default()
    };
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::AnyOf(vec![
            ir::Trigger::Blocks(this()),
            ir::Trigger::BecomesBlocked(this()),
        ]),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: Quantity::Fixed(i64::from(n)),
            toughness: Quantity::Fixed(i64::from(n)),
        },
    })
}

/// CR 702.116a: "Whenever this creature attacks, for each opponent other
/// than defending player, you may create a token that's a copy of this
/// creature that's tapped and attacking that player or a planeswalker they
/// control. If one or more tokens are created this way, exile the tokens at
/// end of combat."
fn myriad() -> Ability {
    let name = "myriad".to_owned();
    triggered(
        ir::Trigger::Attacks(this_filter()),
        ir::Effect::Seq(vec![
            ir::Effect::Myriad,
            ir::Effect::If {
                condition: ir::Condition::RememberedMatches {
                    name: name.clone(),
                    filter: ir::ObjectFilter::default(),
                },
                then: Box::new(ir::Effect::Delayed {
                    at: ir::Trigger::BeginningOf {
                        step: ir::StepName::EndOfCombat,
                        whose: ir::PlayerRel::Any,
                    },
                    effect: Box::new(ir::Effect::Exile {
                        what: ir::ObjectSet::One(ir::ObjectRef::Remembered(name)),
                        face_down: false,
                        remember: None,
                    }),
                    about: None,
                }),
                otherwise: None,
            },
        ]),
    )
}

/// CR 702.23a: "Whenever this creature becomes blocked, it gets +N/+N until
/// end of turn for each creature blocking it beyond the first." Counted as
/// it resolves (CR 702.23b).
fn rampage(n: u32) -> Ability {
    let bonus = || {
        Quantity::Expr(ir::QuantityExpr::Times(
            Box::new(Quantity::Expr(ir::QuantityExpr::Plus(
                Box::new(Quantity::Expr(ir::QuantityExpr::BlockingThis)),
                -1,
            ))),
            i64::from(n),
        ))
    };
    triggered(
        ir::Trigger::BecomesBlocked(this_filter()),
        ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: bonus(),
            toughness: bonus(),
        },
    )
}

/// CR 702.25a: "Whenever this creature becomes blocked by a creature
/// without flanking, the blocking creature gets -1/-1 until end of turn."
fn flanking() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::BecomesBlockedBy(ir::ObjectFilter {
            without_keyword: vec![ir::Keyword::Flanking],
            ..ir::ObjectFilter::default()
        }),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::Triggering),
            power: Quantity::Fixed(-1),
            toughness: Quantity::Fixed(-1),
        },
    })
}

/// CR 702.85a: "When you cast this spell, exile cards from the top of your
/// library until you exile a nonland card whose mana value is less than this
/// spell's mana value. You may cast that card without paying its mana cost
/// if the resulting spell's mana value is less than this spell's mana value.
/// Then put all cards exiled this way that weren't cast on the bottom of
/// your library in a random order."
fn cascade() -> Ability {
    let hit = || ir::ObjectSet::One(ir::ObjectRef::Remembered("cascade_hit".into()));
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            },
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::CascadeExile {
                hit: "cascade_hit".into(),
                all: "cascade_all".into(),
                max: None,
            },
            ir::Effect::If {
                condition: ir::Condition::RememberedMatches {
                    name: "cascade_hit".into(),
                    filter: ir::ObjectFilter::default(),
                },
                then: Box::new(ir::Effect::May(Box::new(ir::Effect::Cast {
                    what: hit(),
                    without_paying: true,
                }))),
                otherwise: None,
            },
            ir::Effect::BottomRandom(ir::ObjectSet::One(ir::ObjectRef::Remembered(
                "cascade_all".into(),
            ))),
        ]),
    })
}

/// CR 702.93a, 702.79a: "When this permanent is put into a graveyard from
/// the battlefield, if it had no [counter] counters on it, return it to the
/// battlefield under its owner's control with a [counter] counter on it."
fn return_with_counter(counter: ir::CounterKind) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Dies(ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        }),
        condition: Some(ir::Condition::HadNoCounters(counter)),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::ReturnWithCounter {
            // CR 400.7e: the card it became in the graveyard.
            what: ir::ObjectSet::One(ir::ObjectRef::Remembered("became".into())),
            counter,
        },
    })
}

/// CR 702.86a: "Whenever this creature attacks, defending player
/// sacrifices N permanents" (the attack trigger's player is the defender).
fn annihilator_trigger(n: u32) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Attacks(ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        }),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Sacrifice {
            who: ir::PlayerRef::Triggering,
            what: ir::ObjectSet::ChosenFrom {
                who: ir::PlayerRef::Triggering,
                zone: ir::ZoneName::Battlefield,
                filter: ir::ObjectFilter::default(),
                count: Quantity::Fixed(i64::from(n)),
            },
        },
    })
}

/// CR 702.83a: "Whenever a creature you control attacks alone, that
/// creature gets +1/+1 until end of turn."
fn exalted_trigger() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::AttacksAlone(ir::ObjectFilter {
            types: vec!["creature".into()],
            controller: ir::PlayerRel::You,
            ..ir::ObjectFilter::default()
        }),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::Triggering),
            power: Quantity::Fixed(1),
            toughness: Quantity::Fixed(1),
        },
    })
}

fn this_filter() -> ir::ObjectFilter {
    ir::ObjectFilter {
        this: true,
        ..ir::ObjectFilter::default()
    }
}

fn token_creature(
    p: i32,
    t: i32,
    colors: &str,
    subtypes: &[&str],
    types: &[&str],
    keywords: Vec<ir::Keyword>,
) -> ir::TokenSpec {
    ir::TokenSpec::Creature {
        power: p,
        toughness: t,
        colors: colors.into(),
        subtypes: subtypes.iter().map(|s| (*s).to_owned()).collect(),
        keywords,
        name: None,
        types: types.iter().map(|s| (*s).to_owned()).collect(),
        abilities: Vec::new(),
    }
}

fn create(token: ir::TokenSpec, n: u32, remember: Option<String>) -> ir::Effect {
    ir::Effect::CreateToken {
        token,
        count: Quantity::Fixed(i64::from(n)),
        controller: ir::PlayerRef::You,
        attacking: false,
        tapped: false,
        remember,
    }
}

fn triggered(trigger: ir::Trigger, effect: ir::Effect) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger,
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect,
    })
}

/// CR 702.84a: "[Cost]: Return this card from your graveyard to the
/// battlefield. It gains haste. Exile it at the beginning of the next end
/// step. If it would leave the battlefield, exile it instead of putting it
/// anywhere else. Activate only as a sorcery."
fn unearth(cost: Vec<CostPart>) -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::Move {
                what: ir::ObjectSet::One(ir::ObjectRef::This),
                to: ir::Destination::Battlefield,
                under_owners: false,
            },
            ir::Effect::Unearthed,
        ]),
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Graveyard),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.141a: "[Cost], Exile this card from your graveyard: For each
/// opponent, create a token that's a copy of this card that attacks that
/// opponent this turn if able. The tokens gain haste. Sacrifice them at the
/// beginning of the next end step. Activate only as a sorcery."
fn encore(mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::ExileSelf);
    let token = || ir::ObjectSet::One(ir::ObjectRef::Remembered("encore".into()));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::ForEachPlayer {
            players: ir::PlayerRel::Opponent,
            effect: Box::new(ir::Effect::Seq(vec![
                ir::Effect::CreateTokenCopy {
                    count: None,
                    controller: None,
                    of: ir::ObjectSet::One(ir::ObjectRef::This),
                    except: ir::CopyExcept::default(),
                    remember: Some("encore".into()),
                },
                ir::Effect::MustAttack {
                    what: token(),
                    player: ir::PlayerRef::Each,
                },
                ir::Effect::GainKeywordForever {
                    what: token(),
                    keyword: ir::Keyword::Haste,
                },
                ir::Effect::Delayed {
                    at: ir::Trigger::BeginningOf {
                        step: ir::StepName::End,
                        whose: ir::PlayerRel::Any,
                    },
                    effect: Box::new(ir::Effect::Sacrifice {
                        who: ir::PlayerRef::You,
                        what: token(),
                    }),
                    about: None,
                },
            ])),
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Graveyard),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.128a, 702.129a: "[Cost], Exile this card from your graveyard:
/// Create a token that's a copy of this card, except it's white (black and
/// 4/4 for eternalize), it has no mana cost, and it's a Zombie in addition
/// to its other types. Activate only as a sorcery."
fn embalm(mut cost: Vec<CostPart>, eternalize: bool) -> Ability {
    cost.push(CostPart::ExileSelf);
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::CreateTokenCopy {
            count: None,
            controller: None,
            of: ir::ObjectSet::One(ir::ObjectRef::This),
            except: ir::CopyExcept {
                subtypes: vec!["Zombie".into()],
                colors: Some(if eternalize { "B" } else { "W" }.into()),
                base_pt: eternalize.then_some([4, 4]),
                no_mana_cost: true,
                ..ir::CopyExcept::default()
            },
            remember: None,
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Graveyard),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.71a: "[Cost], Sacrifice this permanent: Search your library for a
/// creature card with the same mana value as this permanent and put it onto
/// the battlefield. Then shuffle your library. Activate only as a sorcery."
/// The mana value is the sacrificed permanent's last known one (CR 608.2h).
fn transfigure(mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::Sacrifice(ir::ObjectSet::One(ir::ObjectRef::This)));
    let mv = ir::Quantity::Expr(ir::QuantityExpr::ManaValueOf(ir::ObjectRef::This));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Search {
            who: ir::PlayerRef::You,
            filter: ir::ObjectFilter {
                types: vec!["creature".into()],
                ..ir::ObjectFilter::default()
            },
            count: ir::Quantity::Fixed(1),
            to: ir::Destination::Battlefield,
            reveal: false,
            max_mana_value: Some(mv.clone()),
            graveyard: false,
            rest_to: None,
            remember: None,
            up_to: false,
            different_names: false,
            min_mana_value: Some(mv),
            hold: false,
            split: None,
            library: None,
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: None,
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.135a: "When this permanent is put into a graveyard from the
/// battlefield, create N 1/1 white and black Spirit creature tokens with flying."
/// CR 702.37e, 116.2b: turning a face-down permanent face up for its morph
/// (or megamorph, disguise) cost is a special action; it works only while
/// the permanent is face down.
fn turn_face_up(cost: Vec<CostPart>, megamorph: bool) -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::TurnFaceUp { megamorph },
        timing: ir::Timing::SpecialAction,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: Some(ir::Condition::FaceDown),
        zone: None,
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.97a: "[Cost], Exile this card from your graveyard: Put a number of
/// +1/+1 counters equal to the power of the card you exiled on target
/// creature. Activate only as a sorcery."
fn scavenge(mut cost: Vec<CostPart>, power: i32) -> Ability {
    cost.push(CostPart::ExileSelf);
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                types: vec!["creature".into()],
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(i64::from(power.max(0))),
        },
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Graveyard),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.124j: "When this permanent enters, target player may search their
/// library for a card named [name], reveal it, put it into their hand, then
/// shuffle." Finding nothing is allowed (CR 701.23b), which is the "may".
fn partner_with(name: &str) -> Ability {
    let player = ir::PlayerRef::Target(0);
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(this_filter()),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Player(ir::PlayerRel::Any),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::Seq(vec![
            ir::Effect::Search {
                who: player.clone(),
                filter: ir::ObjectFilter {
                    named: Some(name.to_owned()),
                    ..ir::ObjectFilter::default()
                },
                count: Quantity::Fixed(1),
                to: ir::Destination::Hand,
                reveal: true,
                max_mana_value: None,
                graveyard: false,
                rest_to: None,
                remember: None,
                up_to: false,
                different_names: false,
                min_mana_value: None,
                hold: false,
                split: None,
                library: None,
            },
            ir::Effect::Shuffle(player),
        ]),
    })
}

/// "You may have this permanent enter with an additional +1/+1 counter on
/// it" (riot, unleash): chosen as it enters (CR 614.12) under `store`;
/// option 0 brings the counter (CR 614.1c), and `rider` follows.
fn enters_with_counter_choice(store: &str, options: [&str; 2], rider: Ability) -> [Ability; 3] {
    [
        Ability::AsEnters {
            choose: ir::ChoiceSpec::Named(options.iter().map(|s| (*s).to_owned()).collect()),
            store: store.into(),
        },
        Ability::Replacement(ir::ReplacementAbility {
            event: ir::ReplaceEvent::WouldEnter(this_filter()),
            instead: ir::Effect::EntersWithCounters {
                counter: ir::CounterKind::PlusOne,
                amount: Quantity::Fixed(1),
            },
            condition: Some(ir::Condition::ChoiceIn {
                store: store.into(),
                indices: vec![0],
            }),
        }),
        rider,
    ]
}

/// CR 702.54a: "If an opponent was dealt damage this turn, this permanent
/// enters with N +1/+1 counters on it."
fn bloodthirst(n: u32) -> Ability {
    Ability::Replacement(ir::ReplacementAbility {
        event: ir::ReplaceEvent::WouldEnter(this_filter()),
        instead: ir::Effect::EntersWithCounters {
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(i64::from(n)),
        },
        condition: Some(ir::Condition::OpponentDealtDamageThisTurn),
    })
}

/// CR 702.91a: "Whenever this creature attacks, each other attacking
/// creature gets +1/+0 until end of turn."
fn battle_cry() -> Ability {
    triggered(
        ir::Trigger::Attacks(this_filter()),
        ir::Effect::Pump {
            what: ir::ObjectSet::All(ir::ObjectFilter {
                types: vec!["creature".into()],
                attacking: true,
                other: true,
                ..ir::ObjectFilter::default()
            }),
            power: Quantity::Fixed(1),
            toughness: Quantity::Fixed(0),
        },
    )
}

/// CR 702.101a: "Whenever you cast a spell, you may pay {W/B}. If you do,
/// each opponent loses 1 life and you gain life equal to the total life lost
/// this way." Each instance triggers separately (CR 702.101b).
fn extort() -> Ability {
    triggered(
        ir::Trigger::Cast {
            by: ir::PlayerRel::You,
            spell: ir::ObjectFilter::default(),
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        },
        ir::Effect::IfDoes {
            who: ir::PlayerRef::You,
            action: Box::new(ir::Effect::Pay {
                who: ir::PlayerRef::You,
                cost: vec![CostPart::Mana("{W/B}".into())],
            }),
            then: Box::new(ir::Effect::Seq(vec![
                ir::Effect::ForEachPlayer {
                    players: ir::PlayerRel::Opponent,
                    effect: Box::new(ir::Effect::LoseLife {
                        who: ir::PlayerRef::Each,
                        amount: Quantity::Fixed(1),
                    }),
                },
                ir::Effect::GainLife {
                    who: ir::PlayerRef::You,
                    amount: Quantity::Expr(ir::QuantityExpr::Var("life_lost".into())),
                },
            ])),
            otherwise: None,
        },
    )
}

fn afterlife(n: u32) -> Ability {
    triggered(
        ir::Trigger::Dies(this_filter()),
        create(
            token_creature(1, 1, "WB", &["Spirit"], &[], vec![ir::Keyword::Flying]),
            n,
            None,
        ),
    )
}

/// CR 702.32a: "This permanent enters with N fade counters on it" and "At
/// the beginning of your upkeep, remove a fade counter from this permanent.
/// If you can't, sacrifice the permanent."
fn fading(n: u32) -> Vec<Ability> {
    let this = || ir::ObjectSet::One(ir::ObjectRef::This);
    vec![
        Ability::Replacement(ir::ReplacementAbility {
            event: ir::ReplaceEvent::WouldEnter(this_filter()),
            instead: ir::Effect::EntersWithCounters {
                counter: ir::CounterKind::Fade,
                amount: Quantity::Fixed(i64::from(n)),
            },
            condition: None,
        }),
        triggered(
            ir::Trigger::BeginningOf {
                step: ir::StepName::Upkeep,
                whose: ir::PlayerRel::You,
            },
            ir::Effect::If {
                condition: ir::Condition::AtLeast(
                    Quantity::Expr(ir::QuantityExpr::CountersOn {
                        what: ir::ObjectRef::This,
                        counter: ir::CounterKind::Fade,
                    }),
                    Quantity::Fixed(1),
                ),
                then: Box::new(ir::Effect::RemoveCounters {
                    what: this(),
                    counter: ir::CounterKind::Fade,
                    amount: Quantity::Fixed(1),
                }),
                otherwise: Some(Box::new(ir::Effect::Sacrifice {
                    who: ir::PlayerRef::You,
                    what: this(),
                })),
            },
        ),
    ]
}

/// CR 702.121a: "Whenever this creature attacks, it gets +1/+1 until end
/// of turn for each opponent you attacked with a creature this combat"
/// (counted as it resolves, every attacker declared by then).
fn melee() -> Ability {
    let n = || Quantity::Expr(ir::QuantityExpr::OpponentsAttackedThisCombat);
    triggered(
        ir::Trigger::Attacks(this_filter()),
        ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: n(),
            toughness: n(),
        },
    )
}

/// CR 702.154a: enlist's triggered ability, "when you do, this creature
/// gets +X/+0 until end of turn, where X is the tapped creature's power"
/// (the tapped creature is the triggering object).
fn enlist() -> Ability {
    triggered(
        ir::Trigger::Enlisted,
        ir::Effect::Pump {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            power: Quantity::Expr(ir::QuantityExpr::PowerOf(ir::ObjectRef::Triggering)),
            toughness: Quantity::Fixed(0),
        },
    )
}

/// CR 702.110a-b: "When this creature enters, you may sacrifice a
/// creature"; sacrificing one as it resolves is exploiting it.
fn exploit() -> Ability {
    triggered(
        ir::Trigger::Enters(this_filter()),
        ir::Effect::IfDoes {
            who: ir::PlayerRef::You,
            action: Box::new(ir::Effect::Sacrifice {
                who: ir::PlayerRef::You,
                what: ir::ObjectSet::ChosenFrom {
                    who: ir::PlayerRef::You,
                    zone: ir::ZoneName::Battlefield,
                    filter: ir::ObjectFilter {
                        types: vec!["creature".into()],
                        ..ir::ObjectFilter::default()
                    },
                    count: Quantity::Fixed(1),
                },
            }),
            then: Box::new(ir::Effect::Exploited),
            otherwise: None,
        },
    )
}

/// CR 702.130a: "Whenever this creature becomes blocked, defending player
/// loses N life."
fn afflict(n: u32) -> Ability {
    triggered(
        ir::Trigger::BecomesBlocked(this_filter()),
        ir::Effect::LoseLife {
            who: ir::PlayerRef::Defending,
            amount: Quantity::Fixed(i64::from(n)),
        },
    )
}

/// CR 702.149a: "Whenever this creature and at least one other creature
/// with power greater than this creature's power attack, put a +1/+1
/// counter on this creature."
fn training() -> Ability {
    // The other attacker is part of the trigger event, not an intervening
    // "if": attackers are declared at once (CR 508.1), so it is looked for
    // as the ability triggers, and the ability doesn't trigger without one.
    // A keyword's expanded trigger isn't rechecked as it resolves (that's
    // only for a printed intervening "if", CR 603.4), so the counter is put
    // even if the bigger attacker has left by then.
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Attacks(this_filter()),
        condition: Some(ir::Condition::AtLeast(
            Quantity::Expr(ir::QuantityExpr::Count(ir::ObjectFilter {
                types: vec!["creature".into()],
                attacking: true,
                other: true,
                power_greater_than_this: true,
                ..ir::ObjectFilter::default()
            })),
            Quantity::Fixed(1),
        )),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        },
    })
}

/// CR 702.163a: "When this Equipment enters, create a 2/2 red Rebel
/// creature token, then attach this Equipment to it."
fn for_mirrodin() -> Ability {
    let rebel = "rebel".to_owned();
    triggered(
        ir::Trigger::Enters(this_filter()),
        ir::Effect::Seq(vec![
            ir::Effect::CreateToken {
                token: token_creature(2, 2, "R", &["Rebel"], &[], Vec::new()),
                count: Quantity::Fixed(1),
                controller: ir::PlayerRef::You,
                attacking: false,
                tapped: false,
                remember: Some(rebel.clone()),
            },
            ir::Effect::Attach {
                what: None,
                to: ir::ObjectRef::Remembered(rebel),
                bound: false,
            },
        ]),
    )
}

/// CR 702.77a: "[Cost], Discard this card: Put N +1/+1 counters on target
/// creature", from the hand.
fn reinforce(n: u32, mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::Discard(ir::DiscardSpec::Chosen {
        count: Quantity::Fixed(1),
        filter: this_filter(),
    }));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                types: vec!["creature".into()],
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(i64::from(n)),
        },
        timing: ir::Timing::Any,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.165a: "When this creature enters, put N +1/+1 counters on target
/// creature. If that's another creature, it also gains the non-backup
/// abilities of this creature printed below this one until end of turn."
fn backup(n: u32, below: &[Ability]) -> Ability {
    let gains: Vec<ir::Effect> = below
        .iter()
        .filter(|a| !matches!(a, Ability::Keyword(ir::Keyword::Backup(_))))
        .map(|a| match a {
            Ability::Keyword(k) => ir::Effect::GainKeyword {
                what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
                keyword: k.clone(),
            },
            _ => ir::Effect::GainAbility {
                what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
                ability: Box::new(a.clone()),
                permanent: false,
            },
        })
        .collect();
    let counters = ir::Effect::PutCounters {
        what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
        counter: ir::CounterKind::PlusOne,
        amount: Quantity::Fixed(i64::from(n)),
    };
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(this_filter()),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                types: vec!["creature".into()],
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: if gains.is_empty() {
            counters
        } else {
            ir::Effect::Seq(vec![
                counters,
                ir::Effect::If {
                    condition: ir::Condition::TargetMatches {
                        target: 0,
                        filter: ir::ObjectFilter {
                            other: true,
                            ..ir::ObjectFilter::default()
                        },
                    },
                    then: Box::new(ir::Effect::Seq(gains)),
                    otherwise: None,
                },
            ])
        },
    })
}

/// CR 702.115a: "Whenever this creature deals combat damage to a player,
/// that player exiles the top card of their library."
fn ingest() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: false,
            what: this_filter(),
            to: ir::PlayerRel::Any,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Exile {
            what: ir::ObjectSet::TopOfLibrary {
                owner: ir::PlayerRef::Triggering,
                count: Quantity::Fixed(1),
            },
            face_down: false,
            remember: None,
        },
    })
}

/// CR 702.112a: "When this creature deals combat damage to a player, if it
/// isn't renowned, put N +1/+1 counters on it and it becomes renowned."
fn renown(n: u32) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: false,
            what: this_filter(),
            to: ir::PlayerRel::Any,
        },
        condition: Some(ir::Condition::Not(Box::new(ir::Condition::Designated(
            ir::Designation::Renowned,
        )))),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::PutCounters {
                what: ir::ObjectSet::One(ir::ObjectRef::This),
                counter: ir::CounterKind::PlusOne,
                amount: Quantity::Fixed(i64::from(n)),
            },
            ir::Effect::Designate(ir::Designation::Renowned),
        ]),
    })
}

/// CR 702.181a: "Whenever this creature attacks, create N 1/1 red Warrior
/// creature tokens. Those tokens enter tapped and attacking. Sacrifice them
/// at the beginning of the next end step."
fn mobilize(n: u32) -> Ability {
    let token = "token".to_owned();
    triggered(
        ir::Trigger::Attacks(this_filter()),
        ir::Effect::Seq(vec![
            ir::Effect::CreateToken {
                token: token_creature(1, 1, "R", &["Warrior"], &[], Vec::new()),
                count: Quantity::Fixed(i64::from(n)),
                controller: ir::PlayerRef::You,
                attacking: true,
                tapped: true,
                remember: Some(token.clone()),
            },
            ir::Effect::Delayed {
                at: ir::Trigger::BeginningOf {
                    step: ir::StepName::End,
                    whose: ir::PlayerRel::Any,
                },
                effect: Box::new(ir::Effect::Sacrifice {
                    who: ir::PlayerRef::You,
                    what: ir::ObjectSet::One(ir::ObjectRef::Remembered(token)),
                }),
                about: None,
            },
        ]),
    )
}

/// CR 702.100a: "Whenever a creature you control enters, if that creature's
/// power is greater than this creature's power and/or that creature's
/// toughness is greater than this creature's toughness, put a +1/+1 counter
/// on this creature."
fn evolve() -> Ability {
    let greater = |stat: fn(ir::ObjectRef) -> ir::QuantityExpr| {
        ir::Condition::AtLeast(
            Quantity::Expr(stat(ir::ObjectRef::Triggering)),
            Quantity::Expr(ir::QuantityExpr::Plus(
                Box::new(Quantity::Expr(stat(ir::ObjectRef::This))),
                1,
            )),
        )
    };
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(ir::ObjectFilter {
            types: vec!["creature".into()],
            controller: ir::PlayerRel::You,
            ..ir::ObjectFilter::default()
        }),
        condition: Some(ir::Condition::AnyOf(vec![
            greater(ir::QuantityExpr::PowerOf),
            greater(ir::QuantityExpr::ToughnessOf),
        ])),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::This),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        },
    })
}

/// CR 702.134a: "Whenever this creature attacks, put a +1/+1 counter on
/// target attacking creature with power less than this creature's power."
fn mentor() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Attacks(this_filter()),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                types: vec!["creature".into()],
                attacking: true,
                power_less_than_this: true,
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::PutCounters {
            what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
            counter: ir::CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        },
    })
}

/// CR 702.123a: "When this permanent enters, you may put N +1/+1 counters on
/// it. If you don't, create N 1/1 colorless Servo artifact creature tokens."
fn fabricate(n: u32) -> Ability {
    triggered(
        ir::Trigger::Enters(this_filter()),
        ir::Effect::IfDoes {
            who: ir::PlayerRef::You,
            action: Box::new(ir::Effect::PutCounters {
                what: ir::ObjectSet::One(ir::ObjectRef::This),
                counter: ir::CounterKind::PlusOne,
                amount: Quantity::Fixed(i64::from(n)),
            }),
            then: Box::new(ir::Effect::Seq(Vec::new())),
            otherwise: Some(Box::new(create(
                token_creature(1, 1, "", &["Servo"], &["artifact"], Vec::new()),
                n,
                None,
            ))),
        },
    )
}

/// CR 702.62a: "If you could begin to cast this card by putting it onto the
/// stack from your hand, you may pay [cost] and exile it with N time counters
/// on it. This action doesn't use the stack." (CR 116.2f.)
fn suspend(time: u32, cost: Vec<CostPart>, any_time: bool) -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::SuspendThis(time),
        timing: if any_time {
            ir::Timing::SpecialAction
        } else {
            ir::Timing::SpecialActionSorcery
        },
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.49a: "[Cost], Reveal this card from your hand, Return an unblocked
/// attacking creature you control to its owner's hand: Put this card onto
/// the battlefield from your hand tapped and attacking."
fn ninjutsu(mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::ReturnToHand {
        what: ir::ObjectFilter {
            types: vec!["creature".into()],
            unblocked: true,
            ..ir::ObjectFilter::default()
        },
        count: 1,
    });
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Ninjutsu,
        timing: ir::Timing::Any,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.170a-b: "Any time you have priority during your main phase while
/// the stack is empty, you may exile this card from your hand and pay
/// [cost]" (a special action, CR 116.2k).
fn plot(cost: Vec<CostPart>) -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::PlotThis,
        timing: ir::Timing::SpecialActionSorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.143a-b: "Any time a player has priority during their turn, that
/// player may pay {2} and exile a card with foretell from their hand face
/// down" (a special action, CR 116.2h).
fn foretell() -> Ability {
    Ability::Activated(ir::ActivatedAbility {
        cost: vec![CostPart::Mana("{2}".into())],
        targets: Vec::new(),
        effect: ir::Effect::ForetellThis,
        timing: ir::Timing::SpecialAction,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: Some(ir::Condition::YourTurn),
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.43a: "This permanent enters with N +1/+1 counters on it" and "When
/// this permanent is put into a graveyard from the battlefield, you may put a
/// +1/+1 counter on target artifact creature for each +1/+1 counter on this
/// permanent" (its last known counters, CR 603.10a).
fn modular(n: u32) -> [Ability; 2] {
    [
        Ability::Replacement(ir::ReplacementAbility {
            event: ir::ReplaceEvent::WouldEnter(this_filter()),
            instead: ir::Effect::EntersWithCounters {
                counter: ir::CounterKind::PlusOne,
                amount: Quantity::Fixed(i64::from(n)),
            },
            condition: None,
        }),
        Ability::Triggered(ir::TriggeredAbility {
            trigger: ir::Trigger::Dies(this_filter()),
            condition: None,
            resolves_anyway: false,
            once_each_turn: false,
            one_or_more: false,
            targets: vec![ir::TargetSpec {
                what: ir::TargetKind::Object(ir::ObjectFilter {
                    // An artifact creature: both types.
                    types: vec!["creature".into()],
                    any_of: vec![ir::ObjectFilter {
                        types: vec!["artifact".into()],
                        ..ir::ObjectFilter::default()
                    }],
                    ..ir::ObjectFilter::default()
                }),
                up_to: None,
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            }],
            effect: ir::Effect::May(Box::new(ir::Effect::PutCounters {
                what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
                counter: ir::CounterKind::PlusOne,
                amount: Quantity::Expr(ir::QuantityExpr::CountersOn {
                    what: ir::ObjectRef::This,
                    counter: ir::CounterKind::PlusOne,
                }),
            })),
        }),
    ]
}

/// CR 702.175a: "When this permanent enters, if its offspring cost was paid,
/// create a token that's a copy of it, except it's 1/1."
fn offspring() -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(this_filter()),
        condition: Some(ir::Condition::Kicked),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::CreateTokenCopy {
            count: None,
            controller: None,
            of: ir::ObjectSet::One(ir::ObjectRef::This),
            except: ir::CopyExcept {
                base_pt: Some([1, 1]),
                ..ir::CopyExcept::default()
            },
            remember: None,
        },
    })
}

/// CR 702.157a: "When this creature enters, if its squad cost was paid,
/// create a token that's a copy of it for each time its squad cost was paid."
fn squad() -> Ability {
    let paid = ir::Quantity::Expr(ir::QuantityExpr::SquadPaid);
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Enters(this_filter()),
        condition: Some(ir::Condition::AtLeast(paid.clone(), ir::Quantity::Fixed(1))),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::CreateTokenCopy {
            count: Some(paid),
            controller: None,
            of: ir::ObjectSet::One(ir::ObjectRef::This),
            except: ir::CopyExcept::default(),
            remember: None,
        },
    })
}

/// CR 702.46a: "When this permanent is put into a graveyard from the
/// battlefield, you may return target Spirit card with mana value N or less
/// from your graveyard to your hand."
fn soulshift(n: u32) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::Dies(this_filter()),
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: vec![ir::TargetSpec {
            what: ir::TargetKind::Object(ir::ObjectFilter {
                subtypes: vec!["Spirit".into()],
                zone: Some(ir::ZoneName::Graveyard),
                owner: ir::PlayerRel::You,
                max_mana_value: Some(n),
                ..ir::ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }],
        effect: ir::Effect::May(Box::new(ir::Effect::Move {
            what: ir::ObjectSet::One(ir::ObjectRef::Target(0)),
            to: ir::Destination::Hand,
            under_owners: false,
        })),
    })
}

/// CR 702.30a: "At the beginning of your upkeep, if this permanent came under
/// your control since the beginning of your last upkeep, sacrifice it unless
/// you pay [cost]."
fn echo(cost: Vec<CostPart>) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::BeginningOf {
            step: ir::StepName::Upkeep,
            whose: ir::PlayerRel::You,
        },
        condition: Some(ir::Condition::CameUnderControlSinceLastUpkeep),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Unless {
            payer: ir::PlayerRef::You,
            cost,
            effect: Box::new(ir::Effect::Sacrifice {
                who: ir::PlayerRef::You,
                what: ir::ObjectSet::One(ir::ObjectRef::This),
            }),
        },
    })
}

/// CR 702.92a: "When this Equipment enters, create a 0/0 black Phyrexian Germ
/// creature token, then attach this Equipment to it."
fn living_weapon() -> Ability {
    triggered(
        ir::Trigger::Enters(this_filter()),
        ir::Effect::Seq(vec![
            create(
                token_creature(0, 0, "B", &["Phyrexian", "Germ"], &[], Vec::new()),
                1,
                Some("germ".into()),
            ),
            ir::Effect::Attach {
                what: None,
                to: ir::ObjectRef::Remembered("germ".into()),
                bound: false,
            },
        ]),
    )
}

/// CR 702.182a: "When this Equipment enters, create a 1/1 colorless Hero
/// creature token, then attach this Equipment to it."
fn job_select() -> Ability {
    triggered(
        ir::Trigger::Enters(this_filter()),
        ir::Effect::Seq(vec![
            create(
                token_creature(1, 1, "", &["Hero"], &[], Vec::new()),
                1,
                Some("hero".into()),
            ),
            ir::Effect::Attach {
                what: None,
                to: ir::ObjectRef::Remembered("hero".into()),
                bound: false,
            },
        ]),
    )
}

/// CR 702.29e: "[Cost], Discard this card: Search your library for a [type]
/// card, reveal it, put it into your hand, then shuffle", from the hand.
fn typecycling(mut cost: Vec<CostPart>, filter: ir::ObjectFilter) -> Ability {
    cost.push(CostPart::Discard(ir::DiscardSpec::Chosen {
        count: Quantity::Fixed(1),
        filter: ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        },
    }));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::Search {
                who: ir::PlayerRef::You,
                filter,
                count: Quantity::Fixed(1),
                to: ir::Destination::Hand,
                reveal: true,
                max_mana_value: None,
                graveyard: false,
                rest_to: None,
                remember: None,
                up_to: false,
                different_names: false,
                min_mana_value: None,
                hold: false,
                split: None,
                library: None,
            },
            ir::Effect::Shuffle(ir::PlayerRef::You),
        ]),
        timing: ir::Timing::Any,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.53a: "[Cost], Discard this card: Search your library for a card
/// with the same mana value as the discarded card, reveal that card, and
/// put it into your hand. Then shuffle. Activate only as a sorcery." In
/// the hand the card's mana value is its printed one (CR 202.3).
fn transmute(mut cost: Vec<CostPart>, mana_value: u32) -> Ability {
    cost.push(CostPart::Discard(ir::DiscardSpec::Chosen {
        count: Quantity::Fixed(1),
        filter: ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        },
    }));
    let mv = || Quantity::Fixed(i64::from(mana_value));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::Search {
                who: ir::PlayerRef::You,
                filter: ir::ObjectFilter::default(),
                count: Quantity::Fixed(1),
                to: ir::Destination::Hand,
                reveal: true,
                max_mana_value: Some(mv()),
                graveyard: false,
                rest_to: None,
                remember: None,
                up_to: false,
                different_names: false,
                min_mana_value: Some(mv()),
                hold: false,
                split: None,
                library: None,
            },
            ir::Effect::Shuffle(ir::PlayerRef::You),
        ]),
        timing: ir::Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 702.29a: "[Cost], Discard this card: Draw a card", from the hand.
/// Whether ability `i` of `def` is its cycling or typecycling ability
/// (CR 702.29a, 702.29e-f).
pub(crate) fn is_cycling_ability(def: &CardDef, i: u8) -> bool {
    let Some(a) = def.abilities.get(usize::from(i)) else {
        return false;
    };
    def.abilities.iter().any(|k| match k {
        Ability::Keyword(ir::Keyword::Cycling(c)) => *a == cycling(c.clone()),
        Ability::Keyword(ir::Keyword::Typecycling { cost, filter }) => {
            *a == typecycling(cost.clone(), filter.clone())
        }
        _ => false,
    })
}

fn cycling(mut cost: Vec<CostPart>) -> Ability {
    cost.push(CostPart::Discard(ir::DiscardSpec::Chosen {
        count: Quantity::Fixed(1),
        filter: ir::ObjectFilter {
            this: true,
            ..ir::ObjectFilter::default()
        },
    }));
    Ability::Activated(ir::ActivatedAbility {
        cost,
        targets: Vec::new(),
        effect: ir::Effect::Draw {
            who: ir::PlayerRef::You,
            amount: Quantity::Fixed(1),
        },
        timing: ir::Timing::Any,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: Some(ir::ZoneName::Hand),
        cost_reduction: None,
        x_min: None,
    })
}

/// CR 310.11b: a Siege's intrinsic "defeated" trigger.
fn siege() -> Ability {
    let this = || ir::ObjectSet::One(ir::ObjectRef::This);
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::LastCounterRemoved(ir::CounterKind::Defense),
        condition: None,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::Exile {
                what: this(),
                remember: None,
                face_down: false,
            },
            ir::Effect::May(Box::new(ir::Effect::CastTransformed(this()))),
        ]),
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    })
}

/// CR 702.21a: "Whenever this permanent becomes the target of a spell or
/// ability an opponent controls, counter that spell or ability unless that
/// player pays [cost]."
fn ward(cost: Vec<CostPart>) -> Ability {
    Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::BecomesTarget {
            by: ir::PlayerRel::Opponent,
            what: ir::ObjectFilter {
                this: true,
                ..ir::ObjectFilter::default()
            },
            spell_only: false,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Unless {
            payer: ir::PlayerRef::Triggering,
            cost,
            effect: Box::new(ir::Effect::Counter(ir::ObjectSet::One(
                ir::ObjectRef::Triggering,
            ))),
        },
    })
}

/// CR 702.24a: "At the beginning of your upkeep, if this permanent is on the
/// battlefield, put an age counter on this permanent. Then you may pay
/// [cost] for each age counter on it. If you don't, sacrifice it."
fn cumulative_upkeep(cost: &[CostPart]) -> Result<Ability, String> {
    let per_counter = ir::Quantity::Expr(ir::QuantityExpr::CountersOn {
        what: ir::ObjectRef::This,
        counter: ir::CounterKind::Age,
    });
    let cost = cost
        .iter()
        .map(|p| match p {
            CostPart::Mana(m) => Ok(CostPart::ManaRepeated {
                mana: m.clone(),
                times: per_counter.clone(),
            }),
            // "Pay 1 life" for each age counter (CR 702.24a, 119.4).
            CostPart::PayLife(Quantity::Fixed(n)) => Ok(CostPart::PayLife(Quantity::Expr(
                ir::QuantityExpr::Times(Box::new(per_counter.clone()), *n),
            ))),
            _ => Err("cumulative upkeep with a non-mana cost".to_owned()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let this = || ir::ObjectSet::One(ir::ObjectRef::This);
    Ok(Ability::Triggered(ir::TriggeredAbility {
        trigger: ir::Trigger::BeginningOf {
            step: ir::StepName::Upkeep,
            whose: ir::PlayerRel::You,
        },
        condition: None,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
        targets: Vec::new(),
        effect: ir::Effect::Seq(vec![
            ir::Effect::PutCounters {
                what: this(),
                counter: ir::CounterKind::Age,
                amount: Quantity::Fixed(1),
            },
            ir::Effect::Unless {
                payer: ir::PlayerRef::You,
                cost,
                effect: Box::new(ir::Effect::Sacrifice {
                    who: ir::PlayerRef::You,
                    what: this(),
                }),
            },
        ]),
    }))
}

/// A token's definition (CR 111.4, 111.10).
pub fn token_def(spec: &ir::TokenSpec) -> Result<CardDef, Unsupported> {
    let sacrifice_this = || CostPart::Sacrifice(ir::ObjectSet::One(ir::ObjectRef::This));
    let activated = |cost: Vec<CostPart>, effect: ir::Effect| {
        Ability::Activated(ActivatedAbility {
            cost,
            targets: Vec::new(),
            effect,
            timing: ir::Timing::Any,
            once_per_turn: false,
            max_per_turn: 0,
            power_up: false,
            condition: None,
            zone: None,
            cost_reduction: None,
            x_min: None,
        })
    };
    let (ch, abilities) = match spec {
        // CR 111.10j–r: colorless Aura Role enchantment tokens with enchant
        // creature; their abilities come from the parser.
        ir::TokenSpec::Predefined(name) if name.ends_with(" Role") => {
            let short = name.trim_end_matches(" Role");
            let text = match short {
                "Cursed" => "enchanted creature has base power and toughness 1/1.",
                "Monster" => "enchanted creature gets +1/+1 and has trample.",
                "Royal" => "enchanted creature gets +1/+1 and has ward {1}.",
                "Sorcerer" => {
                    "enchanted creature gets +1/+1 and has \"whenever this creature attacks, scry 1.\""
                }
                "Virtuous" => "enchanted creature gets +1/+1 for each enchantment you control.",
                "Wicked" => {
                    "enchanted creature gets +1/+1.\nwhen ~ is put into a graveyard from the battlefield, each opponent loses 1 life."
                }
                "Young Hero" => {
                    "enchanted creature has \"whenever this creature attacks, if its toughness is 3 or less, put a +1/+1 counter on it.\""
                }
                _ => "",
            };
            let parsed =
                kiln_cards::parse::parse_face(&format!("enchant creature\n{text}"), short, false);
            if text.is_empty() || !parsed.complete() {
                return Err(Unsupported {
                    name: name.clone(),
                    reason: "Role token the engine doesn't define yet".into(),
                });
            }
            (
                synthetic(short, None, "Enchantment — Aura Role", None),
                parsed.abilities,
            )
        }
        ir::TokenSpec::Predefined(name) => {
            let ability = match name.as_str() {
                // CR 111.10a
                "Treasure" => activated(
                    vec![CostPart::Tap, sacrifice_this()],
                    ir::Effect::AddMana {
                        mana: ManaSpec::AnyColor(Quantity::Fixed(1)),
                        spend_only_on: None,
                        for_abilities: false,
                        also_abilities: false,
                        uncounterable: false,
                        to: None,
                        keep_until_end_of_turn: false,
                    },
                ),
                // CR 111.10c
                "Gold" => activated(
                    vec![sacrifice_this()],
                    ir::Effect::AddMana {
                        mana: ManaSpec::AnyColor(Quantity::Fixed(1)),
                        spend_only_on: None,
                        for_abilities: false,
                        also_abilities: false,
                        uncounterable: false,
                        to: None,
                        keep_until_end_of_turn: false,
                    },
                ),
                // CR 111.10b
                "Food" => activated(
                    vec![
                        CostPart::Mana("{2}".into()),
                        CostPart::Tap,
                        sacrifice_this(),
                    ],
                    ir::Effect::GainLife {
                        who: ir::PlayerRef::You,
                        amount: Quantity::Fixed(3),
                    },
                ),
                // CR 111.10h: the mana can't be spent to cast a nonartifact
                // spell (a restriction on spells only, so the filter is in
                // the stack zone; abilities may spend it).
                "Powerstone" => activated(
                    vec![CostPart::Tap],
                    ir::Effect::AddMana {
                        mana: ManaSpec::Colorless(Quantity::Fixed(1)),
                        spend_only_on: Some(ir::ObjectFilter {
                            types: vec!["artifact".into()],
                            zone: Some(ir::ZoneName::Stack),
                            ..ir::ObjectFilter::default()
                        }),
                        for_abilities: false,
                        also_abilities: false,
                        uncounterable: false,
                        to: None,
                        keep_until_end_of_turn: false,
                    },
                ),
                // CR 111.10u
                "Lander" => activated(
                    vec![
                        CostPart::Mana("{2}".into()),
                        CostPart::Tap,
                        sacrifice_this(),
                    ],
                    // The same IR the parser gives "search your library for a
                    // basic land card, put it onto the battlefield tapped,
                    // then shuffle".
                    serde_json::from_str(
                        r#"{"seq":[{"search":{"who":"you","filter":{"types":["land"],"supertypes":["basic"]},"count":1,"to":"battlefield_tapped","reveal":false}},{"shuffle":"you"}]}"#,
                    )
                    .unwrap_or_else(|e| unreachable!("the Lander token's ability: {e}")),
                ),
                // CR 111.10g
                "Blood" => activated(
                    vec![
                        CostPart::Mana("{1}".into()),
                        CostPart::Tap,
                        CostPart::Discard(ir::DiscardSpec::Chosen {
                            count: Quantity::Fixed(1),
                            filter: ir::ObjectFilter::default(),
                        }),
                        sacrifice_this(),
                    ],
                    ir::Effect::Draw {
                        who: ir::PlayerRef::You,
                        amount: Quantity::Fixed(1),
                    },
                ),
                // CR 111.10f
                "Clue" => activated(
                    vec![CostPart::Mana("{2}".into()), sacrifice_this()],
                    ir::Effect::Draw {
                        who: ir::PlayerRef::You,
                        amount: Quantity::Fixed(1),
                    },
                ),
                other => {
                    return Err(Unsupported {
                        name: other.to_owned(),
                        reason: "predefined token the engine doesn't define yet".into(),
                    });
                }
            };
            (
                synthetic(name, None, &format!("Artifact — {name}"), None),
                vec![ability],
            )
        }
        ir::TokenSpec::Creature {
            power,
            toughness,
            colors,
            subtypes,
            keywords,
            name,
            types,
            abilities,
        } => {
            let subtypes_text = subtypes.join(" ");
            let name = name
                .clone()
                .unwrap_or_else(|| format!("{subtypes_text} Token"));
            // The IR's type words are lowercase ("artifact"); a type line
            // names them capitalized ("Artifact Creature — Construct").
            let mut type_words: Vec<String> = types
                .iter()
                .map(|t| {
                    let mut ch = t.chars();
                    ch.next()
                        .map(|f| f.to_uppercase().chain(ch).collect())
                        .unwrap_or_default()
                })
                .collect();
            type_words.push("Creature".into());
            let mut ch = synthetic(
                &name,
                None,
                &format!("{} — {subtypes_text}", type_words.join(" ")),
                Some((*power, *toughness)),
            );
            ch.colors = colors.parse().unwrap_or(Colors::COLORLESS);
            let mut all: Vec<Ability> = keywords.iter().cloned().map(Ability::Keyword).collect();
            all.extend(abilities.iter().cloned());
            (ch, all)
        }
    };
    let mut def = CardDef::new(ch, abilities)?;
    def.token = true;
    Ok(def)
}

impl CardPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a definition (or returns the existing id for that name).
    /// Also adds definitions for the tokens the card can create. A token the
    /// engine can't define makes the card unsupported, so callers building
    /// pools from real cards should use [`CardPool::try_add`].
    pub fn add(&mut self, def: CardDef) -> DefId {
        self.try_add(def).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Adds a definition and the tokens it can create (or returns the
    /// existing id for that name).
    pub fn try_add(&mut self, def: CardDef) -> Result<DefId, Unsupported> {
        if let Some(id) = self.by_name.get(&def.name) {
            return Ok(*id);
        }
        // Both faces' tokens, granted abilities and emblems (a back face's
        // reflexive trigger, Ajani, Nacatl Avenger; CR 712.8).
        let both: Vec<Ability> = def
            .abilities
            .iter()
            .chain(def.back_face.iter().flat_map(|b| b.abilities.iter()))
            .chain(def.split_faces.iter().flat_map(|h| h.abilities.iter()))
            .cloned()
            .collect();
        let mut tokens: Vec<(String, CardDef)> = token_specs(&both)
            .iter()
            .filter(|s| !self.tokens.contains_key(&token_key(s)))
            .map(|s| Ok((token_key(s), token_def(s)?)))
            .collect::<Result<_, Unsupported>>()?;
        tokens.dedup_by(|a, b| a.0 == b.0);
        let mut def = def;
        let back_face = def.back_face.take();
        let split_faces = std::mem::take(&mut def.split_faces);
        let fused_face = def.fused_face.take();
        let alias = def.card_name.clone();
        let granted = granted_land_types(&def.abilities);
        let mut grants: Vec<(String, CardDef)> = granted_abilities(&both)
            .iter()
            .map(|a| (granted_key(a), a))
            .filter(|(k, _)| !self.granted.contains_key(k))
            .map(|(k, a)| Ok((k, granted_def(a)?)))
            .collect::<Result<_, Unsupported>>()?;
        grants.dedup_by(|a, b| a.0 == b.0);
        let emblems: Vec<(String, CardDef)> = emblem_abilities(&both)
            .iter()
            .map(|a| (granted_key(a), a))
            .filter(|(k, _)| !self.emblems.contains_key(k))
            .map(|(k, a)| Ok((k, emblem_def(a)?)))
            .collect::<Result<_, Unsupported>>()?;
        let monarch = self.monarch.is_none() && makes_monarch(&def.abilities);
        let speed = self.speed.is_none()
            && def
                .abilities
                .contains(&Ability::Keyword(ir::Keyword::StartYourEngines));
        let ring = self.ring.is_none()
            && def
                .abilities
                .iter()
                .any(|a| serde_json::to_string(a).is_ok_and(|j| j.contains("\"ring_tempts_you\"")));
        let id = self.push(def);
        if monarch {
            let m = self.push(monarch_def()?);
            self.monarch = Some(m);
        }
        // Added like a card, so the ability it grants its Ring-bearer is
        // registered too.
        if ring {
            let r = self.try_add(ring_def()?)?;
            self.ring = Some(r);
        }
        if speed {
            let s = self.push(speed_def()?);
            self.speed = Some(s);
        }
        for (key, d) in emblems {
            if !self.emblems.contains_key(&key) {
                let eid = self.push(d);
                self.emblems.insert(key, eid);
            }
        }
        // CR 702.103a-b: cast for its bestow cost, it's an Aura spell with
        // enchant creature (not a creature spell), and an Aura once it's
        // attached; a definition of its own, linked both ways.
        if self.defs[id.0 as usize]
            .spell()
            .is_some_and(|s| s.alternative_costs.iter().any(|a| a.bestow))
        {
            let spec = ir::TargetSpec {
                what: ir::TargetKind::Object(ir::ObjectFilter {
                    types: vec!["creature".into()],
                    ..ir::ObjectFilter::default()
                }),
                up_to: None,
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            };
            let mut b = self.defs[id.0 as usize].clone();
            b.type_line.card_types.clear();
            b.type_line.card_types.push(CardType::Enchantment);
            b.type_line.subtypes.clear();
            b.type_line
                .subtypes
                .push(kiln_types::Subtype("Aura".into()));
            b.power = None;
            b.toughness = None;
            b.enchant = Some(spec.clone());
            for a in &mut b.abilities {
                if let Ability::Spell(s) = a {
                    s.targets = vec![spec.clone()];
                }
            }
            b.bestow_of = Some(id);
            let bid = DefId(u32::try_from(self.defs.len()).unwrap_or(u32::MAX));
            self.defs.push(b);
            self.defs[id.0 as usize].bestowed = Some(bid);
        }
        // CR 712.2: the back face is its own definition, linked both ways.
        if let Some(mut back) = back_face.map(|b| *b) {
            back.front = Some(id);
            back.disturb = self.defs[id.0 as usize]
                .disturb_cost()
                .map(<[CostPart]>::to_vec);
            let bid = self.push(back);
            self.defs[id.0 as usize].back = Some(bid);
        }
        // CR 709: a split card's halves, each pointing back to the whole card
        // (what it is outside the stack, CR 709.4).
        if let Ok([mut a, mut b]) = <[CardDef; 2]>::try_from(split_faces) {
            a.front = Some(id);
            b.front = Some(id);
            let ia = self.push(a);
            let ib = self.push(b);
            self.defs[id.0 as usize].split = Some([ia, ib]);
        }
        // CR 702.102: the fused spell, the whole card outside the stack.
        if let Some(mut f) = fused_face.map(|f| *f) {
            f.front = Some(id);
            let fid = self.push(f);
            self.defs[id.0 as usize].fused = Some(fid);
        }
        if let Some(full) = alias {
            self.by_name.entry(full).or_insert(id);
        }
        for (key, d) in grants {
            if !self.granted.contains_key(&key) {
                // Tokens a granted ability creates (Urza's Saga's Construct).
                let tokens: Vec<(String, CardDef)> = token_specs(&d.abilities)
                    .iter()
                    .filter(|s| !self.tokens.contains_key(&token_key(s)))
                    .map(|s| Ok((token_key(s), token_def(s)?)))
                    .collect::<Result<_, Unsupported>>()?;
                let gid = self.push(d);
                self.granted.insert(key, gid);
                for (tkey, t) in tokens {
                    if !self.tokens.contains_key(&tkey) {
                        let tid = self.push(t);
                        self.tokens.insert(tkey, tid);
                    }
                }
            }
        }
        self.by_name
            .insert(self.defs[id.0 as usize].name.clone(), id);
        for (key, t) in tokens {
            if !self.tokens.contains_key(&key) {
                let tid = self.push(t);
                self.tokens.insert(key, tid);
            }
        }
        if self.face_down.is_none() && self.defs[id.0 as usize].face_down_kind().is_some() {
            let ch = synthetic("Face-down creature", None, "Creature", Some((2, 2)));
            let d = CardDef::new(ch, Vec::new())?;
            self.face_down = Some(self.push(d));
            let ch = synthetic("Face-down creature", None, "Creature", Some((2, 2)));
            let d = CardDef::new(
                ch,
                vec![Ability::Keyword(ir::Keyword::Ward(vec![CostPart::Mana(
                    "{2}".into(),
                )]))],
            )?;
            self.face_down_ward = Some(self.push(d));
        }
        if self.copy_token.is_none() && creates_token_copies(&self.defs[id.0 as usize].abilities) {
            let ch = synthetic("Copy token", None, "Creature", Some((0, 0)));
            let mut d = CardDef::new(ch, Vec::new())?;
            d.token = true;
            self.copy_token = Some(self.push(d));
        }
        for land_type in granted {
            if !self.intrinsics.contains_key(&land_type) {
                let ch = synthetic(
                    &format!("{land_type} (intrinsic)"),
                    None,
                    &format!("Land — {land_type}"),
                    None,
                );
                let d = CardDef::new(ch, Vec::new())?;
                let iid = self.push(d);
                self.intrinsics.insert(land_type, iid);
            }
        }
        Ok(id)
    }

    /// The creature types a "choose a creature type" offers: every type on a
    /// creature card or token in the pool (types on no card in the game
    /// can't change it), sorted.
    pub fn creature_types(&self) -> &[String] {
        &self.creature_types
    }

    fn push(&mut self, mut def: CardDef) -> DefId {
        let changeling = def
            .abilities
            .contains(&Ability::Keyword(ir::Keyword::Changeling));
        if def.is(CardType::Creature) {
            for s in &def.type_line.subtypes {
                if let Err(i) = self.creature_types.binary_search(&s.0) {
                    self.creature_types.insert(i, s.0.clone());
                    for d in &self.changelings {
                        let tl = &mut self.defs[d.0 as usize].type_line;
                        if !tl.subtypes.contains(s) {
                            tl.subtypes.push(s.clone());
                        }
                    }
                }
            }
        }
        if changeling {
            for t in &self.creature_types {
                let st = kiln_types::Subtype(t.clone());
                if !def.type_line.subtypes.contains(&st) {
                    def.type_line.subtypes.push(st);
                }
            }
            self.changelings
                .push(DefId(u32::try_from(self.defs.len()).unwrap_or(u32::MAX)));
        }
        self.has_triggers |= def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Triggered(_) | Ability::Keyword(ir::Keyword::Ward(_))
            )
        });
        self.has_replacements |= def
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Replacement(_)));
        self.has_auras |= def.enchant.is_some();
        self.has_reveal_mana |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Activated(_))
                && serde_json::to_string(a).is_ok_and(|j| j.contains("\"per_revealed\""))
        });
        self.has_outside_statics |= def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Static(s) if crate::layers::outside_static(&s.effect)
            )
        });
        self.has_layer_statics |= def
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Static(s) if crate::layers::is_layer_static(&s.effect)));
        self.counts_resolutions |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"resolved_this_turn\""));
        // Rule statics too: "as long as ~ is untapped" (Trinisphere).
        self.state_sensitive_statics |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Static(s) if crate::layers::is_layer_static(&s.effect)
                || crate::layers::is_rule_static(&s.effect))
                && serde_json::to_string(a).is_ok_and(|j| {
                    j.contains("\"this_tapped\"")
                        || j.contains("\"this_attacking\"")
                        || j.contains("\"attacking\":true")
                        || j.contains("\"attacking_or_blocking\":true")
                        || j.contains("\"blocking\":true")
                        || j.contains("\"tapped\":")
                })
        });
        self.has_rule_statics |= def
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Static(s) if crate::layers::is_rule_static(&s.effect)))
            // "target creature … must be blocked this turn if able" (Compelled
            // Duel): a rule static granted until end of turn.
            || serde_json::to_string(&def.abilities)
                .is_ok_and(|j| {
                    j.contains("\"must_be_blocked\"")
                        || j.contains("\"prevent_all_combat_damage_by_this\"")
                        || j.contains("\"prevent_all_combat_damage_to_this\"")
                });
        self.has_zone_replacements |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Replacement(r)
                if (crate::support::is_exile_instead(&r.instead)
                    && matches!(&r.event, ir::ReplaceEvent::WouldGoToGraveyard(_))
                        | matches!(&r.event, ir::ReplaceEvent::WouldEnter(f) if !f.this))
                    // Darksteel Colossus (CR 614.1a).
                    || (r.instead == ir::shuffle_into_library_instead()
                        && matches!(&r.event, ir::ReplaceEvent::WouldGoToGraveyard(f) if f.this)))
        });
        self.tracks_deaths |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"creatures_died_this_turn\""));
        self.tracks_spells |= self.has_triggers
            || serde_json::to_string(&def.abilities).is_ok_and(|j| {
                j.contains("\"spells_cast_this_turn\"")
                    || j.contains("\"most_spells_cast_by_an_opponent\"")
                    || j.contains("\"one_spell_each_turn\"")
                    || j.contains("\"one_draw_each_turn\"")
                    || j.contains("\"opponents_one_draw_each_turn\"")
                    || j.contains("\"one_noncreature_spell_each_turn\"")
                    || j.contains("\"one_nonartifact_spell_each_turn\"")
                    || j.contains("\"second_each_turn\"")
                    || j.contains("\"surge\"")
            });
        self.tracks_mana_spent |= serde_json::to_string(&def.abilities).is_ok_and(|j| {
            j.contains("\"mana_spent_to_cast\"")
                || j.contains("\"increment\"")
                || j.contains("\"mana_spent_of\"")
                || j.contains("\"colors_spent_to_cast\"")
        });
        self.tracks_cast |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"was_cast\"") || j.contains("\"evoked\""));
        self.tracks_entered_x |= def.abilities.iter().any(|a| match a {
            Ability::Triggered(t) => {
                matches!(&t.trigger, ir::Trigger::Enters(f) if f.this)
                    && (serde_json::to_string(&t.effect).is_ok_and(|j| j.contains("\"x\""))
                        // "target … with mana value X or less" (Dune Drifter).
                        || serde_json::to_string(&t.targets).is_ok_and(|j| {
                            j.contains("\"max_power_x\"") || j.contains("\"max_mana_value_x\"")
                        }))
            }
            _ => false,
        });
        self.tracks_became |= def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Keyword(ir::Keyword::Undying | ir::Keyword::Persist)
            )
        });
        self.has_state_triggers |= def.abilities.iter().any(
            |a| matches!(a, Ability::Triggered(t) if matches!(t.trigger, ir::Trigger::State(_))),
        );
        self.has_graveyard_triggers |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Triggered(t) if t.condition == Some(ir::Condition::ThisInGraveyard)
                || matches!(&t.trigger, ir::Trigger::PutIntoGraveyardFromAnywhere(f) if f.this))
        });
        self.tracks_echo |= def
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Keyword(ir::Keyword::Echo(_))));
        self.tracks_life_lost |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Keyword(ir::Keyword::Spectacle(_)))
                || serde_json::to_string(a).is_ok_and(|j| {
                    j.contains("\"life_lost_this_turn\"")
                        || j.contains("\"opponents_lost_life_this_turn\"")
                })
        });
        self.tracks_attacked |= def.abilities.iter().any(|a| {
            serde_json::to_string(a).is_ok_and(|j| {
                j.contains("\"you_attacked_this_turn\"")
                    || j.contains("\"attacked_with_at_least\"")
                    || j.contains("\"creatures_attacked_this_turn\"")
                    || j.contains("\"attacked_this_turn\"")
            })
        });
        self.tracks_tokens_created |= def.abilities.iter().any(|a| {
            serde_json::to_string(a).is_ok_and(|j| j.contains("\"created_token_this_turn\""))
        });
        self.tracks_damaged_by |= def.abilities.iter().any(|a| {
            serde_json::to_string(a).is_ok_and(|j| {
                j.contains("\"dealt_damage_by_this\"") || j.contains("\"dealt_damage_this_turn\"")
            })
        });
        self.has_ascend |= def
            .abilities
            .contains(&Ability::Keyword(ir::Keyword::Ascend));
        self.tracks_life_gained |= def.abilities.iter().any(|a| {
            serde_json::to_string(a).is_ok_and(|j| j.contains("\"gained_life_this_turn\""))
        });
        self.tracks_combats |= def
            .abilities
            .iter()
            .any(|a| serde_json::to_string(a).is_ok_and(|j| j.contains("\"first_combat_phase\"")));
        self.has_day_night |= def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Keyword(ir::Keyword::Daybound | ir::Keyword::Nightbound)
            )
        });
        self.tracks_left_counters |= def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Keyword(
                    ir::Keyword::Undying | ir::Keyword::Persist | ir::Keyword::Modular(_)
                )
            )
        });
        self.tracks_became |=
            serde_json::to_string(&def.abilities).is_ok_and(|j| j.contains("\"became\""));
        // "When ~ dies, return another target …": the card it became isn't
        // "another" (CR 400.7e), so its new object is recorded.
        self.tracks_became |= def.abilities.iter().any(|a| {
            matches!(a, Ability::Triggered(t)
                if matches!(&t.trigger, ir::Trigger::Dies(f) if f.this)
                    && t.targets.iter().any(|s| matches!(&s.what, ir::TargetKind::Object(f) if f.other)))
        });
        self.tracks_blocked_by |=
            serde_json::to_string(&def.abilities).is_ok_and(|j| j.contains("\"blocked_by_this\""));
        self.tracks_artifact_mana |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"split_second_if_artifact_mana\""));
        self.tracks_tapped |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"triggering_first_tapped_this_turn\""));
        self.has_keyword_counters |= serde_json::to_string(&def.abilities).is_ok_and(|j| {
            j.contains("\"counter\":\"flying\"")
                || j.contains("\"counter\":\"first strike\"")
                || j.contains("\"counter\":\"double strike\"")
                || j.contains("\"counter\":\"deathtouch\"")
                || j.contains("\"counter\":\"haste\"")
                || j.contains("\"counter\":\"hexproof\"")
                || j.contains("\"counter\":\"indestructible\"")
                || j.contains("\"counter\":\"lifelink\"")
                || j.contains("\"counter\":\"menace\"")
                || j.contains("\"counter\":\"reach\"")
                || j.contains("\"counter\":\"trample\"")
                || j.contains("\"counter\":\"vigilance\"")
        });
        self.tracks_ability_mana |=
            serde_json::to_string(&def.abilities).is_ok_and(|j| j.contains("\"note_mana_spent\""));
        self.tracks_damaged |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"opponent_dealt_damage_this_turn\""));
        self.tracks_combat_damage_by |= serde_json::to_string(&def.abilities)
            .is_ok_and(|j| j.contains("\"player_dealt_combat_damage_by_this\""));
        // "for each +1/+1 counter on it" after it died reads its last counters.
        self.tracks_left_counters |= serde_json::to_string(&def.abilities).is_ok_and(|j| {
            j.contains("\"had_no_counters\"")
                || j.contains("\"counters_on\"")
                || j.contains("\"put_its_counters\"")
                || j.contains("\"it_had_counters\"")
        });
        // Power-up (CR 702.193a) and "if ~ entered this turn" read which
        // permanents entered this turn.
        self.tracks_power_up |= def
            .abilities
            .iter()
            .any(|a| matches!(a, Ability::Activated(x) if x.power_up))
            || serde_json::to_string(&def.abilities).is_ok_and(|j| {
                j.contains("\"this_entered_this_turn\"") || j.contains("\"entered_this_turn\":true")
            });
        let id = DefId(u32::try_from(self.defs.len()).unwrap_or(u32::MAX));
        self.defs.push(def);
        id
    }

    /// The hidden definition holding a granted ability, if the pool has it.
    pub(crate) fn granted(&self, a: &Ability) -> Option<DefId> {
        self.granted.get(&granted_key(a)).copied()
    }

    /// The definition of an emblem with this ability (CR 114.2).
    pub(crate) fn emblem(&self, a: &Ability) -> Option<DefId> {
        self.emblems.get(&granted_key(a)).copied()
    }

    /// The monarch's designation definition (CR 725.2), if any card in the
    /// pool can make a player the monarch.
    pub(crate) fn monarch(&self) -> Option<DefId> {
        self.monarch
    }

    /// Speed's designation definition (CR 702.179d), if any card in the pool
    /// has start your engines!.
    pub(crate) fn speed(&self) -> Option<DefId> {
        self.speed
    }

    /// The Ring emblem's definition (CR 701.54c), if any card in the pool
    /// says "the Ring tempts you".
    pub(crate) fn ring(&self) -> Option<DefId> {
        self.ring
    }

    /// Whether games record the mana spent to cast each spell; see the field.
    pub fn tracks_mana_spent(&self) -> bool {
        self.tracks_mana_spent
    }

    /// Whether games record which permanents were cast; see the field.
    pub fn tracks_cast(&self) -> bool {
        self.tracks_cast
    }

    /// Whether games record the X permanent spells were cast with; see the field.
    pub fn tracks_entered_x(&self) -> bool {
        self.tracks_entered_x
    }

    /// Whether triggers record the object their object became; see the field.
    pub fn tracks_became(&self) -> bool {
        self.tracks_became
    }

    /// Whether graveyards are scanned for triggers; see the field.
    pub fn has_graveyard_triggers(&self) -> bool {
        self.has_graveyard_triggers
    }

    /// Whether state triggers are checked; see the field.
    pub fn has_state_triggers(&self) -> bool {
        self.has_state_triggers
    }

    /// Whether games remember the blocks of blockers that left; see the field.
    pub fn tracks_blocked_by(&self) -> bool {
        self.tracks_blocked_by
    }

    /// Whether games record which permanents entered this turn; see the field.
    pub fn tracks_power_up(&self) -> bool {
        self.tracks_power_up
    }

    /// Whether games count how often permanents became tapped; see the field.
    pub fn tracks_tapped(&self) -> bool {
        self.tracks_tapped
    }

    /// Whether games record which sources dealt combat damage to which
    /// players this turn; see the field.
    pub fn tracks_combat_damage_by(&self) -> bool {
        self.tracks_combat_damage_by
    }

    pub fn tracks_damaged(&self) -> bool {
        self.tracks_damaged
    }

    /// Whether some layer static depends on combat or tapped status; see the field.
    pub fn counts_resolutions(&self) -> bool {
        self.counts_resolutions
    }

    pub fn state_sensitive_statics(&self) -> bool {
        self.state_sensitive_statics
    }

    /// Whether games keep the counters permanents had as they left; see the field.
    pub fn tracks_left_counters(&self) -> bool {
        self.tracks_left_counters
    }

    /// Whether some definition has echo (CR 702.30a).
    pub fn tracks_echo(&self) -> bool {
        self.tracks_echo
    }

    /// Whether games keep each player's life lost this turn; see the field.
    pub fn tracks_life_lost(&self) -> bool {
        self.tracks_life_lost
    }

    /// Whether games keep the players who attacked this turn; see the field.
    pub fn tracks_attacked(&self) -> bool {
        self.tracks_attacked
    }

    /// Whether some card asks if a player created a token this turn.
    pub fn tracks_tokens_created(&self) -> bool {
        self.tracks_tokens_created
    }

    /// Whether some card asks which creatures a source dealt damage to this turn.
    pub fn tracks_damaged_by(&self) -> bool {
        self.tracks_damaged_by
    }

    /// Whether games count the combat phases that ended this turn.
    pub fn tracks_combats(&self) -> bool {
        self.tracks_combats
    }

    /// Whether some definition has ascend (CR 702.131b).
    pub fn has_ascend(&self) -> bool {
        self.has_ascend
    }

    /// Whether games record who gained life this turn.
    pub fn tracks_life_gained(&self) -> bool {
        self.tracks_life_gained
    }

    /// Whether any card has daybound or nightbound (CR 731).
    pub fn has_day_night(&self) -> bool {
        self.has_day_night
    }

    /// Whether games track mana from artifacts; see the field.
    pub fn tracks_artifact_mana(&self) -> bool {
        self.tracks_artifact_mana
    }

    /// Whether any definition can trigger (CR 603); see the field.
    pub fn has_triggers(&self) -> bool {
        self.has_triggers
    }

    /// Whether any definition has a replacement effect; see the field.
    pub fn has_replacements(&self) -> bool {
        self.has_replacements
    }

    /// Whether any definition is an Aura (an enchant ability, CR 702.5).
    pub fn has_auras(&self) -> bool {
        self.has_auras
    }

    /// Whether any definition has a static ability the layers apply.
    pub fn has_layer_statics(&self) -> bool {
        self.has_layer_statics
    }

    /// Whether any definition makes mana for cards revealed from hand.
    pub fn has_reveal_mana(&self) -> bool {
        self.has_reveal_mana
    }

    /// Whether any definition's layer static also applies to objects
    /// outside the battlefield.
    pub fn has_outside_statics(&self) -> bool {
        self.has_outside_statics
    }

    /// Whether some definition notes the mana spent on an activation.
    pub fn tracks_ability_mana(&self) -> bool {
        self.tracks_ability_mana
    }

    /// Whether any definition puts keyword counters (CR 122.1b).
    pub fn has_keyword_counters(&self) -> bool {
        self.has_keyword_counters
    }

    /// Whether any definition has a rule static the engine checks; see the field.
    /// Whether games must keep the spells cast each turn (CR 601.2i): for
    /// triggers, storm, and conditions and amounts that count spells.
    pub fn tracks_spells(&self) -> bool {
        self.tracks_spells
    }

    /// Whether games must keep the creatures that died each turn (morbid;
    /// CR 700.4).
    pub fn tracks_deaths(&self) -> bool {
        self.tracks_deaths
    }

    /// Whether some definition has an "exile it instead" zone replacement.
    pub fn has_zone_replacements(&self) -> bool {
        self.has_zone_replacements
    }

    pub fn has_rule_statics(&self) -> bool {
        self.has_rule_statics
    }

    /// The token definition token copies use.
    pub(crate) fn copy_token(&self) -> Option<DefId> {
        self.copy_token
    }

    /// The face-down 2/2 definition (CR 708.2a), with ward {2} for disguise.
    pub(crate) fn face_down_def(&self, ward: bool) -> Option<DefId> {
        if ward {
            self.face_down_ward
        } else {
            self.face_down
        }
    }

    /// The intrinsic mana ability of a land type (CR 305.6), if it has one.
    pub(crate) fn intrinsic(&self, land_type: &str) -> Option<crate::effects::AbilityRef> {
        let def = *self.intrinsics.get(land_type)?;
        (!self.get(def).abilities.is_empty())
            .then_some(crate::effects::AbilityRef { def, ability: 0 })
    }

    /// The definition of a token spec, added when a card that creates it was added.
    pub fn token(&self, spec: &ir::TokenSpec) -> Option<DefId> {
        self.tokens.get(&token_key(spec)).copied()
    }

    pub fn get(&self, id: DefId) -> &CardDef {
        &self.defs[id.0 as usize]
    }

    pub fn by_name(&self, name: &str) -> Option<DefId> {
        self.by_name.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (DefId, &CardDef)> {
        self.defs
            .iter()
            .enumerate()
            .map(|(i, d)| (DefId(u32::try_from(i).unwrap_or(u32::MAX)), d))
    }

    /// Adds a synthetic definition, panicking if the engine can't support it
    /// (test sets are code, so this is a programming error).
    fn add_synthetic(&mut self, ch: Characteristics, abilities: Vec<Ability>) -> DefId {
        match CardDef::new(ch, abilities) {
            Ok(def) => self.add(def),
            Err(e) => panic!("synthetic test card: {e}"),
        }
    }

    /// The synthetic M2 test set: made-up cards covering every M2 rule. Its
    /// contents and order are frozen because the M2 golden replays use it.
    pub fn test_set() -> CardPool {
        let mut pool = CardPool::new();
        for (name, sub) in [
            ("Test Plains", "Plains"),
            ("Test Island", "Island"),
            ("Test Swamp", "Swamp"),
            ("Test Mountain", "Mountain"),
            ("Test Forest", "Forest"),
        ] {
            pool.add_synthetic(
                synthetic(name, None, &format!("Basic Land — {sub}"), None),
                Vec::new(),
            );
        }
        pool.add_synthetic(
            synthetic("Test Wastes", None, "Land", None),
            vec![tap_for(ManaType::Colorless)],
        );
        let creatures: [TestCreature; 16] = [
            ("Test Bear", "{1}{G}", "Creature — Bear", 2, 2, &[]),
            ("Test Ogre", "{2}{R}", "Creature — Ogre", 3, 2, &[]),
            (
                "Test Wall",
                "{1}{W}",
                "Creature — Wall",
                0,
                4,
                &[Keywords::DEFENDER],
            ),
            (
                "Test Bird",
                "{1}{U}",
                "Creature — Bird",
                1,
                1,
                &[Keywords::FLYING],
            ),
            (
                "Test Archer",
                "{1}{G}",
                "Creature — Elf Archer",
                1,
                2,
                &[Keywords::REACH],
            ),
            (
                "Test Knight",
                "{1}{W}{W}",
                "Creature — Human Knight",
                2,
                2,
                &[Keywords::FIRST_STRIKE],
            ),
            (
                "Test Duelist",
                "{2}{R}{W}",
                "Creature — Human Warrior",
                2,
                2,
                &[Keywords::DOUBLE_STRIKE],
            ),
            (
                "Test Assassin",
                "{1}{B}",
                "Creature — Human Assassin",
                1,
                1,
                &[Keywords::DEATHTOUCH],
            ),
            (
                "Test Vampire",
                "{1}{B}",
                "Creature — Vampire",
                2,
                1,
                &[Keywords::LIFELINK],
            ),
            (
                "Test Rhino",
                "{3}{G}",
                "Creature — Rhino",
                4,
                3,
                &[Keywords::TRAMPLE],
            ),
            (
                "Test Sentry",
                "{2}{W}",
                "Creature — Human Soldier",
                2,
                3,
                &[Keywords::VIGILANCE],
            ),
            (
                "Test Raider",
                "{1}{R}",
                "Creature — Goblin",
                2,
                1,
                &[Keywords::HASTE],
            ),
            (
                "Test Brute",
                "{2}{B}",
                "Creature — Ogre",
                3,
                2,
                &[Keywords::MENACE],
            ),
            (
                "Test Wurm",
                "{4}{G}{G}",
                "Creature — Wurm",
                6,
                6,
                &[Keywords::TRAMPLE],
            ),
            (
                "Test Drake",
                "{2}{U}",
                "Creature — Drake",
                2,
                2,
                &[Keywords::FLYING, Keywords::FIRST_STRIKE],
            ),
            ("Test Golem", "{3}", "Artifact Creature — Golem", 2, 2, &[]),
        ];
        for (name, cost, types, p, t, kws) in creatures {
            pool.add_synthetic(
                synthetic(name, Some(cost), types, Some((p, t))),
                kws.iter()
                    .filter_map(|k| k.to_ir())
                    .map(Ability::Keyword)
                    .collect(),
            );
        }
        pool.add_synthetic(
            synthetic(
                "Test Elf",
                Some("{G}"),
                "Creature — Elf Druid",
                Some((1, 1)),
            ),
            vec![tap_for(ManaType::Green)],
        );
        pool.add_synthetic(
            synthetic(
                "Test Champion",
                Some("{2}{W}"),
                "Legendary Creature — Human Soldier",
                Some((3, 3)),
            ),
            Vec::new(),
        );
        for (name, cost, types, spell) in [
            ("Test Bolt", "{R}", "Instant", damage_any(3)),
            ("Test Blast", "{2}{R}", "Sorcery", damage_any(5)),
            ("Test Murder", "{1}{B}{B}", "Instant", destroy_creature()),
            ("Test Insight", "{1}{U}", "Instant", draw(2)),
            ("Test Study", "{2}{U}", "Sorcery", draw(3)),
            ("Test Renewal", "{W}", "Instant", gain_life(4)),
        ] {
            pool.add_synthetic(
                synthetic(name, Some(cost), types, None),
                vec![Ability::Spell(spell)],
            );
        }
        pool
    }
}

impl CardPool {
    /// The M2 test set plus the made-up cards in
    /// `tests/fixtures/synthetic-ir-cards.yaml`, which exercise the M3 effect
    /// interpreter. M2 definitions keep their ids.
    pub fn m3_test_set() -> CardPool {
        let mut pool = CardPool::test_set();
        let text = include_str!("../../../tests/fixtures/synthetic-ir-cards.yaml");
        let cards = kiln_cards::defs::parse_synthetic(text, "synthetic-ir-cards.yaml")
            .unwrap_or_else(|e| panic!("{e}"));
        for c in cards {
            let ch = synthetic(
                &c.name,
                c.cost.as_deref(),
                &c.types,
                c.pt.map(|[p, t]| (p, t)),
            );
            pool.add_synthetic(ch, c.abilities);
        }
        pool
    }
}

/// (name, cost, type line, power, toughness, keywords)
type TestCreature = (
    &'static str,
    &'static str,
    &'static str,
    i32,
    i32,
    &'static [Keywords],
);

/// Characteristics of a made-up card. Colors come from the cost (CR 202.2).
pub fn synthetic(
    name: &str,
    cost: Option<&str>,
    types: &str,
    pt: Option<(i32, i32)>,
) -> Characteristics {
    let cost: Option<ManaCost> = cost.map(|c| c.parse().unwrap_or_default());
    Characteristics {
        name: name.into(),
        oracle_id: None,
        colors: cost.as_ref().map_or(Colors::COLORLESS, ManaCost::colors),
        mana_cost: cost,
        type_line: tl(types),
        power: pt.map(|(p, _)| p),
        toughness: pt.map(|(_, t)| t),
        color_identity: Colors::COLORLESS,
        loyalty: None,
        defense: None,
    }
}

fn spell(targets: Vec<TargetSpec>, effect: ir::Effect) -> SpellAbility {
    SpellAbility {
        targets,
        effect,
        alternative_costs: Vec::new(),
        additional_costs: Vec::new(),
        additional_cost_options: Vec::new(),
        flash_if_targets: None,
        per_extra_target: Vec::new(),
        cost_reduction: None,
        cast_condition: None,
    }
}

fn one_target(what: TargetKind) -> Vec<TargetSpec> {
    vec![TargetSpec {
        what,
        up_to: None,
        when: None,
        different_from: None,
        same_zone: false,
        distinct_mana_values: false,
        count_x: false,
        at_least: None,
    }]
}

/// "~ deals N damage to any target."
fn damage_any(n: i64) -> SpellAbility {
    spell(
        one_target(TargetKind::Any),
        ir::Effect::DealDamage {
            to: ir::Recipient::Target(0),
            amount: Quantity::Fixed(n),
        },
    )
}

/// "Destroy target creature."
fn destroy_creature() -> SpellAbility {
    spell(
        one_target(TargetKind::Object(ir::ObjectFilter {
            types: vec!["creature".into()],
            ..Default::default()
        })),
        ir::Effect::Destroy(ir::ObjectSet::One(ir::ObjectRef::Target(0))),
    )
}

/// "Draw N cards."
fn draw(n: i64) -> SpellAbility {
    spell(
        Vec::new(),
        ir::Effect::Draw {
            who: ir::PlayerRef::You,
            amount: Quantity::Fixed(n),
        },
    )
}

/// "You gain N life."
fn gain_life(n: i64) -> SpellAbility {
    spell(
        Vec::new(),
        ir::Effect::GainLife {
            who: ir::PlayerRef::You,
            amount: Quantity::Fixed(n),
        },
    )
}

fn tl(s: &str) -> TypeLine {
    match s.parse() {
        Ok(t) => t,
        Err(never) => match never {},
    }
}

/// Fixed damage or life loss an effect deals its controller.
fn self_pain(e: &ir::Effect) -> u32 {
    let mut pain = 0u32;
    e.walk(&mut |x| match x {
        ir::Effect::DealDamage {
            to: ir::Recipient::Player(ir::PlayerRef::You),
            amount: ir::Quantity::Fixed(n),
        }
        | ir::Effect::LoseLife {
            who: ir::PlayerRef::You,
            amount: ir::Quantity::Fixed(n),
        } => pain = pain.saturating_add(u32::try_from(*n).unwrap_or(0)),
        _ => {}
    });
    pain
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords() {
        let k = Keywords::FLYING.with(Keywords::FIRST_STRIKE);
        assert!(k.has(Keywords::FLYING) && !k.has(Keywords::REACH));
        assert_eq!(
            k.names().collect::<Vec<_>>(),
            vec!["first strike", "flying"]
        );
        assert_eq!(
            Keywords::from_name("Double Strike"),
            Some(Keywords::DOUBLE_STRIKE)
        );
        for (_, bit) in Keywords::NAMES {
            let k = bit.to_ir().unwrap_or(ir::Keyword::Partner);
            assert_eq!(Keywords::of_ir(&k), Some(bit));
        }
    }

    #[test]
    fn test_set_is_consistent() {
        let pool = CardPool::test_set();
        assert!(pool.len() >= 30);
        let forest = pool.get(pool.by_name("Test Forest").unwrap_or(DefId(0)));
        assert_eq!(forest.mana_abilities.len(), 1);
        assert_eq!(
            forest.mana_abilities[0].single_type(),
            Some(ManaType::Green)
        );
        assert!(forest.mana_abilities[0].tap_only);
        let bolt = pool.get(pool.by_name("Test Bolt").unwrap_or(DefId(0)));
        assert_eq!(
            bolt.spell().map(|s| s.targets[0].what.clone()),
            Some(TargetKind::Any)
        );
        assert!(
            pool.iter()
                .all(|(_, d)| d.is(CardType::Land) || d.mana_cost.is_some())
        );
    }

    #[test]
    fn mana_outputs() {
        let units = |spec: ManaSpec| mana_output(&spec);
        let sol = units(ManaSpec::Fixed("{C}{C}".into())).unwrap_or_default();
        assert_eq!(sol.len(), 1);
        assert_eq!(sol[0].as_slice(), &[ManaType::Colorless.bit(); 2]);
        let birds = units(ManaSpec::AnyColor(Quantity::Fixed(1))).unwrap_or_default();
        assert_eq!(birds[0].as_slice(), &[ANY_COLOR]);
        let lotus = units(ManaSpec::AnyOneColor(Quantity::Fixed(3))).unwrap_or_default();
        assert_eq!(lotus.len(), 5);
        // A placeholder the game narrows to the commander's identity (M6 plan C6).
        let tower = units(ManaSpec::CommanderIdentity).unwrap_or_default();
        assert_eq!(tower[0].as_slice(), &[ANY_COLOR]);
    }

    #[test]
    fn permanent_kinds_without_rules_are_unsupported() {
        // M4 4.5: their state-based actions and rules aren't implemented yet.
        for (types, why) in [
            // Planeswalkers need a printed loyalty (made-up ones have none).
            ("Legendary Planeswalker — Test", "306.5b"),
            // A battle needs a printed defense (made-up ones have none).
            ("Battle — Siege", "310.4a"),
            // A Saga needs a chapter ability (CR 714.2d); with one it runs.
            ("Enchantment — Saga", "714.2d"),
            ("World Enchantment", "704.5k"),
        ] {
            let ch = synthetic("Test Kind", Some("{1}"), types, None);
            let err = CardDef::new(ch, Vec::new()).err().map(|e| e.to_string());
            assert!(
                err.as_deref().is_some_and(|e| e.contains(why)),
                "{types}: {err:?}"
            );
        }
        let saga = synthetic("Test Saga", Some("{1}"), "Enchantment — Saga", None);
        let chapter = Ability::Triggered(ir::TriggeredAbility {
            trigger: ir::Trigger::Chapter(1),
            condition: None,
            targets: Vec::new(),
            effect: ir::Effect::Draw {
                who: ir::PlayerRef::You,
                amount: Quantity::Fixed(1),
            },
            resolves_anyway: false,
            once_each_turn: false,
            one_or_more: false,
        });
        assert!(CardDef::new(saga, vec![chapter]).is_ok());
        // Unattached Equipment does nothing, so it stays supported.
        let blade = synthetic("Test Kind", Some("{1}"), "Artifact — Equipment", None);
        assert!(CardDef::new(blade, Vec::new()).is_ok());
    }
}
