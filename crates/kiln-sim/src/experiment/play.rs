//! Playing an experiment's games (M7 plan S4–S7, S13): configurations,
//! seating, policies, limits, and one [`GameRecord`] per game.

use kiln_engine::replay::ReplayMetadata;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use kiln_data::{CardDb, NameMatch};
use kiln_engine::rng::{GameRng, game_seed, splitmix64};
use kiln_engine::{
    CardPool, DefId, Event, Game, GameResult, GameRules, GameSetup, LossReason, PlayerStatus,
    Recorder, Replay,
};
use kiln_playbook::{Playbook, PlaybookPolicy};
use kiln_policy::{Compose, GreedyPolicy, PassivePolicy, Policy, RandomPolicy};
use kiln_protocol::record::{BASE_CONFIG, Elimination, GameRecord, Outcome, Timing};
use kiln_protocol::spec::{Mode, PolicySpec, Seating, Spec};
use kiln_protocol::workspace::{
    Retention, U64,
    artifacts::{ExecutionFailure, FailureKind},
};
use kiln_protocol::{ResolvedSpec, parse};
use kiln_search::{PolicyFactory, SearchConfig, SearchPolicy};
use kiln_types::{OracleId, PlayerId};

use super::capture::{CaptureSink, CaptureTrace, DecisionLog, EventCursor};
use super::{ExperimentError, ResolvedDeck, facts};
use crate::library::Library;
use crate::live::CardText;
use crate::llm::{LlmConfig, LlmPolicy, SharedOracle};
use crate::runner::policy_seed;

/// The deck id of a goldfish opponent.
pub const OPPONENT: &str = "opponent";

/// A finished game, with its replay and raw events when asked for.
#[derive(Debug, Clone)]
pub struct Played {
    pub record: GameRecord,
    pub replay: Option<Replay>,
    pub events: Option<Vec<Event>>,
    /// Managed-run evidence captured during this execution, never a rerun.
    pub capture: Option<CaptureTrace>,
}

/// Original evidence delivered to a CaptureSink. The wrapped Played has no
/// buffered choices, events or Replay; the bounded envelope/digest binds the
/// writer's saved rows to this execution. Artifact writers validate both.
#[derive(Debug)]
pub struct StreamedPlayed {
    played: Played,
    replay: Option<ReplayMetadata>,
    decision_digest: String,
}
impl StreamedPlayed {
    pub fn played(&self) -> &Played {
        &self.played
    }
    pub fn replay(&self) -> Option<&ReplayMetadata> {
        self.replay.as_ref()
    }
    pub fn decision_digest(&self) -> &str {
        &self.decision_digest
    }
}

struct PlayOutcome {
    played: Played,
    game: Option<Game>,
    replay: Option<ReplayMetadata>,
    decision_digest: String,
}

#[derive(Default)]
struct PlayOptions<'a> {
    replay: bool,
    log_events: bool,
    capture: Option<Retention>,
    sink: Option<&'a mut dyn CaptureSink>,
    policies: Option<Vec<Box<dyn Policy>>>,
}

/// One deck as card ids in the experiment's pool.
#[derive(Debug, Clone)]
struct PlayDeck {
    id: String,
    cards: Vec<DefId>,
    commanders: Vec<DefId>,
    policy: PolicySpec,
}

/// A line-up: the decks that play together (the base pod, or an A/B variant
/// swapped in for its base).
#[derive(Debug, Clone)]
pub struct Config {
    pub name: String,
    /// Indices into the experiment's decks, one per seat before seating.
    slots: Vec<usize>,
}

/// A resolved experiment, ready to play.
#[derive(Debug)]
pub struct Experiment {
    pub resolved: ResolvedSpec,
    /// The directory the spec's deck paths are relative to.
    pub spec_dir: Option<std::path::PathBuf>,
    pub decks: Vec<ResolvedDeck>,
    pub warnings: Vec<String>,
    pub card_db: String,
    pool: Arc<CardPool>,
    play: Vec<PlayDeck>,
    configs: Vec<Config>,
    /// Compiled playbooks and card text, for building policies.
    books: Books,
}

impl Experiment {
    /// Resolves the decks (legality, coverage gate) and maps them onto the
    /// card library's pool.
    pub fn prepare(
        resolved: ResolvedSpec,
        spec_dir: &Path,
        db: &CardDb,
        lib: &Library,
    ) -> Result<Self, ExperimentError> {
        Self::prepare_controlled(resolved, spec_dir, db, lib, &super::control::NEVER)
    }

    /// Cooperative preparation; current deck validation, pool construction and
    /// individual playbook compiler calls finish before observing cancellation.
    pub fn prepare_controlled(
        resolved: ResolvedSpec,
        spec_dir: &Path,
        db: &CardDb,
        lib: &Library,
        cancel: &AtomicBool,
    ) -> Result<Self, ExperimentError> {
        super::control::check(cancel)?;
        let result = Self::prepare_inner(resolved, spec_dir, db, lib, cancel);
        super::control::check(cancel)?;
        result
    }

    fn prepare_inner(
        resolved: ResolvedSpec,
        spec_dir: &Path,
        db: &CardDb,
        lib: &Library,
        cancel: &AtomicBool,
    ) -> Result<Self, ExperimentError> {
        let spec = &resolved.spec;
        let (decks, mut warnings) =
            super::decks::resolve_decks_controlled(spec, spec_dir, db, lib, cancel)?;
        let mut books = BTreeMap::new();
        for path in parse::playbook_paths(spec) {
            super::control::check(cancel)?;
            let file = spec_dir.join(&path);
            use std::io::Read;
            let read = || -> Result<String, std::io::Error> {
                let mut text = String::new();
                super::control::Reader(std::fs::File::open(&file)?, cancel)
                    .read_to_string(&mut text)?;
                Ok(text)
            };
            let text = read().map_err(|e| {
                ExperimentError::Playbook(format!("can't read playbook {}: {e}", file.display()))
            })?;
            super::control::check(cancel)?;
            let book = Playbook::compile(&path, &text)
                .map_err(|e| ExperimentError::Playbook(e.to_string()))?;
            super::control::check(cancel)?;
            books.insert(path, Arc::new(book));
        }
        warnings.splice(0..0, resolved.warnings.iter().cloned());
        super::control::check(cancel)?;
        let (pool, ids) = lib.pool();
        super::control::check(cancel)?;
        // Card text for LLM payloads, only when an LLM plays.
        let pool_names: Vec<String> = if uses_llm(spec) {
            pool.iter()
                .filter(|(_, d)| !d.token)
                .map(|(_, d)| d.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        let def = |o: &OracleId, deck: &str| -> Result<DefId, ExperimentError> {
            ids.get(o).copied().ok_or_else(|| ExperimentError::Deck {
                id: deck.to_owned(),
                message: format!("card {o} isn't in the card library's pool"),
            })
        };
        let policy_for = |d: &ResolvedDeck| -> PolicySpec {
            let p = &spec.policies;
            p.get(&d.id)
                .or_else(|| d.base.as_ref().and_then(|b| p.get(b)))
                .or_else(|| p.get("default"))
                .cloned()
                .unwrap_or_default()
        };
        let mut play = Vec::new();
        for d in &decks {
            super::control::check(cancel)?;
            let mut cards = Vec::new();
            for (o, qty) in &d.cards {
                super::control::check(cancel)?;
                let id = def(o, &d.id)?;
                cards.extend(std::iter::repeat_n(id, *qty as usize));
            }
            let commanders = d
                .commanders
                .iter()
                .map(|o| def(o, &d.id))
                .collect::<Result<_, _>>()?;
            play.push(PlayDeck {
                id: d.id.clone(),
                cards,
                commanders,
                policy: policy_for(d),
            });
        }
        let base_slots: Vec<usize> = (0..spec.decks.len()).collect();
        let mut configs = vec![Config {
            name: BASE_CONFIG.into(),
            slots: base_slots.clone(),
        }];
        match spec.mode {
            Mode::Goldfish => {
                let island = pool.by_name("Island").ok_or_else(|| {
                    ExperimentError::Run("the pool has no Island for goldfish opponents".into())
                })?;
                let size = play[0].cards.len() + play[0].commanders.len();
                let opponents = spec.goldfish.clone().unwrap_or_default().opponents;
                play.push(PlayDeck {
                    id: OPPONENT.into(),
                    cards: vec![island; size],
                    commanders: Vec::new(),
                    policy: PolicySpec::Passive,
                });
                let opp = play.len() - 1;
                configs[0].slots = std::iter::once(0)
                    .chain(std::iter::repeat_n(opp, usize::from(opponents)))
                    .collect();
            }
            Mode::Ab => {
                for (i, d) in decks.iter().enumerate().skip(spec.decks.len()) {
                    super::control::check(cancel)?;
                    let Some(base) = d.base.as_ref() else {
                        continue;
                    };
                    let Some(b) = spec.decks.iter().position(|x| x.id == *base) else {
                        continue;
                    };
                    let mut slots = base_slots.clone();
                    slots[b] = i;
                    configs.push(Config {
                        name: d.id.clone(),
                        slots,
                    });
                }
            }
            Mode::OpeningHands => {
                // One configuration per deck: it and three passive opponents, a
                // Commander pod, so the first mulligan is free (CR 103.5c).
                let island = pool.by_name("Island").ok_or_else(|| {
                    ExperimentError::Run("the pool has no Island for the dummy opponent".into())
                })?;
                play.push(PlayDeck {
                    id: OPPONENT.into(),
                    cards: vec![island; 99],
                    commanders: Vec::new(),
                    policy: PolicySpec::Passive,
                });
                let opp = play.len() - 1;
                configs = (0..spec.decks.len())
                    .map(|i| Config {
                        name: play[i].id.clone(),
                        slots: vec![i, opp, opp, opp],
                    })
                    .collect();
            }
            Mode::Pod => {}
        }
        let kinds: std::collections::BTreeSet<&str> = play
            .iter()
            .filter(|d| d.id != OPPONENT)
            .map(|d| d.policy.kind())
            .collect();
        if kinds.len() > 1 {
            warnings.push(format!(
                "decks are played by different policy kinds ({}): results compare pilots as well as decks",
                kinds.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        Ok(Self {
            card_db: db.id(),
            spec_dir: std::fs::canonicalize(spec_dir).ok(),
            resolved,
            decks,
            warnings,
            pool: Arc::new(pool),
            play,
            configs,
            books: Arc::new(PolicyCtx {
                books,
                oracle: card_texts(db, &pool_names),
            }),
        })
    }

    pub fn configs(&self) -> &[Config] {
        &self.configs
    }

    pub fn pool(&self) -> &Arc<CardPool> {
        &self.pool
    }

    /// Games per configuration.
    pub fn games(&self) -> u64 {
        self.resolved.spec.games
    }

    /// The slot each seat holds in game `index` (M7 plan S4).
    fn seating(&self, index: u64, n: usize) -> Vec<usize> {
        let spec = &self.resolved.spec;
        if spec.mode == Mode::OpeningHands {
            return (0..n).collect();
        }
        match spec.seating {
            Seating::Fixed => (0..n).collect(),
            Seating::BalancedRotation => {
                let r = usize::try_from(index % n as u64).unwrap_or(0);
                (0..n).map(|s| (s + r) % n).collect()
            }
            Seating::AllPermutations => {
                let k = parse::rotation_count(Seating::AllPermutations, n);
                nth_permutation(n, index % k)
            }
            Seating::Random => {
                let mut rng = GameRng::new(splitmix64(game_seed(spec.seed, index) ^ 0x5EA7));
                let mut order: Vec<usize> = (0..n).collect();
                for i in (1..n).rev() {
                    order.swap(i, rng.index(i + 1));
                }
                order
            }
        }
    }

    /// [`Experiment::play`] with the event log on (for inspecting a game).
    pub fn play_logged(&self, config: &Config, index: u64) -> Option<(Played, Option<Game>)> {
        let never = AtomicBool::new(false);
        self.play_inner(
            config,
            index,
            &never,
            PlayOptions {
                replay: true,
                log_events: true,
                ..PlayOptions::default()
            },
        )
    }

    /// The game setup and seat decks for game `index` of `config`.
    pub fn setup(&self, config: &Config, index: u64) -> (GameSetup, Vec<usize>) {
        let spec = &self.resolved.spec;
        let n = config.slots.len();
        let seats: Vec<usize> = self
            .seating(index, n)
            .into_iter()
            .map(|slot| config.slots[slot])
            .collect();
        let mut rules = GameRules::commander();
        if let Some(life) = spec.goldfish.as_ref().and_then(|g| g.life) {
            rules.starting_life = life;
        }
        rules.turn_limit = Some(spec.limits.max_turns);
        // An LLM is shown what happened since it last decided.
        rules.log_events = spec.metrics.needs_events() || uses_llm(spec);
        let setup = GameSetup {
            rules,
            decks: seats.iter().map(|d| self.play[*d].cards.clone()).collect(),
            seed: game_seed(spec.seed, index),
            // Seat 1 plays first; seating moves the decks (CR 103.1).
            first_player: Some(PlayerId(0)),
            commanders: seats
                .iter()
                .map(|d| self.play[*d].commanders.clone())
                .collect(),
        };
        (setup, seats)
    }

    /// The deck id of play deck `d` (a seat entry of [`Experiment::setup`]).
    pub fn deck_id(&self, d: usize) -> &str {
        &self.play[d].id
    }

    /// A fresh policy for each seat, from its deck's recipe.
    pub fn policies(&self, seats: &[usize]) -> Vec<Box<dyn Policy>> {
        let decks: Vec<String> = seats.iter().map(|d| self.play[*d].id.clone()).collect();
        seats
            .iter()
            .map(|d| build_policy(&self.play[*d].policy, &self.books, &decks))
            .collect()
    }

    fn build_policy(&self, p: &PolicySpec) -> Box<dyn Policy> {
        build_policy(p, &self.books, &[])
    }

    /// The policy recipe of each deck, for reports.
    pub fn recipes(&self) -> BTreeMap<String, String> {
        self.play
            .iter()
            .map(|d| (d.id.clone(), self.build_policy(&d.policy).name()))
            .collect()
    }

    /// Plays game `index` of `config`. `None` if cancelled.
    pub fn play_game(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
    ) -> Option<GameRecord> {
        self.play(config, index, cancel, false).map(|p| p.record)
    }

    /// [`Experiment::play_game`], also recording a replay if asked and the raw
    /// events if `metrics.raw_events` is on. Games are deterministic, so
    /// playing an index again gives the same game (this is how replays are kept).
    pub fn play(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
        replay: bool,
    ) -> Option<Played> {
        self.play_inner(
            config,
            index,
            cancel,
            PlayOptions {
                replay,
                ..PlayOptions::default()
            },
        )
        .map(|(p, _)| p)
    }

    /// Managed path: always retain the original choices and policy reasons.
    /// Both retention modes log in-engine; compact changes disk retention,
    /// never setup flags or what a policy can observe. Cancellation yields no
    /// completed evidence. Setup/rejected-choice failures are classified in
    /// the capture metadata instead of being counted as ordinary capped games.
    pub fn play_captured(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
        retention: Retention,
    ) -> Option<Played> {
        self.play_inner(
            config,
            index,
            cancel,
            PlayOptions {
                replay: true,
                log_events: true,
                capture: Some(retention),
                sink: None,
                policies: None,
            },
        )
        .map(|(played, _)| played)
    }

    /// Stream original log rows to a host writer without retaining a second
    /// event/decision vectors or a buffered replay. Engine history remains
    /// buffered until all consumers support acknowledged prefix release.
    /// None means explicit cancellation; Err means capture I/O failed and no
    /// completed evidence may be published from this attempt.
    pub fn play_captured_to(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
        retention: Retention,
        sink: &mut dyn CaptureSink,
    ) -> std::io::Result<Option<StreamedPlayed>> {
        self.try_play_inner(
            config,
            index,
            cancel,
            PlayOptions {
                replay: true,
                log_events: true,
                capture: Some(retention),
                sink: Some(sink),
                policies: None,
            },
        )
        .map(|played| {
            played.map(|outcome| StreamedPlayed {
                played: outcome.played,
                replay: outcome.replay,
                decision_digest: outcome.decision_digest,
            })
        })
    }

    fn play_inner(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
        options: PlayOptions<'_>,
    ) -> Option<(Played, Option<Game>)> {
        self.try_play_inner(config, index, cancel, options)
            .expect("buffered original capture performs no I/O")
            .map(|outcome| (outcome.played, outcome.game))
    }

    fn try_play_inner(
        &self,
        config: &Config,
        index: u64,
        cancel: &AtomicBool,
        mut options: PlayOptions<'_>,
    ) -> std::io::Result<Option<PlayOutcome>> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let spec = &self.resolved.spec;
        let (mut setup, seats) = self.setup(config, index);
        setup.rules.log_events |= options.log_events;
        let opening = spec.mode == Mode::OpeningHands;
        let goldfish = spec.mode == Mode::Goldfish;
        let mut recorder = (options.replay && options.sink.is_none()).then(Recorder::new);
        let mut decision_digest = Sha256::new();
        let mut capture = options.capture.map(CaptureTrace::new);
        let mut hands: Option<Vec<Vec<DefId>>> = None;
        let n = seats.len();
        let started = Instant::now();
        let mut record = GameRecord {
            config: config.name.clone(),
            index,
            seed: setup.seed,
            seats: seats.iter().map(|d| self.play[*d].id.clone()).collect(),
            outcome: Outcome::Capped,
            winner: None,
            win_type: None,
            turns: 0,
            eliminations: Vec::new(),
            mulligans: vec![0; n],
            decisions: 0,
            capped: None,
            decision_kinds: spec.metrics.decision_stats.then(BTreeMap::new),
            timing: None,
            cards: None,
            interaction: None,
            mana: None,
            hand: None,
            policy_stats: None,
            policy_errors: None,
        };
        let mut game = match Game::new(Arc::clone(&self.pool), &setup) {
            Ok(g) => g,
            Err(e) => {
                if let Some(trace) = &mut capture {
                    trace.failure = Some(ExecutionFailure {
                        kind: FailureKind::Setup,
                        message: e.to_string(),
                    });
                }
                record.capped = Some(format!("setup failed: {e}"));
                return Ok(Some(PlayOutcome {
                    played: Played {
                        record,
                        replay: None,
                        events: None,
                        capture,
                    },
                    game: None,
                    replay: None,
                    decision_digest: format!("{:x}", decision_digest.finalize()),
                }));
            }
        };
        let mut capture_cursor = EventCursor::new(&game);
        if let Some(trace) = &mut capture {
            trace.events_since(&game, &mut capture_cursor, &mut options.sink)?;
        }
        if let Some(sink) = options.sink.as_deref_mut() {
            sink.checkpoint(&mut game)?;
        }
        let mut policies = options.policies.unwrap_or_else(|| self.policies(&seats));
        for (seat, p) in policies.iter_mut().enumerate() {
            p.begin_game(seat_id(seat), policy_seed(setup.seed, seat));
        }
        let mut policy_us = vec![0u64; n];
        while let Some(d) = game.pending() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            // The first decision of turn 1: every opening hand is final.
            if hands.is_none() && game.turn().number >= 1 {
                hands = Some(
                    (0..n)
                        .map(|seat| {
                            game.player_state(seat_id(seat))
                                .hand
                                .iter()
                                .filter_map(|id| game.object(*id).map(|o| o.def))
                                .collect()
                        })
                        .collect(),
                );
                if opening {
                    break;
                }
            }
            if record.decisions >= spec.limits.max_decisions {
                record.capped = Some("max_decisions".into());
                break;
            }
            if spec
                .limits
                .max_wall_ms
                .is_some_and(|ms| started.elapsed().as_millis() >= u128::from(ms))
            {
                record.capped = Some("max_wall_ms".into());
                break;
            }
            if let Some(k) = &mut record.decision_kinds {
                *k.entry(kind_name(&d.kind)).or_default() += 1;
            }
            let count = d.option_count();
            let mut asked = None;
            let option = if count == 1 {
                0
            } else {
                // CR 723.5: a controlled player's decisions are their controller's.
                let decider = game.decider_for(d.player);
                let seat = decider.0 as usize;
                let d = d.clone();
                let t = Instant::now();
                let choice = policies[seat].decide(&game.view(decider), &d);
                policy_us[seat] += u64::try_from(t.elapsed().as_micros()).unwrap_or(u64::MAX);
                asked = Some(seat);
                choice.min(u32::try_from(count - 1).unwrap_or(0))
            };
            let rationale = options
                .replay
                .then(|| asked.and_then(|s| policies[s].rationale()))
                .flatten();
            let decision_log = capture.as_ref().map(|trace| DecisionLog {
                format: "kiln-decision/1".into(),
                choice_offset: U64(record.decisions),
                decision_id: U64(d.id.0),
                option,
                label: game
                    .view(game.decider_for(d.player))
                    .option_label(option as usize)
                    .unwrap_or_default(),
                kind: kind_name(&d.kind),
                rule_refs: vec![d.cr.to_string()],
                player: u32::from(d.player.0),
                controller: u32::from(game.decider_for(d.player).0),
                turn: game.turn().number,
                step: format!("{:?}", game.turn().step),
                active_seat: u32::from(game.turn().active.0),
                event_start: trace.event_count,
                event_end: trace.event_count,
                policy: asked.map_or_else(|| "single_option".into(), |s| policies[s].name()),
                rationale: rationale.clone(),
            });
            let applied = match &mut recorder {
                Some(r) => {
                    let applied = r.apply(&mut game, option);
                    // Annotated replays (M10 plan L5): why the policy chose it.
                    if applied.is_ok()
                        && let Some(why) = rationale
                    {
                        r.annotate(why);
                    }
                    applied
                }
                None => game.apply_option(option),
            };
            if let Err(error) = applied {
                if let Some(trace) = &mut capture {
                    trace.failure = Some(ExecutionFailure {
                        kind: FailureKind::EngineRejectedChoice,
                        message: error.to_string(),
                    });
                }
                record.capped = Some("engine rejected an offered option".into());
                break;
            }
            record.decisions += 1;
            if let (Some(trace), Some(mut decision)) = (&mut capture, decision_log) {
                decision.event_end = U64(game.logged_event_count());
                if let Some(sink) = options.sink.as_deref_mut() {
                    sink.decision(&decision)?;
                    serde_json::to_writer(&mut DigestWriter(&mut decision_digest), &decision)?;
                    decision_digest.update(b"\n");
                } else {
                    trace.decisions.push(decision);
                }
                capture_cursor.choices = record.decisions;
                trace.events_since(&game, &mut capture_cursor, &mut options.sink)?;
            }
            if let Some(sink) = options.sink.as_deref_mut() {
                sink.checkpoint(&mut game)?;
            }
            note_eliminations(&game, &mut record);
            // Goldfish: once the measured deck is out, only passive players remain.
            if goldfish
                && record
                    .seats
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| *d != OPPONENT)
                    .all(|(seat, _)| record.eliminations.iter().any(|e| e.seat == seat))
            {
                record.outcome = Outcome::Lost;
                break;
            }
        }
        record.turns = game.turn().number;
        for (seat, m) in record.mulligans.iter_mut().enumerate() {
            *m = game.player_state(seat_id(seat)).mulligans;
        }
        let hands = hands.unwrap_or_default();
        match game.result() {
            _ if opening => {
                record.outcome = Outcome::NotPlayed;
                record.capped = None;
                record.hand = hands
                    .first()
                    .map(|h| h.iter().map(|d| self.pool.get(*d).name.clone()).collect());
            }
            Some(GameResult::Win { player, .. }) => {
                record.outcome = Outcome::Win;
                record.winner = Some(player.0 as usize);
                record.win_type = Some(win_type(&game, *player, &record));
            }
            Some(GameResult::Draw { .. }) => record.outcome = Outcome::Draw,
            Some(GameResult::Aborted { .. }) => {
                record.capped.get_or_insert_with(|| "max_turns".into());
            }
            None => {}
        }
        if spec.metrics.timing {
            record.timing = Some(Timing {
                total_us: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
                policy_us,
            });
        }
        let m = &spec.metrics;
        if !opening && (m.per_card.enabled || m.interaction || m.mana) {
            let tracked: Vec<bool> = record
                .seats
                .iter()
                .map(|d| {
                    m.per_card.enabled
                        && d != OPPONENT
                        && (m.per_card.decks.is_empty() || m.per_card.decks.contains(d))
                })
                .collect();
            let want = facts::Want {
                card_seats: &tracked,
                interaction: m.interaction,
                mana: m.mana,
            };
            let f = if let Some(sink) = options.sink.as_deref_mut() {
                facts::extract_history_with_objects(
                    &game,
                    &hands,
                    &setup.commanders,
                    want,
                    sink.fact_objects()?,
                )
                .map_err(std::io::Error::other)?
            } else {
                facts::extract(&game, &hands, &setup.commanders, want)
            };
            record.cards = f.cards;
            record.interaction = f.interaction;
            record.mana = f.mana;
        }
        let stats: Vec<BTreeMap<String, u64>> = policies.iter().map(|p| p.stats()).collect();
        if stats.iter().any(|s| !s.is_empty()) {
            record.policy_stats = Some(stats);
        }
        let errors: Vec<String> = policies
            .iter_mut()
            .enumerate()
            .flat_map(|(seat, p)| {
                p.take_errors()
                    .into_iter()
                    .map(move |e| format!("seat {}: {e}", seat + 1))
            })
            .take(5)
            .collect();
        if !errors.is_empty() {
            record.policy_errors = Some(errors);
        }
        // Streamed managed evidence already carries the original raw events.
        // Keep the legacy optional copy only for buffered callers.
        let events = (m.raw_events && options.sink.is_none()).then(|| game.events().to_vec());
        let replay_metadata = if let Some(sink) = options.sink.as_deref_mut() {
            let metadata = ReplayMetadata::capture(&game, setup.clone());
            sink.finish_replay(&metadata)?;
            Some(metadata)
        } else {
            None
        };
        let replay = recorder.map(|r| r.finish(&game, setup));
        Ok(Some(PlayOutcome {
            played: Played {
                record,
                replay,
                events,
                capture,
            },
            game: Some(game),
            replay: replay_metadata,
            decision_digest: format!("{:x}", decision_digest.finalize()),
        }))
    }

    /// Resolves and prepares an experiment from spec text.
    pub fn from_text(
        text: &str,
        spec_dir: &Path,
        db: &CardDb,
        lib: &Library,
    ) -> Result<Self, ExperimentError> {
        let resolved = kiln_protocol::load_spec(text)?;
        Self::prepare(resolved, spec_dir, db, lib)
    }
}

struct DigestWriter<'a>(&'a mut Sha256);
impl std::io::Write for DigestWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What building a policy needs: compiled playbooks by their path in the
/// spec, and card text for LLM payloads.
struct PolicyCtx {
    books: BTreeMap<String, Arc<Playbook>>,
    oracle: SharedOracle,
}

impl std::fmt::Debug for PolicyCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PolicyCtx")
            .field("books", &self.books.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

type Books = Arc<PolicyCtx>;

/// Whether any policy in the spec asks an LLM.
fn uses_llm(spec: &Spec) -> bool {
    fn walk(p: &PolicySpec) -> bool {
        match p {
            PolicySpec::Llm { .. } => true,
            PolicySpec::Compose { chain } => chain.iter().any(walk),
            PolicySpec::Playbook {
                fallback: Some(f), ..
            } => walk(f),
            PolicySpec::Search { guide: Some(g), .. } => walk(g),
            _ => false,
        }
    }
    spec.policies.values().any(walk)
}

/// Card text by name for the pool's cards, from the card DB.
fn card_texts(db: &CardDb, names: &[String]) -> SharedOracle {
    let mut m: BTreeMap<String, CardText> = BTreeMap::new();
    for n in names {
        if let NameMatch::Exact(i) | NameMatch::Loose(i) = db.resolve(n, "commander") {
            let c = &db.cards()[i];
            m.insert(
                n.clone(),
                CardText {
                    mana_cost: c
                        .faces
                        .first()
                        .and_then(|f| f.mana_cost.as_ref())
                        .map(ToString::to_string),
                    type_line: c
                        .faces
                        .iter()
                        .map(|f| f.type_line.to_string())
                        .collect::<Vec<_>>()
                        .join(" // "),
                    oracle_text: c
                        .faces
                        .iter()
                        .map(|f| f.oracle_text.clone())
                        .collect::<Vec<_>>()
                        .join("\n//\n"),
                },
            );
        }
    }
    Arc::new(move |n: &str| m.get(n).cloned())
}

/// A policy from its recipe (M8 plan P4), piloting a seat in the real game.
fn build_policy(p: &PolicySpec, books: &Books, decks: &[String]) -> Box<dyn Policy> {
    build(p, books, decks, true, true)
}

/// `piloting`: in the real game (greedy dry-runs its choices, `sense`), or
/// inside search's playouts (cheap checks only). `sense: false`: greedy
/// ignores sense (inside a `sense: false` search).
fn build(
    p: &PolicySpec,
    books: &Books,
    decks: &[String],
    piloting: bool,
    sense: bool,
) -> Box<dyn Policy> {
    let build_policy =
        |q: &PolicySpec, books: &Books, decks: &[String]| build(q, books, decks, piloting, sense);
    match p {
        PolicySpec::Random { pass } => Box::new(RandomPolicy::new(*pass)),
        PolicySpec::Passive => Box::new(PassivePolicy),
        PolicySpec::Playbook { playbook, fallback } => {
            let fallback = fallback.as_deref().map_or_else(
                || build_policy(&PolicySpec::Greedy, books, decks),
                |f| build_policy(f, books, decks),
            );
            match books.books.get(playbook) {
                Some(b) => Box::new(PlaybookPolicy::new(Arc::clone(b), fallback)),
                None => fallback,
            }
        }
        PolicySpec::Compose { chain } => Box::new(Compose::new(
            chain
                .iter()
                .map(|q| build_policy(q, books, decks))
                .collect(),
        )),
        PolicySpec::Search { budget, guide } => {
            let guide = guide.as_deref().cloned().unwrap_or(PolicySpec::Greedy);
            let name = build_policy(&guide, books, decks).name();
            let books = Arc::clone(books);
            let decks = decks.to_vec();
            // The guide also plays search's playouts: cheap checks only.
            let guided_sense = budget.sense;
            // Real-game decisions search skips get the piloting guide.
            let real_guide = build(&guide, &books, &decks, true, guided_sense);
            let make: PolicyFactory =
                Arc::new(move || build(&guide, &books, &decks, false, guided_sense));
            Box::new(
                SearchPolicy::guided(
                    SearchConfig {
                        iterations: budget.iterations,
                        rollout_depth: budget.rollout_depth,
                        max_ms: budget.ms,
                        sense: budget.sense,
                        ..SearchConfig::default()
                    },
                    name,
                    make,
                )
                .with_guide(real_guide),
            )
        }
        PolicySpec::Llm {
            model,
            ask,
            max_calls,
            effort,
            fallback,
        } => {
            let fallback = fallback.as_deref().map_or_else(
                || build_policy(&PolicySpec::Greedy, books, decks),
                |f| build_policy(f, books, decks),
            );
            let defaults = LlmConfig::default();
            Box::new(LlmPolicy::new(
                LlmConfig {
                    model: model.clone().unwrap_or(defaults.model),
                    ask_all: ask.as_deref() == Some("all"),
                    max_calls: max_calls.unwrap_or(defaults.max_calls),
                    effort: effort.clone(),
                    ..LlmConfig::default()
                },
                Arc::clone(&books.oracle),
                decks.to_vec(),
                fallback,
            ))
        }
        PolicySpec::Greedy if !sense => Box::new(GreedyPolicy::without_sense()),
        PolicySpec::Greedy if piloting => Box::new(GreedyPolicy::piloting()),
        PolicySpec::Greedy => Box::new(GreedyPolicy::default()),
    }
}

fn seat_id(seat: usize) -> PlayerId {
    PlayerId(u8::try_from(seat).unwrap_or(0))
}

/// Records players who have left the game since the last decision.
fn note_eliminations(game: &Game, record: &mut GameRecord) {
    for seat in 0..game.player_count() {
        if let PlayerStatus::Lost(r) = game.player_state(seat_id(seat)).status
            && !record.eliminations.iter().any(|e| e.seat == seat)
        {
            record.eliminations.push(Elimination {
                seat,
                turn: game.turn().number,
                reason: loss_name(r).into(),
            });
        }
    }
}

fn loss_name(r: LossReason) -> &'static str {
    match r {
        LossReason::ZeroLife => "life",
        LossReason::DrewFromEmptyLibrary => "decking",
        LossReason::Poison => "poison",
        LossReason::CommanderDamage => "commander_damage",
        LossReason::Conceded => "concession",
        LossReason::Effect => "effect_loss",
    }
}

/// M7 plan S11: an effect win while opponents remain is `alt_win`; otherwise
/// the way the last opponent left.
fn win_type(game: &Game, winner: PlayerId, record: &GameRecord) -> String {
    let others_in = (0..game.player_count())
        .map(seat_id)
        .any(|p| p != winner && game.player_state(p).status == PlayerStatus::Playing);
    if others_in {
        return "alt_win".into();
    }
    record
        .eliminations
        .last()
        .map_or_else(|| "last_standing".into(), |e| e.reason.clone())
}

/// The variant name of a decision kind ("ChooseTarget").
fn kind_name(k: &kiln_engine::DecisionKind) -> String {
    let s = format!("{k:?}");
    s.split([' ', '{', '(']).next().unwrap_or("").to_owned()
}

/// The `k`-th permutation of `0..n` in lexicographic order.
fn nth_permutation(n: usize, mut k: u64) -> Vec<usize> {
    let mut items: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n);
    for i in (1..=n).rev() {
        let f: u64 = (1..i as u64).product();
        let j = usize::try_from(k / f).unwrap_or(0);
        k %= f;
        out.push(items.remove(j));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic(mode: &str) -> Experiment {
        let resolved = kiln_protocol::load_spec(&format!(
            r#"
spec: kiln-spec/1
name: capture-test
mode: {mode}
games: 1
seed: 2026
seating: fixed
limits: {{ max_turns: 5, max_decisions: 5000 }}
decks:
  - {{ id: a, source: {{ text: "Synthetic only" }} }}
  - {{ id: b, source: {{ text: "Synthetic only" }} }}
policies:
  default: {{ kind: passive }}
"#
        ))
        .expect("spec");
        let pool = Arc::new(CardPool::test_set());
        let play = (0..2)
            .map(|i| PlayDeck {
                id: ["a", "b"][i].into(),
                cards: kiln_engine::decks::test_deck(&pool, i, 60),
                commanders: Vec::new(),
                policy: PolicySpec::Passive,
            })
            .collect();
        Experiment {
            resolved,
            spec_dir: None,
            decks: Vec::new(),
            warnings: Vec::new(),
            card_db: "synthetic".into(),
            pool,
            play,
            configs: vec![Config {
                name: "base".into(),
                slots: vec![0, 1],
            }],
            books: Arc::new(PolicyCtx {
                books: BTreeMap::new(),
                oracle: Arc::new(|_| None),
            }),
        }
    }

    #[test]
    fn captured_retention_preserves_original_choices_flags_and_hash() {
        let exp = synthetic("pod");
        let never = AtomicBool::new(false);
        let detailed = exp
            .play_captured(&exp.configs[0], 0, &never, Retention::Detailed)
            .expect("captured");
        let compact = exp
            .play_captured(&exp.configs[0], 0, &never, Retention::Compact)
            .expect("captured");
        let a = detailed.replay.as_ref().expect("original trace");
        let b = compact.replay.as_ref().expect("original trace");
        assert_eq!(a, b);
        assert!(a.setup.rules.log_events);
        assert_eq!(a.choices.len() as u64, detailed.record.decisions);
        let game = a.run(Arc::clone(&exp.pool)).expect("recorded replay");
        let trace = detailed.capture.as_ref().expect("capture");
        assert_eq!(
            trace.events.iter().map(|e| &e.payload).collect::<Vec<_>>(),
            game.events().iter().collect::<Vec<_>>()
        );
        assert!(compact.capture.as_ref().expect("capture").events.is_empty());
        assert_eq!(trace.event_count.0, game.events().len() as u64);
        assert!(
            trace
                .decisions
                .iter()
                .all(|d| d.event_start <= d.event_end && !d.label.is_empty())
        );
        assert!(
            exp.play_captured(
                &exp.configs[0],
                0,
                &AtomicBool::new(true),
                Retention::Detailed
            )
            .is_none()
        );
    }

    #[test]
    fn setup_failure_has_explicit_metadata_and_no_fictional_replay() {
        let mut exp = synthetic("pod");
        exp.play[0].cards[0] = DefId(u32::MAX);
        let played = exp
            .play_captured(
                &exp.configs[0],
                0,
                &AtomicBool::new(false),
                Retention::Detailed,
            )
            .expect("failure evidence");
        assert!(played.replay.is_none());
        assert_eq!(
            played
                .capture
                .expect("capture")
                .failure
                .expect("failure")
                .kind,
            FailureKind::Setup
        );
        assert_eq!(played.record.decisions, 0);
    }

    #[test]
    fn original_provider_fixture_replays_without_asking_its_policy_again() {
        use std::sync::atomic::AtomicUsize;
        struct ProviderFixture {
            calls: Arc<AtomicUsize>,
        }
        impl Policy for ProviderFixture {
            fn name(&self) -> String {
                "external-provider-fixture".into()
            }
            fn decide(
                &mut self,
                _: &kiln_engine::PlayerView<'_>,
                _: &kiln_engine::PendingDecision,
            ) -> u32 {
                self.calls.fetch_add(1, Ordering::SeqCst);
                0
            }
            fn rationale(&self) -> Option<String> {
                Some("Original provider reason".into())
            }
        }
        let mut exp = synthetic("pod");
        // A real API recipe would be re-created by a legacy experiment rerun.
        // Supply a local provider fixture only for original execution, so an
        // accidental policy construction/inference path is unnecessary here.
        exp.resolved.spec.policies.insert(
            "default".into(),
            serde_json::from_value(serde_json::json!({"kind":"llm"})).expect("recipe"),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let policies = (0..2)
            .map(|_| {
                Box::new(ProviderFixture {
                    calls: Arc::clone(&calls),
                }) as Box<dyn Policy>
            })
            .collect();
        let (played, _) = exp
            .play_inner(
                &exp.configs[0],
                0,
                &AtomicBool::new(false),
                PlayOptions {
                    replay: true,
                    log_events: true,
                    capture: Some(Retention::Detailed),
                    policies: Some(policies),
                    sink: None,
                },
            )
            .expect("original game");
        let before = calls.load(Ordering::SeqCst);
        assert!(before > 0);
        let replay = played.replay.expect("original trace");
        assert!(!replay.annotations.is_empty());
        let game = replay
            .walk(Arc::clone(&exp.pool), |_, _, _| {})
            .expect("offline reconstruction");
        assert_eq!(calls.load(Ordering::SeqCst), before);
        assert_eq!(game.state_hash(), replay.final_hash);
        let trace = played.capture.expect("capture");
        assert!(
            trace
                .decisions
                .iter()
                .any(|d| d.policy == "external-provider-fixture"
                    && d.rationale.as_deref() == Some("Original provider reason"))
        );
    }

    #[test]
    fn opening_hands_capture_can_stop_at_a_pending_choice() {
        let exp = synthetic("opening_hands");
        let played = exp
            .play_captured(
                &exp.configs[0],
                0,
                &AtomicBool::new(false),
                Retention::Compact,
            )
            .expect("hands");
        assert_eq!(played.record.outcome, Outcome::NotPlayed);
        let game = played
            .replay
            .expect("trace")
            .run(Arc::clone(&exp.pool))
            .expect("prefix replay");
        assert!(game.pending().is_some());
    }

    #[test]
    fn permutations_are_lexicographic_and_complete() {
        assert_eq!(nth_permutation(3, 0), vec![0, 1, 2]);
        assert_eq!(nth_permutation(3, 1), vec![0, 2, 1]);
        assert_eq!(nth_permutation(3, 5), vec![2, 1, 0]);
        let mut all: Vec<Vec<usize>> = (0..24).map(|k| nth_permutation(4, k)).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 24);
    }
}
