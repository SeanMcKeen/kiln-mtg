//! Replacement effects (CR 614, 616) and the rule statics M4 needs
//! (`docs/03 Architecture/Subsystems/Replacement & Prevention.md`, M4 plan R1–R6).
//!
//! - Draws a replacement could change are [`DrawTask`]s: one applicable
//!   replacement applies; several are a `ChooseReplacement` decision for the
//!   affected player (CR 616.1). The replacements already applied travel with
//!   the modified event in the effect context (CR 614.5, 616.1f).
//! - "Enters tapped" modifies the zone move itself (CR 614.1c–d, 614.12).
//! - "Instead" replacements of entering (Mox Diamond) run as an effect in place
//!   of the move.
//! - "Skip your [step]" (CR 614.10) and "doesn't untap" (CR 502.3) are checks.

use kiln_cards::ir::{self, Ability, Effect, ReplaceEvent, StaticEffect};
use kiln_types::{ObjectId, PlayerId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::DefId;
use crate::decision::DecisionKind;
use crate::effects::{AbilityRef, EffectCtx, EffectTask};
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::state::Step;
use crate::triggers::{def_matches, step_is};

/// One replacement ability of one object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReplacementRef {
    pub source: ObjectId,
    pub def: DefId,
    pub ability: u8,
}

/// Replacements already applied to an event and the events that replaced it (CR 614.5).
pub(crate) type Applied = SmallVec<[ReplacementRef; 1]>;

/// Drawing one card, which a replacement effect may change (CR 614.11).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct DrawTask {
    pub player: PlayerId,
    pub applied: Applied,
}

impl Game {
    /// The replacement abilities of a definition, by ability index.
    fn replacements(&self, def: DefId) -> impl Iterator<Item = (u8, &ir::ReplacementAbility)> {
        self.def(def)
            .abilities
            .iter()
            .enumerate()
            .filter_map(|(i, a)| match a {
                Ability::Replacement(r) => Some((u8::try_from(i).ok()?, r)),
                _ => None,
            })
    }

    /// The static abilities of permanents on the battlefield, with their
    /// source and controller. Conditional statics aren't supported yet.
    fn statics(&self) -> impl Iterator<Item = (ObjectId, PlayerId, &StaticEffect)> {
        self.battlefield
            .iter()
            .filter_map(|&id| self.obj(id).map(|o| (id, o.controller)))
            .flat_map(move |(id, controller)| {
                self.abilities_of(id)
                    .into_iter()
                    .filter_map(move |(_, a)| match a {
                        Ability::Static(s) if s.condition.is_none() => {
                            Some((id, controller, &s.effect))
                        }
                        _ => None,
                    })
            })
    }

    /// The resolution context of a replacement's "instead" effect; the
    /// affected player is its "that player".
    fn replacement_ctx(
        &self,
        r: ReplacementRef,
        controller: PlayerId,
        affected: PlayerId,
        applied: &[ReplacementRef],
    ) -> EffectCtx {
        let mut ctx = EffectCtx::new(
            AbilityRef {
                def: r.def,
                ability: r.ability,
            },
            r.source,
            controller,
        );
        ctx.triggering_player = Some(affected);
        ctx.applied = applied.iter().copied().chain([r]).collect();
        ctx
    }

    // ---- draws (CR 614.11) ---------------------------------------------------

    /// The replacement effects that would apply to `p` drawing a card now.
    pub(crate) fn draw_replacements(
        &self,
        p: PlayerId,
        applied: &[ReplacementRef],
    ) -> SmallVec<[ReplacementRef; 2]> {
        let mut out = SmallVec::new();
        if !self.pool.has_replacements() {
            return out;
        }
        let first_in_draw_step =
            p == self.turn.active && self.turn.step == Step::Draw && !self.drew_in_draw_step;
        for &source in &self.battlefield {
            let Some(o) = self.obj(source) else { continue };
            for (aref, a) in self.abilities_of(source) {
                let Ability::Replacement(r) = a else { continue };
                let ReplaceEvent::WouldDraw {
                    by,
                    except_first_in_draw_step,
                    from_graveyard: false,
                } = &r.event
                else {
                    continue;
                };
                let rref = ReplacementRef {
                    source,
                    def: aref.def,
                    ability: aref.ability,
                };
                if applied.contains(&rref)
                    || !self.player_rel(*by, o.controller, p)
                    || (*except_first_in_draw_step && first_in_draw_step)
                {
                    continue;
                }
                if let Some(c) = &r.condition {
                    let ctx = self.replacement_ctx(rref, o.controller, p, applied);
                    if !self.condition(&ctx, c) {
                        continue;
                    }
                }
                out.push(rref);
            }
        }
        // CR 702.52a: dredge functions while its card is in the drawing
        // player's graveyard.
        for &source in &self.player(p).graveyard {
            let Some(o) = self.obj(source) else { continue };
            for (i, a) in self.def(o.def).abilities.iter().enumerate() {
                let Ability::Replacement(r) = a else { continue };
                if !matches!(
                    r.event,
                    ReplaceEvent::WouldDraw {
                        from_graveyard: true,
                        ..
                    }
                ) {
                    continue;
                }
                let Ok(ability) = u8::try_from(i) else {
                    continue;
                };
                let rref = ReplacementRef {
                    source,
                    def: o.def,
                    ability,
                };
                if applied.contains(&rref) {
                    continue;
                }
                if let Some(c) = &r.condition {
                    let ctx = self.replacement_ctx(rref, o.owner, p, applied);
                    if !self.condition(&ctx, c) {
                        continue;
                    }
                }
                out.push(rref);
            }
        }
        out
    }

    pub(crate) fn draw_task_step(&mut self, t: DrawTask) {
        if !self.in_game(t.player) {
            return;
        }
        let reps = self.draw_replacements(t.player, &t.applied);
        match reps.as_slice() {
            [] => {
                // CR 903.9b: a commander drawn may go to the command zone instead.
                if let Some((owner, kind)) = self.draw_question(t.player) {
                    self.tasks.push(Task::Draw(t));
                    self.decide(owner, kind, "903.9b");
                } else {
                    self.draw(t.player);
                }
            }
            [r] => self.apply_draw_replacement(&t, *r),
            _ => {
                let player = t.player;
                let options = reps.iter().map(|r| (r.source, r.def, r.ability)).collect();
                self.tasks.push(Task::Draw(t));
                // CR 616.1: the affected player chooses one to apply.
                self.decide(player, DecisionKind::ChooseReplacement { options }, "616.1");
            }
        }
    }

    pub(crate) fn draw_task_answer(&mut self, t: &DrawTask, option: usize) {
        let reps = self.draw_replacements(t.player, &t.applied);
        if let Some(r) = reps.get(option) {
            self.apply_draw_replacement(t, *r);
        }
    }

    /// CR 614.6: the draw never happens; the replacement's effect does,
    /// carrying what has been applied so far (CR 616.1f).
    fn apply_draw_replacement(&mut self, t: &DrawTask, r: ReplacementRef) {
        // A card in a graveyard is its owner's (dredge, CR 702.52a).
        let controller = self.obj(r.source).map_or(t.player, |o| {
            if o.zone == crate::state::ZoneId::Graveyard(o.owner) {
                o.owner
            } else {
                o.controller
            }
        });
        let ctx = self.replacement_ctx(r, controller, t.player, &t.applied);
        self.log(Event::Replaced {
            source: r.source,
            def: r.def,
            ability: r.ability,
        });
        self.tasks
            .push(Task::Effect(Box::new(EffectTask::new(ctx))));
    }

    // ---- entering the battlefield (CR 614.1c–d, 614.12) ------------------------

    /// "Lands you control enter untapped" (CR 614.1c): a land card `def`
    /// entering under `controller`'s control does, whatever would tap it.
    pub(crate) fn enters_untapped(&self, def: DefId, controller: PlayerId) -> bool {
        self.pool.has_rule_statics()
            && self.def(def).is(kiln_types::CardType::Land)
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c == controller && matches!(e, StaticEffect::Rule(ir::RuleMod::LandsEnterUntapped))
            })
    }

    /// Whether a permanent with definition `def` entering under `controller`'s
    /// control enters tapped: its own "enters tapped" or another permanent's
    /// (CR 614.12: an effect from another source doesn't apply to itself).
    pub(crate) fn enters_tapped(&self, def: DefId, controller: PlayerId, id: ObjectId) -> bool {
        let taps = |r: &ir::ReplacementAbility| {
            matches!(r.instead, Effect::EntersTapped) && r.condition.is_none()
        };
        // Its own "enters tapped unless [condition]" (check lands, battle lands):
        // the condition is checked as it would enter, so it doesn't count itself.
        let self_taps = |i: u8, r: &ir::ReplacementAbility| {
            matches!(r.instead, Effect::EntersTapped)
                && r.condition.as_ref().is_none_or(|c| {
                    let ctx = crate::effects::EffectCtx::new(
                        crate::effects::AbilityRef { def, ability: i },
                        id,
                        controller,
                    );
                    self.condition(&ctx, c)
                })
        };
        self.replacements(def).any(|(i, r)| {
            matches!(&r.event, ReplaceEvent::WouldEnter(f) if f.this) && self_taps(i, r)
        }) || self.battlefield.iter().any(|&s| {
            self.obj(s).is_some_and(|o| {
                self.abilities_of(s).iter().any(|(_, a)| {
                    matches!(a, Ability::Replacement(r) if taps(r)
                            && matches!(&r.event, ReplaceEvent::WouldEnter(f)
                                if !f.this && def_matches(self, def, controller, f, o.controller)))
                })
            })
        })
    }

    /// "Each other creature you control of the chosen type enters with an
    /// additional +1/+1 counter on it" (Metallic Mimic; CR 614.1c, 614.12):
    /// the counters other permanents' replacements give `id` as it enters.
    /// Run as it enters, before the event is logged, so it enters with them.
    pub(crate) fn add_extra_entering_counters(&mut self, id: ObjectId) {
        let mut add: SmallVec<[(ir::CounterKind, u32); 1]> = SmallVec::new();
        for &source in &self.battlefield {
            if source == id {
                continue;
            }
            let Some(o) = self.obj(source) else { continue };
            for (_, a) in self.abilities_of(source) {
                if let Ability::Replacement(r) = a
                    && r.condition.is_none()
                    && let (
                        ReplaceEvent::WouldEnter(f),
                        Effect::EntersWithCounters {
                            counter,
                            amount: ir::Quantity::Fixed(n),
                        },
                    ) = (&r.event, &r.instead)
                    && !f.this
                    && self.matches_filter(id, f, o.controller, Some(source))
                {
                    add.push((*counter, u32::try_from(*n).unwrap_or(0)));
                }
            }
        }
        for (kind, n) in add {
            self.add_counters(id, kind, n);
        }
    }

    /// A self-replacement that replaces this object entering ("If this would
    /// enter, … instead"): its ability index.
    fn enter_instead(&self, def: DefId) -> Option<u8> {
        self.replacements(def).find_map(|(i, r)| {
            (matches!(&r.event, ReplaceEvent::WouldEnter(f) if f.this)
                && !matches!(
                    r.instead,
                    Effect::EntersTapped | Effect::EntersWithCounters { .. }
                ))
            .then_some(i)
        })
    }

    /// If `id` entering the battlefield under `controller`'s control is
    /// replaced (and that replacement hasn't been applied yet), starts the
    /// replacement's effect and returns true: the move doesn't happen.
    pub(crate) fn replace_entering(
        &mut self,
        id: ObjectId,
        controller: PlayerId,
        applied: &[ReplacementRef],
    ) -> bool {
        if !self.pool.has_replacements() {
            return false;
        }
        let Some(o) = self.obj(id).copied() else {
            return false;
        };
        let Some(ability) = self.enter_instead(o.def) else {
            return false;
        };
        let r = ReplacementRef {
            source: id,
            def: o.def,
            ability,
        };
        if applied.contains(&r) {
            return false;
        }
        let mut ctx = self.replacement_ctx(r, controller, controller, applied);
        ctx.triggering_object = Some(id);
        self.log(Event::Replaced {
            source: id,
            def: o.def,
            ability,
        });
        self.tasks
            .push(Task::Effect(Box::new(EffectTask::new(ctx))));
        true
    }

    // ---- "exile it instead" (CR 614.1a) ------------------------------------------

    /// Where object `id` moving from `from` to `to` actually goes: Rest in
    /// Peace and Leyline of the Void exile what would go to a graveyard;
    /// Containment Priest exiles a nontoken creature entering without being
    /// cast (a move from the stack is a resolving spell). Several such
    /// replacements have the same result, so their order doesn't matter
    /// (Open Questions Q28).
    pub(crate) fn zone_replacement(
        &self,
        id: ObjectId,
        from: crate::state::ZoneId,
        to: crate::state::ZoneId,
    ) -> crate::state::ZoneId {
        use crate::state::ZoneId;
        // "If that creature would die this turn, exile it instead" (CR 614.1a).
        if from == ZoneId::Battlefield
            && matches!(to, ZoneId::Graveyard(_))
            && !self.exile_if_dies.is_empty()
            && self.exile_if_dies.contains(&id)
        {
            return ZoneId::Exile;
        }
        // CR 122.1h: a finality counter exiles it instead.
        if from == ZoneId::Battlefield
            && matches!(to, ZoneId::Graveyard(_))
            && self.counters_on(id, ir::CounterKind::Finality) > 0
        {
            return ZoneId::Exile;
        }
        // Yawgmoth's Will: cards that would go to this player's graveyard are exiled.
        if let ZoneId::Graveyard(p) = to
            && from != ZoneId::Exile
            && self.has_player_rule(p, ir::PlayerRuleKind::GraveyardExileInstead)
        {
            return ZoneId::Exile;
        }
        if !self.pool.has_zone_replacements() {
            return to;
        }
        let to_graveyard = matches!(to, ZoneId::Graveyard(_));
        let entering = to == ZoneId::Battlefield && from != ZoneId::Stack;
        if !to_graveyard && !entering {
            return to;
        }
        // "If this card would be put into a graveyard from anywhere, exile it
        // instead" works in every zone (CR 113.6b); "if ~ would die" only
        // from the battlefield (CR 700.4).
        if to_graveyard
            && let Some(o) = self.obj(id)
            && self.def(o.def).abilities.iter().any(|a| {
                matches!(a, Ability::Replacement(r)
                    if matches!(&r.event, ReplaceEvent::WouldGoToGraveyard(f)
                        if f.this && (f.zone.is_none() || from == ZoneId::Battlefield))
                        && crate::support::is_exile_instead(&r.instead))
            })
        {
            return ZoneId::Exile;
        }
        // "If ~ would be put into a graveyard from anywhere, reveal ~ and
        // shuffle it into its owner's library instead" (Darksteel Colossus;
        // CR 614.1a, 701.24a): the mover shuffles that library after.
        if to_graveyard
            && let Some(o) = self.obj(id)
            && self.def(o.def).abilities.iter().any(|a| {
                matches!(a, Ability::Replacement(r)
                    if matches!(&r.event, ReplaceEvent::WouldGoToGraveyard(f) if f.this)
                        && r.instead == ir::shuffle_into_library_instead())
            })
        {
            return ZoneId::Library(o.owner);
        }
        for &source in &self.battlefield {
            let Some(o) = self.obj(source) else { continue };
            for (_, a) in self.abilities_of(source) {
                let Ability::Replacement(r) = a else { continue };
                if !crate::support::is_exile_instead(&r.instead) {
                    continue;
                }
                let filter = match (&r.event, to_graveyard) {
                    (ReplaceEvent::WouldGoToGraveyard(f), true) => f,
                    (ReplaceEvent::WouldEnter(f), false) if !f.this => f,
                    _ => continue,
                };
                if self.matches_filter(id, filter, o.controller, Some(source)) {
                    return ZoneId::Exile;
                }
            }
        }
        to
    }

    // ---- rule statics (M4 plan R5; CR 613.11) ------------------------------------

    /// Rule-modifying statics in effect now (CR 613.11), from the layer cache.
    pub(crate) fn active_rule_statics(&self) -> SmallVec<[(ObjectId, PlayerId, &StaticEffect); 4]> {
        let Some(state) = self.rule_statics() else {
            return SmallVec::new();
        };
        state
            .rules
            .iter()
            .filter_map(|&(id, controller, r)| match self.ability_at(r) {
                Some(Ability::Static(s)) => Some((id, controller, &s.effect)),
                _ => None,
            })
            .collect()
    }

    /// What stops `p` casting `card`, mirroring [`Game::cast_allowed`]: the
    /// permanent whose static forbids it (if one does) and what it says.
    pub(crate) fn cast_blocker(
        &self,
        p: PlayerId,
        card: ObjectId,
    ) -> Option<(Option<ObjectId>, &'static str)> {
        if self.has_player_rule(p, ir::PlayerRuleKind::CantCastSpells) {
            return Some((
                None,
                "an effect says this player can't cast spells this turn",
            ));
        }
        if self.noncreature_cast_forbidden(p, card) {
            return Some((
                None,
                "an effect says this player can't cast noncreature spells this turn",
            ));
        }
        let zone = self.obj(card).map(|o| o.zone);
        self.active_rule_statics()
            .iter()
            .find_map(|(source, controller, e)| {
                let blocked = match e {
                    StaticEffect::CantCast { who, spells } => {
                        self.player_rel(*who, *controller, p)
                            && self.matches_filter(card, spells, *controller, Some(*source))
                    }
                    StaticEffect::Rule(ir::RuleMod::OneSpellEachTurn) => {
                        self.cast_this_turn.iter().any(|r| r.player == p)
                    }
                    StaticEffect::Rule(ir::RuleMod::OneNoncreatureSpellEachTurn) => {
                        self.another_of_kind(p, card, kiln_types::CardType::Creature)
                    }
                    StaticEffect::Rule(ir::RuleMod::OneNonartifactSpellEachTurn) => {
                        self.another_of_kind(p, card, kiln_types::CardType::Artifact)
                    }
                    StaticEffect::Rule(ir::RuleMod::OpponentsCastOnlyFromHand) => {
                        p != *controller && zone != Some(crate::state::ZoneId::Hand(p))
                    }
                    StaticEffect::Rule(ir::RuleMod::OpponentsNoncreatureManaValueAtMostLands) => {
                        p != *controller
                            && !self.is_creature_card(card)
                            && self.mana_value_of(card) > self.lands_of(p)
                    }
                    StaticEffect::Rule(ir::RuleMod::GraveyardLibraryLock) => matches!(
                        zone,
                        Some(crate::state::ZoneId::Graveyard(_) | crate::state::ZoneId::Library(_))
                    ),
                    StaticEffect::Rule(ir::RuleMod::NoNoncreatureFromGraveyardOrExile) => {
                        !self.is_creature_card(card)
                            && matches!(
                                zone,
                                Some(crate::state::ZoneId::Graveyard(_) | crate::state::ZoneId::Exile)
                            )
                    }
                    _ => false,
                };
                let what = match e {
                    StaticEffect::Rule(ir::RuleMod::OneSpellEachTurn) => {
                        "each player can cast only one spell each turn, and this player already has"
                    }
                    StaticEffect::Rule(ir::RuleMod::OneNoncreatureSpellEachTurn) => {
                        "each player can cast only one noncreature spell each turn, and this player already has"
                    }
                    StaticEffect::Rule(ir::RuleMod::OneNonartifactSpellEachTurn) => {
                        "this player has cast a nonartifact spell this turn and can't cast another"
                    }
                    StaticEffect::Rule(ir::RuleMod::OpponentsCastOnlyFromHand) => {
                        "its controller's opponents can cast spells only from their hands"
                    }
                    StaticEffect::Rule(ir::RuleMod::OpponentsNoncreatureManaValueAtMostLands) => {
                        "this player can't cast noncreature spells with mana value greater than the number of lands they control"
                    }
                    StaticEffect::Rule(ir::RuleMod::GraveyardLibraryLock) => {
                        "players can't cast spells from graveyards or libraries"
                    }
                    StaticEffect::Rule(ir::RuleMod::NoNoncreatureFromGraveyardOrExile) => {
                        "players can't cast noncreature spells from graveyards or exile"
                    }
                    _ => "it says this player can't cast this spell now",
                };
                blocked.then_some((Some(*source), what))
            })
    }

    /// The permanent whose static stops `p` activating abilities of `object`
    /// (Null Rod, Cursed Totem), mirroring [`Game::activation_allowed`].
    pub(crate) fn activation_blocker(&self, p: PlayerId, object: ObjectId) -> Option<ObjectId> {
        self.active_rule_statics()
            .iter()
            .find(|(source, controller, e)| {
                matches!(e, StaticEffect::CantActivate { who, sources, .. }
                if self.player_rel(*who, *controller, p)
                    && self.matches_filter(object, sources, *controller, Some(*source)))
            })
            .map(|(source, _, _)| *source)
    }

    /// `card` isn't a `not` card (a "non[type]" spell) and `p` already cast a
    /// non[type] spell this turn (Deafening Silence, Ethersworn Canonist).
    fn another_of_kind(&self, p: PlayerId, card: ObjectId, not: kiln_types::CardType) -> bool {
        self.obj_def(card).is_some_and(|d| !d.is(not))
            && self
                .cast_this_turn
                .iter()
                .any(|r| r.player == p && !self.def(r.def).is(not))
    }

    /// "[player] can't cast noncreature spells this turn" applies to `card`.
    fn noncreature_cast_forbidden(&self, p: PlayerId, card: ObjectId) -> bool {
        self.has_player_rule(p, ir::PlayerRuleKind::CantCastNoncreatureSpells)
            && self
                .obj_def(card)
                .is_some_and(|d| !d.is(kiln_types::CardType::Creature))
    }

    /// "[who] can't cast [spells]" (Grand Abolisher): whether `p` may cast `card`.
    /// Agatha's Soul Cauldron: `p` may spend mana as though it were any color
    /// on abilities of creature `source` they control.
    pub(crate) fn any_color_for_creature_ability(&self, source: ObjectId, p: PlayerId) -> bool {
        self.pool.has_rule_statics()
            && self.obj(source).is_some_and(|o| o.controller == p)
            && self.is_creature(source)
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c == p
                    && matches!(
                        e,
                        StaticEffect::Rule(ir::RuleMod::AnyColorForCreatureAbilities)
                    )
            })
    }

    /// Lands `p` controls.
    pub(crate) fn lands_of(&self, p: PlayerId) -> u32 {
        let n = self
            .battlefield
            .iter()
            .filter(|id| {
                self.obj(**id).is_some_and(|o| o.controller == p)
                    && self
                        .chars(**id)
                        .is_some_and(|c| c.is(kiln_types::CardType::Land))
            })
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    fn is_creature_card(&self, card: ObjectId) -> bool {
        self.chars(card)
            .is_some_and(|c| c.is(kiln_types::CardType::Creature))
    }

    /// The greatest mana value `p` may cast `card` with (Lavinia: X can't
    /// push a noncreature spell past the number of lands its caster controls).
    pub(crate) fn mana_value_cap(&self, p: PlayerId, card: ObjectId) -> Option<u32> {
        if !self.pool.has_rule_statics() || self.is_creature_card(card) {
            return None;
        }
        self.active_rule_statics()
            .iter()
            .any(|(_, controller, e)| {
                *controller != p
                    && matches!(
                        e,
                        StaticEffect::Rule(ir::RuleMod::OpponentsNoncreatureManaValueAtMostLands)
                    )
            })
            .then(|| self.lands_of(p))
    }

    pub(crate) fn cast_allowed(&self, p: PlayerId, card: ObjectId) -> bool {
        // "[player] can't cast spells this turn" (Silence, Orim's Chant).
        if self.has_player_rule(p, ir::PlayerRuleKind::CantCastSpells)
            || self.noncreature_cast_forbidden(p, card)
        {
            return false;
        }
        // CR 205.4e: a legendary instant or sorcery only while its caster
        // controls a legendary creature or a legendary planeswalker.
        if let Some(d) = self.obj_def(card)
            && d.is_legendary()
            && (d.is(kiln_types::CardType::Instant) || d.is(kiln_types::CardType::Sorcery))
            && !self.battlefield.iter().any(|&id| {
                self.chars(id).is_some_and(|c| {
                    let tl = c.type_line();
                    c.controller() == p
                        && tl.has_supertype(kiln_types::Supertype::Legendary)
                        && (tl.card_types.contains(&kiln_types::CardType::Creature)
                            || tl.card_types.contains(&kiln_types::CardType::Planeswalker))
                })
            })
        {
            return false;
        }
        let zone = self.obj(card).map(|o| o.zone);
        self.active_rule_statics()
            .iter()
            .all(|(source, controller, e)| match e {
                StaticEffect::CantCast { who, spells } => {
                    !(self.player_rel(*who, *controller, p)
                        && self.matches_filter(card, spells, *controller, Some(*source)))
                }
                StaticEffect::Rule(ir::RuleMod::OneSpellEachTurn) => {
                    !self.cast_this_turn.iter().any(|r| r.player == p)
                }
                StaticEffect::Rule(ir::RuleMod::OneNoncreatureSpellEachTurn) => {
                    !self.another_of_kind(p, card, kiln_types::CardType::Creature)
                }
                StaticEffect::Rule(ir::RuleMod::OneNonartifactSpellEachTurn) => {
                    !self.another_of_kind(p, card, kiln_types::CardType::Artifact)
                }
                StaticEffect::Rule(ir::RuleMod::OpponentsNoncreatureManaValueAtMostLands) => {
                    p == *controller
                        || self.is_creature_card(card)
                        || self.mana_value_of(card) <= self.lands_of(p)
                }
                StaticEffect::Rule(ir::RuleMod::OpponentsCastOnlyFromHand) => {
                    p == *controller || zone == Some(crate::state::ZoneId::Hand(p))
                }
                StaticEffect::Rule(ir::RuleMod::GraveyardLibraryLock) => !matches!(
                    zone,
                    Some(crate::state::ZoneId::Graveyard(_) | crate::state::ZoneId::Library(_))
                ),
                StaticEffect::Rule(ir::RuleMod::NoNoncreatureFromGraveyardOrExile) => {
                    self.is_creature_card(card)
                        || !matches!(
                            zone,
                            Some(crate::state::ZoneId::Graveyard(_) | crate::state::ZoneId::Exile)
                        )
                }
                _ => true,
            })
    }

    /// "[spells] can't be countered" from a permanent (Allosaurus Shepherd).
    pub(crate) fn static_uncounterable(&self, spell: ObjectId) -> bool {
        self.pool.has_rule_statics()
            && self
                .active_rule_statics()
                .iter()
                .any(|(source, controller, e)| {
                    matches!(e, StaticEffect::SpellsCantBeCountered { spells }
                        if self.matches_filter(spell, spells, *controller, Some(*source)))
                })
    }

    /// CR 601.2f: generic mana taken off the activation costs of `source`'s
    /// abilities activated by `activator` (Power Artifact; Zirda: "abilities
    /// you activate").
    /// Returns (reductions that leave at least one mana, reductions that can
    /// take the cost to zero).
    pub(crate) fn activation_cost_reduction(
        &self,
        source: ObjectId,
        activator: PlayerId,
    ) -> (u32, u32) {
        if !self.pool.has_rule_statics() {
            return (0, 0);
        }
        let mut keep_one = 0;
        let mut full = 0;
        for (s, controller, e) in &self.active_rule_statics() {
            if let StaticEffect::ActivationCostReduction {
                affected,
                amount,
                by_you,
                to_zero,
            } = e
                && (!*by_you || *controller == activator)
                && self.matches_filter(source, affected, *controller, Some(*s))
            {
                if *to_zero {
                    full += *amount;
                } else {
                    keep_one += *amount;
                }
            }
        }
        (keep_one, full)
    }

    /// Mirror Gallery: whether the legend rule applies (CR 704.5j).
    pub(crate) fn legend_rule_applies(&self) -> bool {
        !self.pool.has_rule_statics()
            || !self
                .active_rule_statics()
                .iter()
                .any(|(_, _, e)| matches!(e, StaticEffect::Rule(ir::RuleMod::NoLegendRule)))
    }

    /// Whether spell `card`, cast by `caster`, matches a cost modifier's
    /// filter: "spells you cast" / "your opponents cast" is about the caster
    /// (a card in exile is controlled by its owner until someone casts it).
    fn spell_matches_for_caster(
        &self,
        card: ObjectId,
        spells: &ir::ObjectFilter,
        you: PlayerId,
        source: ObjectId,
        caster: PlayerId,
    ) -> bool {
        let mut f = spells.clone();
        let rel = std::mem::take(&mut f.controller);
        self.matches_filter(card, &f, you, Some(source)) && self.player_rel(rel, you, caster)
    }

    /// CR 601.2f: generic mana taken off the cost of spell `card` by cost
    /// reductions (Grand Arbiter Augustin IV).
    pub(crate) fn cost_reduction(&self, card: ObjectId, caster: PlayerId) -> u32 {
        let temp: u32 = self
            .temp_reductions
            .iter()
            .chain(&self.turn_reductions)
            .filter(|(p, source, spells, _)| {
                *p == caster && self.spell_matches_for_caster(card, spells, *p, *source, caster)
            })
            .map(|x| x.3)
            .sum();
        if !self.pool.has_rule_statics() {
            return temp;
        }
        temp + self
            .active_rule_statics()
            .iter()
            .filter_map(|(source, controller, e)| match e {
                StaticEffect::CostReduction { spells, amount }
                    if self.spell_matches_for_caster(
                        card,
                        spells,
                        *controller,
                        *source,
                        caster,
                    ) =>
                {
                    Some(*amount)
                }
                _ => None,
            })
            .sum::<u32>()
    }

    /// CR 601.2f: generic mana added to the cost of spell `card` by cost
    /// increases (Thalia).
    pub(crate) fn cost_increase(&self, card: ObjectId, caster: PlayerId) -> u32 {
        // "Until your next turn" increases (Tax Collector; CR 611.2b).
        let temp: u32 = self
            .temp_increases
            .iter()
            .filter(|(p, source, spells, _)| {
                self.spell_matches_for_caster(card, spells, *p, *source, caster)
            })
            .map(|x| x.3)
            .sum();
        if !self.pool.has_rule_statics() {
            return temp;
        }
        // Damping Sphere: {1} for each other spell this player cast this turn.
        let others = || {
            u32::try_from(
                self.cast_this_turn
                    .iter()
                    .filter(|r| r.player == caster && r.object != card)
                    .count(),
            )
            .unwrap_or(u32::MAX)
        };
        temp + self
            .active_rule_statics()
            .iter()
            .filter_map(|(source, controller, e)| match e {
                StaticEffect::Rule(ir::RuleMod::CostMorePerOtherSpellThisTurn) => Some(others()),
                StaticEffect::CostIncrease {
                    spells,
                    amount,
                    from_graveyard_or_exile,
                } if !(spells.not_on_controllers_turn && caster == self.turn.active)
                    && (!*from_graveyard_or_exile || self.cast_from_graveyard_or_exile(card))
                    && self.spell_matches_for_caster(
                        card,
                        spells,
                        *controller,
                        *source,
                        caster,
                    ) =>
                {
                    Some(*amount)
                }
                _ => None,
            })
            .sum::<u32>()
    }

    /// `card` is (or is being) cast from a graveyard or from exile: still
    /// there, or a spell cast from there.
    fn cast_from_graveyard_or_exile(&self, card: ObjectId) -> bool {
        self.obj(card).is_some_and(|o| {
            matches!(o.zone, crate::ZoneId::Graveyard(_)) || o.zone == crate::ZoneId::Exile
        }) || self.exile_casts.contains(&card)
            || self.graveyard_casts.iter().any(|(s, _)| *s == card)
    }

    /// Damping Sphere (CR 106.12b, 614.1a): what one activation of a mana
    /// ability of `source` makes, given what it would make (`bag`).
    /// `tapped`: the ability's cost includes {T}.
    pub(crate) fn damped_mana(
        &self,
        source: ObjectId,
        tapped: bool,
        bag: crate::card::ManaBag,
    ) -> crate::card::ManaBag {
        if tapped
            && bag.iter().map(|n| u32::from(*n)).sum::<u32>() >= 2
            && self.pool.has_rule_statics()
            && self
                .chars(source)
                .is_some_and(|c| c.is(kiln_types::CardType::Land))
            && self.active_rule_statics().iter().any(|(_, _, e)| {
                matches!(
                    e,
                    StaticEffect::Rule(ir::RuleMod::LandsTappedForTwoMakeOneColorless)
                )
            })
        {
            [0, 0, 0, 0, 0, 1]
        } else {
            bag
        }
    }

    /// Grafdigger's Cage: creature card `id` in a graveyard or library can't
    /// enter the battlefield. Soulless Jailer: no permanent card in a
    /// graveyard can.
    pub(crate) fn entering_prohibited(&self, id: ObjectId) -> bool {
        if !self.pool.has_rule_statics() {
            return false;
        }
        let Some(zone) = self.obj(id).map(|o| o.zone) else {
            return false;
        };
        let graveyard = matches!(zone, crate::state::ZoneId::Graveyard(_));
        if !graveyard && !matches!(zone, crate::state::ZoneId::Library(_)) {
            return false;
        }
        let creature = self
            .chars(id)
            .is_some_and(|c| c.is(kiln_types::CardType::Creature));
        // CR 110.4a: artifact, creature, enchantment, land, planeswalker, battle.
        let permanent = self.chars(id).is_some_and(|c| {
            [
                kiln_types::CardType::Artifact,
                kiln_types::CardType::Creature,
                kiln_types::CardType::Enchantment,
                kiln_types::CardType::Land,
                kiln_types::CardType::Planeswalker,
                kiln_types::CardType::Battle,
            ]
            .into_iter()
            .any(|t| c.is(t))
        });
        self.active_rule_statics().iter().any(|(_, _, e)| match e {
            StaticEffect::Rule(ir::RuleMod::GraveyardLibraryLock) => creature,
            StaticEffect::Rule(ir::RuleMod::GraveyardPermanentsCantEnter) => graveyard && permanent,
            _ => false,
        })
    }

    /// "[who] can't activate abilities of [sources]": whether `p` may
    /// activate an ability of `object` (mana abilities included, CR 605,
    /// unless the effect excepts them).
    pub(crate) fn activation_allowed(&self, p: PlayerId, object: ObjectId, mana: bool) -> bool {
        // Trickbind: its activated abilities can't be activated this turn.
        if self.no_activations_eot.contains(&object) || self.is_detained(object) {
            return false;
        }
        self.active_rule_statics()
            .iter()
            .all(|(source, controller, e)| {
                !matches!(e, StaticEffect::CantActivate { who, sources, except_mana }
                if !(mana && *except_mana)
                    && self.player_rel(*who, *controller, p)
                    && self.matches_filter(object, sources, *controller, Some(*source)))
            })
    }

    /// CR 723 (Opposition Agent): the permanent, and its controller, that
    /// controls `searcher` while they search their library: the latest one
    /// controlled by an opponent of theirs (ruling 2020-11-10).
    pub(crate) fn search_controller(&self, searcher: PlayerId) -> Option<(ObjectId, PlayerId)> {
        self.active_rule_statics()
            .into_iter()
            .filter(|(_, controller, e)| {
                matches!(
                    e,
                    StaticEffect::Rule(ir::RuleMod::ControlOpponentsWhileSearching)
                ) && self.player_rel(ir::PlayerRel::Opponent, *controller, searcher)
            })
            .max_by_key(|(source, _, _)| self.obj(*source).map_or(0, |o| o.timestamp))
            .map(|(source, controller, _)| (source, controller))
    }

    /// Who may play exiled card `card`, and whether they may spend mana as
    /// though it were any color: a permanent linked to it with "you may play
    /// those cards" (CR 607.2a; Opposition Agent).
    pub(crate) fn exile_permission(&self, card: ObjectId) -> Option<(PlayerId, bool)> {
        if self.linked.is_empty()
            || self
                .obj(card)
                .is_none_or(|o| o.zone != crate::state::ZoneId::Exile)
        {
            return None;
        }
        self.active_rule_statics()
            .into_iter()
            .find_map(|(source, controller, e)| {
                let StaticEffect::Rule(ir::RuleMod::MayPlayExiledWithThis { any_color_mana }) = e
                else {
                    return None;
                };
                self.linked
                    .iter()
                    .any(|(s, _, ids)| *s == source && ids.contains(&card))
                    .then_some((controller, *any_color_mana))
            })
    }

    /// The extra cost for `p` to cast exiled card `card` through a permanent
    /// linked to it with "you may cast [creature] spells from among cards
    /// you own exiled with ~ by [cost]" (Dawnhand Dissident; CR 607.2a,
    /// 601.2f), if one lets them.
    pub(crate) fn linked_cast_cost(
        &self,
        card: ObjectId,
        p: PlayerId,
    ) -> Option<Vec<ir::CostPart>> {
        if self.linked.is_empty() {
            return None;
        }
        let o = self.obj(card)?;
        if o.zone != crate::state::ZoneId::Exile || o.owner != p || self.face_down.contains(&card) {
            return None;
        }
        self.active_rule_statics()
            .into_iter()
            .find_map(|(source, controller, e)| {
                let StaticEffect::Rule(ir::RuleMod::MayCastLinkedExiles { filter, extra }) = e
                else {
                    return None;
                };
                let name = filter.remembered.as_deref().unwrap_or("exiled");
                let mut f = filter.clone();
                f.remembered = None;
                (controller == p
                    && self
                        .linked
                        .iter()
                        .any(|(s, n, ids)| *s == source && n == name && ids.contains(&card))
                    && crate::triggers::def_matches(self, o.def, o.owner, &f, p))
                .then(|| extra.clone())
            })
    }

    /// Torpor Orb: whether a creature entering (object `id`) can cause
    /// abilities to trigger.
    pub(crate) fn entering_triggers(&self, id: ObjectId) -> bool {
        !self.is_creature(id)
            || !self.active_rule_statics().iter().any(|(_, _, e)| {
                matches!(
                    e,
                    StaticEffect::Rule(ir::RuleMod::CreaturesEnteringDontTrigger)
                )
            })
    }

    /// CR 614.10: whether `p` skips `step` (checked before it begins).
    pub(crate) fn skips_step(&self, p: PlayerId, step: Step) -> bool {
        self.statics().any(|(_, controller, e)| {
            matches!(e, StaticEffect::SkipStep { who, step: s }
                if step_is(*s, step) && self.player_rel(*who, controller, p))
        })
    }

    /// CR 502.3: permanents that "don't untap during [their controller's] untap step".
    pub(crate) fn untap_exempt(&self) -> SmallVec<[ObjectId; 4]> {
        let mut out: SmallVec<[ObjectId; 4]> = self.skip_untap.iter().copied().collect();
        // CR 611.2b: held while their source remains tapped.
        out.extend(
            self.held_tapped
                .iter()
                .filter(|(_, s, c)| self.still_tapped(*s, *c))
                .map(|(id, _, _)| *id),
        );
        // "~ doesn't untap during your untap step if it has a depletion
        // counter on it" (Veldt): a conditional one about itself.
        for &id in &self.battlefield {
            let Some(controller) = self.obj(id).map(|o| o.controller) else {
                continue;
            };
            for (r, a) in self.abilities_of(id) {
                if let Ability::Static(s) = a
                    && let (StaticEffect::DoesntUntap(f), Some(c)) = (&s.effect, &s.condition)
                    && f.this
                    && self.condition(&crate::effects::EffectCtx::new(r, id, controller), c)
                {
                    out.push(id);
                }
            }
        }
        for (source, controller, e) in self.statics() {
            if let StaticEffect::DoesntUntap(f) = e {
                if f.this {
                    out.push(source);
                } else {
                    out.extend(
                        self.battlefield
                            .iter()
                            .copied()
                            .filter(|id| self.matches_filter(*id, f, controller, Some(source))),
                    );
                }
            }
        }
        out
    }
}
