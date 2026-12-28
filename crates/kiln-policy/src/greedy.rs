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
use crate::eval;
use crate::lines;
use crate::repeat::{Progress, Repeats};
use crate::sense::{self, Depth, harmful};

/// Where a mana-engine verdict was reached: the player's public position
/// and how many of their permanents are tapped.
type StateKey = (Progress, usize);

fn state_key(view: &PlayerView<'_>) -> StateKey {
    let tapped = view
        .battlefield()
        .iter()
        .filter(|id| {
            view.object(**id)
                .is_some_and(|o| o.controller == view.me() && o.tapped)
        })
        .count();
    (Progress::of(view), tapped)
}

/// What a folly or win verdict on an action depends on besides the step:
/// for an ability, how often it was used this turn and whether its source
/// is tapped (a repeat, Basalt Monolith's untap); nothing for the rest, so
/// a turn's dry runs stay one per action and step.
type ActionKey = (u32, bool);

fn action_key(view: &PlayerView<'_>, repeats: &Repeats, a: &Action) -> ActionKey {
    match *a {
        Action::Activate { source, ability } => (
            repeats.times(view, source, ability),
            view.object(source).is_some_and(|o| o.tapped),
        ),
        _ => (0, false),
    }
}

/// A counterspell's score when there is something to counter.
const COUNTER: i64 = 500;
/// Mana-positive rocks: right after the land drop.
const MANA_FIRST: i64 = 950;
/// The next half of a mana engine's cycle ([`sense::mana_engine`]): before
/// anything that spends the mana.
const MANA_ENGINE: i64 = 960;
/// A line that completes a win (responding to one's own Oracle trigger).
const WIN_LINE: i64 = 3000;
/// An action a dry run shows wins the game.
const WINS_NOW: i64 = 5000;
/// A permanent piece of a live win line ([`lines`]): deployed before other
/// spells of its cost.
const LINE_PIECE: i64 = 300;
/// Library orders sampled before one more repeat (Ad Nauseam).
const REPEAT_SAMPLES: u64 = 4;
/// Repeating stops before the player's life could drop below this.
const REPEAT_LIFE_FLOOR: i64 = 5;

/// The greedy baseline policy. Deterministic: ties go to the lowest option index.
///
/// It repeats an ability within a turn only while each activation leaves
/// the player better off ([`Repeats`]): combos that use an ability many
/// times run (Basalt Monolith with Kinnan, Kiki-Jiki with Deceiver Exarch),
/// loops that change nothing (a free equip, Basalt Monolith alone) stop.
#[derive(Debug, Clone, Default)]
pub struct GreedyPolicy {
    turn: u32,
    repeats: Repeats,
    /// How hard [`sense`] looks before it scores options: `Text` in search's
    /// playouts (cheap), `DryRun` when it pilots a seat in the real game.
    depth: Depth,
    /// Folly verdicts this turn, by step, action and position: a dry run
    /// per action and position, not per priority stop (a repeat sees a new
    /// position: Basalt Monolith's untap is a folly only while untapped).
    verdicts: Vec<(Step, Action, ActionKey, bool)>,
    /// Positions (by [`Self::mana_key`]) this turn where no mana source
    /// unlocked a better spell: nothing will until the hand, the pool or the
    /// untapped permanents change.
    no_unlock: Vec<u64>,
    /// Win-now dry runs this turn, by step, stack depth, action and position.
    wins: Vec<(Step, usize, Action, ActionKey, bool)>,
    /// Mana-engine dry runs this turn, by step and position: the option
    /// that runs the next half of a net-positive cycle, if any.
    engines: Vec<(Step, StateKey, Option<Action>)>,
    /// A pilot inside a dry run: no look-ahead of its own (numbers, repeats,
    /// threats and wins use cheap rules), so dry runs never nest.
    nested: bool,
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

    /// Greedy inside a dry run ([`sense::settle`]): rules-text sense, no
    /// look-ahead.
    pub fn nested() -> Self {
        Self {
            nested: true,
            ..Self::default()
        }
    }

    /// Whether this pilot may play a rare choice out on a copy of the game
    /// (an X, one more repeat): not inside a dry run, and not with sense off.
    fn looks_ahead(&self) -> bool {
        !self.nested && self.depth != Depth::Off
    }

    /// Whether this pilot dry-runs frequent choices too (whether a counter
    /// is needed, whether a spell wins now): when piloting a seat in the
    /// real game; playouts use the rules-text versions.
    fn deep(&self) -> bool {
        !self.nested && self.depth == Depth::DryRun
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
            if Self::is_counter(spell) {
                // Counter only an opponent's spell or ability; whether it's
                // worth it is [`Self::priority`]'s call ([`sense::stack_threat`]).
                return if stack.last().is_some_and(|s| s.controller != view.me()) {
                    COUNTER
                } else {
                    0
                };
            }
            // The other half of an empty-library win: with one's own Thassa's
            // Oracle (or its trigger) on top, empty the library in response.
            if sense::empties_own_library(&spell.effect)
                && stack.last().is_some_and(|s| {
                    s.controller == view.me()
                        && view
                            .definition(s.def)
                            .abilities
                            .iter()
                            .any(sense::wins_on_empty_library)
                })
            {
                return WIN_LINE;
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
        // Mana that pays for itself at once (Sol Ring, Mana Crypt, Grim
        // Monolith) before anything else: it makes the rest castable.
        if Self::mana_positive(d) {
            return MANA_FIRST;
        }
        100 + i64::from(d.mana_value()) * 10
    }

    /// A spell that counters or stifles: it targets spells or abilities.
    fn is_counter(spell: &ir::SpellAbility) -> bool {
        spell.targets.iter().any(|t| {
            matches!(
                t.what,
                TargetKind::Spell(_) | TargetKind::Ability | TargetKind::SpellOrAbility(_)
            )
        })
    }

    /// A noncreature permanent whose {T} mana ability makes at least what it
    /// cost, usable the turn it enters.
    fn mana_positive(d: &kiln_engine::CardDef) -> bool {
        !d.is(CardType::Creature)
            && !d.is(CardType::Land)
            && d.spell().is_none()
            && d.mana_abilities.iter().any(|m| {
                m.tap_only
                    && m.bags
                        .iter()
                        .map(|b| b.iter().map(|n| u32::from(*n)).sum::<u32>())
                        .max()
                        .unwrap_or(0)
                        >= d.mana_value()
            })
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
        let key = state_key(view);
        let engine = self.engine(view, d, actions, key);
        let (repeats, depth) = (&self.repeats, self.depth);
        let mut scored: Vec<(i64, usize)> = actions
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let score = match *a {
                    _ if engine == Some(*a) && engine_allowed(repeats, view, a) => MANA_ENGINE,
                    Action::PlayLand(_) => 1000,
                    Action::Cast(id) => Self::cast_score(view, id),
                    Action::Activate { source, ability }
                        if !repeats.allows(view, source, ability) =>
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
        // Counters only for threats (sources: Sugihara, McGuinness, Kaylani
        // in `Play Quality Audit`): an opponent's spell that would win or
        // that aims at the player's own things. Ones that can lose the game
        // themselves (Pact of Negation) only stop a loss.
        let pass = actions.iter().position(|a| matches!(a, Action::Pass));
        let mut threat = None;
        for (score, i) in &mut scored {
            let Action::Cast(id) = actions[*i] else {
                continue;
            };
            let Some(spell) = view.card(id).and_then(|c| c.spell()) else {
                continue;
            };
            if *score != COUNTER || !Self::is_counter(spell) {
                continue;
            }
            let t = *threat.get_or_insert_with(|| match pass {
                Some(p) if self.deep() => sense::stack_threat(view, d, p),
                _ => sense::text_threat(view),
            });
            let worth = match t {
                sense::Threat::Loses | sense::Threat::AimsAtMyWin => true,
                sense::Threat::AimsAtMe => !sense::risks_own_loss(&spell.effect),
                sense::Threat::None => false,
            };
            if !worth {
                *score = 0;
            }
        }
        scored.retain(|(score, _)| *score > 0);
        // A spell or ability that can win outright (Thassa's Oracle, an
        // Approach): if a dry run shows it wins now, it comes first.
        if self.deep() {
            let (step, depth) = (view.turn().step, view.stack().len());
            for (score, i) in &mut scored {
                let a = actions[*i];
                let def = match a {
                    Action::Cast(id) | Action::Activate { source: id, .. } => view.card(id),
                    _ => None,
                };
                if !def.is_some_and(sense::can_win) {
                    continue;
                }
                let akey = action_key(view, &self.repeats, &a);
                let known = self
                    .wins
                    .iter()
                    .find(|(s, n, x, k, _)| *s == step && *n == depth && *x == a && *k == akey)
                    .map(|w| w.4);
                let wins = known.unwrap_or_else(|| {
                    let w = Self::wins_now(view, d, *i);
                    self.wins.push((step, depth, a, akey, w));
                    w
                });
                if wins {
                    *score = WINS_NOW;
                }
            }
        }
        // Win lines: a one-shot piece waits until the rest of its line is
        // ready (unless it wins now), a permanent piece comes down early.
        let states = lines::states(view);
        if !states.is_empty() {
            for (score, i) in &mut scored {
                let Action::Cast(id) = actions[*i] else {
                    continue;
                };
                let Some(name) = view.card(id).map(|c| c.name.as_str()) else {
                    continue;
                };
                if *score >= WIN_LINE {
                    continue;
                }
                if lines::holds(&states, name) {
                    *score = 0;
                } else if *score < MANA_FIRST && lines::deploys(&states, name) {
                    *score += LINE_PIECE;
                }
            }
            scored.retain(|(score, _)| *score > 0);
        }
        // Highest score first; ties to the lowest index.
        scored.sort_by_key(|(score, i)| (std::cmp::Reverse(*score), *i));
        let step = view.turn().step;
        for (_, i) in scored {
            let a = actions[i];
            let akey = action_key(view, &self.repeats, &a);
            let folly = match self
                .verdicts
                .iter()
                .find(|(s, x, k, _)| *s == step && *x == a && *k == akey)
            {
                Some((_, _, _, f)) => *f,
                None => {
                    let f = sense::policy_action_folly(view, d, i, &a, depth).is_some();
                    self.verdicts.push((step, a, akey, f));
                    f
                }
            };
            if !folly {
                return i;
            }
        }
        0
    }

    /// The action that runs the next half of a net-positive mana engine
    /// ([`sense::mana_engine`]), cached per step and position. Not inside a
    /// dry run, not with sense off, and only with an empty stack: the
    /// engine makes mana for the player's own turn to spend.
    fn engine(
        &mut self,
        view: &PlayerView<'_>,
        d: &PendingDecision,
        actions: &[Action],
        key: StateKey,
    ) -> Option<Action> {
        if !self.looks_ahead() || !view.stack().is_empty() {
            return None;
        }
        let step = view.turn().step;
        if let Some(e) = self
            .engines
            .iter()
            .find(|(s, k, _)| *s == step && *k == key)
        {
            return e.2;
        }
        let e = sense::mana_engine(view, d, actions).and_then(|i| actions.get(i).copied());
        self.engines.push((step, key, e));
        e
    }

    /// Whether playing option `index` out, with everyone passing, wins.
    fn wins_now(view: &PlayerView<'_>, d: &PendingDecision, index: usize) -> bool {
        let seed = u64::from(view.turn().number) << 32 ^ index as u64 ^ 0x3171;
        sense::settle(view, d, index, 0, seed).is_some_and(|g| {
            matches!(g.result(), Some(kiln_engine::GameResult::Win { player, .. }) if *player == view.me())
        })
    }

    /// Choose a number (an X): play each out to resolution on a copy of the
    /// game and keep the best position ([`eval::evaluate`]); ties to the
    /// smallest. Toxic Deluge then pays what kills the creatures that
    /// matter, never the whole life total. Without look-ahead: the largest
    /// that isn't a folly.
    fn choose_number(&self, view: &PlayerView<'_>, d: &PendingDecision) -> usize {
        let n = d.option_count();
        let judged = sense::policy_judge(view, d, Depth::Text);
        let largest_ok = (0..n).rev().find(|i| judged[*i].is_none()).unwrap_or(0);
        if !self.looks_ahead() || n <= 1 {
            return largest_ok;
        }
        let below = view.stack().len().saturating_sub(1);
        let me = view.me();
        let candidates = (0..n.min(25)).chain(std::iter::once(n - 1));
        let mut best: Option<(i64, usize)> = None;
        for i in candidates {
            if judged[i].is_some() || best.is_some_and(|(_, b)| b == i) {
                continue;
            }
            let seed = u64::from(view.turn().number) << 32 ^ i as u64 ^ 0x9A3;
            let Some(g) = sense::settle(view, d, i, below, seed) else {
                continue;
            };
            let v = eval::evaluate(&g, me);
            if best.is_none_or(|(bv, _)| v > bv) {
                best = Some((v, i));
            }
        }
        best.map_or(largest_ok, |(_, i)| i)
    }

    /// Repeat a process (Ad Nauseam) while one more round looks better than
    /// stopping on every sampled library order and never kills or leaves the
    /// player under [`REPEAT_LIFE_FLOOR`]. Without look-ahead: stop.
    fn repeat(&self, view: &PlayerView<'_>, d: &PendingDecision) -> usize {
        if !self.looks_ahead() || d.option_count() < 2 {
            return 0;
        }
        let me = view.me();
        let below = view.stack().len().saturating_sub(1);
        let seed = u64::from(view.turn().number) << 32 ^ 0xAD;
        let Some(stop) = sense::settle(view, d, 0, below, seed).map(|g| eval::evaluate(&g, me))
        else {
            return 0;
        };
        let mut total = 0;
        for k in 0..REPEAT_SAMPLES {
            let Some(g) = sense::settle(view, d, 1, below, seed ^ (k + 1).wrapping_mul(0x51ED))
            else {
                return 0;
            };
            let p = g.player_state(me);
            if !p.in_game() || p.life < REPEAT_LIFE_FLOOR {
                return 0;
            }
            total += eval::evaluate(&g, me);
        }
        usize::from(total > stop * i64::try_from(REPEAT_SAMPLES).unwrap_or(1))
    }

    /// Pay to stop an opponent's "unless" or "if you do" tax (Rhystic Study,
    /// Mystic Remora, Smothering Tithe) only when what it stops hurts the
    /// player, or it costs at most {1}: a card or Treasure for them isn't
    /// worth tapping out for. One's own "pay or lose" (Pact of Negation's
    /// upkeep) is always paid.
    fn pay_tax(view: &PlayerView<'_>) -> usize {
        let me = view.me();
        let stack = view.stack();
        let Some(top) = stack.last() else {
            return 1;
        };
        let Some(effect) = sense::effect_of(view.definition(top.def), top.ability) else {
            return 1;
        };
        if top.controller == me {
            return 1;
        }
        let mut pay = true;
        effect.walk(&mut |x| {
            let (cost, avoided): (&[ir::CostPart], Option<&Effect>) = match x {
                Effect::Unless { cost, effect, .. } => (cost, Some(effect)),
                Effect::IfDoes {
                    action, otherwise, ..
                } => match &**action {
                    Effect::Pay { cost, .. } => (cost, otherwise.as_deref()),
                    _ => return,
                },
                _ => return,
            };
            let mana: u32 = cost
                .iter()
                .map(|c| match c {
                    ir::CostPart::Mana(m) => mana_amount(m),
                    _ => 0,
                })
                .sum();
            let hurts = avoided.is_some_and(|e| sense::harmful(e) || sense::risks_own_loss(e));
            if !hurts && mana > 1 {
                pay = false;
            }
        });
        usize::from(pay)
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
                    // An opponent's win-line piece first (Q46).
                    (true, false)
                        if view.battlefield().contains(&id)
                            && view.card(id).is_some_and(|d| lines::is_piece(&d.name)) =>
                    {
                        530 + value
                    }
                    (true, false) | (false, true) => 30 + value,
                }
            }
        }
    }

    fn choose_target(view: &PlayerView<'_>, spell: ObjectId, targets: &[Option<Target>]) -> usize {
        // Harmful and neutral effects (looking at a hand, tapping) go to
        // opponents, helpful ones to oneself.
        let bad = sense::aimed(view, spell) != sense::Aim::Help;
        // +1/+1 counters and pumps go on creatures: on a noncreature they do
        // nothing (Heliod's counter goes on Walking Ballista, not on Heliod).
        let pumps = !bad && sense::stack_effect(view, spell).is_some_and(sense::pumps_creatures);
        argmax(targets.iter().map(|t| match t {
            Some(Target::Object(id))
                if pumps && view.object(*id).is_some_and(|o| o.power.is_none()) =>
            {
                1
            }
            _ => Self::target_score(view, *t, bad),
        }))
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
        let in_danger = sense::lethal_incoming(view, attackers);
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
        source: ObjectId,
        purpose: CardPurpose,
        cards: &[Option<ObjectId>],
    ) -> usize {
        let lands = Self::lands_in_play(view);
        match purpose {
            CardPurpose::Search | CardPurpose::Take => {
                let mana = Self::mana_sources(view);
                let states = lines::states(view);
                argmax(cards.iter().map(|c| match c {
                    None => -1,
                    Some(id) => {
                        let line = view
                            .card(*id)
                            .map_or(0, |d| lines::tutor_value(&states, &d.name));
                        Self::tutor_value(view, *id, lands, mana).max(line)
                    }
                }))
            }
            // Imprint: the piece of a line that goes onto this permanent
            // (Dramatic Reversal on Isochron Scepter), else the least valuable.
            CardPurpose::Exile
                if view.card(source).is_some_and(|src| {
                    let states = lines::states(view);
                    cards.iter().flatten().any(|c| {
                        view.card(*c)
                            .is_some_and(|d| lines::imprints_on(&states, &d.name, &src.name))
                    })
                }) =>
            {
                let states = lines::states(view);
                let src = view.card(source).map(|d| d.name.as_str()).unwrap_or("");
                argmax(cards.iter().map(|c| match c {
                    None => i64::MIN,
                    Some(id) => match view.card(*id) {
                        Some(d) if lines::imprints_on(&states, &d.name, src) => 1,
                        _ => -Self::keep_value(view, *id),
                    },
                }))
            }
            CardPurpose::PutOnBottom => argmax(cards.iter().map(|c| match c {
                None => 0,
                Some(id) => {
                    let land = view.card(*id).is_some_and(|d| d.is(CardType::Land));
                    if land && lands >= 5 { 1 } else { -1 }
                }
            })),
            // Brainstorm's two back, or the order of the cards left on top
            // after a scry: the last card placed ends on top (CR 701.22a),
            // so place the least valuable first.
            CardPurpose::Discard
            | CardPurpose::Sacrifice
            | CardPurpose::Exile
            | CardPurpose::PutOnTop => argmax(cards.iter().map(|c| match c {
                None => i64::MIN,
                Some(id) => -Self::keep_value(view, *id),
            })),
            // Ordering and moving: the first card.
            _ => cards.iter().position(Option::is_some).unwrap_or(0),
        }
    }

    /// What a tutor should find: the missing half of a win first (an
    /// empty-library win and what empties the library), a land while short,
    /// then cards castable soon over costlier ones that aren't (Matt
    /// Sperling: tutors are worth what they lead to soon).
    fn tutor_value(view: &PlayerView<'_>, id: ObjectId, lands: usize, mana: u32) -> i64 {
        let Some(def) = view.card(id) else { return 0 };
        if Self::completes_win(view, def) {
            return 5000;
        }
        if def.is(CardType::Land) {
            return if lands < 4 { 1000 } else { 5 };
        }
        let value = Self::keep_value(view, id);
        if def.mana_value() > mana + 1 {
            value / 4
        } else {
            value + 20
        }
    }

    /// Whether `def` is the other half of an empty-library win the player
    /// holds or has in play: an Oracle for a Consultation, or the reverse.
    fn completes_win(view: &PlayerView<'_>, def: &kiln_engine::CardDef) -> bool {
        let me = view.me();
        let wins = def.abilities.iter().any(sense::wins_on_empty_library);
        let empties = def
            .spell()
            .is_some_and(|s| sense::empties_own_library(&s.effect));
        if !wins && !empties {
            return false;
        }
        let mine = view.hand().iter().copied().chain(
            view.battlefield()
                .iter()
                .copied()
                .filter(|id| view.object(*id).is_some_and(|o| o.controller == me)),
        );
        mine.filter_map(|id| view.card(id)).any(|other| {
            (wins
                && other
                    .spell()
                    .is_some_and(|s| sense::empties_own_library(&s.effect)))
                || (empties && other.abilities.iter().any(sense::wins_on_empty_library))
        })
    }

    /// "You may": yes, except while one's own spell empties the library for
    /// an empty-library win (Tainted Pact with Thassa's Oracle held or on
    /// the stack): then don't stop it by taking a card.
    fn may(view: &PlayerView<'_>) -> usize {
        let me = view.me();
        let stack = view.stack();
        let emptying = stack.last().is_some_and(|top| {
            top.controller == me
                && top.ability.is_none()
                && view
                    .definition(top.def)
                    .spell()
                    .is_some_and(|s| sense::empties_own_library(&s.effect))
        });
        let win_held = stack
            .iter()
            .filter(|s| s.controller == me)
            .map(|s| view.definition(s.def))
            .chain(view.hand().iter().filter_map(|id| view.card(*id)))
            .chain(view.battlefield().iter().filter_map(|id| {
                view.object(*id)
                    .is_some_and(|o| o.controller == me)
                    .then(|| view.card(*id))
                    .flatten()
            }))
            .any(|d| d.abilities.iter().any(sense::wins_on_empty_library));
        usize::from(!(emptying && win_held))
    }

    /// Mana the player can make: lands and mana rocks or dorks they control.
    fn mana_sources(view: &PlayerView<'_>) -> u32 {
        let me = view.me();
        let n = view
            .battlefield()
            .iter()
            .filter(|id| {
                view.object(**id).is_some_and(|o| o.controller == me)
                    && view
                        .card(**id)
                        .is_some_and(|d| !d.mana_abilities.is_empty())
            })
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// Name a card (CR 201.4). Demonic Consultation exiles until it finds the
    /// name, so name a card still in the library (a spell before a land);
    /// with a win off an empty library ready (an Oracle on the stack, a Lab
    /// Maniac in play) name one that isn't there, to exile it all.
    fn choose_name(view: &PlayerView<'_>, names: &[Option<DefId>]) -> usize {
        let me = view.me();
        let on_stack = view.stack().iter().any(|s| {
            s.controller == me
                && view.definition(s.def).abilities.iter().any(|a| {
                    matches!(a, ir::Ability::Triggered(_)) && sense::wins_on_empty_library(a)
                })
        });
        let in_play = view.battlefield().iter().any(|&id| {
            view.object(id).is_some_and(|o| o.controller == me)
                && view.card(id).is_some_and(|d| {
                    d.abilities.iter().any(|a| {
                        matches!(a, ir::Ability::Replacement(_) | ir::Ability::Static(_))
                            && sense::wins_on_empty_library(a)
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
            let tapped: Vec<ObjectId> = p.activations.iter().map(|(src, _, _)| *src).collect();
            1000 * from_pool
                - 100 * leftover
                - 10 * flex
                - 30 * i64::try_from(creatures).unwrap_or(0)
                + 40 * Self::colors_left(view, &tapped)
        }))
    }

    /// How many colors the player's untapped mana sources other than
    /// `tapped` can still make: a payment that leaves more keeps more
    /// spells castable (Consultation's {B} after Demonic Tutor's {1}{B}).
    fn colors_left(view: &PlayerView<'_>, tapped: &[ObjectId]) -> i64 {
        let me = view.me();
        let mut kinds = [false; 5];
        for id in view.battlefield() {
            if tapped.contains(id)
                || !view
                    .object(*id)
                    .is_some_and(|o| o.controller == me && !o.tapped)
            {
                continue;
            }
            let Some(def) = view.card(*id) else { continue };
            for m in &def.mana_abilities {
                for bag in &m.bags {
                    for (k, n) in bag.iter().take(5).enumerate() {
                        kinds[k] |= *n > 0;
                    }
                }
            }
        }
        i64::try_from(kinds.iter().filter(|k| **k).count()).unwrap_or(0)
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

    /// Keep a hand with mana to develop: one to five lands, two to five
    /// mana sources counting cheap rocks and dorks (Sol Ring, Moxen,
    /// Birds), and something to spend them on. Mulligans are cheap in
    /// multiplayer (the first is free, CR 103.5c) and a hand has to beat
    /// three others (Matt Sperling, "Can I Keep This?"); after two, keep
    /// anything with a land or a source.
    fn mulligan(view: &PlayerView<'_>, taken: u32) -> usize {
        let lands = Self::lands_in_hand(view);
        let (mut rocks, mut spells) = (0usize, 0usize);
        for id in view.hand() {
            let Some(d) = view.card(*id) else { continue };
            if d.is(CardType::Land) {
                continue;
            }
            if d.mana_value() <= 2 && !d.mana_abilities.is_empty() {
                rocks += 1;
            } else {
                spells += 1;
            }
        }
        let sources = lands + rocks;
        let keep = if taken >= 2 {
            sources >= 1 || view.hand().len() <= 4
        } else {
            (1..=5).contains(&lands) && (2..=5).contains(&sources) && spells >= 1
        };
        usize::from(!keep)
    }
}

/// An engine's untap is still a repeat ([`Repeats`]); its tap is mana.
fn engine_allowed(repeats: &Repeats, view: &PlayerView<'_>, a: &Action) -> bool {
    match *a {
        Action::Activate { source, ability } => repeats.allows(view, source, ability),
        _ => true,
    }
}

/// How much mana a cost string asks for: "{4}" is four, "{2}{U}" three.
fn mana_amount(cost: &str) -> u32 {
    cost.split('{')
        .filter_map(|x| x.split_once('}').map(|(sym, _)| sym))
        .map(|sym| sym.parse::<u32>().unwrap_or(1))
        .sum()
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
        self.repeats.clear();
        self.verdicts.clear();
        self.no_unlock.clear();
        self.wins.clear();
        self.engines.clear();
    }

    fn decide(&mut self, view: &PlayerView<'_>, d: &PendingDecision) -> u32 {
        let i = match &d.kind {
            // Cavern of Souls: the type most of the player's own creatures share.
            DecisionKind::ChooseCreatureType { types, .. } => creature_type(view, types),
            // "[A] or [B]": a mana option over life, else the first.
            DecisionKind::ChooseAdditionalCost { spell, options } => {
                let parts = view
                    .card(*spell)
                    .and_then(|d| d.spell())
                    .map(|s| s.additional_cost_options.clone())
                    .unwrap_or_default();
                options
                    .iter()
                    .position(|j| {
                        parts.get(usize::from(*j)).is_some_and(|v| {
                            !v.iter().any(|c| matches!(c, ir::CostPart::PayLife(_)))
                        })
                    })
                    .unwrap_or(0)
            }
            DecisionKind::Mulligan { mulligans_taken } => Self::mulligan(view, *mulligans_taken),
            DecisionKind::BottomCard { cards, .. } | DecisionKind::Discard { cards, .. } => {
                argmax(cards.iter().map(|c| -Self::keep_value(view, *c)))
            }
            DecisionKind::Priority { actions } => {
                let turn = view.turn().number;
                if turn != self.turn {
                    self.turn = turn;
                    self.verdicts.clear();
                    self.no_unlock.clear();
                    self.wins.clear();
                    self.engines.clear();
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
                        let repeats = &self.repeats;
                        let found = sense::mana_unlock(
                            view,
                            d,
                            actions,
                            &|s, a| !repeats.allows(view, s, a),
                            &|v, id| Self::cast_score(v, id),
                        );
                        match found {
                            Some(m) if m.1 > now => {
                                i = m.0;
                                if let Some(Action::ActivateMana { source, ability }) = actions.get(i) {
                                    self.repeats.record(view, *source, *ability);
                                }
                            }
                            _ => self.no_unlock.push(key),
                        }
                    }
                }
                if let Some(Action::Activate { source, ability }) = actions.get(i) {
                    self.repeats.record(view, *source, *ability);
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
            DecisionKind::ChooseCard {
                source,
                purpose,
                cards,
            } => {
                Self::choose_card(view, *source, *purpose, cards)
            }
            DecisionKind::ChooseName { names, .. } => Self::choose_name(view, names),
            // "You may", "if you do", and paying to stop an "unless" effect.
            DecisionKind::Optional { kind, .. } => match kind {
                OptionalKind::May => Self::may(view),
                // Buyback keeps the spell: pay when the mana allows.
                OptionalKind::Kicker
                | OptionalKind::Bargain
                | OptionalKind::Buyback
                | OptionalKind::Squad
                | OptionalKind::Multikicker
                | OptionalKind::Replicate => 1,
                // A gift helps an opponent: promise only when the spell needs it.
                OptionalKind::Gift => 0,
                OptionalKind::IfDoes | OptionalKind::PayUnless => Self::pay_tax(view),
                OptionalKind::Repeat => self.repeat(view, d),
                // Pestermite: untap one's own, tap an opponent's.
                OptionalKind::TapOrUntap => Self::tap_or_untap(view),
                // Zilortha: damage to the player rather than the blockers.
                OptionalKind::AssignAsUnblocked => 1,
                // An exert trigger is worth more than one missed untap.
                OptionalKind::Exert => 1,
                // Keep it tapped while an effect lasts only that long.
                OptionalKind::KeepTapped => usize::from(view.holds_while_tapped(d)),
                // More counters for opponents (poison), not oneself.
                OptionalKind::Proliferate(p) => usize::from(*p != view.me()),
                // A free attacking copy, exiled at end of combat anyway.
                OptionalKind::Myriad(_) => 1,
                // A revealed nonland card stays as the next draw.
                OptionalKind::ExploreToGraveyard(_) => 0,
            },
            // Keep the commander available (CR 903.9).
            DecisionKind::CommanderZone { .. } => 1,
            DecisionKind::ChooseNumber { .. } => self.choose_number(view, d),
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
                must,
                ..
            } => {
                let bad = sense::aimed(view, *spell) != sense::Aim::Help;
                // A mandatory change (CR 115.7a) has no "keep" option.
                let keep = (!*must).then_some(Some(*current));
                // A copy of a spell copier aimed at another copier copies it
                // again and again with nothing changing (Twincast copying
                // Twincast; Q37): never.
                let copier = |id: ObjectId| {
                    view.card(id).and_then(|d| d.spell()).is_some_and(|s| {
                        let mut found = false;
                        s.effect.walk(&mut |e| {
                            found |= matches!(e, Effect::CopySpell { .. });
                        });
                        found
                    })
                };
                let loops = |t: Option<Target>| {
                    copier(*spell) && matches!(t, Some(Target::Object(id)) if copier(id))
                };
                argmax(
                    keep.into_iter()
                        .chain(options.iter().map(|t| Some(*t)))
                        .map(|t| Self::target_score(view, t, bad) - if loops(t) { 1000 } else { 0 }),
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
            | DecisionKind::ChooseFace { .. }
            | DecisionKind::ChooseAttacked { .. }
            | DecisionKind::Vote { .. }
            | DecisionKind::ChooseCost { .. }
            | DecisionKind::ChooseSymbolPay { .. }
            | DecisionKind::OrderTriggers { .. }
            | DecisionKind::ChooseReplacement { .. }
            | DecisionKind::RemoveCounterAmong { .. }
            // Accept shortcuts others propose.
            | DecisionKind::RespondShortcut { .. } => 0,
            // Take the longest shortcut on offer.
            DecisionKind::ProposeShortcut { counts } => counts.len(),
        };
        u32::try_from(i.min(d.option_count().saturating_sub(1))).unwrap_or(0)
    }
}

/// The creature type on the most creature cards the player can see of
/// their own (hand, battlefield, graveyard); the first on a tie.
fn creature_type(view: &PlayerView<'_>, types: &[String]) -> usize {
    let me = view.me();
    // A basic land type (Multiversal Passage): the color the hand's mana
    // costs ask for most.
    if types
        .iter()
        .all(|t| kiln_engine::ir::BASIC_LAND_TYPES.contains(&t.as_str()))
    {
        let letter = |t: &str| match t {
            "Plains" => "W",
            "Island" => "U",
            "Swamp" => "B",
            "Mountain" => "R",
            _ => "G",
        };
        return argmax(types.iter().map(|t| {
            let want = letter(t);
            let n = view
                .hand()
                .iter()
                .filter_map(|id| view.card(*id))
                .filter_map(|d| d.mana_cost.as_ref())
                .flat_map(|m| m.symbols().iter())
                .filter(|s| {
                    matches!(s, kiln_types::ManaSymbol::Colored(c) if c.letter().to_string() == want)
                })
                .count();
            i64::try_from(n).unwrap_or(0)
        }));
    }
    let mine: Vec<&kiln_engine::card::CardDef> = view
        .hand()
        .iter()
        .chain(view.graveyard(me))
        .copied()
        .chain(
            view.battlefield()
                .iter()
                .copied()
                .filter(|id| view.object(*id).is_some_and(|o| o.controller == me)),
        )
        .filter_map(|id| view.card(id))
        .filter(|d| d.is(kiln_types::CardType::Creature))
        .collect();
    argmax(types.iter().map(|t| {
        i64::try_from(
            mine.iter()
                .filter(|d| d.type_line.subtypes.iter().any(|s| s.0 == *t))
                .count(),
        )
        .unwrap_or(0)
    }))
}
