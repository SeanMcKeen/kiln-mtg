//! State-based actions (CR 704, `docs/03 Architecture/Subsystems/State-Based Actions.md`).
//!
//! Checked whenever a player would receive priority (CR 117.5, 704.3). All
//! applicable actions are performed simultaneously as one event, then the
//! check repeats. The legend rule's choice (CR 704.5j) is a decision made
//! before the batch is performed.

use std::collections::BTreeMap;

use kiln_types::{ObjectId, PlayerId};
use serde::{Deserialize, Serialize};

use kiln_cards::ir::CounterKind;

use crate::card::Keywords;
use crate::decision::DecisionKind;
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::state::{LossReason, ZoneId};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub(crate) struct SbaTask {
    started: bool,
    /// Legend-rule groups still to decide: (controller, same-name legendary permanents).
    groups: Vec<(PlayerId, Vec<ObjectId>)>,
    /// Legendary permanents chosen to stay.
    kept: Vec<ObjectId>,
}

/// Non-choice SBAs found by one check.
struct SbaChecks {
    /// Players who lose (CR 704.5a–c).
    losers: Vec<(PlayerId, LossReason)>,
    /// Creatures to put into the graveyard; `true` = destroyed (CR 704.5g–h) rather than put (CR 704.5f).
    dying: Vec<(ObjectId, bool)>,
    /// Tokens outside the battlefield (CR 704.5d).
    tokens: Vec<ObjectId>,
    /// Permanents with both +1/+1 and -1/-1 counters, and the pairs to remove (CR 704.5q).
    pairs: Vec<(ObjectId, u32)>,
    /// Auras attached illegally or not attached (CR 704.5m).
    auras: Vec<ObjectId>,
    /// Equipment and other objects to unattach (CR 704.5n, 704.5p).
    unattach: Vec<ObjectId>,
    /// Sagas whose controllers sacrifice them (CR 704.5s, 714.4).
    sagas: Vec<ObjectId>,
}

impl SbaChecks {
    fn any(&self) -> bool {
        !self.losers.is_empty()
            || !self.dying.is_empty()
            || !self.tokens.is_empty()
            || !self.pairs.is_empty()
            || !self.auras.is_empty()
            || !self.unattach.is_empty()
            || !self.sagas.is_empty()
    }
}

impl Game {
    /// CR 704.5j: groups of two or more legendary permanents with the same name and controller.
    fn legend_groups(&self) -> Vec<(PlayerId, Vec<ObjectId>)> {
        if !self.legend_rule_applies() {
            return Vec::new();
        }
        let mut by: BTreeMap<(PlayerId, &str), Vec<ObjectId>> = BTreeMap::new();
        for &id in &self.battlefield {
            // CR 613: name and supertypes after the layers (a copy, CR 707.2).
            let (def, controller) = if self.layers_live() {
                let Some(c) = self.chars(id) else { continue };
                if !c
                    .type_line()
                    .has_supertype(kiln_types::Supertype::Legendary)
                {
                    continue;
                }
                (self.def(c.name_def()), c.controller())
            } else {
                let Some(o) = self.obj(id) else { continue };
                let d = self.def(o.def);
                if !d.is_legendary() {
                    continue;
                }
                (d, o.controller)
            };
            by.entry((controller, def.name.as_str()))
                .or_default()
                .push(id);
        }
        by.into_iter()
            .filter(|(_, v)| v.len() > 1)
            .map(|((p, _), v)| (p, v))
            .collect()
    }

    /// Non-choice SBAs that apply now.
    fn sba_checks(&self) -> SbaChecks {
        let mut losers = Vec::new();
        // A player who can't lose isn't a candidate, so the check settles.
        for p in self
            .players
            .iter()
            .filter(|p| p.in_game() && self.can_lose(p.id))
        {
            if p.life <= 0 {
                losers.push((p.id, LossReason::ZeroLife)); // CR 704.5a
            } else if p.drew_from_empty {
                losers.push((p.id, LossReason::DrewFromEmptyLibrary)); // CR 704.5b
            } else if p.poison >= 10 {
                losers.push((p.id, LossReason::Poison)); // CR 704.5c
            }
        }
        // CR 704.6c: 21 or more combat damage from one commander.
        if !self.cmd.is_empty() {
            for p in self.commander_damage_losers() {
                if self.in_game(p) && self.can_lose(p) && !losers.iter().any(|(q, _)| *q == p) {
                    losers.push((p, LossReason::CommanderDamage));
                }
            }
        }
        let mut dying = Vec::new();
        for &id in &self.battlefield {
            if !self.is_creature(id) {
                continue;
            }
            let Some(o) = self.obj(id) else { continue };
            let t = self.toughness(id);
            if t <= 0 {
                dying.push((id, false)); // CR 704.5f: put into the graveyard, not destroyed
            } else if (i64::from(o.damage) >= i64::from(t) || o.deathtouch_damage)
                && !self.keywords(id).has(Keywords::INDESTRUCTIBLE)
            {
                // CR 704.5g, 704.5h: destroyed; indestructible ignores these (CR 702.12b).
                dying.push((id, true));
            }
        }
        // CR 704.5i: a planeswalker with 0 loyalty goes to its owner's graveyard.
        for &id in &self.battlefield {
            if self
                .chars(id)
                .is_some_and(|c| c.is(kiln_types::CardType::Planeswalker))
                && self.counters_on(id, CounterKind::Loyalty) == 0
            {
                dying.push((id, false));
            }
        }
        // CR 704.5v: a battle with defense 0 that isn't the source of a
        // triggered ability waiting to resolve; CR 704.5w-x: one with no
        // possible protector.
        for &id in &self.battlefield {
            let Some(c) = self.chars(id) else { continue };
            if !c.is(kiln_types::CardType::Battle) {
                continue;
            }
            let waiting = self.pending_triggers.iter().any(|t| t.source == id)
                || self
                    .stack
                    .iter()
                    .any(|s| s.object == id && s.trigger.is_some());
            let defeated = self.counters_on(id, CounterKind::Defense) == 0 && !waiting;
            let unprotected = self.battle_needs_protector(id)
                && self.siege_protector_options(c.controller()).is_empty();
            if defeated || unprotected {
                dying.push((id, false));
            }
        }
        let (auras, unattach) = if self.attachments.is_empty() && !self.pool.has_auras() {
            (Vec::new(), Vec::new())
        } else {
            self.attachment_sbas()
        };
        SbaChecks {
            losers,
            dying,
            tokens: self.tokens_off_battlefield(),
            pairs: self.counter_pairs(),
            auras,
            unattach,
            sagas: self.finished_sagas(),
        }
    }

    /// CR 704.5s, 714.4: Sagas with lore counters at or past their final
    /// chapter that aren't the source of a chapter ability waiting to resolve.
    fn finished_sagas(&self) -> Vec<ObjectId> {
        self.battlefield
            .iter()
            .copied()
            .filter(|&id| {
                let Some(c) = self.chars(id) else {
                    return false;
                };
                if !c.type_line().has_subtype("Saga") {
                    return false;
                }
                let Some(last) = self.def(c.def_id()).final_chapter() else {
                    return false;
                };
                let chapter_waiting = self.pending_triggers.iter().any(|t| t.source == id)
                    || self
                        .stack
                        .iter()
                        .any(|s| s.object == id && s.trigger.is_some());
                self.counters_on(id, CounterKind::Lore) >= last && !chapter_waiting
            })
            .collect()
    }

    /// CR 704.5w-x: a battle whose protector isn't in the game or is its
    /// controller (and nothing is attacking it).
    pub(crate) fn battle_needs_protector(&self, id: ObjectId) -> bool {
        let Some(controller) = self.obj(id).map(|o| o.controller) else {
            return false;
        };
        let attacked = self
            .combat
            .as_ref()
            .is_some_and(|c| c.attackers.iter().any(|a| a.planeswalker == Some(id)));
        !attacked
            && self
                .protector(id)
                .is_none_or(|q| q == controller || !self.in_game(q))
    }

    /// Battles needing a new protector with a choice among opponents.
    fn protector_choices(&self) -> Vec<(ObjectId, PlayerId, Vec<PlayerId>)> {
        self.battlefield
            .iter()
            .copied()
            .filter(|id| {
                self.chars(*id)
                    .is_some_and(|c| c.is(kiln_types::CardType::Battle))
                    && self.battle_needs_protector(*id)
            })
            .filter_map(|id| {
                let c = self.obj(id)?.controller;
                let opts = self.siege_protector_options(c);
                (!opts.is_empty()).then_some((id, c, opts))
            })
            .collect()
    }

    /// Whether any SBA would be performed now (used by cleanup, CR 514.3a).
    /// Cards exiled until a permanent that has since left the battlefield
    /// leaves it (CR 610.3a), with their owners.
    fn exiled_returns_due(&self) -> Vec<(ObjectId, PlayerId)> {
        self.exiled_until
            .iter()
            .filter(|(s, _)| !self.on_battlefield(*s))
            .filter_map(|(_, c)| {
                self.obj(*c)
                    .filter(|o| o.zone == ZoneId::Exile)
                    .map(|o| (*c, o.owner))
            })
            .collect()
    }

    /// CR 731.2: as the untap step's second part, day becomes night if the
    /// previous turn's active player cast no spells that turn, and night
    /// becomes day if they cast two or more.
    pub(crate) fn day_night_check(&mut self) {
        let Some(d) = self.day_night else {
            return;
        };
        let cast = self
            .last_active
            .and_then(|p| self.cast_last_turn.iter().find(|(q, _)| *q == p))
            .map_or(0, |x| x.1);
        if d && cast == 0 {
            self.day_night = Some(false);
        } else if !d && cast >= 2 {
            self.day_night = Some(true);
        }
        self.day_night_sync();
    }

    /// CR 702.145c-d, f-g: with a daybound permanent and neither, it becomes
    /// day; with only nightbound ones, night. Then daybound front faces at
    /// night and nightbound back faces by day transform, at once.
    pub(crate) fn day_night_sync(&mut self) {
        use kiln_cards::ir::Keyword as K;
        let has = |g: &Self, id: ObjectId, k: &K| g.has_keyword_ability(id, k);
        let field: Vec<ObjectId> = self.battlefield.clone();
        if self.day_night.is_none() {
            if field.iter().any(|id| has(self, *id, &K::Daybound)) {
                self.day_night = Some(true);
            } else if field.iter().any(|id| has(self, *id, &K::Nightbound)) {
                self.day_night = Some(false);
            }
        }
        let Some(day) = self.day_night else {
            return;
        };
        let mut changed = false;
        for id in field {
            let flip = if day {
                has(self, id, &K::Nightbound)
            } else {
                has(self, id, &K::Daybound)
            };
            let Some(def) = self.obj(id).map(|o| o.def) else {
                continue;
            };
            let d = self.def(def);
            let to = if day { d.front } else { d.back };
            if flip
                && let Some(to) = to
                && let Some(o) = self.objects.get_mut(id)
            {
                // CR 712.18: the same object.
                o.def = to;
                changed = true;
            }
        }
        if changed {
            self.bump_layers();
        }
    }

    pub(crate) fn has_daybound(&self, def: crate::card::DefId) -> bool {
        self.def(def)
            .abilities
            .contains(&kiln_cards::ir::Ability::Keyword(
                kiln_cards::ir::Keyword::Daybound,
            ))
    }

    pub(crate) fn sba_pending(&self) -> bool {
        if self.stale_attached_control() {
            return true;
        }
        (!self.exiled_until.is_empty() && !self.exiled_returns_due().is_empty())
            || self.sba_checks().any()
            || !self.legend_groups().is_empty()
            || !self.protector_choices().is_empty()
            || self.commander_offer_pending()
            || self.city_blessing_due(None).is_some()
            || self.speed_due().is_some()
            || (!self.ring_bearer.is_empty() && !self.lost_ring_bearers().is_empty())
    }

    pub(crate) fn sba_step(&mut self, mut t: SbaTask) {
        // CR 702.131b: ascend gives the city's blessing for good.
        while let Some(p) = self.city_blessing_due(None) {
            self.city_blessed.push(p);
            self.city_blessed.sort();
            self.bump_layers();
        }
        // CR 701.54a: a Ring-bearer that left, or that another player
        // gained control of, isn't one again if it comes back.
        if !self.ring_bearer.is_empty() {
            let lost = self.lost_ring_bearers();
            if !lost.is_empty() {
                self.ring_bearer.retain(|(p, _)| !lost.contains(p));
                self.bump_layers();
            }
        }
        // CR 704.5z: start your engines! gives a player with no speed 1.
        while let Some(p) = self.speed_due() {
            self.set_speed(p, 1);
        }
        if self.pool.has_day_night() {
            self.day_night_sync();
        }
        // An Aura's control effect ends once it isn't attached (Steal Enchantment).
        self.end_stale_attached_control();
        // CR 610.3a: cards exiled "until this leaves the battlefield" return
        // under their owners' control once it has (after the event that
        // moved it, before anything else happens). Their as-enters choices
        // are asked as they're put onto the battlefield (CR 614.12).
        if !self.exiled_until.is_empty() {
            let due = self.exiled_returns_due();
            let gone: Vec<ObjectId> = self
                .exiled_until
                .iter()
                .filter(|(s, _)| !self.on_battlefield(*s))
                .map(|(s, _)| *s)
                .collect();
            self.exiled_until.retain(|(s, _)| !gone.contains(s));
            if !due.is_empty() {
                self.tasks.push(Task::Sba(t));
                for (card, owner) in due.into_iter().rev() {
                    let Some(def) = self.obj(card).map(|o| o.def) else {
                        continue;
                    };
                    let ctx = crate::effects::EffectCtx::new(
                        crate::effects::AbilityRef { def, ability: 0 },
                        card,
                        owner,
                    );
                    self.tasks
                        .push(Task::Effect(Box::new(crate::effects::EffectTask {
                            ctx,
                            frames: vec![crate::effects::Frame::Place {
                                ids: vec![card],
                                to: kiln_cards::ir::Destination::Battlefield,
                                who: owner,
                            }],
                        })));
                }
                return;
            }
        }
        if !t.started {
            t.started = true;
            t.groups = self.legend_groups();
            self.begin_commander_offers();
        }
        if let Some((p, candidates)) = t.groups.first().cloned() {
            self.tasks.push(Task::Sba(t));
            self.decide(p, DecisionKind::LegendRule { candidates }, "704.5j");
            return;
        }
        // CR 704.5w-x: the controller chooses a battle's new protector.
        if let Some((source, p, players)) = self.protector_choices().into_iter().next() {
            self.tasks.push(Task::Sba(t));
            self.decide(p, DecisionKind::ChoosePlayer { source, players }, "704.5w");
            return;
        }
        // CR 903.9a: the owner may put the commander into the command zone.
        if let Some((p, kind)) = self.next_commander_offer() {
            self.tasks.push(Task::Sba(t));
            self.decide(p, kind, "903.9a");
            return;
        }
        let to_command = self.take_accepted_offers();
        // Perform everything simultaneously (CR 704.3).
        let checks = self.sba_checks();
        let mut legend_out: Vec<ObjectId> = Vec::new();
        for (_, group) in self.legend_groups() {
            legend_out.extend(group.into_iter().filter(|id| !t.kept.contains(id)));
        }
        let performed = checks.any() || !legend_out.is_empty() || !to_command.is_empty();
        let SbaChecks {
            losers,
            mut dying,
            tokens,
            pairs,
            auras,
            unattach,
            sagas,
        } = checks;
        for id in unattach {
            self.unattach(id);
        }
        // CR 702.103f: a bestowed Aura that's unattached or attached
        // illegally becomes the enchantment creature it is, not put into a
        // graveyard.
        let mut auras = auras;
        auras.retain(|&id| {
            let Some(card) = self.obj(id).and_then(|o| self.def(o.def).bestow_of) else {
                return true;
            };
            self.unattach(id);
            if let Some(o) = self.objects.get_mut(id) {
                o.def = card;
            }
            self.bump_layers();
            false
        });
        for id in to_command {
            self.move_object(id, ZoneId::Command, true);
        }
        // CR 704.5b looks at draws since the last check.
        for p in &mut self.players {
            p.drew_from_empty = false;
        }
        for id in tokens {
            self.cease_to_exist(id);
        }
        for (id, n) in pairs {
            self.remove_counters(id, CounterKind::PlusOne, n);
            self.remove_counters(id, CounterKind::MinusOne, n);
        }
        for id in sagas {
            if let Some(owner) = self.obj(id).map(|o| o.owner) {
                self.log(Event::Sacrificed { object: id });
                self.move_object(id, ZoneId::Graveyard(owner), true);
            }
        }
        // CR 701.19a: a regeneration shield replaces destruction by lethal damage.
        if !self.regen_shields.is_empty() {
            let mut kept = Vec::with_capacity(dying.len());
            for (id, destroyed) in dying {
                if destroyed && self.try_regenerate(id) {
                    continue;
                }
                kept.push((id, destroyed));
            }
            dying = kept;
        }
        // Everything this check puts into graveyards leaves at once (CR 704.3, 603.10a).
        let mut leaving: Vec<ObjectId> = dying.iter().map(|(id, _)| *id).collect();
        leaving.extend(legend_out.iter().copied());
        leaving.extend(auras.iter().copied());
        self.begin_leaving(&leaving);
        // CR 704.3: they die at once, so a replacement from a permanent dying
        // with them still applies (Incendiary Oracle and the creature it
        // damaged; CR 614.1a). Their destinations are found before any moves.
        let exiled_together: Vec<ObjectId> = if self.pool.has_zone_replacements() && dying.len() > 1
        {
            dying
                .iter()
                .filter_map(|&(id, _)| {
                    let owner = self.obj(id)?.owner;
                    (!self.exile_if_dies.contains(&id)
                        && self.zone_replacement(id, ZoneId::Battlefield, ZoneId::Graveyard(owner))
                            == ZoneId::Exile)
                        .then_some(id)
                })
                .collect()
        } else {
            Vec::new()
        };
        self.exile_if_dies.extend(exiled_together.iter().copied());
        for (id, destroyed) in dying {
            let Some(owner) = self.obj(id).map(|o| o.owner) else {
                continue;
            };
            if destroyed {
                self.log(Event::Destroyed { object: id });
            }
            self.move_object(id, ZoneId::Graveyard(owner), true);
        }
        if !exiled_together.is_empty() {
            self.exile_if_dies.retain(|x| !exiled_together.contains(x));
        }
        for id in legend_out.into_iter().chain(auras) {
            if let Some(owner) = self.obj(id).map(|o| o.owner) {
                self.move_object(id, ZoneId::Graveyard(owner), true);
            }
        }
        for &id in &self.battlefield.clone() {
            if let Some(o) = self.objects.get_mut(id) {
                o.deathtouch_damage = false;
            }
        }
        self.end_leaving();
        if !losers.is_empty() {
            self.players_lose(&losers);
        }
        if performed && self.result.is_none() {
            // CR 704.3: check again.
            self.tasks.push(Task::Sba(SbaTask::default()));
        }
    }

    pub(crate) fn sba_answer(&mut self, mut t: SbaTask, keep: ObjectId) {
        t.kept.push(keep);
        t.groups.remove(0);
        self.tasks.push(Task::Sba(t));
    }
}
