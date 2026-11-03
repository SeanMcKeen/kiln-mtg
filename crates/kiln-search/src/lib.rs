//! `kiln-search`: the search player (`docs/14 Players & Policies/D - Search AI.md`,
//! M9 plan S1–S8).
//!
//! Single-observer information-set MCTS over the searching player's own
//! decisions. Each iteration samples a game consistent with the player's view
//! ([`PlayerView::determinize`]), walks the tree of its decision sequences
//! (children keyed by option label, so they mean the same thing in every
//! sample), with the guide policy's pick as the prior; every other decision
//! is played by greedy (for every seat), and the end of a truncated playout
//! is scored with [`evaluate_after`].
//!
//! All arithmetic is integer (values in thousandths, `isqrt`), so a search
//! with an iteration budget picks the same option on every platform
//! (ADR-0005).

use std::sync::Arc;
use std::time::Instant;

use kiln_engine::decision::CardPurpose;
use kiln_engine::rng::splitmix64;
use kiln_engine::{Action, DecisionKind, Game, GameResult, PendingDecision, PlayerView};
use kiln_policy::repeat::Repeats;
use kiln_policy::{GreedyPolicy, Policy, is_key_decision};
use kiln_types::{ObjectId, PlayerId};

/// The value of a win, in thousandths.
pub use kiln_policy::eval::WIN;

/// How hard to search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchConfig {
    /// Iterations (determinized playouts) per searched decision.
    pub iterations: u32,
    /// Playouts stop after this many real choices (decisions with more than
    /// one option), then [`evaluate`] scores the position.
    pub rollout_depth: u32,
    /// A wall-clock cap per decision in milliseconds. Results then depend on
    /// the machine (ADR-0005); reports warn.
    pub max_ms: Option<u64>,
    /// The PUCT exploration constant, in thousandths.
    pub exploration: i64,
    /// Skip follies ([`kiln_policy::sense`]): candidates exclude them and
    /// the guide's picks are vetoed. False: M9's behavior.
    pub sense: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            iterations: 32,
            rollout_depth: 100,
            max_ms: None,
            exploration: 700,
            sense: true,
        }
    }
}

/// Makes a fresh pilot for the searching seat (its guide policy).
pub type PolicyFactory = Arc<dyn Fn() -> Box<dyn Policy> + Send + Sync>;

/// The search player.
pub struct SearchPolicy {
    config: SearchConfig,
    /// Answers the decisions search skips, in the real game.
    guide: Box<dyn Policy>,
    /// Makes the pilot that plays the searching seat inside simulations and
    /// gives the priors (a separate instance, so simulated calls never reach
    /// the guide's counters).
    make_pilot: PolicyFactory,
    pilot: Option<Box<dyn Policy>>,
    name: String,
    seat: PlayerId,
    seed: u64,
    decisions: u64,
    searched: u64,
    iterations: u64,
    /// The real game's turn, the abilities search activated in it (and
    /// where it stood each time, [`Repeats`]), and how many decisions it
    /// searched in it.
    turn: u32,
    repeats: Repeats,
    searched_this_turn: u32,
    last: Vec<RootOption>,
}

/// One option of the last searched decision: how often search tried it and
/// its mean value in thousandths of a win.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootOption {
    pub option: String,
    pub visits: u32,
    pub value: i64,
}

/// Searches per turn before the guide takes over: a combo turn can offer
/// hundreds of decisions, and search's cost should stay bounded.
const SEARCHES_PER_TURN: u32 = 40;

/// How many options a non-priority decision considers at once.
const WIDE: usize = 8;

/// Halfway through the budget, search stops if every option it tried is
/// within this much of the others (thousandths of a win)…
const INDIFFERENT: i64 = 15;
/// …or the best is ahead of the rest by this much.
const CLEAR: i64 = 200;
/// Whether `a`'s mean value beats `b`'s by no more than one standard error
/// of the difference (integer arithmetic: squared, in millionths), or by no
/// more than [`INDIFFERENT`]: playouts that barely vary have a standard
/// error near zero, and a few thousandths then decided against the guide
/// (Force of Will on a Brainstorm, 0.413 against 0.407, M13 13.3).
fn within_noise(a: &Child, b: &Child) -> bool {
    let (na, nb) = (i64::from(a.visits.max(1)), i64::from(b.visits.max(1)));
    let (ma, mb) = (a.value / na, b.value / nb);
    let diff = ma - mb;
    if diff <= INDIFFERENT {
        return true;
    }
    // Variance of each mean: (E[v²] − mean²) / n.
    let var = |c: &Child, n: i64, m: i64| ((c.squares / n) - m * m).max(0) / n;
    diff * diff <= var(a, na, ma) + var(b, nb, mb)
}

impl std::fmt::Debug for SearchPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchPolicy")
            .field("config", &self.config)
            .field("guide", &self.name)
            .finish_non_exhaustive()
    }
}

impl SearchPolicy {
    /// Search guided by greedy: greedy with rules-text sense gives the
    /// priors and plays the playouts; greedy piloting the seat (with dry
    /// runs) answers the decisions search skips in the real game.
    pub fn greedy(config: SearchConfig) -> Self {
        Self::guided(
            config,
            "greedy".into(),
            Arc::new(|| Box::new(GreedyPolicy::default()) as Box<dyn Policy>),
        )
        .with_guide(Box::new(GreedyPolicy::piloting()))
    }

    /// Replaces the policy that answers the decisions search skips in the
    /// real game (e.g. the same guide with dry runs: it decides once per
    /// real decision, not once per playout decision).
    #[must_use]
    pub fn with_guide(mut self, guide: Box<dyn Policy>) -> Self {
        self.guide = guide;
        self
    }

    /// Search guided by the policies `make` builds (a playbook with a
    /// fallback): one answers what search skips, others pilot simulations.
    pub fn guided(config: SearchConfig, guide_name: String, make: PolicyFactory) -> Self {
        Self {
            config,
            guide: make(),
            make_pilot: make,
            pilot: None,
            name: guide_name,
            seat: PlayerId(0),
            seed: 0,
            decisions: 0,
            searched: 0,
            iterations: 0,
            turn: 0,
            repeats: Repeats::default(),
            searched_this_turn: 0,
            last: Vec::new(),
        }
    }

    pub fn config(&self) -> &SearchConfig {
        &self.config
    }

    /// The options of the last searched decision, as search saw them.
    pub fn last_search(&self) -> &[RootOption] {
        &self.last
    }
}

impl Policy for SearchPolicy {
    fn name(&self) -> String {
        format!(
            "search({} iterations, depth {}, guide {})",
            self.config.iterations, self.config.rollout_depth, self.name
        )
    }

    fn begin_game(&mut self, seat: PlayerId, seed: u64) {
        self.seat = seat;
        self.seed = seed;
        self.decisions = 0;
        self.searched = 0;
        self.iterations = 0;
        self.turn = 0;
        self.repeats.clear();
        self.searched_this_turn = 0;
        self.guide.begin_game(seat, seed);
        let mut pilot = (self.make_pilot)();
        pilot.begin_game(seat, splitmix64(seed ^ 0x5EA2C));
        self.pilot = Some(pilot);
    }

    fn decide(&mut self, view: &PlayerView<'_>, d: &PendingDecision) -> u32 {
        self.decisions += 1;
        self.last.clear();
        let turn = view.turn().number;
        if turn != self.turn {
            self.turn = turn;
            self.searched_this_turn = 0;
        }
        if !is_key_decision(d) || self.searched_this_turn >= SEARCHES_PER_TURN {
            let pick = self.guide.decide(view, d);
            return if self.config.sense {
                veto_folly(view, d, pick)
            } else {
                pick
            };
        }
        let seed = splitmix64(self.seed ^ self.decisions.wrapping_mul(0x9E37_79B9));
        let pilot = self.pilot.get_or_insert_with(|| (self.make_pilot)());
        let mut search = Search {
            config: &self.config,
            me: view.me(),
            pilot: pilot.as_mut(),
            nodes: vec![Node::default()],
            root_repeats: &self.repeats,
        };
        let result = search.run(view, d, seed);
        self.last = search.nodes[0]
            .children
            .iter()
            .map(|c| RootOption {
                option: c.key.clone(),
                visits: c.visits,
                value: c.value / i64::from(c.visits.max(1)),
            })
            .collect();
        let Some((choice, iterations)) = result else {
            self.last.clear();
            let pick = self.guide.decide(view, d);
            return if self.config.sense {
                veto_folly(view, d, pick)
            } else {
                pick
            };
        };
        self.searched += 1;
        self.searched_this_turn += 1;
        self.iterations += u64::from(iterations);
        if let Some((source, ability)) = activation(d, choice) {
            self.repeats.record(view, source, ability);
        }
        choice
    }

    fn stats(&self) -> std::collections::BTreeMap<String, u64> {
        let mut m = self.guide.stats();
        m.insert("search:decisions".into(), self.searched);
        m.insert("search:iterations".into(), self.iterations);
        m.insert(
            "search:delegated".into(),
            self.decisions.saturating_sub(self.searched),
        );
        m
    }

    fn take_errors(&mut self) -> Vec<String> {
        self.guide.take_errors()
    }

    /// The options the last search weighed, best first: "search: Cast
    /// Lightning Bolt 0.62 (12 playouts); Pass 0.48 (6)". None when the
    /// guide answered.
    fn rationale(&self) -> Option<String> {
        if self.last.is_empty() {
            return self.guide.rationale();
        }
        let mut opts: Vec<&RootOption> = self.last.iter().filter(|o| o.visits > 0).collect();
        opts.sort_by_key(|o| (std::cmp::Reverse(o.value), std::cmp::Reverse(o.visits)));
        let parts: Vec<String> = opts
            .iter()
            .take(4)
            .map(|o| {
                format!(
                    "{} {}.{:03} ({})",
                    o.option,
                    o.value / 1000,
                    o.value % 1000,
                    o.visits
                )
            })
            .collect();
        Some(format!("search: {}", parts.join("; ")))
    }
}

/// The ability option `i` activates, if it activates one.
fn activation(d: &PendingDecision, i: u32) -> Option<(ObjectId, u8)> {
    match &d.kind {
        DecisionKind::Priority { actions } => match actions.get(i as usize) {
            Some(Action::Activate { source, ability }) => Some((*source, *ability)),
            _ => None,
        },
        _ => None,
    }
}

/// The options search considers, as (key, option index), in prior order: the
/// pilot's pick, then passing, then the rest. Bare mana abilities at priority
/// are left out (payment activates them), and so are repeats of an ability
/// that made no progress since its last activation this turn ([`Repeats`]),
/// so loops that change nothing (a monolith untapping itself) end.
/// Keys are labels, numbered when two options share one.
/// The guide's pick in the real game, unless a dry run shows the action it
/// picked would do nothing or is otherwise a folly ([`kiln_policy::sense`]):
/// then pass. The guide only has the cheap checks (it also plays the
/// playouts), so this is where the expensive one happens.
fn veto_folly(view: &PlayerView<'_>, d: &PendingDecision, pick: u32) -> u32 {
    let DecisionKind::Priority { actions } = &d.kind else {
        return pick;
    };
    let i = pick as usize;
    let Some(a) = actions.get(i) else {
        return pick;
    };
    if matches!(
        a,
        Action::Pass | Action::PlayLand(_) | Action::ActivateMana { .. }
    ) || kiln_policy::sense::policy_action_folly(
        view,
        d,
        i,
        a,
        kiln_policy::sense::Depth::DryRun,
    )
    .is_none()
    {
        return pick;
    }
    actions
        .iter()
        .position(|a| matches!(a, Action::Pass))
        .and_then(|p| u32::try_from(p).ok())
        .unwrap_or(pick)
}

/// The options search considers: all but extra mana abilities, abilities
/// already used this turn, and follies ([`kiln_policy::sense`]: self-harm,
/// no effect, out-of-window protection…).
fn candidates(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    pick: u32,
    repeats: &Repeats,
    depth: kiln_policy::sense::Depth,
) -> Vec<(String, u32)> {
    let n = d.option_count();
    let sensible = kiln_policy::sense::sensible(view, d, depth);
    let mut seen: Vec<String> = Vec::with_capacity(n);
    let mut keyed: Vec<(String, u32)> = Vec::with_capacity(n);
    for i in 0..n {
        let label = view
            .option_label(i)
            .unwrap_or_else(|| format!("option {i}"));
        let dup = seen.iter().filter(|l| **l == label).count();
        seen.push(label.clone());
        let key = if dup == 0 {
            label
        } else {
            format!("{label} #{}", dup + 1)
        };
        let i = u32::try_from(i).unwrap_or(u32::MAX);
        let mana = matches!(
            &d.kind,
            DecisionKind::Priority { actions }
                if matches!(actions.get(i as usize), Some(Action::ActivateMana { .. }))
        );
        // Two copies of a card a tutor could find are the same choice:
        // keep one, so the few options search weighs are different cards.
        let same_card = dup > 0
            && matches!(
                &d.kind,
                DecisionKind::ChooseCard { purpose, .. }
                    if matches!(purpose, CardPurpose::Search | CardPurpose::Take)
            );
        if (mana && i != pick)
            || (same_card && i != pick)
            || activation(d, i).is_some_and(|(s, a)| !repeats.allows(view, s, a))
            || !sensible.get(i as usize).copied().unwrap_or(true)
        {
            continue;
        }
        keyed.push((key, i));
    }
    let rank = |i: u32| -> u8 {
        if i == pick {
            0
        } else if i == 0 && matches!(d.kind, DecisionKind::Priority { .. }) {
            1
        } else {
            2
        }
    };
    keyed.sort_by_key(|(_, i)| (rank(*i), *i));
    keyed
}

#[derive(Debug, Default)]
struct Node {
    visits: u32,
    children: Vec<Child>,
}

#[derive(Debug)]
struct Child {
    key: String,
    /// Position in prior order when first seen (0 = the pilot's pick).
    rank: u32,
    visits: u32,
    /// Iterations in which this option was offered and considered.
    avail: u32,
    value: i64,
    /// Sum of squared values (for the noise test in [`Search::run`]).
    squares: i64,
    node: Option<usize>,
}

struct Search<'a> {
    config: &'a SearchConfig,
    me: PlayerId,
    pilot: &'a mut dyn Policy,
    nodes: Vec<Node>,
    /// Abilities activated this turn in the real game.
    root_repeats: &'a Repeats,
}

impl Search<'_> {
    /// Searches the root decision; returns the chosen option and the
    /// iterations run, or `None` when fewer than two options remain.
    fn run(&mut self, view: &PlayerView<'_>, d: &PendingDecision, seed: u64) -> Option<(u32, u32)> {
        let pick = self.pilot.decide(view, d);
        let depth = if self.config.sense {
            kiln_policy::sense::Depth::DryRun
        } else {
            kiln_policy::sense::Depth::Off
        };
        let root = candidates(view, d, pick, self.root_repeats, depth);
        if root.len() < 2 {
            return None;
        }
        let started = Instant::now();
        let mut done = 0;
        for it in 0..self.config.iterations {
            if self
                .config
                .max_ms
                .is_some_and(|ms| started.elapsed().as_millis() >= u128::from(ms))
            {
                break;
            }
            if it == self.config.iterations / 2 && self.settled() {
                break;
            }
            let iseed = splitmix64(seed ^ u64::from(it).wrapping_mul(0xA24B_AED4_963E_E407));
            let mut game = view.determinize(iseed);
            self.iterate(&mut game, iseed);
            done += 1;
        }
        // The best mean value among options tried enough (at least twice and
        // a quarter as often as the most tried): with small budgets, visit
        // counts follow the prior more than the values do.
        let children = &self.nodes[0].children;
        let most = children.iter().map(|c| c.visits).max().unwrap_or(0);
        let enough = (most / 4).max(2).min(most);
        let mean = |c: &Child| c.value / i64::from(c.visits.max(1));
        let mut best = children
            .iter()
            .filter(|c| c.visits >= enough)
            .max_by_key(|c| (mean(c), c.visits, std::cmp::Reverse(c.rank)))?;
        // The guide's pick stands unless another option beats it by more
        // than the playouts' noise (one standard error of the difference):
        // noise shouldn't overrule a sound prior (Mystic Remora's tax), but a
        // consistent edge should (attacking for lethal now, not next turn).
        if let Some(prior) = children
            .iter()
            .find(|c| c.rank == 0 && c.visits >= enough.min(2))
            && within_noise(best, prior)
        {
            best = prior;
        }
        let index = root.iter().find(|(k, _)| *k == best.key).map(|(_, i)| *i)?;
        Some((index, done))
    }

    /// Halfway through the budget: whether more iterations are unlikely to
    /// change the choice, because the options tried at least twice are all
    /// within [`INDIFFERENT`] of each other, or the best leads by [`CLEAR`].
    fn settled(&self) -> bool {
        let mut means: Vec<i64> = self.nodes[0]
            .children
            .iter()
            .filter(|c| c.visits >= 2)
            .map(|c| c.value / i64::from(c.visits))
            .collect();
        if means.len() < 2 || means.len() < self.nodes[0].children.len() {
            return false;
        }
        means.sort_unstable_by(|a, b| b.cmp(a));
        means[0] - means[means.len() - 1] < INDIFFERENT || means[0] - means[1] >= CLEAR
    }

    /// One iteration: descend the tree, expand one node, play out, back up.
    fn iterate(&mut self, game: &mut Game, seed: u64) {
        let me = self.me;
        let n = game.player_count();
        let mut others: Vec<GreedyPolicy> = (0..n).map(|_| GreedyPolicy::default()).collect();
        for (p, o) in others.iter_mut().enumerate() {
            o.begin_game(seat(p), splitmix64(seed ^ p as u64));
        }
        self.pilot.begin_game(me, splitmix64(seed ^ 0x9170));
        let mut node = Some(0usize);
        let mut path: Vec<(usize, usize)> = Vec::new();
        let mut repeats = self.root_repeats.clone();
        let start_turn = game.turn().number;
        let mut choices = 0u32;
        let mut steps = 0u32;
        let cap = self.config.rollout_depth.saturating_mul(20).max(1000);
        while let Some(d) = game.pending().cloned() {
            if !game.player_state(me).in_game()
                || choices >= self.config.rollout_depth
                || steps >= cap
            {
                break;
            }
            steps += 1;
            let count = d.option_count();
            let decider = game.decider_for(d.player);
            let option = if count == 1 {
                0
            } else {
                choices += 1;
                let view = game.view(decider);
                match node {
                    Some(at) if decider == me && is_key_decision(&d) => {
                        let pick = self.pilot.decide(&view, &d);
                        let depth = if self.config.sense {
                            kiln_policy::sense::Depth::Text
                        } else {
                            kiln_policy::sense::Depth::Off
                        };
                        let options = candidates(&view, &d, pick, &repeats, depth);
                        let all = !matches!(d.kind, DecisionKind::Priority { .. });
                        match self.select(at, &options, all) {
                            Some((child, option)) => {
                                path.push((at, child));
                                if let Some((source, ability)) = activation(&d, option) {
                                    repeats.record(&view, source, ability);
                                }
                                node = match self.nodes[at].children[child].node {
                                    Some(next) => Some(next),
                                    None => {
                                        // Expand one node per iteration, then play out.
                                        self.nodes.push(Node::default());
                                        let next = self.nodes.len() - 1;
                                        self.nodes[at].children[child].node = Some(next);
                                        None
                                    }
                                };
                                option
                            }
                            None => pick,
                        }
                    }
                    // Playouts are greedy for every seat, the searcher's too: a
                    // playbook call per playout decision made guided search
                    // five times slower. The guide still gives the priors.
                    _ => others[decider.0 as usize].decide(&view, &d),
                }
            };
            let option = option.min(u32::try_from(count - 1).unwrap_or(0));
            if game.apply_option(option).is_err() {
                break;
            }
        }
        let value = evaluate_after(game, me, game.turn().number.saturating_sub(start_turn));
        for (at, child) in path {
            self.nodes[at].visits += 1;
            let c = &mut self.nodes[at].children[child];
            c.visits += 1;
            c.value += value;
            c.squares += value * value;
        }
    }

    /// PUCT over the options available in this sample, widened progressively:
    /// a node with `v` visits considers its first `1 + isqrt(v)` options
    /// (at least two) in prior order. Returns (child, option index).
    fn select(&mut self, at: usize, options: &[(String, u32)], all: bool) -> Option<(usize, u32)> {
        if options.is_empty() {
            return None;
        }
        let visits = self.nodes[at].visits;
        // Targets, attacks, blocks and modes are few: consider them all (up
        // to eight). Priority can offer dozens of actions: widen with visits.
        let width = if all {
            WIDE
        } else {
            (1 + visits.isqrt()).max(3) as usize
        };
        let considered = &options[..options.len().min(width)];
        let node = &mut self.nodes[at];
        let mut avail: Vec<(usize, u32)> = Vec::with_capacity(considered.len());
        for (rank, (key, option)) in considered.iter().enumerate() {
            let child = match node.children.iter().position(|c| c.key == *key) {
                Some(c) => c,
                None => {
                    node.children.push(Child {
                        key: key.clone(),
                        rank: u32::try_from(rank).unwrap_or(u32::MAX),
                        visits: 0,
                        avail: 0,
                        value: 0,
                        squares: 0,
                        node: None,
                    });
                    node.children.len() - 1
                }
            };
            node.children[child].avail += 1;
            avail.push((child, *option));
        }
        // Unvisited options first, in prior order.
        if let Some(&(child, option)) = avail.iter().find(|(c, _)| node.children[*c].visits == 0) {
            return Some((child, option));
        }
        // The pilot's pick carries 40% of the prior; the rest share 60%. Values
        // differ by tens of thousandths, so exploration stays modest.
        let k = i64::try_from(avail.len()).unwrap_or(1).max(2);
        let c = self.config.exploration;
        avail
            .iter()
            .max_by_key(|(child, option)| {
                let ch = &node.children[*child];
                let prior = if ch.rank == 0 { 400 } else { 600 / (k - 1) };
                let q = ch.value / i64::from(ch.visits.max(1));
                let sqrt_avail =
                    i64::try_from((u64::from(ch.avail) * 1_000_000).isqrt()).unwrap_or(0);
                let u = c * prior / 1000 * sqrt_avail / 1000 / (1 + i64::from(ch.visits));
                (q + u, std::cmp::Reverse(*option))
            })
            .copied()
    }
}

fn seat(p: usize) -> PlayerId {
    PlayerId(u8::try_from(p).unwrap_or(u8::MAX))
}

/// A win is worth 25 less for each turn it takes, down to [`SLOW_WIN`]:
/// sooner is better, since opponents get turns to stop it.
const WIN_DISCOUNT: i64 = 25;
/// The least a win is worth; any unfinished position scores below it.
pub const SLOW_WIN: i64 = 850;
/// A loss is worth 5 for each turn survived, up to 40 (below every
/// unfinished position): a later loss leaves opponents time to stumble.
const LOSS_DELAY: i64 = 5;
const LATE_LOSS: i64 = 40;

/// The value of a position for `me` reached `elapsed` turns after the
/// search began, in thousandths of a win (M9 plan S5). Finished: a win is
/// 1000 less 25 per turn taken (at least [`SLOW_WIN`]), a loss 5 per turn
/// survived (at most 40), a draw an equal share. Otherwise `me`'s share of the living players' scores, where a
/// score adds life (up to twice the starting 40), cards in hand, lands, other
/// permanents and creature power, less poison; scaled into 50–800 so that
/// every win beats every unfinished position.
pub fn evaluate_after(game: &Game, me: PlayerId, elapsed: u32) -> i64 {
    let late_loss = (LOSS_DELAY * i64::from(elapsed)).min(LATE_LOSS);
    if let Some(GameResult::Win { player, .. }) = game.result() {
        return if *player == me {
            (WIN - WIN_DISCOUNT * i64::from(elapsed)).max(SLOW_WIN)
        } else {
            late_loss
        };
    }
    if !game.player_state(me).in_game() {
        return late_loss;
    }
    evaluate(game, me)
}

/// [`evaluate_after`] with no time taken: a win is 1000 (shared with greedy,
/// [`kiln_policy::eval`]).
pub use kiln_policy::eval::evaluate;
