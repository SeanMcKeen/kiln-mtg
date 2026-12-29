//! Object filters and target legality (CR 115,
//! `docs/03 Architecture/Subsystems/Targeting & Legality.md`).

use kiln_cards::ir::{ObjectFilter, PlayerRel, TargetKind};
use kiln_types::{CardType, Color, ObjectId, PlayerId, Supertype};

use crate::card::{CardDef, Keywords};
use crate::engine::Game;
use crate::state::{Target, ZoneId};

/// CR 700.6: legendary, an artifact, or a Saga.
pub(crate) fn historic(t: &kiln_types::TypeLine) -> bool {
    t.has_type(CardType::Artifact)
        || t.has_supertype(Supertype::Legendary)
        || t.subtypes.iter().any(|s| s.0 == "Saga")
}

impl Game {
    /// Whether player `p` stands in relation `rel` to `you`.
    pub(crate) fn player_rel(&self, rel: PlayerRel, you: PlayerId, p: PlayerId) -> bool {
        match rel {
            PlayerRel::Any => true,
            PlayerRel::You => p == you,
            PlayerRel::Opponent => p != you,
        }
    }

    /// The object a zone-change trigger's source became (CR 400.7e), for a
    /// triggered ability of `src` waiting to be put on the stack or on it.
    fn became_of(&self, src: ObjectId) -> Option<ObjectId> {
        self.pending_triggers
            .iter()
            .filter(|p| p.source == src)
            .find_map(|p| p.info.became)
            .or_else(|| {
                self.stack
                    .iter()
                    .rev()
                    .filter(|s| s.object == src)
                    .find_map(|s| s.trigger.as_ref().and_then(|t| t.became))
            })
    }

    /// Whether object `id` matches `f`, evaluated for an ability controlled by
    /// `you` whose source is `this`. The filter's zone, if any, must match too.
    pub(crate) fn matches_filter(
        &self,
        id: ObjectId,
        f: &ObjectFilter,
        you: PlayerId,
        this: Option<ObjectId>,
    ) -> bool {
        let Some(o) = self.obj(id) else { return false };
        // CR 613: the object's current characteristics.
        let Some(c) = self.chars(id) else {
            return false;
        };
        let t = c.type_line();
        if (f.this && this != Some(id)) || (f.other && this == Some(id)) {
            return false;
        }
        // "that each share a color with it" (conspire; CR 105.2).
        if f.shares_color_with_this
            && !this
                .and_then(|s| self.chars(s))
                .is_some_and(|s| s.colors().iter().any(|x| c.colors().contains(x)))
        {
            return false;
        }
        // "a creature dealt damage by ~ this turn" (CR 120.1).
        if f.dealt_damage_by_this && !this.is_some_and(|s| self.damaged_by.contains(&(s, id))) {
            return false;
        }
        // "When ~ dies, return another target artifact card from your
        // graveyard" (Myr Retriever): the card it became isn't "another"
        // (CR 400.7e).
        if f.other
            && self.pool.tracks_became()
            && let Some(src) = this
            && self.became_of(src) == Some(id)
        {
            return false;
        }
        // An amount needs the resolving effect ([`Game::matches_card`]).
        if f.mana_value_is.is_some() {
            return false;
        }
        if f.attached && !self.is_attached_to(this, id) {
            return false;
        }
        // "nontoken" / "token" (CR 111.1).
        if f.token.is_some_and(|tok| self.def(o.def).token != tok) {
            return false;
        }
        if f.attacking
            && self
                .combat
                .as_ref()
                .is_none_or(|c| c.attacker(id).is_none())
        {
            return false;
        }
        // "blocking creature" (CR 509.1g: it stays blocking until it leaves
        // combat).
        // CR 120.1: any source dealt it damage this turn.
        if f.dealt_damage_this_turn && !self.damaged_by.iter().any(|(_, d)| *d == id) {
            return false;
        }
        // CR 508.1: declared as an attacker this turn.
        if f.attacked_this_turn && !self.attackers_this_turn.iter().any(|(_, a)| *a == id) {
            return false;
        }
        if f.blocking && self.combat.as_ref().is_none_or(|c| !c.is_blocking(id)) {
            return false;
        }
        // CR 509.1h: unblocked only once blockers have been declared.
        if f.unblocked
            && (!matches!(
                self.turn.step,
                crate::Step::DeclareBlockers
                    | crate::Step::FirstStrikeDamage
                    | crate::Step::CombatDamage
                    | crate::Step::EndCombat
            ) || self
                .combat
                .as_ref()
                .and_then(|c| c.attacker(id))
                .is_none_or(|a| a.blocked))
        {
            return false;
        }
        if !self.player_rel(f.owner, you, o.owner) {
            return false;
        }
        // Talion: mana value, power or toughness equal to the source's chosen number.
        if let Some(name) = &f.number_is {
            let Some(n) = this.and_then(|s| self.object_var(s, name)) else {
                return false;
            };
            let mv = i64::from(self.mana_value_of(id));
            let def = self.def(c.def_id());
            let pt = |x: Option<i32>| x.map(i64::from);
            if mv != n && pt(def.power) != Some(n) && pt(def.toughness) != Some(n) {
                return false;
            }
        }
        if let Some(letters) = &f.not_color
            && letters
                .chars()
                .filter_map(Color::from_letter)
                .any(|col| c.colors().contains(col))
        {
            return false;
        }
        if f.different_name && this.is_some_and(|s| self.object_name(s) == self.object_name(id)) {
            return false;
        }
        // CR 201.2: "named [this card]". A source that has left its zone (a
        // dies trigger, a cost that exiled it) is named by its ability's
        // definition (last known information, CR 608.2h).
        if f.same_name {
            let source_name = this.and_then(|s| {
                self.object_name(s).or_else(|| {
                    self.stack
                        .iter()
                        .rev()
                        .find(|x| x.object == s)
                        .map(|x| self.def(x.source_def).name.as_str())
                })
            });
            if source_name.is_none() || source_name != self.object_name(id) {
                return false;
            }
        }
        let has_type = |w: &String| {
            CardType::ALL
                .iter()
                .any(|ct| ct.word().eq_ignore_ascii_case(w) && t.has_type(*ct))
        };
        if !f.types.is_empty() && !f.types.iter().any(has_type) {
            return false;
        }
        if f.not_types.iter().any(has_type) || !f.also_types.iter().all(has_type) {
            return false;
        }
        let has_sub = |w: &String| t.subtypes.iter().any(|s| s.0.eq_ignore_ascii_case(w));
        if !f.subtypes.is_empty() && !f.subtypes.iter().any(has_sub) {
            return false;
        }
        if f.not_subtypes.iter().any(has_sub) {
            return false;
        }
        let has_super = |w: &String| {
            Supertype::ALL
                .iter()
                .any(|st| st.word().eq_ignore_ascii_case(w) && t.has_supertype(*st))
        };
        if !f.supertypes.is_empty() && !f.supertypes.iter().any(has_super) {
            return false;
        }
        if f.not_supertypes.iter().any(has_super) {
            return false;
        }
        if f.historic && !historic(t) {
            return false;
        }
        if let Some(letters) = &f.color
            && !letters
                .chars()
                .filter_map(Color::from_letter)
                .any(|col| c.colors().contains(col))
        {
            return false;
        }
        if f.colorless && c.colors() != kiln_types::Colors::COLORLESS {
            return false;
        }
        // CR 105.2b.
        if f.multicolored && c.colors().len() < 2 {
            return false;
        }
        if !self.player_rel(f.controller, you, c.controller()) {
            return false;
        }
        if let Some(z) = f.zone
            && !zone_is(z, o.zone)
        {
            return false;
        }
        if f.min_mana_value.is_some() || f.max_mana_value.is_some() {
            let mv = self.mana_value_of(id);
            if f.min_mana_value.is_some_and(|m| mv < m) || f.max_mana_value.is_some_and(|m| mv > m)
            {
                return false;
            }
        }
        // "with a +1/+1 counter on it".
        if let Some(k) = f.with_counter
            && self.counters_on(id, k) == 0
        {
            return false;
        }
        // "with a mana ability" (CR 605.1a).
        if f.with_mana_ability && self.mana_ability_count(id) == 0 {
            return false;
        }
        // "of the chosen color": the color `this` chose as it entered.
        if f.chosen_color {
            let chosen = this
                .and_then(|s| self.object_var(s, "chosen_color"))
                .and_then(|i| {
                    kiln_types::Color::ALL
                        .get(usize::try_from(i).ok()?)
                        .copied()
                });
            if !chosen.is_some_and(|col| c.colors().contains(col)) {
                return false;
            }
        }
        // "of the chosen type": the creature type `this` chose as it entered.
        if let Some(store) = &f.chosen_subtype {
            let chosen = self.chosen_creature_type(this, store);
            let has = |w: &str| {
                c.type_line()
                    .subtypes
                    .iter()
                    .any(|s| s.0.eq_ignore_ascii_case(w))
            };
            if chosen.is_some_and(has) == f.not_chosen_subtype {
                return false;
            }
        }
        // "with the chosen name": the name `this` chose as it entered (CR 201.4).
        // "with mana value equal to the chosen number" (CR 202.3).
        if let Some(store) = &f.mana_value_chosen {
            let chosen = this.and_then(|s| {
                self.object_vars
                    .iter()
                    .find(|v| v.0 == s && v.1 == *store)
                    .map(|v| v.2)
            });
            if chosen != Some(i64::from(self.mana_value_of(id))) {
                return false;
            }
        }
        if let Some(store) = &f.chosen_name {
            let chosen = this.and_then(|s| {
                self.object_vars
                    .iter()
                    .find(|v| v.0 == s && v.1 == *store)
                    .map(|v| v.2)
            });
            let named = chosen
                .and_then(|i| u32::try_from(i).ok())
                .is_some_and(|i| self.def(crate::DefId(i)).name == self.def(c.name_def()).name);
            if !named {
                return false;
            }
        }
        if f.attached_to_this && !this.is_some_and(|s| self.is_attached_to(Some(id), s)) {
            return false;
        }
        // "target enchanted permanent" (CR 303.4b).
        if f.enchanted && !self.is_enchanted(id) {
            return false;
        }
        if f.entered_this_turn && !self.entered_this_turn.contains(&id) {
            return false;
        }
        // CR 701.54e: on the battlefield under your control, designated.
        if f.ring_bearer
            && !(o.zone == ZoneId::Battlefield
                && c.controller() == you
                && self.ring_bearer_raw(you) == Some(id))
        {
            return false;
        }
        // CR 303.4: an Aura that could enchant `this`.
        if f.could_enchant_this
            && !this.is_some_and(|s| {
                self.on_battlefield(s)
                    && self.aura_legal(id, crate::state::Target::Object(s), false)
            })
        {
            return false;
        }
        if !f.with_keyword.is_empty() {
            let kw = self.keywords(id);
            if !f.with_keyword.iter().any(|k| match Keywords::of_ir(k) {
                Some(b) => kw.has(b),
                // A keyword with a cost ("it has unearth"): any of that kind.
                None => self.abilities_of(id).into_iter().any(|(_, a)| {
                    matches!(a, kiln_cards::ir::Ability::Keyword(x)
                        if std::mem::discriminant(x) == std::mem::discriminant(k))
                }),
            }) {
                return false;
            }
        }
        if f.without_keyword
            .iter()
            .any(|k| self.has_keyword_ability(id, k))
        {
            return false;
        }
        // Soulbond (CR 702.95b).
        if f.unpaired && self.partner(id).is_some() {
            return false;
        }
        // "your commander" (CR 903.3d).
        if f.commander && !self.is_commander(id) {
            return false;
        }
        if f.paired_with_this
            && !this.is_some_and(|s| self.partner(s).is_some_and(|p| id == s || id == p))
        {
            return false;
        }
        // "a double-faced card" (CR 712.1).
        if f.double_faced && {
            let d = self.def(o.def);
            (d.back.is_none() && d.front.is_none())
                || d.split.is_some()
                || d.front.is_some_and(|w| self.def(w).split.is_some())
        } {
            return false;
        }
        // "creature it's blocking" (CR 509.1, 113.7a).
        if f.blocked_by_this
            && !this.is_some_and(|s| {
                self.combat
                    .as_ref()
                    .is_some_and(|c| c.blocks.contains(&(s, id)))
                    || self.left_blocks.contains(&(s, id))
            })
        {
            return false;
        }
        // "a spell with a single target" (CR 115.10a).
        if f.single_target
            && !self
                .stack
                .iter()
                .any(|s| s.object == id && s.targets.len() == 1)
        {
            return false;
        }
        // "an artifact, enchantment, or token": one of these matches too.
        if !f.any_of.is_empty()
            && !f
                .any_of
                .iter()
                .any(|g| self.matches_filter(id, g, you, this))
        {
            return false;
        }
        // "with mana cost {0} or {1}": the printed mana cost (CR 202.1).
        if !f.mana_cost_in.is_empty() {
            let def = self.def(c.def_id());
            let cost = def.mana_cost.as_ref().map(ToString::to_string);
            if !cost.is_some_and(|m| f.mana_cost_in.contains(&m)) {
                return false;
            }
        }
        // CR 701.39a: tied for the least toughness among creatures `you` controls.
        if f.least_toughness
            && self
                .battlefield
                .iter()
                .filter(|&&x| {
                    self.obj(x).is_some_and(|o| o.controller == you) && self.is_creature(x)
                })
                .any(|&x| self.toughness(x) < self.toughness(id))
        {
            return false;
        }
        // CR 208.1: in any zone, a card's power and toughness are its printed values.
        if f.min_power.is_some_and(|m| self.power(id) < m)
            || (f.power_above_base && self.power(id) <= self.base_power(id))
            || f.tapped
                .is_some_and(|t| self.obj(id).is_none_or(|o| o.tapped != t))
            || (f.attacking_or_blocking
                && !self
                    .combat
                    .as_ref()
                    .is_some_and(|c| c.attacker(id).is_some() || c.is_blocking(id)))
        {
            return false;
        }
        if f.max_power.is_some_and(|m| self.power(id) > m)
            || f.max_toughness.is_some_and(|m| self.toughness(id) > m)
            || f.min_toughness.is_some_and(|m| self.toughness(id) < m)
        {
            return false;
        }
        // "a spell that targets ~" (heroic): the spell's targets, as chosen.
        if f.targets_this
            && !this.is_some_and(|src| {
                self.stack.iter().any(|s| {
                    s.object == id && s.targets.contains(&crate::state::Target::Object(src))
                })
            })
        {
            return false;
        }
        // "a spell that targets a creature you control" (Turn Aside): the
        // spell's targets, as chosen.
        if let Some(g) = &f.targets_matching
            && !self.stack.iter().any(|s| {
                s.object == id
                    && s.targets.iter().any(|t| {
                        matches!(t, crate::state::Target::Object(o)
                            if self.matches_filter(*o, g, you, this))
                    })
            })
        {
            return false;
        }
        // "that player controls" / "defending player controls": unknown
        // before the trigger or attack exists, so unchecked then.
        if (f.controller_triggering || f.controller_defending)
            && !self.controlled_by_named(id, f, this, None)
        {
            return false;
        }
        // "with power greater than this creature's power" (training).
        if f.power_greater_than_this
            && let Some(src) = this
            && self.power(id) <= self.power(src)
        {
            return false;
        }
        // "with power less than this creature's power" (mentor, CR 702.134a).
        if f.power_less_than_this
            && let Some(src) = this
            && self.power(id) >= self.power(src)
        {
            return false;
        }
        // "with power X or less" (CR 107.3a): the X announced for the spell
        // or ability being put on the stack or resolving; unbounded before
        // it's announced.
        if (f.max_power_x || f.max_mana_value_x || f.mana_value_x)
            && let Some(x) = self.announced_x(this)
        {
            let x = i64::from(x);
            if (f.max_power_x && i64::from(self.power(id)) > x)
                || (f.max_mana_value_x && i64::from(self.mana_value_of(id)) > x)
                || (f.mana_value_x && i64::from(self.mana_value_of(id)) != x)
            {
                return false;
            }
        }
        true
    }

    /// CR 202.3: an object's mana value; on the stack, X is its announced value (CR 202.3e).
    pub(crate) fn mana_value_of(&self, id: ObjectId) -> u32 {
        let Some(o) = self.obj(id) else { return 0 };
        // A copy has the copied mana cost (CR 707.2).
        let copied = self.chars(id).map_or(o.def, |c| c.def_id());
        // "It has no mana cost" (CR 707.9b, 202.3a): a copy exception.
        if copied != o.def
            && self
                .copiable_values(id)
                .is_some_and(|cv| cv.extra.no_mana_cost)
        {
            return 0;
        }
        let def = self.def(copied);
        let mut mv = def.mana_value();
        if o.zone == ZoneId::Stack
            && let Some(item) = self.stack.iter().find(|s| s.is_spell() && s.object == id)
        {
            let xs = def.mana_cost.as_ref().map_or(0, |c| {
                c.symbols()
                    .iter()
                    .filter(|s| matches!(s, kiln_types::ManaSymbol::Variable(_)))
                    .count()
            });
            mv += item.x * u32::try_from(xs).unwrap_or(0);
        }
        mv
    }

    /// Legal choices for one target slot (CR 115.1, 601.2c), for a spell or
    /// ability controlled by `you` whose stack object is `this` (a spell is an
    /// illegal target for itself, CR 115.5). Players first in seat order, then
    /// permanents in battlefield order, then spells from the top of the stack.
    /// Whether `id` has keyword `k` now: a bitset keyword, or one kept as an
    /// ability (flanking).
    pub(crate) fn has_keyword_ability(&self, id: ObjectId, k: &kiln_cards::ir::Keyword) -> bool {
        match Keywords::of_ir(k) {
            Some(bit) => self.keywords(id).has(bit),
            None => self
                .abilities_of(id)
                .into_iter()
                .any(|(_, a)| a == &kiln_cards::ir::Ability::Keyword(k.clone())),
        }
    }

    /// For `controller_triggering` / `controller_defending`: whether `id` is
    /// controlled by the player the trigger names (`trig`, else from the
    /// trigger on the stack) or by `this` attacker's defending player.
    pub(crate) fn controlled_by_named(
        &self,
        id: ObjectId,
        f: &ObjectFilter,
        this: Option<ObjectId>,
        trig: Option<PlayerId>,
    ) -> bool {
        let Some(o) = self.obj(id) else {
            return false;
        };
        if f.controller_triggering {
            let p = trig.or_else(|| {
                let this = this?;
                self.stack
                    .iter()
                    .rev()
                    .find(|s| s.object == this && s.trigger.is_some())
                    .and_then(|s| s.trigger.as_ref().and_then(|i| i.player))
            });
            if p.is_some_and(|p| o.controller != p) {
                return false;
            }
        }
        if f.controller_defending {
            let p = this.and_then(|a| {
                self.combat
                    .as_ref()
                    .and_then(|c| c.attacker(a))
                    .map(|x| x.defending)
            });
            if p.is_some_and(|p| o.controller != p) {
                return false;
            }
        }
        true
    }

    /// Whether target `t` fits a "with power / mana value X or less" bound
    /// for X = `x` (CR 107.3a); any target fits a slot without one.
    pub(crate) fn within_x(&self, what: &TargetKind, t: Target, x: u32) -> bool {
        let (TargetKind::Object(f), Target::Object(id)) = (what, t) else {
            return true;
        };
        let x = i64::from(x);
        !((f.max_power_x && i64::from(self.power(id)) > x)
            || (f.max_mana_value_x && i64::from(self.mana_value_of(id)) > x)
            || (f.mana_value_x && i64::from(self.mana_value_of(id)) != x))
    }

    /// The X announced for the topmost stack item from `this` (the spell
    /// itself, or an ability's source), if one is on the stack and its X has
    /// been announced.
    pub(crate) fn announced_x(&self, this: Option<ObjectId>) -> Option<u32> {
        let this = this?;
        // Unbounded until X is announced (CR 601.2b comes before targets,
        // 601.2c).
        self.stack
            .iter()
            .rev()
            .find(|s| s.object == this)
            .filter(|s| s.x_announced.0)
            .map(|s| s.x)
    }

    /// The creature type `this` chose as it entered, stored as `store`
    /// (CR 614.12).
    pub(crate) fn chosen_creature_type(&self, this: Option<ObjectId>, store: &str) -> Option<&str> {
        this.and_then(|s| {
            self.object_vars
                .iter()
                .find(|v| v.0 == s && v.1 == store)
                .map(|v| v.2)
        })
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| self.pool.creature_types().get(i))
        .map(String::as_str)
    }

    pub(crate) fn legal_targets(
        &self,
        kind: &TargetKind,
        you: PlayerId,
        this: Option<ObjectId>,
        src: Option<&CardDef>,
    ) -> Vec<Target> {
        let mut out = Vec::new();
        let players = |rel: PlayerRel, out: &mut Vec<Target>| {
            out.extend(
                self.players
                    .iter()
                    .filter(|p| {
                        p.in_game()
                            && self.player_rel(rel, you, p.id)
                            && !self.player_protected(p.id)
                            && !self.player_hexproof_against(p.id, you, src)
                    })
                    .map(|p| Target::Player(p.id)),
            );
        };
        match kind {
            TargetKind::PlayerDealtCombatDamageByThis => out.extend(
                self.players
                    .iter()
                    .filter(|p| {
                        p.in_game()
                            && this.is_some_and(|s| self.combat_damage_by.contains(&(s, p.id)))
                            && !self.player_protected(p.id)
                            && !self.player_hexproof_against(p.id, you, src)
                    })
                    .map(|p| Target::Player(p.id)),
            ),
            TargetKind::Any => {
                // CR 115.4: a creature, player, planeswalker or battle.
                players(PlayerRel::Any, &mut out);
                out.extend(
                    self.battlefield
                        .iter()
                        .copied()
                        .filter(|id| {
                            self.is_any_target_permanent(*id) && self.targetable_by(*id, you, src)
                        })
                        .map(Target::Object),
                );
            }
            TargetKind::Player(rel) => players(*rel, &mut out),
            // "target player or planeswalker", "target opponent or
            // planeswalker" (CR 115.1).
            TargetKind::PlayerOrPlaneswalker | TargetKind::OpponentOrPlaneswalker => {
                let rel = if matches!(kind, TargetKind::OpponentOrPlaneswalker) {
                    PlayerRel::Opponent
                } else {
                    PlayerRel::Any
                };
                players(rel, &mut out);
                out.extend(
                    self.battlefield
                        .iter()
                        .copied()
                        .filter(|id| {
                            self.chars(*id)
                                .is_some_and(|c| c.is(CardType::Planeswalker))
                                && self.targetable_by(*id, you, src)
                        })
                        .map(Target::Object),
                );
            }
            // Cards in graveyards (an Aura's "enchant creature card in a graveyard").
            TargetKind::Object(f) if f.zone == Some(kiln_cards::ir::ZoneName::Graveyard) => out
                .extend(
                    self.players
                        .iter()
                        .flat_map(|p| p.graveyard.iter().copied())
                        // CR 115.5: a card being cast can't target itself.
                        .filter(|id| Some(*id) != this && self.matches_filter(*id, f, you, this))
                        .map(Target::Object),
                ),
            // "target instant or sorcery card from your graveyard or exiled
            // card with flashback you own" (Sorceress's Schemes).
            TargetKind::Object(f) if off_battlefield_choice(f) => out.extend(
                self.players
                    .iter()
                    .flat_map(|p| p.graveyard.iter().copied())
                    .chain(self.exile.iter().copied())
                    .filter(|id| Some(*id) != this && self.matches_filter(*id, f, you, this))
                    .map(Target::Object),
            ),
            // The source is `this` for "another target ..." and "it's blocking".
            TargetKind::Object(f) => out.extend(
                self.battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.matches_filter(*id, f, you, this) && self.targetable_by(*id, you, src)
                    })
                    .map(Target::Object),
            ),
            TargetKind::Spell(f) => out.extend(
                self.stack
                    .iter()
                    .rev()
                    .map(|s| s.object)
                    .filter(|id| Some(*id) != this && self.is_spell_matching(*id, f, you))
                    .map(Target::Object),
            ),
            TargetKind::SpellOrPermanent(f) => {
                out.extend(
                    self.stack
                        .iter()
                        .rev()
                        .filter(|s| s.is_spell())
                        .map(|s| s.object)
                        .filter(|id| Some(*id) != this && self.is_spell_matching(*id, f, you))
                        .map(Target::Object),
                );
                out.extend(
                    self.battlefield
                        .iter()
                        .copied()
                        .filter(|id| {
                            self.matches_filter(*id, f, you, this)
                                && self.targetable_by(*id, you, src)
                        })
                        .map(Target::Object),
                );
            }
            TargetKind::Ability => out.extend(self.stack_ability_targets(this)),
            TargetKind::AbilityControlledBy(rel) => out.extend(
                self.stack_ability_targets(this)
                    .into_iter()
                    .filter(|t| self.ability_controlled_by(*t, *rel, you)),
            ),
            TargetKind::SpellOrAbility(f) => {
                out.extend(
                    self.stack
                        .iter()
                        .rev()
                        .filter(|s| s.is_spell())
                        .map(|s| s.object)
                        .filter(|id| Some(*id) != this && self.is_spell_matching(*id, f, you))
                        .map(Target::Object),
                );
                // "with a single target" applies to abilities too (CR 115.10a).
                out.extend(
                    self.stack_ability_targets(this)
                        .into_iter()
                        .filter(|t| !f.single_target || self.single_target_ability(*t)),
                );
            }
        }
        out
    }

    /// Abilities on the stack as targets, top first (CR 115.1; an ability
    /// being put on the stack can't target itself, CR 115.5).
    /// An ability on the stack with exactly one target (CR 115.10a).
    fn single_target_ability(&self, t: Target) -> bool {
        self.stack_position(t)
            .and_then(|i| self.stack.get(i))
            .is_some_and(|s| s.targets.len() == 1)
    }

    fn stack_ability_targets(&self, this: Option<ObjectId>) -> Vec<Target> {
        let mut out = Vec::new();
        let mut seen: Vec<(ObjectId, u8)> = Vec::new();
        for s in &self.stack {
            let Some(ability) = s.ability else { continue };
            let nth = seen.iter().filter(|x| **x == (s.object, ability)).count();
            seen.push((s.object, ability));
            out.push(Target::StackAbility {
                source: s.object,
                ability,
                nth: u8::try_from(nth).unwrap_or(u8::MAX),
            });
        }
        // The ability being activated is the topmost item; it isn't a candidate.
        if this.is_some()
            && self
                .stack
                .last()
                .is_some_and(|s| !s.is_spell() && Some(s.object) == this)
        {
            out.pop();
        }
        out.reverse();
        out
    }

    /// The stack position of a spell (by object) or an ability target.
    /// Whether stack ability `t` is controlled by a player related to `you`
    /// by `rel` (CR 113.8: an ability's controller).
    fn ability_controlled_by(&self, t: Target, rel: PlayerRel, you: PlayerId) -> bool {
        self.stack_position(t)
            .is_some_and(|i| self.player_rel(rel, you, self.stack[i].controller))
    }

    pub(crate) fn stack_position(&self, t: Target) -> Option<usize> {
        match t {
            Target::Object(id) => self
                .stack
                .iter()
                .rposition(|s| s.object == id && s.is_spell())
                .or_else(|| self.stack.iter().rposition(|s| s.object == id)),
            Target::StackAbility {
                source,
                ability,
                nth,
            } => self
                .stack
                .iter()
                .enumerate()
                .filter(|(_, s)| s.object == source && s.ability == Some(ability))
                .nth(usize::from(nth))
                .map(|(i, _)| i),
            Target::Player(_) => None,
        }
    }

    /// CR 702.18a (shroud), 702.11b (hexproof), 702.16b (protection): whether
    /// a spell or ability controlled by `you`, from source `src`, may target
    /// permanent `id`.
    pub(crate) fn targetable_by(&self, id: ObjectId, you: PlayerId, src: Option<&CardDef>) -> bool {
        let kw = self.keywords(id);
        if kw.has(Keywords::SHROUD) {
            return false;
        }
        if src.is_some_and(|s| self.protected_from(id, s, you)) {
            return false;
        }
        let opponent = self.obj(id).is_some_and(|o| o.controller != you);
        // CR 702.11d: hexproof from a quality the opponent's source has.
        if opponent
            && let Some(s) = src
            && Color::ALL
                .iter()
                .enumerate()
                .any(|(i, c)| kw.has(Keywords::HEXPROOF_FROM[i]) && s.colors.contains(*c))
        {
            return false;
        }
        // Hexproof from activated and triggered abilities: a source that's a
        // permanent card (not an Aura spell enchanting) is targeting with an
        // ability; spells are instants, sorceries or Auras.
        if opponent
            && src.is_some_and(|s| {
                s.is_permanent_card() && s.enchant.is_none() && !s.is(CardType::Instant)
            })
            && self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(source, _, e)| {
                *source == id
                    && matches!(
                        e,
                        kiln_cards::ir::StaticEffect::Rule(
                            kiln_cards::ir::RuleMod::HexproofFromAbilities
                        )
                    )
            })
        {
            return false;
        }
        // Autumn's Veil: its controller's creatures can't be the targets of
        // spells of those colors, whoever controls them.
        if let Some(s) = src
            && (s.is(CardType::Instant) || s.is(CardType::Sorcery) || s.enchant.is_some())
            && !self.player_rules_eot.is_empty()
            && self.is_creature(id)
            && let Some(controller) = self.obj(id).map(|o| o.controller)
            && self.player_rules_eot.iter().any(|(q, r)| {
                *q == controller
                    && matches!(r, kiln_cards::ir::PlayerRuleKind::CreaturesUntargetableBySpells(cs)
                        if Color::ALL.iter().any(|c| cs.contains(*c) && s.colors.contains(*c)))
            })
        {
            return false;
        }
        !(kw.has(Keywords::HEXPROOF) && opponent)
    }

    /// CR 702.16a: whether permanent `id` has protection from a source with
    /// definition `src` controlled by `src_controller`.
    pub(crate) fn protected_from(
        &self,
        id: ObjectId,
        src: &CardDef,
        src_controller: PlayerId,
    ) -> bool {
        let Some(o) = self.obj(id) else {
            return false;
        };
        self.abilities_of(id).iter().any(|(_, a)| {
            matches!(a, kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::Protection(f))
                if crate::triggers::card_matches(self, src, src_controller, f, o.controller))
        })
    }

    fn is_spell_matching(&self, id: ObjectId, f: &ObjectFilter, you: PlayerId) -> bool {
        let mut f = f.clone();
        f.zone = None;
        self.obj(id).is_some_and(|o| o.zone == ZoneId::Stack)
            && self.matches_filter(id, &f, you, None)
    }

    /// CR 608.2b: whether a chosen target is still legal as the spell or
    /// ability resolves. An object target must still be the same object in the
    /// same zone (a zone change makes a new object, CR 400.7).
    pub(crate) fn target_still_legal(
        &self,
        kind: &TargetKind,
        t: Target,
        you: PlayerId,
        src: Option<&CardDef>,
        this: Option<ObjectId>,
    ) -> bool {
        match (kind, t) {
            (TargetKind::Any | TargetKind::PlayerOrPlaneswalker, Target::Player(p)) => {
                self.in_game(p)
                    && !self.player_protected(p)
                    && !self.player_hexproof_against(p, you, src)
            }
            // The record outlives the source: its object id still names it
            // after it was sacrificed (CR 400.7, 608.2b).
            (TargetKind::PlayerDealtCombatDamageByThis, Target::Player(p)) => {
                self.in_game(p)
                    && this.is_some_and(|s| self.combat_damage_by.contains(&(s, p)))
                    && !self.player_protected(p)
                    && !self.player_hexproof_against(p, you, src)
            }
            (TargetKind::OpponentOrPlaneswalker, Target::Player(p)) => {
                self.in_game(p)
                    && self.player_rel(PlayerRel::Opponent, you, p)
                    && !self.player_protected(p)
                    && !self.player_hexproof_against(p, you, src)
            }
            (TargetKind::Player(rel), Target::Player(p)) => {
                self.in_game(p)
                    && self.player_rel(*rel, you, p)
                    && !self.player_protected(p)
                    && !self.player_hexproof_against(p, you, src)
            }
            (TargetKind::Any, Target::Object(id)) => {
                self.on_battlefield(id)
                    && self.is_any_target_permanent(id)
                    && self.targetable_by(id, you, src)
            }
            (
                TargetKind::PlayerOrPlaneswalker | TargetKind::OpponentOrPlaneswalker,
                Target::Object(id),
            ) => {
                self.on_battlefield(id)
                    && self.chars(id).is_some_and(|c| c.is(CardType::Planeswalker))
                    && self.targetable_by(id, you, src)
            }
            (TargetKind::Object(f), Target::Object(id))
                if f.zone == Some(kiln_cards::ir::ZoneName::Graveyard) =>
            {
                self.obj(id)
                    .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_)))
                    && self.matches_filter(id, f, you, this)
            }
            (TargetKind::Object(f), Target::Object(id)) if off_battlefield_choice(f) => {
                self.obj(id).is_some_and(|o| {
                    matches!(o.zone, ZoneId::Graveyard(_)) || o.zone == ZoneId::Exile
                }) && self.matches_filter(id, f, you, this)
            }
            (TargetKind::Object(f), Target::Object(id)) => {
                self.on_battlefield(id)
                    && self.matches_filter(id, f, you, this)
                    && self.targetable_by(id, you, src)
            }
            (TargetKind::Spell(f) | TargetKind::SpellOrAbility(f), Target::Object(id)) => {
                self.is_spell_matching(id, f, you)
            }
            (TargetKind::SpellOrPermanent(f), Target::Object(id)) => {
                if self.on_battlefield(id) {
                    self.matches_filter(id, f, you, this) && self.targetable_by(id, you, src)
                } else {
                    self.is_spell_matching(id, f, you)
                }
            }
            (TargetKind::SpellOrAbility(f), t @ Target::StackAbility { .. }) => {
                self.stack_position(t).is_some()
                    && (!f.single_target || self.single_target_ability(t))
            }
            (TargetKind::Ability, t @ Target::StackAbility { .. }) => {
                self.stack_position(t).is_some()
            }
            (TargetKind::AbilityControlledBy(rel), t @ Target::StackAbility { .. }) => {
                self.ability_controlled_by(t, *rel, you)
            }
            _ => false,
        }
    }

    pub(crate) fn on_battlefield(&self, id: ObjectId) -> bool {
        // A phased-out permanent is treated as though it doesn't exist (CR 702.26b).
        self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
            && (self.phased_out.is_empty() || self.battlefield.contains(&id))
    }

    /// CR 702.16b, 702.16j: a player with protection from everything can't
    /// be targeted.
    fn player_protected(&self, p: PlayerId) -> bool {
        self.has_player_rule(p, kiln_cards::ir::PlayerRuleKind::ProtectionFromEverything)
    }

    /// CR 702.11d: player `p` has hexproof from a color of an opponent's source.
    fn player_hexproof_against(&self, p: PlayerId, you: PlayerId, src: Option<&CardDef>) -> bool {
        // CR 702.18a: shroud stops everyone; CR 702.11c: hexproof, opponents.
        if self.pool.has_rule_statics()
            && (self.player_has_rule(p, kiln_cards::ir::PlayerRuleKind::Shroud)
                || (p != you && self.player_has_rule(p, kiln_cards::ir::PlayerRuleKind::Hexproof)))
        {
            return true;
        }
        p != you
            && src.is_some_and(|s| {
                self.player_rules_eot.iter().any(|(q, r)| {
                    *q == p
                        && matches!(r, kiln_cards::ir::PlayerRuleKind::HexproofFrom(cs)
                            if Color::ALL.iter().any(|c| cs.contains(*c) && s.colors.contains(*c)))
                })
            })
    }

    /// CR 115.4: permanents "any target" can choose.
    fn is_any_target_permanent(&self, id: ObjectId) -> bool {
        self.chars(id).is_some_and(|c| {
            c.is(CardType::Creature) || c.is(CardType::Planeswalker) || c.is(CardType::Battle)
        })
    }
}

fn zone_is(z: kiln_cards::ir::ZoneName, actual: ZoneId) -> bool {
    use kiln_cards::ir::ZoneName as Z;
    matches!(
        (z, actual),
        (Z::Hand, ZoneId::Hand(_))
            | (Z::Library, ZoneId::Library(_))
            | (Z::Graveyard, ZoneId::Graveyard(_))
            | (Z::Battlefield, ZoneId::Battlefield)
            | (Z::Exile, ZoneId::Exile)
            | (Z::Stack, ZoneId::Stack)
            | (Z::Command, ZoneId::Command)
    )
}

/// A target filter whose alternatives are all cards in graveyards or exile
/// ("… card from your graveyard or exiled card with flashback you own").
fn off_battlefield_choice(f: &ObjectFilter) -> bool {
    f.zone.is_none()
        && !f.any_of.is_empty()
        && f.any_of.iter().all(|g| {
            matches!(
                g.zone,
                Some(kiln_cards::ir::ZoneName::Graveyard | kiln_cards::ir::ZoneName::Exile)
            )
        })
}
