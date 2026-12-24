//! Read-only projections of reports derived from original committed records.
//! No Experiment, Policy, replay regeneration or model client is constructed.
use crate::{InputSnapshot, Result, Workspace, artifacts::configuration_id, invalid};
use kiln_protocol::{
    Report,
    report::{Dist, Rate},
    workspace::*,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    sync::atomic::AtomicBool,
};
const MAX_REPORT: usize = 32 * 1024 * 1024;
mod charts;
mod validate;

/// Count encoded bytes without allocating another page-sized JSON buffer. Stop
/// as soon as the cap is crossed and preserve cancellation as a typed outcome.
fn check_page_size(value: &impl Serialize, cancel: &AtomicBool, message: &str) -> Result<()> {
    struct Counter<'a> {
        remaining: usize,
        exceeded: bool,
        cancel: &'a AtomicBool,
    }
    impl Write for Counter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(io::Error::other("report query cancelled"));
            }
            if bytes.len() > self.remaining {
                self.exceeded = true;
                return Err(io::Error::other("report page exceeds transport size"));
            }
            self.remaining -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter {
        remaining: MAX_FRAME_BYTES - 4096,
        exceeded: false,
        cancel,
    };
    let result = serde_json::to_writer(&mut counter, value);
    crate::cancel::check(cancel)?;
    if counter.exceeded {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, message).into());
    }
    result?;
    Ok(())
}
pub use charts::get_controlled as chart_controlled;
mod decks;
pub use decks::{get as decks, get_controlled as decks_controlled};
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    workspace: Id,
    run: Id,
    revision: U64,
    viewer: AnalysisViewer,
    config: Option<Id>,
    after: String,
}
fn rate(r: &Rate) -> RateView {
    RateView {
        k: r.k.into(),
        n: r.n.into(),
        value: (r.n > 0).then_some(r.rate),
        ci95: (r.n > 0).then_some(r.ci95),
    }
}
fn dist(d: &Dist) -> DistributionView {
    DistributionView {
        n: d.n.into(),
        mean: (d.n > 0).then_some(d.mean),
        median: (d.n > 0).then_some(d.median),
        median_ci95: (d.n > 0).then_some(d.median_ci95),
        p10: (d.n > 0).then_some(d.p10),
        p90: (d.n > 0).then_some(d.p90),
    }
}
pub fn get(workspace: &Workspace, params: &ReportGetParams) -> Result<ReportPage> {
    get_controlled(workspace, params, &crate::cancel::NEVER)
}
pub fn get_controlled(
    workspace: &Workspace,
    params: &ReportGetParams,
    cancel: &AtomicBool,
) -> Result<ReportPage> {
    crate::cancel::finish(cancel, get_inner(workspace, params, cancel))
}
fn get_inner(
    workspace: &Workspace,
    params: &ReportGetParams,
    cancel: &AtomicBool,
) -> Result<ReportPage> {
    crate::cancel::check(cancel)?;
    let size = params.page_size.unwrap_or(100);
    if !(1..=500).contains(&size) {
        return Err(invalid("report page_size must be 1–500"));
    }
    let registry = workspace.registry()?;
    let job = registry.get(params.run_id)?;
    let frozen = registry.inputs(job.run_id)?;
    if params.config_id.is_some_and(|id| {
        !crate::registry::configuration_names(&frozen.spec)
            .iter()
            .any(|name| configuration_id(job.run_id, name) == id)
    }) {
        return Err(invalid("report configuration is outside the frozen run"));
    }
    let mode = serde_json::to_value(frozen.spec.mode)?
        .as_str()
        .ok_or_else(|| invalid("invalid experiment mode"))?
        .to_owned();
    let mut page = ReportPage {
        run_id: job.run_id,
        viewer: params.viewer,
        revision: job.revision,
        report_status: job.report_status,
        report_error: job.report_error.clone(),
        report_cancel_requested: job.report_cancel_requested,
        mode,
        identity: job.identity.clone(),
        committed_games: job.committed_games,
        planned_games: job.planned_games,
        failed_attempts: registry.failed_attempt_count(job.run_id)?,
        warnings: vec![],
        configs: vec![],
        opening_hands: vec![],
        paired: vec![],
        next_cursor: None,
        supported_sections: vec![
            "summary".into(),
            "mulligans".into(),
            "opening_hands".into(),
            "paired".into(),
        ],
    };
    let after = if let Some(value) = &params.cursor {
        if value.len() > 4096 {
            return Err(
                WorkspaceError::new(ErrorCode::CursorExpired, "invalid report cursor").into(),
            );
        }
        let cursor: Cursor = serde_json::from_str(value)
            .map_err(|_| WorkspaceError::new(ErrorCode::CursorExpired, "invalid report cursor"))?;
        if cursor.workspace != workspace.id()
            || cursor.run != params.run_id
            || cursor.revision != job.revision
            || cursor.viewer != params.viewer
            || cursor.config != params.config_id
        {
            return Err(WorkspaceError::new(
                ErrorCode::CursorExpired,
                "report/viewer changed; restart paging",
            )
            .into());
        }
        cursor.after
    } else {
        String::new()
    };
    if job.report_status != ReportStatus::Ready {
        if let Some(reason) = job.reason {
            page.warnings.push(reason);
        }
        return Ok(page);
    }
    let report = read_report_controlled(workspace, &job, &frozen, cancel)?;
    let mut labels: BTreeSet<String> = report
        .configs
        .iter()
        .map(|c| c.config.clone())
        .chain(report.opening_hands.iter().map(|h| h.deck.clone()))
        .collect();
    labels.retain(|name| {
        params
            .config_id
            .is_none_or(|id| configuration_id(job.run_id, name) == id)
            && *name > after
    });
    let more = labels.len() > size as usize;
    let labels: BTreeSet<_> = labels.into_iter().take(size as usize).collect();
    if more {
        page.next_cursor = Some(serde_json::to_string(&Cursor {
            workspace: workspace.id(),
            run: job.run_id,
            revision: job.revision,
            viewer: params.viewer,
            config: params.config_id,
            after: labels
                .last()
                .ok_or_else(|| invalid("missing report page boundary"))?
                .clone(),
        })?);
    }
    if page
        .next_cursor
        .as_ref()
        .is_some_and(|cursor| cursor.len() > 4096)
    {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "report page boundary exceeds cursor size",
        )
        .into());
    }
    page.warnings = report.warnings;
    for config in report.configs.iter().filter(|c| labels.contains(&c.config)) {
        page.configs.push(ConfigReportView {
            config_id: configuration_id(job.run_id, &config.config),
            config_name: config.config.clone(),
            games: config.games.into(),
            capped: rate(&config.capped),
            draws: rate(&config.draws),
            deck_win_rates: config.win_rates.as_ref().map(|w| {
                w.decks
                    .iter()
                    .map(|d| DeckRateView {
                        deck: d.deck.clone(),
                        win: rate(&d.win),
                        by_seat: d.by_seat.iter().map(rate).collect(),
                        vs_baseline: (d.win.n > 0).then_some(d.vs_baseline),
                    })
                    .collect()
            }),
            seat_win_rates: config
                .win_rates
                .as_ref()
                .map(|w| w.by_seat.iter().map(rate).collect()),
            loss_destinations: config.win_rates.as_ref().map(|w| {
                w.head_to_head
                    .iter()
                    .map(|(loser, winners)| {
                        (
                            loser.clone(),
                            winners
                                .iter()
                                .map(|(winner, count)| (winner.clone(), U64(*count)))
                                .collect(),
                        )
                    })
                    .collect()
            }),
            turns: config.game_shape.as_ref().map(|g| dist(&g.turns)),
            deck_shape: config.game_shape.as_ref().map(|g| {
                g.decks
                    .iter()
                    .map(|d| DeckShapeView {
                        deck: d.deck.clone(),
                        win_turn: d.win_turn.as_ref().map(dist),
                        loss_turn: d.loss_turn.as_ref().map(dist),
                    })
                    .collect()
            }),
            mulligans: config
                .mulligans
                .iter()
                .map(|m| MulligansView {
                    deck: m.deck.clone(),
                    hand_sizes: m.hand_sizes.clone(),
                    kept_at: m.kept_at.iter().map(rate).collect(),
                    win_rate_by_mulligans: m.win_rate_by_mulligans.iter().map(rate).collect(),
                })
                .collect(),
        });
    }
    page.opening_hands = report
        .opening_hands
        .iter()
        .filter(|h| labels.contains(&h.deck))
        .map(|h| OpeningHandsView {
            config_id: configuration_id(job.run_id, &h.deck),
            deck: h.deck.clone(),
            hands: h.hands.into(),
            hand_sizes: h.hand_sizes.clone(),
            kept_at: h.kept_at.iter().map(rate).collect(),
            features: h
                .features
                .iter()
                .map(|(name, r)| (name.clone(), rate(r)))
                .collect(),
        })
        .collect();
    page.paired = report
        .ab
        .iter()
        .filter(|c| labels.contains(&c.variant))
        .map(|c| PairedComparisonView {
            variant: c.variant.clone(),
            base_deck: c.base_deck.clone(),
            paired_games: c.paired_games.into(),
            excluded_pairs: U64(frozen.spec.games.saturating_sub(c.paired_games)),
            base: rate(&c.base),
            variant_rate: rate(&c.variant_rate),
            difference: (c.paired_games > 0).then_some(c.difference),
            difference_ci95: (c.paired_games > 0).then_some(c.difference_ci95),
        })
        .collect();
    check_page_size(
        &page,
        cancel,
        "report page exceeds transport size; reduce page_size or request a specific configuration",
    )?;
    Ok(page)
}

fn read_report_controlled(
    workspace: &Workspace,
    job: &Job,
    frozen: &InputSnapshot,
    cancel: &AtomicBool,
) -> Result<Report> {
    crate::cancel::check(cancel)?;
    let mut path = workspace.root().to_path_buf();
    for component in ["runs".to_owned(), job.run_id.to_string()] {
        path.push(component);
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(invalid(
                "report directory is not a regular workspace directory",
            ));
        }
    }
    path.push("report.json");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("report is not a regular file"));
    }
    let mut bytes = Vec::new();
    crate::cancel::Reader::new(File::open(&path)?, cancel)
        .take(MAX_REPORT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_REPORT {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "report exceeds the initial 32 MiB reader limit; use a narrower derived report/export",
        )
        .into());
    }
    crate::cancel::check(cancel)?;
    let report: Report = serde_json::from_slice(&bytes).map_err(|_| {
        WorkspaceError::new(
            ErrorCode::ArtifactCorrupt,
            "saved report is not valid report JSON",
        )
    })?;
    crate::cancel::check(cancel)?;
    let expected = kiln_protocol::validate(frozen.spec.clone())
        .map_err(|e| invalid(e.to_string()))?
        .hash;
    if report.versions.engine != job.identity.engine_version
        || report.versions.card_db != job.identity.card_db_hash
        || report.versions.spec_hash != expected
        || report.run_id != frozen.spec.name
    {
        return Err(WorkspaceError::new(
            ErrorCode::ArtifactCorrupt,
            "derived report differs from frozen run identity",
        )
        .into());
    }
    validate::structure(&report, job, frozen, cancel)?;
    Ok(report)
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CardsCursor {
    workspace: Id,
    run: Id,
    revision: U64,
    viewer: AnalysisViewer,
    config: Id,
    deck: Option<String>,
    search: String,
    after: (String, String),
}

pub fn cards(workspace: &Workspace, params: &ReportCardsParams) -> Result<CardReportPage> {
    cards_controlled(workspace, params, &crate::cancel::NEVER)
}
pub fn cards_controlled(
    workspace: &Workspace,
    params: &ReportCardsParams,
    cancel: &AtomicBool,
) -> Result<CardReportPage> {
    crate::cancel::finish(cancel, cards_inner(workspace, params, cancel))
}
fn cards_inner(
    workspace: &Workspace,
    params: &ReportCardsParams,
    cancel: &AtomicBool,
) -> Result<CardReportPage> {
    crate::cancel::check(cancel)?;
    let size = params.page_size.unwrap_or(100);
    if !(1..=500).contains(&size) {
        return Err(invalid("card page_size must be 1–500"));
    }
    let search = params.search.as_deref().unwrap_or("");
    if search.len() > 256 || params.deck.as_ref().is_some_and(|s| s.len() > 256) {
        return Err(invalid("card search/deck filter exceeds 256 UTF-8 bytes"));
    }
    let search = search.to_lowercase();
    let registry = workspace.registry()?;
    let job = registry.get(params.run_id)?;
    let frozen = registry.inputs(params.run_id)?;
    if !crate::registry::configuration_names(&frozen.spec)
        .iter()
        .any(|name| configuration_id(job.run_id, name) == params.config_id)
    {
        return Err(invalid("card configuration is outside the frozen run"));
    }
    let after = if let Some(value) = &params.cursor {
        if value.len() > 4096 {
            return Err(
                WorkspaceError::new(ErrorCode::CursorExpired, "invalid card cursor").into(),
            );
        }
        let cursor: CardsCursor = serde_json::from_str(value)
            .map_err(|_| WorkspaceError::new(ErrorCode::CursorExpired, "invalid card cursor"))?;
        if cursor.workspace != workspace.id()
            || cursor.run != job.run_id
            || cursor.revision != job.revision
            || cursor.viewer != params.viewer
            || cursor.config != params.config_id
            || cursor.deck != params.deck
            || cursor.search != search
        {
            return Err(WorkspaceError::new(
                ErrorCode::CursorExpired,
                "card report scope/revision changed; restart paging",
            )
            .into());
        }
        Some(cursor.after)
    } else {
        None
    };
    let mut page = CardReportPage {
        kind: CardReportPageKind::PerCard,
        run_id: job.run_id,
        config_id: params.config_id,
        viewer: params.viewer,
        revision: job.revision,
        report_status: job.report_status,
        report_error: job.report_error.clone(),
        report_cancel_requested: job.report_cancel_requested,
        availability: if job.report_status == ReportStatus::Failed {
            ReportSectionAvailability::Failed
        } else {
            ReportSectionAvailability::Pending
        },
        matching_cards: U64(0),
        note: None,
        cards: Vec::new(),
        next_cursor: None,
    };
    if job.report_status != ReportStatus::Ready {
        return Ok(page);
    }
    if frozen.spec.mode == kiln_protocol::spec::Mode::OpeningHands {
        page.availability = ReportSectionAvailability::NotApplicable;
        return Ok(page);
    }
    let report = read_report_controlled(workspace, &job, &frozen, cancel)?;
    let mut configs = report
        .configs
        .iter()
        .filter(|c| configuration_id(job.run_id, &c.config) == params.config_id);
    let config = configs.next().ok_or_else(|| {
        WorkspaceError::new(
            ErrorCode::ArtifactCorrupt,
            "saved report is missing its frozen configuration",
        )
    })?;
    if configs.next().is_some() {
        return Err(WorkspaceError::new(
            ErrorCode::ArtifactCorrupt,
            "saved report repeats a configuration",
        )
        .into());
    }
    let Some(section) = &config.per_card else {
        page.availability = ReportSectionAvailability::NotRecorded;
        return Ok(page);
    };
    page.availability = ReportSectionAvailability::Available;
    page.note = Some(section.note.clone());
    // Source reports are ranked by exposure. Select only the smallest page
    // keys instead of allocating/sorting one reference for every saved card.
    let mut rows = BTreeMap::new();
    let mut decks = BTreeSet::new();
    let mut matching = 0u64;
    for deck in &section.decks {
        crate::cancel::check(cancel)?;
        if !decks.insert(deck.deck.as_str()) {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "saved card report repeats a deck",
            )
            .into());
        }
        let mut names = BTreeSet::new();
        for (index, card) in deck.cards.iter().enumerate() {
            if index.is_multiple_of(128) {
                crate::cancel::check(cancel)?;
            }
            if !names.insert(card.name.as_str()) {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "saved card report repeats a deck/card key",
                )
                .into());
            }
            if params.deck.as_ref().is_some_and(|name| *name != deck.deck)
                || !card.name.to_lowercase().contains(&search)
            {
                continue;
            }
            matching = matching.checked_add(1).ok_or_else(|| {
                WorkspaceError::new(ErrorCode::ArtifactCorrupt, "card match count overflow")
            })?;
            let key = (deck.deck.as_str(), card.name.as_str());
            if after
                .as_ref()
                .is_some_and(|(d, c)| key <= (d.as_str(), c.as_str()))
            {
                continue;
            }
            if rows.len() == size as usize + 1
                && rows.last_key_value().is_some_and(|(last, _)| key > *last)
            {
                continue;
            }
            rows.insert(key, (deck, card));
            if rows.len() > size as usize + 1 {
                rows.pop_last();
            }
        }
    }
    page.matching_cards = U64(matching);
    let mut rows = rows.into_values();
    for (deck, card) in rows.by_ref().take(size as usize) {
        crate::cancel::check(cancel)?;
        page.cards.push(CardStatsView {
            deck: deck.deck.clone(),
            name: card.name.clone(),
            games: U64(deck.games),
            seen: rate(&card.seen),
            cast: rate(&card.cast),
            gih_wr: card.gih_wr.as_ref().map(rate),
            oh_wr: card.oh_wr.as_ref().map(rate),
            iwd: card.iwd,
            iwd_q: card.iwd_q,
            cast_wr: card.cast_wr.as_ref().map(rate),
            first_cast_turn: card.first_cast_turn.as_ref().map(dist),
            dead: rate(&card.dead),
        });
    }
    if rows.next().is_some() {
        let last = page
            .cards
            .last()
            .ok_or_else(|| invalid("missing card page boundary"))?;
        page.next_cursor = Some(serde_json::to_string(&CardsCursor {
            workspace: workspace.id(),
            run: job.run_id,
            revision: job.revision,
            viewer: params.viewer,
            config: params.config_id,
            deck: params.deck.clone(),
            search,
            after: (last.deck.clone(), last.name.clone()),
        })?);
    }
    if page.next_cursor.as_ref().is_some_and(|c| c.len() > 4096) {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "card page boundary exceeds cursor size",
        )
        .into());
    }
    check_page_size(
        &page,
        cancel,
        "card page exceeds transport size; reduce page_size or narrow filters",
    )?;
    Ok(page)
}
