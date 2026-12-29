//! Counters (CR 122) and tokens (CR 111)
//! (`docs/03 Architecture/Subsystems/Counters.md`, M3 plan B-D9, B-D10).
//!
//! Counters live in a side table keyed by object id. A zone change makes a
//! new object (CR 400.7), so counters never follow it (CR 122.2): the old
//! id's entries are dropped when the object leaves.

use kiln_cards::ir::CounterKind;
use kiln_types::{ObjectId, PlayerId};

use crate::card::DefId;
use crate::engine::Game;
use crate::events::Event;
use crate::state::{GameObject, ZoneId};

impl Game {
    /// Counters of `kind` on object `id`.
    pub fn counters_on(&self, id: ObjectId, kind: CounterKind) -> u32 {
        self.counters
            .iter()
            .find(|(o, k, _)| *o == id && *k == kind)
            .map_or(0, |(_, _, n)| *n)
    }

    /// Every kind of counter on object `id`, in kind order.
    pub fn counters_of(&self, id: ObjectId) -> Vec<(CounterKind, u32)> {
        self.counters
            .iter()
            .filter(|(o, _, n)| *o == id && *n > 0)
            .map(|(_, k, n)| (*k, *n))
            .collect()
    }

    /// CR 122.6: counters an effect puts on a permanent (or on a card in
    /// exile: suspend's time counters, CR 702.62a), with the replacements
    /// applied (CR 614.1a; Doubling Season, Hardened Scales). Only
    /// multipliers or only additions give the same count in any order (CR
    /// 616.1); the generic counter effect asks for the order when both apply
    /// (`Frame::CounterOrder`), and other paths apply multipliers first, as
    /// tokens do.
    pub(crate) fn add_counters(&mut self, id: ObjectId, kind: CounterKind, n: u32) {
        let mut n = n;
        if n > 0 {
            let reps = self.counter_replacements(id, kind);
            for r in reps.iter().filter(|r| r.4) {
                n = apply_counter_rep(n, r);
            }
            for r in reps.iter().filter(|r| !r.4) {
                n = apply_counter_rep(n, r);
            }
        }
        self.add_counters_raw(id, kind, n);
    }

    /// The replacements that modify counters of `kind` being put on `id`
    /// (CR 614.1a): (source, its definition, ability index, amount, whether
    /// it multiplies; otherwise it adds).
    pub(crate) fn counter_replacements(
        &self,
        id: ObjectId,
        kind: CounterKind,
    ) -> Vec<(ObjectId, DefId, u8, u32, bool)> {
        if !self.pool.has_rule_statics()
            || !self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
        {
            return Vec::new();
        }
        let Some(state) = self.rule_statics() else {
            return Vec::new();
        };
        state
            .rules
            .iter()
            .filter_map(|&(s, c, r)| match self.ability_at(r) {
                Some(kiln_cards::ir::Ability::Static(st)) => match &st.effect {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::CountersMultiplied {
                            counter,
                            on,
                            factor,
                        },
                    ) if counter.is_none_or(|k| k == kind)
                        && self.matches_filter(id, on, c, Some(s)) =>
                    {
                        Some((s, r.def, r.ability, *factor, true))
                    }
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::CountersAdded { counter, on, extra },
                    ) if counter.is_none_or(|k| k == kind)
                        && self.matches_filter(id, on, c, Some(s)) =>
                    {
                        Some((s, r.def, r.ability, *extra, false))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// Counters put without the replacements: a cost, not an
    /// effect (a loyalty ability's +N, CR 606.4).
    pub(crate) fn add_counters_raw(&mut self, id: ObjectId, kind: CounterKind, n: u32) {
        self.bump_layers();
        if n == 0
            || !self
                .obj(id)
                .is_some_and(|o| matches!(o.zone, ZoneId::Battlefield | ZoneId::Exile))
        {
            return;
        }
        match self
            .counters
            .iter_mut()
            .find(|(o, k, _)| *o == id && *k == kind)
        {
            // Loop shortcuts add billions at once (CR 732.2c): saturate.
            Some((_, _, have)) => *have = have.saturating_add(n),
            None => {
                self.counters.push((id, kind, n));
                // Sorted, so the table (and the state hash) doesn't depend on history.
                self.counters.sort_unstable();
            }
        }
        self.log(Event::CountersPut {
            object: id,
            counter: kind,
            amount: n,
        });
    }

    /// Removes up to `n` counters; returns how many were removed (CR 609.3).
    pub(crate) fn remove_counters(&mut self, id: ObjectId, kind: CounterKind, n: u32) -> u32 {
        self.bump_layers();
        let Some(pos) = self
            .counters
            .iter()
            .position(|(o, k, _)| *o == id && *k == kind)
        else {
            return 0;
        };
        let removed = self.counters[pos].2.min(n);
        self.counters[pos].2 -= removed;
        if self.counters[pos].2 == 0 {
            self.counters.remove(pos);
        }
        if removed > 0 {
            self.log(Event::CountersRemoved {
                object: id,
                counter: kind,
                amount: removed,
            });
        }
        removed
    }

    /// CR 122.2: counters cease to exist when their object leaves its zone.
    pub(crate) fn drop_counters(&mut self, id: ObjectId) {
        if !self.counters.is_empty() {
            // Last known information for "if it had no counters" (CR 603.10a).
            if self.pool.tracks_left_counters() {
                let had: Vec<(ObjectId, CounterKind, u32)> = self
                    .counters
                    .iter()
                    .filter(|(o, _, n)| *o == id && *n > 0)
                    .copied()
                    .collect();
                self.left_counters.extend(had);
            }
            self.counters.retain(|(o, _, _)| *o != id);
        }
    }

    /// Whether `id` has (or had, as it left) no counters of `kind`.
    pub(crate) fn had_no_counters(&self, id: ObjectId, kind: CounterKind) -> bool {
        self.counters_on(id, kind) == 0
            && !self
                .left_counters
                .iter()
                .any(|(o, k, n)| *o == id && *k == kind && *n > 0)
    }

    /// Net (power, toughness) change from +1/+1, -1/-1, -0/-1, +1/+0 and
    /// +0/+1 counters (layer 7c, CR 613.4c, 122.1a).
    pub(crate) fn counter_pt(&self, id: ObjectId) -> (i32, i32) {
        if self.counters.is_empty() {
            return (0, 0);
        }
        let n = |k| i64::from(self.counters_on(id, k));
        let both = n(CounterKind::PlusOne) - n(CounterKind::MinusOne);
        let p = both + n(CounterKind::PlusOneZero);
        let t = both - n(CounterKind::MinusZeroOne) + n(CounterKind::PlusZeroOne);
        // Billions of counters from a loop shortcut saturate; they never
        // wrap to 0 (which would kill a huge Walking Ballista, CR 704.5f).
        let clamp =
            |v: i64| i32::try_from(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0);
        (clamp(p), clamp(t))
    }

    /// The replacements that modify `owner` creating tokens of `def` (CR
    /// 614.1a): (source, its definition, ability index, amount, whether it
    /// multiplies; otherwise it adds).
    pub(crate) fn token_replacements(
        &self,
        def: DefId,
        owner: PlayerId,
    ) -> Vec<(ObjectId, DefId, u8, u32, bool)> {
        let Some(state) = self.rule_statics() else {
            return Vec::new();
        };
        let token = self.def(def);
        state
            .rules
            .iter()
            .filter(|(_, c, _)| *c == owner)
            .filter_map(|&(id, _, r)| match self.ability_at(r) {
                Some(kiln_cards::ir::Ability::Static(s)) => match &s.effect {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::TokensMultiplied(f),
                    ) => Some((id, r.def, r.ability, *f, true)),
                    kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::TokensAdded {
                        subtype,
                        extra,
                    }) if token.type_line.has_subtype(subtype) => {
                        Some((id, r.def, r.ability, *extra, false))
                    }
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::ExtraTokenCreated(_),
                    ) => Some((id, r.def, r.ability, 1, false)),
                    // Commutes with multipliers (a linear map of the counts).
                    kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::OneOfEach(_)) => {
                        Some((id, r.def, r.ability, 1, true))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// CR 111.2: creates `n` tokens owned and controlled by `owner`, on the
    /// battlefield, with the replacements applied. Only multipliers or only
    /// additions give the same count in any order (CR 616.1); an effect
    /// creating tokens asks for the order when both apply.
    pub(crate) fn create_tokens(
        &mut self,
        def: DefId,
        owner: PlayerId,
        n: u32,
    ) -> smallvec::SmallVec<[ObjectId; 2]> {
        let mut n = n;
        let mut extra: Vec<(DefId, u32)> = Vec::new();
        if n > 0 && self.pool.has_rule_statics() {
            let reps = self.token_replacements(def, owner);
            for r in reps.iter().filter(|r| r.4) {
                self.apply_token_rep(def, &mut n, &mut extra, r);
            }
            for r in reps.iter().filter(|r| !r.4) {
                self.apply_token_rep(def, &mut n, &mut extra, r);
            }
        }
        let made = self.create_tokens_raw(def, owner, n);
        self.create_extra_tokens(owner, &extra);
        made
    }

    /// The predefined token a replacement adds besides the tokens being
    /// created (Peregrin Took's Food), if it's that kind of replacement.
    fn extra_token_of(&self, def: DefId, ability: u8) -> Option<DefId> {
        match self.def(def).abilities.get(usize::from(ability)) {
            Some(kiln_cards::ir::Ability::Static(kiln_cards::ir::StaticAbility {
                effect:
                    kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::ExtraTokenCreated(name)),
                ..
            })) => self
                .pool
                .token(&kiln_cards::ir::TokenSpec::Predefined(name.clone())),
            _ => None,
        }
    }

    /// Applies one token replacement (CR 614.1a): a multiplier scales the
    /// tokens and any extra ones already added; an addition adds to the
    /// tokens, or one extra token of another kind (Peregrin Took).
    pub(crate) fn apply_token_rep(
        &self,
        token: DefId,
        n: &mut u32,
        extra: &mut Vec<(DefId, u32)>,
        r: &(ObjectId, DefId, u8, u32, bool),
    ) {
        let &(_, def, ability, k, times) = r;
        // Academy Manufactor: the tokens of these kinds, in all, become that
        // many of each kind.
        if let Some(kiln_cards::ir::Ability::Static(kiln_cards::ir::StaticAbility {
            effect: kiln_cards::ir::StaticEffect::Rule(kiln_cards::ir::RuleMod::OneOfEach(kinds)),
            ..
        })) = self.def(def).abilities.get(usize::from(ability))
        {
            let ids: Vec<DefId> = kinds
                .iter()
                .filter_map(|k| {
                    self.pool
                        .token(&kiln_cards::ir::TokenSpec::Predefined(k.clone()))
                })
                .collect();
            let main = ids.contains(&token);
            let total = extra
                .iter()
                .filter(|e| ids.contains(&e.0))
                .fold(if main { *n } else { 0 }, |a, e| a.saturating_add(e.1));
            if total == 0 {
                return;
            }
            if main {
                *n = total;
                extra.retain(|e| e.0 != token);
            }
            for &kind in ids.iter().filter(|x| !main || **x != token) {
                match extra.iter_mut().find(|e| e.0 == kind) {
                    Some(e) => e.1 = total,
                    None => extra.push((kind, total)),
                }
            }
            return;
        }
        if times {
            *n = n.saturating_mul(k);
            for e in extra.iter_mut() {
                e.1 = e.1.saturating_mul(k);
            }
        } else if let Some(t) = self.extra_token_of(def, ability) {
            match extra.iter_mut().find(|e| e.0 == t) {
                Some(e) => e.1 = e.1.saturating_add(k),
                None => extra.push((t, k)),
            }
        } else {
            *n = n.saturating_add(k);
        }
    }

    /// Creates the extra tokens replacements added (part of the same event,
    /// so not replaced again; CR 614.5).
    pub(crate) fn create_extra_tokens(&mut self, owner: PlayerId, extra: &[(DefId, u32)]) {
        for &(def, k) in extra {
            self.create_tokens_raw(def, owner, k);
        }
    }

    /// CR 111.2: creates exactly `n` tokens (replacements already applied).
    pub(crate) fn create_tokens_raw(
        &mut self,
        def: DefId,
        owner: PlayerId,
        n: u32,
    ) -> smallvec::SmallVec<[ObjectId; 2]> {
        self.bump_layers();
        let mut made = smallvec::SmallVec::new();
        for _ in 0..n {
            let timestamp = self.next_timestamp();
            let id = self.objects.alloc(GameObject {
                def,
                owner,
                controller: owner,
                zone: ZoneId::Battlefield,
                tapped: false,
                damage: 0,
                deathtouch_damage: false,
                control_since: self.turn.number,
                timestamp,
            });
            self.battlefield.push(id);
            made.push(id);
            // A token enters the battlefield as it's created (CR 111.1):
            // "that entered this turn" (Ocelot Pride, power-up) counts it.
            if self.pool.tracks_power_up() {
                self.entered_this_turn.push(id);
            }
            // CR 614.1c, 111.1: a token enters too (Metallic Mimic).
            if self.pool.has_replacements() {
                self.add_extra_entering_counters(id);
            }
            // Logging can run trigger checks that read (and cache) the
            // layers, so each token bumps the epoch once it exists.
            self.bump_layers();
            // CR 111.1: "if you created a token this turn" (the player
            // whose effect made it, its owner here).
            if self.pool.tracks_tokens_created() && !self.tokens_created_this_turn.contains(&owner)
            {
                self.tokens_created_this_turn.push(owner);
            }
            self.log(Event::TokenCreated {
                player: owner,
                object: id,
                def,
            });
        }
        made
    }

    /// CR 704.5d: tokens in a zone other than the battlefield.
    /// Also copies of cards outside the stack and battlefield (CR 704.5e).
    pub(crate) fn tokens_off_battlefield(&self) -> Vec<ObjectId> {
        let mut out: Vec<ObjectId> = self
            .tokens_off_field
            .iter()
            .copied()
            .filter(|id| self.obj(*id).is_some_and(|o| o.zone != ZoneId::Battlefield))
            .collect();
        out.extend(self.copies.iter().copied().filter(|id| {
            self.obj(*id)
                .is_some_and(|o| !matches!(o.zone, ZoneId::Battlefield | ZoneId::Stack))
        }));
        out
    }

    /// CR 704.5d: the token ceases to exist.
    pub(crate) fn cease_to_exist(&mut self, id: ObjectId) {
        let Some(zone) = self.obj(id).map(|o| o.zone) else {
            return;
        };
        self.detach_object(id, zone);
        self.commander_moved(id, None, zone);
        self.objects.free(id);
        self.drop_counters(id);
        self.bump_layers();
        self.tokens_off_field.retain(|x| *x != id);
        if !self.copies.is_empty() {
            self.copies.retain(|x| *x != id);
        }
    }

    /// CR 704.5q: permanents with both +1/+1 and -1/-1 counters, and how many pairs to remove.
    pub(crate) fn counter_pairs(&self) -> Vec<(ObjectId, u32)> {
        if self.counters.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<(ObjectId, u32)> = Vec::new();
        for (id, _, _) in &self.counters {
            if out.last().is_some_and(|(o, _)| o == id) {
                continue;
            }
            let n = self
                .counters_on(*id, CounterKind::PlusOne)
                .min(self.counters_on(*id, CounterKind::MinusOne));
            if n > 0 {
                out.push((*id, n));
            }
        }
        out
    }
}

/// One counter replacement applied to a count: a multiplier or an addition.
pub(crate) fn apply_counter_rep(n: u32, r: &(ObjectId, DefId, u8, u32, bool)) -> u32 {
    if r.4 {
        n.saturating_mul(r.3)
    } else {
        n.saturating_add(r.3)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kiln_cards::ir::CounterKind;
    use kiln_types::PlayerId;

    use crate::{CardPool, GameBuilder, PermanentOpts};

    /// A loop shortcut adds billions of counters at once (CR 732.2c): the
    /// count saturates and power and toughness stay at their maximum, never
    /// wrapping to 0 (which would put a huge Walking Ballista into the
    /// graveyard, CR 704.5f).
    #[test]
    fn counters_from_shortcuts_saturate() {
        let pool = Arc::new(CardPool::test_set());
        let bear = pool
            .by_name("Test Bear")
            .unwrap_or_else(|| panic!("Test Bear"));
        let mut g = GameBuilder::new(pool, 2)
            .permanent(PlayerId(0), bear, PermanentOpts::default())
            .build();
        let id = g.view(PlayerId(0)).battlefield()[0];
        g.add_counters(id, CounterKind::PlusOne, u32::MAX);
        g.add_counters(id, CounterKind::PlusOne, u32::MAX);
        assert_eq!(g.counters_on(id, CounterKind::PlusOne), u32::MAX);
        assert_eq!(g.counter_pt(id), (i32::MAX, i32::MAX));
        assert_eq!(g.power(id), i32::MAX);
        assert_eq!(g.toughness(id), i32::MAX);
    }
}
