//! Standalone, synthetic engine/archive measurement. No providers or card DB.
//! Usage: history_profile buffered|archived TURN_LIMIT [DECK_SIZE]
//! Measure separate release processes with the platform's peak-RSS tool.
use kiln_engine::{CardPool, Game, GameRules, GameSetup, decks::test_deck, history::EventArchive};
use kiln_runtime::{Workspace, artifacts::EventSpool};
use std::{
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if !(2..=3).contains(&arguments.len())
        || !matches!(arguments[0].as_str(), "buffered" | "archived")
    {
        return Err("usage: history_profile buffered|archived TURN_LIMIT [DECK_SIZE]".into());
    }
    let archived = arguments[0] == "archived";
    let turns: u32 = arguments[1].parse()?;
    let deck_size: usize = arguments.get(2).map_or(Ok(5000), |value| value.parse())?;
    if turns == 0 || turns > 100_000 || !(60..=100_000).contains(&deck_size) {
        return Err("turn limit must be 1..100000 and deck size 60..100000".into());
    }
    let started = Instant::now();
    let directory = tempfile::tempdir()?;
    let workspace = Workspace::open(directory.path())?;
    let spool = archived
        .then(|| EventSpool::create(&workspace))
        .transpose()?;
    let pool = Arc::new(CardPool::test_set());
    let setup = GameSetup {
        rules: GameRules {
            log_events: true,
            turn_limit: Some(turns),
            ..Default::default()
        },
        decks: (0..4)
            .map(|seat| test_deck(&pool, seat, deck_size))
            .collect(),
        seed: 104,
        first_player: None,
        commanders: Vec::new(),
    };
    let mut game = Game::new(pool, &setup)?;
    let mut choices = 0u64;
    let mut released = 0u64;
    let mut peak_retained = game.retained_events().len();
    let mut archive_time = Duration::ZERO;
    while !game.is_over() {
        if choices >= 10_000_000 {
            return Err("measurement decision limit exceeded".into());
        }
        // A fixed passive choice is deterministic and has no policy overhead.
        game.apply_option(0)?;
        choices += 1;
        peak_retained = peak_retained.max(game.retained_events().len());
        if let Some(spool) = &spool
            && game.retained_events().len() >= 4096
        {
            let start = Instant::now();
            let range = game.retained_event_range();
            spool.append(range.start, game.retained_events())?;
            let archive: Arc<dyn EventArchive> = spool.clone();
            game.archive_events_through(range.end, archive)?;
            archive_time += start.elapsed();
            released = range.end;
        }
    }
    println!(
        "{}",
        serde_json::json!({
            "format": "kiln-history-profile/1",
            "scope": "synthetic_engine_archive_boundary_only",
            "build_profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "mode": arguments[0], "seed": setup.seed, "players": 4,
            "requested_turn_limit": turns, "deck_size": deck_size,
            "final_turn": game.turn().number, "decisions": choices,
            "events": game.logged_event_count(), "released_events": released,
            "peak_retained_event_rows": peak_retained,
            "final_hash": format!("{:016x}", game.state_hash()),
            "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
            "archive_append_release_ms": archive_time.as_secs_f64() * 1000.0,
            "warning": "Does not measure managed capture/facts/reports, seat privacy, live observers or native GUI. Peak RSS must be measured by the parent process."
        })
    );
    Ok(())
}
