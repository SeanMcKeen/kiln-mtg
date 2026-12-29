//! Continuous effects and the layer system (CR 611, 613;
//! `docs/03 Architecture/Subsystems/Continuous Effects & Layers.md`, M5 plan L1–L6).
//!
//! Characteristics are computed for the whole battlefield at once, because
//! one permanent's static abilities change others (and may remove each
//! other's abilities: dependencies, CR 613.8). The result is cached per
//! "layer epoch": every mutation that can change characteristics bumps the
//! epoch, and the next read recomputes. An invariant check compares the cache
//! with a fresh computation, so a missed bump shows up in fuzzing.
//!
//! When no continuous effect exists in the game (no stored effects and no
//! card in the pool with a layer static), characteristics are read straight
//! from the definitions: the fast path most games take.
//!
//! Layers applied: 4 (types), 6 (abilities), 7b (set P/T), 7c (modify P/T,
//! counters). Layer 1 (copy) and 2 (control) arrive in M5 5.3–5.4; 3, 5, 7a
//! and 7d have no supported effects yet.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiln_cards::ir::{Ability, BasePt, Condition, ObjectFilter, StaticEffect};
use kiln_types::{CardType, Color, Colors, ObjectId, PlayerId, Subtype, Supertype, TypeLine};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::{CardDef, DefId, Keywords};
use crate::effects::{AbilityRef, EffectCtx};
use crate::engine::Game;
use crate::state::ZoneId;

/// What a stored continuous effect does, by layer (CR 613.1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum LayerEffect {
    /// Layer 1a: the object's copiable values become these (CR 707.2, 613.2a).
    Copy(Box<CopyValues>),
    /// Layer 2: `to` controls it; `from` controlled it before (CR 613.1b).
    /// The current controller is kept on the object itself.
    Control { to: PlayerId, from: PlayerId },
    /// Layer 4: it's this subtype in addition (amass, CR 701.47a).
    AddSubtype(String),
    /// Layer 4: "becomes the creature type of your choice": its creature types are
    /// replaced (CR 205.1b).
    SetCreatureType(String),
    /// Layer 4: it's this card type in addition (CR 613.1d).
    AddType(CardType),
    /// Layer 4: it loses this card type (CR 613.1d).
    RemoveType(CardType),
    /// Layer 5: its colors become these (CR 613.1e, 105.3).
    SetColors(kiln_types::Colors),
    /// Layer 6: it has this keyword (CR 613.1f).
    GrantKeyword(Box<kiln_cards::ir::Keyword>),
    /// Layer 6: it loses this keyword (CR 613.1f).
    LoseKeyword(Box<kiln_cards::ir::Keyword>),
    /// Layer 6: it loses all abilities (CR 613.1f), including those granted
    /// by earlier effects (CR 613.7).
    LoseAllAbilities,
    /// Layer 6: it has the abilities of this hidden definition (a granted
    /// ability, CR 613.1f).
    GrantAbilities(DefId),
    /// Layer 6: it has these abilities of other objects (Quicksilver
    /// Elemental: another creature's activated abilities, CR 613.1f).
    GrantRefs(SmallVec<[AbilityRef; 4]>),
    /// Layer 3: the object's text box is this definition's (its abilities and
    /// keywords; CR 612.1, 613.1c).
    TextBox(DefId),
    /// Layer 7b: base power and toughness become these (CR 613.4b).
    SetBasePt { power: i32, toughness: i32 },
    /// Layer 7c: "+N/+M" (CR 613.4c).
    ModifyPt { power: i32, toughness: i32 },
    /// Layer 7d: power and toughness switched (CR 613.4d).
    SwitchPt,
}

/// Copiable values (CR 707.2): a definition plus the exceptions copy effects
/// added to it (CR 707.9), which are themselves copiable.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct CopyValues {
    pub def: DefId,
    pub types: SmallVec<[CardType; 1]>,
    pub subtypes: SmallVec<[Subtype; 1]>,
    /// Abilities granted by copy exceptions (CR 707.9a).
    pub abilities: SmallVec<[AbilityRef; 2]>,
    pub not_legendary: bool,
    /// Its card types are exactly `types` (CR 205.1a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_types: bool,
    /// Power, toughness and color exceptions (CR 707.9b).
    #[serde(default, skip_serializing_if = "CopyExtra::is_none")]
    pub extra: CopyExtra,
}

/// "except it's a 1/1 red …": hashes nothing when unused, so copy effects
/// without it keep their state hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct CopyExtra {
    pub base_pt: Option<(i32, i32)>,
    pub add_colors: Option<Colors>,
    /// Its colors are exactly these ("except it's black").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_colors: Option<Colors>,
    /// "It has no mana cost" (its mana value is 0, CR 202.3a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_mana_cost: bool,
    /// "Except its name is ~": the definition whose name it has (CR 707.9b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<DefId>,
    /// The exception's subtypes replace its creature types (CR 205.1a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_creature_types: bool,
}

impl CopyExtra {
    pub(crate) fn is_none(&self) -> bool {
        *self == CopyExtra::default()
    }
}

impl std::hash::Hash for CopyExtra {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_none() {
            self.base_pt.hash(state);
            self.add_colors.map(|c| format!("{c:?}")).hash(state);
            self.set_colors.map(|c| format!("{c:?}")).hash(state);
            self.no_mana_cost.hash(state);
            self.name.hash(state);
            self.set_creature_types.hash(state);
        }
    }
}

/// Artifact types (CR 205.3g): the subtypes an object that is only an
/// artifact keeps (CR 205.1a).
const ARTIFACT_TYPES: [&str; 19] = [
    "Attraction",
    "Blood",
    "Bobblehead",
    "Clue",
    "Contraption",
    "Equipment",
    "Food",
    "Fortification",
    "Gold",
    "Incubator",
    "Infinity",
    "Junk",
    "Lander",
    "Map",
    "Powerstone",
    "Spacecraft",
    "Stone",
    "Treasure",
    "Vehicle",
];

/// Land and enchantment types (CR 205.3i, 205.3h): with the artifact types,
/// the subtypes an exception setting creature types keeps (CR 205.1a).
const NONCREATURE_TYPES: [&str; 23] = [
    "Plains",
    "Island",
    "Swamp",
    "Mountain",
    "Forest",
    "Desert",
    "Gate",
    "Lair",
    "Locus",
    "Mine",
    "Power-Plant",
    "Tower",
    "Urza's",
    "Cave",
    "Sphere",
    "Town",
    "Aura",
    "Background",
    "Saga",
    "Class",
    "Shrine",
    "Role",
    "Room",
];

/// How long an effect lasts (CR 611.2a–b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Duration {
    /// "Until end of turn": ends in the cleanup step (CR 514.2).
    EndOfTurn,
    /// For as long as the affected object exists (a copy effect, CR 707.2).
    Permanent,
    /// While this Aura stays attached to the affected object ("You control
    /// enchanted enchantment").
    WhileAttached(ObjectId),
    /// "For as long as [source] remains tapped" (and "you control [source]",
    /// with `controller`): ends for good once that stops (CR 611.2b).
    WhileTapped {
        source: ObjectId,
        controller: Option<PlayerId>,
    },
    /// "For as long as you control [source]": ends for good once the
    /// source leaves the battlefield or `controller` stops controlling it
    /// (CR 611.2b).
    WhileControlled {
        source: ObjectId,
        controller: PlayerId,
    },
}

/// A continuous effect from a resolved spell or ability (CR 611.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct ContinuousEffect {
    /// CR 613.7a: when the effect was created.
    pub timestamp: u64,
    /// CR 611.2c: the objects it affects, locked in as it was created.
    pub affected: SmallVec<[ObjectId; 4]>,
    pub effect: LayerEffect,
    pub duration: Duration,
}

/// An object's characteristics after the layers (CR 613).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Characteristics {
    /// The definition supplying the copiable values (layer 1, CR 707.2).
    pub def: DefId,
    /// Shared with the definition until an effect changes it (copy on write).
    pub type_line: Arc<TypeLine>,
    pub colors: Colors,
    /// Every ability the object has, as references into definitions.
    pub abilities: SmallVec<[AbilityRef; 6]>,
    pub keywords: Keywords,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// Power after layer 7b, before 7c's modifications (CR 208.4, 613.4).
    pub base_power: Option<i32>,
    pub controller: PlayerId,
    /// The definition whose name it has, if not `def`'s (CR 707.9b).
    pub name: Option<DefId>,
}

/// The battlefield's characteristics where the layers changed them.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LayerState {
    epoch: u64,
    /// Sorted by id; objects not listed have their printed values.
    changed: Vec<(ObjectId, Characteristics)>,
    /// Rule-modifying statics whose conditions hold (CR 613.11): source,
    /// its controller, the ability.
    pub(crate) rules: Vec<(ObjectId, PlayerId, AbilityRef)>,
}

/// The cached [`LayerState`]. Not part of the game state: a clone starts
/// empty and recomputes on first use. `computing` is set while the layers
/// are being applied: reads made then (a static ability's condition) see
/// printed values instead of recursing.
#[derive(Debug)]
pub(crate) struct LayerCache {
    state: Mutex<Option<Arc<LayerState>>>,
    computing: AtomicBool,
    /// The epoch whose computation changed nothing (reads then skip the lock).
    empty_at: AtomicU64,
    /// Printed type lines by definition, shared by every computation.
    printed: Mutex<Vec<Option<Arc<TypeLine>>>>,
}

impl Default for LayerCache {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            computing: AtomicBool::new(false),
            empty_at: AtomicU64::new(u64::MAX),
            printed: Mutex::default(),
        }
    }
}

impl Clone for LayerCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// Characteristics as read: the printed values when no continuous effect
/// applies, otherwise computed.
#[derive(Debug)]
pub(crate) enum Chars<'g> {
    Printed {
        def_id: DefId,
        def: &'g CardDef,
        controller: PlayerId,
    },
    Computed(Arc<LayerState>, usize),
}

impl Chars<'_> {
    /// The definition supplying the object's copiable values (CR 707.2).
    pub fn def_id(&self) -> DefId {
        match self {
            Chars::Printed { def_id, .. } => *def_id,
            Chars::Computed(s, i) => s.changed[*i].1.def,
        }
    }

    /// The definition whose name the object has (CR 201.2): its copiable
    /// values' unless a copy exception kept another name (CR 707.9b).
    pub fn name_def(&self) -> DefId {
        match self {
            Chars::Printed { def_id, .. } => *def_id,
            Chars::Computed(s, i) => {
                let c = &s.changed[*i].1;
                c.name.unwrap_or(c.def)
            }
        }
    }

    fn computed(&self) -> Option<&Characteristics> {
        match self {
            Chars::Printed { .. } => None,
            Chars::Computed(s, i) => Some(&s.changed[*i].1),
        }
    }

    pub fn type_line(&self) -> &TypeLine {
        match self {
            Chars::Printed { def, .. } => &def.type_line,
            Chars::Computed(s, i) => &s.changed[*i].1.type_line,
        }
    }

    pub fn is(&self, t: CardType) -> bool {
        self.type_line().has_type(t)
    }

    pub fn colors(&self) -> Colors {
        match self {
            Chars::Printed { def, .. } => def.colors,
            Chars::Computed(..) => self.computed().map_or(Colors::COLORLESS, |c| c.colors),
        }
    }

    pub fn keywords(&self) -> Keywords {
        match self {
            Chars::Printed { def, .. } => def.keywords,
            Chars::Computed(..) => self.computed().map(|c| c.keywords).unwrap_or_default(),
        }
    }

    pub fn controller(&self) -> PlayerId {
        match self {
            Chars::Printed { controller, .. } => *controller,
            Chars::Computed(..) => self.computed().map_or(PlayerId(0), |c| c.controller),
        }
    }
}

/// CR 205.3i: the land types.
const LAND_TYPES: [&str; 17] = [
    "Cave",
    "Desert",
    "Forest",
    "Gate",
    "Island",
    "Lair",
    "Locus",
    "Mine",
    "Mountain",
    "Plains",
    "Planet",
    "Power-Plant",
    "Sphere",
    "Swamp",
    "Tower",
    "Town",
    "Urza's",
];

/// One continuous effect as the layers see it.
struct Live<'a> {
    timestamp: u64,
    /// The static ability generating it (`None` for a stored effect).
    source: Option<(ObjectId, AbilityRef)>,
    controller: PlayerId,
    condition: Option<&'a Condition>,
    /// Its parts, each in one layer (CR 613.6).
    parts: SmallVec<[Part<'a>; 2]>,
    /// Set once the effect starts applying (CR 613.6, 611.2c).
    set: Option<SmallVec<[ObjectId; 8]>>,
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Static(&'a StaticEffect),
    Stored(&'a ContinuousEffect),
}

/// The layer a part applies in (CR 613.1, 613.4): 4, 6, 72 (7b) or 73 (7c).
fn layer_of(p: Part<'_>) -> Option<u8> {
    match p {
        Part::Stored(e) => match e.effect {
            LayerEffect::Copy(_) => Some(1),
            LayerEffect::Control { .. } => Some(2),
            LayerEffect::TextBox(_) => Some(3),
            LayerEffect::AddSubtype(_)
            | LayerEffect::SetCreatureType(_)
            | LayerEffect::AddType(_)
            | LayerEffect::RemoveType(_) => Some(4),
            LayerEffect::SetColors(_) => Some(5),
            LayerEffect::GrantKeyword(_)
            | LayerEffect::LoseKeyword(_)
            | LayerEffect::LoseAllAbilities
            | LayerEffect::GrantAbilities(_)
            | LayerEffect::GrantRefs(_) => Some(6),
            LayerEffect::SetBasePt { .. } => Some(72),
            LayerEffect::ModifyPt { .. } => Some(73),
            LayerEffect::SwitchPt => Some(74),
        },
        Part::Static(s) => match s {
            StaticEffect::LandType { .. }
            | StaticEffect::AddTypes { .. }
            | StaticEffect::AddSupertype { .. }
            | StaticEffect::AddCreatureTypes { .. }
            | StaticEffect::RemoveTypes { .. } => Some(4),
            StaticEffect::LoseAllAbilities { .. }
            | StaticEffect::Grant { .. }
            | StaticEffect::LoseKeyword { .. }
            | StaticEffect::GrantAbility { .. }
            | StaticEffect::GrantLinkedAbilities { .. }
            | StaticEffect::GrantActivatedAbilitiesOf { .. }
            | StaticEffect::KeywordsFromLinked { .. } => Some(6),
            StaticEffect::SetBasePt { .. } => Some(72),
            StaticEffect::Pump { .. } | StaticEffect::PumpPer { .. } => Some(73),
            _ => None,
        },
    }
}

/// Whether a type-changing static also applies to spells and cards outside
/// the battlefield ("the same is true for …", CR 611.3a).
pub(crate) fn outside_static(e: &StaticEffect) -> bool {
    match e {
        StaticEffect::AddTypes { outside, .. } | StaticEffect::AddCreatureTypes { outside, .. } => {
            *outside
        }
        StaticEffect::AddSupertype { outside_zone, .. } => outside_zone.is_some(),
        StaticEffect::Multi(v) => v.iter().any(outside_static),
        _ => false,
    }
}

fn filter_of<'a>(p: Part<'a>) -> Option<&'a ObjectFilter> {
    match p {
        Part::Stored(_) => None,
        Part::Static(
            StaticEffect::LandType { affected, .. }
            | StaticEffect::AddTypes { affected, .. }
            | StaticEffect::AddSupertype { affected, .. }
            | StaticEffect::AddCreatureTypes { affected, .. }
            | StaticEffect::RemoveTypes { affected, .. }
            | StaticEffect::LoseAllAbilities { affected }
            | StaticEffect::GrantLinkedAbilities { affected, .. }
            | StaticEffect::GrantActivatedAbilitiesOf { affected, .. }
            | StaticEffect::Grant { affected, .. }
            | StaticEffect::LoseKeyword { affected, .. }
            | StaticEffect::GrantAbility { affected, .. }
            | StaticEffect::SetBasePt { affected, .. }
            | StaticEffect::KeywordsFromLinked { affected, .. }
            | StaticEffect::Pump { affected, .. }
            | StaticEffect::PumpPer { affected, .. },
        ) => Some(affected),
        Part::Static(_) => None,
    }
}

/// Whether a static effect changes characteristics (so the layers handle it).
/// Rule-modifying statics the engine checks while it offers actions and
/// applies rules (CR 613.11), cached with the layers.
pub(crate) fn is_rule_static(e: &StaticEffect) -> bool {
    matches!(
        e,
        StaticEffect::CantCast { .. }
            | StaticEffect::CantActivate { .. }
            | StaticEffect::PlayerRule { .. }
            | StaticEffect::GrantEscape { .. }
            | StaticEffect::GrantRetrace { .. }
            | StaticEffect::GrantProwl { .. }
            | StaticEffect::CostIncrease { .. }
            | StaticEffect::CostReduction { .. }
            | StaticEffect::SpellsCantBeCountered { .. }
            | StaticEffect::ActivationCostReduction { .. }
            | StaticEffect::Rule(
                kiln_cards::ir::RuleMod::CreaturesEnteringDontTrigger
                    | kiln_cards::ir::RuleMod::ControlOpponentsWhileSearching
                    | kiln_cards::ir::RuleMod::MayPlayExiledWithThis { .. }
                    | kiln_cards::ir::RuleMod::MayCastLinkedExiles { .. }
                    | kiln_cards::ir::RuleMod::ManaAbilitiesCostLife(_)
                    | kiln_cards::ir::RuleMod::OneSpellEachTurn
                    | kiln_cards::ir::RuleMod::OneDrawEachTurn
                    | kiln_cards::ir::RuleMod::OpponentsOneDrawEachTurn
                    | kiln_cards::ir::RuleMod::OneNoncreatureSpellEachTurn
                    | kiln_cards::ir::RuleMod::InstantsSorceriesSplitSecond
                    | kiln_cards::ir::RuleMod::OpponentsSorceryTiming
                    | kiln_cards::ir::RuleMod::OwnCreatureCardsHaveFlash
                    | kiln_cards::ir::RuleMod::HexproofFromAbilities
                    | kiln_cards::ir::RuleMod::AttacksEachCombat
                    | kiln_cards::ir::RuleMod::GoadsEnchanted
                    | kiln_cards::ir::RuleMod::BlocksEachCombat
                    | kiln_cards::ir::RuleMod::MustBeBlocked
                    | kiln_cards::ir::RuleMod::AllAbleBlockIt
                    | kiln_cards::ir::RuleMod::Alone { .. }
                    | kiln_cards::ir::RuleMod::AttackTax { .. }
                    | kiln_cards::ir::RuleMod::PreventAllDamageToThis
                    | kiln_cards::ir::RuleMod::PreventDamageToThisRemovingCounter(_)
                    | kiln_cards::ir::RuleMod::PreventAllCombatDamageToThis
                    | kiln_cards::ir::RuleMod::PreventAllCombatDamageByThis
                    | kiln_cards::ir::RuleMod::PreventDamageAttached { .. }
                    | kiln_cards::ir::RuleMod::PreventDamageTo { .. }
                    | kiln_cards::ir::RuleMod::CrewPowerBonus { .. }
                    | kiln_cards::ir::RuleMod::MayExertAsAttacks { .. }
                    | kiln_cards::ir::RuleMod::ControlEnchanted
                    | kiln_cards::ir::RuleMod::CantBeBlockedByGreaterPower
                    | kiln_cards::ir::RuleMod::CantBeBlockedByPowerAtMost(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedByPowerAtLeast(_)
                    | kiln_cards::ir::RuleMod::CantBlockPowerAtLeast(_)
                    | kiln_cards::ir::RuleMod::CantBlockPowerAtMost(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedByLesserPower
                    | kiln_cards::ir::RuleMod::CantBeBlockedExceptByNOrMore(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedExceptBy(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedBy(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedByMoreThanOne
                    | kiln_cards::ir::RuleMod::TriggersAdditionalTime(_)
                    | kiln_cards::ir::RuleMod::CastAsThoughFlash(_)
                    | kiln_cards::ir::RuleMod::UntapDuringOthersUntap(_)
                    | kiln_cards::ir::RuleMod::CausedTriggersAdditionalTime { .. }
                    | kiln_cards::ir::RuleMod::MayChooseNotToUntap
                    | kiln_cards::ir::RuleMod::BlueAsAnyColorForOwnAbilities
                    | kiln_cards::ir::RuleMod::TokensMultiplied(_)
                    | kiln_cards::ir::RuleMod::TokensAdded { .. }
                    | kiln_cards::ir::RuleMod::ExtraTokenCreated(_)
                    | kiln_cards::ir::RuleMod::OneOfEach(_)
                    | kiln_cards::ir::RuleMod::LandsEnterUntapped
                    | kiln_cards::ir::RuleMod::SpellsCostAtLeast(_)
                    | kiln_cards::ir::RuleMod::CountersMultiplied { .. }
                    | kiln_cards::ir::RuleMod::CountersAdded { .. }
                    | kiln_cards::ir::RuleMod::LifeGainMultiplied(_)
                    | kiln_cards::ir::RuleMod::DamageMultiplied { .. }
                    | kiln_cards::ir::RuleMod::AttachedDamageMultiplied(_)
                    | kiln_cards::ir::RuleMod::CantAttackUnlessDefenderControls(_)
                    | kiln_cards::ir::RuleMod::CantAttackIfDefenderControls(_)
                    | kiln_cards::ir::RuleMod::CantBeBlockedIfDefenderControls(_)
                    | kiln_cards::ir::RuleMod::AllPlayersCastAsThoughFlash
                    | kiln_cards::ir::RuleMod::OneNonartifactSpellEachTurn
                    | kiln_cards::ir::RuleMod::OpponentsCastOnlyFromHand
                    | kiln_cards::ir::RuleMod::OpponentsNoncreatureManaValueAtMostLands
                    | kiln_cards::ir::RuleMod::AnyColorForCreatureAbilities
                    | kiln_cards::ir::RuleMod::SpendManaAsAnyColor
                    | kiln_cards::ir::RuleMod::GraveyardLibraryLock
                    | kiln_cards::ir::RuleMod::GraveyardPermanentsCantEnter
                    | kiln_cards::ir::RuleMod::SpellsCastFromExileHaveConvoke
                    | kiln_cards::ir::RuleMod::NoncreatureSpellsCastFromExileHaveConvoke
                    | kiln_cards::ir::RuleMod::LandsTappedForTwoMakeOneColorless
                    | kiln_cards::ir::RuleMod::CostMorePerOtherSpellThisTurn
                    | kiln_cards::ir::RuleMod::NoNoncreatureFromGraveyardOrExile
                    | kiln_cards::ir::RuleMod::OpponentsSearchTopFour
                    | kiln_cards::ir::RuleMod::PlayFromTopPayingLife
                    | kiln_cards::ir::RuleMod::PlayFromTop { .. }
                    | kiln_cards::ir::RuleMod::LookAtTop
                    | kiln_cards::ir::RuleMod::TopRevealed
                    | kiln_cards::ir::RuleMod::SplitSecondIfArtifactMana
                    | kiln_cards::ir::RuleMod::NonHumansAssignAsThoughUnblocked
                    | kiln_cards::ir::RuleMod::AssignAsThoughUnblocked
                    | kiln_cards::ir::RuleMod::NoncombatDamageToOpponentsPlus(_)
                    | kiln_cards::ir::RuleMod::NoLegendRule
                    | kiln_cards::ir::RuleMod::AbilitiesAsThoughHaste
            )
    )
}

pub(crate) fn is_layer_static(e: &StaticEffect) -> bool {
    match e {
        StaticEffect::Multi(v) => v.iter().any(is_layer_static),
        e => layer_of(Part::Static(e)).is_some(),
    }
}

/// The working state of the computation: battlefield order, printed values.
#[derive(Clone)]
struct Board {
    /// The battlefield's permanents first (`ids[..on_battlefield]`), then,
    /// if a static applies outside the battlefield, other objects.
    on_battlefield: usize,
    ids: Vec<ObjectId>,
    chars: Vec<Characteristics>,
    touched: Vec<bool>,
    /// Board position by arena slot (`u32::MAX`: not on the board).
    slot: Vec<u32>,
}

impl Board {
    /// The board position of `id`.
    fn pos(&self, id: ObjectId) -> Option<usize> {
        let i = *self.slot.get(id.index as usize)? as usize;
        (self.ids.get(i) == Some(&id)).then_some(i)
    }
}

impl Game {
    /// A new timestamp (CR 613.7).
    pub(crate) fn next_timestamp(&mut self) -> u64 {
        self.timestamp += 1;
        self.timestamp
    }

    /// Characteristics may have changed: the next read recomputes.
    #[inline]
    pub(crate) fn bump_layers(&mut self) {
        self.layer_epoch += 1;
    }

    /// Combat or tapped status changed: recompute the layers if a static
    /// depends on it.
    pub(crate) fn bump_state_statics(&mut self) {
        if self.pool.state_sensitive_statics() {
            self.bump_layers();
        }
    }

    /// Whether the layers can change anything in this game.
    #[inline]
    pub(crate) fn layers_live(&self) -> bool {
        !self.effects.is_empty() || self.pool.has_layer_statics()
    }

    /// Object `id`'s characteristics (CR 613). Layers apply to permanents
    /// on the battlefield; elsewhere an object has its printed values.
    #[inline]
    pub(crate) fn chars(&self, id: ObjectId) -> Option<Chars<'_>> {
        let o = self.obj(id)?;
        let printed = || Chars::Printed {
            def_id: o.def,
            def: self.def(o.def),
            controller: o.controller,
        };
        if !self.layers_live()
            || (o.zone != ZoneId::Battlefield && !self.pool.has_outside_statics())
            || self.layer_cache.computing.load(Ordering::Relaxed)
            || self.layer_cache.empty_at.load(Ordering::Relaxed) == self.layer_epoch
        {
            return Some(printed());
        }
        let state = self.layer_state();
        match state.changed.binary_search_by_key(&id, |(k, _)| *k) {
            Ok(i) => Some(Chars::Computed(state, i)),
            Err(_) => Some(printed()),
        }
    }

    /// The cached layer state, recomputed if the epoch moved.
    fn layer_state(&self) -> Arc<LayerState> {
        let lock = || {
            self.layer_cache
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if let Some(s) = lock().as_ref()
            && s.epoch == self.layer_epoch
        {
            return Arc::clone(s);
        }
        // Not holding the lock: computing may read characteristics.
        self.layer_cache.computing.store(true, Ordering::Relaxed);
        let s = Arc::new(self.compute_layers());
        self.layer_cache.computing.store(false, Ordering::Relaxed);
        if s.changed.is_empty() {
            self.layer_cache
                .empty_at
                .store(self.layer_epoch, Ordering::Relaxed);
        }
        *lock() = Some(Arc::clone(&s));
        s
    }

    /// Invariant: the cache matches a fresh computation (a missed epoch bump
    /// would show as a difference).
    /// `None` if fresh; otherwise what differs.
    pub(crate) fn layer_cache_diff(&self) -> Option<String> {
        if !self.layers_live() {
            return None;
        }
        let cached = self
            .layer_cache
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        if cached.epoch != self.layer_epoch {
            return None;
        }
        self.layer_cache.computing.store(true, Ordering::Relaxed);
        let fresh = self.compute_layers();
        self.layer_cache.computing.store(false, Ordering::Relaxed);
        if *cached == fresh {
            return None;
        }
        let name = |id: ObjectId| {
            self.obj(id).map_or_else(
                || format!("{id}"),
                |o| format!("{id} {}", self.def(o.def).name),
            )
        };
        let mut out = Vec::new();
        for (id, c) in &cached.changed {
            match fresh.changed.iter().find(|(f, _)| f == id) {
                None => out.push(format!("{} only cached: {c:?}", name(*id))),
                Some((_, f)) if f != c => {
                    out.push(format!("{}: cached {c:?} fresh {f:?}", name(*id)));
                }
                Some(_) => {}
            }
        }
        for (id, f) in &fresh.changed {
            if !cached.changed.iter().any(|(c, _)| c == id) {
                out.push(format!("{} only fresh: {f:?}", name(*id)));
            }
        }
        Some(out.join("; "))
    }

    fn printed_chars(&self, id: ObjectId) -> Option<Characteristics> {
        let o = self.obj(id)?;
        let def = self.def(o.def);
        Some(Characteristics {
            def: o.def,
            type_line: self.printed_type_line(o.def),
            colors: def.colors,
            abilities: printed_refs(o.def, def),
            keywords: def.keywords,
            power: def.power,
            toughness: def.toughness,
            base_power: def.power,
            controller: o.controller,
            name: None,
        })
    }

    /// A definition's printed type line, shared (allocated once per game).
    fn printed_type_line(&self, def: DefId) -> Arc<TypeLine> {
        let mut cache = self
            .layer_cache
            .printed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let i = def.0 as usize;
        if cache.len() <= i {
            cache.resize(i + 1, None);
        }
        Arc::clone(cache[i].get_or_insert_with(|| Arc::new(self.def(def).type_line.clone())))
    }

    /// Layer 1a (CR 613.2a, 707.2): the object takes on copiable values.
    fn apply_copy(&self, c: &mut Characteristics, cv: &CopyValues) {
        let def = self.def(cv.def);
        c.def = cv.def;
        c.name = cv.extra.name;
        c.type_line = self.printed_type_line(cv.def);
        if cv.only_types {
            // CR 205.1a: subtypes of the lost card types go too.
            let tl = Arc::make_mut(&mut c.type_line);
            tl.card_types.clear();
            let artifact = cv.types.contains(&CardType::Artifact);
            tl.subtypes
                .retain(|s| artifact && ARTIFACT_TYPES.contains(&s.0.as_str()));
        }
        for t in &cv.types {
            if !c.type_line.card_types.contains(t) {
                Arc::make_mut(&mut c.type_line).card_types.push(*t);
            }
        }
        if cv.extra.set_creature_types {
            // CR 205.1a: subtypes of its other card types stay.
            Arc::make_mut(&mut c.type_line).subtypes.retain(|s| {
                NONCREATURE_TYPES.contains(&s.0.as_str()) || ARTIFACT_TYPES.contains(&s.0.as_str())
            });
        }
        for st in &cv.subtypes {
            if !c.type_line.subtypes.contains(st) {
                Arc::make_mut(&mut c.type_line).subtypes.push(st.clone());
            }
        }
        if cv.not_legendary {
            Arc::make_mut(&mut c.type_line)
                .supertypes
                .retain(|s| *s != Supertype::Legendary);
        }
        c.colors = def.colors;
        c.abilities = printed_refs(cv.def, def);
        c.keywords = def.keywords;
        for r in &cv.abilities {
            c.abilities.push(*r);
            if let Some(Ability::Keyword(k)) = self.ability_at(*r)
                && let Some(bit) = Keywords::of_ir(k)
            {
                c.keywords = c.keywords.with(bit);
            }
        }
        c.power = def.power;
        c.toughness = def.toughness;
        if let Some(set) = cv.extra.set_colors {
            c.colors = set;
        }
        if let Some(add) = cv.extra.add_colors {
            c.colors = c.colors.union(add);
        }
        if let Some((p, t)) = cv.extra.base_pt {
            c.power = Some(p);
            c.toughness = Some(t);
        }
    }

    /// The copiable values of `id` (CR 707.2): its definition, or what its
    /// latest copy effect made it, exceptions included (CR 707.9b).
    pub(crate) fn copiable_values(&self, id: ObjectId) -> Option<CopyValues> {
        let o = self.obj(id)?;
        let latest = self
            .effects
            .iter()
            .filter(|e| e.affected.contains(&id))
            .filter_map(|e| match &e.effect {
                LayerEffect::Copy(cv) => Some((e.timestamp, cv)),
                _ => None,
            })
            .max_by_key(|(t, _)| *t);
        Some(match latest {
            Some((_, cv)) => (**cv).clone(),
            None => CopyValues {
                def: o.def,
                types: SmallVec::new(),
                subtypes: SmallVec::new(),
                abilities: SmallVec::new(),
                not_legendary: false,
                only_types: false,
                extra: CopyExtra::default(),
            },
        })
    }

    /// A copy effect on `id` for as long as it exists (CR 707.2).
    pub(crate) fn add_copy_effect(&mut self, id: ObjectId, cv: CopyValues) {
        self.add_effect(
            SmallVec::from_elem(id, 1),
            LayerEffect::Copy(Box::new(cv)),
            Duration::Permanent,
        );
    }

    /// Applies the layers to the whole battlefield (CR 613.1–613.8).
    fn compute_layers(&self) -> LayerState {
        let empty = || LayerState {
            epoch: self.layer_epoch,
            changed: Vec::new(),
            rules: self.compute_rules(&[]),
        };
        // Nothing can apply: every permanent has its printed values
        // (counters are added on the printed path).
        if self.effects.is_empty() && !self.pool.has_layer_statics() {
            return empty();
        }
        let mut ids: Vec<ObjectId> = Vec::with_capacity(self.battlefield.len());
        let mut chars: Vec<Characteristics> = Vec::with_capacity(self.battlefield.len());
        let mut slot = vec![u32::MAX; self.objects.slot_count()];
        for &id in &self.battlefield {
            if let Some(c) = self.printed_chars(id) {
                if let Some(s) = slot.get_mut(id.index as usize) {
                    *s = u32::try_from(ids.len()).unwrap_or(u32::MAX);
                }
                ids.push(id);
                chars.push(c);
            }
        }
        let n = chars.len();
        let mut board = Board {
            on_battlefield: n,
            ids,
            chars,
            touched: vec![false; n],
            slot,
        };
        // Layer 1a: copy effects, in timestamp order (CR 613.2a, 613.7).
        let mut copies: SmallVec<[&ContinuousEffect; 4]> = self
            .effects
            .iter()
            .filter(|e| matches!(e.effect, LayerEffect::Copy(_)))
            .collect();
        copies.sort_by_key(|e| e.timestamp);
        for e in &copies {
            let LayerEffect::Copy(cv) = &e.effect else {
                continue;
            };
            for id in &e.affected {
                if let Some(i) = board.pos(*id) {
                    self.apply_copy(&mut board.chars[i], cv);
                    board.touched[i] = true;
                }
            }
        }
        // Layer 3: text-changing effects (CR 613.1c), in timestamp order;
        // static abilities then come from the changed text.
        let mut texts: SmallVec<[&ContinuousEffect; 2]> = self
            .effects
            .iter()
            .filter(|e| matches!(e.effect, LayerEffect::TextBox(_)))
            .collect();
        texts.sort_by_key(|e| e.timestamp);
        for e in &texts {
            let LayerEffect::TextBox(d) = e.effect else {
                continue;
            };
            let def = self.def(d);
            for id in &e.affected {
                if let Some(i) = board.pos(*id) {
                    let c = &mut board.chars[i];
                    c.keywords = def.keywords;
                    c.abilities = (0..def.printed_abilities().len())
                        .filter_map(|a| u8::try_from(a).ok())
                        .map(|ability| AbilityRef { def: d, ability })
                        .collect();
                    board.touched[i] = true;
                }
            }
        }
        // Static abilities come from what the objects are after layers 1-3.
        let mut live = self.live_effects(&board);
        if live.is_empty() && copies.is_empty() && texts.is_empty() {
            return empty();
        }
        // "The same is true for [spells] you control and [cards] you own
        // that aren't on the battlefield" (CR 611.3a): those objects join the
        // board after the live statics are found, so their own statics don't
        // apply; only such statics reach them (`affected_set`).
        if self.pool.has_outside_statics()
            && live.iter().any(|l| {
                l.parts
                    .iter()
                    .any(|p| matches!(p, Part::Static(e) if outside_static(e)))
            })
        {
            for (id, o) in self.objects.iter() {
                if o.zone == ZoneId::Battlefield || board.pos(id).is_some() {
                    continue;
                }
                if let Some(c) = self.printed_chars(id) {
                    if let Some(s) = board.slot.get_mut(id.index as usize) {
                        *s = u32::try_from(board.ids.len()).unwrap_or(u32::MAX);
                    }
                    board.ids.push(id);
                    board.chars.push(c);
                    board.touched.push(false);
                }
            }
        }
        // Layers in order; 7c also holds counters (CR 613.4c).
        for layer in [4u8, 5, 6, 72, 73, 74] {
            // The effects with a part in this layer, in timestamp order, and
            // which of them have applied. Many "until end of turn" effects
            // (a pump activated again and again) made rebuilding the whole
            // candidate list for every pick cubic in the number of effects.
            let in_layer: Vec<usize> = (0..live.len())
                .filter(|&i| live[i].parts.iter().any(|p| layer_of(*p) == Some(layer)))
                .collect();
            let mut done = vec![false; in_layer.len()];
            let mut first = 0;
            loop {
                while first < in_layer.len() && done[first] {
                    first += 1;
                }
                let ready = |k: usize| {
                    let i = in_layer[k];
                    !done[k] && (live[i].set.is_some() || self.exists(&board, &live[i]))
                };
                let k = if matches!(layer, 4 | 6) {
                    // CR 613.8: dependencies can reorder these layers.
                    let cands: SmallVec<[usize; 8]> = (first..in_layer.len())
                        .filter(|&k| ready(k))
                        .map(|k| in_layer[k])
                        .collect();
                    if cands.is_empty() {
                        break;
                    }
                    let pick = self.next_to_apply(&board, &live, &cands, layer);
                    in_layer.binary_search(&pick).unwrap_or(first)
                } else {
                    // Elsewhere the earliest applicable one goes next (CR
                    // 613.7), as `next_to_apply` would choose.
                    match (first..in_layer.len()).find(|&k| ready(k)) {
                        Some(k) => k,
                        None => break,
                    }
                };
                let pick = in_layer[k];
                let set = match live[pick].set.clone() {
                    Some(s) => s,
                    None => self.affected_set(&board, &live[pick], layer),
                };
                self.apply_parts(&mut board, &live[pick], layer, &set);
                live[pick].set = Some(set);
                done[k] = true;
            }
            // CR 208.4: base power is what layers 1-7b made it.
            if layer == 72 {
                for c in &mut board.chars {
                    c.base_power = c.power;
                }
            }
            if layer == 73 {
                for (i, id) in board.ids.iter().enumerate() {
                    let (dp, dt) = self.counter_pt(*id);
                    if (dp, dt) != (0, 0) {
                        let c = &mut board.chars[i];
                        c.power = c.power.map(|p| p.saturating_add(dp));
                        c.toughness = c.toughness.map(|t| t.saturating_add(dt));
                        board.touched[i] = true;
                    }
                }
            }
        }
        let mut changed: Vec<(ObjectId, Characteristics)> = board
            .ids
            .into_iter()
            .zip(board.chars)
            .zip(board.touched)
            .filter_map(|((id, c), t)| t.then_some((id, c)))
            .collect();
        changed.sort_by_key(|(id, _)| *id);
        let rules = self.compute_rules(&changed);
        LayerState {
            epoch: self.layer_epoch,
            changed,
            rules,
        }
    }

    /// The rule statics in effect: on permanents that have them after the
    /// layers, with their conditions holding.
    fn compute_rules(
        &self,
        changed: &[(ObjectId, Characteristics)],
    ) -> Vec<(ObjectId, PlayerId, AbilityRef)> {
        let mut out = Vec::new();
        if !self.pool.has_rule_statics() {
            return out;
        }
        for &id in &self.battlefield {
            let Some(o) = self.obj(id) else { continue };
            let computed = changed
                .binary_search_by_key(&id, |(k, _)| *k)
                .ok()
                .map(|i| &changed[i].1);
            let refs: SmallVec<[AbilityRef; 6]> = match computed {
                Some(c) => c.abilities.clone(),
                None => (0..self.def(o.def).printed_abilities().len())
                    .filter_map(|i| u8::try_from(i).ok())
                    .map(|ability| AbilityRef {
                        def: o.def,
                        ability,
                    })
                    .collect(),
            };
            let controller = computed.map_or(o.controller, |c| c.controller);
            for r in refs {
                let Some(Ability::Static(s)) = self.ability_at(r) else {
                    continue;
                };
                if is_rule_static(&s.effect)
                    && s.condition
                        .as_ref()
                        .is_none_or(|c| self.condition(&EffectCtx::new(r, id, controller), c))
                {
                    out.push((id, controller, r));
                }
            }
        }
        // CR 114.4: an emblem's abilities function in the command zone.
        for &id in &self.cmd.zone {
            let Some(o) = self.obj(id) else { continue };
            if !self.def(o.def).emblem {
                continue;
            }
            for (i, a) in self.def(o.def).printed_abilities().iter().enumerate() {
                if let Ability::Static(s) = a
                    && is_rule_static(&s.effect)
                    && s.condition.is_none()
                    && let Ok(ability) = u8::try_from(i)
                {
                    out.push((
                        id,
                        o.controller,
                        AbilityRef {
                            def: o.def,
                            ability,
                        },
                    ));
                }
            }
        }
        out
    }

    /// The rule statics in effect now (cached with the layers).
    pub(crate) fn rule_statics(&self) -> Option<Arc<LayerState>> {
        if !self.pool.has_rule_statics() || self.layer_cache.computing.load(Ordering::Relaxed) {
            return None;
        }
        Some(self.layer_state())
    }

    /// Every continuous effect: stored ones and the static abilities of
    /// permanents (CR 611.3), in timestamp order (CR 613.7).
    fn live_effects(&self, board: &Board) -> Vec<Live<'_>> {
        let mut out: Vec<Live<'_>> = Vec::new();
        for e in &self.effects {
            // Copy effects apply first (above); control is on the objects.
            if matches!(
                e.effect,
                LayerEffect::Copy(_) | LayerEffect::Control { .. } | LayerEffect::TextBox(_)
            ) {
                continue;
            }
            out.push(Live {
                timestamp: e.timestamp,
                source: None,
                controller: PlayerId(0),
                condition: None,
                parts: SmallVec::from_elem(Part::Stored(e), 1),
                set: Some(e.affected.iter().copied().collect()),
            });
        }
        if self.pool.has_layer_statics() {
            for (i, &id) in board.ids.iter().enumerate() {
                let Some(o) = self.obj(id) else { continue };
                let c = &board.chars[i];
                for &r in &c.abilities {
                    let Some(Ability::Static(s)) = self.ability_at(r) else {
                        continue;
                    };
                    if !is_layer_static(&s.effect) {
                        continue;
                    }
                    let parts: SmallVec<[Part<'_>; 2]> = match &s.effect {
                        StaticEffect::Multi(v) => v.iter().map(Part::Static).collect(),
                        e => SmallVec::from_elem(Part::Static(e), 1),
                    };
                    out.push(Live {
                        timestamp: o.timestamp,
                        source: Some((id, r)),
                        controller: c.controller,
                        condition: s.condition.as_ref(),
                        parts,
                        set: None,
                    });
                }
            }
            // CR 114.4: an emblem's static abilities function from the
            // command zone (The Ring's, CR 701.54c); it isn't on the board,
            // so it's no source there.
            for &id in &self.cmd.zone {
                let Some(o) = self.obj(id) else { continue };
                if !self.def(o.def).emblem {
                    continue;
                }
                for a in self.def(o.def).printed_abilities() {
                    let Ability::Static(s) = a else { continue };
                    if !is_layer_static(&s.effect) || s.condition.is_some() {
                        continue;
                    }
                    let parts: SmallVec<[Part<'_>; 2]> = match &s.effect {
                        StaticEffect::Multi(v) => v.iter().map(Part::Static).collect(),
                        e => SmallVec::from_elem(Part::Static(e), 1),
                    };
                    out.push(Live {
                        timestamp: o.timestamp,
                        source: None,
                        controller: o.controller,
                        condition: None,
                        parts,
                        set: None,
                    });
                }
            }
        }
        out.sort_by_key(|l| l.timestamp);
        out
    }

    /// Whether an effect's static ability still exists: its source still has
    /// it, and its condition holds (CR 611.3a).
    fn exists(&self, board: &Board, l: &Live<'_>) -> bool {
        let Some((source, ability)) = l.source else {
            return true;
        };
        let has = board
            .pos(source)
            .is_some_and(|i| board.chars[i].abilities.contains(&ability));
        has && l.condition.is_none_or(|c| {
            let ctx = EffectCtx::new(ability, source, l.controller);
            self.condition(&ctx, c)
        })
    }

    /// The objects an effect's part in `layer` applies to, now.
    fn affected_set(&self, board: &Board, l: &Live<'_>, layer: u8) -> SmallVec<[ObjectId; 8]> {
        let Some(part) = l.parts.iter().find(|p| layer_of(**p) == Some(layer)) else {
            return SmallVec::new();
        };
        let Some(f) = filter_of(*part) else {
            return SmallVec::new();
        };
        let this = l.source.map(|(s, _)| s);
        let types = TypeWords::of(f);
        let outside = matches!(part, Part::Static(e) if outside_static(e));
        // "land cards in your library": only that zone (Rootpath Purifier).
        let only_zone = match part {
            Part::Static(StaticEffect::AddSupertype { outside_zone, .. }) => *outside_zone,
            _ => None,
        };
        board
            .ids
            .iter()
            .enumerate()
            // Off the battlefield, only a permanent spell or card (CR 110.4,
            // 110.4b).
            .filter(|(i, _)| {
                *i < board.on_battlefield
                    || (outside
                        && only_zone.is_none_or(|z| {
                            self.obj(board.ids[*i]).is_some_and(|o| match z {
                                kiln_cards::ir::ZoneName::Library => {
                                    matches!(o.zone, ZoneId::Library(_))
                                }
                                kiln_cards::ir::ZoneName::Hand => matches!(o.zone, ZoneId::Hand(_)),
                                kiln_cards::ir::ZoneName::Graveyard => {
                                    matches!(o.zone, ZoneId::Graveyard(_))
                                }
                                _ => false,
                            })
                        })
                        && [
                            CardType::Artifact,
                            CardType::Battle,
                            CardType::Creature,
                            CardType::Enchantment,
                            CardType::Land,
                            CardType::Planeswalker,
                        ]
                        .iter()
                        .any(|t| board.chars[*i].type_line.has_type(*t)))
            })
            .filter(|(i, id)| {
                self.chars_match_with(&board.chars[*i], **id, f, &types, l.controller, this)
            })
            .map(|(_, id)| *id)
            .collect()
    }

    /// `matches_filter` against working characteristics `c` of object `id`.
    fn chars_match(
        &self,
        c: &Characteristics,
        id: ObjectId,
        f: &ObjectFilter,
        you: PlayerId,
        this: Option<ObjectId>,
    ) -> bool {
        self.chars_match_with(c, id, f, &TypeWords::of(f), you, this)
    }

    /// [`Game::chars_match`] with the filter's type words already resolved;
    /// cheap checks first.
    fn chars_match_with(
        &self,
        c: &Characteristics,
        id: ObjectId,
        f: &ObjectFilter,
        w: &TypeWords,
        you: PlayerId,
        this: Option<ObjectId>,
    ) -> bool {
        if (f.this && this != Some(id)) || (f.other && this == Some(id)) {
            return false;
        }
        // CR 201.2: "named [this card]" (Relentless Rats).
        if f.same_name
            && !this
                .and_then(|s| self.obj(s))
                .is_some_and(|o| self.def(o.def).name == self.def(c.name.unwrap_or(c.def)).name)
        {
            return false;
        }
        // "your Ring-bearer" (CR 701.54e).
        if f.ring_bearer && !(c.controller == you && self.ring_bearer_raw(you) == Some(id)) {
            return false;
        }
        // "each creature that convoked ~" (CR 702.51a).
        if f.convoked
            && !this.is_some_and(|s| self.convoked.iter().any(|&(sp, c)| sp == s && c == id))
        {
            return false;
        }
        if !self.player_rel(f.controller, you, c.controller) {
            return false;
        }
        let t = &c.type_line;
        if (!w.types.is_empty() && !w.types.iter().any(|x| t.card_types.contains(x)))
            || w.not_types.iter().any(|x| t.card_types.contains(x))
            || !w.also_types.iter().all(|x| t.card_types.contains(x))
            || (!w.supertypes.is_empty() && !w.supertypes.iter().any(|x| t.supertypes.contains(x)))
            || w.not_supertypes.iter().any(|x| t.supertypes.contains(x))
            || (f.historic && !crate::targets::historic(t))
        {
            return false;
        }
        if f.attached && !self.is_attached_to(this, id) {
            return false;
        }
        // "each Equipment attached to it" (Loxodon Punisher; CR 301.5).
        if f.attached_to_this && !this.is_some_and(|s| self.is_attached_to(Some(id), s)) {
            return false;
        }
        // "enchanted permanents" (CR 303.4b).
        if f.enchanted && !self.is_enchanted(id) {
            return false;
        }
        // "creatures with flying" / "without flying": the keywords it has at
        // this point in the layers (CR 613.1f applies ability changes before
        // layer 7). A keyword with a cost matches any of its kind for "with".
        let has_kw = |k: &kiln_cards::ir::Keyword, any_cost: bool| {
            match Keywords::of_ir(k) {
            Some(bit) => c.keywords.has(bit),
            None => c.abilities.iter().any(|r| {
                matches!(self.ability_at(*r), Some(Ability::Keyword(x))
                    if if any_cost { std::mem::discriminant(x) == std::mem::discriminant(k) } else { x == k })
            }),
        }
        };
        if (!f.with_keyword.is_empty() && !f.with_keyword.iter().any(|k| has_kw(k, true)))
            || f.without_keyword.iter().any(|k| has_kw(k, false))
        {
            return false;
        }
        let has_sub = |w: &String| t.subtypes.iter().any(|s| s.0.eq_ignore_ascii_case(w));
        if let Some(k) = f.with_counter
            && self.counters_on(id, k) == 0
        {
            return false;
        }
        // Names from the working characteristics (no layer recursion).
        if f.different_name
            && this.is_some_and(|s| {
                self.obj(s)
                    .is_some_and(|o| self.def(o.def).name == self.def(c.name.unwrap_or(c.def)).name)
            })
        {
            return false;
        }
        // "of the chosen color" (CR 105.2).
        if f.chosen_color
            && !this
                .and_then(|s| self.object_var(s, "chosen_color"))
                .and_then(|i| {
                    kiln_types::Color::ALL
                        .get(usize::try_from(i).ok()?)
                        .copied()
                })
                .is_some_and(|col| c.colors.contains(col))
        {
            return false;
        }
        // "of the chosen type" (CR 614.12).
        if let Some(store) = &f.chosen_subtype
            && self
                .chosen_creature_type(this, store)
                .is_some_and(|w| t.subtypes.iter().any(|s| s.0.eq_ignore_ascii_case(w)))
                == f.not_chosen_subtype
        {
            return false;
        }
        let def = self.def(c.def);
        (f.subtypes.is_empty() || f.subtypes.iter().any(has_sub))
            && !f.not_subtypes.iter().any(has_sub)
            && f.color.as_ref().is_none_or(|letters| {
                letters
                    .chars()
                    .filter_map(Color::from_letter)
                    .any(|col| c.colors.contains(col))
            })
            && f.not_color.as_ref().is_none_or(|letters| {
                !letters
                    .chars()
                    .filter_map(Color::from_letter)
                    .any(|col| c.colors.contains(col))
            })
            && (!f.colorless || c.colors == kiln_types::Colors::COLORLESS)
            && (!f.multicolored || c.colors.len() >= 2)
            // Token status isn't copiable (CR 707.2): the object's own.
            && f.token.is_none_or(|tok| self.obj(id).is_some_and(|o| self.def(o.def).token == tok))
            && f.min_mana_value.is_none_or(|m| def.mana_value() >= m)
            && f.max_mana_value.is_none_or(|m| def.mana_value() <= m)
            && (f.mana_cost_in.is_empty()
                || def
                    .mana_cost
                    .as_ref()
                    .is_some_and(|m| f.mana_cost_in.contains(&m.to_string())))
            && (f.any_of.is_empty()
                || f.any_of.iter().any(|h| self.chars_match(c, id, h, you, this)))
            && f.max_power.is_none_or(|m| c.power.unwrap_or(0) <= m)
            && f.min_power.is_none_or(|m| c.power.unwrap_or(0) >= m)
            && f.tapped.is_none_or(|t| self.obj(id).is_some_and(|o| o.tapped == t))
            && f.max_toughness.is_none_or(|m| c.toughness.unwrap_or(0) <= m)
            && f.min_toughness.is_none_or(|m| c.toughness.unwrap_or(0) >= m)
            // "attacking creatures you control get +1/+0" (Iron Man, Tony
            // Stark): only creatures in combat (CR 506.4, 508.1k, 509.1g).
            && (!f.attacking || self.combat.as_ref().is_some_and(|cb| cb.attacker(id).is_some()))
            && (!f.blocking || self.combat.as_ref().is_some_and(|cb| cb.is_blocking(id)))
            && (!f.attacking_or_blocking
                || self
                    .combat
                    .as_ref()
                    .is_some_and(|cb| cb.attacker(id).is_some() || cb.is_blocking(id)))
    }

    /// CR 613.8: the next effect to apply among `cands` (all in one layer):
    /// the earliest one that doesn't depend on another candidate. A
    /// dependency loop falls back to timestamp order (CR 613.8b).
    fn next_to_apply(&self, board: &Board, live: &[Live<'_>], cands: &[usize], layer: u8) -> usize {
        // Only type- and ability-changing effects can change another effect's
        // existence or what it applies to.
        if cands.len() < 2 || !matches!(layer, 4 | 6) {
            return cands[0];
        }
        // What applying each candidate would make of the objects it affects,
        // worked out once per candidate rather than once per pair.
        let mut changes: Vec<Option<Vec<(ObjectId, usize, Characteristics)>>> =
            vec![None; cands.len()];
        for &a in cands {
            // Once started, an effect keeps applying to the same objects
            // (CR 613.6): it depends on nothing.
            if live[a].set.is_some() {
                return a;
            }
            let mut depends = false;
            for (k, &b) in cands.iter().enumerate() {
                if b == a {
                    continue;
                }
                let ch = changes[k].get_or_insert_with(|| self.changes_of(board, &live[b], layer));
                if self.depends_on(board, &live[a], ch, layer) {
                    depends = true;
                    break;
                }
            }
            if !depends {
                return a;
            }
        }
        cands[0]
    }

    /// The objects effect `b` affects in `layer`, with their board position
    /// and their characteristics after `b` applies.
    fn changes_of(
        &self,
        board: &Board,
        b: &Live<'_>,
        layer: u8,
    ) -> Vec<(ObjectId, usize, Characteristics)> {
        let set_b = b
            .set
            .clone()
            .unwrap_or_else(|| self.affected_set(board, b, layer));
        let mut out = Vec::with_capacity(set_b.len());
        for id in set_b {
            let Some(i) = board.pos(id) else {
                continue;
            };
            let mut after = board.chars[i].clone();
            for part in b.parts.iter().filter(|p| layer_of(**p) == Some(layer)) {
                self.apply_part(&mut after, *part, b.source.map(|(s, _)| s));
            }
            out.push((id, i, after));
        }
        out
    }

    /// CR 613.8a: whether applying an effect (its `changes_of`) would change
    /// whether `a` exists or what it applies to. That effect changes only the
    /// objects it affects, so only those are re-checked.
    fn depends_on(
        &self,
        board: &Board,
        a: &Live<'_>,
        changes: &[(ObjectId, usize, Characteristics)],
        layer: u8,
    ) -> bool {
        let filter_a = a
            .parts
            .iter()
            .find(|p| layer_of(**p) == Some(layer))
            .and_then(|p| filter_of(*p));
        let this_a = a.source.map(|(s, _)| s);
        for (id, i, after) in changes {
            let before = &board.chars[*i];
            if let Some((source, ability)) = a.source
                && source == *id
                && before.abilities.contains(&ability) != after.abilities.contains(&ability)
            {
                return true;
            }
            if let Some(f) = filter_a
                && self.chars_match(before, *id, f, a.controller, this_a)
                    != self.chars_match(after, *id, f, a.controller, this_a)
            {
                return true;
            }
        }
        false
    }

    /// Applies an effect's parts in `layer` to `set`.
    fn apply_parts(&self, board: &mut Board, l: &Live<'_>, layer: u8, set: &[ObjectId]) {
        for part in l.parts.iter().filter(|p| layer_of(**p) == Some(layer)) {
            // The activated abilities of the cards linked to the source
            // (CR 607.2a), as references into their definitions.
            if let Part::Static(StaticEffect::GrantLinkedAbilities { linked, cards, .. }) = part {
                let Some((source, _)) = l.source else {
                    continue;
                };
                let mut refs: SmallVec<[AbilityRef; 4]> = SmallVec::new();
                for (_, _, ids) in self
                    .linked
                    .iter()
                    .filter(|(s, k, _)| *s == source && k == linked)
                {
                    for &card in ids {
                        let Some(o) = self.obj(card) else { continue };
                        if o.zone != ZoneId::Exile
                            || !crate::triggers::card_matches(
                                self,
                                self.def(o.def),
                                o.controller,
                                cards,
                                l.controller,
                            )
                        {
                            continue;
                        }
                        for (i, a) in self.def(o.def).printed_abilities().iter().enumerate() {
                            if matches!(a, Ability::Activated(_))
                                && let Ok(ability) = u8::try_from(i)
                            {
                                refs.push(AbilityRef {
                                    def: o.def,
                                    ability,
                                });
                            }
                        }
                    }
                }
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        for r in &refs {
                            if !board.chars[i].abilities.contains(r) {
                                board.chars[i].abilities.push(*r);
                            }
                        }
                    }
                }
                continue;
            }
            // The activated abilities [from] has now, as references (CR 613.1f).
            if let Part::Static(StaticEffect::GrantActivatedAbilitiesOf { from, .. }) = part {
                let this = l.source.map(|(s, _)| s);
                let mut refs: SmallVec<[AbilityRef; 4]> = SmallVec::new();
                // "all creature cards in all graveyards" (Necrotic Ooze): the
                // cards' printed activated abilities, in turn order.
                if from.zone == Some(kiln_cards::ir::ZoneName::Graveyard) {
                    let mut cards = from.clone();
                    cards.zone = None;
                    for p in &self.players {
                        for &card in &p.graveyard {
                            let Some(o) = self.obj(card) else { continue };
                            if !crate::triggers::card_matches(
                                self,
                                self.def(o.def),
                                o.owner,
                                &cards,
                                l.controller,
                            ) {
                                continue;
                            }
                            for (i, a) in self.def(o.def).printed_abilities().iter().enumerate() {
                                if matches!(a, Ability::Activated(_))
                                    && let Ok(ability) = u8::try_from(i)
                                {
                                    let r = AbilityRef {
                                        def: o.def,
                                        ability,
                                    };
                                    if !refs.contains(&r) {
                                        refs.push(r);
                                    }
                                }
                            }
                        }
                    }
                }
                for (id, c) in board.ids.iter().zip(&board.chars) {
                    if from.zone == Some(kiln_cards::ir::ZoneName::Graveyard) {
                        break;
                    }
                    if !self.chars_match(c, *id, from, l.controller, this) {
                        continue;
                    }
                    for r in &c.abilities {
                        if matches!(self.ability_at(*r), Some(Ability::Activated(_)))
                            && !refs.contains(r)
                        {
                            refs.push(*r);
                        }
                    }
                }
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        for r in &refs {
                            if !board.chars[i].abilities.contains(r) {
                                board.chars[i].abilities.push(*r);
                            }
                        }
                    }
                }
                continue;
            }
            // CR 604.3, 607.2a: "the number of cards exiled with it", those
            // still in exile (a card that left is a new object, CR 400.7).
            if let Part::Static(StaticEffect::SetBasePt {
                power: BasePt::CountLinked(name),
                ..
            }) = part
            {
                let n = l
                    .source
                    .map(|(s, _)| self.linked_cards(s, name))
                    .unwrap_or_default()
                    .iter()
                    .filter(|id| self.obj(**id).is_some_and(|o| o.zone == ZoneId::Exile))
                    .count();
                let n = i32::try_from(n).unwrap_or(i32::MAX);
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        board.chars[i].power = Some(n);
                        board.chars[i].toughness = Some(n);
                    }
                }
                continue;
            }
            // CR 702.167c: "the total power of the exiled cards used to craft
            // it" (their printed power, as cards in exile).
            if let Part::Static(StaticEffect::SetBasePt {
                power: BasePt::TotalPowerOfLinked(name),
                ..
            }) = part
            {
                let total: i32 = l
                    .source
                    .map(|(s, _)| self.linked_cards(s, name))
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|id| self.obj(*id))
                    .filter_map(|o| self.def(o.def).power)
                    .sum();
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        board.chars[i].power = Some(total);
                        board.chars[i].toughness = Some(total);
                    }
                }
                continue;
            }
            // "~ has flying as long as an exiled card used to craft it has
            // flying. The same is true for …" (CR 702.167c).
            if let Part::Static(StaticEffect::KeywordsFromLinked { name, keywords, .. }) = part {
                let cards = l
                    .source
                    .map(|(s, _)| self.linked_cards(s, name))
                    .unwrap_or_default();
                let printed: Vec<kiln_cards::ir::Keyword> = cards
                    .iter()
                    .filter_map(|id| self.obj(*id))
                    .flat_map(|o| self.def(o.def).abilities.iter())
                    .filter_map(|a| match a {
                        kiln_cards::ir::Ability::Keyword(k) => Some(k.clone()),
                        _ => None,
                    })
                    .collect();
                let mut bits = Keywords::default();
                let mut grants: Vec<DefId> = Vec::new();
                for k in &printed {
                    let name_of = match k {
                        kiln_cards::ir::Keyword::Protection(_) => "protection",
                        _ => match Keywords::of_ir(k) {
                            Some(b) if b == Keywords::FLYING => "flying",
                            Some(b) if b == Keywords::FIRST_STRIKE => "first strike",
                            Some(b) if b == Keywords::DOUBLE_STRIKE => "double strike",
                            Some(b) if b == Keywords::DEATHTOUCH => "deathtouch",
                            Some(b) if b == Keywords::HASTE => "haste",
                            Some(b) if b == Keywords::HEXPROOF => "hexproof",
                            Some(b) if b == Keywords::INDESTRUCTIBLE => "indestructible",
                            Some(b) if b == Keywords::LIFELINK => "lifelink",
                            Some(b) if b == Keywords::MENACE => "menace",
                            Some(b) if b == Keywords::REACH => "reach",
                            Some(b) if b == Keywords::TRAMPLE => "trample",
                            Some(b) if b == Keywords::VIGILANCE => "vigilance",
                            _ => continue,
                        },
                    };
                    if !keywords.iter().any(|w| w == name_of) {
                        continue;
                    }
                    if let Some(b) = Keywords::of_ir(k) {
                        bits = bits.with(b);
                    } else if let Some(gid) = self
                        .pool
                        .granted(&kiln_cards::ir::Ability::Keyword(k.clone()))
                    {
                        // Protection from a quality: only when the pool holds
                        // that granted ability (a known limit).
                        grants.push(gid);
                    }
                }
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        board.chars[i].keywords = board.chars[i].keywords.with(bits);
                        for g in &grants {
                            self.grant_abilities(&mut board.chars[i], *g);
                        }
                    }
                }
                continue;
            }
            // "… equal to the number of cards in your hand" (CR 604.3): the
            // source's controller's zone.
            if let Part::Static(StaticEffect::SetBasePt {
                power: BasePt::CardsInYour(z),
                toughness: BasePt::CardsInYour(w),
                ..
            }) = part
                && z == w
            {
                let p = self.player(l.controller);
                let n = match z {
                    kiln_cards::ir::ZoneName::Hand => p.hand.len(),
                    kiln_cards::ir::ZoneName::Graveyard => p.graveyard.len(),
                    _ => 0,
                };
                let n = i32::try_from(n).unwrap_or(i32::MAX);
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        board.chars[i].power = Some(n);
                        board.chars[i].toughness = Some(n);
                    }
                }
                continue;
            }
            // "power and toughness are each equal to the number of …" (CR 604.3).
            if let Part::Static(StaticEffect::SetBasePt {
                power:
                    power @ (BasePt::Count(_) | BasePt::Printed | BasePt::Domain | BasePt::YourLife),
                toughness:
                    toughness @ (BasePt::Count(_) | BasePt::Printed | BasePt::Domain | BasePt::YourLife),
                ..
            }) = part
                && (matches!(power, BasePt::Count(_) | BasePt::Domain | BasePt::YourLife)
                    || matches!(
                        toughness,
                        BasePt::Count(_) | BasePt::Domain | BasePt::YourLife
                    ))
            {
                let this = l.source.map(|(s, _)| s);
                let count = |f: &ObjectFilter| {
                    // "… the number of creature cards in your graveyard"
                    // (Revenant, CR 604.3): cards in that zone, by their
                    // printed characteristics.
                    if let Some(
                        z @ (kiln_cards::ir::ZoneName::Graveyard | kiln_cards::ir::ZoneName::Hand),
                    ) = f.zone
                    {
                        let cards = ObjectFilter {
                            zone: None,
                            owner: kiln_cards::ir::PlayerRel::Any,
                            ..f.clone()
                        };
                        let n = self
                            .players
                            .iter()
                            .filter(|p| self.player_rel(f.owner, l.controller, p.id))
                            .flat_map(|p| {
                                if z == kiln_cards::ir::ZoneName::Hand {
                                    p.hand.iter()
                                } else {
                                    p.graveyard.iter()
                                }
                            })
                            .filter(|&&card| {
                                self.obj(card).is_some_and(|o| {
                                    crate::triggers::card_matches(
                                        self,
                                        self.def(o.def),
                                        o.owner,
                                        &cards,
                                        l.controller,
                                    )
                                })
                            })
                            .count();
                        return i32::try_from(n).unwrap_or(i32::MAX);
                    }
                    let n = board
                        .ids
                        .iter()
                        .zip(&board.chars)
                        .filter(|(id, c)| self.chars_match(c, **id, f, l.controller, this))
                        .count();
                    i32::try_from(n).unwrap_or(i32::MAX)
                };
                // A printed value stays (CR 604.3: only the defined one changes).
                // Domain (CR 207.2c): basic land types among your lands, as
                // the board stands in this layer.
                let domain = || {
                    let n = ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                        .iter()
                        .filter(|t| {
                            let f = ObjectFilter {
                                types: vec!["land".into()],
                                subtypes: vec![(**t).into()],
                                controller: kiln_cards::ir::PlayerRel::You,
                                ..ObjectFilter::default()
                            };
                            board
                                .ids
                                .iter()
                                .zip(&board.chars)
                                .any(|(id, c)| self.chars_match(c, *id, &f, l.controller, this))
                        })
                        .count();
                    i32::try_from(n).unwrap_or(0)
                };
                let stat = |b: &BasePt| match b {
                    BasePt::Count(f) => Some(count(f)),
                    BasePt::Domain => Some(domain()),
                    // CR 604.3: the controller's life total (it may be negative).
                    BasePt::YourLife => Some(life_i32(self.player(l.controller).life)),
                    _ => None,
                };
                let (p, t) = (stat(power), stat(toughness));
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        board.touched[i] = true;
                        if p.is_some() {
                            board.chars[i].power = p;
                        }
                        if t.is_some() {
                            board.chars[i].toughness = t;
                        }
                    }
                }
                continue;
            }
            // "+1/+1 for each [per]": counted on the board as layer 7c applies.
            if let Part::Static(StaticEffect::PumpPer {
                per,
                power_only,
                colors,
                domain,
                life,
                each,
                ..
            }) = part
            {
                // "~ gets -x/-x, where x is your life total" (Death's
                // Shadow): a negative total is used as it is (CR 107.1b).
                if *life {
                    let n = life_i32(self.player(l.controller).life);
                    let [dp, dt] = each.unwrap_or([1, 1]);
                    for id in set {
                        if let Some(i) = board.pos(*id) {
                            board.touched[i] = true;
                            let c = &mut board.chars[i];
                            c.power = c.power.map(|p| p.saturating_add(n.saturating_mul(dp)));
                            c.toughness =
                                c.toughness.map(|t| t.saturating_add(n.saturating_mul(dt)));
                        }
                    }
                    continue;
                }
                let this = l.source.map(|(s, _)| s);
                let matching = board
                    .ids
                    .iter()
                    .zip(&board.chars)
                    .filter(|(id, c)| self.chars_match(c, **id, per, l.controller, this));
                // CR 613.4c, 611.3a: "enchanted creature gets +1/+1 for each
                // other creature you control" (Bravado): "other" means other
                // than the affected creature (the card's ruling), so each
                // affected object leaves itself out of the count; the
                // source already is.
                let counted: Vec<ObjectId> = if per.other {
                    matching.clone().map(|(id, _)| *id).collect()
                } else {
                    Vec::new()
                };
                let n = if per.zone == Some(kiln_cards::ir::ZoneName::Hand) {
                    // "for each card in your hand" (Dread Slag).
                    self.players
                        .iter()
                        .filter(|p| self.player_rel(per.owner, l.controller, p.id))
                        .map(|p| p.hand.len())
                        .sum()
                } else if per.zone == Some(kiln_cards::ir::ZoneName::Graveyard) {
                    // "for each land card in your graveyard" (Knight of the
                    // Reliquary): cards there have their printed
                    // characteristics (CR 400.7, 613.1).
                    self.objects
                        .iter()
                        .filter(|(id, o)| {
                            o.zone == crate::ZoneId::Graveyard(o.owner)
                                && self.player_rel(per.owner, l.controller, o.owner)
                                && self.printed_chars(*id).is_some_and(|c| {
                                    self.chars_match(&c, *id, per, l.controller, this)
                                })
                        })
                        .count()
                } else if *domain {
                    // CR 207.2c: the basic land types among them, as the
                    // board stands in this layer.
                    ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                        .iter()
                        .filter(|t| {
                            let f = ObjectFilter {
                                subtypes: vec![(**t).into()],
                                ..per.clone()
                            };
                            board
                                .ids
                                .iter()
                                .zip(&board.chars)
                                .any(|(id, c)| self.chars_match(c, *id, &f, l.controller, this))
                        })
                        .count()
                } else if *colors {
                    // CR 105.2: the distinct colors among them.
                    let all = matching.fold(kiln_types::Colors::COLORLESS, |acc, (_, c)| {
                        acc.union(c.colors)
                    });
                    kiln_types::Color::ALL
                        .iter()
                        .filter(|x| all.contains(**x))
                        .count()
                } else {
                    matching.count()
                };
                let n = i32::try_from(n).unwrap_or(i32::MAX);
                for id in set {
                    if let Some(i) = board.pos(*id) {
                        let n = n - i32::from(counted.contains(id));
                        board.touched[i] = true;
                        let c = &mut board.chars[i];
                        let [dp, dt] = each.unwrap_or([1, i32::from(!*power_only)]);
                        c.power = c.power.map(|p| p.saturating_add(n.saturating_mul(dp)));
                        c.toughness = c.toughness.map(|t| t.saturating_add(n.saturating_mul(dt)));
                    }
                }
                continue;
            }
            for id in set {
                if let Some(i) = board.pos(*id) {
                    board.touched[i] = true;
                    self.apply_part(&mut board.chars[i], *part, l.source.map(|(s, _)| s));
                }
            }
        }
    }

    /// Applies one effect part to one object's working characteristics.
    fn apply_part(&self, c: &mut Characteristics, part: Part<'_>, this: Option<ObjectId>) {
        match part {
            Part::Stored(e) => match &e.effect {
                LayerEffect::Copy(_) | LayerEffect::Control { .. } | LayerEffect::TextBox(_) => {}
                LayerEffect::AddSubtype(st) => {
                    if !c.type_line.subtypes.iter().any(|x| x.0 == *st) {
                        Arc::make_mut(&mut c.type_line)
                            .subtypes
                            .push(Subtype(st.clone()));
                    }
                }
                LayerEffect::SetCreatureType(st) => {
                    let types = self.pool.creature_types();
                    let tl = Arc::make_mut(&mut c.type_line);
                    tl.subtypes.retain(|x| types.binary_search(&x.0).is_err());
                    tl.subtypes.push(Subtype(st.clone()));
                }
                LayerEffect::AddType(ct) => {
                    if !c.type_line.card_types.contains(ct) {
                        Arc::make_mut(&mut c.type_line).card_types.push(*ct);
                    }
                }
                LayerEffect::RemoveType(ct) => {
                    if c.type_line.card_types.contains(ct) {
                        Arc::make_mut(&mut c.type_line)
                            .card_types
                            .retain(|x| x != ct);
                    }
                }
                LayerEffect::SetColors(cs) => c.colors = *cs,
                LayerEffect::GrantKeyword(k) => {
                    if let Some(bit) = Keywords::of_ir(k) {
                        c.keywords = c.keywords.with(bit);
                    }
                }
                LayerEffect::LoseKeyword(k) => {
                    if let Some(bit) = Keywords::of_ir(k) {
                        c.keywords = c.keywords.without(bit);
                    }
                }
                LayerEffect::LoseAllAbilities => {
                    c.abilities.clear();
                    c.keywords = Keywords::default();
                }
                &LayerEffect::GrantAbilities(gid) => self.grant_abilities(c, gid),
                LayerEffect::GrantRefs(refs) => {
                    for r in refs {
                        if !c.abilities.contains(r) {
                            c.abilities.push(*r);
                        }
                    }
                }
                &LayerEffect::SetBasePt { power, toughness } => {
                    c.power = Some(power);
                    c.toughness = Some(toughness);
                }
                &LayerEffect::ModifyPt { power, toughness } => {
                    c.power = c.power.map(|p| p.saturating_add(power));
                    c.toughness = c.toughness.map(|t| t.saturating_add(toughness));
                }
                // After every 7c change, counters included (CR 613.4d).
                LayerEffect::SwitchPt => std::mem::swap(&mut c.power, &mut c.toughness),
            },
            Part::Static(s) => {
                let mana_value = self.def(c.def).mana_value();
                self.apply_static(c, s, mana_value, this);
            }
        }
    }

    /// Layer 6: adds a hidden definition's abilities (and keywords) to `c`.
    /// Cards linked to `source` under `name` (CR 607.2a, 702.167c).
    fn linked_cards(&self, source: ObjectId, name: &str) -> Vec<ObjectId> {
        self.linked
            .iter()
            .filter(|(s, k, _)| *s == source && k == name)
            .flat_map(|(_, _, v)| v.iter().copied())
            .collect()
    }

    fn grant_abilities(&self, c: &mut Characteristics, gid: DefId) {
        let d = self.def(gid);
        c.keywords = c.keywords.with(d.keywords);
        for i in 0..d.printed_abilities().len() {
            if let Ok(ability) = u8::try_from(i) {
                let r = AbilityRef { def: gid, ability };
                if !c.abilities.contains(&r) {
                    c.abilities.push(r);
                }
            }
        }
    }

    fn apply_static(
        &self,
        c: &mut Characteristics,
        s: &StaticEffect,
        mana_value: u32,
        this: Option<ObjectId>,
    ) {
        match s {
            // "Is the chosen type" or "is all creature types" (CR 205.3m).
            StaticEffect::AddCreatureTypes { chosen, .. } => {
                let add: Vec<&str> = match chosen {
                    Some(store) => self.chosen_creature_type(this, store).into_iter().collect(),
                    None => self
                        .pool
                        .creature_types()
                        .iter()
                        .map(String::as_str)
                        .collect(),
                };
                for w in add {
                    if !c.type_line.subtypes.iter().any(|s| s.0 == w) {
                        Arc::make_mut(&mut c.type_line)
                            .subtypes
                            .push(Subtype(w.to_owned()));
                    }
                }
            }
            StaticEffect::GrantAbility { ability, .. } => {
                if let Some(gid) = self.pool.granted(ability) {
                    self.grant_abilities(c, gid);
                }
            }
            // CR 305.7: a land whose subtype is set to a basic land type
            // loses its other land types and its rules-text abilities, and
            // has the new type's mana ability.
            StaticEffect::LandType {
                land_type, replace, ..
            } => {
                if !c.type_line.has_type(CardType::Land) {
                    return;
                }
                // "~ is the chosen type": the basic land type chosen as it
                // entered (Multiversal Passage; none before that).
                let chosen;
                let land_type = if land_type == "chosen" {
                    let Some(t) = this
                        .and_then(|s| {
                            self.object_vars
                                .iter()
                                .find(|v| v.0 == s && v.1 == "chosen_land_type")
                        })
                        .and_then(|v| usize::try_from(v.2).ok())
                        .and_then(|i| kiln_cards::ir::BASIC_LAND_TYPES.get(i))
                    else {
                        return;
                    };
                    chosen = (*t).to_owned();
                    &chosen
                } else {
                    land_type
                };
                if *replace {
                    Arc::make_mut(&mut c.type_line)
                        .subtypes
                        .retain(|s| !LAND_TYPES.contains(&s.0.as_str()));
                    c.abilities.clear();
                    c.keywords = Keywords::default();
                }
                if !c.type_line.subtypes.iter().any(|s| s.0 == *land_type) {
                    Arc::make_mut(&mut c.type_line)
                        .subtypes
                        .push(Subtype(land_type.clone()));
                    if let Some(r) = self.pool.intrinsic(land_type) {
                        c.abilities.push(r);
                    }
                } else if *replace && let Some(r) = self.pool.intrinsic(land_type) {
                    c.abilities.push(r);
                }
            }
            StaticEffect::AddSupertype { supertype, .. } => {
                if let Some(st) = Supertype::ALL
                    .iter()
                    .find(|s| s.word().eq_ignore_ascii_case(supertype))
                    && !c.type_line.supertypes.contains(st)
                {
                    Arc::make_mut(&mut c.type_line).supertypes.push(*st);
                }
            }
            StaticEffect::AddTypes {
                types, subtypes, ..
            } => {
                for w in types {
                    if let Some(ct) = CardType::ALL
                        .iter()
                        .find(|ct| ct.word().eq_ignore_ascii_case(w))
                        && !c.type_line.card_types.contains(ct)
                    {
                        Arc::make_mut(&mut c.type_line).card_types.push(*ct);
                    }
                }
                for w in subtypes {
                    if !c.type_line.subtypes.iter().any(|s| s.0 == *w) {
                        Arc::make_mut(&mut c.type_line)
                            .subtypes
                            .push(Subtype(w.clone()));
                    }
                    // CR 305.6: a basic land type has its intrinsic mana ability.
                    if let Some(r) = self.pool.intrinsic(w)
                        && !c.abilities.contains(&r)
                    {
                        c.abilities.push(r);
                    }
                }
            }
            StaticEffect::RemoveTypes { types, .. } => {
                Arc::make_mut(&mut c.type_line)
                    .card_types
                    .retain(|t| !types.iter().any(|w| t.word().eq_ignore_ascii_case(w)));
            }
            StaticEffect::LoseAllAbilities { .. } => {
                c.abilities.clear();
                c.keywords = Keywords::default();
            }
            StaticEffect::LoseKeyword { keyword, .. } => {
                if let Some(bit) = Keywords::of_ir(keyword) {
                    c.keywords = c.keywords.without(bit);
                }
            }
            StaticEffect::Grant { keyword, .. } => {
                // Ward, exalted, protection from a quality: the keyword
                // ability itself (CR 613.1f).
                if !crate::card::is_flag_keyword(keyword)
                    && let Some(gid) = self
                        .pool
                        .granted(&kiln_cards::ir::Ability::Keyword(keyword.clone()))
                {
                    self.grant_abilities(c, gid);
                } else if let Some(bit) = Keywords::of_ir(keyword) {
                    c.keywords = c.keywords.with(bit);
                }
            }
            StaticEffect::SetBasePt {
                power, toughness, ..
            } => {
                let v = |b: &BasePt| match b {
                    BasePt::Fixed(n) => *n,
                    BasePt::ManaValue => i32::try_from(mana_value).unwrap_or(i32::MAX),
                    // Counted in `apply_parts`.
                    BasePt::Count(_)
                    | BasePt::CardsInYour(_)
                    | BasePt::Printed
                    | BasePt::TotalPowerOfLinked(_)
                    | BasePt::Domain
                    | BasePt::YourLife
                    | BasePt::CountLinked(_) => 0,
                };
                if *power != BasePt::Printed {
                    c.power = Some(v(power));
                }
                if *toughness != BasePt::Printed {
                    c.toughness = Some(v(toughness));
                }
            }
            StaticEffect::Pump {
                power, toughness, ..
            } => {
                c.power = c.power.map(|p| p.saturating_add(*power));
                c.toughness = c.toughness.map(|t| t.saturating_add(*toughness));
            }
            _ => {}
        }
    }

    /// Adds a continuous effect created by a resolving spell or ability.
    pub(crate) fn add_effect(
        &mut self,
        affected: SmallVec<[ObjectId; 4]>,
        effect: LayerEffect,
        duration: Duration,
    ) {
        let timestamp = self.next_timestamp();
        self.effects.push(ContinuousEffect {
            timestamp,
            affected,
            effect,
            duration,
        });
        self.bump_layers();
    }

    /// Control effects of Auras no longer attached to what they control, and
    /// effects whose "remains tapped" source untapped or left.
    pub(crate) fn stale_attached_control(&self) -> bool {
        self.effects.iter().any(|e| self.attached_control_ended(e))
            || self
                .held_tapped
                .iter()
                .any(|(id, s, c)| !self.on_battlefield(*id) || !self.still_tapped(*s, *c))
    }

    fn attached_control_ended(&self, e: &ContinuousEffect) -> bool {
        match e.duration {
            Duration::WhileAttached(aura) => !e.affected.first().is_some_and(|h| {
                self.on_battlefield(aura)
                    && self.attached_to(aura) == Some(crate::state::Target::Object(*h))
            }),
            Duration::WhileTapped { source, controller } => !self.still_tapped(source, controller),
            Duration::WhileControlled { source, controller } => {
                !(self.on_battlefield(source)
                    && self
                        .chars(source)
                        .is_some_and(|c| c.controller() == controller))
            }
            _ => false,
        }
    }

    /// Whether a "for as long as [source] remains tapped" duration holds
    /// (CR 611.2b).
    pub(crate) fn still_tapped(&self, source: ObjectId, controller: Option<PlayerId>) -> bool {
        self.on_battlefield(source)
            && self.obj(source).is_some_and(|o| {
                o.tapped
                    && controller
                        .is_none_or(|p| self.chars(source).is_some_and(|c| c.controller() == p))
            })
    }

    /// Ends the control effects of Auras that left or moved (their
    /// permanents return to their previous controllers).
    pub(crate) fn end_stale_attached_control(&mut self) {
        if !self.held_tapped.is_empty() {
            let held = std::mem::take(&mut self.held_tapped);
            self.held_tapped = held
                .into_iter()
                .filter(|(id, s, c)| self.on_battlefield(*id) && self.still_tapped(*s, *c))
                .collect();
        }
        let ended: Vec<u64> = self
            .effects
            .iter()
            .filter(|e| self.attached_control_ended(e))
            .map(|e| e.timestamp)
            .collect();
        if !ended.is_empty() {
            self.end_effects(|e| ended.contains(&e.timestamp));
        }
    }

    /// CR 514.2: "until end of turn" effects end in the cleanup step.
    pub(crate) fn end_turn_effects(&mut self) {
        self.end_effects(|e| e.duration == Duration::EndOfTurn);
        self.player_rules_eot.clear();
        self.no_activations_eot.clear();
        self.next_uncounterable.clear();
        self.spell_boons.clear();
        self.unblockable_by.clear();
        self.cant_block_pairs.clear();
        self.must_block_pairs.clear();
        self.must_block_combat.clear();
        self.turn_reductions.clear();
        let (turn, active) = (self.turn.number, self.turn.active);
        self.cast_permissions.retain(|x| {
            !x.this_turn
                && !x
                    .next_turn_after
                    .is_some_and(|t0| turn > t0 && x.player == active)
        });
        self.granted_flashback.clear();
    }

    /// Ends the effects `ending` selects (and effects whose objects are
    /// gone). CR 613.1b: a control effect ending returns control to the
    /// latest remaining control effect, or to the controller before it.
    pub(crate) fn end_effects(&mut self, ending: impl Fn(&ContinuousEffect) -> bool) {
        let reverting: Vec<(ObjectId, PlayerId, u64)> = self
            .effects
            .iter()
            .filter(|e| ending(e))
            .filter_map(|e| match e.effect {
                LayerEffect::Control { from, .. } => {
                    Some((*e.affected.first()?, from, e.timestamp))
                }
                _ => None,
            })
            .collect();
        let before = self.effects.len();
        // Also drop effects whose objects no longer exist.
        let objects = &self.objects;
        self.effects
            .retain(|e| !ending(e) && e.affected.iter().any(|id| objects.get(*id).is_some()));
        for (id, from, _) in reverting {
            let latest = self
                .effects
                .iter()
                .filter(|e| e.affected.contains(&id))
                .filter_map(|e| match e.effect {
                    LayerEffect::Control { to, .. } => Some((e.timestamp, to)),
                    _ => None,
                })
                .max_by_key(|(t, _)| *t)
                .map_or(from, |(_, to)| to);
            self.set_controller(id, latest);
        }
        if self.effects.len() != before {
            self.bump_layers();
        }
    }

    /// Sets an object's controller (layer 2's result, kept on the object);
    /// a permanent that changes controller is new to it (CR 302.6).
    pub(crate) fn set_controller(&mut self, id: ObjectId, p: PlayerId) {
        let turn = self.turn.number;
        if let Some(o) = self.objects.get_mut(id)
            && o.controller != p
        {
            o.controller = p;
            o.control_since = turn;
        }
        self.bump_layers();
    }

    /// CR 613.1b: `p` gains control of `id`.
    pub(crate) fn gain_control(&mut self, id: ObjectId, p: PlayerId, duration: Duration) {
        let Some(from) = self.obj(id).map(|o| o.controller) else {
            return;
        };
        self.add_effect(
            SmallVec::from_elem(id, 1),
            LayerEffect::Control { to: p, from },
            duration,
        );
        self.set_controller(id, p);
    }

    /// The ability an `AbilityRef` names.
    pub(crate) fn ability_at(&self, r: AbilityRef) -> Option<&Ability> {
        self.def(r.def).abilities.get(usize::from(r.ability))
    }

    /// An object's abilities after the layers, with their definitions.
    pub(crate) fn abilities_of(&self, id: ObjectId) -> SmallVec<[(AbilityRef, &Ability); 8]> {
        let mut out = self.characteristic_abilities(id);
        // CR 702.37e: turning it face up is a special action of its card's
        // morph ability, available while it's face down.
        if let Some(real) = self.face_down_card(id) {
            for (i, a) in self.def(real).printed_abilities().iter().enumerate() {
                if let Ability::Activated(x) = a
                    && matches!(x.effect, kiln_cards::ir::Effect::TurnFaceUp { .. })
                    && let Ok(ability) = u8::try_from(i)
                {
                    out.push((AbilityRef { def: real, ability }, a));
                }
            }
        }
        out
    }

    /// How many abilities `id` has from its characteristics alone.
    pub(crate) fn characteristic_ability_count(&self, id: ObjectId) -> usize {
        self.characteristic_abilities(id).len()
    }

    fn characteristic_abilities(&self, id: ObjectId) -> SmallVec<[(AbilityRef, &Ability); 8]> {
        match self.chars(id) {
            None => SmallVec::new(),
            Some(Chars::Printed { def_id, def, .. }) => def
                .printed_abilities()
                .iter()
                .enumerate()
                .filter_map(|(i, a)| {
                    Some((
                        AbilityRef {
                            def: def_id,
                            ability: u8::try_from(i).ok()?,
                        },
                        a,
                    ))
                })
                .collect(),
            Some(Chars::Computed(s, i)) => s.changed[i]
                .1
                .abilities
                .iter()
                .filter_map(|r| Some((*r, self.ability_at(*r)?)))
                .collect(),
        }
    }

    /// Benchmarks: forces a full layer computation (as after any change)
    /// and reads every permanent's power.
    #[doc(hidden)]
    pub fn bench_characteristics(&mut self) -> i64 {
        self.bump_layers();
        self.battlefield
            .clone()
            .into_iter()
            .map(|id| i64::from(self.power(id)) + i64::from(self.toughness(id)))
            .sum()
    }

    /// A creature's current power and toughness (CR 613); `None` for a
    /// noncreature. For judge tools and tests.
    pub fn power_toughness(&self, id: ObjectId) -> Option<(i32, i32)> {
        self.is_creature(id)
            .then(|| (self.power(id), self.toughness(id)))
    }

    /// A permanent's current subtypes after the layers (CR 205.3, 613.1d).
    /// For judge tools and tests.
    pub fn subtypes(&self, id: ObjectId) -> Vec<String> {
        self.chars(id).map_or_else(Vec::new, |c| {
            c.type_line()
                .subtypes
                .iter()
                .map(|s| s.as_str().to_string())
                .collect()
        })
    }

    /// A permanent's current supertypes and card types after the layers (CR 205.2, 205.4, 613.1d),
    /// e.g. `["Legendary", "Artifact", "Creature"]`. For judge tools and tests.
    pub fn card_types(&self, id: ObjectId) -> Vec<String> {
        self.chars(id).map_or_else(Vec::new, |c| {
            let tl = c.type_line();
            // Supertypes too ("Legendary"; CR 205.4).
            tl.supertypes
                .iter()
                .map(|t| format!("{t:?}"))
                .chain(tl.card_types.iter().map(|t| format!("{t:?}")))
                .collect()
        })
    }

    /// Effective power (0 if it has none).
    pub(crate) fn power(&self, id: ObjectId) -> i32 {
        self.pt(id, true)
    }

    pub(crate) fn toughness(&self, id: ObjectId) -> i32 {
        self.pt(id, false)
    }

    /// Base power (CR 208.4): after layers 1-7b, without 7c's changes.
    pub(crate) fn base_power(&self, id: ObjectId) -> i32 {
        match self.chars(id) {
            None => 0,
            Some(Chars::Printed { def, .. }) => def.power.unwrap_or(0),
            Some(c @ Chars::Computed(..)) => c.computed().and_then(|c| c.base_power).unwrap_or(0),
        }
    }

    /// Power or toughness; printed values still get counters (layer 7c) on
    /// the battlefield.
    fn pt(&self, id: ObjectId, power: bool) -> i32 {
        match self.chars(id) {
            None => 0,
            Some(Chars::Printed { def, .. }) => {
                let printed = if power { def.power } else { def.toughness };
                let on_field = self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield);
                let (dp, dt) = if on_field {
                    self.counter_pt(id)
                } else {
                    (0, 0)
                };
                printed
                    .unwrap_or(0)
                    .saturating_add(if power { dp } else { dt })
            }
            Some(c @ Chars::Computed(..)) => c
                .computed()
                .and_then(|c| if power { c.power } else { c.toughness })
                .unwrap_or(0),
        }
    }

    #[inline]
    pub(crate) fn keywords(&self, id: ObjectId) -> Keywords {
        let kw = if !self.layers_live() {
            self.obj_def(id).map(|d| d.keywords).unwrap_or_default()
        } else {
            self.chars(id).map(|c| c.keywords()).unwrap_or_default()
        };
        if self.pool.has_keyword_counters() {
            kw.with(self.counter_keywords(id))
        } else {
            kw
        }
    }

    /// The keywords `id`'s keyword counters give it (CR 122.1b; applied in
    /// layer 6, CR 613.1f, ahead of other layer-6 effects).
    fn counter_keywords(&self, id: ObjectId) -> Keywords {
        let mut out = Keywords::default();
        for (o, k, n) in &self.counters {
            if *o == id
                && *n > 0
                && let Some(bit) = k.keyword().as_ref().and_then(Keywords::of_ir)
            {
                out = out.with(bit);
            }
        }
        out
    }

    #[inline]
    pub(crate) fn is_creature(&self, id: ObjectId) -> bool {
        if !self.layers_live() {
            return self.obj_def(id).is_some_and(|d| d.is(CardType::Creature));
        }
        self.chars(id).is_some_and(|c| c.is(CardType::Creature))
    }
}

/// References to a definition's printed abilities.
fn printed_refs(def_id: DefId, def: &CardDef) -> SmallVec<[AbilityRef; 6]> {
    (0..def.printed_abilities().len())
        .filter_map(|i| u8::try_from(i).ok())
        .map(|ability| AbilityRef {
            def: def_id,
            ability,
        })
        .collect()
}

/// A filter's type and supertype words, resolved once per use.
struct TypeWords {
    types: SmallVec<[CardType; 2]>,
    not_types: SmallVec<[CardType; 2]>,
    also_types: SmallVec<[CardType; 2]>,
    supertypes: SmallVec<[Supertype; 1]>,
    not_supertypes: SmallVec<[Supertype; 1]>,
}

impl TypeWords {
    fn of(f: &ObjectFilter) -> Self {
        let types = |ws: &[String]| {
            ws.iter()
                .filter_map(|w| {
                    CardType::ALL
                        .iter()
                        .find(|t| t.word().eq_ignore_ascii_case(w))
                })
                .copied()
                .collect()
        };
        let supers = |ws: &[String]| {
            ws.iter()
                .filter_map(|w| {
                    Supertype::ALL
                        .iter()
                        .find(|t| t.word().eq_ignore_ascii_case(w))
                })
                .copied()
                .collect()
        };
        Self {
            types: types(&f.types),
            not_types: types(&f.not_types),
            also_types: types(&f.also_types),
            supertypes: supers(&f.supertypes),
            not_supertypes: supers(&f.not_supertypes),
        }
    }
}

/// A life total as a power/toughness value (CR 107.1b: negative stays
/// negative), clamped to the i32 range.
fn life_i32(life: i64) -> i32 {
    i32::try_from(life.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0)
}
