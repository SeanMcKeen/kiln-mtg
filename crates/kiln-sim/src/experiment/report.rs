//! Building `kiln-report/1` from game records (M7 plan S7, S9–S11). A pure
//! function of the resolved spec, the manifest and the records (sorted by
//! configuration and index), so the same run always gives the same bytes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use kiln_protocol::report::{
    AbComparison, CardStats, ConciseReport, ConciseWinRate, ConfigReport, DecisionStats, DeckCards,
    DeckMulligans, DeckShape, DeckWinRate, Dist, GameShape, InteractionStats, ManaStats,
    OpeningHandStats, PerCardReport, REPORT_VERSION, Rate, Report, TimingStats, Versions, WinRates,
};
use kiln_protocol::spec::{Mode, PolicySpec, Seating, Spec};
use kiln_protocol::{GameRecord, Outcome, RunManifest, RunStatus};

use super::stats::{Distribution, benjamini_hochberg, r4, two_proportion_p, wilson};
use super::{ExperimentError, OPPONENT, store};
mod partitioned;
pub use partitioned::PartitionedReport;
mod cards;
pub use cards::PerCardAccumulator;
mod opening;
pub use opening::OpeningHandAccumulator;
mod paired;
pub use paired::PairedOutcomeAccumulator;
mod policies;
pub use policies::PolicyAccumulator;
mod decisions;
pub use decisions::DecisionKindAccumulator;

/// Optional folds of immutable originals. None preserves the legacy record
/// calculation; Some(empty) is an explicitly recorded empty summary.
#[derive(Debug, Default)]
pub struct ConfigurationSummaries {
    pub cards: Option<PerCardReport>,
    pub policies: Option<Vec<kiln_protocol::report::DeckPolicy>>,
    pub decision_kinds: Option<BTreeMap<String, u64>>,
}

/// The Comprehensive Rules version the engine implements.
pub const CR_VERSION: &str = "2026-06-19";

fn rate(k: u64, n: u64) -> Rate {
    let (lo, hi) = wilson(k, n);
    Rate {
        n,
        k,
        rate: if n == 0 { 0.0 } else { r4(k as f64 / n as f64) },
        ci95: [r4(lo), r4(hi)],
    }
}

/// FNV-1a, for bootstrap seeds from labels.
fn label_seed(seed: u64, label: &str) -> u64 {
    label.bytes().fold(seed ^ 0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
    })
}

fn dist(
    values: impl IntoIterator<Item = u32>,
    seed: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Dist, ExperimentError> {
    let mut data = Distribution::default();
    for (index, value) in values.into_iter().enumerate() {
        if index % 128 == 0 {
            super::control::check(cancel)?;
        }
        data.push(value);
    }
    distribution(data, seed, cancel)
}
fn distribution(
    values: Distribution,
    seed: u64,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Dist, ExperimentError> {
    let summary = values.summary_controlled(seed, cancel)?;
    Ok(Dist {
        n: summary.n,
        mean: r4(summary.mean),
        median: summary.median,
        median_ci95: summary.median_ci95,
        p10: summary.p10,
        p90: summary.p90,
    })
}

/// How many turns seat `seat` (0 = first) has begun by game turn `turn`:
/// a deck's "turn N" in cEDH terms.
fn own_turn(turn: u32, seat: usize, seats: usize) -> u32 {
    let (seat, seats) = (
        u32::try_from(seat).unwrap_or(0),
        u32::try_from(seats.max(1)).unwrap_or(1),
    );
    if turn <= seat {
        0
    } else {
        (turn - 1 - seat) / seats + 1
    }
}

/// The hand kept after 0, 1, … `most` mulligans: seven cards, less one per
/// mulligan, but the first mulligan is free with more than two players
/// (CR 103.5c).
fn hand_sizes(most: usize, players: usize) -> Vec<u32> {
    (0..=most)
        .map(|k| {
            let k = u32::try_from(k).unwrap_or(u32::MAX);
            let bottom = if players > 2 { k.saturating_sub(1) } else { k };
            7u32.saturating_sub(bottom)
        })
        .collect()
}

/// The decks of a configuration, in spec order (variants after decks).
fn deck_order(spec: &Spec, records: &[&GameRecord]) -> Vec<String> {
    let mut order: Vec<String> = spec.decks.iter().map(|d| d.id.clone()).collect();
    order.extend(spec.variants.keys().cloned());
    order
        .into_iter()
        .filter(|d| records.iter().any(|r| r.seats.contains(d)))
        .collect()
}

/// Each seat's finishing position: 0 = first out; the winner is last.
fn finish_positions(r: &GameRecord) -> Vec<usize> {
    let n = r.seats.len();
    let out = r.eliminations.len();
    (0..n)
        .map(|seat| {
            if r.winner == Some(seat) {
                n - 1
            } else {
                r.eliminations
                    .iter()
                    .position(|e| e.seat == seat)
                    .unwrap_or(out.min(n.saturating_sub(2)))
            }
        })
        .collect()
}

fn config_report(
    spec: &Spec,
    config: &str,
    records: &[&GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
    summaries: ConfigurationSummaries,
) -> Result<ConfigReport, ExperimentError> {
    super::control::check(cancel)?;
    let m = &spec.metrics;
    let total = records.len() as u64;
    let played = || {
        records
            .iter()
            .copied()
            .filter(|r| r.outcome != Outcome::Capped)
    };
    let n_played = played().count() as u64;
    let seats = records.first().map_or(0, |r| r.seats.len());
    let decks = deck_order(spec, records);
    let seed = |label: &str| label_seed(spec.seed, &format!("{config}/{label}"));
    let deck_of_winner = |r: &GameRecord| r.winner.map(|w| r.seats[w].clone());

    let win_rates = m.win_rates.then(|| {
        let mut head_to_head: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
        for r in played() {
            if let Some(w) = deck_of_winner(r) {
                for (seat, d) in r.seats.iter().enumerate() {
                    if Some(seat) != r.winner && d != OPPONENT {
                        *head_to_head
                            .entry(d.clone())
                            .or_default()
                            .entry(w.clone())
                            .or_default() += 1;
                    }
                }
            }
        }
        let deck_rates = decks
            .iter()
            .map(|d| {
                let mut samples = 0u64;
                let mut wins = 0u64;
                let mut seats_acc = vec![(0u64, 0u64); seats];
                let mut finish = vec![0u64; seats];
                for r in played() {
                    if !r.seats.contains(d) {
                        continue;
                    }
                    samples += 1;
                    wins += u64::from(deck_of_winner(r).as_deref() == Some(d.as_str()));
                    for (s, (k, n)) in seats_acc.iter_mut().enumerate() {
                        if r.seats[s] == *d {
                            *n += 1;
                            *k += u64::from(r.winner == Some(s));
                        }
                    }
                    if let Some(seat) = r.seats.iter().position(|x| x == d) {
                        finish[finish_positions(r)[seat]] += 1;
                    }
                }
                let by_seat = seats_acc.into_iter().map(|(k, n)| rate(k, n)).collect();
                let win = rate(wins, samples);
                DeckWinRate {
                    deck: d.clone(),
                    vs_baseline: r4(win.rate - 1.0 / seats.max(1) as f64),
                    win,
                    by_seat,
                    finish,
                }
            })
            .collect();
        let by_seat = (0..seats)
            .map(|s| {
                let k = played().filter(|r| r.winner == Some(s)).count() as u64;
                rate(k, n_played)
            })
            .collect();
        WinRates {
            decks: deck_rates,
            by_seat,
            head_to_head,
        }
    });

    let game_shape = m
        .game_shape
        .then(|| -> Result<GameShape, ExperimentError> {
            super::control::check(cancel)?;
            let turns = played().map(|r| r.turns);
            let rounds =
                played().map(|r| r.turns.div_ceil(u32::try_from(seats.max(1)).unwrap_or(1)));
            let decks = decks
                .iter()
                .map(|d| {
                    super::control::check(cancel)?;
                    let mut won = 0u64;
                    let mut win_turns = Distribution::default();
                    let mut types: BTreeMap<String, u64> = BTreeMap::new();
                    for r in played() {
                        super::control::check(cancel)?;
                        if deck_of_winner(r).as_deref() != Some(d.as_str()) {
                            continue;
                        }
                        won += 1;
                        win_turns.push(own_turn(r.turns, r.winner.unwrap_or(0), r.seats.len()));
                        if let Some(t) = &r.win_type {
                            *types.entry(t.clone()).or_default() += 1;
                        }
                    }
                    let loss_turns: Distribution = played()
                        .flat_map(|r| {
                            r.eliminations
                                .iter()
                                .filter(|e| r.seats[e.seat] == *d)
                                .map(|e| own_turn(e.turn, e.seat, r.seats.len()))
                        })
                        .collect();
                    Ok(DeckShape {
                        deck: d.clone(),
                        win_turn: (!win_turns.is_empty())
                            .then(|| distribution(win_turns, seed(d), cancel))
                            .transpose()?,
                        win_types: types.into_iter().map(|(t, k)| (t, rate(k, won))).collect(),
                        loss_turn: (!loss_turns.is_empty())
                            .then(|| distribution(loss_turns, seed(&format!("{d}/loss")), cancel))
                            .transpose()?,
                    })
                })
                .collect::<Result<_, ExperimentError>>()?;
            Ok(GameShape {
                turns: dist(turns, seed("turns"), cancel)?,
                rounds: dist(rounds, seed("rounds"), cancel)?,
                decks,
            })
        })
        .transpose()?;

    let mulligans = if m.mulligans {
        decks
            .iter()
            .map(|d| {
                let mut taken: BTreeMap<u32, (u64, u64, u64)> = BTreeMap::new();
                let mut n = 0u64;
                for r in records {
                    for (seat, x) in r.seats.iter().enumerate() {
                        if x == d {
                            n += 1;
                            let entry = taken.entry(r.mulligans[seat]).or_default();
                            entry.0 += 1;
                            if r.outcome != Outcome::Capped {
                                entry.1 += 1;
                                entry.2 += u64::from(r.winner == Some(seat));
                            }
                        }
                    }
                }
                let most = taken.last_key_value().map_or(0, |(k, _)| *k) as usize;
                let players = records.first().map_or(4, |r| r.seats.len());
                DeckMulligans {
                    deck: d.clone(),
                    hand_sizes: hand_sizes(most, players),
                    kept_at: (0..=most)
                        .map(|k| rate(taken.get(&(k as u32)).map_or(0, |v| v.0), n))
                        .collect(),
                    win_rate_by_mulligans: (0..=most)
                        .map(|k| {
                            let (_, games, wins) =
                                taken.get(&(k as u32)).copied().unwrap_or_default();
                            rate(wins, games)
                        })
                        .collect(),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let decision_stats = m
        .decision_stats
        .then(|| -> Result<DecisionStats, ExperimentError> {
            let by_kind = if let Some(counts) = summaries.decision_kinds {
                counts
            } else {
                let mut counts = DecisionKindAccumulator::new(config);
                for record in records {
                    counts.observe(record, cancel)?;
                }
                counts.finish(cancel)?
            };
            Ok(DecisionStats {
                decisions_per_game: dist(
                    records
                        .iter()
                        .map(|r| u32::try_from(r.decisions).unwrap_or(u32::MAX)),
                    seed("decisions"),
                    cancel,
                )?,
                by_kind,
            })
        })
        .transpose()?;

    let timing = m.timing.then(|| {
        let mut n = 0u64;
        let mut total = 0u64;
        let mut policy = vec![0u64; seats];
        for timing in records.iter().filter_map(|r| r.timing.as_ref()) {
            n += 1;
            total += timing.total_us;
            for (s, value) in policy.iter_mut().enumerate() {
                *value += timing.policy_us.get(s).copied().unwrap_or(0);
            }
        }
        let mean_us = total as f64 / n.max(1) as f64;
        TimingStats {
            note: "wall-clock time: varies by machine and run (not deterministic)".into(),
            games_per_second_per_core: r4(if mean_us > 0.0 { 1e6 / mean_us } else { 0.0 }),
            mean_game_ms: r4(mean_us / 1000.0),
            policy_share_by_seat: policy
                .into_iter()
                .map(|p| r4(p as f64 / total.max(1) as f64))
                .collect(),
        }
    });

    let report = ConfigReport {
        config: config.to_owned(),
        games: total,
        capped: rate(total - n_played, total),
        draws: rate(
            played().filter(|r| r.outcome == Outcome::Draw).count() as u64,
            n_played,
        ),
        win_rates,
        game_shape,
        mulligans,
        decision_stats,
        per_card: m
            .per_card
            .enabled
            .then(|| {
                if let Some(report) = summaries.cards {
                    Ok(report)
                } else {
                    per_card_report(spec, config, records, cancel)
                }
            })
            .transpose()?,
        interaction: m.interaction.then(|| interaction_report(spec, records)),
        mana: m.mana.then(|| mana_report(spec, records)),
        timing,
        policies: if let Some(policies) = summaries.policies {
            policies
        } else {
            policy_report(spec, config, records, cancel)?
        },
    };
    super::control::check(cancel)?;
    Ok(report)
}

/// A policy recipe in words ("playbook(kinnan.rhai) → greedy").
pub fn recipe(p: &PolicySpec) -> String {
    match p {
        PolicySpec::Random { pass } => format!("random(pass {pass}‰)"),
        PolicySpec::Greedy => "greedy".into(),
        PolicySpec::Passive => "passive".into(),
        PolicySpec::Playbook { playbook, fallback } => format!(
            "playbook({playbook}) → {}",
            fallback.as_deref().map_or_else(|| "greedy".into(), recipe)
        ),
        PolicySpec::Compose { chain } => chain.iter().map(recipe).collect::<Vec<_>>().join(" → "),
        PolicySpec::Search { budget, guide } => format!(
            "search({} iterations, depth {}{}; guide {})",
            budget.iterations,
            budget.rollout_depth,
            budget
                .ms
                .map_or_else(String::new, |ms| format!(", {ms} ms cap")),
            guide.as_deref().map_or_else(|| "greedy".into(), recipe)
        ),
        PolicySpec::Llm {
            model,
            ask,
            fallback,
            ..
        } => format!(
            "llm({}, ask {}) → {}",
            model.as_deref().unwrap_or(crate::llm::DEFAULT_MODEL),
            ask.as_deref().unwrap_or("key"),
            fallback.as_deref().map_or_else(|| "greedy".into(), recipe)
        ),
    }
}

/// Each deck's recipe and component counts (Policy Composition: "the report
/// states each seat's policy recipe, and how often each component answered").
fn policy_report(
    spec: &Spec,
    config: &str,
    records: &[&GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<kiln_protocol::report::DeckPolicy>, ExperimentError> {
    let mut accumulator = PolicyAccumulator::new(spec, config);
    for record in records {
        accumulator.observe(record, cancel)?;
    }
    accumulator.finish(cancel)
}

/// Playbook runtime errors per this many decisions the playbook was asked
/// about, above which a configuration's results measure its fallback more
/// than its playbook (Validity & Caveats: US-6b's screens raised about 15,000
/// errors per deck in 2,000 games, and none of their swap results held).
pub const PLAYBOOK_ERRORS_INVALID_PER_MILLE: u64 = 1;

/// The warning for a playbook that raised runtime errors: how many, at what
/// rate, and whether that rate makes the configuration's results invalid.
fn playbook_error_warning(
    config: &str,
    p: &kiln_protocol::report::DeckPolicy,
    first: &str,
) -> String {
    let count = |k: &str| p.counters.get(k).copied().unwrap_or(0);
    let errors = count("playbook:errors");
    // Every decision a playbook is asked about ends answered by it or by
    // its fallback (errors and deferrals both go to the fallback).
    let asked = count("playbook:answered") + count("fallback:answered");
    let tenths = (errors * 10_000).checked_div(asked).unwrap_or(0);
    let rate = format!("{}.{} per 1,000 decisions", tenths / 10, tenths % 10);
    if errors * 1000 > PLAYBOOK_ERRORS_INVALID_PER_MILLE * asked {
        format!(
            "{config}: invalid for {}: its playbook raised {errors} runtime error(s) ({rate}, above {PLAYBOOK_ERRORS_INVALID_PER_MILLE} per 1,000), so these results largely measure its fallback; fix it (kiln playbook check) and run again; first: {first}",
            p.deck
        )
    } else {
        format!(
            "{config}: {}'s playbook raised {errors} runtime error(s) ({rate}), which deferred to its fallback; first: {first}",
            p.deck
        )
    }
}

/// Real cEDH pods mostly end in rounds 3–8 (playgroup.gg trackers' average
/// winning rounds; `docs/11 Research/Decision Model R&D.md`).
pub const REALISM_ROUNDS: [u32; 2] = [3, 8];
/// Real cEDH seat 1 wins 35–40% and seat 4 10–15% (EDHREC, "Does cEDH Have
/// a Seat Order Problem?", 2026-03-24).
pub const REALISM_SEAT_1: &str = "35–40%";
pub const REALISM_SEAT_4: &str = "10–15%";

/// How a four-player pod's shape compares with real cEDH (M13 13.0): the
/// median game length in rounds, the seat 1 vs seat 4 edge and the share of
/// wins by life total. A pilot that can't execute its deck's lines plays
/// long, even games that measure the pilot more than the deck.
#[derive(Debug, Clone, PartialEq)]
pub struct Realism {
    pub rounds: u32,
    pub rounds_in_range: bool,
    pub seat_1: Rate,
    pub seat_4: Rate,
    /// Seat 1's interval lies above seat 4's.
    pub seat_edge: bool,
    /// Wins where the last opponent's life reached 0 (combat, drain or
    /// burn alike: the win type doesn't tell them apart), of all wins.
    pub life_wins: Rate,
}

impl Realism {
    pub fn in_range(&self) -> bool {
        self.rounds_in_range && self.seat_edge
    }
}

/// The realism check for a four-player pod configuration, if it applies.
pub fn realism(c: &ConfigReport, mode: &str) -> Option<Realism> {
    if !matches!(mode, "pod" | "ab") {
        return None;
    }
    let wr = c.win_rates.as_ref()?;
    let gs = c.game_shape.as_ref()?;
    let [seat_1, _, _, seat_4] = wr.by_seat.as_slice() else {
        return None;
    };
    let (mut life, mut wins) = (0, 0);
    for d in &gs.decks {
        if let Some(x) = d.win_types.get("life") {
            life += x.k;
        }
        wins += d.win_types.values().next().map_or(0, |x| x.n);
    }
    Some(Realism {
        rounds: gs.rounds.median,
        rounds_in_range: (REALISM_ROUNDS[0]..=REALISM_ROUNDS[1]).contains(&gs.rounds.median),
        seat_1: seat_1.clone(),
        seat_4: seat_4.clone(),
        seat_edge: seat_1.ci95[0] > seat_4.ci95[1],
        life_wins: rate(life, wins),
    })
}

/// Validity warnings computed from results (Validity & Caveats).
fn result_warnings(spec: &Spec, manifest: &RunManifest, configs: &[ConfigReport]) -> Vec<String> {
    let mut w = Vec::new();
    if manifest.status != RunStatus::Complete || manifest.games_done < manifest.games_total {
        w.push(format!(
            "incomplete run: {} of {} games; run it again to resume",
            manifest.games_done, manifest.games_total
        ));
    }
    let kinds: std::collections::BTreeSet<&str> = spec
        .decks
        .iter()
        .map(|d| {
            spec.policies
                .get(&d.id)
                .or_else(|| spec.policies.get("default"))
                .map_or("greedy", PolicySpec::kind)
        })
        .collect();
    let policy_of = |d: &kiln_protocol::spec::DeckSpec| {
        spec.policies
            .get(&d.id)
            .or_else(|| spec.policies.get("default"))
            .cloned()
            .unwrap_or_default()
    };
    if kinds.contains("llm") {
        w.push("an LLM pilots some decisions: its answers vary from run to run, so the run isn't reproducible (its replays are), and each answer was a paid API request".into());
    }
    if kinds.contains("search") {
        w.push(format!(
            "pilots: {}. Search looks ahead with sampled games but is no expert either: results measure this play",
            kinds.iter().copied().collect::<Vec<_>>().join(", ")
        ));
        if !spec.open_decklists {
            w.push("search samples opponents' hidden cards from their actual decks, which assumes open decklists (set open_decklists: true to say so)".into());
        }
        if spec.decks.iter().any(
            |d| matches!(policy_of(d), PolicySpec::Search { budget, .. } if budget.ms.is_some()),
        ) {
            w.push("a search budget has an ms cap: how far it searches depends on the machine, so the run may not reproduce (ADR-0005)".into());
        }
    } else {
        w.push(format!(
            "pilots are baseline policies ({}): results measure this play, not expert play (try kind: search)",
            kinds.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    for c in configs {
        for p in &c.policies {
            if let Some(e) = p.errors.first() {
                w.push(playbook_error_warning(&c.config, p, e));
            }
        }
    }
    if spec.metrics.per_card.enabled {
        w.push("per-card statistics are correlational (long games see more cards; tutors bias what's seen): use mode: ab for causal answers".into());
    }
    if spec.seating == Seating::Fixed && spec.mode != Mode::OpeningHands {
        w.push("fixed seating: seat-order bias isn't balanced across decks".into());
    }
    // limits.max_turns counts game turns; each player gets a share of them.
    let players = match spec.mode {
        Mode::Goldfish => 1 + usize::from(spec.goldfish.clone().unwrap_or_default().opponents),
        _ => spec.decks.len(),
    }
    .max(1);
    for c in configs {
        if c.capped.rate >= 0.05 {
            w.push(format!(
                "{}: {:.1}% of games hit a limit and are left out of win rates; limits.max_turns {} counts game turns (about {} turns each with {players} players): raise it or check for stalls",
                c.config,
                c.capped.rate * 100.0,
                spec.limits.max_turns,
                spec.limits.max_turns / u32::try_from(players).unwrap_or(1)
            ));
        }
        if let Some(wr) = &c.win_rates {
            let widest = wr
                .decks
                .iter()
                .map(|d| (d.win.ci95[1] - d.win.ci95[0]) / 2.0)
                .fold(0.0, f64::max);
            if widest > 0.03 {
                w.push(format!(
                    "{}: few games: win-rate intervals are up to ±{:.1} pp (about 5,000 games give ±1.2 pp at 25%)",
                    c.config,
                    widest * 100.0
                ));
            }
            let mut overlaps = Vec::new();
            for (i, a) in wr.decks.iter().enumerate() {
                for b in &wr.decks[i + 1..] {
                    if a.win.ci95[0] <= b.win.ci95[1] && b.win.ci95[0] <= a.win.ci95[1] {
                        overlaps.push(format!("{}/{}", a.deck, b.deck));
                    }
                }
            }
            if !overlaps.is_empty() {
                w.push(format!(
                    "{}: can't rank these pairs, their intervals overlap: {}",
                    c.config,
                    overlaps.join(", ")
                ));
            }
        }
    }
    w
}

fn notable(configs: &[ConfigReport], mode: Mode) -> Vec<String> {
    let mut out = Vec::new();
    let Some(base) = configs.first() else {
        return out;
    };
    let overlap = |a: &Rate, b: &Rate| a.ci95[0] <= b.ci95[1] && b.ci95[0] <= a.ci95[1];
    let pod = if matches!(mode, Mode::Pod | Mode::Ab) {
        "pod"
    } else {
        ""
    };
    if let Some(x) = realism(base, pod).filter(|x| !x.in_range()) {
        let mut unlike = Vec::new();
        if !x.rounds_in_range {
            unlike.push(format!(
                "games run a median {} rounds (real pods mostly end in rounds {}–{})",
                x.rounds, REALISM_ROUNDS[0], REALISM_ROUNDS[1]
            ));
        }
        if !x.seat_edge {
            unlike.push(format!(
                "seat 1 wins {} vs seat 4 {}, no clear edge (real: {} vs {})",
                pct(x.seat_1.rate),
                pct(x.seat_4.rate),
                REALISM_SEAT_1,
                REALISM_SEAT_4
            ));
        }
        out.push(format!(
            "Unlike real cEDH: {}. The pilots likely decide these results more than the decks do (Validity & Caveats)",
            unlike.join("; ")
        ));
    }
    if let Some(wr) = &base.win_rates {
        // Goldfish seats hold one deck and passive players: no seat effect to show.
        if let (Some(first), Some(last)) = (wr.by_seat.first(), wr.by_seat.last())
            && wr.by_seat.len() > 1
            && mode != Mode::Goldfish
        {
            out.push(format!(
                "Seat 1 wins {:.1}% [{:.1}, {:.1}] vs seat {} {:.1}% [{:.1}, {:.1}]{}",
                first.rate * 100.0,
                first.ci95[0] * 100.0,
                first.ci95[1] * 100.0,
                wr.by_seat.len(),
                last.rate * 100.0,
                last.ci95[0] * 100.0,
                last.ci95[1] * 100.0,
                if overlap(first, last) {
                    ": the intervals overlap, no clear seat effect"
                } else {
                    ""
                }
            ));
        }
        let mut ranked: Vec<_> = wr.decks.iter().collect();
        ranked.sort_by(|a, b| b.win.rate.total_cmp(&a.win.rate));
        if let [best, second, ..] = ranked.as_slice() {
            out.push(format!(
                "Highest win rate: {} {:.1}% [{:.1}, {:.1}]{}",
                best.deck,
                best.win.rate * 100.0,
                best.win.ci95[0] * 100.0,
                best.win.ci95[1] * 100.0,
                if overlap(&best.win, &second.win) {
                    format!(
                        ", not clearly ahead of {} (the intervals overlap)",
                        second.deck
                    )
                } else {
                    String::new()
                }
            ));
        }
    }
    if let Some(gs) = &base.game_shape
        && let Some(fast) = gs
            .decks
            .iter()
            .filter_map(|d| d.win_turn.as_ref().map(|w| (d, w)))
            .min_by_key(|(_, w)| w.median)
    {
        out.push(format!(
            "{}: {} on its own turn {} [{}, {}] (p10 {}, p90 {})",
            if gs.decks.len() > 1 {
                "Fastest median win"
            } else {
                "Median win"
            },
            fast.0.deck,
            fast.1.median,
            fast.1.median_ci95[0],
            fast.1.median_ci95[1],
            fast.1.p10,
            fast.1.p90
        ));
    }
    out
}

fn next_hints(spec: &Spec, dir: &str, records: &[GameRecord]) -> Vec<String> {
    let mut out = vec![format!("kiln sim report {dir} --format detailed")];
    if !spec.metrics.per_card.enabled && spec.mode != Mode::OpeningHands {
        out.push(format!(
            "add `metrics: {{ per_card: {{ decks: [{}] }} }}` for card-level statistics",
            spec.decks.first().map_or("…", |d| d.id.as_str())
        ));
    }
    // By the winner's own turn; a win where the others decked themselves
    // shows little, so those come last.
    if let Some(fast) = records
        .iter()
        .filter(|r| r.outcome == Outcome::Win)
        .min_by_key(|r| {
            let own = r
                .winner
                .map_or(r.turns, |w| own_turn(r.turns, w, r.seats.len()));
            (r.win_type.as_deref() == Some("decking"), own, r.index)
        })
    {
        out.push(format!(
            "kiln game inspect {dir} {}  # the fastest win",
            fast.index
        ));
    }
    out
}

/// Builds the detailed report.
pub fn build(spec: &Spec, manifest: &RunManifest, records: &[GameRecord]) -> Report {
    build_controlled(spec, manifest, records, &super::control::NEVER)
        .expect("uncancelled report construction")
}

/// Checks between configuration-level calculations; a current statistical
/// calculation remains synchronous. The compatibility builder is uncancelled.
pub fn build_controlled(
    spec: &Spec,
    manifest: &RunManifest,
    records: &[GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Report, ExperimentError> {
    super::control::check(cancel)?;
    let mut names: Vec<&str> = Vec::new();
    for r in records {
        super::control::check(cancel)?;
        if !names.contains(&r.config.as_str()) {
            names.push(&r.config);
        }
    }
    // The base configuration first.
    names.sort_by_key(|n| (*n != kiln_protocol::record::BASE_CONFIG, *n));
    let opening = spec.mode == Mode::OpeningHands;
    let configs: Vec<ConfigReport> = names
        .iter()
        .filter(|_| !opening)
        .map(|name| {
            super::control::check(cancel)?;
            let mut mine = Vec::new();
            for r in records {
                super::control::check(cancel)?;
                if r.config == *name {
                    mine.push(r);
                }
            }
            let report =
                config_report(spec, name, &mine, cancel, ConfigurationSummaries::default())?;
            super::control::check(cancel)?;
            Ok(report)
        })
        .collect::<Result<_, ExperimentError>>()?;
    let dir = spec.outputs.dir.as_deref().unwrap_or_default();
    let parts = ReportParts {
        configs,
        next: next_hints(spec, dir, records),
        ab: if spec.mode == Mode::Ab {
            ab_report(spec, records, cancel)?
        } else {
            Vec::new()
        },
        opening_hands: if opening {
            opening_report(spec, records, cancel)?
        } else {
            Vec::new()
        },
    };
    let report = assemble(spec, manifest, parts);
    super::control::check(cancel)?;
    Ok(report)
}

struct ReportParts {
    configs: Vec<ConfigReport>,
    ab: Vec<AbComparison>,
    opening_hands: Vec<OpeningHandStats>,
    next: Vec<String>,
}
fn assemble(spec: &Spec, manifest: &RunManifest, parts: ReportParts) -> Report {
    let mut warnings = manifest.warnings.clone();
    warnings.extend(result_warnings(spec, manifest, &parts.configs));
    Report {
        report: REPORT_VERSION.into(),
        run_id: manifest.run.clone(),
        mode: serde_json::to_value(spec.mode)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        versions: Versions {
            engine: manifest.engine.clone(),
            card_db: manifest.card_db.clone(),
            cr: CR_VERSION.into(),
            spec_hash: manifest.spec_hash.clone(),
        },
        notable: notable(&parts.configs, spec.mode),
        next: parts.next,
        warnings,
        configs: parts.configs,
        ab: parts.ab,
        opening_hands: parts.opening_hands,
    }
}

/// The agent-facing summary of a report.
pub fn concise(r: &Report) -> ConciseReport {
    let mut win_rates = BTreeMap::new();
    let mut median_win_turn = BTreeMap::new();
    let mut win_types = BTreeMap::new();
    let mut keep_at_7 = BTreeMap::new();
    for c in &r.configs {
        if let Some(wr) = &c.win_rates {
            win_rates.insert(
                c.config.clone(),
                wr.decks
                    .iter()
                    .map(|d| ConciseWinRate {
                        deck: d.deck.clone(),
                        win_rate: d.win.rate,
                        ci95: d.win.ci95,
                        by_seat: d.by_seat.iter().map(|s| s.rate).collect(),
                    })
                    .collect(),
            );
        }
        if let Some(gs) = &c.game_shape {
            median_win_turn.insert(
                c.config.clone(),
                gs.decks
                    .iter()
                    .filter_map(|d| d.win_turn.as_ref().map(|w| (d.deck.clone(), w.median)))
                    .collect(),
            );
            win_types.insert(
                c.config.clone(),
                gs.decks
                    .iter()
                    .map(|d| {
                        (
                            d.deck.clone(),
                            d.win_types
                                .iter()
                                .map(|(t, x)| (t.clone(), x.rate))
                                .collect(),
                        )
                    })
                    .collect(),
            );
        }
        if c.config == kiln_protocol::record::BASE_CONFIG {
            for m in &c.mulligans {
                if let Some(k) = m.kept_at.first() {
                    keep_at_7.insert(m.deck.clone(), k.rate);
                }
            }
        }
    }
    ConciseReport {
        report: r.report.clone(),
        run_id: r.run_id.clone(),
        mode: r.mode.clone(),
        games: r.configs.iter().map(|c| c.games).sum::<u64>()
            + r.opening_hands.iter().map(|o| o.hands).sum::<u64>(),
        capped: r.configs.iter().map(|c| c.capped.k).sum(),
        versions: r.versions.clone(),
        warnings: r.warnings.clone(),
        win_rates,
        median_win_turn,
        win_types,
        keep_at_7,
        ab: r.ab.clone(),
        opening_hands: r.opening_hands.clone(),
        notable: r.notable.clone(),
        next: r.next.clone(),
    }
}

fn pct(x: f64) -> String {
    format!("{:.1}%", x * 100.0)
}

/// A human summary.
pub fn markdown(r: &Report) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# {} ({})\n", r.run_id, r.mode);
    let v = &r.versions;
    let _ = writeln!(
        s,
        "Engine {} · card DB {} · CR {} · spec {}\n",
        v.engine, v.card_db, v.cr, v.spec_hash
    );
    if !r.warnings.is_empty() {
        let _ = writeln!(s, "## Warnings");
        for w in &r.warnings {
            let _ = writeln!(s, "- {w}");
        }
        s.push('\n');
    }
    for c in &r.configs {
        let _ = writeln!(
            s,
            "## {} — {} games, capped {}, draws {}\n",
            c.config,
            c.games,
            pct(c.capped.rate),
            pct(c.draws.rate)
        );
        if let Some(wr) = &c.win_rates {
            let seats = wr.by_seat.len();
            let _ = write!(s, "| Deck | Win rate | 95% CI | vs 1/N |");
            for i in 1..=seats {
                let _ = write!(s, " Seat {i} |");
            }
            let _ = writeln!(s, "\n|---|---|---|---|{}", "---|".repeat(seats));
            for d in &wr.decks {
                let _ = write!(
                    s,
                    "| {} | {} | {}–{} | {:+.1} pp |",
                    d.deck,
                    pct(d.win.rate),
                    pct(d.win.ci95[0]),
                    pct(d.win.ci95[1]),
                    d.vs_baseline * 100.0
                );
                for x in &d.by_seat {
                    let _ = write!(s, " {} |", pct(x.rate));
                }
                s.push('\n');
            }
            let _ = write!(s, "| *all decks* | | | |");
            for x in &wr.by_seat {
                let _ = write!(s, " {} |", pct(x.rate));
            }
            s.push_str("\n\n");
        }
        if let Some(gs) = &c.game_shape {
            let _ = writeln!(
                s,
                "Game length: median {} turns (p10 {}, p90 {}), {} rounds.\n",
                gs.turns.median, gs.turns.p10, gs.turns.p90, gs.rounds.median
            );
            let _ = writeln!(
                s,
                "| Deck | Median win turn (its own) | 95% CI | Win types |\n|---|---|---|---|"
            );
            for d in &gs.decks {
                let types: Vec<String> = d
                    .win_types
                    .iter()
                    .map(|(t, x)| format!("{t} {}", pct(x.rate)))
                    .collect();
                match &d.win_turn {
                    Some(w) => {
                        let _ = writeln!(
                            s,
                            "| {} | {} | {}–{} | {} |",
                            d.deck,
                            w.median,
                            w.median_ci95[0],
                            w.median_ci95[1],
                            types.join(", ")
                        );
                    }
                    None => {
                        let _ = writeln!(s, "| {} | — | | no wins |", d.deck);
                    }
                }
            }
            s.push('\n');
        }
        if let Some(x) = realism(c, &r.mode) {
            let mark = |ok: bool| if ok { "in range" } else { "**out of range**" };
            let _ = writeln!(
                s,
                "| Realism | This run | Real cEDH | |\n|---|---|---|---|\n\
                 | Median game length | {} rounds | wins mostly in rounds {}–{} | {} |\n\
                 | Seat 1 vs seat 4 | {} [{}, {}] vs {} [{}, {}] | {} vs {} | {} |\n\
                 | Wins by life total | {} of wins | mostly combo (no published share) | |\n",
                x.rounds,
                REALISM_ROUNDS[0],
                REALISM_ROUNDS[1],
                mark(x.rounds_in_range),
                pct(x.seat_1.rate),
                pct(x.seat_1.ci95[0]),
                pct(x.seat_1.ci95[1]),
                pct(x.seat_4.rate),
                pct(x.seat_4.ci95[0]),
                pct(x.seat_4.ci95[1]),
                REALISM_SEAT_1,
                REALISM_SEAT_4,
                if x.seat_edge {
                    "in range"
                } else {
                    "**no clear seat-1 edge**"
                },
                pct(x.life_wins.rate),
            );
        }
        if c.policies.iter().any(|p| !p.counters.is_empty()) {
            let _ = writeln!(
                s,
                "| Deck | Policy | Playbook answered | Top tags |\n|---|---|---|---|"
            );
            for p in &c.policies {
                let mut tags: Vec<(&String, &u64)> = p
                    .counters
                    .iter()
                    .filter(|(k, _)| k.starts_with("tag:"))
                    .collect();
                tags.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
                let tags: Vec<String> = tags
                    .iter()
                    .take(4)
                    .map(|(k, n)| format!("{} ×{n}", k.trim_start_matches("tag:")))
                    .collect();
                let _ = writeln!(
                    s,
                    "| {} | {} | {} | {} |",
                    p.deck,
                    p.recipe,
                    p.playbook_share.map_or_else(|| "—".into(), pct),
                    tags.join(", ")
                );
            }
            s.push('\n');
        }
        if let Some(pc) = &c.per_card {
            for d in &pc.decks {
                let _ = writeln!(
                    s,
                    "Per card for {} ({} games; correlational). Most seen:\n\n| Card | Seen | Cast when seen | GIH WR | IWD | q |\n|---|---|---|---|---|---|",
                    d.deck, d.games
                );
                for card in d.cards.iter().take(15) {
                    let _ = writeln!(
                        s,
                        "| {} | {} | {} | {} | {} | {} |",
                        card.name,
                        pct(card.seen.rate),
                        pct(card.cast.rate),
                        card.gih_wr
                            .as_ref()
                            .map_or_else(|| "—".into(), |x| pct(x.rate)),
                        card.iwd
                            .map_or_else(|| "—".into(), |x| format!("{:+.1} pp", x * 100.0)),
                        card.iwd_q.map_or_else(|| "—".into(), |x| format!("{x:.3}"))
                    );
                }
                s.push('\n');
            }
        }
        if let Some(i) = &c.interaction {
            let _ = writeln!(
                s,
                "| Deck | Counterspells cast / game | Its spells countered / game | Opponents' permanents targeted / game |\n|---|---|---|---|"
            );
            for (d, x) in i {
                let _ = writeln!(
                    s,
                    "| {d} | {:.2} | {:.2} | {:.2} |",
                    x.counterspells_cast_per_game,
                    x.spells_countered_per_game,
                    x.removal_targets_per_game
                );
            }
            s.push('\n');
        }
        if let Some(m) = &c.mana {
            let _ = writeln!(
                s,
                "| Deck | Lands / game | Mana produced / game | Missed land drops (first 5 turns) |\n|---|---|---|---|"
            );
            for (d, x) in m {
                let _ = writeln!(
                    s,
                    "| {d} | {:.2} | {:.1} | {} |",
                    x.lands_played_per_game,
                    x.mana_produced_per_game,
                    pct(x.missed_land_drops.rate)
                );
            }
            s.push('\n');
        }
        if !c.mulligans.is_empty() {
            let _ = writeln!(
                s,
                "| Deck | Kept at 7 | Win rate after 0 / 1 / 2 mulligans |\n|---|---|---|"
            );
            for m in &c.mulligans {
                let by: Vec<String> = m
                    .win_rate_by_mulligans
                    .iter()
                    .take(3)
                    .map(|x| format!("{} (n={})", pct(x.rate), x.n))
                    .collect();
                let _ = writeln!(
                    s,
                    "| {} | {} | {} |",
                    m.deck,
                    m.kept_at
                        .first()
                        .map_or_else(|| "—".into(), |k| pct(k.rate)),
                    by.join(" / ")
                );
            }
            s.push('\n');
        }
    }
    for a in &r.ab {
        let _ = writeln!(
            s,
            "A/B {} vs {}: {} → {} ({:+.1} pp, 95% CI {:+.1} to {:+.1}; {} paired games)\n",
            a.variant,
            a.base_deck,
            pct(a.base.rate),
            pct(a.variant_rate.rate),
            a.difference * 100.0,
            a.difference_ci95[0] * 100.0,
            a.difference_ci95[1] * 100.0,
            a.paired_games
        );
    }
    for o in &r.opening_hands {
        let _ = writeln!(s, "Opening hands for {} ({} hands):", o.deck, o.hands);
        for (i, k) in o.kept_at.iter().enumerate() {
            let _ = writeln!(
                s,
                "- kept after {i} mulligan(s), {} cards: {}",
                o.hand_sizes.get(i).copied().unwrap_or(0),
                pct(k.rate)
            );
        }
        for (f, x) in &o.features {
            let _ = writeln!(s, "- {f}: {} of kept hands", pct(x.rate));
        }
        s.push('\n');
    }
    if !r.notable.is_empty() {
        let _ = writeln!(s, "## Notable");
        for n in &r.notable {
            let _ = writeln!(s, "- {n}");
        }
        s.push('\n');
    }
    let _ = writeln!(s, "## Next");
    for n in &r.next {
        if n.starts_with("kiln ") {
            let _ = writeln!(s, "- `{n}`");
        } else {
            let _ = writeln!(s, "- {n}");
        }
    }
    s
}

/// Rebuilds a run's report from its directory and writes `report.json`,
/// `report.md` (and `games.csv` for `outputs.tables: csv`).
pub fn write_report(dir: &Path) -> Result<Report, ExperimentError> {
    write_report_controlled(dir, &super::control::NEVER)
}

pub fn write_report_controlled(
    dir: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Report, ExperimentError> {
    use std::io::Read;
    super::control::check(cancel)?;
    let spec_path = dir.join(store::SPEC);
    let spec_file = std::fs::File::open(&spec_path)
        .map_err(|e| ExperimentError::Run(format!("{}: {e}", spec_path.display())))?;
    let mut text = String::new();
    super::control::Reader(spec_file, cancel)
        .read_to_string(&mut text)
        .map_err(|e| ExperimentError::Run(format!("{}: {e}", spec_path.display())))?;
    let spec = kiln_protocol::parse_spec(&text)?;
    let manifest = store::read_manifest(dir)?;
    super::control::check(cancel)?;
    let records = store::read_records_controlled(dir, cancel)?;
    let report = build_controlled(&spec, &manifest, &records, cancel)?;
    write_report_artifacts(dir, &report, cancel)?;
    if spec.outputs.tables == kiln_protocol::spec::TableFormat::Csv {
        let path = dir.join("games.csv");
        let file = std::fs::File::create(&path)
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
        games_csv(&records, super::control::Writer(file, cancel))
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
    }
    super::control::check(cancel)?;
    Ok(report)
}

/// Write the same JSON/Markdown representation for either in-memory or
/// partitioned calculation. CSV is a separate streamed record projection.
pub fn write_report_artifacts(
    dir: &Path,
    report: &Report,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(), ExperimentError> {
    write_report_artifacts_checked(dir, report, cancel, || Ok(()))
}

/// The caller may check resources while serialized output is written. Checks
/// occur before writing, at roughly 1 MiB intervals and when flushing; they are
/// cooperative checks, not a reservation or a hard write-size/latency bound.
pub fn write_report_artifacts_checked(
    dir: &Path,
    report: &Report,
    cancel: &std::sync::atomic::AtomicBool,
    mut checkpoint: impl FnMut() -> Result<(), ExperimentError>,
) -> Result<(), ExperimentError> {
    use std::io::Write;
    super::control::check(cancel)?;
    checkpoint()?;
    let path = dir.join("report.json");
    {
        let file = std::fs::File::create(&path)
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
        let mut output = super::control::CheckpointWriter::new(
            super::control::Writer(std::io::BufWriter::new(file), cancel),
            &mut checkpoint,
        );
        serde_json::to_writer_pretty(&mut output, report)
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
        output
            .write_all(b"\n")
            .and_then(|()| output.flush())
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
    }
    super::control::check(cancel)?;
    checkpoint()?;
    let path = dir.join("report.md");
    let body = markdown(report);
    super::control::check(cancel)?;
    checkpoint()?;
    {
        let file = std::fs::File::create(&path)
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
        let mut output = super::control::CheckpointWriter::new(
            super::control::Writer(file, cancel),
            &mut checkpoint,
        );
        for bytes in body.as_bytes().chunks(64 * 1024) {
            output
                .write_all(bytes)
                .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
        }
        output
            .flush()
            .map_err(|e| ExperimentError::Run(format!("{}: {e}", path.display())))?;
    }
    super::control::check(cancel)
}

/// The games table as CSV (seats joined with `|`).
fn games_csv(records: &[GameRecord], output: impl std::io::Write) -> Result<(), csv::Error> {
    let mut writer = GameCsvWriter::new(output)?;
    for record in records {
        writer.write_game(record)?;
    }
    writer.finish()?;
    Ok(())
}

/// Stream the existing CSV schema without retaining a run's records.
#[derive(Debug)]
pub struct GameCsvWriter<W: std::io::Write> {
    writer: csv::Writer<W>,
}
impl<W: std::io::Write> GameCsvWriter<W> {
    pub fn new(output: W) -> std::io::Result<Self> {
        let mut writer = csv::WriterBuilder::new()
            .terminator(csv::Terminator::Any(b'\n'))
            .from_writer(output);
        writer
            .write_record([
                "config",
                "index",
                "seed",
                "seats",
                "outcome",
                "winner",
                "winner_deck",
                "win_type",
                "turns",
                "mulligans",
                "first_out",
                "decisions",
                "capped",
            ])
            .map_err(csv_io)?;
        Ok(Self { writer })
    }
    pub fn write_game(&mut self, r: &GameRecord) -> std::io::Result<()> {
        let winner_deck = r.winner.map(|w| r.seats[w].clone()).unwrap_or_default();
        let first_out = r
            .eliminations
            .first()
            .map(|e| r.seats[e.seat].clone())
            .unwrap_or_default();
        self.writer
            .write_record([
                r.config.clone(),
                r.index.to_string(),
                r.seed.to_string(),
                r.seats.join("|"),
                format!("{:?}", r.outcome),
                r.winner.map(|w| w.to_string()).unwrap_or_default(),
                winner_deck,
                r.win_type.clone().unwrap_or_default(),
                r.turns.to_string(),
                r.mulligans
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join("|"),
                first_out,
                r.decisions.to_string(),
                r.capped.clone().unwrap_or_default(),
            ])
            .map_err(csv_io)?;
        Ok(())
    }
    pub fn finish(mut self) -> std::io::Result<()> {
        self.writer.flush()?;
        Ok(())
    }
}

fn csv_io(error: csv::Error) -> std::io::Error {
    let message = error.to_string();
    match error.into_kind() {
        csv::ErrorKind::Io(error) => error,
        _ => std::io::Error::new(std::io::ErrorKind::InvalidData, message),
    }
}

// ---- per_card, interaction, mana, A/B, opening hands (M7 7.4) -------------

#[derive(Debug, Default)]
struct CardAcc {
    seen: u64,
    seen_wins: u64,
    oh: u64,
    oh_wins: u64,
    cast: u64,
    cast_wins: u64,
    cast_turns: Distribution,
}

fn per_card_report(
    spec: &Spec,
    config: &str,
    records: &[&GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<PerCardReport, ExperimentError> {
    let mut accumulator = PerCardAccumulator::new(spec, config);
    for record in records {
        accumulator.observe(record, cancel)?;
    }
    accumulator.finish(cancel)
}

fn per_game(total: u64, games: u64) -> f64 {
    r4(total as f64 / games.max(1) as f64)
}

fn interaction_report(spec: &Spec, records: &[&GameRecord]) -> BTreeMap<String, InteractionStats> {
    deck_order(spec, records)
        .into_iter()
        .map(|d| {
            let (mut games, mut c, mut x, mut t) = (0u64, 0u64, 0u64, 0u64);
            for r in records {
                if let (Some(seat), Some(v)) =
                    (r.seats.iter().position(|s| *s == d), r.interaction.as_ref())
                {
                    games += 1;
                    c += u64::from(v[seat].counterspells);
                    x += u64::from(v[seat].countered);
                    t += u64::from(v[seat].targeted_opponents);
                }
            }
            (
                d,
                InteractionStats {
                    counterspells_cast_per_game: per_game(c, games),
                    spells_countered_per_game: per_game(x, games),
                    removal_targets_per_game: per_game(t, games),
                },
            )
        })
        .collect()
}

fn mana_report(spec: &Spec, records: &[&GameRecord]) -> BTreeMap<String, ManaStats> {
    deck_order(spec, records)
        .into_iter()
        .map(|d| {
            let (mut games, mut lands, mut mana, mut early, mut missed) =
                (0u64, 0u64, 0u64, 0u64, 0u64);
            for r in records {
                if let (Some(seat), Some(v)) =
                    (r.seats.iter().position(|s| *s == d), r.mana.as_ref())
                {
                    games += 1;
                    lands += u64::from(v[seat].lands_played);
                    mana += u64::from(v[seat].mana_produced);
                    early += u64::from(v[seat].early_turns);
                    missed += u64::from(v[seat].missed_land_drops);
                }
            }
            (
                d,
                ManaStats {
                    lands_played_per_game: per_game(lands, games),
                    mana_produced_per_game: per_game(mana, games),
                    missed_land_drops: rate(missed, early),
                },
            )
        })
        .collect()
}

/// mode: ab — each variant against its base deck on the same seeds.
fn ab_report(
    spec: &Spec,
    records: &[GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<AbComparison>, ExperimentError> {
    super::control::check(cancel)?;
    let base: BTreeMap<u64, &GameRecord> = records
        .iter()
        .filter(|r| r.config == kiln_protocol::record::BASE_CONFIG)
        .map(|r| (r.index, r))
        .collect();
    spec.variants
        .iter()
        .map(|(name, v)| {
            super::control::check(cancel)?;
            let won = |r: &GameRecord, deck: &str| r.winner.is_some_and(|w| r.seats[w] == deck);
            let mut outcomes = PairedOutcomeAccumulator::default();
            for r in records.iter().filter(|r| r.config == *name) {
                super::control::check(cancel)?;
                let Some(b) = base.get(&r.index) else {
                    continue;
                };
                if r.outcome == Outcome::Capped || b.outcome == Outcome::Capped {
                    continue;
                }
                let (wb, wv) = (won(b, &v.base), won(r, name));
                outcomes.observe(wb, wv)?;
            }
            outcomes.finish(spec, name, &v.base, cancel)
        })
        .collect()
}

/// Summarize original ordered paired differences without changing bootstrap
/// draw order. Callers retain the difference vector, not whole paired records.
pub fn paired_comparison(
    spec: &Spec,
    name: &str,
    base: &str,
    base_wins: u64,
    variant_wins: u64,
    diffs: &[i32],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<AbComparison, ExperimentError> {
    paired_comparison_indexed(
        spec,
        name,
        base,
        base_wins,
        variant_wins,
        diffs.len(),
        |index| diffs[index],
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn paired_comparison_indexed(
    spec: &Spec,
    name: &str,
    base: &str,
    base_wins: u64,
    variant_wins: u64,
    length: usize,
    at: impl Fn(usize) -> i32,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<AbComparison, ExperimentError> {
    super::control::check(cancel)?;
    let n = length as u64;
    if base_wins > n || variant_wins > n {
        return Err(ExperimentError::Run(
            "paired wins exceed observations".into(),
        ));
    }
    let mut sum = 0i128;
    for index in 0..length {
        let difference = at(index);
        if index.is_multiple_of(128) {
            super::control::check(cancel)?;
        }
        if !(-1..=1).contains(&difference) {
            return Err(ExperimentError::Run(
                "paired difference is outside the outcome domain".into(),
            ));
        }
        sum += i128::from(difference);
    }
    if sum != i128::from(variant_wins) - i128::from(base_wins) {
        return Err(ExperimentError::Run(
            "paired counts differ from their ordered differences".into(),
        ));
    }
    let (lo, hi) = super::stats::paired_mean_ci_indexed_controlled(
        length,
        at,
        label_seed(spec.seed, name),
        cancel,
    )?;
    Ok(AbComparison {
        variant: name.into(),
        base_deck: base.into(),
        paired_games: n,
        base: rate(base_wins, n),
        variant_rate: rate(variant_wins, n),
        difference: r4((variant_wins as f64 - base_wins as f64) / n.max(1) as f64),
        difference_ci95: [r4(lo), r4(hi)],
    })
}

/// mode: opening_hands — keep rates and feature rates per deck.
fn opening_report(
    spec: &Spec,
    records: &[GameRecord],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<OpeningHandStats>, ExperimentError> {
    spec.decks
        .iter()
        .map(|deck| {
            super::control::check(cancel)?;
            let mut accumulator = OpeningHandAccumulator::new(spec, &deck.id)?;
            for (index, record) in records.iter().enumerate() {
                if index.is_multiple_of(128) {
                    super::control::check(cancel)?;
                }
                if record.config == deck.id {
                    accumulator.observe(record, cancel)?;
                }
            }
            accumulator.finish(cancel)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist(median: u32) -> Dist {
        Dist {
            n: 100,
            mean: f64::from(median),
            median,
            median_ci95: [median, median],
            p10: median,
            p90: median,
        }
    }

    /// A four-seat configuration whose seats won `seats` of 400 games and
    /// whose one deck won `life` of its 100 wins by life total.
    fn pod(rounds: u32, seats: [u64; 4], life: u64) -> ConfigReport {
        let mut win_types = BTreeMap::new();
        win_types.insert("life".to_owned(), rate(life, 100));
        win_types.insert("alt_win".to_owned(), rate(100 - life, 100));
        ConfigReport {
            config: "base".into(),
            games: 400,
            capped: rate(0, 400),
            draws: rate(0, 400),
            win_rates: Some(WinRates {
                decks: Vec::new(),
                by_seat: seats.iter().map(|k| rate(*k, 400)).collect(),
                head_to_head: BTreeMap::new(),
            }),
            game_shape: Some(GameShape {
                turns: dist(rounds * 4),
                rounds: dist(rounds),
                decks: vec![DeckShape {
                    deck: "a".into(),
                    win_turn: Some(dist(rounds)),
                    win_types,
                    loss_turn: None,
                }],
            }),
            mulligans: Vec::new(),
            decision_stats: None,
            per_card: None,
            interaction: None,
            mana: None,
            timing: None,
            policies: Vec::new(),
        }
    }

    #[test]
    fn long_even_pods_are_out_of_range() {
        // runs/m6-ab: 12 rounds, seat 1 23.2% and seat 4 24.5% of 400 games.
        let base = pod(12, [93, 87, 122, 98], 90);
        let x = realism(&base, "pod").unwrap_or_else(|| panic!("applies"));
        assert!(!x.rounds_in_range && !x.seat_edge && !x.in_range());
        assert_eq!((x.life_wins.k, x.life_wins.n), (90, 100));
        assert!(notable(&[base], Mode::Pod)[0].starts_with("Unlike real cEDH"));
    }

    #[test]
    fn short_pods_with_a_seat_1_edge_are_in_range() {
        let base = pod(5, [150, 110, 80, 50], 30);
        assert!(realism(&base, "ab").is_some_and(|x| x.in_range()));
        assert!(realism(&base, "goldfish").is_none());
        assert!(!notable(&[base], Mode::Pod)[0].starts_with("Unlike"));
    }

    #[test]
    fn playbook_errors_above_one_per_thousand_invalidate_a_configuration() {
        let policy = |errors: u64| kiln_protocol::report::DeckPolicy {
            deck: "najeela".into(),
            recipe: "playbook(najeela.rhai) → greedy".into(),
            counters: [
                ("playbook:answered".to_owned(), 1_000),
                ("fallback:answered".to_owned(), 9_000),
                ("playbook:errors".to_owned(), errors),
            ]
            .into_iter()
            .collect(),
            playbook_share: None,
            errors: vec!["priority: boom".into()],
        };
        let w = playbook_error_warning("base", &policy(150), "priority: boom");
        assert!(w.starts_with("base: invalid for najeela"), "{w}");
        assert!(w.contains("(15.0 per 1,000 decisions"), "{w}");
        let w = playbook_error_warning("base", &policy(5), "priority: boom");
        assert!(w.starts_with("base: najeela's playbook raised 5"), "{w}");
        assert!(w.contains("(0.5 per 1,000 decisions)"), "{w}");
    }
}
