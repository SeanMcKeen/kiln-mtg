//! What the engine can execute (M3 plan, B-D2).
//!
//! [`check`] walks a definition's IR and rejects anything the engine can't
//! run yet, with a reason that names the missing feature and the milestone
//! that adds it. Each M3 phase widens it as features land; a card is never
//! partially supported.

use kiln_cards::ir::{
    Ability, ChoiceSpec, Condition, CostPart, DiscardSpec, Effect, ManaSpec, ObjectRef, ObjectSet,
    PlayerRef, Quantity, QuantityExpr, Recipient, RuleMod, SpellAbility, StaticAbility,
    StaticEffect, Timing,
};
use kiln_types::CardType;

use crate::card::{CardDef, Keywords, is_mana_ability};
use crate::effects::simple_mana;

/// Keywords whose rules the engine implements.
pub(crate) const IMPLEMENTED_KEYWORDS: [Keywords; 34] = [
    Keywords::INFECT,
    Keywords::WITHER,
    Keywords::FLASH,
    Keywords::HEXPROOF,
    Keywords::SHROUD,
    Keywords::INDESTRUCTIBLE,
    Keywords::DEATHTOUCH,
    Keywords::DEFENDER,
    Keywords::DOUBLE_STRIKE,
    Keywords::FIRST_STRIKE,
    Keywords::FLYING,
    Keywords::HASTE,
    Keywords::LIFELINK,
    Keywords::REACH,
    Keywords::TRAMPLE,
    Keywords::VIGILANCE,
    Keywords::MENACE,
    Keywords::CANT_BE_BLOCKED,
    Keywords::FEAR,
    Keywords::INTIMIDATE,
    Keywords::SHADOW,
    Keywords::HORSEMANSHIP,
    Keywords::SKULK,
    Keywords::CANT_BLOCK,
    Keywords::CANT_ATTACK,
    Keywords::CAN_BLOCK_ONLY_FLYING,
    Keywords::CAN_BLOCK_ADDITIONAL,
    Keywords::CAN_BLOCK_ANY_NUMBER,
    Keywords::ATTACKS_EACH_COMBAT,
    Keywords::LANDWALK[0],
    Keywords::LANDWALK[1],
    Keywords::LANDWALK[2],
    Keywords::LANDWALK[3],
    Keywords::LANDWALK[4],
];

type Check = Result<(), String>;

/// `a` as JSON without its delayed triggers' effects.
fn outside_delayed_json(a: &Ability) -> Option<String> {
    fn strip(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                m.remove("delayed");
                m.values_mut().for_each(strip);
            }
            serde_json::Value::Array(xs) => xs.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(a).ok()?;
    strip(&mut v);
    serde_json::to_string(&v).ok()
}

/// `Ok` if the engine can execute every ability of `def`.
pub(crate) fn check(def: &CardDef) -> Check {
    permanent_kind(def)?;
    let instant_or_sorcery = def.is(CardType::Instant) || def.is(CardType::Sorcery);
    if instant_or_sorcery
        && def
            .abilities
            .contains(&Ability::Keyword(kiln_cards::ir::Keyword::Ascend))
    {
        return Err("ascend on an instant or sorcery (CR 702.131a)".into());
    }
    if instant_or_sorcery
        && def
            .abilities
            .contains(&Ability::Keyword(kiln_cards::ir::Keyword::StartYourEngines))
    {
        return Err("start your engines! on an instant or sorcery (CR 702.179a)".into());
    }
    let mut spells = 0;
    for a in &def.abilities {
        // "That card" / "that player" mean something only in a triggered
        // ability, or (the affected object or player) in a replacement.
        // A delayed trigger's effect has a trigger event of its own
        // (CR 603.7; Bonus Round's "that player copies it").
        if !matches!(a, Ability::Triggered(_) | Ability::Replacement(_))
            && outside_delayed_json(a).is_some_and(|j| {
                j.contains("\"triggering\"")
                    || j.contains("\"triggering_amount\"")
                    || j.contains("\"type_produced_by_trigger\"")
            })
        {
            return Err("a reference to a trigger event outside a triggered ability".into());
        }
        match a {
            // CR 702.124a: partner only modifies deck construction; it does nothing in play.
            Ability::Keyword(kiln_cards::ir::Keyword::Partner) => {}
            // CR 702.24a: `CardDef::new` adds it as a triggered ability (checked below).
            Ability::Keyword(kiln_cards::ir::Keyword::CumulativeUpkeep(_)) => {}
            // CR 702.21a: added as a triggered ability (checked below).
            Ability::Keyword(kiln_cards::ir::Keyword::Ward(_)) => {}
            // CR 702.40a: added as a triggered ability; 702.61: checked while offering actions.
            Ability::Keyword(
                kiln_cards::ir::Keyword::Storm | kiln_cards::ir::Keyword::SplitSecond,
            ) => {}
            // CR 702.33: an optional additional cost.
            Ability::Keyword(
                kiln_cards::ir::Keyword::Kicker(c) | kiln_cards::ir::Keyword::Buyback(c),
            ) => cast_cost(c)?,
            // CR 702.30a: an "unless you pay" cost at upkeep; CR 702.175a: an
            // optional additional cost.
            Ability::Keyword(
                kiln_cards::ir::Keyword::Echo(c)
                | kiln_cards::ir::Keyword::Offspring(c)
                | kiln_cards::ir::Keyword::Squad(c)
                | kiln_cards::ir::Keyword::Multikicker(c)
                | kiln_cards::ir::Keyword::Replicate(c),
            ) => cast_cost(c)?,
            // CR 702.120a: added to the cost for each extra mode (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Escalate(c)) => cast_cost(c)?,
            // CR 601.3b, 601.2f: a timing permission with a surcharge (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::FlashSurcharge(c)) => cast_cost(c)?,
            // CR 702.42a: all modes for an additional cost (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Entwine(c)) => cast_cost(c)?,
            // CR 702.190a; a permanent spell would enter attacking (702.190b).
            Ability::Keyword(kiln_cards::ir::Keyword::Sneak(c)) => {
                if def.is_permanent_card() {
                    return Err("sneak on a permanent spell (it enters attacking)".into());
                }
                cast_cost(c)?;
            }
            // CR 702.153a: an optional additional cost and a copy trigger.
            Ability::Keyword(kiln_cards::ir::Keyword::Casualty(n)) => {
                cast_cost(&crate::cast::casualty_cost(*n))?;
            }
            // CR 702.125a: a cost reduction (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Undaunted) => {}
            Ability::Keyword(kiln_cards::ir::Keyword::Conspire) => {
                cast_cost(&crate::cast::conspire_cost())?;
            }
            // CR 702.166a, 702.174a: optional choices as it's cast (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Bargain | kiln_cards::ir::Keyword::Gift) => {}
            // CR 702.11d: checked while choosing targets.
            Ability::Keyword(kiln_cards::ir::Keyword::HexproofFrom(_)) => {}
            // CR 702.109: an alternative cost for a permanent card.
            Ability::Keyword(kiln_cards::ir::Keyword::Dash(c)) => cast_cost(c)?,
            // CR 702.162a: cast converted; offered only with a back face (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::MoreThanMeetsTheEye(c)) => cast_cost(c)?,
            // CR 702.146a: cast transformed from the graveyard; offered only
            // with a back face (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Disturb(c)) => cast_cost(c)?,
            // CR 702.185a: an alternative cost from the hand.
            Ability::Keyword(kiln_cards::ir::Keyword::Warp(c)) => cast_cost(c)?,
            Ability::Keyword(kiln_cards::ir::Keyword::Blitz(c)) => cast_cost(c)?,
            // CR 702.119a: an alternative cost, sacrificing a creature (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Emerge(c)) => cast_cost(c)?,
            // CR 702.137a: an alternative cost from the hand (cast.rs).
            Ability::Keyword(kiln_cards::ir::Keyword::Spectacle(c)) => cast_cost(c)?,
            Ability::Keyword(
                kiln_cards::ir::Keyword::Flashback(c) | kiln_cards::ir::Keyword::Harmonize(c),
            ) => cast_cost(c)?,
            // CR 702.51a: creatures join the spell's mana sources.
            Ability::Keyword(
                kiln_cards::ir::Keyword::Convoke
                | kiln_cards::ir::Keyword::Improvise
                | kiln_cards::ir::Keyword::Devoid,
            ) => {}
            // Works in exile or the graveyard (CR 113.6f); checked while
            // offering casts.
            Ability::Static(StaticAbility {
                effect:
                    StaticEffect::Rule(
                        RuleMod::MayCastFromExile
                        | RuleMod::MayCastFromGraveyard
                        | RuleMod::MayCastFromGraveyardOrExile,
                    ),
                condition: None,
            }) => {}
            // CR 702.5, 702.6: attachment (equip is added as an activated ability).
            Ability::Keyword(
                kiln_cards::ir::Keyword::Enchant(_)
                | kiln_cards::ir::Keyword::Equip(_)
                | kiln_cards::ir::Keyword::EquipOncePerTurn(_)
                | kiln_cards::ir::Keyword::EquipWorthy(_)
                | kiln_cards::ir::Keyword::EquipLegendary(_)
                | kiln_cards::ir::Keyword::Reconfigure(_)
                | kiln_cards::ir::Keyword::Splice { .. }
                | kiln_cards::ir::Keyword::Cipher
                | kiln_cards::ir::Keyword::Soulbond
                | kiln_cards::ir::Keyword::Prowess
                | kiln_cards::ir::Keyword::Exalted
                | kiln_cards::ir::Keyword::BattleCry
                | kiln_cards::ir::Keyword::Riot
                | kiln_cards::ir::Keyword::Unleash
                | kiln_cards::ir::Keyword::Bloodthirst(_)
                | kiln_cards::ir::Keyword::Annihilator(_)
                | kiln_cards::ir::Keyword::Extort
                | kiln_cards::ir::Keyword::Deckbuilding(_)
                | kiln_cards::ir::Keyword::Phasing
                | kiln_cards::ir::Keyword::EntersPrepared
                | kiln_cards::ir::Keyword::Morph(_)
                | kiln_cards::ir::Keyword::Megamorph(_)
                | kiln_cards::ir::Keyword::Disguise(_)
                | kiln_cards::ir::Keyword::JumpStart
                | kiln_cards::ir::Keyword::Surge(_)
                | kiln_cards::ir::Keyword::Scavenge(_)
                | kiln_cards::ir::Keyword::PartnerWith(_)
                | kiln_cards::ir::Keyword::Changeling
                | kiln_cards::ir::Keyword::Undying
                | kiln_cards::ir::Keyword::Cascade
                | kiln_cards::ir::Keyword::Typecycling { .. }
                | kiln_cards::ir::Keyword::Bushido(_)
                | kiln_cards::ir::Keyword::Frenzy(_)
                | kiln_cards::ir::Keyword::Dethrone
                | kiln_cards::ir::Keyword::Increment
                | kiln_cards::ir::Keyword::Provoke
                | kiln_cards::ir::Keyword::Graft(_)
                | kiln_cards::ir::Keyword::Dredge(_)
                | kiln_cards::ir::Keyword::Rampage(_)
                | kiln_cards::ir::Keyword::Backup(_)
                | kiln_cards::ir::Keyword::ForMirrodin
                | kiln_cards::ir::Keyword::Reinforce { .. }
                | kiln_cards::ir::Keyword::Myriad
                | kiln_cards::ir::Keyword::Fuse
                | kiln_cards::ir::Keyword::Aftermath
                | kiln_cards::ir::Keyword::Ingest
                | kiln_cards::ir::Keyword::Sunburst
                | kiln_cards::ir::Keyword::Unearth(_)
                | kiln_cards::ir::Keyword::Afterlife(_)
                | kiln_cards::ir::Keyword::Encore(_)
                | kiln_cards::ir::Keyword::Embalm(_)
                | kiln_cards::ir::Keyword::Transfigure(_)
                | kiln_cards::ir::Keyword::Eternalize(_)
                | kiln_cards::ir::Keyword::Mobilize(_)
                | kiln_cards::ir::Keyword::Evolve
                | kiln_cards::ir::Keyword::Daybound
                | kiln_cards::ir::Keyword::Fading(_)
                | kiln_cards::ir::Keyword::Afflict(_)
                | kiln_cards::ir::Keyword::Training
                | kiln_cards::ir::Keyword::Exploit
                | kiln_cards::ir::Keyword::Melee
                | kiln_cards::ir::Keyword::Enlist
                | kiln_cards::ir::Keyword::Renown(_)
                | kiln_cards::ir::Keyword::Nightbound
                | kiln_cards::ir::Keyword::Mentor
                | kiln_cards::ir::Keyword::Fabricate(_)
                | kiln_cards::ir::Keyword::LivingWeapon
                | kiln_cards::ir::Keyword::JobSelect
                | kiln_cards::ir::Keyword::Rebound
                | kiln_cards::ir::Keyword::MayCastAsThoughFlash
                | kiln_cards::ir::Keyword::Delve
                | kiln_cards::ir::Keyword::Soulshift(_)
                | kiln_cards::ir::Keyword::Suspend { .. }
                | kiln_cards::ir::Keyword::Madness(_)
                | kiln_cards::ir::Keyword::Modular(_)
                | kiln_cards::ir::Keyword::Retrace
                | kiln_cards::ir::Keyword::Foretell(_)
                | kiln_cards::ir::Keyword::Plot(_)
                | kiln_cards::ir::Keyword::Ninjutsu(_)
                | kiln_cards::ir::Keyword::Outlast(_)
                | kiln_cards::ir::Keyword::Flanking
                | kiln_cards::ir::Keyword::Toxic(_)
                // CR 702.131b on permanents; spells (CR 702.131a) are rejected below.
                | kiln_cards::ir::Keyword::Ascend
                // CR 702.179a on permanents; rejected on spells below.
                | kiln_cards::ir::Keyword::StartYourEngines
                // CR 702.161a: a static ability added in CardDef::new.
                | kiln_cards::ir::Keyword::LivingMetal
                | kiln_cards::ir::Keyword::Persist
                | kiln_cards::ir::Keyword::Vanishing(_)
                | kiln_cards::ir::Keyword::Cycling(_)
                // CR 702.53a: an activated ability added in CardDef::new.
                | kiln_cards::ir::Keyword::Transmute(_)
                // CR 702.138a: an alternative cost from the graveyard (cast.rs).
                | kiln_cards::ir::Keyword::Escape(_),
            ) => {}
            // CR 702.16: targeting, blocking and damage (Auras and Equipment in M5).
            Ability::Keyword(kiln_cards::ir::Keyword::Protection(_)) => {}
            Ability::Keyword(k) => match Keywords::of_ir(k) {
                Some(bit) if IMPLEMENTED_KEYWORDS.contains(&bit) => {}
                _ => return Err(keyword_gap(k)),
            },
            Ability::Spell(s) => {
                spells += 1;
                spell(s)?;
            }
            Ability::Activated(x) if is_mana_ability(x) => {
                // CR 605: mana abilities resolve immediately and can't be restricted
                // to sorcery timing in the IR's sense; their output was checked
                // when the definition was built.
                // "Activate only as an instant" is met by offering it only
                // with priority (never mid-payment; LED).
                // "Activate only once each turn" is checked as it's offered.
                if x.timing != Timing::Any && x.timing != Timing::Instant {
                    return Err("mana abilities with timing restrictions".into());
                }
                activated_extras(x)?;
                cast_cost(&x.cost)?;
                effect(&x.effect)?;
            }
            Ability::Activated(x) => {
                activated_extras(x)?;
                if x.targets.iter().any(|t| t.up_to == Some(0)) {
                    return Err("a target slot that allows zero targets".into());
                }
                cast_cost(&x.cost)?;
                effect(&x.effect)?;
            }
            Ability::Triggered(t) => {
                trigger(&t.trigger)?;
                if let Some(c) = &t.condition {
                    condition(c)?;
                }
                if let Effect::Modal {
                    min, max, modes, ..
                } = &t.effect
                    && (min > max || *max as usize > modes.len())
                {
                    return Err("modal triggered ability with impossible mode counts".into());
                }
                if t.targets.iter().any(|s| s.up_to == Some(0)) {
                    return Err("a target slot that allows zero targets".into());
                }
                // "with mana value X or less" in a trigger: only "when ~
                // enters" has an X, the one it was cast with (CR 107.3m).
                if !matches!(&t.trigger, kiln_cards::ir::Trigger::Enters(f) if f.this)
                    && t.targets.iter().any(|s| {
                        matches!(&s.what, kiln_cards::ir::TargetKind::Object(f)
                            if f.max_power_x || f.max_mana_value_x)
                    })
                {
                    return Err("an X target bound outside an X cost".into());
                }
                effect(&t.effect)?;
            }
            Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::CantBeCountered),
                condition: None,
            }) => {}
            Ability::Static(s) => rule_static(s)?,
            Ability::Replacement(r) => replacement(r)?,
            Ability::OpeningHand(o) => effect(&o.effect)?,
            // Played lands ask it too (`Task::EnteringLand`).
            Ability::AsEnters { choose, .. } => match choose {
                kiln_cards::ir::ChoiceSpec::Color
                | kiln_cards::ir::ChoiceSpec::ColorOrColorless
                | kiln_cards::ir::ChoiceSpec::ColorOtherThan(_)
                | kiln_cards::ir::ChoiceSpec::Number { .. }
                | kiln_cards::ir::ChoiceSpec::CreatureType
                | kiln_cards::ir::ChoiceSpec::BasicLandType
                | kiln_cards::ir::ChoiceSpec::CardName
                | kiln_cards::ir::ChoiceSpec::NonlandCardName => {}
                kiln_cards::ir::ChoiceSpec::Named(v) if v.is_empty() => {
                    return Err("choosing among no options as a permanent enters".into());
                }
                kiln_cards::ir::ChoiceSpec::Named(_) => {}
                kiln_cards::ir::ChoiceSpec::Opponent => {
                    return Err("choosing a player as a permanent enters".into());
                }
                kiln_cards::ir::ChoiceSpec::LifeAmount => {
                    return Err("paying life as a permanent enters".into());
                }
                kiln_cards::ir::ChoiceSpec::PlayerMostLife => {
                    return Err("choosing a player as a permanent enters".into());
                }
            },
            // Whole-ability escapes need a hook per ability kind; none is needed yet.
            Ability::Escape(e) => {
                return Err(format!(
                    "ability-level escape {:?} (no ability escapes yet)",
                    e.function
                ));
            }
        }
    }
    // A permanent card's "spell" ability only carries how it's cast
    // (alternative and additional costs, e.g. evoke): it has no effect
    // (CR 608.3).
    let casting_only = def.abilities.iter().all(|a| match a {
        Ability::Spell(s) => {
            s.effect == kiln_cards::ir::Effect::Seq(Vec::new()) && s.targets.is_empty()
        }
        _ => true,
    });
    // CR 702.47a: spliced effects with targets need their targets chosen
    // as the spell is cast, which isn't done yet.
    let splices = def
        .abilities
        .iter()
        .any(|a| matches!(a, Ability::Keyword(kiln_cards::ir::Keyword::Splice { .. })));
    if splices && def.spell().is_some_and(|s| !s.targets.is_empty()) {
        return Err("splicing a spell with targets".into());
    }
    match (instant_or_sorcery, spells) {
        (true, 1) | (false, 0) => Ok(()),
        (false, 1) if casting_only => Ok(()),
        (true, _) => Err("an instant or sorcery needs exactly one spell ability".into()),
        (false, _) => Err("only instants and sorceries have spell abilities".into()),
    }
}

/// Why a keyword isn't supported, without the IR's internals.
fn keyword_gap(k: &kiln_cards::ir::Keyword) -> String {
    format!("keyword {k:?} isn't implemented yet")
}

fn spell(s: &SpellAbility) -> Check {
    for alt in &s.alternative_costs {
        cast_cost(&alt.cost)?;
        if let Some(c) = &alt.condition {
            condition(c)?;
        }
    }
    cast_cost(&s.additional_costs)?;
    cast_cost(&s.per_extra_target)?;
    if let Some(q) = &s.cost_reduction {
        quantity(q)?;
    }
    if s.targets.len() > 32 {
        return Err("more than 32 target slots".into());
    }
    if let Effect::Modal {
        min, max, modes, ..
    } = &s.effect
        && (min > max || *max as usize > modes.len())
    {
        return Err("modal spell with impossible mode counts".into());
    }
    for (i, t) in s.targets.iter().enumerate() {
        if t.up_to == Some(0) {
            return Err(format!("target slot {i} allows zero targets"));
        }
    }
    effect(&s.effect)
}

/// Casting costs: mana may use any symbol the cast procedure pays (CR 601.2b, 601.2f).
fn cast_cost(parts: &[CostPart]) -> Check {
    for p in parts {
        if let CostPart::Mana(s) = p {
            let ok = s
                .parse::<kiln_types::ManaCost>()
                .is_ok_and(|c| c.symbols().iter().all(crate::card::payable_symbol));
            if !ok {
                return Err(format!("mana cost {s} with snow or non-tournament symbols"));
            }
        } else {
            cost(std::slice::from_ref(p))?;
        }
    }
    Ok(())
}

fn effect(e: &Effect) -> Check {
    match e {
        Effect::Seq(v) => v.iter().try_for_each(effect),
        Effect::Modal { modes, .. } => modes.iter().try_for_each(effect),
        Effect::May(x) => effect(x),
        Effect::IfDoes {
            who,
            action,
            then,
            otherwise,
        } => {
            player(who)?;
            effect(action)?;
            effect(then)?;
            otherwise.as_deref().map_or(Ok(()), effect)
        }
        Effect::If {
            condition: c,
            then,
            otherwise,
        } => {
            condition(c)?;
            effect(then)?;
            otherwise.as_deref().map_or(Ok(()), effect)
        }
        Effect::Unless {
            payer,
            cost: c,
            effect: x,
        } => {
            player(payer)?;
            cost(c)?;
            effect(x)
        }
        Effect::ForEachPlayer { effect: x, .. } => effect(x),
        Effect::LookAtCards(what) => set(what),
        Effect::ExileSameName(_) | Effect::OwnersGainControl(_) => Ok(()),
        Effect::NextSpellBoon { .. } => Ok(()),
        Effect::CreateRole { .. } | Effect::MayPlayUntilYourUpkeep(_) => Ok(()),
        Effect::CreateTokenChoice(tokens) => {
            if tokens
                .iter()
                .all(|t| matches!(t, kiln_cards::ir::TokenSpec::Predefined(_)))
            {
                Ok(())
            } else {
                Err("a choice among non-predefined tokens".into())
            }
        }
        Effect::CostLessThisTurn { amount, .. } => quantity(amount),
        Effect::CantBeBlockedByPlayerThisTurn { what, player: who } => {
            set(what)?;
            player(who)
        }
        Effect::CantBlockThisTurn { blockers, attacker }
        | Effect::BlocksThisTurnIfAble { blockers, attacker }
        | Effect::BlocksThisCombatIfAble { blockers, attacker } => {
            set(blockers)?;
            set(&ObjectSet::One(attacker.clone()))
        }
        Effect::ForEachObject { what, effect: x } => {
            set(what)?;
            effect(x)
        }
        Effect::BecomeMonarch(who) | Effect::IncreaseSpeed(who) => player(who),
        Effect::RingTemptsYou => Ok(()),
        Effect::Goad(what) => set(what),
        Effect::Pay { who, cost: c } => {
            player(who)?;
            cost(c)
        }
        Effect::DealDamage { to, amount } => {
            match to {
                Recipient::Target(_) => {}
                Recipient::Player(p) => player(p)?,
                Recipient::Object(o) => object(o)?,
                Recipient::Each(f) => set(&ObjectSet::All(f.clone()))?,
                Recipient::Set(s) => set(s)?,
            }
            quantity(amount)
        }
        Effect::Regenerate(s) => set(s),
        Effect::Destroy(s) | Effect::DestroyNoRegen(s) => {
            if matches!(s, ObjectSet::ChosenFrom { .. }) {
                return Err("destroying chosen objects".into());
            }
            set(s)
        }
        Effect::Exile { what, .. } => set(what),
        Effect::Move { what, .. }
        | Effect::MoveWithCounters {
            what,
            to: kiln_cards::ir::Destination::Battlefield,
            ..
        }
        | Effect::Pump { what, .. }
        | Effect::Tap(what)
        | Effect::Untap(what)
        | Effect::TapOrUntap(what) => set(what),
        Effect::RevealUntil { who, .. }
        | Effect::Shuffle(who)
        | Effect::ShuffleBelowTop { who, .. } => player(who),
        Effect::Reveal(what) => set(what),
        Effect::Sacrifice { who, what } => {
            player(who)?;
            set(what)
        }
        // A targeted spell, or "that spell or ability" (ward, CR 702.21a).
        Effect::Counter(ObjectSet::One(ObjectRef::Target(_) | ObjectRef::Triggering))
        | Effect::CounterAndExile(ObjectSet::One(ObjectRef::Target(_)))
        | Effect::CounterToTopOfLibrary(ObjectSet::One(ObjectRef::Target(_))) => Ok(()),
        Effect::CounterAndExile(_) | Effect::CounterToTopOfLibrary(_) => {
            Err("countering anything but a targeted spell".into())
        }
        Effect::MoveWithCounters { .. } => {
            Err("moving with counters anywhere but onto the battlefield".into())
        }
        Effect::CounterAndSuspend {
            what: ObjectSet::One(ObjectRef::Target(_)),
            ..
        } => Ok(()),
        Effect::CounterAndSuspend { .. } => Err("countering anything but a targeted spell".into()),
        Effect::LookAtHand(p) | Effect::DoubleLifeTotal(p) => player(p),
        Effect::Counter(_) => Err("countering anything but a targeted or triggering spell".into()),
        Effect::Draw { who, amount }
        | Effect::GainLife { who, amount }
        | Effect::LoseLife { who, amount }
        | Effect::Scry { who, amount }
        | Effect::Surveil { who, amount } => {
            player(who)?;
            quantity(amount)
        }
        Effect::Discard { who, what } => {
            player(who)?;
            discard(what)
        }
        Effect::AddMana {
            mana,
            spend_only_on,
            uncounterable,
            to,
            ..
        } => {
            if let Some(p) = to {
                player(p)?;
            }
            if *uncounterable && spend_only_on.is_none() {
                return Err("an uncounterable rider without a spending restriction".into());
            }
            match mana {
                // Only meaningful in a triggered ability (checked in `check`).
                ManaSpec::TypeProducedByTrigger => Ok(()),
                ManaSpec::Colorless(q) | ManaSpec::AnyOneColor(q) | ManaSpec::AnyColor(q) => {
                    quantity(q)
                }
                ManaSpec::ColorOf(r) => object(r),
                ManaSpec::Times { mana, times } => {
                    crate::card::mana_output(&ManaSpec::Fixed(mana.clone()))?;
                    quantity(times)
                }
                ManaSpec::OneOfTimes { times, .. } | ManaSpec::SameOfTimes { times, .. } => {
                    crate::card::mana_output(mana)?;
                    quantity(times)
                }
                _ => crate::card::mana_output(mana).map(|_| ()),
            }
        }
        Effect::Search { who, count, .. } => {
            player(who)?;
            quantity(count)
        }
        Effect::LookAtTop { who, count, .. }
        | Effect::LookAtTopEach { who, count, .. }
        | Effect::MoveCards { who, count, .. } => {
            player(who)?;
            quantity(count)
        }
        Effect::Choose { what, .. } => match what {
            ChoiceSpec::Number { min, max } if max < min || max - min > 1000 => {
                Err("a number choice with more than 1,000 options".into())
            }
            ChoiceSpec::CreatureType => Ok(()),
            ChoiceSpec::BasicLandType => Err("choosing a basic land type while resolving".into()),
            _ => Ok(()),
        },
        Effect::WinGame(who) => player(who),
        Effect::CopyCard { what, .. } => set(what),
        // Only as the instead-effect of "if this would enter" (checked there).
        Effect::EnterAsCopy {
            max_mana_value: Some(q),
            ..
        } if quantity(q).is_err() => quantity(q),
        Effect::EnterAsCopy { except, .. } | Effect::CreateTokenCopy { except, .. } => {
            for w in &except.types {
                if !CardType::ALL
                    .iter()
                    .any(|t| t.word().eq_ignore_ascii_case(w))
                {
                    return Err(format!("unknown card type {w}"));
                }
            }
            if let Effect::CreateTokenCopy { of, count, .. } = e {
                set(of)?;
                if let Some(q) = count {
                    quantity(q)?;
                }
            }
            Ok(())
        }
        Effect::CopyTarget { what, .. } => match what {
            ObjectRef::Target(_) => Ok(()),
            _ => Err("a copy of a spell or ability that isn't a target".into()),
        },
        Effect::CopySpell {
            what,
            count,
            controller,
            ..
        } => {
            if let Some(q) = count {
                quantity(q)?;
            }
            if let Some(p) = controller {
                player(p)?;
            }
            set(what)
        }
        Effect::ChangeTargets(r) | Effect::ChangeTarget(r) => object(r),
        Effect::EndTheTurn | Effect::CopyTriggeringAbility { .. } => Ok(()),
        Effect::Flicker(what) | Effect::FlickerYours(what) | Effect::FlickerTapped(what) => {
            set(what)
        }
        Effect::AdditionalCombatPhase | Effect::AdditionalCombatAndMainAfterMain => Ok(()),
        Effect::ControlNextTurn(who) | Effect::ControlNextTurnThenExtraTurn(who) => player(who),
        Effect::Vote { choices, .. } => {
            if choices.is_empty() || choices.len() > 8 {
                return Err("a vote with no choices or more than 8".into());
            }
            choices.iter().try_for_each(|c| effect(&c.per_vote))
        }
        Effect::BecomeChosenCreatureType { what, .. } | Effect::RemoveFromCombat(what) => set(what),
        Effect::Become {
            what,
            base_pt,
            add_subtypes,
            add_types,
            remove_types,
            colors,
            all_creature_types,
            ..
        } => {
            if base_pt.is_none()
                && colors.is_none()
                && !all_creature_types
                && add_subtypes.is_empty()
                && add_types.is_empty()
                && remove_types.is_empty()
            {
                return Err("a \"becomes\" effect that changes nothing".into());
            }
            if add_types.iter().chain(remove_types).any(|w| {
                !kiln_types::CardType::ALL
                    .iter()
                    .any(|ct| ct.word().eq_ignore_ascii_case(w))
            }) {
                return Err("a \"becomes\" effect with an unknown card type".into());
            }
            set(what)
        }
        // Only triggered abilities of emblems function yet (CR 114.4); the
        // emblem's definition checks the ability itself.
        Effect::Transform(s)
        | Effect::Convert(s)
        | Effect::CantBeSacrificedThisTurn(s)
        | Effect::ExileUntilSourceLeaves(s) => set(s),
        Effect::SourceCantActivateThisTurn(_) | Effect::ChooseRandomOpponent { .. } => Ok(()),
        Effect::NextSpellUncounterable(who) => player(who),
        Effect::Mill { who, count, .. } => {
            player(who)?;
            quantity(count)
        }
        Effect::MayCastOneThisTurn(what) => set(what),
        Effect::MoveAnyNumber { who, zone, .. } => {
            if !matches!(
                zone,
                kiln_cards::ir::ZoneName::Graveyard | kiln_cards::ir::ZoneName::Hand
            ) {
                return Err("\"any number of\" cards from this zone".into());
            }
            player(who)
        }
        Effect::ReturnWithTotalManaValue { .. } => Ok(()),
        Effect::DealDividedDamage { amount, .. } => quantity(amount),
        Effect::DamagePlayerOrPlaneswalker { who, amount } => {
            player(who)?;
            quantity(amount)
        }
        Effect::ExchangeTextBoxes { a, b, .. } => {
            object(a)?;
            object(b)
        }
        Effect::ReturnWithCounter { what, .. } | Effect::BottomRandom(what) => set(what),
        Effect::CascadeExile { max, .. } => max.as_ref().map_or(Ok(()), quantity),
        Effect::Reflexive(a) => match &**a {
            kiln_cards::ir::Ability::Triggered(_) => Ok(()),
            _ => Err("a reflexive ability that isn't triggered".into()),
        },
        Effect::ChangeATargetTo { what, to } => {
            object(what)?;
            object(to)
        }
        Effect::ChangeTargetTo { what, to } => {
            object(what)?;
            object(to)
        }
        Effect::ExchangeSpellControl { spell, permanent } => {
            object(spell)?;
            object(permanent)
        }
        Effect::GainEnergy { who, amount } => {
            player(who)?;
            quantity(amount)
        }
        Effect::PutZoneOnBottom { who, zone } => {
            if !matches!(
                zone,
                kiln_cards::ir::ZoneName::Graveyard | kiln_cards::ir::ZoneName::Hand
            ) {
                return Err("putting cards on the bottom from that zone".into());
            }
            player(who)
        }
        Effect::CreateEmblem(a) => match &**a {
            kiln_cards::ir::Ability::Triggered(_) => Ok(()),
            // CR 114.4: rule statics function from the command zone.
            kiln_cards::ir::Ability::Static(s)
                if s.condition.is_none() && crate::layers::is_rule_static(&s.effect) =>
            {
                Ok(())
            }
            _ => Err("emblems with abilities other than triggered ones or rule statics".into()),
        },
        Effect::MayCastThisTurn(what)
        | Effect::MayPlay { what, .. }
        | Effect::GainFlashback(what) => set(what),
        Effect::BecomeCopy {
            what, of, except, ..
        } => {
            for w in &except.types {
                if !CardType::ALL
                    .iter()
                    .any(|t| t.word().eq_ignore_ascii_case(w))
                {
                    return Err(format!("unknown card type {w}"));
                }
            }
            set(what)?;
            set(of)
        }
        Effect::Repeat(x) | Effect::AnyNumberOfTimes(x) => effect(x),
        Effect::GainControl { what, .. } => set(what),
        Effect::ExchangeControl { a, b, otherwise } => {
            object(a)?;
            object(b)?;
            otherwise.as_deref().map_or(Ok(()), effect)
        }
        Effect::Attach { what, to, .. } => {
            if let Some(w) = what {
                object(w)?;
            }
            object(to)
        }
        Effect::PhaseOut { what } => set(what),
        Effect::TurnFaceUp { .. } | Effect::NoteManaSpent(_) => Ok(()),
        Effect::GainActivatedAbilitiesOf { what, from } => {
            set(what)?;
            object(from)
        }
        Effect::BecomePrepared(what) => set(what),
        Effect::GainKeywordForever { what, keyword } => {
            let flag = Keywords::of_ir(keyword).is_some_and(|b| IMPLEMENTED_KEYWORDS.contains(&b));
            if !flag && !crate::card::keyword_via_grant(keyword) {
                return Err(format!("granting {}", keyword_gap(keyword)));
            }
            set(what)
        }
        Effect::WhileSourceTapped { effect: x, .. } => effect(x),
        Effect::WithX { x, effect: e } => {
            quantity(x)?;
            effect(e)
        }
        Effect::LookAtRandomCard(who) => player(who),
        Effect::Explore(what) | Effect::DoesntUntapNext(what) | Effect::SwitchPt(what) => set(what),
        Effect::ProtectionFromChosenColor { what, .. } => set(what),
        Effect::PreventDamage { amount, .. } => amount.as_ref().map_or(Ok(()), quantity),
        Effect::PreventAllCombatDamage
        | Effect::PreventAllCombatDamageToPlayers
        | Effect::SuspendThis(_)
        | Effect::CastForMadness
        | Effect::ForetellThis
        | Effect::PlotThis
        | Effect::Ninjutsu => Ok(()),
        Effect::ExilePlotted(what) => set(what),
        Effect::Monstrosity(q) => quantity(q),
        Effect::Designate(_) | Effect::Exploited => Ok(()),
        Effect::ExileIfDiesThisTurn(what)
        | Effect::AttackThisTurnIfAble(what)
        | Effect::AttackThisCombatIfAble(what) => set(what),
        Effect::SacrificeAnyNumber(_) => Ok(()),
        Effect::MustAttack { what, player: p } => {
            set(what)?;
            player(p)
        }
        Effect::Fight { a, b, .. } => {
            set(a)?;
            set(b)
        }
        Effect::DealDamageFrom { from, to, amount } => {
            object(from)?;
            if !matches!(to, Recipient::Target(_) | Recipient::Player(_)) {
                return Err("damage from another object to a non-target".into());
            }
            quantity(amount)
        }
        Effect::PlayerRule { who, .. } => player(who),
        Effect::GetPoison { who, count } => {
            player(who)?;
            quantity(count)
        }
        Effect::PutAttached { what, to } => {
            set(what)?;
            object(to)
        }
        Effect::ReturnAttached
        | Effect::ReturnAttachedTapped
        | Effect::Unattach
        | Effect::MarkDoneThisTurn
        | Effect::HasteIfSpentOnCreature { .. }
        | Effect::KeepUnspentMana(_)
        | Effect::Proliferate
        | Effect::Learn
        | Effect::Adapt(_)
        | Effect::Unearthed
        | Effect::SetClassLevel(_) => Ok(()),
        Effect::FlipCoin { won, lost } => {
            effect(won)?;
            effect(lost)
        }
        Effect::ReturnTransformed(s) => set(s),
        Effect::CostLessUntilYourNextTurn { .. } | Effect::CostMoreUntilYourNextTurn { .. } => {
            Ok(())
        }
        Effect::Detain(what) => set(what),
        Effect::RememberCardTypes { of, .. } => object(of),
        Effect::ChoosePermanents { who, .. } | Effect::KeepOneOfEach { who, .. } => player(who),
        Effect::ChooseRemembered { .. } => Ok(()),
        Effect::ChooseOneOf { what, .. } | Effect::CastAnyNumberFree(what) => set(what),
        Effect::ReturnTopOfGraveyard { .. }
        | Effect::CastAndExile { .. }
        | Effect::RandomNumber { .. }
        | Effect::ExileUntil { .. } => Ok(()),
        Effect::RollDice { count, sides, .. } => {
            if *sides == 0 {
                return Err("a die with no sides".into());
            }
            quantity(count)
        }
        Effect::AsPlayer { who, effect: x } => {
            player(who)?;
            effect(x)
        }
        Effect::CastTransformed(s) | Effect::Pair(s) => set(s),
        Effect::UntapUpTo { .. } => Ok(()),
        Effect::LoseAllAbilities { what, .. } => set(what),
        Effect::GainAbility { what, ability, .. } => {
            set(what)?;
            crate::card::granted_def(ability)
                .map(|_| ())
                .map_err(|e| e.reason)
        }
        Effect::LoseKeyword { what, keyword } => match Keywords::of_ir(keyword) {
            Some(_) => set(what),
            None => Err(format!("losing {}", keyword_gap(keyword))),
        },
        Effect::GainKeyword { what, keyword } => match Keywords::of_ir(keyword) {
            Some(bit) if IMPLEMENTED_KEYWORDS.contains(&bit) => set(what),
            Some(_) if matches!(keyword, kiln_cards::ir::Keyword::HexproofFrom(_)) => set(what),
            _ if crate::card::keyword_via_grant(keyword) => set(what),
            _ => Err(format!("granting {}", keyword_gap(keyword))),
        },
        Effect::Cast {
            what,
            without_paying: true,
        } => set(what),
        Effect::Cast { .. } => Err("casting a spell during resolution and paying for it".into()),
        Effect::Myriad => Ok(()),
        Effect::EntersTapped | Effect::EntersWithCounters { .. } => {
            Err("\"enters tapped\" is a replacement effect (M4)".into())
        }
        Effect::CreateToken {
            token,
            count,
            controller,
            ..
        } => {
            crate::card::token_def(token).map_err(|e| e.reason)?;
            player(controller)?;
            quantity(count)
        }
        Effect::CreateTokenSized {
            token,
            size,
            controller,
        } => {
            crate::card::token_def(token).map_err(|e| e.reason)?;
            player(controller)?;
            quantity(size)
        }
        Effect::PutItsCounters { from, to } => {
            set(&ObjectSet::One(from.clone()))?;
            set(to)
        }
        Effect::PutCounters { what, amount, .. } | Effect::RemoveCounters { what, amount, .. } => {
            set(what)?;
            quantity(amount)
        }
        Effect::Amass { amount, .. } => quantity(amount),
        Effect::Delayed {
            at,
            effect: x,
            about,
        } => {
            trigger(at)?;
            about.as_ref().map_or(Ok(()), object)?;
            effect(x)
        }
        Effect::ExtraTurn { who, at_end, .. } => {
            player(who)?;
            at_end.as_deref().map_or(Ok(()), effect)
        }
        Effect::LoseGame(who) => player(who),
        Effect::Escape(x) => match crate::escapes::lookup(&x.function) {
            Some(_) => Ok(()),
            None => Err(format!("escape function {:?} isn't registered", x.function)),
        },
    }
}

/// Kinds of permanent whose own rules (and state-based actions) aren't
/// implemented yet; a card of one of them can't be run correctly even with
/// supported abilities (M4 4.5).
fn permanent_kind(def: &CardDef) -> Check {
    let t = &def.type_line;
    if def.is(CardType::Planeswalker) && def.loyalty.is_none() {
        return Err("a planeswalker without a printed loyalty (CR 306.5b)".into());
    }
    if def.is(CardType::Battle) && def.defense.is_none() {
        return Err("a battle without a printed defense (CR 310.4a)".into());
    }
    if t.has_supertype(kiln_types::Supertype::World) {
        return Err("the world rule (CR 704.5k)".into());
    }
    // Equipment and Fortifications stay: without an equip ability (not in
    // the IR yet) they are never attached, and unattached ones do nothing.
    if t.has_subtype("Saga") && def.final_chapter().is_none() {
        return Err("a Saga without chapter abilities (CR 714.2d)".into());
    }
    // CR 721.2b: a station card's power/toughness box makes it a creature
    // at its station symbol; not modelled yet.
    if !def.is(CardType::Creature)
        && def.power.is_some()
        && def.abilities.iter().any(|a| {
            matches!(
                a,
                Ability::Static(StaticAbility {
                    condition: Some(Condition::Station(_)),
                    ..
                })
            )
        })
    {
        return Err("a station card's power/toughness box (CR 721.2b)".into());
    }
    Ok(())
}

/// The rule statics M4 implements as engine checks (M4 plan R5).
fn rule_static(s: &StaticAbility) -> Check {
    if crate::layers::is_layer_static(&s.effect) {
        if let Some(c) = &s.condition {
            condition(c)?;
        }
        return layer_static(&s.effect);
    }
    // Restrictions the engine checks while offering actions (CR 613.11).
    if crate::layers::is_rule_static(&s.effect) {
        if let Some(c) = &s.condition {
            condition(c)?;
        }
        return Ok(());
    }
    // "~ doesn't untap during your untap step if it has a depletion counter
    // on it" (Veldt; CR 502.3): checked in `untap_exempt`.
    if let (StaticEffect::DoesntUntap(f), Some(c)) = (&s.effect, &s.condition)
        && f.this
    {
        return condition(c);
    }
    if s.condition.is_some() {
        return Err("static abilities (M5)".into());
    }
    match &s.effect {
        StaticEffect::DoesntUntap(_) => Ok(()),
        StaticEffect::SkipStep {
            step: kiln_cards::ir::StepName::Draw,
            ..
        } => Ok(()),
        StaticEffect::SkipStep { .. } => Err("skipping a step other than the draw step".into()),
        _ => Err("static abilities (M5)".into()),
    }
}

/// Static abilities the layers apply (CR 613; M5 plan L5).
fn layer_static(e: &StaticEffect) -> Check {
    match e {
        StaticEffect::Multi(v) => v.iter().try_for_each(|e| match e {
            StaticEffect::Multi(_) => Err("nested multi-part statics".into()),
            e => layer_static(e),
        }),
        StaticEffect::AddSupertype { supertype, .. } => {
            if kiln_types::Supertype::ALL
                .iter()
                .any(|s| s.word().eq_ignore_ascii_case(supertype))
            {
                Ok(())
            } else {
                Err(format!("unknown supertype {supertype}"))
            }
        }
        StaticEffect::AddTypes { types, .. } => {
            for w in types {
                if !CardType::ALL
                    .iter()
                    .any(|t| t.word().eq_ignore_ascii_case(w))
                {
                    return Err(format!("unknown card type {w}"));
                }
            }
            Ok(())
        }
        // A flag keyword can be removed (CR 613.1f).
        StaticEffect::LoseKeyword { keyword, .. } => match Keywords::of_ir(keyword) {
            Some(_) if crate::card::is_flag_keyword(keyword) => Ok(()),
            _ => Err(format!("removing {}", keyword_gap(keyword))),
        },
        // Riot, unleash and bloodthirst are "as this enters" choices and
        // replacements built into the creature's own definition. A granted
        // one would have to apply as the creature enters (CR 614.12), which
        // the engine doesn't do yet (Rhythm of the Wild).
        StaticEffect::Grant {
            keyword:
                keyword @ (kiln_cards::ir::Keyword::Riot
                | kiln_cards::ir::Keyword::Unleash
                | kiln_cards::ir::Keyword::Bloodthirst(_)),
            ..
        } => Err(format!(
            "granting {} (an as-enters replacement, CR 614.12)",
            keyword_gap(keyword)
        )),
        StaticEffect::Grant { keyword, .. } => match Keywords::of_ir(keyword) {
            Some(bit) if IMPLEMENTED_KEYWORDS.contains(&bit) => Ok(()),
            Some(_) if matches!(keyword, kiln_cards::ir::Keyword::HexproofFrom(_)) => Ok(()),
            _ if crate::card::keyword_via_grant(keyword) => Ok(()),
            _ => Err(format!("granting {}", keyword_gap(keyword))),
        },
        // Building the hidden definition checks the granted ability.
        StaticEffect::GrantAbility { ability, .. } => crate::card::granted_def(ability)
            .map(|_| ())
            .map_err(|e| e.reason),
        StaticEffect::LandType { .. }
        | StaticEffect::AddCreatureTypes { .. }
        | StaticEffect::RemoveTypes { .. }
        | StaticEffect::LoseAllAbilities { .. }
        | StaticEffect::SetBasePt { .. }
        | StaticEffect::Pump { .. }
        | StaticEffect::PumpPer { .. }
        | StaticEffect::GrantLinkedAbilities { .. }
        | StaticEffect::GrantActivatedAbilitiesOf { .. }
        | StaticEffect::KeywordsFromLinked { .. } => Ok(()),
        _ => Err("static abilities (M5)".into()),
    }
}

/// Replacement effects the engine applies (M4 plan R1–R4).
/// "Exile it instead": the zone-change replacements the move itself applies.
pub(crate) fn is_exile_instead(e: &Effect) -> bool {
    matches!(
        e,
        Effect::Exile {
            what: ObjectSet::One(ObjectRef::Triggering),
            ..
        }
    )
}

fn replacement(r: &kiln_cards::ir::ReplacementAbility) -> Check {
    use kiln_cards::ir::ReplaceEvent as R;
    match (&r.event, &r.instead) {
        (R::WouldEnter(_), Effect::EntersTapped) if r.condition.is_none() => Ok(()),
        // Its own "enters tapped unless …" (check lands, battle lands).
        (R::WouldEnter(f), Effect::EntersTapped) if f.this => {
            r.condition.as_ref().map_or(Ok(()), condition)
        }
        // "if it was kicked" is checked as the spell resolves (CR 702.33d).
        (R::WouldEnter(f), Effect::EntersWithCounters { amount, .. }) if f.this => {
            match &r.condition {
                None
                | Some(
                    kiln_cards::ir::Condition::Kicked
                    | kiln_cards::ir::Condition::Escaped
                    | kiln_cards::ir::Condition::OpponentDealtDamageThisTurn
                    | kiln_cards::ir::Condition::YouAttackedThisTurn
                    // Riot, unleash: the "as this enters" choice.
                    | kiln_cards::ir::Condition::ChoiceIn { .. },
                ) => {}
                // "… if a creature died this turn" (CR 614.1c).
                Some(c) => condition(c)?,
            }
            quantity(amount)
        }
        (R::WouldEnter(_), Effect::EntersTapped) => {
            Err("conditional \"enters tapped\" (later in M4)".into())
        }
        // "Each other creature you control … enters with an additional +1/+1
        // counter on it" (Metallic Mimic; CR 614.12).
        (
            R::WouldEnter(f),
            Effect::EntersWithCounters {
                amount: kiln_cards::ir::Quantity::Fixed(_),
                ..
            },
        ) if !f.this && r.condition.is_none() => Ok(()),
        (R::WouldEnter(f), instead) if f.this && r.condition.is_none() => effect(instead),
        // "If [an object] would enter, exile it instead" (Containment Priest).
        (R::WouldEnter(_), instead) if is_exile_instead(instead) && r.condition.is_none() => Ok(()),
        (R::WouldEnter(_), _) => Err("replacing other permanents entering (later)".into()),
        (R::WouldDraw { .. }, instead) => {
            if let Some(c) = &r.condition {
                condition(c)?;
            }
            effect(instead)
        }
        // "... exile it instead" (Rest in Peace, Leyline of the Void).
        (R::WouldGoToGraveyard(_), instead)
            if is_exile_instead(instead) && r.condition.is_none() =>
        {
            Ok(())
        }
        // "Reveal ~ and shuffle it into its owner's library instead"
        // (Darksteel Colossus): applied by the mover (CR 614.1a, 701.24a).
        (R::WouldGoToGraveyard(f), instead)
            if f.this
                && *instead == kiln_cards::ir::shuffle_into_library_instead()
                && r.condition.is_none() =>
        {
            Ok(())
        }
        (R::WouldGoToGraveyard(_), _) => {
            Err("graveyard replacements other than \"exile it instead\"".into())
        }
        // Applied by the search itself when a player controls the search
        // (Opposition Agent, CR 723); the replacement records what it does.
        (R::WouldFindWhileSearching(_), instead) => effect(instead),
    }
}

/// Trigger events the engine detects (CR 603.2).
fn trigger(t: &kiln_cards::ir::Trigger) -> Check {
    use kiln_cards::ir::Trigger as T;
    match t {
        T::AnyOf(v) => v.iter().try_for_each(trigger),
        T::ThisTurn(t) | T::NextThisTurn(t) => trigger(t),
        T::State(c) => condition(c),
        T::Cycled
        | T::RingTemptsYou
        | T::AttackerBlockedBy { .. }
        | T::Exerted
        | T::Enlisted
        | T::TransformsIntoThis
        | T::BecomesClassLevel(_)
        | T::BecomesMonstrous
        | T::Exploits
        | T::DealsDamage(_)
        | T::TurnedFaceUp(_)
        | T::Enters(_)
        | T::TapsForMana { .. }
        | T::BecomesTarget { .. }
        | T::GainsLife { .. }
        | T::CreatesToken { .. }
        | T::WinsCoinFlip { .. }
        | T::CommitsCrime { .. }
        | T::CountersPutOnThis(_)
        | T::LosesLife { .. }
        | T::Dies(_)
        | T::LeavesBattlefield(_)
        | T::Exiled(_)
        | T::DealtDamage(_)
        | T::LastCounterRemoved(_)
        | T::Cast { .. }
        | T::Draws { .. }
        | T::Discards { .. }
        | T::BeginningOf { .. }
        | T::Attacks(_)
        | T::AttacksAlone(_)
        | T::AttacksUnblocked(_)
        | T::Blocks(_)
        | T::BecomesBlocked(_)
        | T::BecomesBlockedBy(_)
        | T::Sacrifices { .. }
        | T::EnchantedPlayerAttacked
        | T::PlayerAttacks(_)
        | T::PlayerAttacksWith { .. }
        | T::AttacksWithOthers(_)
        | T::AttacksAPlayer(_)
        | T::BecomesTapped(_)
        | T::Explores(_)
        | T::NoncombatDamageToOpponent { .. }
        | T::Searches { .. }
        | T::PlaysLand { .. }
        | T::Plays { .. }
        | T::CombatDamageToPlayer { .. }
        | T::Chapter(_)
        | T::Activates { .. }
        | T::DealsCombatDamageToPlayer(_)
        | T::DealsCombatDamageToPlayerOrPlaneswalker(_)
        | T::DealsCombatDamageToCreature(_)
        | T::PutIntoGraveyardFromAnywhere(_) => Ok(()),
    }
}

fn object(o: &ObjectRef) -> Check {
    match o {
        // Only triggered abilities may say "that card" (checked in `check`).
        ObjectRef::Triggering
        | ObjectRef::This
        | ObjectRef::Target(_)
        | ObjectRef::Remembered(_)
        | ObjectRef::AttachedTo => Ok(()),
    }
}

fn player(p: &PlayerRef) -> Check {
    match p {
        PlayerRef::ControllerOf(o) | PlayerRef::OwnerOf(o) => object(o),
        PlayerRef::Triggering
        | PlayerRef::You
        | PlayerRef::Target(_)
        | PlayerRef::Each
        | PlayerRef::Chosen(_)
        | PlayerRef::GiftRecipient
        | PlayerRef::Defending => Ok(()),
    }
}

fn set(s: &ObjectSet) -> Check {
    match s {
        ObjectSet::Zone { owner, .. } => player(owner),
        ObjectSet::One(o) => object(o),
        ObjectSet::All(_) => Ok(()),
        ObjectSet::ControlledBy { who, .. } => player(who),
        ObjectSet::TopOfLibrary { owner, count } => {
            player(owner)?;
            quantity(count)
        }
        ObjectSet::ChosenFrom { who, count, .. } => {
            player(who)?;
            quantity(count)
        }
    }
}

fn quantity(q: &Quantity) -> Check {
    match q {
        Quantity::Fixed(_) => Ok(()),
        Quantity::Expr(e) => match e {
            QuantityExpr::PowerOf(o)
            | QuantityExpr::ToughnessOf(o)
            | QuantityExpr::ManaValueOf(o)
            | QuantityExpr::CountersOn { what: o, .. }
            | QuantityExpr::ManaSpentToCast(o)
            | QuantityExpr::ColorsSpentToCast(o) => object(o),
            QuantityExpr::CardsInLibrary(p)
            | QuantityExpr::CardsInHand(p)
            | QuantityExpr::CardTypesInGraveyard(p)
            | QuantityExpr::CountOf { controller: p, .. } => player(p),
            QuantityExpr::Plus(q, _)
            | QuantityExpr::Times(q, _)
            | QuantityExpr::Neg(q)
            | QuantityExpr::HalfRoundedUp(q)
            | QuantityExpr::HalfRoundedDown(q) => quantity(q),
            QuantityExpr::CardTypesAmong(s) => set(s),
            QuantityExpr::Sum(v) => v.iter().try_for_each(quantity),
            QuantityExpr::IfAtLeast {
                value,
                then,
                otherwise,
                ..
            } => {
                quantity(value)?;
                quantity(then)?;
                quantity(otherwise)
            }
            QuantityExpr::OpponentsDealtCombatDamageThisTurn
            | QuantityExpr::SquadPaid
            | QuantityExpr::TimesKicked
            | QuantityExpr::TriggeringAmount
            | QuantityExpr::OpponentsAttackedThisCombat
            | QuantityExpr::BlockingThis
            | QuantityExpr::SacrificedThisTurn(_)
            | QuantityExpr::CreaturesDiedThisTurn(_)
            | QuantityExpr::OpponentsLostLifeThisTurn
            | QuantityExpr::X
            | QuantityExpr::Count(_)
            | QuantityExpr::DistinctNames(_)
            | QuantityExpr::Devotion(_)
            | QuantityExpr::CommanderIdentityColors
            | QuantityExpr::MostDiscardedThisWay
            | QuantityExpr::GraveyardsWithAtLeast(_)
            | QuantityExpr::LinkedInExile(_)
            | QuantityExpr::SpellsCastThisTurn { .. }
            | QuantityExpr::MostSpellsCastByAnOpponent
            | QuantityExpr::LifeOf(_)
            | QuantityExpr::Opponents
            | QuantityExpr::Domain
            | QuantityExpr::CreaturesAttackedThisTurn
            | QuantityExpr::NumberRemembered(_)
            | QuantityExpr::ManaSpentOf { .. }
            | QuantityExpr::ColorsOf(_)
            | QuantityExpr::ColorsAmong(_)
            | QuantityExpr::PartySize(_)
            | QuantityExpr::LifeLostThisTurn(_)
            | QuantityExpr::IfTargets { .. }
            | QuantityExpr::GreatestPower { .. }
            | QuantityExpr::TopOfLibraryManaValue(_)
            | QuantityExpr::Var(_) => Ok(()),
        },
    }
}

/// An activated ability's restrictions beyond cost and timing.
fn activated_extras(x: &kiln_cards::ir::ActivatedAbility) -> Check {
    if let Some(c) = &x.condition {
        condition(c)?;
    }
    match x.zone {
        None
        | Some(
            kiln_cards::ir::ZoneName::Hand
            | kiln_cards::ir::ZoneName::Command
            | kiln_cards::ir::ZoneName::Graveyard,
        ) => {}
        Some(z) => return Err(format!("abilities that work from the {z:?} zone")),
    }
    if let Some(q) = &x.cost_reduction {
        quantity(q)?;
    }
    Ok(())
}

fn condition(c: &Condition) -> Check {
    match c {
        Condition::PlayerIsOpponent(p) => player(p),
        Condition::PlayersDiffer(a, b) => {
            player(a)?;
            player(b)
        }
        Condition::WhileTriggered(w) => condition(w),
        Condition::ControlCommander
        | Condition::CameUnderControlSinceLastUpkeep
        | Condition::OpponentDealtDamageThisTurn
        | Condition::FaceDown
        | Condition::AnyPlayerLifeAtMost(_)
        | Condition::OpponentControlsMore(_)
        | Condition::YouAreMonarch
        | Condition::FirstCombatPhase => Ok(()),
        Condition::AtLeast(a, b) => {
            quantity(a)?;
            quantity(b)
        }
        Condition::Not(c) => condition(c),
        Condition::AnyOf(cs) => cs.iter().try_for_each(condition),
        Condition::SpellsCastLastTurn(_) | Condition::Designated(_) => Ok(()),
        Condition::All(cs) => cs.iter().try_for_each(condition),
        Condition::TopOfLibraryMatches { who, .. } => player(who),
        Condition::YourTurn
        | Condition::YourUpkeep
        | Condition::YourTurnBeforeAttackers
        | Condition::Window { .. }
        | Condition::YourTurnNumberAtMost(_)
        | Condition::HadNoCounters(_)
        | Condition::ItHadCounters
        | Condition::Bargained
        | Condition::GiftPromised
        | Condition::TriggeringPlayersTurn
        | Condition::ThisTapped
        | Condition::ResolvedThisTurn(_)
        | Condition::ThisEnteredThisTurn
        | Condition::ThisInCommandZoneOrOnBattlefield
        | Condition::ThisInGraveyard
        | Condition::ThisOnBattlefield
        | Condition::CitysBlessing
        | Condition::MaxSpeed
        | Condition::RingTemptedAtLeast(_)
        | Condition::GainedLifeThisTurn
        | Condition::ChoiceIn { .. }
        | Condition::InCombat
        | Condition::ThisAttacking
        | Condition::UnusedThisTurn
        | Condition::YouAttackedThisTurn
        | Condition::AttackedWithAtLeast(_)
        | Condition::CreatedTokenThisTurn
        | Condition::Kicked
        | Condition::Awakened
        | Condition::CastWhenSorceryCouldnt
        | Condition::WasCast
        | Condition::TriggeringPlayerMostLife
        | Condition::TriggeringMatches(_)
        | Condition::ThisAttached
        | Condition::NotDoneThisTurn
        | Condition::TriggeringFirstTappedThisTurn
        | Condition::AttachedToMatches(_)
        | Condition::ActivePlayerControlsAttached
        | Condition::ClassLevelAtLeast(_)
        | Condition::Station(_)
        | Condition::ThisUnpaired
        | Condition::CastFromGraveyard
        | Condition::Evoked
        | Condition::Escaped
        | Condition::TargetMatches { .. }
        | Condition::TargetsLegal(_)
        | Condition::RememberedMatches { .. } => Ok(()),
    }
}

/// A mana string whose symbols are plain, hybrid or Phyrexian (no X, snow
/// or non-tournament symbols).
fn payable_symbols(s: &str) -> bool {
    s.parse::<kiln_types::ManaCost>().is_ok_and(|c| {
        c.symbols().iter().all(|x| {
            crate::card::payable_symbol(x) && !matches!(x, kiln_types::ManaSymbol::Variable(_))
        })
    })
}

fn discard(d: &DiscardSpec) -> Check {
    match d {
        DiscardSpec::Hand | DiscardSpec::YouChoose { .. } => Ok(()),
        DiscardSpec::Chosen { count, .. } | DiscardSpec::Random(count) => quantity(count),
    }
}

fn cost(parts: &[CostPart]) -> Check {
    parts.iter().try_for_each(|p| match p {
        // Hybrid and Phyrexian symbols are chosen as the cost is paid.
        CostPart::Mana(s) if !simple_mana(s) && payable_symbols(s) => Ok(()),
        CostPart::Mana(s) | CostPart::ManaRepeated { mana: s, .. } if !simple_mana(s) => Err(
            format!("mana cost {s} needs hybrid/Phyrexian/X payment (M3 B3)"),
        ),
        CostPart::ManaRepeated { times, .. } => quantity(times),
        CostPart::PayLife(q) => quantity(q),
        CostPart::Sacrifice(s) => set(s),
        CostPart::Discard(d) => discard(d),
        _ => Ok(()),
    })
}
