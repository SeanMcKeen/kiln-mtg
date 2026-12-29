//! Attachments: Auras (CR 303.4), Equipment (CR 301.5) and the state-based
//! actions for illegal attachments (CR 704.5m–p; M5 plan L9).
//!
//! Attachments live in `Game::attachments` as `(attached object, host,
//! bound)`. `bound` marks an Aura whose enchant ability now only allows the
//! object its own effect put onto the battlefield (Animate Dead). Entries for
//! objects that left the battlefield are kept until cleanup, so "enchanted
//! creature" still means something to a leaves-the-battlefield trigger
//! (last known information, CR 603.10).

use kiln_cards::ir::{TargetKind, ZoneName};
use kiln_types::{ObjectId, PlayerId};

use crate::engine::Game;
use crate::events::Event;
use crate::state::{Target, ZoneId};

impl Game {
    /// What `id` is attached to, if anything.
    pub(crate) fn attached_to(&self, id: ObjectId) -> Option<Target> {
        self.attachments
            .iter()
            .find(|(a, _, _)| *a == id)
            .map(|(_, h, _)| *h)
    }

    /// Whether `source` is attached to `host` ("enchanted/equipped creature").
    pub(crate) fn is_attached_to(&self, source: Option<ObjectId>, host: ObjectId) -> bool {
        source.is_some_and(|s| {
            self.attachments
                .iter()
                .any(|(a, h, _)| *a == s && *h == Target::Object(host))
        })
    }

    /// CR 303.4b: whether an Aura is attached to `host` (it's "enchanted").
    pub(crate) fn is_enchanted(&self, host: ObjectId) -> bool {
        self.attachments
            .iter()
            .any(|(a, h, _)| *h == Target::Object(host) && self.has_subtype(*a, "Aura"))
    }

    /// CR 701.3: attach `what` to `host` (moving it if it was attached elsewhere).
    pub(crate) fn attach(&mut self, what: ObjectId, host: Target, bound: bool) {
        self.attachments.retain(|(a, _, _)| *a != what);
        self.attachments.push((what, host, bound));
        self.bump_layers();
        self.log(Event::Attached {
            object: what,
            to: host,
        });
        // "You control enchanted [permanent]" (layer 2, CR 613.1b).
        if let Target::Object(h) = host
            && let Some(o) = self.obj(what).copied()
            && self.def(o.def).abilities.iter().any(|a| {
                matches!(
                    a,
                    kiln_cards::ir::Ability::Static(s)
                        if s.effect == kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::ControlEnchanted
                        )
                )
            })
        {
            self.end_stale_attached_control();
            self.gain_control(
                h,
                o.controller,
                crate::layers::Duration::WhileAttached(what),
            );
        }
    }

    pub(crate) fn unattach(&mut self, what: ObjectId) {
        let before = self.attachments.len();
        self.attachments.retain(|(a, _, _)| *a != what);
        if self.attachments.len() != before {
            self.bump_layers();
        }
    }

    /// Cleanup: forget attachments of objects that no longer exist.
    pub(crate) fn prune_attachments(&mut self) {
        let objects = &self.objects;
        self.attachments
            .retain(|(a, _, _)| objects.get(*a).is_some());
    }

    pub(crate) fn has_subtype(&self, id: ObjectId, sub: &str) -> bool {
        self.chars(id)
            .is_some_and(|c| c.type_line().has_subtype(sub))
    }

    /// Whether Aura `aura` may be attached to `host` now (CR 303.4c, 702.5a,
    /// 702.16c).
    /// CR 303.4f: the objects Aura card `id` could enchant as it enters
    /// without being cast, if it is one whose host isn't chosen yet.
    /// (Auras that enchant players aren't in the pool.)
    pub(crate) fn aura_hosts(&self, id: ObjectId) -> Option<Vec<ObjectId>> {
        let o = self.obj(id)?;
        if matches!(o.zone, ZoneId::Battlefield | ZoneId::Stack) {
            return None;
        }
        self.def(o.def).enchant.as_ref()?;
        if self.entering_hosts.iter().any(|(a, _)| *a == id) {
            return None;
        }
        let graveyards = self
            .players
            .iter()
            .flat_map(|p| p.graveyard.iter().copied());
        Some(
            self.battlefield
                .iter()
                .copied()
                .chain(graveyards)
                .filter(|h| *h != id && self.aura_legal(id, Target::Object(*h), false))
                .collect(),
        )
    }

    pub(crate) fn aura_legal(&self, aura: ObjectId, host: Target, bound: bool) -> bool {
        let Some(c) = self.chars(aura) else {
            return false;
        };
        let controller = c.controller();
        let def = self.def(c.def_id());
        match host {
            Target::Player(p) => {
                matches!(&def.enchant, Some(spec) if matches!(&spec.what,
                    TargetKind::Player(rel) if self.player_rel(*rel, controller, p)))
                    && self.in_game(p)
            }
            Target::StackAbility { .. } => false,
            Target::Object(h) => {
                let Some(o) = self.obj(h) else { return false };
                // CR 702.16c: not by an Aura with a quality it has protection from.
                if o.zone == ZoneId::Battlefield && self.protected_from(h, def, controller) {
                    return false;
                }
                if bound {
                    return o.zone == ZoneId::Battlefield;
                }
                match def.enchant.as_ref().map(|s| &s.what) {
                    Some(TargetKind::Object(f)) => {
                        let zone_ok = match f.zone {
                            None | Some(ZoneName::Battlefield) => o.zone == ZoneId::Battlefield,
                            Some(ZoneName::Graveyard) => matches!(o.zone, ZoneId::Graveyard(_)),
                            Some(_) => false,
                        };
                        zone_ok && self.matches_filter(h, f, controller, Some(aura))
                    }
                    Some(TargetKind::Any) => o.zone == ZoneId::Battlefield,
                    _ => false,
                }
            }
        }
    }

    /// CR 704.5m–p: Auras to put into graveyards, and objects to unattach.
    pub(crate) fn attachment_sbas(&self) -> (Vec<ObjectId>, Vec<ObjectId>) {
        let mut auras = Vec::new();
        let mut unattach = Vec::new();
        for &id in &self.battlefield {
            if !self.has_subtype(id, "Aura") {
                continue;
            }
            match self.attachments.iter().find(|(a, _, _)| *a == id) {
                // CR 704.5m: attached illegally, or not attached.
                Some(&(_, host, bound)) if self.aura_legal(id, host, bound) => {}
                _ => auras.push(id),
            }
        }
        // CR 704.5y: of the Roles one player controls on a permanent, only
        // the newest stays.
        let roles: Vec<(ObjectId, Target, Option<PlayerId>, u64)> = self
            .battlefield
            .iter()
            .filter(|id| !auras.contains(id) && self.has_subtype(**id, "Role"))
            .filter_map(|&id| {
                let host = self.attachments.iter().find(|(a, _, _)| *a == id)?.1;
                let o = self.obj(id)?;
                Some((
                    id,
                    host,
                    self.chars(id).map(|c| c.controller()),
                    o.timestamp,
                ))
            })
            .collect();
        for &(id, host, ctl, ts) in &roles {
            if roles
                .iter()
                .any(|&(o, h, c, t)| o != id && h == host && c == ctl && t > ts)
            {
                auras.push(id);
            }
        }
        for &(a, host, _) in &self.attachments {
            if self.obj(a).is_none_or(|o| o.zone != ZoneId::Battlefield)
                || self.has_subtype(a, "Aura")
            {
                continue;
            }
            let legal = match host {
                // CR 704.5n: Equipment (not itself a creature, CR 301.5c)
                // attached to a creature that isn't protected from it.
                Target::Object(h) if self.has_subtype(a, "Equipment") => {
                    !self.is_creature(a)
                        && self.obj(h).is_some_and(|o| o.zone == ZoneId::Battlefield)
                        && self.is_creature(h)
                        && self.chars(a).is_some_and(|c| {
                            !self.protected_from(h, self.def(c.def_id()), c.controller())
                        })
                }
                // CR 704.5p: anything else attached becomes unattached.
                _ => false,
            };
            if !legal {
                unattach.push(a);
            }
        }
        (auras, unattach)
    }

    /// Effect::Attach: attach the source to `host` if it can be (CR 701.3b).
    pub(crate) fn attach_source(&mut self, source: ObjectId, host: ObjectId, bound: bool) {
        if self
            .obj(source)
            .is_none_or(|o| o.zone != ZoneId::Battlefield)
            || self.obj(host).is_none_or(|o| o.zone != ZoneId::Battlefield)
        {
            return;
        }
        // CR 702.151b: an Equipment with reconfigure may attach while a creature.
        let reconfigures = self.obj_def(source).is_some_and(|d| {
            d.abilities.iter().any(|a| {
                matches!(
                    a,
                    kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::Reconfigure(_))
                )
            })
        });
        if self.has_subtype(source, "Equipment")
            && (!self.is_creature(host) || (self.is_creature(source) && !reconfigures))
        {
            return;
        }
        self.attach(source, Target::Object(host), bound);
    }

    /// Animate Dead: the card the source enchants returns to the battlefield
    /// under `controller`'s control (tapped for Dance of the Dead), and the
    /// source is attached to it.
    pub(crate) fn return_attached(&mut self, source: ObjectId, controller: PlayerId, tapped: bool) {
        if self
            .obj(source)
            .is_none_or(|o| o.zone != ZoneId::Battlefield)
        {
            return;
        }
        let Some(Target::Object(card)) = self.attached_to(source) else {
            return;
        };
        if self
            .obj(card)
            .is_none_or(|o| !matches!(o.zone, ZoneId::Graveyard(_)))
            // Grafdigger's Cage: it can't enter (the Aura then has no host, CR 704.5m).
            || self.entering_prohibited(card)
        {
            return;
        }
        let counters = self.entering_counters(card, ZoneId::Battlefield);
        // CR 110.5b: it enters tapped if the effect says so (not tapped after
        // entering, so nothing sees it become tapped).
        let entered = self.move_object_with(card, ZoneId::Battlefield, true, |g, new| {
            if tapped && let Some(n) = g.objects.get_mut(new) {
                n.tapped = true;
            }
            g.add_entering_counters(new, &counters);
        });
        if let Some(new) = entered {
            self.set_controller(new, controller);
            self.attach(source, Target::Object(new), true);
        }
    }

    // ---- phasing (CR 702.26) -------------------------------------------------

    /// CR 702.26b: `id` phases out, along with what's attached to it
    /// (CR 702.26g). No zone change happens (CR 702.26d).
    pub(crate) fn phase_out(&mut self, id: ObjectId) {
        let Some(o) = self.obj(id).copied() else {
            return;
        };
        if o.zone != ZoneId::Battlefield || !self.battlefield.contains(&id) {
            return;
        }
        self.battlefield.retain(|x| *x != id);
        self.phased_out.push((id, o.controller));
        if let Some(c) = &mut self.combat {
            c.remove(id);
        }
        self.bump_layers();
        let attached: Vec<ObjectId> = self
            .attachments
            .iter()
            .filter(|(_, h, _)| *h == Target::Object(id))
            .map(|(a, _, _)| *a)
            .collect();
        for a in attached {
            self.phase_out(a);
        }
    }

    /// CR 502.1: permanents `p` controlled as they phased out phase in.
    pub(crate) fn phase_in(&mut self, p: PlayerId) {
        if self.phased_out.is_empty() {
            return;
        }
        let back: Vec<ObjectId> = self
            .phased_out
            .iter()
            .filter(|(_, c)| *c == p)
            .map(|(id, _)| *id)
            .collect();
        self.phased_out.retain(|(_, c)| *c != p);
        for id in back {
            if self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield) {
                self.battlefield.push(id);
            }
        }
        self.bump_layers();
    }

    /// Whether `p` is under a player rule now.
    /// Whether `p` is under `rule`, from an effect or a static ability
    /// (Platinum Angel).
    pub(crate) fn player_has_rule(
        &self,
        p: PlayerId,
        rule: kiln_cards::ir::PlayerRuleKind,
    ) -> bool {
        self.has_player_rule(p, rule)
            || (self.pool.has_rule_statics()
                && self.active_rule_statics().iter().any(|(_, controller, e)| {
                    matches!(e, kiln_cards::ir::StaticEffect::PlayerRule { who, rule: r }
                        if *r == rule && self.player_rel(*who, *controller, p))
                }))
    }

    /// The player's maximum hand size after "your maximum hand size is
    /// reduced by N" effects (CR 402.2).
    pub(crate) fn max_hand_size(&self, p: PlayerId) -> u32 {
        let mut n = i64::from(self.rules.max_hand_size);
        if self.pool.has_rule_statics() {
            for (_, controller, e) in self.active_rule_statics() {
                if let kiln_cards::ir::StaticEffect::PlayerRule {
                    who,
                    rule: kiln_cards::ir::PlayerRuleKind::MaxHandSizeChange(d),
                } = e
                    && self.player_rel(*who, controller, p)
                {
                    n += i64::from(*d);
                }
            }
        }
        u32::try_from(n.max(0)).unwrap_or(0)
    }

    pub(crate) fn has_player_rule(
        &self,
        p: PlayerId,
        rule: kiln_cards::ir::PlayerRuleKind,
    ) -> bool {
        (!self.player_rules.is_empty()
            && self
                .player_rules
                .iter()
                .any(|(q, r, _)| *q == p && *r == rule))
            || self
                .player_rules_eot
                .iter()
                .any(|(q, r)| *q == p && *r == rule)
            || (!self.player_rules_forever.is_empty()
                && self
                    .player_rules_forever
                    .iter()
                    .any(|(q, r)| *q == p && *r == rule))
    }
}
