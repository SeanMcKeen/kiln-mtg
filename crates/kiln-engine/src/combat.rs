//! Combat (CR 506–511, `docs/03 Architecture/Subsystems/Combat.md`).
//!
//! Declarations are factored one creature at a time (R1). Blocks stay
//! constraint-aware for menace (M2 plan, D8). Damage is assigned one point at
//! a time when the controller has a real choice (CR 510.1c, 702.19b).

use kiln_types::{ObjectId, PlayerId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::Keywords;
use crate::decision::{DamageRecipient, DecisionKind};
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::state::{Attacker, Target, ZoneId};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct AttackTask {
    candidates: Vec<ObjectId>,
    next: usize,
    declared: Vec<(ObjectId, PlayerId, Option<ObjectId>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct BlockTask {
    defenders: SmallVec<[PlayerId; 8]>,
    defender: usize,
    candidates: Vec<ObjectId>,
    next: usize,
    started: bool,
    /// `(blocker, attacker)` chosen so far, all defenders.
    chosen: Vec<(ObjectId, ObjectId)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct DamageTask {
    participants: Vec<ObjectId>,
    /// Index into the attacking participants being assigned.
    idx: usize,
    /// Points left for the current attacker, once started.
    remaining: Option<u32>,
    assignments: Vec<(ObjectId, DamageRecipient, u32)>,
    /// Blocked attackers whose controller was asked whether to assign as
    /// though they weren't blocked, and those that do (CR 510.1c).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    asked_unblocked: Vec<ObjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    as_unblocked: Vec<ObjectId>,
}

impl Game {
    // ---- declare attackers (CR 508.1) -------------------------------------

    /// CR 508.4: `creature` is now attacking `defending` (or planeswalker
    /// `planeswalker`) without having been declared as an attacker.
    pub(crate) fn enter_attacking(
        &mut self,
        creature: ObjectId,
        defending: PlayerId,
        planeswalker: Option<ObjectId>,
    ) {
        let Some(c) = &mut self.combat else { return };
        c.attackers.push(Attacker {
            object: creature,
            defending,
            planeswalker,
            blocked: false,
            blockers: SmallVec::new(),
        });
        // "Attacking creatures you control have …" now applies to it.
        self.bump_state_statics();
        self.log(Event::EnteredAttacking {
            object: creature,
            defending,
        });
    }

    pub(crate) fn attack_task(&self) -> AttackTask {
        let active = self.turn.active;
        let has_opponent = self.players.iter().any(|p| p.in_game() && p.id != active);
        // "Creatures can't attack this turn" (Orim's Chant, kicked).
        let barred =
            self.has_player_rule(active, kiln_cards::ir::PlayerRuleKind::CreaturesCantAttack);
        let candidates = if self.in_game(active) && has_opponent && !barred {
            self.battlefield
                .iter()
                .copied()
                .filter(|&id| {
                    let Some(o) = self.obj(id) else { return false };
                    let kw = self.keywords(id);
                    // CR 508.1a: untapped; haste or continuous control since the turn began (CR 302.6); CR 702.3b defender.
                    o.controller == active
                        && self.is_creature(id)
                        && !o.tapped
                        && (kw.has(Keywords::HASTE) || !self.is_summoning_sick(id))
                        && !kw.has(Keywords::DEFENDER)
                        && !kw.has(Keywords::CANT_ATTACK)
                        && !self.is_detained(id)
                })
                .collect()
        } else {
            Vec::new()
        };
        AttackTask {
            candidates,
            next: 0,
            declared: Vec::new(),
        }
    }

    pub(crate) fn attack_step(&mut self, t: AttackTask) {
        let active = self.turn.active;
        if let Some(&creature) = t.candidates.get(t.next) {
            // CR 802.3, 903.2: each attacker chooses which defending player it attacks.
            // CR 508.1d: a creature that attacks each combat if able can't
            // choose not to (it can always attack a player here).
            let must = self.pool.has_rule_statics()
                && self.active_rule_statics().iter().any(|(source, _, e)| {
                    *source == creature
                        && matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::AttacksEachCombat
                            )
                        )
                });
            // CR 701.15b: a goaded creature attacks each combat if able.
            let mut goaders: SmallVec<[PlayerId; 4]> = self
                .goaded
                .iter()
                .filter(|(id, _)| *id == creature)
                .map(|x| x.1)
                .collect();
            // "enchanted creature … is goaded": by the Aura's controller
            // (CR 701.15b); goaded again by the same player adds nothing
            // (CR 701.15d).
            if self.pool.has_rule_statics() {
                for (source, controller, e) in self.active_rule_statics() {
                    if matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::GoadsEnchanted)
                    ) && self.attached_to(source) == Some(crate::state::Target::Object(creature))
                        && !goaders.contains(&controller)
                    {
                        goaders.push(controller);
                    }
                }
            }
            let must = must
                || self
                    .keywords(creature)
                    .has(crate::card::Keywords::ATTACKS_EACH_COMBAT)
                || !goaders.is_empty()
                || self.must_attack_any.contains(&creature)
                || self.must_attack_combat.contains(&creature);
            let mut targets: Vec<Option<PlayerId>> = if must { Vec::new() } else { vec![None] };
            targets.extend(
                self.turn_order_from(active)
                    .into_iter()
                    .filter(|p| *p != active)
                    .map(Some),
            );
            // CR 508.1c: "can't attack unless defending player controls a
            // [filter]" rules out the other players (and what they control);
            // "can't attack if …" rules out those who do.
            let needs: Vec<(kiln_cards::ir::ObjectFilter, bool)> = if self.pool.has_rule_statics() {
                self.active_rule_statics()
                    .iter()
                    .filter_map(|(s, _, e)| match e {
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::CantAttackUnlessDefenderControls(f),
                        ) if *s == creature => Some((f.clone(), true)),
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::CantAttackIfDefenderControls(f),
                        ) if *s == creature => Some((f.clone(), false)),
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let allowed = |g: &Self, p: PlayerId| {
                needs.iter().all(|(f, need)| {
                    g.battlefield.iter().any(|id| {
                        g.obj(*id).is_some_and(|o| o.controller == p)
                            && g.matches_filter(*id, f, p, Some(creature))
                    }) == *need
                })
            };
            if !needs.is_empty() {
                targets.retain(|t| t.is_none_or(|p| allowed(self, p)));
            }
            // CR 508.1b: or a planeswalker an opponent controls, or a battle
            // whose protector is a defending player (CR 310.8b).
            let mut planeswalkers: Vec<ObjectId> = self
                .battlefield
                .iter()
                .copied()
                .filter(|id| {
                    let Some(c) = self.chars(*id) else {
                        return false;
                    };
                    if c.is(kiln_types::CardType::Battle) {
                        return self
                            .protector(*id)
                            .is_some_and(|q| q != active && self.in_game(q));
                    }
                    self.obj(*id).is_some_and(|o| o.controller != active)
                        && c.is(kiln_types::CardType::Planeswalker)
                })
                .collect();
            // CR 701.15b-c: and attacks a player other than those who goaded
            // it if able (then not a planeswalker or battle).
            if !goaders.is_empty()
                && targets
                    .iter()
                    .any(|t| t.is_some_and(|p| !goaders.contains(&p)))
            {
                targets.retain(|t| t.is_some_and(|p| !goaders.contains(&p)));
                planeswalkers.clear();
            }
            // CR 508.1d: "attacks that opponent this turn if able" (encore):
            // it attacks that player when it can.
            let required: SmallVec<[PlayerId; 2]> = self
                .must_attack
                .iter()
                .filter(|(id, p)| *id == creature && targets.contains(&Some(*p)))
                .map(|x| x.1)
                .collect();
            if !required.is_empty() {
                targets.retain(|t| t.is_some_and(|p| required.contains(&p)));
                planeswalkers.clear();
            }
            if !needs.is_empty() {
                planeswalkers.retain(|pw| {
                    let defender = self
                        .protector(*pw)
                        .or_else(|| self.obj(*pw).map(|o| o.controller));
                    defender.is_some_and(|p| allowed(self, p))
                });
                // With nowhere it may attack, it doesn't (even if it must).
                if targets.iter().all(Option::is_none) && planeswalkers.is_empty() {
                    targets = vec![None];
                }
            }
            // CR 508.1h: attack taxes (Propaganda). Each option is offered
            // only if the total so far, with it, can be paid without the
            // mana of creatures that will be tapped attacking (CR 508.1f);
            // CR 508.1d: a creature needn't pay to attack, even if it must.
            if self.pool.has_rule_statics() && self.has_attack_tax() {
                let mut tapping: Vec<ObjectId> = t
                    .declared
                    .iter()
                    .map(|d| d.0)
                    .chain(std::iter::once(creature))
                    .filter(|id| !self.keywords(*id).has(Keywords::VIGILANCE))
                    .collect();
                tapping.sort_unstable();
                let base: u32 = t
                    .declared
                    .iter()
                    .map(|(a, p, pw)| self.attack_tax(*a, *p, *pw))
                    .sum();
                let mut taxed_only = true;
                targets.retain(|d| {
                    d.is_none_or(|p| {
                        let x = self.attack_tax(creature, p, None);
                        taxed_only &= x > 0;
                        x == 0 || self.attack_tax_payable(active, base + x, &tapping)
                    })
                });
                planeswalkers.retain(|pw| {
                    let x = self
                        .obj(*pw)
                        .map_or(0, |o| self.attack_tax(creature, o.controller, Some(*pw)));
                    taxed_only &= x > 0;
                    x == 0 || self.attack_tax_payable(active, base + x, &tapping)
                });
                if must && taxed_only && !targets.contains(&None) {
                    targets.insert(0, None);
                }
            }
            // CR 506.5, 508.1c: "can't attack alone". The last candidate
            // can't leave such a creature attacking alone; one with no later
            // company doesn't attack by itself.
            if self.pool.has_rule_statics() {
                let later = t.candidates.len() > t.next + 1;
                let lone =
                    matches!(t.declared.as_slice(), [(only, _, _)] if self.alone_rule(*only, true));
                if !later && t.declared.is_empty() && self.alone_rule(creature, true) {
                    targets = vec![None];
                    planeswalkers.clear();
                } else if !later
                    && lone
                    && (targets.iter().any(Option::is_some) || !planeswalkers.is_empty())
                {
                    targets.retain(Option::is_some);
                }
            }
            self.tasks.push(Task::DeclareAttackers(t));
            self.decide(
                active,
                DecisionKind::DeclareAttacker {
                    creature,
                    targets,
                    planeswalkers,
                },
                "508.1a",
            );
            return;
        }
        // CR 508.1h-j: the total cost to attack, locked in and paid.
        let tax: u32 = if self.pool.has_rule_statics() && self.has_attack_tax() {
            t.declared
                .iter()
                .map(|(a, p, pw)| self.attack_tax(*a, *p, *pw))
                .sum()
        } else {
            0
        };
        let attackers: Vec<Attacker> = t
            .declared
            .iter()
            .map(|&(object, defending, planeswalker)| Attacker {
                object,
                defending,
                planeswalker,
                blocked: false,
                blockers: SmallVec::new(),
            })
            .collect();
        // CR 508.1: the attackers are declared at once, so every one of them
        // is attacking when any attack trigger looks (training's "and at
        // least one other creature with power greater … attack", CR
        // 702.149a).
        if let Some(c) = &mut self.combat {
            c.attackers = attackers.clone();
            c.declared_attackers = true;
            self.bump_state_statics();
        }
        for &(id, defending, _) in &t.declared {
            // CR 508.1f: attacking creatures become tapped, except with vigilance (CR 702.20b).
            if !self.keywords(id).has(Keywords::VIGILANCE) {
                self.tap(id);
            }
            self.log(Event::AttackerDeclared {
                object: id,
                defending,
            });
            // Raid: "if you attacked this turn" (CR 207.2c).
            if self.pool.tracks_attacked()
                && let Some(o) = self.obj(id)
                && !self.attacked_this_turn.contains(&o.controller)
            {
                self.attacked_this_turn.push(o.controller);
            }
            // CR 508.1: the creatures each player attacked with.
            if self.pool.tracks_attacked()
                && let Some(c) = self.obj(id).map(|o| o.controller)
                && !self.attackers_this_turn.contains(&(c, id))
            {
                self.attackers_this_turn.push((c, id));
            }
        }
        // Each player attacked by one or more creatures (once, CR 508.1).
        let mut attacked: Vec<PlayerId> = Vec::new();
        for a in &attackers {
            if !attacked.contains(&a.defending) {
                attacked.push(a.defending);
            }
        }
        for player in attacked {
            self.log(Event::PlayerAttacked {
                player,
                attacker: self.turn.active,
            });
        }
        // CR 508.3d: "whenever you attack" sees one event per combat.
        if !attackers.is_empty() {
            self.log(Event::AttacksDeclared {
                player: self.turn.active,
                attackers: attackers.iter().map(|a| a.object).collect(),
            });
        }
        // CR 506.5: the only creature declared as an attacker attacks alone.
        if let [only] = attackers.as_slice() {
            let object = only.object;
            self.log(Event::AttackedAlone { object });
        }
        let exert: SmallVec<[ObjectId; 4]> = attackers
            .iter()
            .map(|a| a.object)
            .filter(|id| self.exert_ability(*id).is_some())
            .collect();
        let enlist: SmallVec<[ObjectId; 4]> = attackers
            .iter()
            .map(|a| a.object)
            .filter(|id| self.has_enlist(*id))
            .collect();
        if tax > 0 {
            self.pay_attack_tax(active, tax);
        }
        // CR 508.1g: optional costs to attack, chosen once the attackers are
        // declared: "you may exert [it] as it attacks" (CR 701.43d), enlist
        // (CR 702.154a). The tasks run last-pushed first: exert, then enlist.
        if !enlist.is_empty() {
            self.tasks.push(Task::Enlist { left: enlist });
        }
        if !exert.is_empty() {
            self.tasks.push(Task::Exert { left: exert });
        }
    }

    /// Whether an attack tax is in effect (CR 508.1h).
    fn has_attack_tax(&self) -> bool {
        self.active_rule_statics().iter().any(|(_, _, e)| {
            matches!(
                e,
                kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::AttackTax { .. })
            )
        })
    }

    /// The generic mana `attacker` costs to attack `defending` (or that
    /// player's planeswalker `planeswalker`), CR 508.1h.
    fn attack_tax(
        &self,
        attacker: ObjectId,
        defending: PlayerId,
        planeswalker: Option<ObjectId>,
    ) -> u32 {
        if planeswalker.is_some_and(|pw| {
            self.chars(pw)
                .is_none_or(|c| !c.is(kiln_types::CardType::Planeswalker))
        }) {
            return 0;
        }
        self.active_rule_statics()
            .iter()
            .filter_map(|(source, controller, e)| match e {
                kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::AttackTax {
                    generic,
                    attackers,
                    planeswalkers,
                }) if *controller == defending
                    && (planeswalker.is_none() || *planeswalkers)
                    && self.matches_filter(attacker, attackers, *controller, Some(*source)) =>
                {
                    Some(*generic)
                }
                _ => None,
            })
            .sum()
    }

    /// Whether `p` can pay `total` generic mana without the mana abilities
    /// of `tapping` (attackers that become tapped, CR 508.1f).
    fn attack_tax_payable(&self, p: PlayerId, total: u32, tapping: &[ObjectId]) -> bool {
        let sources: Vec<crate::mana::Source> = self
            .mana_sources(p, None)
            .into_iter()
            .filter(|s| tapping.binary_search(&s.object).is_err())
            .collect();
        crate::mana::payable(
            &crate::effects::mana_req(&format!("{{{total}}}")),
            &self.usable_pool(p, None),
            &sources,
        )
    }

    /// CR 508.1i-j: the active player pays the locked-in attack tax.
    fn pay_attack_tax(&mut self, p: PlayerId, total: u32) {
        let Some((source, _, _)) = self.active_rule_statics().into_iter().find(|(_, _, e)| {
            matches!(
                e,
                kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::AttackTax { .. })
            )
        }) else {
            return;
        };
        let Some(o) = self.obj(source) else { return };
        let ctx = crate::effects::EffectCtx::new(
            crate::effects::AbilityRef {
                def: o.def,
                ability: 0,
            },
            source,
            p,
        );
        let cost = [kiln_cards::ir::CostPart::Mana(format!("{{{total}}}"))];
        self.tasks
            .push(Task::Effect(Box::new(crate::effects::EffectTask::paying(
                ctx, p, &cost,
            ))));
    }

    /// The index of `id`'s "you may exert ~ as it attacks" ability, if it may
    /// be exerted now ("if ~ hasn't been exerted this turn", CR 701.43d).
    pub(crate) fn exert_ability(&self, id: ObjectId) -> Option<u8> {
        self.abilities_of(id).iter().find_map(|(r, a)| match a {
            kiln_cards::ir::Ability::Static(s) => match s.effect {
                kiln_cards::ir::StaticEffect::Rule(
                    kiln_cards::ir::RuleMod::MayExertAsAttacks { once_per_turn },
                ) if !(once_per_turn && self.done_this_turn.contains(&(id, r.ability))) => {
                    Some(r.ability)
                }
                _ => None,
            },
            _ => None,
        })
    }

    /// Whether `id` has enlist (CR 702.154a).
    fn has_enlist(&self, id: ObjectId) -> bool {
        self.abilities_of(id).iter().any(|(_, a)| {
            matches!(
                a,
                kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::Enlist)
            )
        })
    }

    /// The creatures `attacker` may enlist (CR 702.154a): untapped
    /// creatures its controller controls, not attacking, with haste or
    /// under that player's control since their turn began; never itself
    /// (CR 702.154c).
    fn enlist_candidates(&self, attacker: ObjectId) -> Vec<ObjectId> {
        let Some(p) = self.obj(attacker).map(|o| o.controller) else {
            return Vec::new();
        };
        let attacking: SmallVec<[ObjectId; 8]> = self
            .combat
            .as_ref()
            .map(|c| c.attackers.iter().map(|a| a.object).collect())
            .unwrap_or_default();
        self.battlefield
            .iter()
            .copied()
            .filter(|&id| {
                id != attacker
                    && !attacking.contains(&id)
                    && self.is_creature(id)
                    && self.obj(id).is_some_and(|o| o.controller == p && !o.tapped)
                    && (!self.is_summoning_sick(id)
                        || self.keywords(id).has(crate::card::Keywords::HASTE))
            })
            .collect()
    }

    /// Offer the next declared attacker with enlist its enlist cost
    /// (CR 702.154a, 508.1g): up to one creature to tap.
    pub(crate) fn enlist_step(&mut self, mut left: SmallVec<[ObjectId; 4]>) {
        let active = self.turn.active;
        while !left.is_empty() {
            let id = left.remove(0);
            if !self.on_battlefield_now(id) || !self.has_enlist(id) {
                continue;
            }
            let candidates = self.enlist_candidates(id);
            if candidates.is_empty() {
                continue;
            }
            let mut cards = vec![None];
            cards.extend(candidates.into_iter().map(Some));
            self.tasks.push(Task::Enlist { left });
            self.decide(
                active,
                DecisionKind::ChooseCard {
                    source: id,
                    purpose: crate::decision::CardPurpose::Enlist,
                    cards,
                },
                "702.154a",
            );
            return;
        }
    }

    /// `attacker` enlists `creature` (CR 702.154c): tap it; the linked
    /// "when you do" triggers (CR 607.2h).
    pub(crate) fn enlist(&mut self, attacker: ObjectId, creature: ObjectId) {
        if !self.enlist_candidates(attacker).contains(&creature) {
            return;
        }
        self.tap(creature);
        self.log(Event::Enlisted {
            object: attacker,
            enlisted: creature,
        });
    }

    /// Offer the next declared attacker its exert choice (CR 701.43d).
    pub(crate) fn exert_step(&mut self, mut left: SmallVec<[ObjectId; 4]>) {
        let active = self.turn.active;
        while !left.is_empty() {
            let id = left.remove(0);
            if self.on_battlefield_now(id) && self.exert_ability(id).is_some() {
                self.tasks.push(Task::Exert { left });
                self.decide(
                    active,
                    DecisionKind::Optional {
                        source: id,
                        kind: crate::decision::OptionalKind::Exert,
                    },
                    "701.43d",
                );
                return;
            }
        }
    }

    /// Exert an attacker (CR 701.43a): it won't untap during its
    /// controller's next untap step; its "when you do" ability triggers.
    pub(crate) fn exert_attacker(&mut self, id: ObjectId) {
        if let Some(i) = self.exert_ability(id) {
            self.done_this_turn.push((id, i));
        }
        if !self.skip_untap.contains(&id) {
            self.skip_untap.push(id);
        }
        self.log(Event::Exerted { object: id });
    }

    pub(crate) fn attack_answer(
        &mut self,
        mut t: AttackTask,
        target: Option<(PlayerId, Option<ObjectId>)>,
    ) {
        if let Some((p, pw)) = target {
            t.declared.push((t.candidates[t.next], p, pw));
        }
        t.next += 1;
        self.tasks.push(Task::DeclareAttackers(t));
    }

    // ---- declare blockers (CR 509.1) --------------------------------------

    pub(crate) fn block_task(&self) -> BlockTask {
        let attacked: SmallVec<[PlayerId; 8]> = self
            .combat
            .as_ref()
            .map(|c| c.attackers.iter().map(|a| a.defending).collect())
            .unwrap_or_default();
        // CR 802.4: each defending player declares blockers in APNAP order; their
        // blocks are judged ignoring other players' attackers (CR 802.4b).
        let defenders = self
            .turn_order_from(self.next_in_game(self.turn.active))
            .into_iter()
            .filter(|p| *p != self.turn.active && attacked.contains(p))
            .collect();
        BlockTask {
            defenders,
            defender: 0,
            candidates: Vec::new(),
            next: 0,
            started: false,
            chosen: Vec::new(),
        }
    }

    /// Attackers attacking `d`.
    fn attackers_of(&self, d: PlayerId) -> Vec<ObjectId> {
        self.combat
            .as_ref()
            .map(|c| {
                c.attackers
                    .iter()
                    .filter(|a| a.defending == d)
                    .map(|a| a.object)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// CR 702.9b, 702.17b: flying attackers can be blocked only by flying or
    /// reach; CR 702.16f: not by creatures with a quality it has protection from;
    /// CR 509.1b: not at all if it "can't be blocked".
    fn can_block(&self, blocker: ObjectId, attacker: ObjectId) -> bool {
        let a = self.keywords(attacker);
        let b = self.keywords(blocker);
        let grounded = !b.has(Keywords::FLYING)
            && self.obj(blocker).is_some_and(|o| {
                self.player_has_rule(
                    o.controller,
                    kiln_cards::ir::PlayerRuleKind::CreaturesWithoutFlyingCantBlock,
                )
            });
        !grounded
            // Spin Engine (CR 509.1b).
            && !self.cant_block_pairs.contains(&(blocker, attacker))
            // The Black Gate (CR 509.1b).
            && !(!self.unblockable_by.is_empty()
                && self
                    .obj(blocker)
                    .is_some_and(|o| self.unblockable_by.contains(&(attacker, o.controller))))
            && self.evasion_allows(blocker, attacker, a, b)
            && !a.has(Keywords::CANT_BE_BLOCKED)
            && (!a.has(Keywords::FLYING) || b.has(Keywords::FLYING) || b.has(Keywords::REACH))
            && !self
                .obj(blocker)
                .is_some_and(|o| self.protected_from(attacker, self.def(o.def), o.controller))
            // "~ can't block creatures with power N or greater" (CR 509.1b).
            && !(self.pool.has_rule_statics()
                && self.active_rule_statics().iter().any(|(s, _, e)| {
                    *s == blocker
                        && match e {
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBlockPowerAtLeast(n),
                            ) => self.power(attacker) >= *n,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBlockPowerAtMost(n),
                            ) => self.power(attacker) <= *n,
                            _ => false,
                        }
                }))
            // "Can't be blocked by creatures with power N or less" (CR 509.1b).
            && !(self.pool.has_rule_statics()
                && self.active_rule_statics().iter().any(|(s, _, e)| {
                    *s == attacker
                        && (matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedByPowerAtMost(n)
                            ) if self.power(blocker) <= *n
                        ) || matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedByPowerAtLeast(n)
                            ) if self.power(blocker) >= *n
                        ) || matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedByLesserPower
                            ) if self.power(blocker) < self.power(attacker)
                        ) || matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedExceptBy(f)
                            ) if !self.obj(attacker).is_some_and(|o| {
                                self.matches_filter(blocker, f, o.controller, Some(attacker))
                            })
                        ) || matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedBy(f)
                            ) if self.obj(attacker).is_some_and(|o| {
                                self.matches_filter(blocker, f, o.controller, Some(attacker))
                            })
                        ) || matches!(
                            e,
                            // CR 509.1b, 506.2: the blocker's controller is
                            // the defending player.
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedIfDefenderControls(f)
                            ) if self.obj(blocker).is_some_and(|o| {
                                let d = o.controller;
                                self.battlefield.iter().any(|id| {
                                    self.obj(*id).is_some_and(|x| x.controller == d)
                                        && self.matches_filter(*id, f, d, Some(attacker))
                                })
                            })
                        ))
                }))
            // Locke: not by creatures with greater power.
            && !(self.pool.has_rule_statics()
                && self.power(blocker) > self.power(attacker)
                && self.active_rule_statics().iter().any(|(s, _, e)| {
                    *s == attacker
                        && matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::CantBeBlockedByGreaterPower
                            )
                        )
                }))
    }

    /// Blocking restrictions from evasion keywords (CR 509.1a-b): "can't
    /// block", fear, intimidate, shadow, horsemanship, skulk and landwalk.
    fn evasion_allows(
        &self,
        blocker: ObjectId,
        attacker: ObjectId,
        a: Keywords,
        b: Keywords,
    ) -> bool {
        use kiln_types::{CardType, Color, Colors};
        if b.has(Keywords::CANT_BLOCK)
            || self.is_detained(blocker)
            || (b.has(Keywords::CAN_BLOCK_ONLY_FLYING) && !a.has(Keywords::FLYING))
            || a.has(Keywords::SHADOW) != b.has(Keywords::SHADOW)
            || (a.has(Keywords::HORSEMANSHIP) && !b.has(Keywords::HORSEMANSHIP))
            || (a.has(Keywords::SKULK) && self.power(blocker) > self.power(attacker))
        {
            return false;
        }
        if a.has(Keywords::FEAR) || a.has(Keywords::INTIMIDATE) {
            let colors = |id| self.chars(id).map_or(Colors::COLORLESS, |c| c.colors());
            let (bc, ac) = (colors(blocker), colors(attacker));
            let artifact = self
                .chars(blocker)
                .is_some_and(|c| c.is(CardType::Artifact));
            if a.has(Keywords::FEAR) && !(artifact || bc.contains(Color::Black)) {
                return false;
            }
            if a.has(Keywords::INTIMIDATE)
                && !(artifact
                    || Color::ALL
                        .iter()
                        .any(|c| ac.contains(*c) && bc.contains(*c)))
            {
                return false;
            }
        }
        // CR 702.14c: the defending player is the blocker's controller.
        let Some(defender) = self.obj(blocker).map(|o| o.controller) else {
            return true;
        };
        !Keywords::LANDWALK
            .iter()
            .zip(crate::card::LANDWALK_TYPES)
            .any(|(bit, land)| {
                a.has(*bit)
                    && self.battlefield.iter().any(|id| {
                        self.obj(*id).is_some_and(|o| o.controller == defender)
                            && self.has_subtype(*id, land)
                    })
            })
    }

    /// "Can't be blocked by more than one creature" (CR 509.1b): whether `a`
    /// can take another blocker after `chosen`. Menace on top of it makes
    /// the attacker unblockable (CR 702.111b).
    fn may_add_blocker(&self, a: ObjectId, chosen: &[(ObjectId, ObjectId)]) -> bool {
        let limited = self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(s, _, e)| {
                *s == a
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::CantBeBlockedByMoreThanOne
                        )
                    )
            });
        !limited || (self.min_blockers(a) < 2 && !chosen.iter().any(|(_, x)| *x == a))
    }

    /// The fewest creatures that may block `a`: 2 with menace (CR
    /// 702.111b), N with "can't be blocked except by N or more creatures".
    fn min_blockers(&self, a: ObjectId) -> usize {
        let menace = if self.keywords(a).has(Keywords::MENACE) {
            2
        } else {
            1
        };
        let rule = if self.pool.has_rule_statics() {
            self.active_rule_statics()
                .iter()
                .filter_map(|(s, _, e)| match e {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::CantBeBlockedExceptByNOrMore(n),
                    ) if *s == a => usize::try_from(*n).ok(),
                    _ => None,
                })
                .max()
                .unwrap_or(1)
        } else {
            1
        };
        menace.max(rule)
    }

    /// Whether, after `chosen`, the remaining candidates can still satisfy
    /// every menace attacker that has exactly one blocker (CR 702.111b).
    fn menace_feasible(
        &self,
        attackers: &[ObjectId],
        chosen: &[(ObjectId, ObjectId)],
        remaining: &[ObjectId],
    ) -> bool {
        // An attacker blocked by fewer than its minimum needs that many more,
        // each from a distinct remaining candidate.
        let deficits: Vec<ObjectId> = attackers
            .iter()
            .flat_map(|a| {
                let n = chosen.iter().filter(|(_, x)| x == a).count();
                let min = if n == 0 { 0 } else { self.min_blockers(*a) };
                std::iter::repeat_n(*a, min.saturating_sub(n))
            })
            .collect();
        if deficits.len() > remaining.len() {
            return false;
        }
        // Match each deficit attacker to a distinct remaining candidate that can block it.
        let mut owner: Vec<Option<usize>> = vec![None; remaining.len()];
        for d in 0..deficits.len() {
            let mut seen = vec![false; remaining.len()];
            if !self.match_deficit(d, &deficits, remaining, chosen, &mut owner, &mut seen) {
                return false;
            }
        }
        true
    }

    fn match_deficit(
        &self,
        d: usize,
        deficits: &[ObjectId],
        remaining: &[ObjectId],
        chosen: &[(ObjectId, ObjectId)],
        owner: &mut [Option<usize>],
        seen: &mut [bool],
    ) -> bool {
        let a = deficits[d];
        for (c, &cand) in remaining.iter().enumerate() {
            // A creature blocks an attacker at most once (CR 509.1a): a
            // slot of a creature already blocking `a`, or of one another
            // slot already matched to `a`, can't fill `a`'s deficit (an
            // "any number of creatures" blocker has several slots).
            if seen[c]
                || !self.can_block(cand, a)
                || chosen.contains(&(cand, a))
                || remaining.iter().enumerate().any(|(c2, &r)| {
                    c2 != c && r == cand && owner[c2].is_some_and(|o| deficits[o] == a)
                })
            {
                continue;
            }
            seen[c] = true;
            if owner[c]
                .is_none_or(|o| self.match_deficit(o, deficits, remaining, chosen, owner, seen))
            {
                owner[c] = Some(d);
                return true;
            }
        }
        false
    }

    pub(crate) fn block_step(&mut self, mut t: BlockTask) {
        while let Some(&d) = t.defenders.get(t.defender) {
            if !t.started {
                // CR 509.1a: untapped creatures the defending player controls.
                t.candidates = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|&id| {
                        self.obj(id).is_some_and(|o| o.controller == d && !o.tapped)
                            && self.is_creature(id)
                    })
                    .collect();
                t.next = 0;
                t.started = true;
            }
            let attackers = self.attackers_of(d);
            while let Some(&c) = t.candidates.get(t.next) {
                // A creature that can block more than one attacker (CR
                // 509.1a) is asked again after each block until it stops or
                // runs out of capacity; "no block" then means "no more".
                let mine = t.chosen.iter().filter(|(b, _)| *b == c).count();
                let spare = self.block_capacity(c, attackers.len()).saturating_sub(mine);
                // Later candidates, one slot per attacker each may block.
                let rest: Vec<ObjectId> = t.candidates[t.next + 1..]
                    .iter()
                    .flat_map(|&r| std::iter::repeat_n(r, self.block_capacity(r, attackers.len())))
                    .collect();
                let mut options: Vec<Option<ObjectId>> = Vec::new();
                if self.menace_feasible(&attackers, &t.chosen, &rest) {
                    options.push(None);
                }
                // After this block, `c` keeps `spare - 1` slots for others.
                let mut rest_after = rest.clone();
                rest_after.extend(std::iter::repeat_n(c, spare.saturating_sub(1)));
                for &a in &attackers {
                    if spare == 0
                        || t.chosen.contains(&(c, a))
                        || !self.can_block(c, a)
                        || !self.may_add_blocker(a, &t.chosen)
                    {
                        continue;
                    }
                    let mut trial = t.chosen.clone();
                    trial.push((c, a));
                    if self.menace_feasible(&attackers, &trial, &rest_after) {
                        options.push(Some(a));
                    }
                }
                debug_assert!(
                    !options.is_empty(),
                    "menace feasibility always leaves an option"
                );
                let options = self.block_requirements(
                    c,
                    mine,
                    &t.candidates[t.next + 1..],
                    &t.chosen,
                    options,
                );
                let options = self.block_alone(c, d, mine, &attackers, &t, options);
                if options.len() == 1 && options[0].is_none() {
                    // No legal block exists for this creature: not a choice.
                    t.next += 1;
                    continue;
                }
                // When not blocking would strand a menace attacker, option 0 isn't `None`.
                self.tasks.push(Task::DeclareBlockers(t));
                self.decide(
                    d,
                    DecisionKind::DeclareBlocker {
                        creature: c,
                        attackers: options,
                    },
                    "509.1a",
                );
                return;
            }
            t.defender += 1;
            t.started = false;
        }
        // CR 509.1h: attackers with blockers become blocked.
        let chosen = std::mem::take(&mut t.chosen);
        // Each block is recorded before its event, so "becomes blocked"
        // triggers see whether it's the attacker's first blocker.
        for (b, a) in chosen {
            if let Some(c) = &mut self.combat {
                c.blocks.push((b, a));
                if let Some(att) = c.attackers.iter_mut().find(|x| x.object == a) {
                    att.blockers.push(b);
                    att.blocked = true;
                }
            }
            self.log(Event::BlockerDeclared {
                blocker: b,
                attacker: a,
            });
        }
        // "Blocking creatures get …" statics see the new blockers (CR 509.1g).
        self.bump_state_statics();
        // CR 509.1h, 509.3g: the attackers with no blockers declared became
        // unblocked creatures ("attacks and isn't blocked" triggers).
        let unblocked: Vec<ObjectId> = self
            .combat
            .as_ref()
            .map(|c| {
                c.attackers
                    .iter()
                    .filter(|a| !a.blocked)
                    .map(|a| a.object)
                    .collect()
            })
            .unwrap_or_default();
        for attacker in unblocked {
            self.log(Event::Unblocked { attacker });
        }
    }

    pub(crate) fn block_answer(&mut self, mut t: BlockTask, choice: Option<ObjectId>) {
        let c = t.candidates[t.next];
        match choice {
            Some(a) => {
                t.chosen.push((c, a));
                // CR 509.1a: one that can block another attacker is asked
                // again (`block_step` moves on once nothing is left).
                let n = t.chosen.iter().filter(|(b, _)| *b == c).count();
                if n >= self.block_capacity(c, usize::MAX) {
                    t.next += 1;
                }
            }
            None => t.next += 1,
        }
        self.tasks.push(Task::DeclareBlockers(t));
    }

    /// CR 509.1c: blocking requirements narrow `c`'s legal `options` when an
    /// option still obeys them. "Must be blocked if able": the last candidate
    /// that can block such an unblocked attacker must. "All creatures able to
    /// block it do so" (Lure): `c` blocks one of those it can. "Blocks each
    /// combat if able": `c` blocks something.
    fn block_requirements(
        &self,
        c: ObjectId,
        mine: usize,
        later: &[ObjectId],
        chosen: &[(ObjectId, ObjectId)],
        options: Vec<Option<ObjectId>>,
    ) -> Vec<Option<ObjectId>> {
        use kiln_cards::ir::{RuleMod, StaticEffect};
        if !self.pool.has_rule_statics() && self.must_block_pairs.is_empty() {
            return options;
        }
        let rules = self.active_rule_statics();
        let has = |id: ObjectId, m: RuleMod| {
            rules
                .iter()
                .any(|(s, _, e)| *s == id && matches!(e, StaticEffect::Rule(r) if *r == m))
        };
        let forced: Vec<Option<ObjectId>> = options
            .iter()
            .copied()
            .filter(|o| {
                o.is_some_and(|a| {
                    has(a, RuleMod::MustBeBlocked)
                        && !chosen.iter().any(|(_, x)| *x == a)
                        && later.iter().filter(|r| self.can_block(**r, a)).count()
                            < self.min_blockers(a)
                })
            })
            .collect();
        if !forced.is_empty() {
            return forced;
        }
        // "Target creature blocks ~ this turn if able": the candidate blocks so as to
        // obey as many of its requirements as it can (CR 509.1c).
        if mine == 0 && self.must_block_pairs.iter().any(|(b, _)| *b == c) {
            let score = |o: &Option<ObjectId>| {
                o.map_or(0, |a| {
                    usize::from(self.must_block_pairs.contains(&(c, a)))
                        + usize::from(has(a, RuleMod::AllAbleBlockIt))
                        + usize::from(has(c, RuleMod::BlocksEachCombat))
                })
            };
            let best = options.iter().map(score).max().unwrap_or(0);
            if best > 0 {
                return options.into_iter().filter(|o| score(o) == best).collect();
            }
        }
        let lure: Vec<Option<ObjectId>> = options
            .iter()
            .copied()
            .filter(|o| o.is_some_and(|a| has(a, RuleMod::AllAbleBlockIt)))
            .collect();
        if !lure.is_empty() {
            return lure;
        }
        if mine == 0 && has(c, RuleMod::BlocksEachCombat) && options.iter().any(Option::is_some) {
            return options.into_iter().filter(Option::is_some).collect();
        }
        options
    }

    /// Whether `id` "can't attack alone" (`attack`) or "can't block alone"
    /// (CR 506.5, 508.1c, 509.1b).
    fn alone_rule(&self, id: ObjectId, attack: bool) -> bool {
        self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(s, _, e)| {
                *s == id
                    && matches!(e, kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::Alone { attack: a, block: b },
                    ) if if attack { *a } else { *b })
            })
    }

    /// CR 506.5, 509.1b: "can't block alone" among defender `d`'s blockers.
    /// A creature with no later candidate to join it doesn't block by
    /// itself; the last candidate able to block can't leave one alone.
    fn block_alone(
        &self,
        c: ObjectId,
        d: PlayerId,
        mine: usize,
        attackers: &[ObjectId],
        t: &BlockTask,
        mut options: Vec<Option<ObjectId>>,
    ) -> Vec<Option<ObjectId>> {
        if !self.pool.has_rule_statics() || mine > 0 {
            return options;
        }
        let later = t.candidates[t.next + 1..]
            .iter()
            .any(|r| attackers.iter().any(|a| self.can_block(*r, *a)));
        if later {
            return options;
        }
        let mut blockers: SmallVec<[ObjectId; 4]> = SmallVec::new();
        for (b, _) in &t.chosen {
            if self.obj(*b).is_some_and(|o| o.controller == d) && !blockers.contains(b) {
                blockers.push(*b);
            }
        }
        if blockers.is_empty() && self.alone_rule(c, false) {
            options.retain(Option::is_none);
        } else if let [only] = blockers.as_slice()
            && self.alone_rule(*only, false)
            && options.iter().any(Option::is_some)
        {
            options.retain(Option::is_some);
        }
        options
    }

    /// How many attackers `b` may block (CR 509.1a), at most `cap`.
    fn block_capacity(&self, b: ObjectId, cap: usize) -> usize {
        let k = self.keywords(b);
        let n = if k.has(Keywords::CAN_BLOCK_ANY_NUMBER) {
            usize::MAX
        } else if k.has(Keywords::CAN_BLOCK_ADDITIONAL) {
            2
        } else {
            1
        };
        n.min(cap.max(1))
    }

    /// Blockers among `t`'s participants blocking two or more attackers
    /// still on the battlefield, with those attackers (CR 510.1d).
    fn multi_blockers(&self, t: &DamageTask) -> Vec<(ObjectId, Vec<ObjectId>)> {
        let mut out: Vec<(ObjectId, Vec<ObjectId>)> = Vec::new();
        for (b, a) in self
            .combat
            .as_ref()
            .map(|c| c.blocks.clone())
            .unwrap_or_default()
        {
            if !t.participants.contains(&b) || !self.on_battlefield(a) {
                continue;
            }
            match out.iter_mut().find(|(x, _)| *x == b) {
                Some((_, v)) => v.push(a),
                None => out.push((b, vec![a])),
            }
        }
        out.retain(|(_, v)| v.len() > 1);
        out
    }

    // ---- combat damage (CR 510) -------------------------------------------

    pub(crate) fn any_first_striker(&self) -> bool {
        self.combatants().iter().any(|id| {
            let k = self.keywords(*id);
            k.has(Keywords::FIRST_STRIKE) || k.has(Keywords::DOUBLE_STRIKE)
        })
    }

    /// Attackers then blockers currently in combat.
    fn combatants(&self) -> Vec<ObjectId> {
        let Some(c) = &self.combat else {
            return Vec::new();
        };
        let mut v: Vec<ObjectId> = c.attackers.iter().map(|a| a.object).collect();
        v.extend(c.blocks.iter().map(|(b, _)| *b));
        v
    }

    pub(crate) fn damage_task(&mut self, first_strike: bool) -> DamageTask {
        let all = self.combatants();
        let participants = if first_strike {
            // CR 510.4 / 702.4b: only first and double strikers deal damage in the first step.
            let fs: Vec<ObjectId> = all
                .iter()
                .copied()
                .filter(|id| {
                    let k = self.keywords(*id);
                    k.has(Keywords::FIRST_STRIKE) || k.has(Keywords::DOUBLE_STRIKE)
                })
                .collect();
            if let Some(c) = &mut self.combat {
                c.first_strikers.clone_from(&fs);
                c.had_first_strike_step = true;
            }
            fs
        } else if self
            .combat
            .as_ref()
            .is_some_and(|c| c.had_first_strike_step)
        {
            let fs = self
                .combat
                .as_ref()
                .map(|c| c.first_strikers.clone())
                .unwrap_or_default();
            all.into_iter()
                .filter(|id| !fs.contains(id) || self.keywords(*id).has(Keywords::DOUBLE_STRIKE))
                .collect()
        } else {
            all
        };
        DamageTask {
            participants,
            idx: 0,
            remaining: None,
            assignments: Vec::new(),
            asked_unblocked: Vec::new(),
            as_unblocked: Vec::new(),
        }
    }

    fn assigned_to(&self, t: &DamageTask, b: ObjectId) -> u32 {
        t.assignments
            .iter()
            .filter(|(_, r, _)| *r == DamageRecipient::Creature(b))
            .map(|(_, _, n)| n)
            .sum()
    }

    /// CR 702.19b with 702.2c: lethal damage has been assigned to blocker `b`.
    fn lethal_assigned(&self, t: &DamageTask, source: ObjectId, b: ObjectId) -> bool {
        let marked = self.obj(b).map_or(0, |o| o.damage);
        let left =
            i64::from(self.toughness(b)) - i64::from(marked) - i64::from(self.assigned_to(t, b));
        if left <= 0 {
            return true;
        }
        self.keywords(source).has(Keywords::DEATHTOUCH)
            && t.assignments
                .iter()
                .any(|(s, r, n)| *s == source && *r == DamageRecipient::Creature(b) && *n > 0)
    }

    fn add_assignment(t: &mut DamageTask, source: ObjectId, r: DamageRecipient, n: u32) {
        if n == 0 {
            return;
        }
        if let Some(e) = t
            .assignments
            .iter_mut()
            .find(|(s, x, _)| *s == source && *x == r)
        {
            e.2 = e.2.saturating_add(n);
        } else {
            t.assignments.push((source, r, n));
        }
    }

    pub(crate) fn damage_step(&mut self, mut t: DamageTask) {
        let attacking: Vec<ObjectId> = t
            .participants
            .iter()
            .copied()
            .filter(|id| {
                self.combat
                    .as_ref()
                    .is_some_and(|c| c.attacker(*id).is_some())
            })
            .collect();
        while let Some(&a) = attacking.get(t.idx) {
            let Some(att) = self.combat.as_ref().and_then(|c| c.attacker(a)).cloned() else {
                t.idx += 1;
                continue;
            };
            let power = u32::try_from(self.power(a).max(0)).unwrap_or(0);
            let remaining = t.remaining.unwrap_or(power);
            // CR 510.1a: creatures assigning 0 or less assign no combat damage.
            if remaining == 0 || !self.obj(a).is_some_and(|o| o.zone == ZoneId::Battlefield) {
                t.idx += 1;
                t.remaining = None;
                continue;
            }
            let trample = self.keywords(a).has(Keywords::TRAMPLE);
            // An attacked planeswalker takes the damage (if it's still there, CR 506.4).
            let player = match att.planeswalker {
                Some(pw) => DamageRecipient::Creature(pw),
                None => DamageRecipient::Player(att.defending),
            };
            // CR 800.4e: no combat damage is assigned to a player who has left.
            let player_ok = match att.planeswalker {
                Some(pw) => self.on_battlefield(pw),
                None => self.in_game(att.defending),
            };
            let blockers: Vec<ObjectId> = att
                .blockers
                .iter()
                .copied()
                .filter(|b| self.obj(*b).is_some_and(|o| o.zone == ZoneId::Battlefield))
                .collect();
            // Zilortha: "as though it weren't blocked" is the controller's
            // choice, asked once per blocked attacker (CR 510.1c).
            if att.blocked
                && t.remaining.is_none()
                && !t.asked_unblocked.contains(&a)
                && player_ok
                && self.may_assign_as_unblocked(a)
            {
                t.asked_unblocked.push(a);
                let controller = self.obj(a).map_or(self.turn.active, |o| o.controller);
                self.tasks.push(Task::CombatDamage(t));
                self.decide(
                    controller,
                    DecisionKind::Optional {
                        source: a,
                        kind: crate::decision::OptionalKind::AssignAsUnblocked,
                    },
                    "510.1c",
                );
                return;
            }
            if !att.blocked || (blockers.is_empty() && trample) || t.as_unblocked.contains(&a) {
                // CR 510.1b; CR 702.19d: a blocked trampler with no blockers left assigns to the player.
                if player_ok {
                    Self::add_assignment(&mut t, a, player, remaining);
                }
                t.idx += 1;
                t.remaining = None;
                continue;
            }
            if blockers.is_empty() {
                // CR 510.1c: blocked, no blockers remain, no trample: no damage.
                t.idx += 1;
                t.remaining = None;
                continue;
            }
            if blockers.len() == 1 && !trample {
                Self::add_assignment(&mut t, a, DamageRecipient::Creature(blockers[0]), remaining);
                t.idx += 1;
                t.remaining = None;
                continue;
            }
            // Point-by-point division (CR 510.1c, 702.19b).
            let all_lethal = blockers.iter().all(|b| self.lethal_assigned(&t, a, *b));
            let mut recipients: Vec<DamageRecipient> = blockers
                .iter()
                .map(|b| DamageRecipient::Creature(*b))
                .collect();
            if trample && all_lethal && player_ok {
                recipients.push(player);
            }
            if recipients.len() == 1 {
                Self::add_assignment(&mut t, a, recipients[0], 1);
                t.remaining = Some(remaining - 1);
                if remaining == 1 {
                    t.idx += 1;
                    t.remaining = None;
                }
                continue;
            }
            t.remaining = Some(remaining);
            let controller = self.obj(a).map_or(self.turn.active, |o| o.controller);
            self.tasks.push(Task::CombatDamage(t));
            self.decide(
                controller,
                DecisionKind::AssignDamage {
                    source: a,
                    remaining,
                    recipients,
                },
                "510.1c",
            );
            return;
        }
        // CR 510.1d: a blocker blocking several attackers divides its damage
        // among them as its controller chooses, point by point.
        let multi = self.multi_blockers(&t);
        while let Some((b, blocked)) = multi.get(t.idx - attacking.len()) {
            let power = u32::try_from(self.power(*b).max(0)).unwrap_or(0);
            let remaining = t.remaining.unwrap_or(power);
            if remaining == 0 || !self.on_battlefield(*b) {
                t.idx += 1;
                t.remaining = None;
                continue;
            }
            t.remaining = Some(remaining);
            let controller = self.obj(*b).map_or(self.turn.active, |o| o.controller);
            let recipients = blocked
                .iter()
                .map(|a| DamageRecipient::Creature(*a))
                .collect();
            let source = *b;
            self.tasks.push(Task::CombatDamage(t));
            self.decide(
                controller,
                DecisionKind::AssignDamage {
                    source,
                    remaining,
                    recipients,
                },
                "510.1d",
            );
            return;
        }
        // CR 510.1d: each other blocker assigns its damage to the attacker it blocks.
        let blocks = self
            .combat
            .as_ref()
            .map(|c| c.blocks.clone())
            .unwrap_or_default();
        for (b, a) in blocks {
            if !t.participants.contains(&b)
                || !self.obj(a).is_some_and(|o| o.zone == ZoneId::Battlefield)
                || multi.iter().any(|(x, _)| *x == b)
            {
                continue;
            }
            let power = u32::try_from(self.power(b).max(0)).unwrap_or(0);
            Self::add_assignment(&mut t, b, DamageRecipient::Creature(a), power);
        }
        // CR 510.2: all assigned combat damage is dealt simultaneously.
        let mut by_player: Vec<(PlayerId, Vec<ObjectId>)> = Vec::new();
        self.damage_batch = Some(Vec::new());
        for (source, r, n) in std::mem::take(&mut t.assignments) {
            let target = match r {
                DamageRecipient::Creature(id) => Target::Object(id),
                DamageRecipient::Player(p) => Target::Player(p),
            };
            self.deal_damage(source, target, n, true);
            if let DamageRecipient::Player(p) = r
                && n > 0
            {
                match by_player.iter_mut().find(|(q, _)| *q == p) {
                    Some((_, v)) => v.push(source),
                    None => by_player.push((p, vec![source])),
                }
            }
        }
        self.damage_batch = None;
        // "one or more creatures deal combat damage to a player".
        for (player, sources) in by_player {
            self.log(Event::CombatDamageBatch { player, sources });
        }
    }

    /// Zilortha: whether `a` may assign its combat damage as though it
    /// weren't blocked (a non-Human creature its controller controls).
    fn may_assign_as_unblocked(&self, a: ObjectId) -> bool {
        if !self.pool.has_rule_statics() {
            return false;
        }
        let Some(controller) = self.obj(a).map(|o| o.controller) else {
            return false;
        };
        let human = self.has_subtype(a, "Human");
        self.active_rule_statics().iter().any(|(s, c, e)| match e {
            kiln_cards::ir::StaticEffect::Rule(
                kiln_cards::ir::RuleMod::NonHumansAssignAsThoughUnblocked,
            ) => *c == controller && !human,
            // Deathcoil Wurm: this creature itself.
            kiln_cards::ir::StaticEffect::Rule(
                kiln_cards::ir::RuleMod::AssignAsThoughUnblocked,
            ) => *s == a,
            _ => false,
        })
    }

    /// The answer to "assign as though it weren't blocked?".
    pub(crate) fn unblocked_answer(&mut self, mut t: DamageTask, source: ObjectId, yes: bool) {
        if yes {
            t.as_unblocked.push(source);
        }
        self.tasks.push(Task::CombatDamage(t));
    }

    pub(crate) fn damage_answer(&mut self, mut t: DamageTask, r: DamageRecipient) {
        let attacking: Vec<ObjectId> = t
            .participants
            .iter()
            .copied()
            .filter(|id| {
                self.combat
                    .as_ref()
                    .is_some_and(|c| c.attacker(*id).is_some())
            })
            .collect();
        // Past the attackers come blockers dividing their damage (CR 510.1d).
        let a = match attacking.get(t.idx) {
            Some(a) => *a,
            None => match self.multi_blockers(&t).get(t.idx - attacking.len()) {
                Some((b, _)) => *b,
                None => return,
            },
        };
        Self::add_assignment(&mut t, a, r, 1);
        let left = t.remaining.unwrap_or(1) - 1;
        if left == 0 {
            t.idx += 1;
            t.remaining = None;
        } else {
            t.remaining = Some(left);
        }
        self.tasks.push(Task::CombatDamage(t));
    }
}
