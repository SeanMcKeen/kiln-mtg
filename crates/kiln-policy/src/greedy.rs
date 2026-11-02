//! The greedy baseline (`docs/14 Players & Policies/A - Baseline Policies.md`,
//! M3 plan B-D12).
//!
//! One-ply heuristics over the [`PlayerView`] only: play a land, cast the
//! most expensive useful spell, aim harmful effects at opponents and
//! helpful ones at itself, attack and block when its creature survives.
//! It's a yardstick for the statistics in M7, not a strong player.

use kiln_engine::decision::{CardPurpose, OptionalKind};
use kiln_engine::ir::{self, Effect, TargetKind};
use kiln_engine::{
    Action, DecisionKind, DefId, PaymentPlan, PendingDecision, PlayerView, Step, Target,
};
use kiln_types::{CardType, ObjectId, PlayerId};

use crate::Policy;
use crate::sense::{self, Depth, harmful};

/// The greedy baseline policy. Deterministic: ties go to the lowest option index.
///
/// It activates each ability at most once per turn: repeating one rarely
/// helps a baseline, and loops that change nothing (a free equip, Basalt
/// Monolith paying for its own untap) would otherwise never end.
#[derive(Debug, Clone, Default)]
pub struct GreedyPolicy {
    turn: u32,
    activated: Vec<(ObjectId, u8)>,
    /// How hard [`sense`] looks before it scores options: `Text` in search's
    /// playouts (cheap), `DryRun` when it pilots a seat in the real game.
    depth: Depth,
    /// Folly verdicts this turn, by step and action: a dry run per action
    /// and step, not per priority stop.
    verdicts: Vec<(Step, Action, bool)>,
    /// Positions (by [`Self::mana_key`]) this turn where no mana source
    /// unlocked a better spell: nothing will until the hand, the pool or the
    /// untapped permanents change.
    no_unlock: Vec<u64>,
}

impl GreedyPolicy {
    /// Greedy for a seat in the real game: dry runs drop abilities and
    /// spells that would do nothing ([`sense`]).
    pub fn piloting() -> Self {
        Self {
            depth: Depth::DryRun,
            ..Self::default()
        }
    }

    /// Greedy that ignores [`sense`] (M9's baseline, for comparisons).
    pub fn without_sense() -> Self {
        Self {
            depth: Depth::Off,
            ..Self::default()
        }
    }

    fn lands_in_play(view: &PlayerView<'_>) -> usize {
        view.battlefield()
            .iter()
            .filter(|id| {
                view.object(**id).is_some_and(|o| o.controller == view.me())
                    && view.card(**id).is_some_and(|d| d.is(CardType::Land))
            })
            .count()
    }

    fn lands_in_hand(view: &PlayerView<'_>) -> usize {
        view.hand()
            .iter()
            .filter(|id| view.card(**id).is_some_and(|d| d.is(CardType::Land)))
            .count()
    }

    /// How much keeping a card is worth (for discards, bottoms and sacrifices).
    fn keep_value(view: &PlayerView<'_>, id: ObjectId) -> i64 {
        let Some(d) = view.card(id) else { return 0 };
        if d.token {
            return -10;
        }
        if d.is(CardType::Land) {
            return if Self::lands_in_play(view) + Self::lands_in_hand(view) < 5 {
                40
            } else {
                5
            };
        }
        let power = view.object(id).and_then(|o| o.power).unwrap_or(0);
        i64::from(d.mana_value()) * 10 + i64::from(power)
    }

    /// Whether an opponent has a permanent of one of the filter's card types
    /// (a cheap stand-in for "this removal spell has a good target").
    fn opponent_has(view: &PlayerView<'_>, kind: &TargetKind) -> bool {
        let types: &[String] = match kind {
            TargetKind::Object(f) => &f.types,
            _ => return true,
        };
        view.battlefield().iter().any(|id| {
            view.object(*id).is_some_and(|o| o.controller != view.me())
                && view.card(*id).is_some_and(|d| {
                    types.is_empty()
                        || types.iter().any(|t| {
                            CardType::ALL
                                .iter()
                                .any(|ct| ct.word().eq_ignore_ascii_case(t) && d.is(*ct))
                        })
                })
        })
    }

    pub(crate) fn cast_score(view: &PlayerView<'_>, id: ObjectId) -> i64 {
        let Some(d) = view.card(id) else { return 0 };
        let stack = view.stack();
        if let Some(spell) = d.spell() {
            let targets_spells = spell
                .targets
                .iter()
                .any(|t| matches!(t.what, TargetKind::Spell(_)));
            if targets_spells {
                // Counter only an opponent's spell.
                return if stack.last().is_some_and(|s| s.controller != view.me()) {
                    500
                } else {
                    0
                };
            }
            if !stack.is_empty() {
                return 0;
            }
            if harmful(&spell.effect)
                && !spell
                    .targets
                    .iter()
                    .all(|t| Self::opponent_has(view, &t.what))
            {
                return 0;
            }
        } else if !stack.is_empty() {
            return 0;
        }
        100 + i64::from(d.mana_value()) * 10
    }

    fn activate_score(view: &PlayerView<'_>, source: ObjectId, ability: u8) -> i64 {
        if !view.stack().is_empty() {
            return 0;
        }
        let Some(ir::Ability::Activated(x)) = view.object_ability(source, ability) else {
            return 0;
        };
        if harmful(&x.effect) && !x.targets.iter().all(|t| Self::opponent_has(view, &t.what)) {
            return 0;
        }
        // Moving attached Equipment around gains nothing (and a free equip
        // would repeat forever).
        if matches!(x.effect, Effect::Attach { .. }) && view.attached_to(source).is_some() {
            return 0;
        }
        50
    }

    /// The best-scoring action that isn't a folly ([`sense::action_folly`],
    /// checked best first so dry runs happen only for contenders, and once
    /// per action and step); option 0 (pass) when nothing scores.
    fn priority(
        &mut self,
        view: &PlayerView<'_>,
        d: &PendingDecision,
        actions: &[Action],
    ) -> usize {
        let (activated, depth) = (&self.activated, self.depth);
        let mut scored: Vec<(i64, usize)> = actions
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let score = match *a {
                    Action::PlayLand(_) => 1000,
                    Action::Cast(id) => Self::cast_score(view, id),
                    Action::Activate { source, ability }
                        if activated.contains(&(source, ability)) =>
                    {
                        0
                    }
                    Action::Activate { source, ability } => {
                        Self::activate_score(view, source, ability)
                    }
                    Action::Pass | Action::ActivateMana { .. } => 0,
                };
                (score, i)
            })
            .filter(|(score, _)| *score > 0)
            .collect();
        // Highest score first; ties to the lowest index.
        scored.sort_by_key(|(score, i)| (std::cmp::Reverse(*score), *i));
        let step = view.turn().step;
        for (_, i) in scored {
            let a = actions[i];
            let folly = match self.verdicts.iter().find(|(s, x, _)| *s == step && *x == a) {
                Some((_, _, f)) => *f,
                None => {
                    let f = sense::policy_action_folly(view, d, i, &a, depth).is_some();
                    self.verdicts.push((step, a, f));
                    f
                }
            };
            if !folly {
                return i;
            }
        }
        0
    }

    /// Whether looking for mana that unlocks a spell could pay off: the
    /// player's own main phase with an empty stack, a mana source plans
    /// can't use, and a spell in hand that isn't castable now but costs no
    /// more than all the mana the player could make.
    fn worth_mana_lookahead(view: &PlayerView<'_>, actions: &[Action]) -> bool {
        let manual_source = actions.iter().any(|a| match a {
            Action::ActivateMana { source, ability } => view
                .card(*source)
                .and_then(|def| def.mana_abilities.get(usize::from(*ability)))
                .is_some_and(|m| !m.tap_only),
            _ => false,
        });
        manual_source && Self::could_use_more_mana(view, actions)
    }

    /// The player's own main phase with an empty stack, and a nonland card
    /// in hand that isn't castable now (not among `actions`) but costs no
    /// more than all the mana the player could make.
    fn could_use_more_mana(view: &PlayerView<'_>, actions: &[Action]) -> bool {
        let me = view.me();
        let t = view.turn();
        if t.active != me
            || !matches!(t.step, Step::PrecombatMain | Step::PostcombatMain)
            || !view.stack().is_empty()
        {
            return false;
        }
        let potential: u32 = view.player(me).mana_pool.iter().sum::<u32>()
            + view
                .battlefield()
                .iter()
                .filter(|id| {
                    view.object(**id)
                        .is_some_and(|o| o.controller == me && !o.tapped)
                })
                .filter_map(|id| view.card(*id))
                .map(|def| {
                    def.mana_abilities
                        .iter()
                        .flat_map(|m| m.bags.iter())
                        .map(|b| b.iter().map(|n| u32::from(*n)).sum::<u32>())
                        .max()
                        .unwrap_or(0)
                })
                .sum::<u32>();
        view.hand().iter().any(|id| {
            !actions.contains(&Action::Cast(*id))
                && view
                    .card(*id)
                    .is_some_and(|def| !def.is(CardType::Land) && def.mana_value() <= potential)
        })
    }

    fn target_score(view: &PlayerView<'_>, t: Option<Target>, bad: bool) -> i64 {
        let me = view.me();
        let mine = |p: PlayerId| p == me;
        match t {
            None => 0,
            Some(Target::Player(p)) => match (bad, mine(p)) {
                (true, true) | (false, false) => -100,
                (true, false) => 20 + view.player(p).life,
                (false, true) => 100,
            },
            // An ability on the stack: hurt opponents' abilities, help one's own.
            Some(Target::StackAbility { source, .. }) => {
                let controller = view
                    .stack()
                    .iter()
                    .find(|s| s.object == source)
                    .map_or(me, |s| s.controller);
                match (bad, mine(controller)) {
                    (true, true) | (false, false) => -100,
                    (true, false) | (false, true) => 40,
                }
            }
            Some(Target::Object(id)) => {
                let controller = view
                    .object(id)
                    .map(|o| o.controller)
                    .or_else(|| {
                        view.stack()
                            .iter()
                            .find(|s| s.object == id)
                            .map(|s| s.controller)
                    })
                    .unwrap_or(me);
                let value = Self::keep_value(view, id).max(1);
                match (bad, mine(controller)) {
                    (true, true) | (false, false) => -100,
                    (true, false) | (false, true) => 30 + value,
                }
            }
        }
    }

    fn choose_target(view: &PlayerView<'_>, spell: ObjectId, targets: &[Option<Target>]) -> usize {
        // Harmful and neutral effects (looking at a hand, tapping) go to
        // opponents, helpful ones to oneself.
        let bad = sense::aimed(view, spell) != sense::Aim::Help;
        argmax(targets.iter().map(|t| Self::target_score(view, *t, bad)))
    }

    fn attack(view: &PlayerView<'_>, creature: ObjectId, targets: &[Option<PlayerId>]) -> usize {
        let Some(me) = view.object(creature) else {
            return 0;
        };
        let (power, toughness) = (me.power.unwrap_or(0), me.toughness.unwrap_or(0));
        if power <= 0 {
            return 0;
        }
        let mut best = (0, i64::MIN);
        for (i, t) in targets.iter().enumerate() {
            let Some(p) = t else { continue };
            let blockers = view.untapped_creatures(*p);
            let safe = blockers.iter().all(|b| {
                view.object(*b)
                    .and_then(|o| o.power)
                    .is_none_or(|bp| bp < toughness)
            });
            // Prefer the opponent with the lowest life among safe attacks.
            let score = -view.player(*p).life;
            if safe && score > best.1 {
                best = (i, score);
            }
        }
        best.0
    }

    fn block(view: &PlayerView<'_>, creature: ObjectId, attackers: &[Option<ObjectId>]) -> usize {
        let Some(me) = view.object(creature) else {
            return 0;
        };
        let (power, toughness) = (me.power.unwrap_or(0), me.toughness.unwrap_or(0));
        let incoming: i64 = attackers
            .iter()
            .flatten()
            .filter_map(|a| view.object(*a).and_then(|o| o.power))
            .map(i64::from)
            .sum();
        let in_danger = incoming >= view.player(view.me()).life;
        let mut best = (usize::MAX, i64::MIN);
        for (i, a) in attackers.iter().enumerate() {
            let Some(a) = a else { continue };
            let Some(o) = view.object(*a) else { continue };
            let (ap, at) = (o.power.unwrap_or(0), o.toughness.unwrap_or(0));
            let survives = ap < toughness;
            let kills = power >= at;
            let score = match (survives, kills) {
                (true, true) => 300 + i64::from(ap),
                (true, false) => 100 + i64::from(ap),
                (false, true) => 50 + i64::from(ap),
                (false, false) if in_danger => i64::from(ap),
                (false, false) => continue,
            };
            if score > best.1 {
                best = (i, score);
            }
        }
        if best.0 == usize::MAX {
            // Not blocking is option 0 when it's legal; otherwise block somewhere.
            0
        } else {
            best.0
        }
    }

    fn choose_card(
        view: &PlayerView<'_>,
        purpose: CardPurpose,
        cards: &[Option<ObjectId>],
    ) -> usize {
        let lands = Self::lands_in_play(view);
        match purpose {
            CardPurpose::Search | CardPurpose::Take => argmax(cards.iter().map(|c| match c {
                None => -1,
                Some(id) => {
                    let land = view.card(*id).is_some_and(|d| d.is(CardType::Land));
                    if land && lands < 4 {
                        1000
                    } else {
                        Self::keep_value(view, *id)
                    }
                }
            })),
            CardPurpose::PutOnBottom => argmax(cards.iter().map(|c| match c {
                None => 0,
                Some(id) => {
                    let land = view.card(*id).is_some_and(|d| d.is(CardType::Land));
                    if land && lands >= 5 { 1 } else { -1 }
                }
            })),
            CardPurpose::Discard | CardPurpose::Sacrifice | CardPurpose::Exile => {
                argmax(cards.iter().map(|c| match c {
                    None => i64::MIN,
                    Some(id) => -Self::keep_value(view, *id),
                }))
            }
            // Ordering and moving: the first card.
            _ => cards.iter().position(Option::is_some).unwrap_or(0),
        }
    }

    /// Name a card (CR 201.4). Demonic Consultation exiles until it finds the
    /// name, so name a card still in the library (a spell before a land);
    /// with a win off an empty library ready (an Oracle on the stack, a Lab
    /// Maniac in play) name one that isn't there, to exile it all.
    fn choose_name(view: &PlayerView<'_>, names: &[Option<DefId>]) -> usize {
        let me = view.me();
        let on_stack = view.stack().iter().any(|s| {
            s.controller == me
                && view
                    .definition(s.def)
                    .abilities
                    .iter()
                    .any(|a| matches!(a, ir::Ability::Triggered(_)) && wins_on_empty_library(a))
        });
        let in_play = view.battlefield().iter().any(|&id| {
            view.object(id).is_some_and(|o| o.controller == me)
                && view.card(id).is_some_and(|d| {
                    d.abilities.iter().any(|a| {
                        matches!(a, ir::Ability::Replacement(_) | ir::Ability::Static(_))
                            && wins_on_empty_library(a)
                    })
                })
        });
        if on_stack || in_play {
            return names.iter().position(Option::is_none).unwrap_or(0);
        }
        let library = view.own_library_contents();
        argmax(names.iter().map(|n| match n {
            Some(d) if library.binary_search(d).is_ok() => {
                if view.definition(*d).is(CardType::Land) {
                    1
                } else {
                    2
                }
            }
            _ => 0,
        }))
    }

    /// The payment plan to use: mana already floating first (it empties at
    /// the end of the step, CR 500.4), then the one that taps the least
    /// flexible sources, makes no mana it won't spend, and leaves creatures
    /// untapped. Never manual payment (the last option).
    fn pay(view: &PlayerView<'_>, plans: &[PaymentPlan]) -> usize {
        argmax(plans.iter().map(|p| {
            let made: u32 = p
                .activations
                .iter()
                .map(|(_, _, b)| b.iter().map(|x| u32::from(*x)).sum::<u32>())
                .sum();
            let spent: u32 = p.spend.iter().sum();
            let from_made = made.min(spent);
            let from_pool = i64::from(spent - from_made);
            let leftover = i64::from(made - from_made);
            let flex: i64 = p
                .activations
                .iter()
                .map(|(src, _, _)| Self::flexibility(view, *src))
                .sum();
            let creatures = p
                .activations
                .iter()
                .filter(|(src, _, _)| view.card(*src).is_some_and(|d| d.is(CardType::Creature)))
                .count();
            1000 * from_pool
                - 100 * leftover
                - 10 * flex
                - 30 * i64::try_from(creatures).unwrap_or(0)
        }))
    }

    /// How many kinds of mana a source can make (keep the flexible ones).
    fn flexibility(view: &PlayerView<'_>, source: ObjectId) -> i64 {
        let Some(def) = view.card(source) else {
            return 0;
        };
        let mut kinds = [false; 6];
        for m in &def.mana_abilities {
            for bag in &m.bags {
                for (k, n) in bag.iter().enumerate() {
                    kinds[k] |= *n > 0;
                }
            }
        }
        i64::try_from(kinds.iter().filter(|k| **k).count()).unwrap_or(0)
    }

    /// What decides whether making mana could unlock a spell: the step, the
    /// hand, the pool and the player's untapped permanents.
    fn mana_key(view: &PlayerView<'_>) -> u64 {
        use std::hash::{Hash, Hasher};
        let me = view.me();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        view.turn().step.hash(&mut h);
        view.hand().hash(&mut h);
        view.player(me).mana_pool.hash(&mut h);
        for id in view.battlefield() {
            if view
                .object(*id)
                .is_some_and(|o| o.controller == me && !o.tapped)
            {
                id.hash(&mut h);
            }
        }
        h.finish()
    }

    /// Tap or untap the target of the resolving ability: option 1 (untap)
    /// for one's own permanent, 0 (tap) for an opponent's.
    fn tap_or_untap(view: &PlayerView<'_>) -> usize {
        let target = view.stack().last().and_then(|s| s.targets.first().copied());
        match target {
            Some(Target::Object(id))
                if view.object(id).is_some_and(|o| o.controller != view.me()) =>
            {
                0
            }
            _ => 1,
        }
    }

    fn mulligan(view: &PlayerView<'_>, taken: u32) -> usize {
        let lands = Self::lands_in_hand(view);
        usize::from(taken < 2 && !(2..=5).contains(&lands))
    }
}

/// Whether an ability wins off an empty library (Thassa's Oracle, Laboratory
/// Maniac, Jace, Wielder of Mysteries): a win effect checked against the
/// library's size.
fn wins_on_empty_library(a: &ir::Ability) -> bool {
    let s = format!("{a:?}");
    s.contains("WinGame") && s.contains("CardsInLibrary")
}

/// Index of the highest score; ties go to the lowest index.
fn argmax(scores: impl Iterator<Item = i64>) -> usize {
    let mut best = (0, i64::MIN);
    for (i, s) in scores.enumerate() {
        if s > best.1 {
            best = (i, s);
        }
    }
    best.0
}

impl Policy for GreedyPolicy {
    fn name(&self) -> String {
        "greedy".into()
    }

    /// Forgets the last game's once-per-turn bookkeeping (search reuses one
    /// greedy pilot across playouts).
    fn begin_game(&mut self, _seat: PlayerId, _seed: u64) {
        self.turn = 0;
        self.activated.clear();
        self.verdicts.clear();
        self.no_unlock.clear();
    }

    fn decide(&mut self, view: &PlayerView<'_>, d: &PendingDecision) -> u32 {
        let i = match &d.kind {
            DecisionKind::Mulligan { mulligans_taken } => Self::mulligan(view, *mulligans_taken),
            DecisionKind::BottomCard { cards, .. } | DecisionKind::Discard { cards, .. } => {
                argmax(cards.iter().map(|c| -Self::keep_value(view, *c)))
            }
            DecisionKind::Priority { actions } => {
                let turn = view.turn().number;
                if turn != self.turn {
                    self.turn = turn;
                    self.activated.clear();
                    self.verdicts.clear();
                    self.no_unlock.clear();
                }
                let mut i = self.priority(view, d, actions);
                // Piloting: a mana source plans can't use (a Signet) may
                // unlock a better spell; then make that mana first.
                if self.depth == Depth::DryRun && Self::worth_mana_lookahead(view, actions) {
                    let key = Self::mana_key(view);
                    if !self.no_unlock.contains(&key) {
                        let now = match actions.get(i) {
                            Some(Action::Cast(id)) => Self::cast_score(view, *id),
                            _ => 0,
                        };
                        let found = sense::mana_unlock(view, d, actions, &self.activated, &|v, id| {
                            Self::cast_score(v, id)
                        });
                        match found {
                            Some(m) if m.1 > now => {
                                i = m.0;
                                if let Some(Action::ActivateMana { source, ability }) = actions.get(i) {
                                    self.activated.push((*source, *ability));
                                }
                            }
                            _ => self.no_unlock.push(key),
                        }
                    }
                }
                if let Some(Action::Activate { source, ability }) = actions.get(i) {
                    self.activated.push((*source, *ability));
                }
                i
            }
            DecisionKind::ChooseTarget { spell, targets, .. } => {
                Self::choose_target(view, *spell, targets)
            }
            DecisionKind::DeclareAttacker {
                creature, targets, ..
            } => {
                Self::attack(view, *creature, targets)
            }
            DecisionKind::DeclareBlocker {
                creature,
                attackers,
            } => Self::block(view, *creature, attackers),
            DecisionKind::ChooseCard { purpose, cards, .. } => {
                Self::choose_card(view, *purpose, cards)
            }
            DecisionKind::ChooseName { names, .. } => Self::choose_name(view, names),
            // "You may", "if you do", and paying to stop an "unless" effect.
            DecisionKind::Optional { kind, .. } => match kind {
                OptionalKind::May
                | OptionalKind::IfDoes
                | OptionalKind::PayUnless
                | OptionalKind::Kicker => 1,
                // Repeating is a gamble; the baseline stops.
                OptionalKind::Repeat => 0,
                // Pestermite: untap one's own, tap an opponent's.
                OptionalKind::TapOrUntap => Self::tap_or_untap(view),
            },
            // Keep the commander available (CR 903.9).
            DecisionKind::CommanderZone { .. } => 1,
            // As much X as can be paid.
            DecisionKind::ChooseNumber { min, max, .. } => usize::try_from(max - min).unwrap_or(0),
            DecisionKind::ChooseMode { modes, .. } => {
                modes.iter().position(Option::is_some).unwrap_or(0)
            }
            DecisionKind::PayMana { plans, .. } => Self::pay(view, plans),
            // Redirecting (Deflecting Swat) or a copy's target: harm goes to
            // an opponent's, help to one's own; ties keep the current target.
            DecisionKind::ChangeTarget {
                spell,
                current,
                options,
                ..
            } => {
                let bad = sense::aimed(view, *spell) != sense::Aim::Help;
                argmax(
                    std::iter::once(Some(*current))
                        .chain(options.iter().map(|t| Some(*t)))
                        .map(|t| Self::target_score(view, t, bad)),
                )
            }
            // The mana that unlocks the best spell (piloting); else the first.
            DecisionKind::ChooseMana { .. }
                if self.depth == Depth::DryRun && Self::could_use_more_mana(view, &[]) =>
            {
                sense::best_mana_choice(view, d, &|v, id| Self::cast_score(v, id))
            }
            // The first legal option.
            DecisionKind::ManaStep { .. }
            | DecisionKind::AssignDamage { .. }
            | DecisionKind::LegendRule { .. }
            | DecisionKind::ChooseMana { .. }
            | DecisionKind::ChooseColor { .. }
            | DecisionKind::ChoosePlayer { .. }
            | DecisionKind::ChooseAttacked { .. }
            | DecisionKind::Vote { .. }
            | DecisionKind::ChooseCost { .. }
            | DecisionKind::ChooseSymbolPay { .. }
            | DecisionKind::OrderTriggers { .. }
            | DecisionKind::ChooseReplacement { .. }
            // Accept shortcuts others propose.
            | DecisionKind::RespondShortcut { .. } => 0,
            // Take the longest shortcut on offer.
            DecisionKind::ProposeShortcut { counts } => counts.len(),
        };
        u32::try_from(i.min(d.option_count().saturating_sub(1))).unwrap_or(0)
    }
}
