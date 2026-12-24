//! Paged owner projections of saved policy, interaction and mana statistics.
use super::{rate, read_report_controlled};
use crate::{Result, Workspace, artifacts::configuration_id, invalid};
use kiln_protocol::workspace::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    workspace: Id,
    run: Id,
    revision: U64,
    viewer: AnalysisViewer,
    config: Id,
    deck: Option<String>,
    after_deck: String,
}

pub fn get(workspace: &Workspace, params: &ReportDecksParams) -> Result<DeckReportPage> {
    get_controlled(workspace, params, &crate::cancel::NEVER)
}
pub fn get_controlled(
    workspace: &Workspace,
    params: &ReportDecksParams,
    cancel: &AtomicBool,
) -> Result<DeckReportPage> {
    crate::cancel::finish(cancel, get_inner(workspace, params, cancel))
}
fn get_inner(
    workspace: &Workspace,
    params: &ReportDecksParams,
    cancel: &AtomicBool,
) -> Result<DeckReportPage> {
    crate::cancel::check(cancel)?;
    let size = params.page_size.unwrap_or(100);
    if !(1..=500).contains(&size) {
        return Err(invalid("deck page_size must be 1–500"));
    }
    if params.deck.as_ref().is_some_and(|s| s.len() > 256) {
        return Err(invalid("deck filter exceeds 256 UTF-8 bytes"));
    }
    let registry = workspace.registry()?;
    let job = registry.get(params.run_id)?;
    let frozen = registry.inputs(params.run_id)?;
    if !crate::registry::configuration_names(&frozen.spec)
        .iter()
        .any(|name| configuration_id(job.run_id, name) == params.config_id)
    {
        return Err(invalid("deck configuration is outside the frozen run"));
    }
    let after = if let Some(value) = &params.cursor {
        if value.len() > 4096 {
            return Err(
                WorkspaceError::new(ErrorCode::CursorExpired, "invalid deck cursor").into(),
            );
        }
        let cursor: Cursor = serde_json::from_str(value)
            .map_err(|_| WorkspaceError::new(ErrorCode::CursorExpired, "invalid deck cursor"))?;
        if cursor.workspace != workspace.id()
            || cursor.run != job.run_id
            || cursor.revision != job.revision
            || cursor.viewer != params.viewer
            || cursor.config != params.config_id
            || cursor.deck != params.deck
        {
            return Err(WorkspaceError::new(
                ErrorCode::CursorExpired,
                "deck report scope/revision changed; restart paging",
            )
            .into());
        }
        Some(cursor.after_deck)
    } else {
        None
    };
    let mut page = DeckReportPage {
        kind: DeckReportPageKind::PerDeck,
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
        matching_decks: U64(0),
        policies_recorded: false,
        interaction_recorded: false,
        mana_recorded: false,
        decks: Vec::new(),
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
    page.policies_recorded = !config.policies.is_empty();
    page.interaction_recorded = config.interaction.is_some();
    page.mana_recorded = config.mana.is_some();
    page.availability = if page.policies_recorded || page.interaction_recorded || page.mana_recorded
    {
        ReportSectionAvailability::Available
    } else {
        ReportSectionAvailability::NotRecorded
    };
    let mut labels = BTreeSet::new();
    let mut policies = BTreeMap::new();
    for policy in &config.policies {
        crate::cancel::check(cancel)?;
        if policies.insert(policy.deck.as_str(), policy).is_some() {
            return Err(WorkspaceError::new(
                ErrorCode::ArtifactCorrupt,
                "saved report repeats policy provenance for a deck",
            )
            .into());
        }
        labels.insert(policy.deck.as_str());
    }
    if let Some(interaction) = &config.interaction {
        labels.extend(interaction.keys().map(String::as_str));
    }
    if let Some(mana) = &config.mana {
        labels.extend(mana.keys().map(String::as_str));
    }
    labels.retain(|deck| params.deck.as_deref().is_none_or(|d| d == *deck));
    page.matching_decks = U64(labels.len() as u64);
    let mut labels = labels
        .into_iter()
        .filter(|deck| after.as_deref().is_none_or(|a| *deck > a));
    for deck in labels.by_ref().take(size as usize) {
        crate::cancel::check(cancel)?;
        page.decks.push(DeckStatsView {
            deck: deck.into(),
            policy: policies.get(deck).map(|p| PolicyStatsView {
                recipe: p.recipe.clone(),
                counters: p
                    .counters
                    .iter()
                    .map(|(k, v)| (k.clone(), U64(*v)))
                    .collect(),
                playbook_share: p.playbook_share,
                errors: p.errors.clone(),
            }),
            interaction: config
                .interaction
                .as_ref()
                .and_then(|m| m.get(deck))
                .map(|i| InteractionStatsView {
                    counterspells_cast_per_game: i.counterspells_cast_per_game,
                    spells_countered_per_game: i.spells_countered_per_game,
                    removal_targets_per_game: i.removal_targets_per_game,
                }),
            mana: config
                .mana
                .as_ref()
                .and_then(|m| m.get(deck))
                .map(|m| ManaStatsView {
                    lands_played_per_game: m.lands_played_per_game,
                    mana_produced_per_game: m.mana_produced_per_game,
                    missed_land_drops: rate(&m.missed_land_drops),
                }),
        });
    }
    if labels.next().is_some() {
        let last = page
            .decks
            .last()
            .ok_or_else(|| invalid("missing deck page boundary"))?;
        page.next_cursor = Some(serde_json::to_string(&Cursor {
            workspace: workspace.id(),
            run: job.run_id,
            revision: job.revision,
            viewer: params.viewer,
            config: params.config_id,
            deck: params.deck.clone(),
            after_deck: last.deck.clone(),
        })?);
    }
    if page.next_cursor.as_ref().is_some_and(|c| c.len() > 4096) {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "deck page boundary exceeds cursor size",
        )
        .into());
    }
    super::check_page_size(
        &page,
        cancel,
        "deck page exceeds transport size; reduce page_size or narrow filters",
    )?;
    Ok(page)
}
