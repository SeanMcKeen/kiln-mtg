//! Final saved-report projections. Never reinterpret a list filter as a
//! recalculation, and never invent feature/pair membership in the game index.
use super::*;
use kiln_protocol::spec::Mode;

pub fn get_controlled(
    workspace: &Workspace,
    params: &ChartQueryParams,
    cancel: &AtomicBool,
) -> Result<ChartView> {
    crate::cancel::finish(cancel, get_inner(workspace, params, cancel))
}
fn get_inner(
    workspace: &Workspace,
    params: &ChartQueryParams,
    cancel: &AtomicBool,
) -> Result<ChartView> {
    crate::cancel::check(cancel)?;
    if !params.chart_id.uses_saved_report() {
        return Err(invalid("not a saved-report chart"));
    }
    let f = &params.filters;
    let config = f
        .config_id
        .ok_or_else(|| invalid("saved-report chart requires one configuration"))?;
    if f.cursor.is_some()
        || f.page_size.is_some()
        || !f.outcomes.is_empty()
        || f.winner_deck.is_some()
        || f.min_turn.is_some()
        || f.max_turn.is_some()
        || f.winner_own_turn.is_some()
        || f.participant_seat.is_some()
    {
        return Err(invalid(
            "saved-report charts do not recalculate game filters; omit cursor/page/outcome/winner/turn/seat filters",
        ));
    }
    if f.participant_deck.as_ref().is_some_and(|d| d.len() > 256) {
        return Err(invalid("participant deck exceeds 256 UTF-8 bytes"));
    }
    if params.chart_id == ChartId::PairedDelta && f.participant_deck.is_some() {
        return Err(invalid(
            "select a paired variant by configuration, without a participant-deck filter",
        ));
    }
    let registry = workspace.registry()?;
    let frozen = registry.inputs(f.run_id)?;
    if !crate::registry::configuration_names(&frozen.spec)
        .iter()
        .any(|name| configuration_id(f.run_id, name) == config)
    {
        return Err(invalid("chart configuration is outside the frozen run"));
    }
    let job = registry.get(f.run_id)?;
    let mut view = metadata(
        params,
        &job,
        config,
        registry.failed_attempt_count(f.run_id)?,
    );
    if params.revision.is_some_and(|rev| rev != job.revision) {
        return Err(WorkspaceError::new(
            ErrorCode::CursorExpired,
            "saved report revision changed; refresh chart",
        )
        .into());
    }
    // Do not parse a potentially large saved report for a chart whose frozen
    // mode/metric makes it unavailable in the first place.
    let unavailable = match params.chart_id {
        ChartId::OpeningFeatures if frozen.spec.mode != Mode::OpeningHands => {
            Some(ChartAvailability::NotApplicable)
        }
        ChartId::OpeningFeatures
            if frozen
                .spec
                .opening_hands
                .as_ref()
                .is_none_or(|h| h.features.is_empty()) =>
        {
            Some(ChartAvailability::NotRecorded)
        }
        ChartId::Mulligans if !frozen.spec.metrics.mulligans => {
            Some(ChartAvailability::NotRecorded)
        }
        ChartId::PairedDelta
            if frozen.spec.mode != Mode::Ab
                || !frozen
                    .spec
                    .variants
                    .keys()
                    .any(|name| configuration_id(f.run_id, name) == config) =>
        {
            Some(ChartAvailability::NotApplicable)
        }
        ChartId::LossDestinations if frozen.spec.mode == Mode::OpeningHands => {
            Some(ChartAvailability::NotApplicable)
        }
        ChartId::LossDestinations if !frozen.spec.metrics.win_rates => {
            Some(ChartAvailability::NotRecorded)
        }
        _ => None,
    };
    if let Some(availability) = unavailable {
        view.availability = availability;
        return Ok(view);
    }
    let page = super::get_controlled(
        workspace,
        &ReportGetParams {
            run_id: f.run_id,
            viewer: f.viewer,
            config_id: Some(config),
            cursor: None,
            page_size: Some(500),
        },
        cancel,
    )?;
    if params.revision.is_some_and(|rev| rev != page.revision) {
        return Err(WorkspaceError::new(
            ErrorCode::CursorExpired,
            "saved report revision changed; refresh chart",
        )
        .into());
    }
    view.revision = page.revision;
    view.run_committed_games = page.committed_games;
    view.run_planned_games = page.planned_games;
    view.failed_attempts_run = page.failed_attempts;
    view.availability = match page.report_status {
        ReportStatus::Ready => ChartAvailability::Available,
        ReportStatus::Failed => ChartAvailability::Failed,
        _ => ChartAvailability::Building,
    };
    view.completeness = if page.report_status == ReportStatus::Ready {
        ChartCompleteness::Final
    } else {
        ChartCompleteness::Preliminary
    };
    view.report_error = page.report_error;
    view.report_cancel_requested = page.report_cancel_requested;
    view.warnings = page.warnings;
    view.warnings.push("Final saved-report summary. Exact feature/mulligan/pair game membership is not indexed; these points have no game-list drilldown.".into());
    if page.report_status != ReportStatus::Ready {
        return Ok(view);
    }
    if page.committed_games.0 > 0
        && (if frozen.spec.mode == Mode::OpeningHands {
            page.opening_hands.is_empty()
        } else {
            page.configs.is_empty()
        })
    {
        return Err(corrupt("saved report is missing its frozen configuration"));
    }
    match params.chart_id {
        ChartId::Mulligans => {
            if !frozen.spec.metrics.mulligans {
                view.availability = ChartAvailability::NotRecorded;
                return Ok(view);
            }
            view.warnings.push("Kept-hand denominators include capped observations, matching the saved report. Sample count is selected hand observations, not unique games.".into());
            if frozen.spec.mode == Mode::OpeningHands {
                let mut seen = BTreeSet::new();
                for row in &page.opening_hands {
                    crate::cancel::check(cancel)?;
                    if !seen.insert(&row.deck) {
                        return Err(corrupt("saved report repeats an opening-hands deck"));
                    }
                    if f.participant_deck.as_ref().is_some_and(|d| *d != row.deck) {
                        continue;
                    }
                    add_mulligans(&mut view, &row.deck, &row.hand_sizes, &row.kept_at, cancel)?;
                    view.sample_count = checked_sum(view.sample_count, row.hands)?;
                }
            } else {
                let mut seen = BTreeSet::new();
                if page.configs.len() > 1 {
                    return Err(corrupt("saved report repeats a configuration"));
                }
                for config in &page.configs {
                    for row in &config.mulligans {
                        crate::cancel::check(cancel)?;
                        if !seen.insert(&row.deck) {
                            return Err(corrupt("saved report repeats a mulligan deck"));
                        }
                        if f.participant_deck.as_ref().is_some_and(|d| *d != row.deck) {
                            continue;
                        }
                        add_mulligans(&mut view, &row.deck, &row.hand_sizes, &row.kept_at, cancel)?;
                        // Every kept-at category shares the same observation n.
                        if let Some(rate) = row.kept_at.first() {
                            view.sample_count = checked_sum(view.sample_count, rate.n)?;
                        }
                    }
                }
            }
        }
        ChartId::OpeningFeatures => {
            if frozen.spec.mode != Mode::OpeningHands {
                view.availability = ChartAvailability::NotApplicable;
                return Ok(view);
            }
            let mut seen = BTreeSet::new();
            for row in &page.opening_hands {
                crate::cancel::check(cancel)?;
                if !seen.insert(&row.deck) {
                    return Err(corrupt("saved report repeats an opening-hands deck"));
                }
                if f.participant_deck.as_ref().is_some_and(|d| *d != row.deck) {
                    continue;
                }
                view.sample_count = checked_sum(view.sample_count, row.hands)?;
                for (label, rate) in &row.features {
                    add_rate(&mut view, label.clone(), row.deck.clone(), rate, cancel)?;
                }
            }
            view.warnings.push("Features describe recorded kept hands; these are not game-win rates or causal card effects.".into());
        }
        ChartId::LossDestinations => {
            view.unit = "conditional_winner_share".into();
            view.method="saved losing-seat counts by recorded winning deck; conditional count heatmap, not 1v1 matchup win rates".into();
            if frozen.spec.mode == Mode::OpeningHands {
                view.availability = ChartAvailability::NotApplicable;
                return Ok(view);
            }
            if !frozen.spec.metrics.win_rates {
                view.availability = ChartAvailability::NotRecorded;
                return Ok(view);
            }
            if page.configs.len() > 1 {
                return Err(corrupt("saved report repeats a configuration"));
            }
            for config in &page.configs {
                let Some(destinations) = &config.loss_destinations else {
                    view.availability = ChartAvailability::NotRecorded;
                    return Ok(view);
                };
                for (loser, winners) in destinations {
                    crate::cancel::check(cancel)?;
                    if f.participant_deck.as_ref().is_some_and(|d| d != loser) {
                        continue;
                    }
                    let denominator = winners
                        .values()
                        .try_fold(U64(0), |n, k| checked_sum(n, *k))?;
                    view.sample_count = checked_sum(view.sample_count, denominator)?;
                    for (winner, count) in winners {
                        push(
                            &mut view,
                            ChartPoint {
                                label: winner.clone(),
                                series: loser.clone(),
                                count: *count,
                                denominator: Some(denominator),
                                excluded: None,
                                fraction: (denominator.0 > 0)
                                    .then(|| count.0 as f64 / denominator.0 as f64),
                                ci95: None,
                                games_filter: None,
                            },
                        )?;
                    }
                }
            }
            view.warnings.push("Who won when this deck lost? Counts are losing-seat observations with a recorded winner, not unique games or head-to-head duel win rates. Draws, caps and outcomes without a winner do not populate this matrix.".into());
        }
        ChartId::PairedDelta => {
            view.unit = "fractional_win_rate_difference".into();
            view.method="saved paired-bootstrap 95% interval; variant minus base; multiply fractions by 100 for percentage points".into();
            if frozen.spec.mode != Mode::Ab {
                view.availability = ChartAvailability::NotApplicable;
                return Ok(view);
            }
            if !frozen
                .spec
                .variants
                .keys()
                .any(|name| configuration_id(f.run_id, name) == config)
            {
                view.availability = ChartAvailability::NotApplicable;
                return Ok(view);
            }
            if page.paired.len() > 1 {
                return Err(corrupt("saved report repeats a paired variant"));
            }
            for row in &page.paired {
                crate::cancel::check(cancel)?;
                if row.variant_rate.k > row.paired_games
                    || row.variant_rate.n != row.paired_games
                    || row.paired_games.0 > frozen.spec.games
                {
                    return Err(corrupt(
                        "saved paired counts differ from the frozen experiment",
                    ));
                }
                view.sample_count = checked_sum(view.sample_count, row.paired_games)?;
                push(
                    &mut view,
                    ChartPoint {
                        label: row.variant.clone(),
                        series: row.base_deck.clone(),
                        count: row.variant_rate.k,
                        denominator: Some(row.paired_games),
                        excluded: Some(row.excluded_pairs),
                        fraction: row.difference,
                        ci95: row.difference_ci95,
                        games_filter: None,
                    },
                )?;
            }
            view.warnings.push("Matching original pairs exclude missing/capped counterparts. Intervals crossing zero are unresolved at this sample size; no winner is inferred.".into());
        }
        _ => return Err(invalid("not a saved-report chart")),
    }
    Ok(view)
}
fn checked_sum(a: U64, b: U64) -> Result<U64> {
    a.0.checked_add(b.0)
        .map(U64)
        .ok_or_else(|| corrupt("chart observation count overflow"))
}
fn corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}
fn push(view: &mut ChartView, point: ChartPoint) -> Result<()> {
    if view.points.len() >= 500 {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "more than 500 saved chart points; narrow participant deck selection",
        )
        .into());
    }
    view.points.push(point);
    Ok(())
}
fn add_rate(
    view: &mut ChartView,
    label: String,
    series: String,
    rate: &RateView,
    cancel: &AtomicBool,
) -> Result<()> {
    crate::cancel::check(cancel)?;
    if rate.k > rate.n {
        return Err(corrupt("saved rate numerator exceeds denominator"));
    }
    push(
        view,
        ChartPoint {
            label,
            series,
            count: rate.k,
            denominator: Some(rate.n),
            excluded: None,
            fraction: rate.value,
            ci95: rate.ci95,
            games_filter: None,
        },
    )
}
fn add_mulligans(
    view: &mut ChartView,
    deck: &str,
    sizes: &[u32],
    rates: &[RateView],
    cancel: &AtomicBool,
) -> Result<()> {
    for (taken, rate) in rates.iter().enumerate() {
        let label = if let Some(size) = sizes.get(taken) {
            format!("Mulligans {taken} · keep {size}")
        } else {
            format!("Mulligans {taken} · kept size not recorded")
        };
        add_rate(view, label, deck.into(), rate, cancel)?;
    }
    Ok(())
}

fn metadata(params: &ChartQueryParams, job: &Job, config: Id, failed_attempts: U64) -> ChartView {
    ChartView {
        chart_id: params.chart_id,
        run_id: job.run_id,
        config_id: config,
        viewer: params.filters.viewer,
        revision: job.revision,
        report_error: job.report_error.clone(),
        report_cancel_requested: job.report_cancel_requested,
        availability: match job.report_status {
            ReportStatus::Ready => ChartAvailability::Available,
            ReportStatus::Failed => ChartAvailability::Failed,
            _ => ChartAvailability::Building,
        },
        completeness: if job.report_status == ReportStatus::Ready {
            ChartCompleteness::Final
        } else {
            ChartCompleteness::Preliminary
        },
        unit: match params.chart_id {
            ChartId::PairedDelta => "fractional_win_rate_difference",
            ChartId::LossDestinations => "conditional_winner_share",
            _ => "fraction_of_hand_observations",
        }
        .into(),
        method: match params.chart_id {
            ChartId::PairedDelta => "saved paired-bootstrap interval; variant minus base",
            ChartId::LossDestinations => "saved conditional losing-seat count heatmap",
            _ => "saved report rates and Wilson 95% intervals; no recalculation",
        }
        .into(),
        run_committed_games: job.committed_games,
        run_planned_games: job.planned_games,
        failed_attempts_run: failed_attempts,
        sample_count: U64(0),
        points: Vec::new(),
        warnings: job.reason.iter().cloned().collect(),
    }
}
