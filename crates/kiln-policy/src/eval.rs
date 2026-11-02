//! A static evaluation of a position, in thousandths of a win (M9 plan S5):
//! search scores truncated playouts with it, and greedy compares the
//! outcomes of a choice (an X, one more Ad Nauseam reveal) with it.
//!
//! All integer arithmetic (ADR-0005).

use kiln_engine::{Game, GameResult, ZoneId};
use kiln_types::{CardType, PlayerId};

/// The value of a win, in thousandths.
pub const WIN: i64 = 1000;
/// Unfinished positions score in [`HEURISTIC_FLOOR`, `HEURISTIC_FLOOR + HEURISTIC_RANGE`].
pub const HEURISTIC_FLOOR: i64 = 50;
pub const HEURISTIC_RANGE: i64 = 750;

fn seat(p: usize) -> PlayerId {
    PlayerId(u8::try_from(p).unwrap_or(u8::MAX))
}

/// `me`'s value of `game` with no time taken: a win is 1000, a loss 0, a
/// draw an equal share. Otherwise `me`'s share of the living players'
/// scores, where a score adds life (up to twice the starting 40), cards in
/// hand, lands, other permanents and creature power, less poison; scaled
/// into 50–800 so that every win beats every unfinished position.
pub fn evaluate(game: &Game, me: PlayerId) -> i64 {
    match game.result() {
        Some(GameResult::Win { player, .. }) => return if *player == me { WIN } else { 0 },
        Some(GameResult::Draw { .. }) => {
            let alive = (0..game.player_count())
                .filter(|p| game.player_state(seat(*p)).in_game())
                .count()
                .max(1);
            return WIN / i64::try_from(alive).unwrap_or(1);
        }
        _ => {}
    }
    if !game.player_state(me).in_game() {
        return 0;
    }
    let n = game.player_count();
    let mut scores = vec![0i64; n];
    for (p, s) in scores.iter_mut().enumerate() {
        let pl = game.player_state(seat(p));
        if !pl.in_game() {
            continue;
        }
        *s = 10 * pl.life.clamp(0, 80) + 60 * i64::try_from(pl.hand.len()).unwrap_or(0)
            - 100 * i64::from(pl.poison);
    }
    let view = game.view(me);
    for id in game.objects_in(ZoneId::Battlefield) {
        let Some(o) = view.object(id) else { continue };
        let p = o.controller.0 as usize;
        if p >= n || !game.player_state(o.controller).in_game() {
            continue;
        }
        let def = view.definition(o.def);
        scores[p] += if def.is(CardType::Land) {
            80
        } else if def.is(CardType::Creature) {
            40 + 20 * i64::from(o.power.unwrap_or(0).max(0))
        } else {
            50
        };
    }
    let total: i64 = scores.iter().map(|s| (*s).max(1)).sum();
    HEURISTIC_FLOOR + HEURISTIC_RANGE * scores[me.0 as usize].max(1) / total.max(1)
}
