//! Exact indexed rate observations. Uses the legacy Wilson/rounding functions;
//! counts matching games without retaining their records or invoking policies.
use super::*;
use kiln_protocol::{Outcome, Spec, spec::Mode};
use kiln_sim::experiment::{
    OPPONENT,
    stats::{r4, wilson},
};
use rusqlite::Transaction;

pub(super) fn chart(
    tx: &Transaction<'_>,
    params: &ChartQueryParams,
    spec: &Spec,
    mut result: ChartView,
) -> Result<ChartView> {
    result.unit = "win_probability".into();
    result.method =
        "exact non-capped played observations; Wilson 95% interval; legacy four-decimal rounding"
            .into();
    result.warnings.push("Draws and goldfish losses are included in denominators. Cap exclusion conditions the estimate; it is not an unbiased real-game win-rate claim. Drilldowns show denominator games, including losses.".into());
    let filters = &params.filters;
    if !filters.outcomes.is_empty()
        || filters.winner_deck.is_some()
        || filters.min_turn.is_some()
        || filters.max_turn.is_some()
        || filters.winner_own_turn.is_some()
    {
        result.warnings.push("Rate is conditional on the selected game filters; it does not replace the saved headline report estimate.".into());
    }
    if spec.mode == Mode::OpeningHands {
        result.availability = ChartAvailability::NotApplicable;
        return Ok(result);
    }
    if !spec.metrics.win_rates {
        result.availability = ChartAvailability::NotRecorded;
        return Ok(result);
    }
    let config = result.config_id.to_string();
    let run = filters.run_id.to_string();
    let outcomes = serde_json::to_string(&filters.outcomes)?;
    let bind = params![
        run,
        config,
        outcomes,
        filters.winner_deck,
        filters.min_turn,
        filters.max_turn,
        filters.winner_own_turn,
        filters.participant_deck,
        filters.participant_seat
    ];
    let where_sql = games_where();
    result.sample_count = U64(tx.query_row(
        &format!(
            "SELECT COUNT(*) FROM games WHERE {where_sql} AND outcome IN ('win','draw','lost')"
        ),
        bind,
        |r| r.get(0),
    )?);
    let exposures = match params.chart_id {
        ChartId::DeckWinRate => {
            "SELECT DISTINCT config,gameidx,outcome,winner,seat.value AS deck FROM filtered,json_each(filtered.view,'$.seats') seat WHERE seat.value<>?10 AND (?8 IS NULL OR seat.value=?8) AND (?9 IS NULL OR CAST(seat.key AS INTEGER)+1=?9)"
        }
        ChartId::SeatWinRate => {
            "SELECT gameidx,outcome,json_extract(filtered.view,'$.winner') AS winner_seat,seat.value AS deck,CAST(seat.key AS INTEGER)+1 AS seat_number FROM filtered,json_each(filtered.view,'$.seats') seat WHERE seat.value<>?10 AND (?8 IS NULL OR seat.value=?8) AND (?9 IS NULL OR CAST(seat.key AS INTEGER)+1=?9)"
        }
        _ => return Err(invalid("not a rate chart")),
    };
    let grouped = match params.chart_id {
        ChartId::DeckWinRate => {
            "SELECT deck,NULL,SUM(CASE WHEN outcome='win' AND winner=deck THEN 1 ELSE 0 END),SUM(CASE WHEN outcome IN ('win','draw','lost') THEN 1 ELSE 0 END) FROM exposures GROUP BY deck ORDER BY deck COLLATE BINARY LIMIT 501"
        }
        ChartId::SeatWinRate => {
            "SELECT deck,seat_number,SUM(CASE WHEN outcome='win' AND winner_seat=seat_number-1 THEN 1 ELSE 0 END),SUM(CASE WHEN outcome IN ('win','draw','lost') THEN 1 ELSE 0 END) FROM exposures GROUP BY deck,seat_number ORDER BY deck COLLATE BINARY,seat_number LIMIT 501"
        }
        _ => return Err(invalid("not a rate chart")),
    };
    let sql = format!(
        "WITH filtered AS (SELECT * FROM games WHERE {where_sql}),exposures AS ({exposures}) {grouped}"
    );
    let mut statement = tx.prepare(&sql)?;
    let rows = statement
        .query_map(
            params![
                run,
                config,
                outcomes,
                filters.winner_deck,
                filters.min_turn,
                filters.max_turn,
                filters.winner_own_turn,
                filters.participant_deck,
                filters.participant_seat,
                OPPONENT
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<u32>>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, u64>(3)?,
                ))
            },
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if rows.len() > 500 {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "more than 500 rate points; narrow participant filters",
        )
        .into());
    }
    for (deck, seat, wins, n) in rows {
        if wins > n {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "indexed wins exceed denominator",
            )
            .into());
        }
        let games_filter = if n == 0 {
            None
        } else {
            let mut drilldown = filters.clone();
            drilldown.participant_deck = Some(deck.clone());
            if let Some(seat) = seat {
                drilldown.participant_seat = Some(seat);
            }
            drilldown.outcomes = if filters.outcomes.is_empty() {
                vec![Outcome::Win, Outcome::Draw, Outcome::Lost]
            } else {
                filters
                    .outcomes
                    .iter()
                    .copied()
                    .filter(|o| matches!(o, Outcome::Win | Outcome::Draw | Outcome::Lost))
                    .collect()
            };
            Some(drilldown)
        };
        let (fraction, ci95) = if n == 0 {
            (None, None)
        } else {
            let (lo, hi) = wilson(wins, n);
            (Some(r4(wins as f64 / n as f64)), Some([r4(lo), r4(hi)]))
        };
        result.points.push(ChartPoint {
            label: deck,
            series: seat.map_or_else(|| "all".into(), |s| format!("Seat {s}")),
            count: U64(wins),
            denominator: Some(U64(n)),
            excluded: None,
            fraction,
            ci95,
            games_filter,
        });
    }
    Ok(result)
}
