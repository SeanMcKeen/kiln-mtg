//! Triggered abilities (CR 603, `docs/03 Architecture/Subsystems/Triggered Abilities.md`,
//! M4 plan D1–D3).
//!
//! Every event the engine emits is matched against the trigger conditions of
//! permanents on the battlefield (and, for leaves-the-battlefield triggers,
//! of the object that just left: CR 603.10 look-back). Matches wait in a
//! pending queue; the next time a player would receive priority, after
//! state-based actions, they go on the stack in APNAP order, each player
//! ordering their own (CR 603.3b). The rest of putting a trigger on the stack
//! (targets, CR 603.3d) reuses the cast procedure.

use kiln_cards::ir::{Ability, ObjectFilter, PlayedFrom, StepName, Trigger, TriggeredAbility};
use kiln_types::{CardType, Color, ObjectId, PlayerId, Supertype};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::{DefId, ManaBag};
use crate::cast::{CastStage, CastTask};
use crate::decision::DecisionKind;
use crate::effects::{AbilityRef, EffectCtx, EffectTask, Lki, Path};
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::state::{StackItem, Step, ZoneId};

/// What a trigger saw: the object and player from its trigger event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TriggerInfo {
    /// The new object the triggering object became in the public zone it
    /// moved to (CR 400.7e), recorded only when some definition asks for
    /// it (`remembered: became`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) became: Option<ObjectId>,
    pub object: Option<ObjectId>,
    pub player: Option<PlayerId>,
    /// Last known information about the triggering object, if it left a zone.
    pub(crate) lki: Option<Lki>,
    /// The mana a permanent was tapped for (CR 605.1b triggers).
    pub(crate) mana: Option<ManaBag>,
    /// When the triggering object is an ability on the stack: its ability
    /// index on `object` (ward counters "that spell or ability").
    pub(crate) stack_ability: Option<u8>,
    /// "That much": the life gained or lost.
    pub(crate) amount: Option<u32>,
}

/// A delayed triggered ability (CR 603.7): created by an effect, it triggers
/// once on its event and then ceases to exist (CR 603.7c).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct DelayedTrigger {
    pub trigger: Trigger,
    /// Path of the effect to run, inside the creating ability.
    pub path: Path,
    /// The creating effect's context (its source, controller, targets and
    /// last known information; CR 603.7c, 603.7d).
    pub ctx: EffectCtx,
    /// The object its trigger's `this` refers to, if not the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<ObjectId>,
}

impl Game {
    /// CR 603.2d: "that ability triggers an additional time": each such
    /// static of the trigger's controller whose filter the source matches
    /// adds one more instance (not for delayed or reflexive triggers).
    fn additional_triggers(&self, found: Vec<PendingTrigger>) -> Vec<PendingTrigger> {
        if found.is_empty() || !self.pool.has_rule_statics() {
            return found;
        }
        type Cause<'a> = Option<&'a kiln_cards::ir::TriggerCause>;
        let rules: SmallVec<[(ObjectId, PlayerId, &ObjectFilter, Cause<'_>); 2]> = self
            .active_rule_statics()
            .into_iter()
            .filter_map(|(id, controller, e)| match e {
                kiln_cards::ir::StaticEffect::Rule(
                    kiln_cards::ir::RuleMod::TriggersAdditionalTime(f),
                ) => Some((id, controller, f, None)),
                kiln_cards::ir::StaticEffect::Rule(
                    kiln_cards::ir::RuleMod::CausedTriggersAdditionalTime { cause, source },
                ) => Some((id, controller, source, Some(cause))),
                _ => None,
            })
            .collect();
        if rules.is_empty() {
            return found;
        }
        let mut out = Vec::with_capacity(found.len());
        for p in found {
            let on_battlefield = self
                .obj(p.source)
                .is_some_and(|o| o.zone == ZoneId::Battlefield);
            // CR 603.10a: a leaves-the-battlefield trigger of a permanent
            // that just left looks back; match it by its definition.
            let left = !on_battlefield && p.info.lki.is_some() && self.obj(p.source).is_none();
            let extra = if p.delayed.is_some() || !(on_battlefield || left) {
                0
            } else {
                rules
                    .iter()
                    .filter(|(id, controller, f, cause)| {
                        *controller == p.controller
                            && if on_battlefield {
                                self.matches_filter(p.source, f, *controller, Some(*id))
                            } else {
                                !(f.other && p.source == *id)
                                    && def_matches(self, p.source_def, p.controller, f, *controller)
                            }
                            && cause.is_none_or(|c| self.trigger_caused_by(&p, c, *controller))
                    })
                    .count()
            };
            for _ in 0..extra {
                out.push(p.clone());
            }
            out.push(p);
        }
        out
    }
}

impl Game {
    /// Whether the event behind pending trigger `p` is `cause` (CR 603.2d):
    /// an entering object, a dying creature (its last known information) or
    /// an attacking creature that matches the cause's filter.
    fn trigger_caused_by(
        &self,
        p: &PendingTrigger,
        cause: &kiln_cards::ir::TriggerCause,
        you: PlayerId,
    ) -> bool {
        let Some(Ability::Triggered(t)) = self.ability_at(AbilityRef {
            def: p.source_def,
            ability: p.ability,
        }) else {
            return false;
        };
        self.cause_matches(p, cause, &t.trigger, you)
    }

    fn cause_matches(
        &self,
        p: &PendingTrigger,
        cause: &kiln_cards::ir::TriggerCause,
        trigger: &Trigger,
        you: PlayerId,
    ) -> bool {
        use kiln_cards::ir::TriggerCause as C;
        match (cause, trigger) {
            // "When ~ enters and whenever …": any of its conditions.
            (_, Trigger::AnyOf(ts)) => ts.iter().any(|t| self.cause_matches(p, cause, t, you)),
            (C::Entering(f), Trigger::Enters(_)) => p
                .info
                .object
                .is_some_and(|o| self.matches_filter(o, f, you, None)),
            (C::Dying(f), Trigger::Dies(_)) => p
                .info
                .lki
                .is_some_and(|l| def_matches(self, l.def, l.controller, f, you)),
            (C::Attacking(f), Trigger::Attacks(_) | Trigger::AttacksAlone(_)) => p
                .info
                .object
                .is_some_and(|o| self.matches_filter(o, f, you, None)),
            // "Whenever you attack": a batch of attackers (CR 508.1).
            (
                C::Attacking(f),
                Trigger::PlayerAttacks(_)
                | Trigger::PlayerAttacksWith { .. }
                | Trigger::AttacksAPlayer(_),
            ) => self.combat.as_ref().is_some_and(|c| {
                c.attackers
                    .iter()
                    .any(|a| self.matches_filter(a.object, f, you, None))
            }),
            _ => false,
        }
    }
}

/// A triggered ability waiting to be put on the stack (CR 603.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct PendingTrigger {
    /// The source (possibly gone: look-back, CR 603.10).
    pub source: ObjectId,
    pub source_def: DefId,
    pub ability: u8,
    /// CR 603.3a: the source's controller when it triggered.
    pub controller: PlayerId,
    pub info: TriggerInfo,
    pub delayed: Option<Box<DelayedTrigger>>,
}

/// Putting pending triggers on the stack, player by player in APNAP order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct StackTriggersTask {
    started: bool,
    order: SmallVec<[PlayerId; 8]>,
    next: u8,
}

impl StackTriggersTask {
    pub(crate) fn new() -> Self {
        Self {
            started: false,
            order: SmallVec::new(),
            next: 0,
        }
    }
}

/// A filter checked against a definition and controller rather than a live
/// object (for objects that have left, CR 603.10).
pub(crate) fn def_matches(
    g: &Game,
    def: DefId,
    controller: PlayerId,
    f: &ObjectFilter,
    you: PlayerId,
) -> bool {
    card_matches(g, g.def(def), controller, f, you)
}

/// [`def_matches`] for a definition in hand.
pub(crate) fn card_matches(
    g: &Game,
    d: &crate::card::CardDef,
    controller: PlayerId,
    f: &ObjectFilter,
    you: PlayerId,
) -> bool {
    let t = &d.type_line;
    let has_type = |w: &String| {
        CardType::ALL
            .iter()
            .any(|ct| ct.word().eq_ignore_ascii_case(w) && t.has_type(*ct))
    };
    let has_sub = |w: &String| t.subtypes.iter().any(|s| s.0.eq_ignore_ascii_case(w));
    let has_super = |w: &String| {
        Supertype::ALL
            .iter()
            .any(|st| st.word().eq_ignore_ascii_case(w) && t.has_supertype(*st))
    };
    (f.types.is_empty() || f.types.iter().any(has_type))
        && !f.not_types.iter().any(has_type)
        && f.also_types.iter().all(has_type)
        && (f.subtypes.is_empty() || f.subtypes.iter().any(has_sub))
        && !f.not_subtypes.iter().any(has_sub)
        && (f.supertypes.is_empty() || f.supertypes.iter().any(has_super))
        && !f.not_supertypes.iter().any(has_super)
        && (!f.historic || crate::targets::historic(t))
        && f.color.as_ref().is_none_or(|letters| {
            letters
                .chars()
                .filter_map(Color::from_letter)
                .any(|c| d.colors.contains(c))
        })
        && f.not_color.as_ref().is_none_or(|letters| {
            !letters
                .chars()
                .filter_map(Color::from_letter)
                .any(|c| d.colors.contains(c))
        })
        && (!f.colorless || d.colors == kiln_types::Colors::COLORLESS)
        && (!f.multicolored || d.colors.len() >= 2)
        && g.player_rel(f.controller, you, controller)
        && f.token.is_none_or(|tok| tok == d.token)
        && (f.mana_cost_in.is_empty()
            || d.mana_cost
                .as_ref()
                .is_some_and(|m| f.mana_cost_in.contains(&m.to_string())))
        && (f.any_of.is_empty()
            || f.any_of
                .iter()
                .any(|h| card_matches(g, d, controller, h, you)))
        && f.max_power.is_none_or(|m| d.power.unwrap_or(0) <= m)
        && (f.with_keyword.is_empty()
            || f.with_keyword
                .iter()
                .any(|k| crate::card::Keywords::of_ir(k).is_some_and(|b| d.keywords.has(b))))
        && f.max_toughness
            .is_none_or(|m| d.toughness.unwrap_or(0) <= m)
        && f.min_toughness
            .is_none_or(|m| d.toughness.unwrap_or(0) >= m)
}

pub(crate) fn step_is(s: StepName, step: Step) -> bool {
    matches!(
        (s, step),
        (StepName::Main, Step::PrecombatMain | Step::PostcombatMain)
            | (StepName::Upkeep, Step::Upkeep)
            | (StepName::Draw, Step::Draw)
            | (StepName::PrecombatMain, Step::PrecombatMain)
            | (StepName::PostcombatMain, Step::PostcombatMain)
            | (StepName::BeginningOfCombat, Step::BeginCombat)
            | (StepName::EndOfCombat, Step::EndCombat)
            | (StepName::End, Step::End)
            | (StepName::Cleanup, Step::Cleanup)
    )
}

impl Game {
    /// The triggered abilities on a definition, by ability index.
    fn triggered(&self, def: DefId) -> SmallVec<[(u8, &TriggeredAbility); 2]> {
        self.def(def)
            .printed_abilities()
            .iter()
            .enumerate()
            .filter_map(|(i, a)| match a {
                Ability::Triggered(t) => Some((u8::try_from(i).ok()?, t)),
                _ => None,
            })
            .collect()
    }

    /// The triggered abilities object `id` has now (CR 613, layer 6).
    fn triggered_of(&self, id: ObjectId) -> SmallVec<[(AbilityRef, &TriggeredAbility); 2]> {
        match self.chars(id) {
            Some(crate::layers::Chars::Printed { def_id, def, .. }) => def
                .printed_abilities()
                .iter()
                .enumerate()
                .filter_map(|(i, a)| match a {
                    Ability::Triggered(t) => Some((
                        AbilityRef {
                            def: def_id,
                            ability: u8::try_from(i).ok()?,
                        },
                        t,
                    )),
                    _ => None,
                })
                .collect(),
            Some(crate::layers::Chars::Computed(..)) => self
                .abilities_of(id)
                .into_iter()
                .filter_map(|(r, a)| match a {
                    Ability::Triggered(t) => Some((r, t)),
                    _ => None,
                })
                .collect(),
            None => SmallVec::new(),
        }
    }

    /// CR 603.2: queues every triggered ability that `e` triggers.
    /// [`Game::match_triggers`] for one permanent's abilities only.
    pub(crate) fn match_triggers_of(&mut self, source: ObjectId, e: &Event) {
        let Some(o) = self.obj(source).copied() else {
            return;
        };
        let mut found: Vec<PendingTrigger> = Vec::new();
        for (r, t) in self.triggered_of(source) {
            if let Some(info) = self.trigger_hit(&t.trigger, source, o.controller, e)
                && self.intervening_if(t, source, r.def, r.ability, o.controller, info)
            {
                found.push(PendingTrigger {
                    source,
                    source_def: r.def,
                    ability: r.ability,
                    controller: o.controller,
                    info,
                    delayed: None,
                });
            }
        }
        self.pending_triggers.extend(found);
    }

    /// CR 603.8: a state trigger triggers as soon as its condition holds,
    /// and not again until it has left the stack. Checked when triggered
    /// abilities would next be put on the stack, the next opportunity.
    fn check_state_triggers(&mut self) {
        if !self.pool.has_state_triggers() {
            return;
        }
        let mut found: Vec<PendingTrigger> = Vec::new();
        for &source in &self.battlefield {
            let Some(o) = self.obj(source) else { continue };
            for (r, t) in self.triggered_of(source) {
                let Trigger::State(c) = &t.trigger else {
                    continue;
                };
                let waiting = self
                    .pending_triggers
                    .iter()
                    .any(|p| p.source == source && p.ability == r.ability)
                    || self
                        .stack
                        .iter()
                        .any(|i| i.object == source && i.ability == Some(r.ability));
                if waiting {
                    continue;
                }
                let ctx = EffectCtx::new(r, source, o.controller);
                if self.condition(&ctx, c) {
                    found.push(PendingTrigger {
                        source,
                        source_def: r.def,
                        ability: r.ability,
                        controller: o.controller,
                        info: TriggerInfo {
                            became: None,
                            object: None,
                            player: None,
                            lki: None,
                            mana: None,
                            stack_ability: None,
                            amount: None,
                        },
                        delayed: None,
                    });
                }
            }
        }
        self.pending_triggers.extend(found);
    }

    pub(crate) fn match_triggers(&mut self, e: &Event) {
        let mut found: Vec<PendingTrigger> = Vec::new();
        // Permanents on the battlefield now.
        for &source in &self.battlefield {
            let Some(o) = self.obj(source) else { continue };
            // CR 613: the abilities it has now (layer 6).
            for (r, t) in self.triggered_of(source) {
                let (def, ability) = (r.def, r.ability);
                if let Some(info) = self.trigger_hit(&t.trigger, source, o.controller, e)
                    && self.intervening_if(t, source, def, ability, o.controller, info)
                {
                    found.push(PendingTrigger {
                        source,
                        source_def: def,
                        ability,
                        controller: o.controller,
                        info,
                        delayed: None,
                    });
                }
            }
        }
        // CR 114.4: emblems' abilities function in the command zone; so do a
        // commander's eminence abilities ("if ~ is in the command zone or on
        // the battlefield").
        for &source in &self.cmd.zone {
            let Some(o) = self.obj(source) else { continue };
            let emblem = self.def(o.def).emblem;
            for (ability, t) in self.triggered(o.def) {
                if !emblem
                    && t.condition
                        != Some(kiln_cards::ir::Condition::ThisInCommandZoneOrOnBattlefield)
                {
                    continue;
                }
                if let Some(info) = self.trigger_hit(&t.trigger, source, o.controller, e)
                    && self.intervening_if(t, source, o.def, ability, o.controller, info)
                {
                    found.push(PendingTrigger {
                        source,
                        source_def: o.def,
                        ability,
                        controller: o.controller,
                        info,
                        delayed: None,
                    });
                }
            }
        }
        // CR 113.6m: an ability that returns its card "from your graveyard"
        // triggers there; the card's owner controls it.
        if self.pool.has_graveyard_triggers() {
            for p in 0..self.players.len() {
                let owner = PlayerId(u8::try_from(p).unwrap_or(u8::MAX));
                for &source in &self.player(owner).graveyard {
                    let Some(o) = self.obj(source) else { continue };
                    for (ability, t) in self.triggered(o.def) {
                        // "When ~ is put into a graveyard from anywhere"
                        // functions there too (CR 113.6k).
                        if t.condition != Some(kiln_cards::ir::Condition::ThisInGraveyard)
                            && !matches!(&t.trigger, Trigger::PutIntoGraveyardFromAnywhere(f) if f.this)
                        {
                            continue;
                        }
                        if let Some(info) = self.trigger_hit(&t.trigger, source, owner, e)
                            && self.intervening_if(t, source, o.def, ability, owner, info)
                        {
                            found.push(PendingTrigger {
                                source,
                                source_def: o.def,
                                ability,
                                controller: owner,
                                info,
                                delayed: None,
                            });
                        }
                    }
                }
            }
        }
        // CR 603.10a: leaves-the-battlefield abilities "look back": the
        // permanent that just left, and every permanent leaving in the same
        // simultaneous batch, still see the event.
        if let Event::ZoneChange {
            from: ZoneId::Battlefield,
            def,
            controller,
            old,
            ..
        } = *e
        {
            let mut lookers: SmallVec<[(ObjectId, DefId, PlayerId); 4]> = SmallVec::new();
            lookers.push((old, def, controller));
            lookers.extend(
                self.leaving_batch
                    .iter()
                    .copied()
                    .filter(|(id, _, _)| *id != old && self.obj(*id).is_none()),
            );
            for (source, sdef, scontroller) in lookers {
                for (ability, t) in self.triggered(sdef) {
                    if matches!(
                        t.trigger,
                        Trigger::Dies(_)
                            | Trigger::LeavesBattlefield(_)
                            | Trigger::Exiled(_)
                            | Trigger::AnyOf(_)
                    ) && let Some(info) = self.trigger_hit(&t.trigger, source, scontroller, e)
                        && self.intervening_if(t, source, sdef, ability, scontroller, info)
                    {
                        found.push(PendingTrigger {
                            source,
                            source_def: sdef,
                            ability,
                            controller: scontroller,
                            info,
                            delayed: None,
                        });
                    }
                }
                // Abilities an effect gave it (layer 6) look back too.
                let grants: SmallVec<[AbilityRef; 2]> = self
                    .leave_grants
                    .iter()
                    .filter(|(x, _)| *x == source)
                    .map(|(_, r)| *r)
                    .collect();
                for r in grants {
                    let Some(Ability::Triggered(t)) =
                        self.def(r.def).abilities.get(usize::from(r.ability))
                    else {
                        continue;
                    };
                    if let Some(info) = self.trigger_hit(&t.trigger, source, scontroller, e)
                        && self.intervening_if(t, source, r.def, r.ability, scontroller, info)
                    {
                        found.push(PendingTrigger {
                            source,
                            source_def: r.def,
                            ability: r.ability,
                            controller: scontroller,
                            info,
                            delayed: None,
                        });
                    }
                }
            }
        }
        // "When you cycle this card" triggers from the graveyard (CR 702.29c,
        // 113.6k).
        if let Event::Cycled { player, object } = *e
            && let Some(def) = self.obj(object).map(|o| o.def)
        {
            for (ability, t) in self.triggered(def) {
                let cycle = match &t.trigger {
                    Trigger::Cycled => true,
                    Trigger::AnyOf(v) => v.contains(&Trigger::Cycled),
                    _ => false,
                };
                if cycle && let Some(info) = self.trigger_hit(&t.trigger, object, player, e) {
                    found.push(PendingTrigger {
                        source: object,
                        source_def: def,
                        ability,
                        controller: player,
                        info,
                        delayed: None,
                    });
                }
            }
        }
        // "When ~ exploits a creature" after it sacrificed itself to its own
        // exploit (CR 702.110b, 603.10a: it looks back).
        if let Event::Exploited {
            object,
            def,
            controller,
        } = *e
            && !self.on_battlefield(object)
        {
            for (ability, t) in self.triggered(def) {
                if t.trigger == Trigger::Exploits {
                    found.push(PendingTrigger {
                        source: object,
                        source_def: def,
                        ability,
                        controller,
                        info: TriggerInfo {
                            became: None,
                            object: Some(object),
                            player: None,
                            lki: None,
                            mana: None,
                            stack_ability: None,
                            amount: None,
                        },
                        delayed: None,
                    });
                }
            }
        }
        // "When you cast this spell" works on the stack (CR 702.40a: storm).
        if let Event::SpellCast {
            player,
            object,
            def,
        } = *e
        {
            for (ability, t) in self.triggered(def) {
                // CR 603.4: "if a casualty cost was paid for it" (CR 702.153a)
                // and other intervening "if"s are checked as it triggers.
                if matches!(&t.trigger, Trigger::Cast { spell, .. } if spell.this)
                    && let Some(info) = self.trigger_hit(&t.trigger, object, player, e)
                    && self.intervening_if(t, object, def, ability, player, info)
                {
                    found.push(PendingTrigger {
                        source: object,
                        source_def: def,
                        ability,
                        controller: player,
                        info,
                        delayed: None,
                    });
                }
            }
        }
        // CR 702.99a: an encoded card's creature dealt combat damage to a player.
        if let Event::Damage {
            source,
            target: crate::state::Target::Player(_),
            combat: true,
            ..
        } = *e
            && !self.encoded.is_empty()
        {
            for &(card, creature) in &self.encoded {
                let (Some(c), Some(k)) = (self.obj(card), self.obj(creature)) else {
                    continue;
                };
                if creature != source || c.zone != ZoneId::Exile {
                    continue;
                }
                let ctx = EffectCtx::new(
                    AbilityRef {
                        def: c.def,
                        ability: crate::effects::CIPHER_CAST,
                    },
                    card,
                    k.controller,
                );
                found.push(PendingTrigger {
                    source: card,
                    source_def: c.def,
                    ability: crate::effects::CIPHER_CAST,
                    controller: k.controller,
                    info: TriggerInfo {
                        became: None,
                        object: Some(source),
                        player: None,
                        lki: None,
                        mana: None,
                        stack_ability: None,
                        amount: None,
                    },
                    delayed: Some(Box::new(DelayedTrigger {
                        trigger: Trigger::AnyOf(Vec::new()),
                        path: SmallVec::new(),
                        ctx,
                        object: None,
                    })),
                });
            }
        }
        // CR 603.7b: a delayed trigger triggers only once, unless it has a
        // stated duration ("this turn"; removed in cleanup, CR 514.2).
        let mut i = 0;
        while i < self.delayed.len() {
            let d = &self.delayed[i];
            match self.trigger_hit(
                &d.trigger,
                d.object.unwrap_or(d.ctx.source),
                d.ctx.controller,
                e,
            ) {
                Some(info) => {
                    let d = if matches!(d.trigger, Trigger::ThisTurn(_)) {
                        i += 1;
                        d.clone()
                    } else {
                        self.delayed.remove(i)
                    };
                    found.push(PendingTrigger {
                        source: d.ctx.source,
                        source_def: d.ctx.ability.def,
                        ability: d.ctx.ability.ability,
                        // CR 603.7d: controlled by the creating ability's controller.
                        controller: d.ctx.controller,
                        info,
                        delayed: Some(Box::new(d)),
                    });
                }
                None => i += 1,
            }
        }
        let found = self.additional_triggers(found);
        for p in found {
            // "Whenever one or more opponents each lose exactly 1 life": held
            // until the simultaneous life loss is over (CR 603.2c).
            if p.delayed.is_none() && self.batched_life_trigger(p.source_def, p.ability).is_some() {
                self.life_batch.push(p);
                continue;
            }
            // "Whenever one or more …": once for each event (CR 603.2c) —
            // a batch of simultaneous departures, or one declaration of
            // attackers.
            if p.delayed.is_none() && self.triggers_once_per_batch(p.source_def, p.ability) {
                let key = (p.source, p.ability);
                if !self.leaving_batch.is_empty() || self.move_batch > 0 {
                    if self.batch_fired.contains(&key) {
                        continue;
                    }
                    self.batch_fired.push(key);
                } else if matches!(e, Event::AttackerDeclared { .. })
                    && self
                        .pending_triggers
                        .iter()
                        .any(|q| q.delayed.is_none() && (q.source, q.ability) == key)
                {
                    continue;
                }
            }
            // "This ability triggers only once each turn."
            if p.delayed.is_none() && self.triggers_once_each_turn(p.source_def, p.ability) {
                if self.triggered_this_turn.contains(&(p.source, p.ability)) {
                    continue;
                }
                self.triggered_this_turn.push((p.source, p.ability));
            }
            self.log(Event::Triggered {
                source: p.source,
                def: p.source_def,
                ability: p.ability,
                controller: p.controller,
            });
            if p.delayed.is_none() && self.is_mana_trigger(p.source_def, p.ability) {
                // CR 605.4a: a triggered mana ability resolves immediately.
                let ctx = trigger_ctx(p.source_def, p.ability, p.source, p.controller, p.info);
                self.tasks
                    .push(Task::Effect(Box::new(EffectTask::new(ctx))));
            } else {
                self.pending_triggers.push(p);
            }
        }
    }

    /// The amount of a "one or more opponents each lose exactly N life"
    /// trigger (Ob Nixilis, Captive Kingpin).
    fn batched_life_trigger(&self, def: DefId, ability: u8) -> Option<u32> {
        match self.def(def).abilities.get(usize::from(ability)) {
            Some(Ability::Triggered(TriggeredAbility {
                trigger:
                    Trigger::LosesLife {
                        exactly: Some(n), ..
                    },
                one_or_more: true,
                ..
            })) => Some(*n),
            _ => None,
        }
    }

    /// The life lost since triggers last went on the stack is one batch of
    /// simultaneous loss (one spell or ability resolving, one combat damage
    /// step): each held trigger fires once if every player who lost life
    /// lost exactly its amount (CR 603.2c, 603.3).
    fn flush_life_batch(&mut self) {
        if self.life_batch.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.life_batch);
        let mut done: Vec<(ObjectId, u8)> = Vec::new();
        for p in &batch {
            let key = (p.source, p.ability);
            if done.contains(&key) {
                continue;
            }
            done.push(key);
            let Some(n) = self.batched_life_trigger(p.source_def, p.ability) else {
                continue;
            };
            let mut totals: Vec<(PlayerId, u32)> = Vec::new();
            for q in batch.iter().filter(|q| (q.source, q.ability) == key) {
                if let (Some(who), Some(a)) = (q.info.player, q.info.amount) {
                    match totals.iter_mut().find(|(x, _)| *x == who) {
                        Some(t) => t.1 = t.1.saturating_add(a),
                        None => totals.push((who, a)),
                    }
                }
            }
            if !totals.is_empty() && totals.iter().all(|(_, a)| *a == n) {
                let mut fired = p.clone();
                fired.info.player = None;
                self.log(Event::Triggered {
                    source: fired.source,
                    def: fired.source_def,
                    ability: fired.ability,
                    controller: fired.controller,
                });
                self.pending_triggers.push(fired);
            }
        }
    }

    fn triggers_once_per_batch(&self, def: DefId, ability: u8) -> bool {
        matches!(
            self.def(def).abilities.get(usize::from(ability)),
            Some(Ability::Triggered(TriggeredAbility {
                one_or_more: true,
                ..
            }))
        )
    }

    fn triggers_once_each_turn(&self, def: DefId, ability: u8) -> bool {
        matches!(
            self.def(def).abilities.get(usize::from(ability)),
            Some(Ability::Triggered(TriggeredAbility {
                once_each_turn: true,
                ..
            }))
        )
    }

    /// CR 605.1b: a triggered ability that triggers from a mana ability and
    /// could add mana is a mana ability.
    /// CR 605.1b: a triggered mana ability has no target, triggers from a
    /// mana ability and could add mana (Forbidden Orchard's doesn't).
    fn is_mana_trigger(&self, def: DefId, ability: u8) -> bool {
        match self.def(def).abilities.get(usize::from(ability)) {
            Some(Ability::Triggered(
                t @ TriggeredAbility {
                    trigger: Trigger::TapsForMana { .. },
                    ..
                },
            )) => {
                let mut adds = false;
                t.effect
                    .walk(&mut |e| adds |= matches!(e, kiln_cards::ir::Effect::AddMana { .. }));
                t.targets.is_empty() && adds
            }
            _ => false,
        }
    }

    /// CR 603.4: an intervening "if" must hold when the ability triggers.
    fn intervening_if(
        &self,
        t: &TriggeredAbility,
        source: ObjectId,
        def: DefId,
        ability: u8,
        controller: PlayerId,
        info: TriggerInfo,
    ) -> bool {
        t.condition.as_ref().is_none_or(|c| {
            let ctx = trigger_ctx(def, ability, source, controller, info);
            self.condition(&ctx, c)
        })
    }

    /// Whether `trigger`, on a source controlled by `you`, matches event `e`;
    /// returns what it saw.
    fn trigger_hit(
        &self,
        trigger: &Trigger,
        source: ObjectId,
        you: PlayerId,
        e: &Event,
    ) -> Option<TriggerInfo> {
        let seen = |object: Option<ObjectId>, player: Option<PlayerId>| TriggerInfo {
            became: None,
            object,
            player,
            lki: None,
            mana: None,
            stack_ability: None,
            amount: None,
        };
        match (trigger, e) {
            (Trigger::AnyOf(v), _) => v.iter().find_map(|t| self.trigger_hit(t, source, you, e)),
            (Trigger::ThisTurn(t) | Trigger::NextThisTurn(t), _) => {
                self.trigger_hit(t, source, you, e)
            }
            // CR 603.6a
            (
                Trigger::Enters(f),
                Event::ZoneChange {
                    to: ZoneId::Battlefield,
                    new: id,
                    ..
                }
                | Event::TokenCreated { object: id, .. },
            ) => {
                let o = self.obj(*id)?;
                let ok = if f.this {
                    // "When ~ enters untapped" (Mystic Sanctuary).
                    *id == source && f.tapped.is_none_or(|t| o.tapped == t)
                } else {
                    self.matches_filter(*id, f, you, Some(source))
                };
                // Torpor Orb (CR 613.11): creatures entering don't trigger.
                (ok && self.entering_triggers(*id)).then(|| seen(Some(*id), Some(o.controller)))
            }
            (
                Trigger::PutIntoGraveyardFromAnywhere(f),
                Event::ZoneChange {
                    to: ZoneId::Graveyard(gy),
                    new,
                    ..
                },
            ) if f.this => {
                // "When ~ is put into a graveyard from anywhere": seen from
                // the graveyard it went to (CR 113.6k).
                (*new == source).then(|| seen(Some(*new), Some(*gy)))
            }
            (
                Trigger::PutIntoGraveyardFromAnywhere(f),
                Event::ZoneChange {
                    to: ZoneId::Graveyard(gy),
                    def,
                    new,
                    ..
                },
            ) => {
                let mut g = f.clone();
                let whose = std::mem::take(&mut g.owner);
                g.token = None;
                (self.player_rel(whose, you, *gy)
                    && !self.def(*def).token
                    && def_matches(self, *def, *gy, &g, you))
                .then(|| seen(Some(*new), Some(*gy)))
            }
            // CR 700.4: "dies" means put into a graveyard from the battlefield.
            (
                Trigger::Dies(f) | Trigger::LeavesBattlefield(f) | Trigger::Exiled(f),
                Event::ZoneChange {
                    from: ZoneId::Battlefield,
                    to,
                    def,
                    owner,
                    controller,
                    power,
                    toughness,
                    old,
                    new,
                    noncreature,
                    keywords,
                },
            ) => {
                if matches!(trigger, Trigger::Dies(_)) && !matches!(to, ZoneId::Graveyard(_)) {
                    return None;
                }
                // "a creature dealt damage by ~ this turn" (CR 120.1).
                if f.dealt_damage_by_this && !self.damaged_by.contains(&(source, *old)) {
                    return None;
                }
                // "When enchanted/equipped creature dies": the one this was
                // attached to as it left. The attachment outlives the host's
                // move until SBAs clear it, so this looks back (CR 603.10a).
                if f.attached && !self.is_attached_to(Some(source), *old) {
                    return None;
                }
                if matches!(trigger, Trigger::Exiled(_)) && *to != ZoneId::Exile {
                    return None;
                }
                // It wasn't a creature as it left (CR 700.4).
                if *noncreature && f.types.iter().any(|w| w.eq_ignore_ascii_case("creature")) {
                    return None;
                }
                let ok = if f.this {
                    *old == source
                } else if let Some(k) = keywords {
                    // CR 603.10a: keywords as it last existed ("a creature
                    // without flying" that died with a flying counter).
                    let mut printed = f.clone();
                    let with = std::mem::take(&mut printed.with_keyword);
                    let without = std::mem::take(&mut printed.without_keyword);
                    (!f.other || *old != source)
                        && def_matches(self, *def, *controller, &printed, you)
                        && with
                            .iter()
                            .all(|w| crate::card::Keywords::of_ir(w).is_none_or(|b| k.has(b)))
                        && !without
                            .iter()
                            .any(|w| crate::card::Keywords::of_ir(w).is_some_and(|b| k.has(b)))
                } else {
                    (!f.other || *old != source) && def_matches(self, *def, *controller, f, you)
                };
                ok.then_some(TriggerInfo {
                    // CR 400.7e: it can find the new object in a public zone.
                    became: (self.pool.tracks_became()
                        && !matches!(to, ZoneId::Hand(_) | ZoneId::Library(_)))
                    .then_some(*new),
                    mana: None,
                    stack_ability: None,
                    amount: None,
                    object: Some(*old),
                    player: Some(*controller),
                    lki: Some(Lki {
                        id: *old,
                        def: *def,
                        owner: *owner,
                        controller: *controller,
                        zone: ZoneId::Battlefield,
                        power: *power,
                        toughness: *toughness,
                    }),
                })
            }
            (
                Trigger::Cast {
                    by,
                    spell,
                    first_each_turn,
                    second_each_turn,
                    ..
                },
                Event::SpellCast { player, object, .. },
            ) => {
                // "their first/second [spell] each turn": the count so far.
                let nth = || {
                    self.cast_this_turn
                        .iter()
                        .filter(|r| {
                            r.player == *player && def_matches(self, r.def, *player, spell, you)
                        })
                        .count()
                };
                let ok = self.player_rel(*by, you, *player)
                    && self.matches_filter(*object, spell, you, Some(source))
                    && (!*first_each_turn || nth() == 1)
                    && (!*second_each_turn || nth() == 2);
                ok.then(|| TriggerInfo {
                    became: None,
                    // CR 702.40a: the spells cast before it this turn (storm).
                    amount: self
                        .cast_this_turn
                        .iter()
                        .position(|r| r.object == *object)
                        .and_then(|i| u32::try_from(i).ok()),
                    ..seen(Some(*object), Some(*player))
                })
            }
            (
                Trigger::Draws {
                    by,
                    except_first_in_draw_step,
                    second_each_turn,
                },
                Event::Drew {
                    player,
                    object,
                    first_in_draw_step,
                },
            ) => (self.player_rel(*by, you, *player)
                && !(*except_first_in_draw_step && *first_in_draw_step)
                && (!*second_each_turn
                    || self
                        .drawn_this_turn
                        .iter()
                        .filter(|(q, _)| q == player)
                        .count()
                        == 2))
                .then(|| seen(Some(*object), Some(*player))),
            (
                Trigger::Activates { by, loyalty },
                Event::AbilityActivated {
                    player,
                    source: activated,
                    def,
                    ability,
                },
            ) => (self.player_rel(*by, you, *player)
                && (!*loyalty || crate::cast::is_loyalty_ability(self.def(*def), *ability)))
            .then(|| TriggerInfo {
                became: None,
                stack_ability: Some(*ability),
                ..seen(Some(*activated), Some(*player))
            }),
            (Trigger::Discards { by }, Event::Discarded { player, object }) => self
                .player_rel(*by, you, *player)
                .then(|| seen(Some(*object), Some(*player))),
            // CR 603.2b
            (Trigger::BeginningOf { step, whose }, Event::StepBegan { step: now }) => {
                let active = self.turn.active;
                (step_is(*step, *now) && self.player_rel(*whose, you, active))
                    .then(|| seen(None, Some(active)))
            }
            // CR 305.1: playing a land, not putting one onto the battlefield.
            // Prosper, Shadow of the Goblin: where the land or spell came
            // from (CR 305.1, 601.2i); a spell on the stack knows its origin.
            (
                Trigger::Plays {
                    by,
                    lands: true,
                    from,
                    ..
                },
                Event::LandPlayed {
                    player,
                    object,
                    from: Some(zone),
                },
            ) => (self.player_rel(*by, you, *player)
                && (*from == PlayedFrom::NotHand || *zone == ZoneId::Exile))
                .then(|| seen(Some(*object), Some(*player))),
            (
                Trigger::Plays {
                    by,
                    spells: true,
                    from,
                    ..
                },
                Event::SpellCast { player, object, .. },
            ) => (self.player_rel(*by, you, *player)
                && match from {
                    PlayedFrom::Exile => self.exile_casts.contains(object),
                    PlayedFrom::NotHand => !self.cast_from_hand(*object),
                })
            .then(|| seen(Some(*object), Some(*player))),
            (Trigger::PlaysLand { by, other }, Event::LandPlayed { player, object, .. }) => {
                (self.player_rel(*by, you, *player) && !(*other && *object == source))
                    .then(|| seen(Some(*object), Some(*player)))
            }
            (Trigger::Searches { by }, Event::Searched { player, .. }) => self
                .player_rel(*by, you, *player)
                .then(|| seen(None, Some(*player))),
            (
                Trigger::NoncombatDamageToOpponent { by },
                Event::Damage {
                    source: from,
                    target: crate::state::Target::Player(p),
                    amount,
                    combat: false,
                },
            ) if *amount > 0 => {
                let controller = self.obj(*from).map(|o| o.controller);
                (controller.is_some_and(|c| self.player_rel(*by, you, c))
                    && self.player_rel(kiln_cards::ir::PlayerRel::Opponent, you, *p))
                .then_some(TriggerInfo {
                    became: None,
                    object: Some(*from),
                    player: Some(*p),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: Some(*amount),
                })
            }
            // "Whenever ~ deals combat damage to a creature" (CR 510.2): that
            // creature is the triggering object.
            (
                Trigger::DealsCombatDamageToCreature(f),
                Event::Damage {
                    source: from,
                    target: crate::state::Target::Object(hit),
                    amount,
                    combat: true,
                },
            ) if *amount > 0
                && self.is_creature(*hit)
                && (if f.this {
                    *from == source
                } else {
                    self.matches_filter(*from, f, you, Some(source))
                }) =>
            {
                Some(TriggerInfo {
                    became: None,
                    object: Some(*hit),
                    player: None,
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: Some(*amount),
                })
            }
            // "Whenever ~ deals damage" (CR 120.3): any damage event from it.
            (
                Trigger::DealsDamage(f),
                Event::Damage {
                    source: from,
                    amount,
                    ..
                },
            ) if *amount > 0
                && (if f.this {
                    *from == source
                } else {
                    self.matches_filter(*from, f, you, Some(source))
                }) =>
            {
                Some(TriggerInfo {
                    became: None,
                    object: Some(*from),
                    player: None,
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: Some(*amount),
                })
            }
            (Trigger::TurnedFaceUp(f), Event::TurnedFaceUp { object }) => (if f.this {
                *object == source
            } else {
                self.matches_filter(*object, f, you, Some(source))
            })
            .then(|| seen(Some(*object), None)),
            (Trigger::Cycled, Event::Cycled { player, object }) => {
                (*object == source).then(|| seen(Some(*object), Some(*player)))
            }
            // CR 607.2h: "when you do" after "you may exert ~ as it attacks".
            (Trigger::Exerted, Event::Exerted { object }) => {
                (*object == source).then(|| seen(Some(*object), None))
            }
            // CR 702.154a, 607.2h: enlist's "when you do"; the enlisted
            // creature is the triggering object (its power is X).
            (Trigger::Enlisted, Event::Enlisted { object, enlisted }) => {
                (*object == source).then(|| seen(Some(*enlisted), None))
            }
            (Trigger::Explores(f), Event::Explored { object }) => {
                let ok = if f.this {
                    *object == source
                } else {
                    self.matches_filter(*object, f, you, Some(source))
                };
                ok.then(|| seen(Some(*object), None))
            }
            (Trigger::BecomesTapped(f), Event::Tapped { object }) => {
                let ok = if f.this {
                    *object == source
                } else {
                    self.matches_filter(*object, f, you, Some(source))
                };
                ok.then(|| seen(Some(*object), None))
            }
            // Magecraft: a copy of a spell put on the stack (CR 707.10).
            (
                Trigger::Cast {
                    by,
                    spell,
                    or_copy: true,
                    ..
                },
                Event::CopyCreated { object, .. },
            ) => {
                let controller = self.obj(*object).map(|o| o.controller)?;
                (self
                    .stack
                    .iter()
                    .any(|s| s.is_spell() && s.object == *object)
                    && self.player_rel(*by, you, controller)
                    && self.matches_filter(*object, spell, you, Some(source)))
                .then(|| seen(Some(*object), Some(controller)))
            }
            // "whenever enchanted creature deals damage to an opponent"
            // (Curiosity): each damage event from the source, combat or not.
            (
                Trigger::CombatDamageToPlayer {
                    what,
                    to,
                    one_or_more: false,
                    any_damage: true,
                },
                Event::Damage {
                    source: by,
                    target: crate::state::Target::Player(p),
                    ..
                },
            ) => (self.player_rel(*to, you, *p)
                && if what.this {
                    *by == source
                } else {
                    self.matches_filter(*by, what, you, Some(source))
                })
            .then(|| seen(Some(*by), Some(*p))),
            // "deal damage": a noncombat damage event counts on its own.
            (
                Trigger::CombatDamageToPlayer {
                    what,
                    to,
                    one_or_more: true,
                    any_damage: true,
                },
                Event::Damage {
                    source: by,
                    target: crate::state::Target::Player(p),
                    combat: false,
                    ..
                },
            ) => (self.player_rel(*to, you, *p)
                && self.matches_filter(*by, what, you, Some(source)))
            .then(|| seen(Some(*by), Some(*p))),
            // CR 508.3d: the attacking player is the triggering player.
            (Trigger::PlayerAttacks(rel), Event::AttacksDeclared { player, .. }) => self
                .player_rel(*rel, you, *player)
                .then(|| seen(None, Some(*player))),
            (
                Trigger::PlayerAttacksWith { by, with, at_least },
                Event::AttacksDeclared { player, attackers },
            ) => (self.player_rel(*by, you, *player)
                && attackers
                    .iter()
                    .filter(|a| self.matches_filter(**a, with, you, Some(source)))
                    .count()
                    >= *at_least as usize)
                .then(|| seen(None, Some(*player))),
            // Battalion (CR 508.1, 508.3a): ~ and at least N others.
            (Trigger::AttacksWithOthers(n), Event::AttacksDeclared { player, attackers }) => {
                (attackers.contains(&source) && attackers.len() > *n as usize)
                    .then(|| seen(Some(source), Some(*player)))
            }
            // CR 508.3b: once for each player attacked.
            (Trigger::AttacksAPlayer(by), Event::PlayerAttacked { player, attacker }) => self
                .player_rel(*by, you, *attacker)
                .then(|| seen(None, Some(*player))),
            (Trigger::EnchantedPlayerAttacked, Event::PlayerAttacked { player, attacker }) => {
                (self.attached_to(source) == Some(crate::state::Target::Player(*player)))
                    .then(|| seen(None, Some(*attacker)))
            }
            (Trigger::TransformsIntoThis, Event::Transformed { object }) if *object == source => {
                Some(TriggerInfo {
                    became: None,
                    object: Some(*object),
                    player: None,
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: None,
                })
            }
            (Trigger::Sacrifices { by, what }, Event::Sacrificed { object }) => {
                let o = *self.obj(*object)?;
                let controller = o.controller;
                // Its last known information as it's sacrificed ("its mana
                // value", Rakdos, the Muscle; CR 608.2h).
                (self.player_rel(*by, you, controller)
                    && self.matches_filter(*object, what, you, Some(source)))
                .then(|| TriggerInfo {
                    lki: Some(Lki {
                        id: *object,
                        def: o.def,
                        owner: o.owner,
                        controller,
                        zone: o.zone,
                        power: self.power(*object),
                        toughness: self.toughness(*object),
                    }),
                    ..seen(Some(*object), Some(controller))
                })
            }
            (
                Trigger::CombatDamageToPlayer {
                    what,
                    to,
                    one_or_more: true,
                    ..
                },
                Event::CombatDamageBatch { player, sources },
            ) => (self.player_rel(*to, you, *player)
                && sources
                    .iter()
                    .any(|s| self.matches_filter(*s, what, you, Some(source))))
            .then(|| seen(None, Some(*player))),
            (Trigger::AttacksAlone(f), Event::AttackedAlone { object }) => self
                .matches_filter(*object, f, you, Some(source))
                .then(|| seen(Some(*object), None)),
            (Trigger::Blocks(f), Event::BlockerDeclared { blocker, attacker }) => {
                let ok = if f.this {
                    *blocker == source
                } else {
                    self.matches_filter(*blocker, f, you, Some(source))
                };
                // "Whenever ~ blocks": the creature it blocks; "whenever a
                // creature you control blocks": that blocking creature.
                ok.then(|| seen(Some(if f.this { *attacker } else { *blocker }), None))
            }
            (Trigger::AttacksUnblocked(f), Event::Unblocked { attacker }) => {
                let ok = if f.this {
                    *attacker == source
                } else {
                    self.matches_filter(*attacker, f, you, Some(source))
                };
                ok.then(|| seen(Some(*attacker), None))
            }
            (Trigger::BecomesBlocked(f), Event::BlockerDeclared { attacker, .. }) => {
                let first = self
                    .combat
                    .as_ref()
                    .is_some_and(|c| c.blocks.iter().filter(|(_, a)| a == attacker).count() == 1);
                let ok = if f.this {
                    *attacker == source
                } else {
                    self.matches_filter(*attacker, f, you, Some(source))
                };
                (first && ok).then(|| seen(Some(*attacker), None))
            }
            (Trigger::BecomesBlockedBy(f), Event::BlockerDeclared { blocker, attacker }) => {
                (*attacker == source && self.matches_filter(*blocker, f, you, Some(source)))
                    .then(|| seen(Some(*blocker), None))
            }
            // The Ring (CR 701.54c): the blocker is the triggering object.
            (
                Trigger::AttackerBlockedBy {
                    attacker: af,
                    blocker: bf,
                },
                Event::BlockerDeclared { blocker, attacker },
            ) => (self.matches_filter(*attacker, af, you, Some(source))
                && self.matches_filter(*blocker, bf, you, Some(source)))
            // "Whenever ~ blocks a creature, … that creature": the attacker.
            .then(|| seen(Some(if bf.this { *attacker } else { *blocker }), None)),
            // CR 701.54d.
            (Trigger::RingTemptsYou, Event::RingTempted { player, .. }) => {
                (*player == you).then(|| seen(None, Some(*player)))
            }
            (Trigger::Attacks(f), Event::AttackerDeclared { object, defending }) => {
                let ok = if f.this {
                    *object == source
                } else {
                    self.matches_filter(*object, f, you, Some(source))
                };
                ok.then(|| seen(Some(*object), Some(*defending)))
            }
            (
                Trigger::DealsCombatDamageToPlayer(f),
                Event::Damage {
                    source: by,
                    target: crate::state::Target::Player(p),
                    combat: true,
                    amount,
                },
            ) => {
                let ok = if f.this {
                    *by == source
                } else {
                    self.matches_filter(*by, f, you, Some(source))
                };
                // "that many" is the damage dealt (Etali, Primal Sickness).
                ok.then(|| TriggerInfo {
                    amount: Some(*amount),
                    ..seen(Some(*by), Some(*p))
                })
            }
            (
                Trigger::DealsCombatDamageToPlayerOrPlaneswalker(f),
                Event::Damage {
                    source: by,
                    target,
                    combat: true,
                    ..
                },
            ) => {
                let player = match target {
                    crate::state::Target::Player(p) => Some(*p),
                    crate::state::Target::Object(o)
                        if self
                            .chars(*o)
                            .is_some_and(|c| c.is(kiln_types::CardType::Planeswalker)) =>
                    {
                        self.obj(*o).map(|x| x.controller)
                    }
                    _ => None,
                }?;
                let ok = if f.this {
                    *by == source
                } else {
                    self.matches_filter(*by, f, you, Some(source))
                };
                ok.then(|| seen(Some(*by), Some(player)))
            }
            // CR 714.2b: chapter N when lore counters take this Saga from below N to N or more.
            (
                Trigger::Chapter(n),
                Event::CountersPut {
                    object,
                    counter: kiln_cards::ir::CounterKind::Lore,
                    amount,
                },
            ) if *object == source => {
                let after = self.counters_on(source, kiln_cards::ir::CounterKind::Lore);
                let before = after.saturating_sub(*amount);
                (before < *n && after >= *n).then(|| seen(Some(source), None))
            }
            // CR 510.2: combat damage to a named player.
            (
                Trigger::CombatDamageToPlayer {
                    what,
                    to,
                    one_or_more: false,
                    ..
                },
                Event::Damage {
                    source: by,
                    target: crate::state::Target::Player(p),
                    combat: true,
                    amount,
                },
            ) => (self.player_rel(*to, you, *p)
                && if what.this {
                    *by == source
                } else {
                    self.matches_filter(*by, what, you, Some(source))
                })
            // "that much damage" is the damage dealt (Hydra Omnivore).
            .then(|| TriggerInfo {
                amount: Some(*amount),
                ..seen(Some(*by), Some(*p))
            }),
            // CR 716.2a: this Class's level became N.
            (Trigger::BecomesClassLevel(n), Event::ClassLevel { object, level })
                if *object == source && level == n =>
            {
                Some(seen(Some(source), None))
            }
            (Trigger::BecomesMonstrous, Event::BecameMonstrous { object }) if *object == source => {
                Some(seen(Some(source), None))
            }
            (Trigger::Exploits, Event::Exploited { object, .. }) if *object == source => {
                Some(seen(Some(source), None))
            }
            // CR 702.63a: the last counter of a kind came off this.
            (
                Trigger::LastCounterRemoved(k),
                Event::CountersRemoved {
                    object, counter, ..
                },
            ) if *object == source && counter == k && self.counters_on(source, *k) == 0 => {
                Some(seen(Some(source), None))
            }
            // CR 120.3: a permanent is dealt damage.
            (
                Trigger::DealtDamage(f),
                Event::Damage {
                    target: crate::state::Target::Object(hit),
                    amount,
                    ..
                },
            ) if *amount > 0 => {
                self.matches_filter(*hit, f, you, Some(source))
                    .then_some(TriggerInfo {
                        became: None,
                        object: Some(*hit),
                        player: None,
                        lki: None,
                        mana: None,
                        stack_ability: None,
                        amount: Some(*amount),
                    })
            }
            // CR 605.1b
            (
                Trigger::TapsForMana { by, what },
                Event::TappedForMana {
                    player,
                    source: tapped,
                    produced,
                },
            ) => (self.player_rel(*by, you, *player)
                && self.matches_filter(*tapped, what, you, Some(source)))
            .then_some(TriggerInfo {
                became: None,
                object: Some(*tapped),
                player: Some(*player),
                lki: None,
                mana: Some(*produced),
                stack_ability: None,
                amount: None,
            }),
            // "Whenever you create a token" (CR 111.1): each token.
            // CR 122.6: one or more counters of the kind put on this object.
            (
                Trigger::CountersPutOnThis(k),
                Event::CountersPut {
                    object,
                    counter,
                    amount,
                },
            ) if *object == source && counter == k && *amount > 0 => Some(seen(Some(source), None)),
            (Trigger::CommitsCrime { by }, Event::CommittedCrime { player }) => {
                self.player_rel(*by, you, *player).then_some(TriggerInfo {
                    became: None,
                    object: None,
                    player: Some(*player),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: None,
                })
            }
            (Trigger::WinsCoinFlip { by }, Event::CoinFlipped { player, won: true }) => {
                self.player_rel(*by, you, *player).then_some(TriggerInfo {
                    became: None,
                    object: None,
                    player: Some(*player),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: None,
                })
            }
            (Trigger::CreatesToken { by }, Event::TokenCreated { player, object, .. }) => {
                self.player_rel(*by, you, *player).then_some(TriggerInfo {
                    became: None,
                    object: Some(*object),
                    player: Some(*player),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: None,
                })
            }
            // CR 119.9, 119.3
            (Trigger::GainsLife { by }, Event::LifeGained { player, amount })
            | (Trigger::LosesLife { by, .. }, Event::LifeLost { player, amount }) => {
                let kind_ok = matches!(
                    (trigger, e),
                    (Trigger::GainsLife { .. }, Event::LifeGained { .. })
                        | (Trigger::LosesLife { .. }, Event::LifeLost { .. })
                );
                (kind_ok && self.player_rel(*by, you, *player)).then_some(TriggerInfo {
                    became: None,
                    object: None,
                    player: Some(*player),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: Some(*amount),
                })
            }
            // CR 702.21a
            (
                Trigger::BecomesTarget {
                    by,
                    what,
                    spell_only,
                },
                Event::BecameTarget {
                    target,
                    source: by_source,
                    ability,
                    controller,
                },
            ) => {
                // "of a spell": `ability` is None for a spell (CR 115.1).
                let ok = (!*spell_only || ability.is_none())
                    && self.player_rel(*by, you, *controller)
                    && if what.this {
                        *target == source
                    } else {
                        self.matches_filter(*target, what, you, Some(source))
                    };
                ok.then_some(TriggerInfo {
                    became: None,
                    object: Some(*by_source),
                    player: Some(*controller),
                    lki: None,
                    mana: None,
                    stack_ability: *ability,
                    amount: None,
                })
            }
            _ => None,
        }
    }

    /// Starts a batch of permanents leaving the battlefield simultaneously
    /// (CR 603.10a). Only matters when something can trigger.
    pub(crate) fn begin_leaving(&mut self, ids: &[ObjectId]) {
        if !self.pool.has_triggers() {
            return;
        }
        self.batch_fired.clear();
        self.leaving_batch = ids
            .iter()
            .filter_map(|id| {
                let o = self.obj(*id)?;
                (o.zone == ZoneId::Battlefield).then_some((*id, o.def, o.controller))
            })
            .collect();
    }

    /// Records the leaves-the-battlefield triggered abilities effects gave
    /// `id` (not its own, `own`'s), as it leaves the battlefield: they look
    /// back like printed ones (CR 603.10a). Earlier records outside the
    /// current batch are dropped.
    pub(crate) fn snapshot_leave_grants(&mut self, id: ObjectId, own: DefId) {
        if !self.leave_grants.is_empty() {
            let batch = &self.leaving_batch;
            self.leave_grants
                .retain(|(x, _)| batch.iter().any(|(b, _, _)| b == x));
        }
        if !self.pool.has_triggers() {
            return;
        }
        let grants: SmallVec<[AbilityRef; 2]> = self
            .triggered_of(id)
            .into_iter()
            .filter(|(r, t)| {
                r.def != own
                    && matches!(
                        t.trigger,
                        Trigger::Dies(_)
                            | Trigger::LeavesBattlefield(_)
                            | Trigger::Exiled(_)
                            | Trigger::AnyOf(_)
                    )
            })
            .map(|(r, _)| r)
            .collect();
        self.leave_grants
            .extend(grants.into_iter().map(|r| (id, r)));
    }

    pub(crate) fn end_leaving(&mut self) {
        self.leaving_batch.clear();
        if self.move_batch == 0 {
            self.batch_fired.clear();
        }
    }

    /// Starts a batch of cards moving simultaneously outside the
    /// battlefield (a mill, a discard, picked cards put somewhere): "one or
    /// more" triggers fire once for it (CR 603.2c). Batches nest.
    pub(crate) fn begin_moving(&mut self) {
        if self.move_batch == 0 && self.leaving_batch.is_empty() {
            self.batch_fired.clear();
        }
        self.move_batch += 1;
    }

    pub(crate) fn end_moving(&mut self) {
        self.move_batch = self.move_batch.saturating_sub(1);
        if self.move_batch == 0 && self.leaving_batch.is_empty() {
            self.batch_fired.clear();
        }
    }

    // ---- putting triggers on the stack (CR 603.3) --------------------------

    pub(crate) fn stack_triggers_step(&mut self, mut t: StackTriggersTask) {
        if !t.started {
            self.flush_life_batch();
        }
        if !t.started {
            self.check_state_triggers();
        }
        // CR 800.4d: abilities controlled by players who left don't go on the stack.
        self.pending_triggers
            .retain(|p| self.players[p.controller.0 as usize].in_game());
        if self.pending_triggers.is_empty() {
            return;
        }
        if !t.started {
            t.started = true;
            t.order = self.turn_order_from(self.turn.active);
            t.next = 0;
        }
        let Some(&p) = t.order.get(usize::from(t.next)) else {
            // Abilities that triggered while these went on the stack go next (CR 603.3b).
            self.tasks
                .push(Task::StackTriggers(StackTriggersTask::new()));
            return;
        };
        let mine: Vec<usize> = self
            .pending_triggers
            .iter()
            .enumerate()
            .filter(|(_, x)| x.controller == p)
            .map(|(i, _)| i)
            .collect();
        match mine.as_slice() {
            [] => {
                t.next += 1;
                self.tasks.push(Task::StackTriggers(t));
            }
            [only] => {
                let only = *only;
                self.tasks.push(Task::StackTriggers(t));
                self.put_trigger(only);
            }
            _ => {
                let triggers = mine
                    .iter()
                    .map(|i| {
                        let x = &self.pending_triggers[*i];
                        (x.source, x.source_def, x.ability)
                    })
                    .collect();
                self.tasks.push(Task::StackTriggers(t));
                self.decide(p, DecisionKind::OrderTriggers { triggers }, "603.3b");
            }
        }
    }

    /// The player picked which of their triggers goes on the stack next.
    pub(crate) fn stack_triggers_answer(&mut self, t: StackTriggersTask, option: usize) {
        let p = t.order[usize::from(t.next)];
        let index = self
            .pending_triggers
            .iter()
            .enumerate()
            .filter(|(_, x)| x.controller == p)
            .nth(option)
            .map(|(i, _)| i);
        self.tasks.push(Task::StackTriggers(t));
        if let Some(i) = index {
            self.put_trigger(i);
        }
    }

    /// Puts pending trigger `i` on the stack; targets are chosen through the
    /// cast procedure (CR 603.3d). One with an unsatisfiable target is removed.
    fn put_trigger(&mut self, i: usize) {
        let pt = self.pending_triggers.remove(i);
        if let Some(d) = pt.delayed {
            // Delayed triggers have no targets of their own (M4 limitation).
            let mut item =
                StackItem::new(pt.source, pt.source_def, Some(pt.ability), pt.controller);
            item.trigger = Some(pt.info);
            item.delayed = Some(d);
            self.stack.push(item);
            return;
        }
        let Some(Ability::Triggered(ta)) = self
            .def(pt.source_def)
            .abilities
            .get(usize::from(pt.ability))
        else {
            return;
        };
        let src = self.def(pt.source_def);
        // CR 107.3m: "when this enters" uses the X the spell was cast with.
        let x = if matches!(&ta.trigger, kiln_cards::ir::Trigger::Enters(f) if f.this) {
            self.entered_x
                .iter()
                .find(|(id, _)| *id == pt.source)
                .map_or(0, |(_, x)| *x)
        } else {
            0
        };
        // CR 107.3c, 603.3d: "return up to X target …, where X is the number
        // of opponents you have" (Rot Hulk): X is defined by the text, so it's
        // known as the targets are chosen.
        let x = match &ta.effect {
            kiln_cards::ir::Effect::WithX { x: q, .. } if ta.targets.iter().any(|s| s.count_x) => {
                let ctx = trigger_ctx(pt.source_def, pt.ability, pt.source, pt.controller, pt.info);
                self.amount(&ctx, q)
            }
            _ => x,
        };
        // CR 603.3c: a modal one needs enough modes with legal targets.
        let modal = match &ta.effect {
            kiln_cards::ir::Effect::Modal { min, .. } => Some((*min).max(1) as usize),
            _ => None,
        };
        let satisfiable = match modal {
            Some(min) => {
                self.ok_modes(src, Some(pt.ability), pt.controller, Some(pt.source))
                    .len()
                    >= min
            }
            None => ta.targets.iter().all(|s| {
                s.up_to.is_some()
                    || self
                        .legal_targets(&s.what, pt.controller, Some(pt.source), Some(src))
                        .iter()
                        .any(|t| {
                            self.within_x(&s.what, *t, x)
                                && match (&s.what, t) {
                                    (
                                        kiln_cards::ir::TargetKind::Object(f),
                                        crate::state::Target::Object(id),
                                    ) => {
                                        // "another target": not the card the
                                        // source became (CR 400.7e). This
                                        // trigger is neither pending nor on
                                        // the stack yet, so the target check
                                        // can't find that card by itself.
                                        !(f.other && pt.info.became == Some(*id))
                                            && self.controlled_by_named(
                                                *id,
                                                f,
                                                Some(pt.source),
                                                pt.info.player,
                                            )
                                    }
                                    _ => true,
                                }
                        })
            }),
        };
        if !satisfiable {
            self.log(Event::TriggerRemoved {
                source: pt.source,
                def: pt.source_def,
                ability: pt.ability,
            });
            return;
        }
        let mut item = StackItem::new(pt.source, pt.source_def, Some(pt.ability), pt.controller);
        item.trigger = Some(pt.info);
        item.x = x;
        item.x_announced.0 = true;
        self.stack.push(item);
        self.tasks.push(Task::Cast(CastTask {
            spell: pt.source,
            caster: pt.controller,
            stage: if modal.is_some() {
                CastStage::Modes
            } else {
                CastStage::Targets
            },
            index: 0,
        }));
    }
}

/// The resolution context of a triggered ability.
pub(crate) fn trigger_ctx(
    def: DefId,
    ability: u8,
    source: ObjectId,
    controller: PlayerId,
    info: TriggerInfo,
) -> EffectCtx {
    let mut ctx = EffectCtx::new(AbilityRef { def, ability }, source, controller);
    ctx.triggering_object = info.object;
    ctx.triggering_player = info.player;
    ctx.triggering_mana = info.mana;
    ctx.triggering_ability = info.stack_ability;
    ctx.triggering_amount = info.amount;
    if let Some(l) = info.lki {
        ctx.lki.push(l);
    }
    if let Some(new) = info.became {
        ctx.remembered
            .push(("became".into(), smallvec::SmallVec::from_slice(&[new])));
    }
    ctx
}
