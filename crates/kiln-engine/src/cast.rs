//! Casting spells (CR 601.2a–i) as a resumable procedure
//! (`docs/03 Architecture/Subsystems/Casting & Activating.md`, M3 plan B-D6).
//!
//! The announcements of CR 601.2b come first (modes, alternative cost, X,
//! hybrid and Phyrexian payment), then targets (601.2c), then mana payment
//! and the other costs (601.2g–h). Every choice is offered only while a
//! complete legal cast still exists, so the CR 601.2e legality check can't
//! fail and no rewind (CR 733) is needed.

use kiln_cards::ir::{Ability, ActivatedAbility, CostPart, Effect, Quantity, TargetSpec, Timing};
use kiln_types::{CardType, ManaCost, ManaSymbol, ObjectId, PlayerId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::{CardDef, DefId, Keywords, ManaType};
use crate::decision::{CastCost, DecisionKind, ManaStep, SymbolPay};
use crate::effects::{AbilityRef, EffectCtx, EffectTask};
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::mana::{CostReq, enumerate_plans, payable};
use crate::state::{StackItem, Target, ZoneId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum CastStage {
    /// CR 601.2b, 700.2a
    Modes,
    /// CR 601.2b, 118.9
    Cost,
    /// CR 601.2b, 107.3a
    X,
    /// CR 601.2b: hybrid and Phyrexian symbols.
    Symbols,
    /// CR 601.2c, `index` = target slot.
    Targets,
    /// CR 601.2f–h: mana.
    Pay,
    /// CR 601.2h: the other costs.
    PayOther,
    /// CR 601.2i
    Done,
    /// CR 702.33a: whether to pay kicker (after the cost is chosen).
    Kicker,
    /// CR 702.27a: whether to pay buyback (after kicker and squad).
    Buyback,
    /// CR 702.157a: whether to pay squad once more (after kicker).
    Squad,
    /// CR 702.47a: which cards to splice onto it (before kicker).
    Splice,
    /// CR 702.166a: whether to bargain (after kicker).
    Bargain,
    /// CR 702.174a: whether to promise a gift, and to whom (after bargain).
    Gift,
}

/// Whether target slot `spec` is required with the gift promised or not
/// (CR 702.174m), and with the spell kicked or not (CR 702.33d, 601.2c).
fn slot_applies(spec: &TargetSpec, promised: bool, kicked: bool, awakened: bool) -> bool {
    match &spec.when {
        None => true,
        Some(kiln_cards::ir::Condition::GiftPromised) => promised,
        Some(kiln_cards::ir::Condition::Kicked) => kicked,
        // CR 702.113b: awaken's target only if its cost is paid.
        Some(kiln_cards::ir::Condition::Awakened) => awakened,
        Some(kiln_cards::ir::Condition::Not(c))
            if matches!(**c, kiln_cards::ir::Condition::GiftPromised) =>
        {
            !promised
        }
        Some(_) => true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct CastTask {
    pub spell: ObjectId,
    pub caster: PlayerId,
    pub stage: CastStage,
    pub index: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct ManualPayTask {
    pub spell: ObjectId,
    pub payer: PlayerId,
    pub remaining: CostReq,
    /// A source whose {T} is part of the cost being paid (not usable for mana).
    pub except: Option<ObjectId>,
}

/// The parts of a total cost before X and symbol choices (CR 601.2f).
#[derive(Clone)]
struct CostShape {
    symbols: Vec<ManaSymbol>,
    other: Vec<CostPart>,
    /// A spell's cost (restricted mana may count, CR 106.6), not an ability's.
    spell: bool,
    /// Generic mana taken off the total once X is known (harmonize's
    /// tapped creature's power, CR 702.180a).
    discount: u32,
    /// Generic mana taken off for each X (Dargo: {2} for each permanent
    /// sacrificed this way, the number announced as X; CR 601.2f).
    discount_per_x: u32,
    /// The least total mana (Trinisphere): generic mana makes up the rest
    /// once X and the discounts are known (CR 601.2f).
    min_total: u32,
    /// The creature harmonize taps as the cost is paid (CR 702.180b): not a
    /// mana source for this payment.
    tap: Option<ObjectId>,
    /// Cast face down (CR 708.4): what its mana may be spent on is judged
    /// as the face-down 2/2, not the card (Mishra's Workshop's mana can't
    /// pay for a face-down artifact).
    face_down: bool,
}

/// How each kind of hybrid or Phyrexian symbol may be paid (CR 107.4e–f).
pub(crate) fn symbol_options(s: &ManaSymbol) -> Vec<SymbolPay> {
    let m = |c| SymbolPay::Mana(ManaType::of_color(c));
    match s {
        ManaSymbol::Hybrid(a, b) => vec![m(*a), m(*b)],
        ManaSymbol::TwoHybrid(c) => vec![m(*c), SymbolPay::TwoGeneric],
        ManaSymbol::ColorlessHybrid(c) => vec![SymbolPay::Mana(ManaType::Colorless), m(*c)],
        ManaSymbol::Phyrexian(c) => vec![m(*c), SymbolPay::TwoLife],
        ManaSymbol::HybridPhyrexian(a, b) => vec![m(*a), m(*b), SymbolPay::TwoLife],
        _ => Vec::new(),
    }
}

fn is_open(s: &ManaSymbol) -> bool {
    !symbol_options(s).is_empty()
}

/// The generic mana Trinisphere adds: up to `min_total` mana in all, the
/// cost's symbols with X and the discounts taken off (CR 601.2f).
fn floor_extra(shape: &CostShape, x: u32) -> u32 {
    if shape.min_total == 0 {
        return 0;
    }
    let total: u32 = shape
        .symbols
        .iter()
        .map(|s| match s {
            ManaSymbol::Generic(n) => *n,
            ManaSymbol::Variable(_) => x,
            ManaSymbol::TwoHybrid(_) => 2,
            _ => 1,
        })
        .sum();
    let total = total.saturating_sub(shape.discount + shape.discount_per_x.saturating_mul(x));
    shape.min_total.saturating_sub(total)
}

/// The mana requirement and life payment for fully chosen symbols.
fn requirement(symbols: &[ManaSymbol], x: u32, pays: &[SymbolPay]) -> (CostReq, i64) {
    let mut req = CostReq::default();
    let mut life = 0;
    let mut k = 0;
    for s in symbols {
        match s {
            ManaSymbol::Generic(n) => req.generic += n,
            ManaSymbol::Colored(c) => req.colored[ManaType::of_color(*c).index()] += 1,
            ManaSymbol::Colorless => req.colorless += 1,
            ManaSymbol::Variable(_) => req.generic += x,
            open if is_open(open) => {
                match pays.get(k) {
                    Some(SymbolPay::Mana(ManaType::Colorless)) => req.colorless += 1,
                    Some(SymbolPay::Mana(t)) => req.colored[t.index()] += 1,
                    Some(SymbolPay::TwoGeneric) => req.generic += 2,
                    Some(SymbolPay::TwoLife) => life += 2,
                    None => {}
                }
                k += 1;
            }
            // Snow and non-tournament symbols are rejected when the definition is built.
            _ => {}
        }
    }
    (req, life)
}

/// The activated ability `i` of a definition.
/// Marks "a loyalty ability of this permanent was activated this turn"
/// in `activated_this_turn` (CR 606.3).
const LOYALTY_USED: u8 = u8::MAX;

/// Whether an activated ability is a loyalty ability (CR 606.4).
fn is_loyalty(x: &ActivatedAbility) -> bool {
    x.cost
        .iter()
        .any(|c| matches!(c, CostPart::Loyalty(_) | CostPart::LoyaltyX))
}

/// A spell's "N damage divided as you choose" (CR 601.2d): its target slot
/// and amount.
fn divided_spec(def: &CardDef, ability: Option<u8>) -> Option<(u8, Quantity)> {
    let effect = match ability {
        None => &def.spell()?.effect,
        // A triggered ability's division is announced as it's put on the
        // stack (CR 603.3d).
        Some(i) => match def.abilities.get(usize::from(i))? {
            Ability::Activated(x) => &x.effect,
            Ability::Triggered(x) => &x.effect,
            _ => return None,
        },
    };
    let mut found = None;
    effect.walk(&mut |e| {
        if let Effect::DealDividedDamage { slot, amount, .. } = e {
            found = Some((*slot, amount.clone()));
        }
    });
    found
}

/// A card's splice: the subtype it splices onto and its cost (CR 702.47a).
pub(crate) fn splice_of(def: &CardDef) -> Option<(String, Vec<CostPart>)> {
    def.abilities.iter().find_map(|a| match a {
        Ability::Keyword(kiln_cards::ir::Keyword::Splice { onto, cost }) => {
            Some((onto.clone(), cost.clone()))
        }
        _ => None,
    })
}

/// A spree spell's additional cost for each mode (CR 702.172a).
fn spree_costs(def: &CardDef) -> Option<&[Vec<CostPart>]> {
    match def.spell().map(|s| &s.effect) {
        Some(Effect::Modal { mode_costs, .. }) if !mode_costs.is_empty() => {
            Some(mode_costs.as_slice())
        }
        _ => None,
    }
}

/// A spell's escalate cost (CR 702.120a), if it has one.
fn escalate_cost(def: &CardDef) -> Option<&[CostPart]> {
    def.abilities.iter().find_map(|a| match a {
        Ability::Keyword(kiln_cards::ir::Keyword::Escalate(c)) => Some(c.as_slice()),
        _ => None,
    })
}

/// Sneak's "return an unblocked creature you control to its owner's hand"
/// (CR 702.190a).
fn sneak_return() -> CostPart {
    CostPart::ReturnToHand {
        what: kiln_cards::ir::ObjectFilter {
            types: vec!["creature".into()],
            unblocked: true,
            controller: kiln_cards::ir::PlayerRel::You,
            ..kiln_cards::ir::ObjectFilter::default()
        },
        count: 1,
    }
}

/// A spell's entwine cost (CR 702.42a), if it has one.
fn entwine_cost(def: &CardDef) -> Option<&[CostPart]> {
    def.abilities.iter().find_map(|a| match a {
        Ability::Keyword(kiln_cards::ir::Keyword::Entwine(c)) => Some(c.as_slice()),
        _ => None,
    })
}

/// A spell's kicker cost (CR 702.33a), if it has one.
fn kicker_cost(def: &CardDef) -> Option<Vec<CostPart>> {
    def.abilities.iter().find_map(|a| match a {
        // CR 702.175a: offspring is offered and paid the same way.
        Ability::Keyword(
            kiln_cards::ir::Keyword::Kicker(c) | kiln_cards::ir::Keyword::Offspring(c),
        ) => Some(c.clone()),
        // CR 702.153a: casualty's optional sacrifice, too.
        Ability::Keyword(kiln_cards::ir::Keyword::Casualty(n)) => Some(casualty_cost(*n)),
        // CR 702.78a: conspire's optional tapping, too.
        Ability::Keyword(kiln_cards::ir::Keyword::Conspire) => Some(conspire_cost()),
        _ => None,
    })
}

/// "Tap two untapped creatures you control that each share a color with
/// it" (conspire, CR 702.78a).
pub(crate) fn conspire_cost() -> Vec<CostPart> {
    vec![CostPart::TapUntapped {
        what: kiln_cards::ir::ObjectFilter {
            types: vec!["creature".into()],
            shares_color_with_this: true,
            ..kiln_cards::ir::ObjectFilter::default()
        },
        count: 2,
    }]
}

/// "Sacrifice a creature with power N or greater" (casualty N, CR 702.153a).
pub(crate) fn casualty_cost(n: u32) -> Vec<CostPart> {
    vec![CostPart::Sacrifice(kiln_cards::ir::ObjectSet::ChosenFrom {
        who: kiln_cards::ir::PlayerRef::You,
        zone: kiln_cards::ir::ZoneName::Battlefield,
        filter: kiln_cards::ir::ObjectFilter {
            types: vec!["creature".into()],
            min_power: i32::try_from(n).ok(),
            ..kiln_cards::ir::ObjectFilter::default()
        },
        count: kiln_cards::ir::Quantity::Fixed(1),
    })]
}

/// Whether `cost` is the spell's awaken cost (CR 702.113a).
fn awaken_cost(def: &CardDef, cost: CastCost) -> bool {
    match cost {
        CastCost::Alternative(i) => def
            .spell()
            .and_then(|s| s.alternative_costs.get(usize::from(i)))
            .is_some_and(|a| a.awaken),
        _ => false,
    }
}

/// A spell's squad cost (CR 702.157a), if it has one.
/// Or its multikicker cost (CR 702.33c), paid the same way: `true` for
/// multikicker.
fn squad_cost(def: &CardDef) -> Option<&[CostPart]> {
    repeat_cost(def).map(|x| x.0)
}

/// A spell's cost paid any number of times: squad (CR 702.157a),
/// multikicker (CR 702.33c) or replicate (CR 702.56a), with its decision.
fn repeat_cost(def: &CardDef) -> Option<(&[CostPart], crate::decision::OptionalKind)> {
    use crate::decision::OptionalKind as K;
    def.abilities.iter().find_map(|a| match a {
        Ability::Keyword(kiln_cards::ir::Keyword::Squad(c)) => Some((c.as_slice(), K::Squad)),
        Ability::Keyword(kiln_cards::ir::Keyword::Multikicker(c)) => {
            Some((c.as_slice(), K::Multikicker))
        }
        Ability::Keyword(kiln_cards::ir::Keyword::Replicate(c)) => {
            Some((c.as_slice(), K::Replicate))
        }
        _ => None,
    })
}

/// A spell's buyback cost (CR 702.27a), if it has one.
fn buyback_cost(def: &CardDef) -> Option<&[CostPart]> {
    def.abilities.iter().find_map(|a| match a {
        Ability::Keyword(kiln_cards::ir::Keyword::Buyback(c)) => Some(c.as_slice()),
        _ => None,
    })
}

/// A spell's bargain cost (CR 702.166a): sacrifice an artifact, enchantment, or token.
fn bargain_cost(def: &CardDef) -> Option<Vec<CostPart>> {
    def.abilities
        .contains(&Ability::Keyword(kiln_cards::ir::Keyword::Bargain))
        .then(|| {
            let any = |f: kiln_cards::ir::ObjectFilter| f;
            vec![CostPart::Sacrifice(kiln_cards::ir::ObjectSet::ChosenFrom {
                who: kiln_cards::ir::PlayerRef::You,
                zone: kiln_cards::ir::ZoneName::Battlefield,
                filter: kiln_cards::ir::ObjectFilter {
                    any_of: vec![
                        any(kiln_cards::ir::ObjectFilter {
                            types: vec!["artifact".into()],
                            ..Default::default()
                        }),
                        any(kiln_cards::ir::ObjectFilter {
                            types: vec!["enchantment".into()],
                            ..Default::default()
                        }),
                        any(kiln_cards::ir::ObjectFilter {
                            token: Some(true),
                            ..Default::default()
                        }),
                    ],
                    ..Default::default()
                },
                count: kiln_cards::ir::Quantity::Fixed(1),
            })]
        })
}

/// Adds cost parts (mana symbols and other parts) to a cost shape.
/// The surcharge of "as though it had flash if you pay [cost] more".
fn flash_surcharge(def: &CardDef) -> Option<&[CostPart]> {
    def.abilities.iter().find_map(|a| match a {
        kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::FlashSurcharge(c)) => {
            Some(c.as_slice())
        }
        _ => None,
    })
}

fn add_parts(shape: &mut CostShape, parts: &[CostPart]) {
    for p in parts {
        match p {
            CostPart::Mana(s) => {
                if let Ok(c) = s.parse::<ManaCost>() {
                    shape.symbols.extend(c.symbols().iter().cloned());
                }
            }
            other => shape.other.push(other.clone()),
        }
    }
}

/// CR 113.6b: whether an activated ability works in `zone` (the
/// battlefield unless it states a zone).
pub(crate) fn ability_works_in(x: &ActivatedAbility, zone: ZoneId) -> bool {
    match x.zone {
        None => zone == ZoneId::Battlefield,
        Some(kiln_cards::ir::ZoneName::Hand) => matches!(zone, ZoneId::Hand(_)),
        Some(kiln_cards::ir::ZoneName::Command) => zone == ZoneId::Command,
        Some(kiln_cards::ir::ZoneName::Graveyard) => matches!(zone, ZoneId::Graveyard(_)),
        Some(_) => false,
    }
}

/// Whether activated ability `i` of a definition is a loyalty ability
/// (CR 606.4; Gideon the Oathless's trigger).
pub(crate) fn is_loyalty_ability(def: &CardDef, i: u8) -> bool {
    activated(def, i).is_some_and(is_loyalty)
}

fn activated(def: &CardDef, i: u8) -> Option<&ActivatedAbility> {
    match def.abilities.get(usize::from(i))? {
        Ability::Activated(x) => Some(x),
        _ => None,
    }
}

/// The target slots of the spell or ability (CR 601.2c, 602.2b).
/// The target list `spec` belongs to, among `def`'s abilities and spell.
fn sibling_targets<'a>(def: &'a CardDef, spec: &TargetSpec) -> Option<&'a [TargetSpec]> {
    def.abilities
        .iter()
        .filter_map(|a| match a {
            Ability::Activated(x) => Some(x.targets.as_slice()),
            Ability::Triggered(t) => Some(t.targets.as_slice()),
            _ => None,
        })
        .chain(def.spell().map(|s| s.targets.as_slice()))
        .find(|l| l.iter().any(|x| std::ptr::eq(x, spec)))
}

/// Whether a spell has a target whose legality bounds X ("with mana value
/// X or less", CR 107.3a).
fn x_bound_targets(def: &CardDef) -> bool {
    targets_of(def, None).iter().any(|spec| {
        matches!(&spec.what, kiln_cards::ir::TargetKind::Object(f)
            if f.max_power_x || f.max_mana_value_x || f.mana_value_x)
    })
}

pub(crate) fn targets_of(def: &CardDef, ability: Option<u8>) -> &[TargetSpec] {
    match ability {
        Some(i) => match def.abilities.get(usize::from(i)) {
            Some(Ability::Activated(x)) => &x.targets,
            Some(Ability::Triggered(t)) => &t.targets,
            _ => &[],
        },
        // An Aura spell targets what it will enchant (CR 303.4a), also when
        // it has a spell section for a cost reduction (Swampsnare Trap's
        // "if it targets a creature with flying").
        None => match def.spell() {
            Some(s) if !s.targets.is_empty() || def.enchant.is_none() => s.targets.as_slice(),
            _ => def.enchant.as_slice(),
        },
    }
}

/// Whether the cost includes {T} or {Q} of the source (CR 107.5–6), which
/// keeps the source out of the mana used to pay the rest.
fn taps_source(def: &CardDef, ability: Option<u8>) -> bool {
    ability.and_then(|i| activated(def, i)).is_some_and(|x| {
        x.cost
            .iter()
            .any(|c| matches!(c, CostPart::Tap | CostPart::Untap))
    })
}

/// The cost shape of the chosen cost: a spell's mana cost or alternative
/// cost plus additional costs, or an ability's activation cost. `None` if it
/// can't be paid at all (no mana cost, CR 202.1b; or no such alternative cost).
fn cost_shape(def: &CardDef, ability: Option<u8>, cost: CastCost) -> Option<CostShape> {
    if let Some(i) = ability {
        // A triggered ability has no cost to pay as it goes on the stack.
        if matches!(
            def.abilities.get(usize::from(i)),
            Some(Ability::Triggered(_))
        ) {
            return Some(CostShape {
                symbols: Vec::new(),
                other: Vec::new(),
                spell: false,
                discount: 0,
                discount_per_x: 0,
                min_total: 0,
                tap: None,
                face_down: false,
            });
        }
        let mut symbols: Vec<ManaSymbol> = Vec::new();
        let mut other = Vec::new();
        for p in &activated(def, i)?.cost {
            match p {
                CostPart::Mana(s) => {
                    if let Ok(c) = s.parse::<ManaCost>() {
                        symbols.extend(c.symbols().iter().cloned());
                    }
                }
                other_part => other.push(other_part.clone()),
            }
        }
        return Some(CostShape {
            symbols,
            other,
            spell: false,
            discount: 0,
            discount_per_x: 0,
            min_total: 0,
            tap: None,
            face_down: false,
        });
    }
    let spell = def.spell();
    let mut symbols: Vec<ManaSymbol> = Vec::new();
    let mut other = Vec::new();
    let mut add = |parts: &[CostPart], symbols: &mut Vec<ManaSymbol>| {
        for p in parts {
            match p {
                CostPart::Mana(s) => {
                    if let Ok(c) = s.parse::<ManaCost>() {
                        symbols.extend(c.symbols().iter().cloned());
                    }
                }
                other_part => other.push(other_part.clone()),
            }
        }
    };
    match cost {
        CastCost::Normal => symbols.extend(def.mana_cost.as_ref()?.symbols().iter().cloned()),
        CastCost::Alternative(i) => {
            let alt = spell?.alternative_costs.get(usize::from(i))?;
            add(&alt.cost, &mut symbols);
        }
        // CR 118.9: no mana cost (and so X is 0, CR 107.3b); additional costs remain.
        CastCost::WithoutPaying => {}
        CastCost::Dash => add(def.dash_cost()?, &mut symbols),
        CastCost::Converted => add(def.mtmte_cost()?, &mut symbols),
        CastCost::Disturb => add(def.disturb_cost()?, &mut symbols),
        // The granted cost is added by the game (it depends on the battlefield).
        CastCost::Prowl => {}
        CastCost::Warp => add(def.warp_cost()?, &mut symbols),
        // CR 702.190a: and an unblocked creature returned to its owner's hand.
        CastCost::Sneak => {
            add(def.sneak_cost()?, &mut symbols);
            add(&[sneak_return()], &mut symbols);
        }
        CastCost::Blitz => add(def.blitz_cost()?, &mut symbols),
        CastCost::Surge => add(def.surge_cost()?, &mut symbols),
        CastCost::FaceDown => add(&[CostPart::Mana("{3}".into())], &mut symbols),
        CastCost::Madness => add(def.madness_cost()?, &mut symbols),
        CastCost::Foretell => add(def.foretell_cost()?, &mut symbols),
        // CR 702.81a: the mana cost, and a land card discarded.
        CastCost::Retrace => {
            symbols.extend(def.mana_cost.as_ref()?.symbols().iter().cloned());
            add(
                &[CostPart::Discard(kiln_cards::ir::DiscardSpec::Chosen {
                    count: Quantity::Fixed(1),
                    filter: kiln_cards::ir::ObjectFilter {
                        types: vec!["land".into()],
                        ..kiln_cards::ir::ObjectFilter::default()
                    },
                })],
                &mut symbols,
            );
        }
        // A granted flashback's cost is the card's mana cost (Snapcaster Mage).
        CastCost::Flashback => match def.flashback_cost() {
            Some(c) => add(c, &mut symbols),
            None => symbols.extend(def.mana_cost.as_ref()?.symbols().iter().cloned()),
        },
        CastCost::Harmonize { .. } => add(def.harmonize_cost()?, &mut symbols),
        CastCost::Emerge { .. } => add(def.emerge_cost()?, &mut symbols),
        CastCost::Spectacle => add(def.spectacle_cost()?, &mut symbols),
        // CR 702.138a: the mana cost plus the escape grant's extra cost
        // (added by the game, which knows the grant).
        CastCost::Escape => symbols.extend(def.mana_cost.as_ref()?.symbols().iter().cloned()),
        // CR 702.138a: rather than its mana cost.
        CastCost::OwnEscape => add(def.escape_cost()?, &mut symbols),
        // Life equal to its mana value (X is 0, CR 107.3b), rather than its mana cost.
        CastCost::LifeInsteadOfMana => add(
            &[CostPart::PayLife(Quantity::Fixed(i64::from(
                def.mana_value(),
            )))],
            &mut symbols,
        ),
    }
    if let Some(s) = spell {
        add(&s.additional_costs, &mut symbols);
    }
    Some(CostShape {
        symbols,
        other,
        spell: true,
        discount: 0,
        discount_per_x: 0,
        min_total: 0,
        tap: None,
        face_down: false,
    })
}

/// Takes up to `cut` generic mana off `symbols`, leaving at least one mana
/// (CR 601.2f). X counts as no mana here, so an X cost may be reduced less
/// than it could be once X is chosen, never more.
fn reduce_keeping_one(symbols: &mut Vec<ManaSymbol>, cut: u32) {
    let total: u32 = symbols
        .iter()
        .map(|s| match s {
            ManaSymbol::Generic(n) => *n,
            ManaSymbol::Variable(_) => 0,
            _ => 1,
        })
        .sum();
    let mut left = cut.min(total.saturating_sub(1));
    for s in symbols.iter_mut() {
        if let ManaSymbol::Generic(n) = s {
            let c = (*n).min(left);
            *n -= c;
            left -= c;
        }
    }
    symbols.retain(|s| *s != ManaSymbol::Generic(0));
}

/// Whether non-mana cost parts use X ("pay X life").
/// The largest X tried when a reduction per X makes payability non-monotonic.
const PER_X_CAP: u32 = 60;

fn cost_uses_x(parts: &[CostPart]) -> bool {
    use kiln_cards::ir::{DiscardSpec, QuantityExpr};
    parts.iter().any(|p| {
        matches!(
            p,
            CostPart::PayLife(Quantity::Expr(QuantityExpr::X))
                | CostPart::LoyaltyX
                | CostPart::RemoveXCounters { .. }
                | CostPart::Discard(DiscardSpec::Chosen {
                    count: Quantity::Expr(QuantityExpr::X),
                    ..
                })
                | CostPart::Sacrifice(kiln_cards::ir::ObjectSet::ChosenFrom {
                    count: Quantity::Expr(QuantityExpr::X),
                    ..
                })
        )
    })
}

fn cast_ctx(
    def_id: DefId,
    def: &CardDef,
    ability: Option<u8>,
    source: ObjectId,
    p: PlayerId,
) -> EffectCtx {
    let ability = ability.unwrap_or_else(|| {
        def.abilities
            .iter()
            .position(|a| matches!(a, Ability::Spell(_)))
            .and_then(|i| u8::try_from(i).ok())
            .unwrap_or(0)
    });
    EffectCtx::new(
        AbilityRef {
            def: def_id,
            ability,
        },
        source,
        p,
    )
}

impl Game {
    /// How many times `ability` of `source` has been activated this turn,
    /// for "activate no more than twice each turn" (CR 602.5b).
    pub(crate) fn times_activated(&self, source: ObjectId, ability: u8) -> usize {
        self.activated_this_turn
            .iter()
            .filter(|e| **e == (source, ability))
            .count()
    }

    // ---- payability -------------------------------------------------------

    /// Whether `p` can pay `shape` with this X and these symbol choices so far
    /// (the remaining open symbols chosen freely).
    #[allow(clippy::too_many_arguments)]
    fn shape_payable(
        &self,
        p: PlayerId,
        ctx: &EffectCtx,
        shape: &CostShape,
        x: u32,
        pays: &[SymbolPay],
        except: Option<ObjectId>,
    ) -> bool {
        // CR 708.4: judged as the face-down 2/2 (restricted mana).
        if shape.face_down
            && let Some(o) = self.obj(ctx.source)
            && let Some(fd) = self
                .def(o.def)
                .face_down_kind()
                .and_then(|ward| self.pool.face_down_def(ward))
            && o.def != fd
        {
            let mut g = self.clone();
            if let Some(o) = g.objects.get_mut(ctx.source) {
                o.def = fd;
            }
            g.bump_layers();
            return g.shape_payable(p, ctx, shape, x, pays, except);
        }
        // Non-mana costs that use X are checked with this X.
        let with_x;
        let ctx = if ctx.x != x && cost_uses_x(&shape.other) {
            with_x = EffectCtx { x, ..ctx.clone() };
            &with_x
        } else {
            ctx
        };
        // CR 601.2a, 601.2h: a spell is on the stack as its costs are paid,
        // so a card cast from the graveyard can't exile itself for its cost
        // (Skaab Ruinator).
        let own_card;
        let other = if shape.spell
            && shape
                .other
                .iter()
                .any(|c| matches!(c, CostPart::ExileFromGraveyard { other: false, .. }))
        {
            own_card = shape
                .other
                .iter()
                .map(|c| match c {
                    CostPart::ExileFromGraveyard { count, filter, .. } => {
                        CostPart::ExileFromGraveyard {
                            count: *count,
                            other: true,
                            filter: filter.clone(),
                        }
                    }
                    c => c.clone(),
                })
                .collect::<Vec<_>>();
            &own_card
        } else {
            &shape.other
        };
        if !self.can_pay(ctx, p, other) {
            return false;
        }
        let fixed_life: i64 = shape
            .other
            .iter()
            .filter_map(|c| match c {
                CostPart::PayLife(q) => Some(self.quantity(ctx, q).max(0)),
                _ => None,
            })
            .sum();
        let open: Vec<Vec<SymbolPay>> = shape
            .symbols
            .iter()
            .filter(|s| is_open(s))
            .skip(pays.len())
            .map(symbol_options)
            .collect();
        // A permanent's ability may spend mana restricted to its source (Shang-Chi).
        let pays_for = (shape.spell || self.on_battlefield(ctx.source)).then_some(ctx.source);
        let pool = self.usable_pool(p, pays_for);
        let except = except.or(shape.tap);
        let sources = self.mana_sources_for(p, except, pays_for);
        let life = self.player(p).life;
        // Try every completion of the open symbols (a spell has only a few).
        let mut choice = vec![0usize; open.len()];
        loop {
            let mut all: SmallVec<[SymbolPay; 4]> = pays.iter().copied().collect();
            all.extend(choice.iter().zip(&open).map(|(i, o)| o[*i]));
            let (mut req, paid_life) = requirement(&shape.symbols, x, &all);
            req.generic = req
                .generic
                .saturating_sub(shape.discount + shape.discount_per_x.saturating_mul(x))
                + floor_extra(shape, x);
            // CR 119.4: life can be paid only up to the life total.
            let total_life = fixed_life + paid_life;
            if (total_life == 0 || life >= total_life) && payable(&req, &pool, &sources) {
                return true;
            }
            let mut i = 0;
            loop {
                if i == open.len() {
                    return false;
                }
                choice[i] += 1;
                if choice[i] < open[i].len() {
                    break;
                }
                choice[i] = 0;
                i += 1;
            }
        }
    }

    /// The largest X `p` could pay (CR 107.3a); payability is monotonic in X.
    fn max_x(
        &self,
        p: PlayerId,
        ctx: &EffectCtx,
        shape: &CostShape,
        except: Option<ObjectId>,
    ) -> u32 {
        // A reduction per X: payable Xs are a range that needn't start at 0.
        if shape.discount_per_x > 0 {
            return (0..=PER_X_CAP)
                .rev()
                .find(|x| self.shape_payable(p, ctx, shape, *x, &[], except))
                .unwrap_or(0);
        }
        let pays_for = (shape.spell || self.on_battlefield(ctx.source)).then_some(ctx.source);
        let pool = self.usable_pool(p, pays_for).total();
        let sources =
            u32::try_from(self.mana_sources_for(p, except, pays_for).len()).unwrap_or(u32::MAX);
        let cap = if cost_uses_x(&shape.other) {
            1_000
        } else {
            pool.saturating_add(sources.saturating_mul(16)).min(1_000)
        };
        let mut x = 0;
        while x < cap && self.shape_payable(p, ctx, shape, x + 1, &[], except) {
            x += 1;
        }
        x
    }

    // ---- castability (exact, before offering) ------------------------------

    /// Whether a target slot can be satisfied ("up to N" slots always can).
    fn slot_ok(
        &self,
        spec: &TargetSpec,
        p: PlayerId,
        this: Option<ObjectId>,
        src: &CardDef,
    ) -> bool {
        if !self.dependent_targets_ok(spec, p, this, src) {
            return false;
        }
        // A slot that must differ from another needs two candidates; "X
        // targets" can have X = 0.
        if spec.count_x {
            return true;
        }
        let need = if spec.different_from.is_some() { 2 } else { 1 };
        let need = spec.at_least.map_or(need, |n| n as usize);
        (spec.up_to.is_some() && spec.at_least.is_none())
            || self.legal_targets(&spec.what, p, this, Some(src)).len() >= need
    }

    /// "target artifact a player controls and target artifact card in that
    /// player's graveyard" (Goblin Welder): when `spec` is in a list with a
    /// slot owned by another slot's controller, some pair of candidates must
    /// fit (CR 601.2c).
    fn dependent_targets_ok(
        &self,
        spec: &TargetSpec,
        p: PlayerId,
        this: Option<ObjectId>,
        src: &CardDef,
    ) -> bool {
        let Some(specs) = sibling_targets(src, spec) else {
            return true;
        };
        specs.iter().all(|s| {
            let kiln_cards::ir::TargetKind::Object(f) = &s.what else {
                return true;
            };
            let Some(lead) = f.owner_controls_target.and_then(|k| specs.get(usize::from(k)))
            else {
                return true;
            };
            if s.up_to.is_some() {
                return true;
            }
            let owners: Vec<PlayerId> = self
                .legal_targets(&s.what, p, this, Some(src))
                .iter()
                .filter_map(|t| match t {
                    Target::Object(id) => self.obj(*id).map(|o| o.owner),
                    _ => None,
                })
                .collect();
            self.legal_targets(&lead.what, p, this, Some(src))
                .iter()
                .any(|t| matches!(t, Target::Object(id) if self.obj(*id).is_some_and(|o| owners.contains(&o.controller))))
        })
    }

    /// The modes of a modal spell (`ability` `None`) or modal triggered
    /// ability whose targets can be chosen (CR 700.2a–b).
    pub(crate) fn ok_modes(
        &self,
        def: &CardDef,
        ability: Option<u8>,
        p: PlayerId,
        this: Option<ObjectId>,
    ) -> Vec<u8> {
        let targets = targets_of(def, ability);
        let masks = def.mode_masks(ability);
        let slots_ok = |mask: u32| {
            targets
                .iter()
                .enumerate()
                .all(|(i, t)| mask & (1 << i) == 0 || self.slot_ok(t, p, this, def))
        };
        (0..masks.len())
            .filter(|m| slots_ok(masks[*m]))
            .filter_map(|m| u8::try_from(m).ok())
            .collect()
    }

    /// Cost choices `p` can complete for this spell (CR 601.2b, 118.9). With
    /// no legal targets, only an overload cost remains (it has no targets,
    /// CR 702.96b).
    fn cost_options(&self, def: &CardDef, ctx: &EffectCtx, p: PlayerId) -> Vec<CastCost> {
        // CR 601.2a, 601.2g: mana abilities are activated once the spell is
        // on the stack, so a card judged from its owner's hand doesn't count
        // itself there (Metalworker revealing it, CR 701.20a).
        if self.pool.has_reveal_mana() && self.player(p).hand.contains(&ctx.source) {
            let mut g = self.clone();
            g.player_mut(p).hand.retain(|x| *x != ctx.source);
            g.bump_layers();
            return g.cost_options(def, ctx, p);
        }
        let targets_ok = self.spell_targets_ok(def, p, Some(ctx.source));
        let alts = def.spell().map_or(0, |s| s.alternative_costs.len());
        // From a graveyard (before casting, or as it is cast): the mana cost
        // only with a permission; escape if granted.
        let in_graveyard = self
            .obj(ctx.source)
            .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_)));
        let being_cast = self.graveyard_casts.iter().find(|(s, _)| *s == ctx.source);
        let from_graveyard = in_graveyard || being_cast.is_some();
        // CR 702.127a: an aftermath half may be cast from its owner's graveyard.
        let own_gy = self
            .obj(ctx.source)
            .is_some_and(|o| o.zone == ZoneId::Graveyard(p) || o.zone == ZoneId::Stack);
        let permitted = self.cast_permitted(ctx.source, p)
            || being_cast.is_some_and(|(_, ok)| *ok)
            || (def.aftermath && own_gy);
        let mut candidates: Vec<CastCost> = Vec::new();
        // CR 118.9: cast through a "without paying" permission.
        if self.free_casts.contains(&ctx.source)
            || self.plotted_castable(ctx.source, p)
            || self
                .live_permissions()
                .any(|x| x.card == ctx.source && x.player == p && x.free)
        {
            // CR 107.3b: X is 0, so "with mana value X or less" needs a
            // target with mana value 0.
            if self.x_floor(def, None, p, ctx.source) > 0 {
                return Vec::new();
            }
            // CR 601.2f, 601.2h: cost increases and additional costs still
            // apply (Thalia's {1}), so it must be payable.
            let free = CastCost::WithoutPaying;
            // CR 601.2c: a spell with no legal target can't be cast, free
            // or not.
            return if targets_ok
                && self
                    .spell_shape(def, None, free, ctx.source, p)
                    .is_some_and(|s| self.payable_with_some_option(def, ctx, p, &s))
            {
                vec![free]
            } else {
                Vec::new()
            };
        }
        // Bolas's Citadel: from the library, only life instead of mana.
        let from_library = self
            .obj(ctx.source)
            .is_some_and(|o| matches!(o.zone, ZoneId::Library(_)))
            || self.library_casts.contains(&ctx.source);
        let (life, normal) = if from_library {
            self.top_play_modes(p, ctx.source)
        } else {
            (false, false)
        };
        if life {
            candidates.push(CastCost::LifeInsteadOfMana);
        }
        // CR 702.143a: a foretold card, for its foretell cost only.
        let foretold = self.foretold_castable(ctx.source, p);
        if foretold {
            candidates.push(CastCost::Foretell);
        }
        if !foretold && (!from_library || normal) && (!from_graveyard || permitted) {
            candidates.push(CastCost::Normal);
            // CR 702.103a: bestow only with a creature to enchant.
            let bestow_ok = def.bestowed.is_none_or(|b| {
                let bd = self.def(b);
                bd.enchant.as_ref().is_some_and(|spec| {
                    !self
                        .legal_targets(&spec.what, p, Some(ctx.source), Some(bd))
                        .is_empty()
                })
            });
            candidates.extend(
                (0..alts)
                    .filter_map(|i| u8::try_from(i).ok())
                    .filter(|i| {
                        bestow_ok
                            || !def
                                .spell()
                                .and_then(|s| s.alternative_costs.get(usize::from(*i)))
                                .is_some_and(|a| a.bestow)
                    })
                    .map(CastCost::Alternative),
            );
            if def.dash_cost().is_some() {
                candidates.push(CastCost::Dash);
            }
            // CR 702.137a: spectacle, once an opponent lost life this turn.
            if def.spectacle_cost().is_some()
                && self.life_lost_turn.iter().any(|(q, n)| *q != p && *n > 0)
            {
                candidates.push(CastCost::Spectacle);
            }
            // CR 702.119a, 702.119c: emerge, choosing the creature to
            // sacrifice as the cost is chosen.
            if def.emerge_cost().is_some() {
                for &c in &self.battlefield {
                    if self.obj(c).is_some_and(|o| o.controller == p)
                        && !self.cant_sacrifice.contains(&c)
                        && self.chars(c).is_some_and(|ch| ch.is(CardType::Creature))
                    {
                        candidates.push(CastCost::Emerge { sacrifice: c });
                    }
                }
            }
            // CR 702.162a: cast converted, if it has a back face to show.
            if def.mtmte_cost().is_some() && def.back.is_some() {
                candidates.push(CastCost::Converted);
            }
            // CR 702.76a: prowl, granted, once a source of a shared
            // creature type dealt combat damage to a player this turn.
            if self.prowl_cost(ctx.source, p).is_some() {
                candidates.push(CastCost::Prowl);
            }
            // CR 702.152a: "you may cast this card by paying [cost] rather
            // than its mana cost".
            if def.blitz_cost().is_some() {
                candidates.push(CastCost::Blitz);
            }
            // CR 702.185a: "cast this card from your hand" for its warp cost.
            if def.warp_cost().is_some() && self.cast_from_hand(ctx.source) {
                candidates.push(CastCost::Warp);
            }
            // CR 702.190a: sneak, in its caster's declare blockers step.
            if self.sneak_window(p, def) {
                candidates.push(CastCost::Sneak);
            }
            // CR 702.37a, 702.37c, 702.168b: face down for {3}, from any zone
            // it could be cast from.
            if def.face_down_kind().is_some() {
                candidates.push(CastCost::FaceDown);
            }
            // CR 702.117a: surge, once its caster has cast another spell this turn.
            if def.surge_cost().is_some() && self.cast_this_turn.iter().any(|r| r.player == p) {
                candidates.push(CastCost::Surge);
            }
        }
        let escapable = if in_graveyard {
            self.escape_cost(ctx.source, p).is_some()
        } else {
            self.escaping.iter().any(|(s, _)| *s == ctx.source)
        };
        if from_graveyard && escapable {
            candidates.push(CastCost::Escape);
        }
        // CR 702.34a: flashback, from its owner's graveyard.
        let own_graveyard = self
            .obj(ctx.source)
            .is_some_and(|o| o.zone == ZoneId::Graveyard(p) || o.zone == ZoneId::Stack);
        // CR 702.138a: its own escape, from its owner's graveyard.
        if from_graveyard && own_graveyard && def.escape_cost().is_some() {
            candidates.push(CastCost::OwnEscape);
        }
        if from_graveyard
            && own_graveyard
            && (def.flashback_cost().is_some() || self.granted_flashback.contains(&ctx.source))
        {
            candidates.push(CastCost::Flashback);
        }
        // CR 702.146a: disturb, transformed from its owner's graveyard.
        if from_graveyard && own_graveyard && def.disturb_cost().is_some() && def.back.is_some() {
            candidates.push(CastCost::Disturb);
        }
        // CR 702.81a: retrace, from its owner's graveyard.
        if from_graveyard
            && own_graveyard
            && (def.has_retrace() || self.retrace_granted(ctx.source, p))
        {
            candidates.push(CastCost::Retrace);
        }
        // CR 702.180a: harmonize, from its owner's graveyard, tapping up to
        // one untapped creature its caster controls.
        if from_graveyard && own_graveyard && def.harmonize_cost().is_some() {
            candidates.push(CastCost::Harmonize { tap: None });
            for &c in &self.battlefield {
                if self.obj(c).is_some_and(|o| o.controller == p && !o.tapped)
                    && self.chars(c).is_some_and(|ch| ch.is(CardType::Creature))
                {
                    candidates.push(CastCost::Harmonize { tap: Some(c) });
                }
            }
        }
        // Cast at instant speed only through sneak: only for its sneak cost.
        let sorcery_timing =
            self.turn.active == p && self.turn.step.is_main() && self.stack.is_empty();
        if !sorcery_timing
            && self.sneak_window(p, def)
            && !self.cast_any_time_always(p, def, ctx.source)
            && !self.conditional_flash_ok(p, def, ctx.source)
        {
            candidates.retain(|c| *c == CastCost::Sneak);
        }
        let x_floor = self.x_floor(def, None, p, ctx.source);
        let mut out = Vec::new();
        for c in candidates {
            if let CastCost::Alternative(i) = c {
                let cond = def
                    .spell()
                    .and_then(|s| s.alternative_costs.get(usize::from(i)))
                    .and_then(|a| a.condition.as_ref());
                if cond.is_some_and(|cond| !self.condition(ctx, cond)) {
                    continue;
                }
            }
            let overload = matches!(c, CastCost::Alternative(i)
                if crate::effects::alt_effect(def, i).is_some());
            // CR 702.113b, 601.2c: cast for its awaken cost, the spell needs
            // its land target too.
            if awaken_cost(def, c)
                && !def.spell().is_some_and(|s| {
                    s.targets
                        .iter()
                        .filter(|t| t.when == Some(kiln_cards::ir::Condition::Awakened))
                        .all(|t| self.slot_ok(t, p, Some(ctx.source), def))
                })
            {
                continue;
            }
            if !targets_ok && !overload {
                continue;
            }
            // CR 702.146a, 601.2c: cast with disturb, the spell is its back
            // face, so an Aura back face needs something to enchant (Spectral
            // Binding with no creature on the battlefield).
            if c == CastCost::Disturb
                && !def.back.is_some_and(|b| {
                    let back = self.def(b);
                    self.spell_targets_ok(back, p, Some(ctx.source))
                        && back
                            .enchant
                            .as_ref()
                            .is_none_or(|spec| self.slot_ok(spec, p, None, back))
                })
            {
                continue;
            }
            // CR 702.103b: cast for its bestow cost, it's an Aura spell; its
            // cost is judged as that (Food Chain's mana can't pay for it).
            if let CastCost::Alternative(i) = c
                && let Some(b) = def.bestowed
                && def
                    .spell()
                    .and_then(|s| s.alternative_costs.get(usize::from(i)))
                    .is_some_and(|a| a.bestow)
            {
                let mut g = self.clone();
                if let Some(o) = g.objects.get_mut(ctx.source) {
                    o.def = b;
                }
                g.bump_layers();
                let bd = g.def(b);
                if let Some(shape) = g.spell_shape(bd, None, c, ctx.source, p)
                    && g.payable_with_some_option(bd, ctx, p, &shape)
                {
                    out.push(c);
                }
                continue;
            }
            // CR 702.146a: cast with disturb, the spell is its back face (an
            // Aura, often); its cost is judged as that, like bestow above.
            if c == CastCost::Disturb
                && let Some(b) = def.back
            {
                let mut g = self.clone();
                if let Some(o) = g.objects.get_mut(ctx.source) {
                    o.def = b;
                }
                g.bump_layers();
                let bd = g.def(b);
                if let Some(shape) = g.spell_shape(bd, None, c, ctx.source, p)
                    && g.payable_with_some_option(bd, ctx, p, &shape)
                {
                    out.push(c);
                }
                continue;
            }
            // CR 702.162a, 712.11a: cast converted, the spell is its back face;
            // its More Than Meets the Eye cost (the front face's) is judged
            // for that spell (mana only for creature spells can't pay for a
            // Vehicle back face, CR 106.6).
            if c == CastCost::Converted
                && let Some(b) = def.back
            {
                let mut g = self.clone();
                if let Some(o) = g.objects.get_mut(ctx.source) {
                    o.def = b;
                }
                g.bump_layers();
                if let Some(shape) = g.spell_shape(def, None, c, ctx.source, p)
                    && g.payable_with_some_option(def, ctx, p, &shape)
                {
                    out.push(c);
                }
                continue;
            }
            if let Some(shape) = self.spell_shape(def, None, c, ctx.source, p)
                && self.payable_with_some_option(def, ctx, p, &shape)
                // An X with a legal target must be payable (CR 107.3a, 601.2c).
                && (x_floor == 0 || self.max_x(p, ctx, &shape, None) >= x_floor)
            {
                out.push(c);
            }
        }
        // CR 601.2a, 601.2f: the total cost is fixed with the spell on the
        // stack. Leaving the graveyard can change a harmonize cost (the tapped
        // creature's power may count graveyard cards), so those options are
        // judged as though the card had moved.
        if in_graveyard && out.iter().any(|c| matches!(c, CastCost::Harmonize { .. })) {
            let mut g = self.clone();
            if let Some(new) = g.move_object(ctx.source, ZoneId::Stack, true) {
                let mut moved = ctx.clone();
                moved.source = new;
                out.retain(|c| {
                    !matches!(c, CastCost::Harmonize { .. })
                        || g.spell_shape(def, None, *c, new, p)
                            .is_some_and(|s| g.payable_with_some_option(def, &moved, p, &s))
                });
            }
        }
        out
    }

    /// The "[A] or [B]" additional cost options `p` could pay with `shape`
    /// (all of them when none is chosen yet; CR 601.2b).
    fn payable_options(
        &self,
        def: &CardDef,
        ctx: &EffectCtx,
        p: PlayerId,
        shape: &CostShape,
        except: Option<ObjectId>,
    ) -> Vec<u8> {
        let Some(options) = def.spell().map(|s| &s.additional_cost_options) else {
            return Vec::new();
        };
        (0..options.len())
            .filter_map(|j| u8::try_from(j).ok())
            .filter(|j| {
                let mut s = shape.clone();
                add_parts(&mut s, &options[usize::from(*j)]);
                self.shape_payable(p, ctx, &s, 0, &[], except)
            })
            .collect()
    }

    /// `shape` is payable, with one of the spell's "[A] or [B]" additional
    /// costs if it has them and none is chosen yet.
    fn payable_with_some_option(
        &self,
        def: &CardDef,
        ctx: &EffectCtx,
        p: PlayerId,
        shape: &CostShape,
    ) -> bool {
        // Spree, before modes are chosen: some mode's cost must fit too.
        if let Some(costs) = spree_costs(def)
            && !self
                .stack
                .iter()
                .any(|s| s.is_spell() && s.object == ctx.source && !s.modes.is_empty())
        {
            return costs.iter().any(|parts| {
                let mut s = shape.clone();
                add_parts(&mut s, parts);
                self.shape_payable(p, ctx, &s, 0, &[], None)
            });
        }
        let open = def
            .spell()
            .is_some_and(|s| !s.additional_cost_options.is_empty())
            && !self.cost_choice.iter().any(|(o, _)| *o == ctx.source);
        if open {
            !self.payable_options(def, ctx, p, shape, None).is_empty()
        } else if shape.discount_per_x > 0 {
            self.least_payable_x(p, ctx, shape, None).is_some()
        } else {
            self.shape_payable(p, ctx, shape, 0, &[], None)
        }
    }

    /// The least X payable with a reduction per X (Dargo): more X means less
    /// mana but more to sacrifice, so the payable Xs are a range.
    fn least_payable_x(
        &self,
        p: PlayerId,
        ctx: &EffectCtx,
        shape: &CostShape,
        except: Option<ObjectId>,
    ) -> Option<u32> {
        (0..=PER_X_CAP).find(|x| self.shape_payable(p, ctx, shape, *x, &[], except))
    }

    /// CR 702.127a: an aftermath half cast from a graveyard is exiled
    /// instead of going anywhere else (as flashback is).
    fn aftermath_from_graveyard(&self, spell: ObjectId) -> bool {
        self.obj(spell).is_some_and(|o| self.def(o.def).aftermath)
            && self.graveyard_casts.iter().any(|(s, _)| *s == spell)
    }

    /// Whether `p` may begin casting card `id` from hand right now, with a
    /// complete legal cast guaranteed to exist.
    pub(crate) fn can_cast(&self, p: PlayerId, id: ObjectId, sorcery_timing: bool) -> bool {
        let Some(def_id) = self.obj(id).map(|o| o.def) else {
            return false;
        };
        // CR 709.3: a split card is cast as one of its halves.
        if self.def(def_id).split.is_some() {
            return !self.castable_faces(p, id, sorcery_timing).is_empty();
        }
        self.can_cast_face(p, id, def_id, sorcery_timing)
    }

    /// [`Game::can_cast`] as face `def_id` of the card (CR 712.11).
    pub(crate) fn can_cast_face(
        &self,
        p: PlayerId,
        id: ObjectId,
        def_id: DefId,
        sorcery_timing: bool,
    ) -> bool {
        let def = self.def(def_id);
        // The whole split card is never the spell (CR 709.3a).
        if def.split.is_some() || !self.cast_allowed(p, id) {
            return false;
        }
        // CR 702.127a: an aftermath half only from its owner's graveyard.
        if def.aftermath && !self.obj(id).is_some_and(|o| o.zone == ZoneId::Graveyard(p)) {
            return false;
        }
        // CR 117.1a, 702.8a: instants and flash any time the player has
        // priority; everything else at sorcery timing.
        if !self.cast_any_time(p, def, id) && !sorcery_timing {
            return false;
        }
        if let Some(spell) = def.spell()
            && let Effect::Modal { min, .. } = &spell.effect
            && self.ok_modes(def, None, p, None).len() < *min as usize
        {
            return false;
        }
        if let Some(spec) = &def.enchant
            && !self.slot_ok(spec, p, None, def)
        {
            return false;
        }
        let ctx = cast_ctx(def_id, def, None, id, p);
        // CR 601.3: "Cast this spell only ...".
        if let Some(c) = def.spell().and_then(|s| s.cast_condition.as_ref())
            && !self.condition(&ctx, c)
        {
            return false;
        }
        if self.cost_options(def, &ctx, p).is_empty() {
            return false;
        }
        // CR 601.2a, 601.2g: the card is on the stack before its costs are
        // paid. A card linked to a mana-making permanent (Chrome Mox's
        // imprinted card, CR 607.2a) may be what makes that mana: judge it
        // moved.
        if self
            .linked
            .iter()
            .any(|(src, _, ids)| ids.contains(&id) && self.mana_ability_count(*src) > 0)
        {
            let mut g = self.clone();
            if let Some(new) = g.move_object(id, ZoneId::Stack, true) {
                let moved = cast_ctx(def_id, g.def(def_id), None, new, p);
                return !g.cost_options(g.def(def_id), &moved, p).is_empty();
            }
        }
        true
    }

    /// Whether `p` may cast `def` any time they have priority: an instant,
    /// flash (CR 702.8a), or an effect letting them cast it as though it had
    /// flash (CR 601.3b).
    pub(crate) fn cast_any_time(&self, p: PlayerId, def: &CardDef, card: ObjectId) -> bool {
        self.cast_any_time_always(p, def, card)
            || self.conditional_flash_ok(p, def, card)
            || self.sneak_window(p, def)
    }

    /// CR 702.190a: a card with sneak, in its caster's declare blockers step
    /// with an unblocked creature of theirs to return (any time they could
    /// cast an instant; Teferi, Time Raveler still forbids it).
    fn sneak_window(&self, p: PlayerId, def: &CardDef) -> bool {
        def.sneak_cost().is_some()
            && self.turn.active == p
            && self.turn.step == crate::Step::DeclareBlockers
            && self.cast_any_time_allowed(p)
            && self.battlefield.iter().any(|id| {
                self.obj(*id).is_some_and(|o| o.controller == p)
                    && self.matches_filter(
                        *id,
                        &kiln_cards::ir::ObjectFilter {
                            types: vec!["creature".into()],
                            unblocked: true,
                            ..kiln_cards::ir::ObjectFilter::default()
                        },
                        p,
                        None,
                    )
            })
    }

    /// "As though it had flash if it targets [filter]": some legal first
    /// target matches (CR 601.3).
    fn conditional_flash_ok(&self, p: PlayerId, def: &CardDef, card: ObjectId) -> bool {
        let Some(spell) = def.spell() else {
            return false;
        };
        let (Some(f), Some(spec)) = (&spell.flash_if_targets, spell.targets.first()) else {
            return false;
        };
        // Teferi and the like still forbid it (checked with the rest).
        if !self.cast_any_time_allowed(p) {
            return false;
        }
        self.legal_targets(&spec.what, p, Some(card), Some(def))
            .iter()
            .any(|t| matches!(t, Target::Object(id) if self.matches_filter(*id, f, p, None)))
    }

    /// Whether an effect forbids `p` casting at instant speed (Teferi, Time Raveler).
    fn cast_any_time_allowed(&self, p: PlayerId) -> bool {
        !(self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c != p
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::OpponentsSorceryTiming
                        )
                    )
            }))
    }

    /// Whether a [`kiln_cards::ir::Keyword::FlashSurcharge`] card pays its
    /// surcharge: it's cast when a sorcery couldn't be (recorded once it's
    /// on the stack, CR 601.2a) and no other permission allows that.
    fn flash_surcharge_due(&self, def: &CardDef, object: ObjectId, caster: PlayerId) -> bool {
        let off_timing = match self.obj(object).map(|o| o.zone) {
            Some(ZoneId::Stack) => self.instant_cast.contains(&object),
            _ => !(self.turn.active == caster && self.turn.step.is_main() && self.stack.is_empty()),
        };
        if !off_timing {
            return false;
        }
        let mut plain = def.clone();
        plain.abilities.retain(|a| {
            !matches!(
                a,
                kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::FlashSurcharge(_))
            )
        });
        !(self.cast_any_time_always(caster, &plain, object)
            || self.conditional_flash_ok(caster, &plain, object))
    }

    /// [`Game::cast_any_time`] without "as though it had flash if it targets".
    fn cast_any_time_always(&self, p: PlayerId, def: &CardDef, card: ObjectId) -> bool {
        use kiln_cards::ir::PlayerRuleKind as R;
        // Teferi, Mage of Zhalfir: creature cards its controller owns have
        // flash (it's being cast, so it isn't on the battlefield).
        let owner = self.obj(card).map(|o| o.owner);
        let own_flash = def.is(CardType::Creature)
            && self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                Some(*c) == owner
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::OwnCreatureCardsHaveFlash
                        )
                    )
            });
        // Teferi, Time Raveler: an opponent of its controller casts spells
        // only at sorcery timing.
        if self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c != p
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::OpponentsSorceryTiming
                        )
                    )
            })
        {
            return false;
        }
        // Tidal Barracuda: any player may cast spells as though they had flash.
        let everyone_flash = self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, _, e)| {
                matches!(
                    e,
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::AllPlayersCastAsThoughFlash
                    )
                )
            });
        // "You may cast creature spells as though they had flash" (CR 601.3b).
        let filtered_flash = self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c == p
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::CastAsThoughFlash(f)
                        ) if crate::triggers::card_matches(self, def, p, f, p)
                    )
            });
        // Savage Summoning: the next creature spell this turn.
        let boon_flash = self.spell_boons.iter().any(|b| {
            b.player == p && b.flash && crate::triggers::card_matches(self, def, p, &b.filter, p)
        });
        own_flash
            || everyone_flash
            || filtered_flash
            || boon_flash
            || def.is(CardType::Instant)
            || def.keywords.has(Keywords::FLASH)
            || def.abilities.contains(&kiln_cards::ir::Ability::Keyword(
                kiln_cards::ir::Keyword::MayCastAsThoughFlash,
            ))
            || flash_surcharge(def).is_some()
            || self.player_has_rule(p, R::CastAsThoughFlash)
            || (!def.is(CardType::Creature)
                && self.player_has_rule(p, R::CastNoncreatureAsThoughFlash))
            || (def.is(CardType::Sorcery) && self.player_has_rule(p, R::CastSorceriesAsThoughFlash))
            || ((def.is(CardType::Artifact) || def.colors == kiln_types::Colors::COLORLESS)
                && self.player_has_rule(p, R::CastColorlessOrArtifactAsThoughFlash))
            || (def.is(CardType::Artifact)
                && self.player_has_rule(p, R::CastArtifactsAsThoughFlash))
    }

    /// Whether every target slot of a non-modal spell (card `this`) has a
    /// legal target. Once cast it's on the stack, so it can't be its own
    /// target (CR 115.5).
    fn spell_targets_ok(&self, def: &CardDef, p: PlayerId, this: Option<ObjectId>) -> bool {
        def.spell().is_none_or(|spell| {
            matches!(spell.effect, Effect::Modal { .. })
                || self.gift_branch_ok(def, p, false, this)
                || (self.has_gift(def) && self.gift_branch_ok(def, p, true, this))
        })
    }

    fn has_gift(&self, def: &CardDef) -> bool {
        def.abilities
            .contains(&Ability::Keyword(kiln_cards::ir::Keyword::Gift))
    }

    /// Whether every target slot required with the gift promised (or not)
    /// has a legal target, and a promise has an opponent to go to.
    fn gift_branch_ok(
        &self,
        def: &CardDef,
        p: PlayerId,
        promised: bool,
        this: Option<ObjectId>,
    ) -> bool {
        let opponents = self.players.iter().any(|q| q.in_game() && q.id != p);
        def.spell().is_none_or(|spell| {
            (!promised || opponents)
                && spell
                    .targets
                    .iter()
                    .filter(|t| slot_applies(t, promised, false, false))
                    .all(|t| self.slot_ok(t, p, this, def))
        })
    }

    /// Whether `p` may activate non-mana ability `ability` of permanent
    /// `source` right now, with a complete legal activation guaranteed (CR 602.2, 602.5).
    pub(crate) fn can_activate(
        &self,
        p: PlayerId,
        source: ObjectId,
        ability: u8,
        sorcery_timing: bool,
    ) -> bool {
        let Some(o) = self.obj(source) else {
            return false;
        };
        // CR 602.2: only the controller of the source may activate it.
        if o.controller != p || !self.activation_allowed(p, source, false) {
            return false;
        }
        // `ability` indexes the object's current abilities (CR 613).
        let Some(&(r, _)) = self.abilities_of(source).get(usize::from(ability)) else {
            return false;
        };
        let (def_id, ability) = (r.def, r.ability);
        let def = self.def(def_id);
        let Some(x) = activated(def, ability) else {
            return false;
        };
        // CR 113.6b: it works only from its zone (the battlefield unless stated).
        if !ability_works_in(x, o.zone) {
            return false;
        }
        // CR 602.5d: "activate only as a sorcery".
        if matches!(x.timing, Timing::Sorcery | Timing::SpecialActionSorcery) && !sorcery_timing {
            return false;
        }
        // CR 602.5b: "activate only once each turn", "no more than twice".
        if x.per_turn_limit()
            .is_some_and(|n| self.times_activated(source, ability) >= n)
        {
            return false;
        }
        // CR 702.193a: a power-up ability only once.
        if x.power_up && self.activated_ever.contains(&(source, ability)) {
            return false;
        }
        // CR 606.3: a loyalty ability: sorcery timing, and only one per
        // permanent each turn.
        if is_loyalty(x)
            && (!sorcery_timing
                || self.activated_this_turn.contains(&(source, LOYALTY_USED))
                || self.player_has_rule(p, kiln_cards::ir::PlayerRuleKind::CantActivateLoyalty))
        {
            return false;
        }
        // CR 302.6: a creature's {T}/{Q} abilities need it under control since the turn began.
        if taps_source(def, Some(ability)) && self.tap_sick(source) {
            return false;
        }
        if !x
            .targets
            .iter()
            .all(|t| self.slot_ok(t, p, Some(source), def))
        {
            return false;
        }
        let ctx = cast_ctx(def_id, def, Some(ability), source, p);
        // CR 602.5b: "Activate only if ...".
        if x.condition
            .as_ref()
            .is_some_and(|c| !self.condition(&ctx, c))
        {
            return false;
        }
        let except = taps_source(def, Some(ability)).then_some(source);
        self.spell_shape(def, Some(ability), CastCost::Normal, source, p)
            .is_some_and(|shape| {
                self.shape_payable(p, &ctx, &shape, 0, &[], except)
                    // An X with a legal target (and not below "X can't be
                    // 0") must be payable (CR 107.3a, 601.2c).
                    && {
                        let floor = self.x_floor(def, Some(ability), p, source);
                        floor == 0 || self.max_x(p, &ctx, &shape, except) >= floor
                    }
            })
    }

    /// The least X that may be announced: "X can't be 0", and for a target
    /// slot "with power / mana value X or less", the least such value among
    /// the otherwise legal targets (CR 107.3a, 601.2c). `u32::MAX` if a
    /// required slot has no candidate at all.
    pub(crate) fn x_floor(
        &self,
        def: &CardDef,
        ability: Option<u8>,
        p: PlayerId,
        this: ObjectId,
    ) -> u32 {
        let mut floor = ability
            .and_then(|i| activated(def, i))
            .and_then(|a| a.x_min)
            .unwrap_or(0);
        // A modal spell's modes are chosen before X (CR 601.2b): only the
        // chosen modes' targets bound X, and before they're chosen a slot of
        // some mode doesn't (another choice of modes may skip it).
        let masks = def.mode_masks(ability);
        let chosen = self.item(this).map(|i| i.modes.clone());
        let in_play = |slot: usize| -> bool {
            if masks.is_empty() {
                return true;
            }
            let bit = 1u32 << slot;
            match &chosen {
                Some(modes) if !modes.is_empty() => modes
                    .iter()
                    .any(|m| masks.get(usize::from(*m)).is_some_and(|k| k & bit != 0)),
                // Not chosen yet: only a slot every mode uses counts.
                _ => masks.iter().all(|k| k & bit != 0),
            }
        };
        for (slot, spec) in targets_of(def, ability).iter().enumerate() {
            if !in_play(slot) {
                continue;
            }
            let kiln_cards::ir::TargetKind::Object(f) = &spec.what else {
                continue;
            };
            if !(f.max_power_x || f.max_mana_value_x || f.mana_value_x) || spec.up_to.is_some() {
                continue;
            }
            let mut g = f.clone();
            g.max_power_x = false;
            g.max_mana_value_x = false;
            g.mana_value_x = false;
            let candidates = self.legal_targets(
                &kiln_cards::ir::TargetKind::Object(g),
                p,
                Some(this),
                Some(def),
            );
            let least = candidates
                .iter()
                .filter_map(|t| match t {
                    crate::state::Target::Object(id) => {
                        let mut v = 0i64;
                        if f.max_power_x {
                            v = v.max(i64::from(self.power(*id)));
                        }
                        if f.max_mana_value_x || f.mana_value_x {
                            v = v.max(i64::from(self.mana_value_of(*id)));
                        }
                        Some(u32::try_from(v.max(0)).unwrap_or(0))
                    }
                    _ => None,
                })
                .min()
                .unwrap_or(u32::MAX);
            floor = floor.max(least);
        }
        floor
    }

    /// The X values "target … with mana value X" allows: the mana values of
    /// the legal targets of every such slot (CR 601.2c); `None` without one.
    pub(crate) fn exact_xs(
        &self,
        def: &CardDef,
        ability: Option<u8>,
        p: PlayerId,
        this: ObjectId,
    ) -> Option<Vec<u32>> {
        let mut out: Option<Vec<u32>> = None;
        for spec in targets_of(def, ability) {
            let kiln_cards::ir::TargetKind::Object(f) = &spec.what else {
                continue;
            };
            if !f.mana_value_x || spec.up_to.is_some() {
                continue;
            }
            let mut g = f.clone();
            g.mana_value_x = false;
            let mut mvs: Vec<u32> = self
                .legal_targets(
                    &kiln_cards::ir::TargetKind::Object(g),
                    p,
                    Some(this),
                    Some(def),
                )
                .iter()
                .filter_map(|t| match t {
                    crate::state::Target::Object(id) => Some(self.mana_value_of(*id)),
                    _ => None,
                })
                .collect();
            mvs.sort_unstable();
            mvs.dedup();
            out = Some(match out {
                None => mvs,
                Some(prev) => prev.into_iter().filter(|x| mvs.contains(x)).collect(),
            });
        }
        out
    }

    /// CR 602.2a: put the ability on the stack and start the activation procedure.
    pub(crate) fn begin_activate(&mut self, p: PlayerId, source: ObjectId, ability: u8) {
        let Some(&(r, _)) = self.abilities_of(source).get(usize::from(ability)) else {
            return;
        };
        self.turn.priority = Some(p);
        self.stack
            .push(StackItem::new(source, r.def, Some(r.ability), p));
        self.tasks.push(Task::Cast(CastTask {
            spell: source,
            caster: p,
            stage: CastStage::Modes,
            index: 0,
        }));
    }

    // ---- the procedure ------------------------------------------------------

    /// Whether card `id` is in a hand, or is a spell being cast from one:
    /// on the stack, it came from no other zone the cast records.
    pub(crate) fn cast_from_hand(&self, id: ObjectId) -> bool {
        match self.obj(id).map(|o| o.zone) {
            Some(ZoneId::Hand(_)) => true,
            Some(ZoneId::Stack) => {
                !self.library_casts.contains(&id)
                    && !self.exile_casts.contains(&id)
                    && !self.graveyard_casts.iter().any(|(s, _)| *s == id)
                    && !self.cmd.taxed.iter().any(|(s, _)| *s == id)
                    && !self.copies.contains(&id)
            }
            _ => false,
        }
    }

    /// CR 601.2a: move the card to the stack and start the procedure.
    pub(crate) fn begin_cast(&mut self, p: PlayerId, card: ObjectId) {
        self.turn.priority = Some(p);
        let Some(def) = self.obj(card).map(|o| o.def) else {
            return;
        };
        let any_color = self.exile_permission(card).is_some_and(|(_, any)| any)
            || self.any_mana_permitted(card, p);
        let granted_flashback = self.granted_flashback.contains(&card);
        let tax = self.command_zone_tax(card);
        let escape = self.escape_cost(card, p);
        // Only when no permission without the extra cost applies.
        let linked_extra = if self.exile_permission(card).is_some_and(|(q, _)| q == p)
            || self.cast_permitted(card, p)
            || self.foretold_castable(card, p)
            || self.plotted_castable(card, p)
            || self
                .obj_def(card)
                .is_some_and(crate::card::CardDef::castable_from_exile)
        {
            None
        } else {
            self.linked_cast_cost(card, p)
        };
        let from_graveyard = self
            .obj(card)
            .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_)));
        let permitted = self.cast_permitted(card, p);
        // CR 702.170d: a plotted card only without paying its mana cost.
        let free = self
            .live_permissions()
            .any(|x| x.card == card && x.player == p && x.free)
            || self.plotted_castable(card, p);
        let from_library = self
            .obj(card)
            .is_some_and(|o| matches!(o.zone, ZoneId::Library(_)));
        let from_exile = self.obj(card).is_some_and(|o| o.zone == ZoneId::Exile);
        let foretold = self.foretold_castable(card, p);
        // CR 702.88a: rebound applies only to a spell cast from a hand.
        let rebound = self.obj(card).is_some_and(|o| {
            matches!(o.zone, ZoneId::Hand(_))
                && self
                    .def(o.def)
                    .abilities
                    .contains(&kiln_cards::ir::Ability::Keyword(
                        kiln_cards::ir::Keyword::Rebound,
                    ))
        });
        // Cast at instant speed only through "as though it had flash if it
        // targets [filter]": its target must match (CR 601.3).
        let sorcery_timing =
            self.turn.active == p && self.turn.step.is_main() && self.stack.is_empty();
        // "If you cast it any time a sorcery couldn't have been cast" (CR 307.1).
        let instant_cast = !sorcery_timing
            && self.obj_def(card).is_some_and(|d| {
                d.abilities.contains(&kiln_cards::ir::Ability::Keyword(
                    kiln_cards::ir::Keyword::MayCastAsThoughFlash,
                )) || flash_surcharge(d).is_some()
            });
        let restricted = {
            !sorcery_timing
                && self.obj_def(card).is_some_and(|d| {
                    !self.cast_any_time_always(p, d, card) && self.conditional_flash_ok(p, d, card)
                })
        };
        let Some(spell) = self.move_object(card, ZoneId::Stack, true) else {
            return;
        };
        if restricted {
            self.flash_restricted.push(spell);
        }
        if instant_cast {
            self.instant_cast.push(spell);
        }
        // Mistrise Village: the next spell this player casts this turn.
        if let Some(i) = self.next_uncounterable.iter().position(|q| *q == p) {
            self.next_uncounterable.remove(i);
            self.uncounterable.push(spell);
        }
        if !self.spell_boons.is_empty() {
            let d = self.def(def).clone();
            self.use_spell_boon(p, spell, &d);
        }
        if from_library {
            self.library_casts.push(spell);
        }
        if from_exile {
            self.exile_casts.push(spell);
        }
        if rebound {
            self.rebounding.push(spell);
        }
        let mut item = StackItem::new(spell, def, None, p);
        if foretold {
            item.cost = CastCost::Foretell;
        }
        // CR 118.9: a "without paying" permission is the only way.
        if free {
            self.free_casts.push(spell);
        }
        if from_graveyard && granted_flashback {
            self.granted_flashback.push(spell);
        }
        if from_graveyard {
            self.graveyard_casts.push((spell, permitted));
        }
        // Kept for the Cost stage, which may choose escape (CR 702.138a).
        if let Some(parts) = escape {
            self.escaping.push((spell, parts));
        }
        if let Some(parts) = linked_extra {
            self.linked_casting.push((spell, parts));
        }
        if let Some(tax) = tax {
            self.commander_cast(spell, tax);
        }
        // CR 601.2a: the player casting it controls it (it may be another's card).
        self.set_controller(spell, p);
        if any_color {
            self.any_color_spells.push(spell);
        }
        self.stack.push(item);
        self.tasks.push(Task::Cast(CastTask {
            spell,
            caster: p,
            stage: CastStage::Modes,
            index: 0,
        }));
    }

    /// CR 608.2g, 707.12: an effect casts `card` (or a copy of a card) without
    /// paying its mana cost while it resolves. Returns the cast procedure to
    /// run before the effect continues, or `None` if no legal cast exists.
    pub(crate) fn cast_during_resolution(&mut self, p: PlayerId, card: ObjectId) -> Option<Task> {
        self.cast_resolving(p, card, CastCost::WithoutPaying)
    }

    /// [`Game::cast_during_resolution`] with a fixed cost: without paying,
    /// or the madness cost (CR 702.35a).
    pub(crate) fn cast_resolving(
        &mut self,
        p: PlayerId,
        card: ObjectId,
        cost: CastCost,
    ) -> Option<Task> {
        if !self.can_cast_resolving(p, card, cost) {
            return None;
        }
        let def = self.obj(card)?.def;
        let from_exile = self.obj(card).is_some_and(|o| o.zone == ZoneId::Exile);
        let spell = self.move_object(card, ZoneId::Stack, true)?;
        if from_exile {
            self.exile_casts.push(spell);
        }
        if let Some(o) = self.objects.get_mut(spell) {
            o.controller = p;
        }
        self.bump_layers();
        let mut item = StackItem::new(spell, def, None, p);
        item.cost = cost;
        self.stack.push(item);
        Some(Task::Cast(CastTask {
            spell,
            caster: p,
            stage: CastStage::Modes,
            index: 0,
        }))
    }

    /// Whether `p` could cast `id` without paying its mana cost right now
    /// (timing permissions don't apply during resolution, CR 608.2g).
    pub(crate) fn can_cast_free(&self, p: PlayerId, id: ObjectId) -> bool {
        self.can_cast_resolving(p, id, CastCost::WithoutPaying)
    }

    /// CR 702.170d: `id` is `p`'s plotted card in exile, plotted before this
    /// turn, and `p` could cast a sorcery now (their main phase, the stack
    /// empty).
    pub(crate) fn plotted_castable(&self, id: ObjectId, p: PlayerId) -> bool {
        !self.plotted.is_empty()
            && self.turn.active == p
            && self.turn.step.is_main()
            && self.stack.is_empty()
            && self
                .obj(id)
                .is_some_and(|o| o.zone == ZoneId::Exile && o.owner == p)
            && self
                .plotted
                .iter()
                .any(|(x, t)| *x == id && *t < self.turn.number)
    }

    /// CR 702.143a: `id` is `p`'s foretold card in exile, foretold before
    /// this turn.
    pub(crate) fn foretold_castable(&self, id: ObjectId, p: PlayerId) -> bool {
        !self.foretold.is_empty()
            && self
                .obj(id)
                .is_some_and(|o| o.zone == ZoneId::Exile && o.owner == p)
            && self
                .foretold
                .iter()
                .any(|(x, t)| *x == id && *t < self.turn.number)
            && self
                .obj_def(id)
                .is_some_and(|d| d.foretell_cost().is_some())
    }

    /// Whether `p` could cast `id` for `cost` while an effect resolves.
    pub(crate) fn can_cast_resolving(&self, p: PlayerId, id: ObjectId, cost: CastCost) -> bool {
        let Some(def_id) = self.obj(id).map(|o| o.def) else {
            return false;
        };
        if !self.cast_allowed(p, id) {
            return false;
        }
        let def = self.def(def_id);
        // CR 305.9: lands can't be cast.
        if def.is(CardType::Land) {
            return false;
        }
        // Once cast it's on the stack, so it isn't its own target (CR 115.5).
        if let Some(spell) = def.spell() {
            if let Effect::Modal { min, .. } = &spell.effect {
                if self.ok_modes(def, None, p, Some(id)).len() < *min as usize {
                    return false;
                }
            } else if !spell
                .targets
                .iter()
                .all(|t| self.slot_ok(t, p, Some(id), def))
            {
                return false;
            }
        }
        // An Aura spell targets what it will enchant (CR 303.4a).
        if let Some(spec) = &def.enchant
            && !self.slot_ok(spec, p, None, def)
        {
            return false;
        }
        let ctx = cast_ctx(def_id, def, None, id, p);
        // Cost increases and additional costs still apply (CR 601.2f, 118.9),
        // "[A] or [B]" additional costs too (Louisoix's Sacrifice).
        self.spell_shape(def, None, cost, id, p)
            .is_some_and(|shape| self.payable_with_some_option(def, &ctx, p, &shape))
    }

    /// The stack item being cast or activated: the topmost one for this
    /// object (an ability's object is its source, which may have other
    /// abilities lower on the stack).
    fn item(&self, spell: ObjectId) -> Option<&StackItem> {
        self.stack.iter().rev().find(|s| s.object == spell)
    }

    fn item_mut(&mut self, spell: ObjectId) -> Option<&mut StackItem> {
        self.stack.iter_mut().rev().find(|s| s.object == spell)
    }

    /// The stage after modes: a triggered ability has no costs, so its
    /// targets come next (CR 603.3c-d).
    fn after_modes(&self, spell: ObjectId) -> CastStage {
        let trigger = self.item(spell).is_some_and(|i| {
            i.ability.is_some_and(|a| {
                matches!(
                    self.def(i.source_def).abilities.get(usize::from(a)),
                    Some(Ability::Triggered(_))
                )
            })
        });
        if trigger {
            CastStage::Targets
        } else {
            CastStage::Cost
        }
    }

    /// Strive: whether the total cost stays payable with one more target.
    fn another_target_payable(
        &self,
        def: &CardDef,
        item: &StackItem,
        p: PlayerId,
        ctx: &crate::effects::EffectCtx,
        except: Option<ObjectId>,
    ) -> bool {
        let Some(extra) = def
            .spell()
            .map(|s| s.per_extra_target.as_slice())
            .filter(|c| !c.is_empty())
        else {
            return true;
        };
        self.spell_shape(def, None, item.cost, item.object, item.controller)
            .map(|mut s| {
                add_parts(&mut s, extra);
                s
            })
            .is_some_and(|s| self.shape_payable(p, ctx, &s, item.x, &item.pays, except))
    }

    fn advance(&mut self, t: CastTask, stage: CastStage) {
        self.tasks.push(Task::Cast(CastTask {
            stage,
            index: 0,
            ..t
        }));
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn cast_step(&mut self, t: CastTask) {
        let Some(item) = self.item(t.spell).cloned() else {
            return;
        };
        let def_id = item.source_def;
        let pool = std::sync::Arc::clone(&self.pool);
        let def = pool.get(def_id);
        let mut ctx = cast_ctx(def_id, def, item.ability, t.spell, t.caster);
        // CR 107.3a: the announced X applies to every cost that uses it.
        ctx.x = item.x;
        // A {T}/{Q} cost keeps the source out of the mana that pays the rest.
        let except = taps_source(def, item.ability).then_some(t.spell);
        match t.stage {
            CastStage::Modes => {
                // A triggered ability has no costs: after its modes, its targets (CR 603.3c-d).
                let (effect, next, rule) = match item.ability {
                    None => (def.spell().map(|s| &s.effect), CastStage::Cost, "700.2a"),
                    Some(i) => match def.abilities.get(usize::from(i)) {
                        Some(Ability::Triggered(ta)) => {
                            (Some(&ta.effect), CastStage::Targets, "700.2b")
                        }
                        // A modal activated ability: modes first, then costs (CR 700.2a, 602.2b).
                        Some(Ability::Activated(aa)) => {
                            (Some(&aa.effect), CastStage::Cost, "700.2a")
                        }
                        _ => (None, CastStage::Cost, "700.2a"),
                    },
                };
                let Some(Effect::Modal {
                    min,
                    max,
                    max_if,
                    modes: all_modes,
                    ..
                }) = effect
                else {
                    return self.advance(t, next);
                };
                let max = match max_if {
                    Some(m) if self.condition(&ctx, &m.condition) => &m.max,
                    _ => max,
                };
                let chosen = item.modes.len();
                // CR 702.42a: entwined, every mode is chosen, for its cost.
                let entwine = entwine_cost(def).filter(|_| item.ability.is_none());
                let every = u32::try_from(all_modes.len()).unwrap_or(u32::MAX);
                let entwining = entwine.is_some() && chosen > *max as usize;
                let max = if entwine.is_some() { &every } else { max };
                let mut modes: Vec<Option<u8>> = Vec::new();
                if chosen >= *min as usize && !entwining {
                    modes.push(None);
                }
                if chosen < *max as usize {
                    // Spree: a mode whose cost can't also be paid isn't offered;
                    // nor, with escalate, a second or later mode (CR 702.120a),
                    // nor, past the usual number, one without the entwine cost.
                    let normal_max = match effect {
                        Some(Effect::Modal { max, .. }) => *max as usize,
                        _ => 1,
                    };
                    let esc = escalate_cost(def)
                        .filter(|_| chosen >= 1 && item.ability.is_none())
                        .or_else(|| entwine.filter(|_| chosen == normal_max));
                    let base = (spree_costs(def).is_some() || esc.is_some())
                        .then(|| {
                            self.spell_shape(def, None, item.cost, item.object, item.controller)
                        })
                        .flatten();
                    modes.extend(
                        self.ok_modes(def, item.ability, t.caster, Some(t.spell))
                            .into_iter()
                            .filter(|m| !item.modes.contains(m))
                            .filter(|m| match (&base, spree_costs(def), esc) {
                                (Some(b), Some(costs), _) => {
                                    let mut s = b.clone();
                                    if let Some(parts) = costs.get(usize::from(*m)) {
                                        add_parts(&mut s, parts);
                                    }
                                    self.shape_payable(t.caster, &ctx, &s, 0, &[], except)
                                }
                                (Some(b), None, Some(e)) => {
                                    let mut s = b.clone();
                                    add_parts(&mut s, e);
                                    self.shape_payable(t.caster, &ctx, &s, 0, &[], except)
                                }
                                _ => true,
                            })
                            // A mode whose target bounds X (Profane Command's
                            // "mana value X or less") needs an X its caster can
                            // pay (CR 601.2b, 107.3a): with it chosen, some cost
                            // must still be payable.
                            .filter(|m| {
                                item.ability.is_some() || !x_bound_targets(def) || {
                                    let mut g = self.clone();
                                    if let Some(i) = g.item_mut(t.spell) {
                                        i.modes.push(*m);
                                    }
                                    g.x_floor(def, None, t.caster, t.spell) == 0
                                        || !g.cost_options(def, &ctx, t.caster).is_empty()
                                }
                            })
                            .map(Some),
                    );
                }
                if modes.iter().all(Option::is_none) {
                    return self.advance(t, next);
                }
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseMode {
                        spell: t.spell,
                        modes,
                    },
                    rule,
                );
            }
            CastStage::Cost => {
                // Abilities have only their activation cost; an effect that
                // casts a spell "without paying" fixed its cost already.
                if !item.is_spell() {
                    return self.advance(t, CastStage::X);
                }
                if matches!(
                    item.cost,
                    CastCost::WithoutPaying | CastCost::Madness | CastCost::Foretell
                ) {
                    return self.advance(t, CastStage::Splice);
                }
                let options = self.cost_options(def, &ctx, t.caster);
                debug_assert!(!options.is_empty(), "castability guarantees a cost");
                if let [only] = options.as_slice() {
                    let only = *only;
                    if let Some(i) = self.item_mut(t.spell) {
                        i.cost = only;
                    }
                    if matches!(only, CastCost::Flashback | CastCost::Harmonize { .. })
                        || self.aftermath_from_graveyard(t.spell)
                    {
                        self.flashback.push(t.spell);
                    }
                    self.apply_bestow(t.spell);
                    self.apply_face_down(t.spell);
                    self.apply_converted(t.spell);
                    return self.advance(t, CastStage::Splice);
                }
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseCost {
                        spell: t.spell,
                        options,
                    },
                    "601.2b",
                );
            }
            // CR 702.47a, 601.2b: splice cards from the caster's hand, each
            // offered only if the total cost with its splice cost can be paid.
            CastStage::Splice => {
                let cards = self.splice_candidates(t, def, &ctx, except);
                if cards.is_empty() {
                    return self.advance(t, CastStage::Kicker);
                }
                let mut options: Vec<Option<ObjectId>> = cards.into_iter().map(Some).collect();
                options.push(None);
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseCard {
                        source: t.spell,
                        purpose: crate::decision::CardPurpose::Splice,
                        cards: options,
                    },
                    "702.47a",
                );
            }
            // CR 702.33a, 601.2b: kicker is announced with the other costs;
            // offered only if the total cost with it can be paid.
            CastStage::Kicker => {
                let kickable = kicker_cost(def).is_some()
                    && self
                        .spell_shape(def, None, item.cost, item.object, item.controller)
                        .map(|mut s| {
                            add_parts(&mut s, &kicker_cost(def).unwrap_or_default());
                            s
                        })
                        .is_some_and(|s| self.shape_payable(t.caster, &ctx, &s, 0, &[], except))
                    // Targets only a kicked spell has need legal choices
                    // (CR 601.2c).
                    && def.spell().is_none_or(|s| {
                        s.targets
                            .iter()
                            .filter(|x| x.when == Some(kiln_cards::ir::Condition::Kicked))
                            .all(|x| self.slot_ok(x, t.caster, Some(t.spell), def))
                    });
                if !kickable {
                    return self.advance(t, CastStage::Squad);
                }
                let casualty = def
                    .abilities
                    .iter()
                    .any(|a| matches!(a, Ability::Keyword(kiln_cards::ir::Keyword::Casualty(_))));
                let conspire = def
                    .abilities
                    .contains(&Ability::Keyword(kiln_cards::ir::Keyword::Conspire));
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::Optional {
                        source: t.spell,
                        kind: crate::decision::OptionalKind::Kicker,
                    },
                    if casualty {
                        "702.153a"
                    } else if conspire {
                        "702.78a"
                    } else {
                        "702.33a"
                    },
                );
            }
            // CR 702.157a, 601.2b: squad is paid any number of times; each
            // payment is offered only if the total cost with it can be paid.
            CastStage::Squad => {
                let payable = squad_cost(def).is_some_and(|b| {
                    self.spell_shape(def, None, item.cost, item.object, item.controller)
                        .map(|mut s| {
                            add_parts(&mut s, b);
                            s
                        })
                        .is_some_and(|s| self.shape_payable(t.caster, &ctx, &s, 0, &[], except))
                });
                if !payable {
                    return self.advance(t, CastStage::Buyback);
                }
                let kind = repeat_cost(def).map_or(crate::decision::OptionalKind::Squad, |x| x.1);
                let cite = match kind {
                    crate::decision::OptionalKind::Multikicker => "702.33c",
                    crate::decision::OptionalKind::Replicate => "702.56a",
                    _ => "702.157a",
                };
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::Optional {
                        source: t.spell,
                        kind,
                    },
                    cite,
                );
            }
            // CR 702.27a, 601.2b: offered only if the total cost with it
            // (and a kicker already chosen) can be paid.
            CastStage::Buyback => {
                let payable = buyback_cost(def).is_some_and(|b| {
                    self.spell_shape(def, None, item.cost, item.object, item.controller)
                        .map(|mut s| {
                            add_parts(&mut s, b);
                            s
                        })
                        .is_some_and(|s| self.shape_payable(t.caster, &ctx, &s, 0, &[], except))
                });
                if !payable {
                    return self.advance(t, CastStage::Bargain);
                }
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::Optional {
                        source: t.spell,
                        kind: crate::decision::OptionalKind::Buyback,
                    },
                    "702.27a",
                );
            }
            // CR 702.166a: offered only if the total cost with it can be paid.
            CastStage::Bargain => {
                let cost = bargain_cost(def);
                let payable = cost.as_ref().is_some_and(|b| {
                    self.spell_shape(def, None, item.cost, item.object, item.controller)
                        .map(|mut s| {
                            add_parts(&mut s, b);
                            s
                        })
                        .is_some_and(|s| self.shape_payable(t.caster, &ctx, &s, 0, &[], except))
                });
                if !payable {
                    return self.advance(t, CastStage::Gift);
                }
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::Optional {
                        source: t.spell,
                        kind: crate::decision::OptionalKind::Bargain,
                    },
                    "702.166a",
                );
            }
            // CR 702.174a: offered when either answer leaves legal targets.
            CastStage::Gift => {
                if item.ability.is_some() || !self.has_gift(def) {
                    return self.advance(t, CastStage::X);
                }
                let without = self.gift_branch_ok(def, t.caster, false, Some(t.spell));
                let with = self.gift_branch_ok(def, t.caster, true, Some(t.spell));
                match (without, with) {
                    (true, false) | (false, false) => self.advance(t, CastStage::X),
                    (false, true) => self.promise_gift(t),
                    (true, true) => {
                        self.tasks.push(Task::Cast(t));
                        self.decide(
                            t.caster,
                            DecisionKind::Optional {
                                source: t.spell,
                                kind: crate::decision::OptionalKind::Gift,
                            },
                            "702.174a",
                        );
                    }
                }
            }
            CastStage::X => {
                let Some(shape) =
                    self.spell_shape(def, item.ability, item.cost, item.object, item.controller)
                else {
                    return;
                };
                // CR 601.2b: announce which "[A] or [B]" additional cost.
                if item.is_spell()
                    && def
                        .spell()
                        .is_some_and(|s| !s.additional_cost_options.is_empty())
                    && !self.cost_choice.iter().any(|(o, _)| *o == t.spell)
                {
                    let options = self.payable_options(def, &ctx, t.caster, &shape, except);
                    if let [only] = options.as_slice() {
                        self.cost_choice.push((t.spell, *only));
                        return self.advance(t, CastStage::X);
                    }
                    self.tasks.push(Task::Cast(t));
                    self.decide(
                        t.caster,
                        DecisionKind::ChooseAdditionalCost {
                            spell: t.spell,
                            options,
                        },
                        "601.2b",
                    );
                    return;
                }
                // CR 107.3a: X in the mana cost or in an additional cost
                // ("As an additional cost to cast this spell, pay X life").
                if !shape
                    .symbols
                    .iter()
                    .any(|s| matches!(s, ManaSymbol::Variable(_)))
                    && !cost_uses_x(&shape.other)
                {
                    return self.advance(t, CastStage::Symbols);
                }
                let mut max = self.max_x(t.caster, &ctx, &shape, except);
                // Lavinia: the mana value with X can't exceed the caster's lands.
                if item.ability.is_none()
                    && let Some(cap) = self.mana_value_cap(t.caster, t.spell)
                {
                    let xs = shape
                        .symbols
                        .iter()
                        .filter(|s| matches!(s, ManaSymbol::Variable(_)))
                        .count();
                    let xs = u32::try_from(xs).unwrap_or(1).max(1);
                    let base = self.mana_value_of(t.spell);
                    max = max.min(cap.saturating_sub(base) / xs);
                }
                // "X targets": no more than there are legal targets (CR 601.2c).
                // ("up to X targets" may have fewer.)
                for spec in targets_of(def, item.ability)
                    .iter()
                    .filter(|s| s.count_x && s.up_to.is_none())
                {
                    let n = self
                        .legal_targets(&spec.what, t.caster, Some(t.spell), Some(def))
                        .len();
                    max = max.min(u32::try_from(n).unwrap_or(u32::MAX));
                }
                // "X can't be 0"; "target … with power X or less" needs an X
                // with a legal target (CR 107.3a, 601.2c).
                let mut min = self.x_floor(def, item.ability, t.caster, t.spell);
                // A reduction per X: the least X that can be paid (Dargo).
                if shape.discount_per_x > 0
                    && let Some(lo) = self.least_payable_x(t.caster, &ctx, &shape, except)
                {
                    min = min.max(lo);
                }
                // "target … with mana value X": only an X some legal
                // target has (CR 601.2c).
                let only: Vec<i64> = self
                    .exact_xs(def, item.ability, t.caster, t.spell)
                    .map(|xs| {
                        xs.into_iter()
                            .filter(|x| (min..=max).contains(x))
                            .map(i64::from)
                            .collect()
                    })
                    .unwrap_or_default();
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseNumber {
                        source: t.spell,
                        min: i64::from(min.min(max)),
                        max: i64::from(max),
                        only,
                    },
                    "107.3a",
                );
            }
            CastStage::Symbols => {
                // X is announced (or there is none) by now (CR 601.2b).
                if let Some(i) = self.item_mut(t.spell) {
                    i.x_announced.0 = true;
                }
                let Some(shape) =
                    self.spell_shape(def, item.ability, item.cost, item.object, item.controller)
                else {
                    return;
                };
                let Some(symbol) = shape
                    .symbols
                    .iter()
                    .filter(|s| is_open(s))
                    .nth(item.pays.len())
                    .cloned()
                else {
                    return self.advance(t, CastStage::Targets);
                };
                let options: Vec<SymbolPay> = symbol_options(&symbol)
                    .into_iter()
                    .filter(|o| {
                        let mut pays = item.pays.to_vec();
                        pays.push(*o);
                        self.shape_payable(t.caster, &ctx, &shape, item.x, &pays, except)
                    })
                    .collect();
                debug_assert!(!options.is_empty(), "a payable cost has a payable choice");
                if let [only] = options.as_slice() {
                    let only = *only;
                    if let Some(i) = self.item_mut(t.spell) {
                        i.pays.push(only);
                    }
                    self.tasks.push(Task::Cast(t));
                    return;
                }
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseSymbolPay {
                        spell: t.spell,
                        symbol,
                        options,
                    },
                    "601.2b",
                );
            }
            CastStage::Targets => {
                // CR 702.96b: an overloaded spell has no targets.
                if let CastCost::Alternative(i) = item.cost
                    && item.is_spell()
                    && crate::effects::alt_effect(def, i).is_some()
                {
                    return self.advance(t, CastStage::Pay);
                }
                let slot = usize::from(t.index);
                let Some(spec) = targets_of(def, item.ability).get(slot) else {
                    return self.advance(t, CastStage::Pay);
                };
                let next_slot = CastTask {
                    index: t.index + 1,
                    ..t
                };
                // CR 601.2c: a modal spell requires only its chosen modes' targets.
                let masks = def.mode_masks(item.ability);
                let required = masks.is_empty()
                    || item
                        .modes
                        .iter()
                        .any(|m| masks[usize::from(*m)] & (1 << slot) != 0);
                // CR 702.174m: a slot that depends on the gift.
                let promised = self.gifts.iter().any(|(s, _)| *s == t.spell);
                let kicked = self.kicked.contains(&t.spell);
                let awakened = awaken_cost(def, item.cost);
                if awakened && !self.awakened.contains(&t.spell) {
                    self.awakened.push(t.spell);
                }
                if !required || !slot_applies(spec, promised, kicked, awakened) {
                    self.tasks.push(Task::Cast(next_slot));
                    return;
                }
                let chosen: Vec<Target> = item
                    .targets
                    .iter()
                    .zip(&item.slots)
                    .filter(|(_, s)| usize::from(**s) == slot)
                    .map(|(t, _)| *t)
                    .collect();
                let (mut max, min) = if spec.count_x {
                    // "X targets" is exactly X; "up to X targets" any
                    // number up to X (CR 601.2c).
                    (
                        item.x as usize,
                        if spec.up_to.is_some() {
                            0
                        } else {
                            item.x as usize
                        },
                    )
                } else {
                    (
                        spec.up_to.unwrap_or(1) as usize,
                        spec.at_least
                            .map_or(usize::from(spec.up_to.is_none()), |n| n as usize),
                    )
                };
                // Divided damage: each target needs at least 1 (CR 601.2d).
                if let Some((dslot, amount)) = divided_spec(def, item.ability)
                    && usize::from(dslot) == slot
                {
                    let xctx = EffectCtx {
                        x: item.x,
                        ..ctx.clone()
                    };
                    max = max.min(self.amount(&xctx, &amount) as usize);
                }
                // CR 115.3: the same target can't be chosen twice for one "target".
                // "two target players": not slot N's target (CR 601.2c).
                let other: Vec<Target> = spec
                    .different_from
                    .map(|k| {
                        item.targets
                            .iter()
                            .zip(&item.slots)
                            .filter(|(_, s)| **s == k)
                            .map(|(t, _)| *t)
                            .collect()
                    })
                    .unwrap_or_default();
                let mut candidates: Vec<Target> = self
                    .legal_targets(&spec.what, t.caster, Some(t.spell), Some(def))
                    .into_iter()
                    .filter(|c| !chosen.contains(c) && !other.contains(c))
                    .collect();
                // "target artifact card in that player's graveyard" (Goblin
                // Welder): owned by the controller of slot N's target; and a
                // lead slot's target must leave such a card (CR 601.2c).
                let specs = targets_of(def, item.ability);
                if let kiln_cards::ir::TargetKind::Object(f) = &spec.what
                    && let Some(k) = f.owner_controls_target
                {
                    let lead = item
                        .targets
                        .iter()
                        .zip(&item.slots)
                        .find(|(_, s)| **s == k)
                        .and_then(|(t, _)| match t {
                            Target::Object(id) => self.obj(*id).map(|o| o.controller),
                            // "target cards from their graveyard" after
                            // "target player": that player's cards.
                            Target::Player(q) => Some(*q),
                            _ => None,
                        });
                    candidates.retain(|c| {
                        matches!(c, Target::Object(id) if self.obj(*id).map(|o| o.owner) == lead)
                    });
                }
                // "that each have a different mana value" (CR 601.2c).
                if spec.distinct_mana_values && !chosen.is_empty() {
                    let taken: Vec<u32> = chosen
                        .iter()
                        .filter_map(|x| match x {
                            Target::Object(id) => Some(self.mana_value_of(*id)),
                            _ => None,
                        })
                        .collect();
                    candidates.retain(|c| {
                        matches!(c, Target::Object(id) if !taken.contains(&self.mana_value_of(*id)))
                    });
                }
                // "from a single graveyard" (CR 601.2c): later picks share
                // the first pick's zone.
                if spec.same_zone
                    && let Some(Target::Object(first)) = chosen.first()
                    && let Some(zone) = self.obj(*first).map(|o| o.zone)
                {
                    candidates.retain(|c| {
                        matches!(c, Target::Object(id) if self.obj(*id).is_some_and(|o| o.zone == zone))
                    });
                }
                for later in specs.iter().skip(slot + 1) {
                    if let kiln_cards::ir::TargetKind::Object(f) = &later.what
                        && f.owner_controls_target == u8::try_from(slot).ok()
                        && later.up_to.is_none()
                    {
                        let owners: Vec<PlayerId> = self
                            .legal_targets(&later.what, t.caster, Some(t.spell), Some(def))
                            .iter()
                            .filter_map(|x| match x {
                                Target::Object(id) => self.obj(*id).map(|o| o.owner),
                                _ => None,
                            })
                            .collect();
                        candidates.retain(|c| {
                            matches!(c, Target::Object(id) if self.obj(*id).is_some_and(|o| owners.contains(&o.controller)))
                        });
                    }
                }
                if slot == 0
                    && self.flash_restricted.contains(&t.spell)
                    && let Some(f) = def.spell().and_then(|s| s.flash_if_targets.as_ref())
                {
                    candidates.retain(|c| {
                        matches!(c, Target::Object(id) if self.matches_filter(*id, f, t.caster, None))
                    });
                }
                // "costs {2} less to cast if it targets a black permanent"
                // (CR 601.2f): a first target that forfeits the reduction
                // must leave the cost payable.
                if item.is_spell()
                    && chosen.is_empty()
                    && let Some(f) = def
                        .spell()
                        .and_then(|s| s.cost_reduction.as_ref())
                        .and_then(|q| match q {
                            Quantity::Expr(kiln_cards::ir::QuantityExpr::IfTargets {
                                target,
                                filter,
                                ..
                            }) if usize::from(*target) == slot => Some(filter),
                            _ => None,
                        })
                {
                    let hit = |c: &Target| matches!(c, Target::Object(id) if self.matches_filter(*id, f, t.caster, Some(t.spell)));
                    if let Some(miss) = candidates.iter().find(|c| !hit(c)).copied() {
                        let mut g = self.clone();
                        if let Some(it) = g.item_mut(t.spell) {
                            it.targets.push(miss);
                            it.slots.push(t.index);
                        }
                        let ok = g
                            .spell_shape(def, None, item.cost, item.object, item.controller)
                            .is_some_and(|s| {
                                g.shape_payable(t.caster, &ctx, &s, item.x, &item.pays, except)
                            });
                        if !ok {
                            candidates.retain(|c| hit(c));
                        }
                    }
                }
                // Strive: a target beyond the first must leave the cost payable.
                if item.is_spell()
                    && !item.targets.is_empty()
                    && !self.another_target_payable(def, &item, t.caster, &ctx, except)
                {
                    candidates.clear();
                }
                if chosen.len() >= max || (chosen.len() >= min && candidates.is_empty()) {
                    self.tasks.push(Task::Cast(next_slot));
                    return;
                }
                let mut targets: Vec<Option<Target>> = Vec::new();
                if chosen.len() >= min {
                    targets.push(None);
                }
                targets.extend(candidates.into_iter().map(Some));
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseTarget {
                        spell: t.spell,
                        slot: t.index,
                        targets,
                    },
                    "601.2c",
                );
            }
            CastStage::Pay
                if divided_spec(def, item.ability).is_some() && {
                    let (slot, amount) =
                        divided_spec(def, item.ability).unwrap_or((0, Quantity::Fixed(0)));
                    let n = item.slots.iter().filter(|s| **s == slot).count();
                    let done = self
                        .divisions
                        .iter()
                        .find(|(s, _)| *s == t.spell)
                        .map_or(0, |(_, v)| v.len());
                    let _ = amount;
                    done < n
                } =>
            {
                // CR 601.2d: divide the damage, at least 1 to each target.
                let (slot, amount) =
                    divided_spec(def, item.ability).unwrap_or((0, Quantity::Fixed(0)));
                let targets: Vec<Target> = item
                    .targets
                    .iter()
                    .zip(&item.slots)
                    .filter(|(_, s)| **s == slot)
                    .map(|(t, _)| *t)
                    .collect();
                let xctx = EffectCtx {
                    x: item.x,
                    ..ctx.clone()
                };
                let total = self.amount(&xctx, &amount);
                let done: Vec<(Target, u32)> = self
                    .divisions
                    .iter()
                    .find(|(s, _)| *s == t.spell)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                let used: u32 = done.iter().map(|(_, n)| *n).sum();
                let k = done.len();
                if k + 1 == targets.len() {
                    // The last target gets the rest.
                    self.push_division(t.spell, targets[k], total.saturating_sub(used));
                    self.tasks.push(Task::Cast(t));
                    return;
                }
                let left = u32::try_from(targets.len() - k - 1).unwrap_or(0);
                let max = total.saturating_sub(used).saturating_sub(left).max(1);
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChooseNumber {
                        source: t.spell,
                        min: 1,
                        only: Vec::new(),
                        max: i64::from(max),
                    },
                    "601.2d",
                );
            }
            CastStage::Pay => {
                // CR 601.2f: the total cost; 601.2g–h: activate mana abilities and pay.
                let req = self.cast_requirement(def, &item).0;
                if req.is_paid() {
                    return self.advance(t, CastStage::PayOther);
                }
                let spell = item.ability.is_none().then_some(t.spell);
                let pays_for = (spell.is_some() || self.on_battlefield(t.spell)).then_some(t.spell);
                // Harmonize's creature is tapped for the cost, not for mana.
                let except = match item.cost {
                    CastCost::Harmonize { tap: Some(c) } => Some(c),
                    _ => except,
                };
                let plans = enumerate_plans(
                    &req,
                    &self.usable_pool(t.caster, pays_for),
                    &self.mana_sources_for(t.caster, except, pays_for),
                );
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::PayMana {
                        spell: t.spell,
                        plans,
                    },
                    "601.2h",
                );
            }
            CastStage::PayOther => {
                // CR 702.180b: harmonize taps its creature as the cost is paid.
                if let CastCost::Harmonize { tap: Some(c) } = item.cost {
                    self.tap(c);
                }
                // CR 702.119c: emerge's creature is sacrificed as the total
                // cost is paid.
                if let CastCost::Emerge { sacrifice } = item.cost {
                    let mut paying = ctx.clone();
                    paying.paying = true;
                    self.sacrifice_all(&mut paying, &[sacrifice]);
                }
                self.advance(t, CastStage::Done);
                let Some(shape) =
                    self.spell_shape(def, item.ability, item.cost, item.object, item.controller)
                else {
                    return;
                };
                let life = self.cast_requirement(def, &item).1;
                let mut parts = shape.other;
                if life > 0 {
                    parts.push(CostPart::PayLife(Quantity::Fixed(life)));
                }
                if !parts.is_empty() {
                    self.tasks.push(Task::Effect(Box::new(EffectTask::paying(
                        ctx, t.caster, &parts,
                    ))));
                }
            }
            // A triggered ability is simply on the stack now (CR 603.3d).
            CastStage::Done if item.trigger.is_some() => self.became_targets(&item, t.caster),
            CastStage::Done => match item.ability {
                // CR 601.2i: the spell becomes cast.
                None => {
                    if self.pool.tracks_spells() {
                        let colors = self.chars(t.spell).map_or(def.colors, |c| c.colors());
                        self.cast_this_turn.push(crate::state::CastRecord {
                            player: t.caster,
                            def: def_id,
                            object: t.spell,
                            colors,
                        });
                    }
                    self.log(Event::SpellCast {
                        player: t.caster,
                        object: t.spell,
                        def: def_id,
                    });
                    self.became_targets(&item, t.caster);
                }
                // CR 116.2f: a special action doesn't use the stack; it's done
                // now, with no chance to respond (and isn't an activation).
                Some(ability)
                    if activated(def, ability).is_some_and(|x| {
                        matches!(
                            x.timing,
                            Timing::SpecialAction | Timing::SpecialActionSorcery
                        )
                    }) =>
                {
                    self.tasks.push(Task::Resolve);
                }
                // CR 602.2b (applying 601.2i): the ability becomes activated.
                Some(ability) => {
                    if activated(def, ability).is_some_and(|x| x.per_turn_limit().is_some()) {
                        self.activated_this_turn.push((t.spell, ability));
                    }
                    if activated(def, ability).is_some_and(|x| x.power_up) {
                        self.activated_ever.push((t.spell, ability));
                    }
                    if activated(def, ability).is_some_and(is_loyalty) {
                        self.activated_this_turn.push((t.spell, LOYALTY_USED));
                    }
                    self.log(Event::AbilityActivated {
                        player: t.caster,
                        source: t.spell,
                        def: def_id,
                        ability,
                    });
                    self.became_targets(&item, t.caster);
                }
            },
        }
    }

    /// Each permanent a spell or ability targets "becomes the target" once
    /// (CR 115.1, 702.21a); only logged when something could trigger.
    fn became_targets(&mut self, item: &StackItem, controller: PlayerId) {
        if !self.pool.has_triggers() {
            return;
        }
        // CR 700.13: targeting an opponent, a permanent, spell or ability
        // an opponent controls, or a card in an opponent's graveyard.
        let opp = |g: &Self, q: PlayerId| {
            q != controller && g.player_rel(kiln_cards::ir::PlayerRel::Opponent, controller, q)
        };
        let crime = item.targets.iter().any(|t| match *t {
            Target::Player(q) => opp(self, q),
            Target::Object(id) => self.obj(id).is_some_and(|o| match o.zone {
                ZoneId::Battlefield => opp(self, o.controller),
                ZoneId::Graveyard(q) => opp(self, q),
                ZoneId::Stack => self
                    .stack
                    .iter()
                    .any(|s| s.object == id && s.is_spell() && opp(self, s.controller)),
                _ => false,
            }),
            Target::StackAbility { source, .. } => self
                .stack
                .iter()
                .any(|s| s.object == source && !s.is_spell() && opp(self, s.controller)),
        });
        if crime {
            self.log(Event::CommittedCrime { player: controller });
        }
        let mut seen: SmallVec<[ObjectId; 4]> = SmallVec::new();
        for t in &item.targets {
            if let Target::Object(id) = *t
                && !seen.contains(&id)
                && self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
            {
                seen.push(id);
                self.log(Event::BecameTarget {
                    target: id,
                    source: item.object,
                    ability: item.ability,
                    controller,
                });
            }
        }
    }

    /// [`cost_shape`] for a spell, with mana spent as though it were any
    /// color when an effect allows it (Opposition Agent): every colored
    /// symbol is then payable by any mana.
    /// `caster`: who casts it (CR 601.2f: "spells you cast" means the
    /// caster's, even before the card is on the stack).
    fn spell_shape(
        &self,
        def: &CardDef,
        ability: Option<u8>,
        cost: CastCost,
        object: ObjectId,
        caster: PlayerId,
    ) -> Option<CostShape> {
        let mut shape = self.spell_shape_inner(def, ability, cost, object, caster)?;
        // K'rrik: each {B} in the cost may be paid with 2 life instead, as
        // though it were {B/P} (CR 107.4f).
        if self.player_has_rule(caster, kiln_cards::ir::PlayerRuleKind::BlackManaAsTwoLife) {
            for s in &mut shape.symbols {
                if *s == ManaSymbol::Colored(kiln_types::Color::Black) {
                    *s = ManaSymbol::Phyrexian(kiln_types::Color::Black);
                }
            }
        }
        Some(shape)
    }

    fn spell_shape_inner(
        &self,
        def: &CardDef,
        ability: Option<u8>,
        cost: CastCost,
        object: ObjectId,
        caster: PlayerId,
    ) -> Option<CostShape> {
        // CR 708.4: a face-down spell has only the face-down 2/2's
        // characteristics, so its cost is judged as that object: the card's
        // own additional costs and reductions, and other effects keyed to
        // its types or colors, don't apply to it.
        if ability.is_none()
            && cost == CastCost::FaceDown
            && let Some(fd) = def
                .face_down_kind()
                .and_then(|ward| self.pool.face_down_def(ward))
            && self.obj(object).is_some_and(|o| o.def != fd)
        {
            let mut g = self.clone();
            if let Some(o) = g.objects.get_mut(object) {
                o.def = fd;
            }
            g.bump_layers();
            let fd_def = g.def(fd).clone();
            return g
                .spell_shape(&fd_def, ability, cost, object, caster)
                .map(|s| CostShape {
                    face_down: true,
                    ..s
                });
        }
        let mut shape = cost_shape(def, ability, cost)?;
        if ability.is_none() && cost == CastCost::Prowl {
            let extra = self.prowl_cost(object, caster)?;
            add_parts(&mut shape, &extra);
        }
        if ability.is_none() {
            let extra = match self.linked_casting.iter().find(|(s, _)| *s == object) {
                Some((_, parts)) => Some(parts.clone()),
                None if self.exile_permission(object).is_none()
                    && !self.cast_permitted(object, caster) =>
                {
                    self.linked_cast_cost(object, caster)
                }
                None => None,
            };
            if let Some(extra) = extra {
                add_parts(&mut shape, &extra);
            }
        }
        if ability.is_none() && cost == CastCost::Escape {
            let extra = self
                .escaping
                .iter()
                .find(|(s, _)| *s == object)
                .map(|(_, parts)| parts.clone())
                .or_else(|| {
                    let p = self.obj(object)?.owner;
                    self.escape_cost(object, p)
                })?;
            add_parts(&mut shape, &extra);
        }
        // "as though it had flash if you pay {2} more" (CR 601.2f, 601.3b).
        if ability.is_none()
            && let Some(extra) = flash_surcharge(def)
            && self.flash_surcharge_due(def, object, caster)
        {
            add_parts(&mut shape, extra);
        }
        // "This ability costs {1} less to activate for each ...": generic mana only.
        if let Some(i) = ability
            && let Some(x) = activated(def, i)
            && let Some(q) = &x.cost_reduction
            && let Some(o) = self.obj(object)
        {
            let ctx = crate::effects::EffectCtx::new(
                crate::effects::AbilityRef {
                    def: o.def,
                    ability: i,
                },
                object,
                o.controller,
            );
            let mut left = self.amount(&ctx, q);
            for s in &mut shape.symbols {
                if let ManaSymbol::Generic(n) = s {
                    let cut = (*n).min(left);
                    *n -= cut;
                    left -= cut;
                }
            }
            shape.symbols.retain(|s| *s != ManaSymbol::Generic(0));
        }
        // CR 702.193a-b: power-up, reduced by the permanent's mana cost if it
        // entered this turn: colored by the same color, the rest generic.
        if let Some(i) = ability
            && activated(def, i).is_some_and(|x| x.power_up)
            && self.entered_this_turn.contains(&object)
            && let Some(cost) = self
                .chars(object)
                .and_then(|c| self.def(c.def_id()).mana_cost.clone())
        {
            let mut generic = 0u32;
            for sym in cost.symbols() {
                match sym {
                    ManaSymbol::Generic(n) => generic += n,
                    ManaSymbol::Variable(_) => {}
                    other => {
                        if let Some(pos) = shape.symbols.iter().position(|s| s == other) {
                            shape.symbols.remove(pos);
                        } else {
                            generic += 1;
                        }
                    }
                }
            }
            for s in &mut shape.symbols {
                if let ManaSymbol::Generic(n) = s {
                    let cut = (*n).min(generic);
                    *n -= cut;
                    generic -= cut;
                }
            }
            shape.symbols.retain(|s| *s != ManaSymbol::Generic(0));
        }
        // Power Artifact: "cost {N} less to activate", leaving at least one mana.
        if ability.is_some() {
            let (cut, full) = self.activation_cost_reduction(object, caster);
            if cut > 0 {
                reduce_keeping_one(&mut shape.symbols, cut);
            }
            // Blossoming Tortoise: generic mana only, down to nothing.
            if full > 0 {
                let mut left = full;
                for s in &mut shape.symbols {
                    if let ManaSymbol::Generic(n) = s {
                        let c = (*n).min(left);
                        *n -= c;
                        left -= c;
                    }
                }
                shape.symbols.retain(|s| *s != ManaSymbol::Generic(0));
            }
        }
        // Strive: "costs [cost] more for each target beyond the first" (CR 601.2f).
        if ability.is_none()
            && let Some(s) = def.spell()
            && !s.per_extra_target.is_empty()
            && let Some(item) = self
                .stack
                .iter()
                .rev()
                .find(|i| i.is_spell() && i.object == object)
        {
            for _ in 1..item.targets.len() {
                add_parts(&mut shape, &s.per_extra_target);
            }
        }
        // CR 702.47a: each splice cost is part of the total cost.
        if ability.is_none() && !self.spliced.is_empty() {
            for &(_, _, sd) in self.spliced.iter().filter(|x| x.0 == object) {
                if let Some(c) = splice_of(self.def(sd)) {
                    add_parts(&mut shape, &c.1);
                }
            }
        }
        // CR 702.33: a paid kicker is part of the total cost.
        if ability.is_none()
            && self.kicked.contains(&object)
            && let Some(k) = kicker_cost(def)
        {
            add_parts(&mut shape, &k);
        }
        // CR 702.157a: each squad payment is part of the total cost.
        if ability.is_none()
            && let Some(n) = self.squad_paid.iter().find(|x| x.0 == object).map(|x| x.1)
            && let Some(sq) = squad_cost(def)
        {
            for _ in 0..n {
                add_parts(&mut shape, sq);
            }
        }
        // CR 702.27a: a paid buyback is part of the total cost.
        if ability.is_none()
            && self.bought_back.contains(&object)
            && let Some(b) = buyback_cost(def)
        {
            add_parts(&mut shape, b);
        }
        // CR 702.166a: a paid bargain is part of the total cost.
        if ability.is_none()
            && self.bargained.contains(&object)
            && let Some(b) = bargain_cost(def)
        {
            add_parts(&mut shape, &b);
        }
        // CR 702.172a: spree, each chosen mode's additional cost.
        if ability.is_none()
            && let Some(costs) = spree_costs(def)
            && let Some(item) = self
                .stack
                .iter()
                .find(|s| s.is_spell() && s.object == object)
        {
            for m in &item.modes {
                if let Some(parts) = costs.get(usize::from(*m)) {
                    add_parts(&mut shape, parts);
                }
            }
        }
        // CR 702.42a: entwine, with more modes than the spell normally allows.
        if ability.is_none()
            && let Some(e) = entwine_cost(def)
            && let Some(Effect::Modal { max, .. }) = def.spell().map(|s| &s.effect)
            && let Some(item) = self
                .stack
                .iter()
                .find(|s| s.is_spell() && s.object == object)
            && item.modes.len() > *max as usize
        {
            add_parts(&mut shape, e);
        }
        // CR 702.120a: escalate, for each mode beyond the first.
        if ability.is_none()
            && let Some(e) = escalate_cost(def)
            && let Some(item) = self
                .stack
                .iter()
                .find(|s| s.is_spell() && s.object == object)
        {
            for _ in 1..item.modes.len() {
                add_parts(&mut shape, e);
            }
        }
        // CR 601.2b: the chosen "[A] or [B]" additional cost.
        if ability.is_none()
            && let Some(&(_, j)) = self.cost_choice.iter().find(|(o, _)| *o == object)
            && let Some(parts) = def
                .spell()
                .and_then(|s| s.additional_cost_options.get(usize::from(j)))
        {
            add_parts(&mut shape, parts);
        }
        // CR 601.2f: cost increases apply whatever cost is paid (T24).
        if ability.is_none() {
            let more = self.cost_increase(object, caster);
            if more > 0 {
                shape.symbols.push(ManaSymbol::Generic(more));
            }
        }
        // CR 903.8: commander tax, an additional cost whatever cost is paid.
        if ability.is_none() {
            let tax = self.commander_tax(object);
            if tax > 0 {
                shape.symbols.push(ManaSymbol::Generic(tax));
            }
        }
        // CR 601.2f: cost reductions, after increases and additional costs;
        // they reduce only the generic part, never below zero.
        if ability.is_none() {
            let mut left = self.cost_reduction(object, caster);
            // CR 702.125a-c: undaunted, {1} less for each opponent still in
            // the game, once per instance.
            let undaunted = def
                .abilities
                .iter()
                .filter(|a| matches!(a, Ability::Keyword(kiln_cards::ir::Keyword::Undaunted)))
                .count();
            if undaunted > 0 {
                let opponents = self.players_in_game() - usize::from(self.in_game(caster));
                left =
                    left.saturating_add(u32::try_from(undaunted * opponents).unwrap_or(u32::MAX));
            }
            if let Some(o) = self.obj(object)
                && let Some((i, q)) = def.abilities.iter().enumerate().find_map(|(i, a)| match a {
                    Ability::Spell(s) => s.cost_reduction.as_ref().map(|q| (i, q)),
                    _ => None,
                })
                && let Ok(i) = u8::try_from(i)
            {
                let mut ctx = crate::effects::EffectCtx::new(
                    crate::effects::AbilityRef {
                        def: o.def,
                        ability: i,
                    },
                    object,
                    // "you" is the caster, even for a card owned by another
                    // player (Ragavan's exiled card).
                    caster,
                );
                // "if it targets …" (CR 601.2f): the targets chosen so far.
                if o.zone == ZoneId::Stack
                    && let Some(it) = self.item(object)
                {
                    for (tg, s) in it.targets.iter().zip(&it.slots) {
                        let s = usize::from(*s);
                        while ctx.targets.len() <= s {
                            ctx.targets.push(SmallVec::new());
                        }
                        ctx.targets[s].push(*tg);
                    }
                }
                // CR 601.2f: the total cost is locked in with the spell on the
                // stack, so the card doesn't count itself where it was
                // (Emrakul cast from a graveyard).
                // A reduction per X (Dargo) is taken off once X is known:
                // it is linear in X, so the difference at X = 1 is its rate.
                let at = |g: &Game, x: u32| {
                    let c = crate::effects::EffectCtx { x, ..ctx.clone() };
                    g.amount(&c, q)
                };
                let (fixed, one) = if o.zone == ZoneId::Stack {
                    (at(self, 0), at(self, 1))
                } else {
                    let mut g = self.clone();
                    g.zone_vec_mut(o.zone).retain(|x| *x != object);
                    g.bump_layers();
                    (at(&g, 0), at(&g, 1))
                };
                left += fixed;
                shape.discount_per_x = one.saturating_sub(fixed);
            }
            for s in &mut shape.symbols {
                if let ManaSymbol::Generic(n) = s {
                    let cut = (*n).min(left);
                    *n -= cut;
                    left -= cut;
                }
            }
            shape.symbols.retain(|s| *s != ManaSymbol::Generic(0));
        }
        // CR 601.2f: effects on the total cost itself, after increases and
        // reductions (Trinisphere).
        if ability.is_none() && self.pool.has_rule_statics() {
            shape.min_total = self
                .active_rule_statics()
                .iter()
                .filter_map(|(_, _, e)| match e {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::SpellsCostAtLeast(n),
                    ) => Some(*n),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
        }
        // CR 702.180a: harmonize's reduction is the tapped creature's power.
        if let CastCost::Harmonize { tap: Some(c) } = cost {
            shape.tap = Some(c);
            shape.discount = u32::try_from(self.power(c).max(0)).unwrap_or(0);
        }
        // CR 702.119a: emerge's reduction is the sacrificed creature's mana
        // value (generic mana only).
        if let CastCost::Emerge { sacrifice } = cost {
            shape.discount = shape.discount.saturating_add(self.mana_value_of(sacrifice));
        }
        let any_color = (ability.is_none()
            && (self.any_color_spells.contains(&object)
                || self.exile_permission(object).is_some_and(|(_, any)| any)
                || self
                    .live_permissions()
                    .any(|x| x.card == object && x.any_mana)))
            || (ability.is_some() && self.any_color_for_creature_ability(object, caster))
            // Chromatic Orrery (CR 609.4b).
            || (self.pool.has_rule_statics()
                && self.active_rule_statics().iter().any(|(_, c, e)| {
                    *c == caster
                        && matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::SpendManaAsAnyColor
                            )
                        )
                }));
        // Quicksilver Elemental: blue mana as though it were any color, for
        // this object's own abilities: each colored symbol may take blue.
        if ability.is_some()
            && !any_color
            && self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(s, _, e)| {
                *s == object
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::BlueAsAnyColorForOwnAbilities
                        )
                    )
            })
        {
            for s in &mut shape.symbols {
                if let ManaSymbol::Colored(c) = *s
                    && c != kiln_types::Color::Blue
                {
                    *s = ManaSymbol::Hybrid(kiln_types::Color::Blue, c);
                }
            }
        }
        if any_color {
            for s in &mut shape.symbols {
                if matches!(
                    s,
                    ManaSymbol::Colored(_)
                        | ManaSymbol::Hybrid(..)
                        | ManaSymbol::ColorlessHybrid(_)
                ) {
                    *s = ManaSymbol::Generic(1);
                }
            }
        }
        Some(shape)
    }

    /// The mana requirement and Phyrexian life of the chosen cost.
    pub(crate) fn cast_requirement(&self, def: &CardDef, item: &StackItem) -> (CostReq, i64) {
        self.spell_shape(def, item.ability, item.cost, item.object, item.controller)
            .map(|s| {
                let (mut req, life) = requirement(&s.symbols, item.x, &item.pays);
                req.generic = req
                    .generic
                    .saturating_sub(s.discount + s.discount_per_x.saturating_mul(item.x))
                    + floor_extra(&s, item.x);
                (req, life)
            })
            .unwrap_or_default()
    }

    /// CR 702.174a: the caster chooses the opponent who gets the gift.
    fn promise_gift(&mut self, t: CastTask) {
        let opponents: Vec<PlayerId> = self
            .turn_order_from(t.caster)
            .into_iter()
            .filter(|q| *q != t.caster && self.in_game(*q))
            .collect();
        match opponents.as_slice() {
            [] => self.advance(t, CastStage::X),
            [only] => {
                self.gifts.push((t.spell, *only));
                self.advance(t, CastStage::X);
            }
            _ => {
                self.tasks.push(Task::Cast(t));
                self.decide(
                    t.caster,
                    DecisionKind::ChoosePlayer {
                        source: t.spell,
                        players: opponents,
                    },
                    "702.174a",
                );
            }
        }
    }

    /// Cards in the caster's hand that may be spliced onto the spell now
    /// (CR 702.47a): of the subtype, not yet spliced onto it (CR 702.47c),
    /// and the total cost with its splice cost is payable.
    fn splice_candidates(
        &self,
        t: CastTask,
        def: &CardDef,
        ctx: &EffectCtx,
        except: Option<ObjectId>,
    ) -> Vec<ObjectId> {
        let Some(item) = self.stack.iter().find(|s| s.object == t.spell) else {
            return Vec::new();
        };
        if !item.is_spell() {
            return Vec::new();
        }
        let shape = self.spell_shape(def, None, item.cost, item.object, item.controller);
        self.player(t.caster)
            .hand
            .iter()
            .copied()
            .filter(|c| !self.spliced.iter().any(|x| x.0 == t.spell && x.1 == *c))
            .filter(|c| {
                let Some((onto, cost)) = self.obj_def(*c).and_then(splice_of) else {
                    return false;
                };
                // "Splice onto instant or sorcery" (CR 702.47a): card types.
                let fits = if onto == "instant or sorcery" {
                    def.is(CardType::Instant) || def.is(CardType::Sorcery)
                } else {
                    def.type_line.has_subtype(&onto)
                };
                fits && shape.clone().is_some_and(|mut s| {
                    add_parts(&mut s, &cost);
                    self.shape_payable(t.caster, ctx, &s, 0, &[], except)
                })
            })
            .collect()
    }

    /// CR 702.103b: a spell cast for its bestow cost becomes its bestowed
    /// Aura definition (an Aura spell targeting a creature).
    /// CR 708.4: a spell cast face down becomes the face-down 2/2 as it's
    /// cast; its card is remembered (hidden from other players, CR 708.5).
    fn apply_face_down(&mut self, spell: ObjectId) {
        let Some(item) = self
            .stack
            .iter()
            .find(|s| s.object == spell && s.is_spell())
        else {
            return;
        };
        if item.cost != CastCost::FaceDown {
            return;
        }
        let real = item.source_def;
        let Some(fd) = self
            .def(real)
            .face_down_kind()
            .and_then(|ward| self.pool.face_down_def(ward))
        else {
            return;
        };
        self.morphed.push((spell, real));
        if let Some(o) = self.objects.get_mut(spell) {
            o.def = fd;
        }
        self.bump_layers();
        if let Some(x) = self.item_mut(spell) {
            x.source_def = fd;
        }
        self.bump_layers();
    }

    /// CR 702.162a, 701.28a: cast converted, the spell is its back face (its
    /// cost and what it was cast as stay the front face's).
    fn apply_converted(&mut self, spell: ObjectId) {
        let Some(item) = self
            .stack
            .iter()
            .find(|s| s.object == spell && s.is_spell())
        else {
            return;
        };
        let disturb = item.cost == CastCost::Disturb;
        if item.cost != CastCost::Converted && !disturb {
            return;
        }
        let Some(back) = self.def(item.source_def).back else {
            return;
        };
        if let Some(o) = self.objects.get_mut(spell) {
            o.def = back;
        }
        // CR 712.11a, 712.11c: cast transformed, the spell is only its back
        // face, so its targets (an Aura's) are the back face's; its disturb
        // cost stays readable there (CardDef::disturb).
        if disturb && let Some(x) = self.item_mut(spell) {
            x.source_def = back;
        }
        self.bump_layers();
    }

    fn apply_bestow(&mut self, spell: ObjectId) {
        let Some(item) = self
            .stack
            .iter()
            .find(|s| s.object == spell && s.is_spell())
        else {
            return;
        };
        let CastCost::Alternative(i) = item.cost else {
            return;
        };
        let def = self.def(item.source_def);
        let bestow = def
            .spell()
            .and_then(|s| s.alternative_costs.get(usize::from(i)))
            .is_some_and(|a| a.bestow);
        let Some(b) = def.bestowed.filter(|_| bestow) else {
            return;
        };
        if let Some(o) = self.objects.get_mut(spell) {
            o.def = b;
        }
        self.bump_layers();
        if let Some(x) = self.item_mut(spell) {
            x.source_def = b;
        }
        self.bump_layers();
    }

    /// Records one target's share of a spell's divided damage.
    fn push_division(&mut self, spell: ObjectId, target: Target, n: u32) {
        match self.divisions.iter_mut().find(|(s, _)| *s == spell) {
            Some((_, v)) => v.push((target, n)),
            None => self.divisions.push((spell, vec![(target, n)])),
        }
    }

    pub(crate) fn cast_answer(&mut self, t: CastTask, kind: DecisionKind, option: usize) {
        match kind {
            DecisionKind::ChooseAdditionalCost { options, .. } => {
                self.cost_choice.push((t.spell, options[option]));
                self.advance(t, CastStage::X);
            }
            DecisionKind::ChooseMode { modes, .. } => match modes[option] {
                None => {
                    let next = self.after_modes(t.spell);
                    self.advance(t, next);
                }
                Some(m) => {
                    if let Some(i) = self.item_mut(t.spell) {
                        i.modes.push(m);
                        i.modes.sort_unstable();
                    }
                    self.tasks.push(Task::Cast(t));
                }
            },
            DecisionKind::ChooseCost { options, .. } => {
                if let Some(i) = self.item_mut(t.spell) {
                    i.cost = options[option];
                }
                if matches!(
                    options[option],
                    CastCost::Flashback | CastCost::Harmonize { .. }
                ) || self.aftermath_from_graveyard(t.spell)
                {
                    self.flashback.push(t.spell);
                }
                self.apply_bestow(t.spell);
                self.apply_face_down(t.spell);
                self.apply_converted(t.spell);
                self.advance(t, CastStage::Splice);
            }
            DecisionKind::ChooseCard {
                purpose: crate::decision::CardPurpose::Splice,
                cards,
                ..
            } => match cards[option] {
                Some(card) => {
                    if let Some(d) = self.obj(card).map(|o| o.def) {
                        self.spliced.push((t.spell, card, d));
                        self.log(crate::events::Event::Revealed {
                            player: t.caster,
                            objects: vec![card],
                        });
                    }
                    self.advance(t, CastStage::Splice);
                }
                None => self.advance(t, CastStage::Kicker),
            },
            DecisionKind::Optional {
                kind: crate::decision::OptionalKind::Kicker,
                ..
            } => {
                if option == 1 && !self.kicked.contains(&t.spell) {
                    self.kicked.push(t.spell);
                }
                self.advance(t, CastStage::Squad);
            }
            DecisionKind::Optional {
                kind:
                    crate::decision::OptionalKind::Squad
                    | crate::decision::OptionalKind::Multikicker
                    | crate::decision::OptionalKind::Replicate,
                ..
            } => {
                if option == 1 {
                    // CR 702.33d: paying multikicker even once kicks the spell.
                    if self.obj(t.spell).is_some_and(|o| {
                        repeat_cost(self.def(o.def))
                            .is_some_and(|x| x.1 == crate::decision::OptionalKind::Multikicker)
                    }) && !self.kicked.contains(&t.spell)
                    {
                        self.kicked.push(t.spell);
                    }
                    match self.squad_paid.iter_mut().find(|x| x.0 == t.spell) {
                        Some(x) => x.1 += 1,
                        None => self.squad_paid.push((t.spell, 1)),
                    }
                    self.advance(t, CastStage::Squad);
                } else {
                    self.advance(t, CastStage::Buyback);
                }
            }
            DecisionKind::Optional {
                kind: crate::decision::OptionalKind::Buyback,
                ..
            } => {
                if option == 1 && !self.bought_back.contains(&t.spell) {
                    self.bought_back.push(t.spell);
                }
                self.advance(t, CastStage::Bargain);
            }
            DecisionKind::Optional {
                kind: crate::decision::OptionalKind::Bargain,
                ..
            } => {
                if option == 1 && !self.bargained.contains(&t.spell) {
                    self.bargained.push(t.spell);
                }
                self.advance(t, CastStage::Gift);
            }
            DecisionKind::Optional {
                kind: crate::decision::OptionalKind::Gift,
                ..
            } => {
                if option == 1 {
                    self.promise_gift(t);
                } else {
                    self.advance(t, CastStage::X);
                }
            }
            DecisionKind::ChoosePlayer { players, .. } => {
                if let Some(&p) = players.get(option) {
                    self.gifts.retain(|(s, _)| *s != t.spell);
                    self.gifts.push((t.spell, p));
                }
                self.advance(t, CastStage::X);
            }
            // CR 601.2d: one target's share of divided damage.
            k @ DecisionKind::ChooseNumber { .. } if t.stage == CastStage::Pay => {
                let n = u32::try_from(k.number_at(option)).unwrap_or(1);
                // The item being put on the stack is the topmost one from this
                // object: an evoked Fury's enters and sacrifice triggers share
                // a source.
                let target = self.item(t.spell).and_then(|item| {
                    let def = self.def(item.source_def);
                    let (slot, _) = divided_spec(def, item.ability)?;
                    let done = self
                        .divisions
                        .iter()
                        .find(|(s, _)| *s == t.spell)
                        .map_or(0, |(_, v)| v.len());
                    item.targets
                        .iter()
                        .zip(&item.slots)
                        .filter(|(_, s)| **s == slot)
                        .map(|(t, _)| *t)
                        .nth(done)
                });
                if let Some(target) = target {
                    self.push_division(t.spell, target, n);
                }
                self.tasks.push(Task::Cast(t));
            }
            k @ DecisionKind::ChooseNumber { .. } => {
                let x = u32::try_from(k.number_at(option)).unwrap_or(0);
                if let Some(i) = self.item_mut(t.spell) {
                    i.x = x;
                }
                self.advance(t, CastStage::Symbols);
            }
            DecisionKind::ChooseSymbolPay { options, .. } => {
                if let Some(i) = self.item_mut(t.spell) {
                    i.pays.push(options[option]);
                }
                self.tasks.push(Task::Cast(t));
            }
            DecisionKind::ChooseTarget { targets, slot, .. } => match targets[option] {
                None => self.tasks.push(Task::Cast(CastTask {
                    index: t.index + 1,
                    ..t
                })),
                Some(target) => {
                    if let Some(i) = self.item_mut(t.spell) {
                        i.targets.push(target);
                        i.slots.push(slot);
                    }
                    self.tasks.push(Task::Cast(t));
                }
            },
            DecisionKind::PayMana { plans, .. } => {
                self.advance(t, CastStage::PayOther);
                if let Some(plan) = plans.get(option) {
                    let spell = self
                        .item(t.spell)
                        .is_some_and(|i| i.ability.is_none())
                        .then_some(t.spell);
                    let pays_for =
                        (spell.is_some() || self.on_battlefield(t.spell)).then_some(t.spell);
                    self.execute_plan(t.caster, plan, pays_for);
                } else if let Some(item) = self.item(t.spell) {
                    let def = self.def(item.source_def);
                    let remaining = self.cast_requirement(def, item).0;
                    let except = taps_source(def, item.ability).then_some(t.spell);
                    self.tasks.push(Task::ManualPay(ManualPayTask {
                        spell: t.spell,
                        payer: t.caster,
                        remaining,
                        except,
                    }));
                }
            }
            other => unreachable!("cast procedure got {other:?}"),
        }
    }

    /// Manual payment steps that keep the payment completable.
    pub(crate) fn manual_steps(&self, t: &ManualPayTask) -> Vec<ManaStep> {
        let spell = self.spell_being_cast(t.spell).then_some(t.spell);
        let pays_for = (spell.is_some() || self.on_battlefield(t.spell)).then_some(t.spell);
        let pool = self.usable_pool(t.payer, pays_for);
        // The sources a payment plan offered for this spell (restricted mana
        // it may be spent on included, CR 106.6).
        let plan_spell = self
            .item(t.spell)
            .is_some_and(|i| i.ability.is_none())
            .then_some(t.spell)
            .or(spell);
        let sources = self.mana_sources_for(t.payer, t.except, plan_spell.or(pays_for));
        let mut steps = Vec::new();
        for m in ManaType::ALL {
            if pool.get(m) == 0 {
                continue;
            }
            let mut rem = t.remaining;
            if !rem.pay_one(m) {
                continue;
            }
            let mut p2 = pool;
            p2.0[m.index()] -= 1;
            if payable(&rem, &p2, &sources) {
                steps.push(ManaStep::Spend(m));
            }
        }
        for (i, s) in sources.iter().enumerate() {
            let rest: Vec<_> = sources
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, x)| x.clone())
                .collect();
            for (ability, bags) in &s.abilities {
                for bag in bags {
                    let mut p2 = pool;
                    for m in ManaType::ALL {
                        p2.add(m, u32::from(bag[m.index()]));
                    }
                    if payable(&t.remaining, &p2, &rest) {
                        steps.push(ManaStep::Activate {
                            source: s.object,
                            ability: *ability,
                            bag: *bag,
                        });
                    }
                }
            }
        }
        steps
    }

    pub(crate) fn manual_pay_step(&mut self, t: ManualPayTask) {
        if t.remaining.is_paid() {
            return;
        }
        let steps = self.manual_steps(&t);
        debug_assert!(
            !steps.is_empty(),
            "a feasible payment always has a next step"
        );
        self.tasks.push(Task::ManualPay(t));
        self.decide(
            t.payer,
            DecisionKind::ManaStep {
                spell: t.spell,
                steps,
            },
            "601.2g",
        );
    }

    pub(crate) fn manual_pay_answer(&mut self, mut t: ManualPayTask, step: ManaStep) {
        match step {
            ManaStep::Activate {
                source,
                ability,
                bag,
            } => {
                if ability == crate::mana::CONVOKE {
                    self.convoked.push((t.spell, source));
                }
                self.tasks.push(Task::ManualPay(t));
                self.activate_mana(source, ability, Some(bag));
            }
            ManaStep::Spend(m) => {
                if t.remaining.pay_one(m) {
                    self.player_mut(t.payer).pool.0[m.index()] -= 1;
                    let spell = self.spell_being_cast(t.spell).then_some(t.spell);
                    let pays_for =
                        (spell.is_some() || self.on_battlefield(t.spell)).then_some(t.spell);
                    self.note_mana_spent(pays_for, m, 1);
                    self.spend_artifact_mana(t.payer, m, 1, spell);
                    self.consume_restricted(t.payer, m, 1, pays_for);
                }
                self.tasks.push(Task::ManualPay(t));
            }
        }
    }
}

/// Why an action isn't available (FR-E10, the judge tool): the rule and the
/// reason, naming the card responsible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Explanation {
    pub cr: kiln_types::CrRef,
    pub reason: String,
}

fn explain(cr: &str, reason: impl Into<String>) -> Explanation {
    Explanation {
        cr: cr
            .parse()
            .unwrap_or_else(|e| panic!("engine CR literal {cr:?}: {e}")),
        reason: reason.into(),
    }
}

impl Game {
    /// Why `p` can't take `action` now: the checks the engine makes before
    /// offering it, in order, each with its rule (FR-E10). Empty when the
    /// action is offered now. Explanations come from the engine's own
    /// checks, never from a policy ([[Judge Tool UX]]).
    pub fn why_not(&self, p: PlayerId, action: &crate::decision::Action) -> Vec<Explanation> {
        use crate::decision::Action;
        let mut out = Vec::new();
        let name = |id: ObjectId| self.object_name(id).unwrap_or("that object").to_owned();
        match &self.pending {
            Some(d) if self.decider_for(d.player) == p => match &d.kind {
                DecisionKind::Priority { actions } if actions.contains(action) => return out,
                DecisionKind::Priority { .. } => {}
                _ => out.push(explain(
                    "117.1",
                    "the game is waiting for another kind of decision, not a priority action",
                )),
            },
            _ => out.push(explain("117.1", format!("{p} doesn't have priority now"))),
        }
        if self.split_second_on_stack() && !matches!(action, Action::ActivateMana { .. }) {
            out.push(explain(
                "702.61a",
                "a spell with split second is on the stack: only mana abilities can be activated",
            ));
        }
        let sorcery_timing =
            self.turn.active == p && self.turn.step.is_main() && self.stack.is_empty();
        let timing = |out: &mut Vec<Explanation>, cr: &str, what: &str| {
            let why = if self.turn.active != p {
                "it isn't this player's turn"
            } else if !self.turn.step.is_main() {
                "it isn't a main phase"
            } else {
                "the stack isn't empty"
            };
            out.push(explain(
                cr,
                format!("{what} only at sorcery timing, and {why}"),
            ));
        };
        match *action {
            Action::Pass => {}
            Action::PlayLand(id) => {
                let Some(o) = self.obj(id) else {
                    out.push(explain("305.1", "no such card"));
                    return out;
                };
                if !self.obj_def(id).is_some_and(|d| d.is(CardType::Land)) {
                    out.push(explain("305.1", format!("{} isn't a land", name(id))));
                }
                if o.zone != ZoneId::Hand(p) {
                    out.push(explain(
                        "305.1",
                        format!("{} isn't in {p}'s hand", name(id)),
                    ));
                }
                if !sorcery_timing {
                    timing(&mut out, "305.1", "a land can be played");
                }
                if self.player(p).lands_played >= self.land_plays(p) {
                    out.push(explain(
                        "305.2",
                        format!("{p} has already played a land this turn"),
                    ));
                }
            }
            Action::Cast(id) => {
                let Some(o) = self.obj(id) else {
                    out.push(explain("601.3", "no such card"));
                    return out;
                };
                let def_id = o.def;
                let def = self.def(def_id);
                if def.is(CardType::Land) {
                    out.push(explain(
                        "305.1",
                        format!("{} is a land: it's played, not cast", name(id)),
                    ));
                    return out;
                }
                let from_hand = o.zone == ZoneId::Hand(p);
                let from_command = o.zone == ZoneId::Command && self.is_commander(id);
                let permitted = self.cast_permitted(id, p)
                    || self.exile_permission(id).is_some_and(|(who, _)| who == p)
                    || self.linked_cast_cost(id, p).is_some()
                    || self.escape_cost(id, p).is_some()
                    || (o.zone == ZoneId::Graveyard(p)
                        && self.obj_def(id).is_some_and(|d| d.escape_cost().is_some()))
                    || (self.top_card_visible(p) == Some(id)
                        && self.top_play_modes(p, id) != (false, false));
                if !from_hand && !from_command && !permitted {
                    out.push(explain(
                        "601.3",
                        format!(
                            "{} is in {}, and nothing lets {p} cast it from there",
                            name(id),
                            crate::describe::zone(o.zone)
                        ),
                    ));
                }
                if let Some((source, what)) = self.cast_blocker(p, id) {
                    let by = source.map_or_else(String::new, |s| format!("{}: ", name(s)));
                    out.push(explain("101.2", format!("{by}{what}")));
                }
                if !self.cast_any_time(p, def, id) && !sorcery_timing {
                    timing(&mut out, "117.1a", "a noninstant spell can be cast");
                }
                if let Some(spell) = def.spell()
                    && let Effect::Modal { min, .. } = &spell.effect
                    && self.ok_modes(def, None, p, None).len() < *min as usize
                {
                    out.push(explain(
                        "700.2",
                        "not enough of its modes can be chosen (they lack legal targets)",
                    ));
                }
                if let Some(spec) = &def.enchant
                    && !self.slot_ok(spec, p, None, def)
                {
                    out.push(explain(
                        "303.4a",
                        "an Aura needs something to enchant, and nothing can be",
                    ));
                }
                if !self.spell_targets_ok(def, p, Some(id)) {
                    out.push(explain("601.2c", "it has no legal target"));
                }
                let ctx = cast_ctx(def_id, def, None, id, p);
                if out.is_empty() && self.cost_options(def, &ctx, p).is_empty() {
                    out.push(explain("601.2h", format!("{p} can't pay its total cost")));
                }
            }
            Action::Activate { source, ability } => {
                let Some(o) = self.obj(source) else {
                    out.push(explain("602.2", "no such object"));
                    return out;
                };
                if o.controller != p {
                    out.push(explain(
                        "602.2",
                        format!(
                            "only {}'s controller can activate its abilities",
                            name(source)
                        ),
                    ));
                }
                if let Some(by) = self.activation_blocker(p, source) {
                    out.push(explain(
                        "101.2",
                        format!("{}: its abilities can't be activated", name(by)),
                    ));
                }
                let Some(&(r, _)) = self.abilities_of(source).get(usize::from(ability)) else {
                    out.push(explain(
                        "602.2",
                        format!("{} has no ability {}", name(source), ability + 1),
                    ));
                    return out;
                };
                let def = self.def(r.def);
                let Some(x) = activated(def, r.ability) else {
                    out.push(explain("602.2", "that isn't an activated ability"));
                    return out;
                };
                if !ability_works_in(x, o.zone) {
                    out.push(explain(
                        "113.6b",
                        "the ability doesn't work from the zone its source is in",
                    ));
                }
                if matches!(x.timing, Timing::Sorcery | Timing::SpecialActionSorcery)
                    && !sorcery_timing
                {
                    timing(&mut out, "602.5d", "it can be activated");
                }
                if x.power_up && self.activated_ever.contains(&(source, r.ability)) {
                    out.push(explain(
                        "702.193a",
                        "a power-up ability can be activated only once, and already was",
                    ));
                }
                if x.per_turn_limit()
                    .is_some_and(|n| self.times_activated(source, r.ability) >= n)
                {
                    out.push(explain(
                        "602.5b",
                        "it can be activated only so many times each turn, and already was that often",
                    ));
                }
                if is_loyalty(x) {
                    if !sorcery_timing {
                        timing(&mut out, "606.3", "a loyalty ability can be activated");
                    } else if self.activated_this_turn.contains(&(source, LOYALTY_USED)) {
                        out.push(explain(
                            "606.3",
                            "a loyalty ability of this permanent was already activated this turn",
                        ));
                    }
                }
                if taps_source(def, Some(r.ability)) && self.tap_sick(source) {
                    out.push(explain(
                        "302.6",
                        format!(
                            "{} hasn't been under its controller's control since the turn began",
                            name(source)
                        ),
                    ));
                }
                if !x
                    .targets
                    .iter()
                    .all(|t| self.slot_ok(t, p, Some(source), def))
                {
                    out.push(explain("601.2c", "it has no legal target"));
                }
                let ctx = cast_ctx(r.def, def, Some(r.ability), source, p);
                if x.condition
                    .as_ref()
                    .is_some_and(|c| !self.condition(&ctx, c))
                {
                    out.push(explain(
                        "602.5b",
                        "its \"activate only if\" condition isn't met",
                    ));
                }
                let except = taps_source(def, Some(r.ability)).then_some(source);
                if out.is_empty()
                    && !self
                        .spell_shape(def, Some(r.ability), CastCost::Normal, source, p)
                        .is_some_and(|shape| self.shape_payable(p, &ctx, &shape, 0, &[], except))
                {
                    out.push(explain("601.2h", format!("{p} can't pay its cost")));
                }
            }
            Action::ActivateMana { source, ability } => {
                if !self.can_activate_mana(p, source, ability) {
                    out.push(explain("605.3a", format!("{} can't be activated for mana now (its cost can't be paid, or it's restricted)", name(source))));
                }
            }
        }
        out
    }
}

impl Game {
    /// The action `text` names for `p`, so tools can ask [`Game::why_not`]
    /// by label: "Cast <card>", "Play <land>", "Activate <card> ability <n>"
    /// (as option labels read), or a bare card name (cast, or play a land).
    /// The card is looked for in `p`'s hand, the command zone, the
    /// battlefield, `p`'s graveyard and exile, in that order.
    pub fn action_for(&self, p: PlayerId, text: &str) -> Option<crate::decision::Action> {
        use crate::decision::Action;
        let text = text.trim();
        let find = |name: &str| -> Option<ObjectId> {
            let name = name.trim().to_lowercase();
            let pl = self.player(p);
            pl.hand
                .iter()
                .chain(&self.cmd.zone)
                .chain(&self.battlefield)
                .chain(&pl.graveyard)
                .chain(&self.exile)
                .copied()
                .find(|id| {
                    self.object_name(*id)
                        .is_some_and(|n| n.to_lowercase() == name)
                })
        };
        if let Some(rest) = text.strip_prefix("Activate ") {
            let (card, n) = rest.rsplit_once(" ability ")?;
            let n: u8 = n.trim().parse().ok()?;
            return Some(Action::Activate {
                source: find(card)?,
                ability: n.checked_sub(1)?,
            });
        }
        if let Some(card) = text.strip_prefix("Cast ") {
            return Some(Action::Cast(find(card)?));
        }
        if let Some(card) = text.strip_prefix("Play ") {
            return Some(Action::PlayLand(find(card)?));
        }
        let id = find(text)?;
        Some(if self.obj_def(id).is_some_and(|d| d.is(CardType::Land)) {
            Action::PlayLand(id)
        } else {
            Action::Cast(id)
        })
    }
}
