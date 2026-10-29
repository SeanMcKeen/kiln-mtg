//! `kiln dev audit`: plays a spec's games and judges every decision its
//! policies make with `kiln_policy::sense` (dry runs included): how often
//! does each deck's pilot take a folly — self-harm, an ability that does
//! nothing, protection with nothing to protect against? `--no-sense` plays
//! with the policies ignoring sense, the same judge counting: the baseline.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use kiln_engine::rng::splitmix64;
use kiln_engine::{Action, DecisionKind, Game, GameResult};
use kiln_policy::sense::{self, Depth, Folly};
use kiln_sim::experiment::Experiment;
use kiln_types::PlayerId;

use crate::{DbArgs, card_library};

fn seat(p: usize) -> PlayerId {
    PlayerId(u8::try_from(p).unwrap_or(u8::MAX))
}

pub fn audit(spec: &Path, games: u64, no_sense: bool, db: &DbArgs) -> Result<ExitCode> {
    let text =
        std::fs::read_to_string(spec).map_err(|e| anyhow!("reading {}: {e}", spec.display()))?;
    let (db, _) = db.load()?;
    let lib = card_library(&db)?;
    let dir = spec.parent().unwrap_or(Path::new("."));
    let exp = Experiment::from_text(&text, dir, &db, &lib).map_err(|e| anyhow!("{e}"))?;
    sense::set_policies_use_sense(!no_sense);
    let config = exp
        .configs()
        .first()
        .ok_or_else(|| anyhow!("the spec has no configuration"))?;
    // deck → (decisions judged, follies by kind, wins, games)
    let mut decisions: BTreeMap<String, u64> = BTreeMap::new();
    let mut follies: BTreeMap<String, BTreeMap<Folly, u64>> = BTreeMap::new();
    let mut wins: BTreeMap<String, u64> = BTreeMap::new();
    let mut turns = 0u64;
    // (folly, option label) → count: what the follies were.
    let mut examples: BTreeMap<(Folly, String), u64> = BTreeMap::new();
    for index in 0..games {
        let (setup, seats) = exp.setup(config, index);
        let decks: Vec<String> = seats.iter().map(|d| exp.deck_id(*d).to_owned()).collect();
        let mut game = Game::new(Arc::clone(exp.pool()), &setup).map_err(|e| anyhow!("{e}"))?;
        let mut policies = exp.policies(&seats);
        for (i, p) in policies.iter_mut().enumerate() {
            p.begin_game(seat(i), splitmix64(setup.seed ^ (i as u64 + 1)));
        }
        let mut steps = 0u32;
        while let Some(d) = game.pending().cloned() {
            steps += 1;
            if steps > 300_000 {
                break;
            }
            let count = d.option_count();
            if count < 2 {
                game.apply_option(0).map_err(|e| anyhow!("{e}"))?;
                continue;
            }
            let who = game.decider_for(d.player);
            let view = game.view(who);
            let choice = policies[who.0 as usize].decide(&view, &d);
            let choice = choice.min(u32::try_from(count - 1).unwrap_or(0));
            let i = choice as usize;
            let folly = match &d.kind {
                DecisionKind::Priority { actions } => actions.get(i).and_then(|a| match a {
                    Action::Pass | Action::PlayLand(_) | Action::ActivateMana { .. } => None,
                    a => sense::action_folly(&view, &d, i, a, Depth::DryRun),
                }),
                DecisionKind::ChooseTarget { .. } | DecisionKind::DeclareAttacker { .. } => {
                    sense::judge(&view, &d, Depth::Text)
                        .get(i)
                        .copied()
                        .flatten()
                }
                _ => None,
            };
            let deck = decks.get(who.0 as usize).cloned().unwrap_or_default();
            *decisions.entry(deck.clone()).or_default() += 1;
            if let Some(f) = folly {
                *follies
                    .entry(deck.clone())
                    .or_default()
                    .entry(f)
                    .or_default() += 1;
                let label = view.option_label(i).unwrap_or_default();
                *examples.entry((f, format!("{deck}: {label}"))).or_default() += 1;
            }
            game.apply_option(choice).map_err(|e| anyhow!("{e}"))?;
        }
        turns += u64::from(game.turn().number);
        if let Some(GameResult::Win { player, .. }) = game.result() {
            *wins.entry(decks[player.0 as usize].clone()).or_default() += 1;
        }
    }
    println!(
        "# Decision audit: {games} games of {} ({}), {:.1} turns/game",
        exp.resolved.spec.name,
        if no_sense {
            "policies ignore sense"
        } else {
            "policies use sense"
        },
        turns as f64 / games.max(1) as f64
    );
    println!();
    println!("| Deck | Decisions | Follies | per 1,000 | Wins | Kinds |");
    println!("|---|---|---|---|---|---|");
    let mut all = (0u64, 0u64);
    for (deck, n) in &decisions {
        let f = follies.get(deck);
        let total: u64 = f.map_or(0, |m| m.values().sum());
        all.0 += n;
        all.1 += total;
        let kinds: Vec<String> = f
            .map(|m| m.iter().map(|(k, c)| format!("{} {c}", k.name())).collect())
            .unwrap_or_default();
        println!(
            "| {deck} | {n} | {total} | {:.1} | {} | {} |",
            total as f64 * 1000.0 / (*n).max(1) as f64,
            wins.get(deck).copied().unwrap_or(0),
            kinds.join(", ")
        );
    }
    println!(
        "| all | {} | {} | {:.1} | | |",
        all.0,
        all.1,
        all.1 as f64 * 1000.0 / all.0.max(1) as f64
    );
    let mut top: Vec<(&(Folly, String), &u64)> = examples.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    println!();
    println!("Most frequent follies:");
    for ((f, label), n) in top.into_iter().take(25) {
        println!("- {n} × {} — {label}", f.name());
    }
    Ok(ExitCode::SUCCESS)
}
