//! Validate saved derived structure before any owner projection can hide missing
//! or duplicated configurations behind paging. Originals remain authoritative;
//! this does not recalculate or certify the saved statistical estimates.
use super::*;
use kiln_protocol::spec::Mode;

pub(super) fn structure(
    report: &Report,
    job: &Job,
    frozen: &InputSnapshot,
    cancel: &AtomicBool,
) -> Result<()> {
    let spec = &frozen.spec;
    let mode = serde_json::to_value(spec.mode)?;
    if report.report != kiln_protocol::report::REPORT_VERSION
        || mode.as_str() != Some(report.mode.as_str())
    {
        return Err(corrupt(
            "saved report version or mode differs from its frozen run",
        ));
    }
    let expected: BTreeSet<_> = crate::registry::configuration_names(spec)
        .into_iter()
        .collect();
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    if spec.mode == Mode::OpeningHands {
        if !report.configs.is_empty() || !report.ab.is_empty() {
            return Err(corrupt("opening-hands report contains simulation sections"));
        }
        for row in &report.opening_hands {
            crate::cancel::check(cancel)?;
            check_row(&expected, &mut seen, &row.deck, row.hands, spec.games)?;
            total = add(total, row.hands)?;
        }
    } else {
        if !report.opening_hands.is_empty() {
            return Err(corrupt("simulation report contains opening-hands sections"));
        }
        for row in &report.configs {
            crate::cancel::check(cancel)?;
            check_row(&expected, &mut seen, &row.config, row.games, spec.games)?;
            total = add(total, row.games)?;
        }
    }
    // Zero-game simulation reports historically omit configurations; opening
    // reports still contain one zero-count row for every configured deck.
    if (spec.games > 0 || spec.mode == Mode::OpeningHands) && seen.len() != expected.len() {
        return Err(corrupt("saved report omits frozen configurations"));
    }
    if total != job.planned_games.0 || total != job.committed_games.0 {
        return Err(corrupt("saved report counts differ from its completed job"));
    }
    let mut paired = BTreeSet::new();
    for row in &report.ab {
        crate::cancel::check(cancel)?;
        let variant = spec.variants.get(&row.variant);
        if spec.mode != Mode::Ab
            || variant.is_none_or(|variant| variant.base != row.base_deck)
            || !paired.insert(row.variant.as_str())
            || row.paired_games > spec.games
            || row.base.n != row.paired_games
            || row.variant_rate.n != row.paired_games
            || row.base.k > row.base.n
            || row.variant_rate.k > row.variant_rate.n
        {
            return Err(corrupt(
                "saved report has invalid or repeated paired summaries",
            ));
        }
    }
    if spec.mode == Mode::Ab && paired.len() != spec.variants.len() {
        return Err(corrupt("saved report omits frozen paired variants"));
    }
    Ok(())
}

fn check_row<'a>(
    expected: &BTreeSet<&str>,
    seen: &mut BTreeSet<&'a str>,
    name: &'a str,
    count: u64,
    planned: u64,
) -> Result<()> {
    if !expected.contains(&name) || !seen.insert(name) || count != planned {
        return Err(corrupt(
            "saved report has unknown, repeated or incomplete configurations",
        ));
    }
    Ok(())
}
fn add(total: u64, count: u64) -> Result<u64> {
    total
        .checked_add(count)
        .ok_or_else(|| corrupt("saved report count overflow"))
}
fn corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}
