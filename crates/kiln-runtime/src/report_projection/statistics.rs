//! Reuse the private ordering database to load one configuration at a time.
//! Saved report results and packed ordered paired outcomes remain resident;
//! no second full original configuration is retained for A/B matching.
use super::*;
use kiln_protocol::{
    GameRecord, Outcome, RunManifest, Spec,
    spec::{Mode, TableFormat},
};
use kiln_sim::experiment::report::{
    self, GameCsvWriter, OpeningHandAccumulator, PartitionedReport, PerCardAccumulator,
};
use rusqlite::{OpenFlags, OptionalExtension};
use std::sync::atomic::AtomicBool;

pub(crate) fn write_report(
    workspace: &Workspace,
    directory: &Path,
    spec: &Spec,
    manifest: &RunManifest,
    cancel: &AtomicBool,
) -> Result<()> {
    crate::cancel::finish(
        cancel,
        write_inner(workspace, directory, spec, manifest, cancel),
    )
}
fn write_inner(
    workspace: &Workspace,
    directory: &Path,
    spec: &Spec,
    manifest: &RunManifest,
    cancel: &AtomicBool,
) -> Result<()> {
    crate::cancel::check(cancel)?;
    super::report_space(workspace)?;
    let connection = Connection::open_with_flags(
        directory.join("record-order.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.pragma_update(None, "cache_size", -2048)?;
    connection.pragma_update(None, "temp_store", "FILE")?;
    let mut statement =
        connection.prepare("SELECT DISTINCT config FROM records ORDER BY config COLLATE BINARY")?;
    let names = statement
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    let expected = crate::registry::configuration_names(spec);
    if spec.games > 0
        && (names.len() != expected.len()
            || names.iter().any(|name| !expected.contains(&name.as_str())))
    {
        return Err(corrupt(
            "report scratch configuration set differs from the frozen experiment",
        ));
    }
    let source = Records { connection };
    let mut builder = PartitionedReport::new(spec, manifest);
    let mut count = 0u64;
    for name in names {
        crate::cancel::check(cancel)?;
        if spec.mode == Mode::OpeningHands {
            let mut opening =
                OpeningHandAccumulator::new(spec, &name).map_err(|e| invalid(e.to_string()))?;
            source.visit(Some(&name), cancel, |record| {
                opening
                    .observe(&record, cancel)
                    .map_err(|e| invalid(e.to_string()))
            })?;
            let summary = opening.finish(cancel).map_err(|e| invalid(e.to_string()))?;
            if summary.hands != spec.games {
                return Err(corrupt(
                    "opening report scratch has missing or repeated hands",
                ));
            }
            count = count
                .checked_add(summary.hands)
                .ok_or_else(|| corrupt("opening report count overflow"))?;
            builder
                .push_opening(summary)
                .map_err(|e| invalid(e.to_string()))?;
            continue;
        }
        let mut records = Vec::new();
        let mut policies = report::PolicyAccumulator::new(spec, &name);
        let mut decisions = spec
            .metrics
            .decision_stats
            .then(|| report::DecisionKindAccumulator::new(&name));
        let mut cards = (spec.metrics.per_card.enabled && spec.mode != Mode::OpeningHands)
            .then(|| PerCardAccumulator::new(spec, &name));
        source.visit(Some(&name), cancel, |mut record| {
            if let Some(cards) = cards.as_mut() {
                cards
                    .observe(&record, cancel)
                    .map_err(|e| invalid(e.to_string()))?;
            }
            policies
                .observe(&record, cancel)
                .map_err(|e| invalid(e.to_string()))?;
            if let Some(decisions) = decisions.as_mut() {
                decisions
                    .observe(&record, cancel)
                    .map_err(|e| invalid(e.to_string()))?;
            }
            record.cards = None; // original SQL/JSONL evidence is untouched
            record.policy_stats = None;
            record.policy_errors = None;
            record.decision_kinds = None;
            records.push(record);
            Ok(())
        })?;
        if records.len() as u64 != spec.games {
            return Err(corrupt(
                "report scratch configuration has missing or repeated games",
            ));
        }
        count = count
            .checked_add(records.len() as u64)
            .ok_or_else(|| corrupt("report record count overflow"))?;
        let cards = cards
            .map(|cards| cards.finish(cancel))
            .transpose()
            .map_err(|e| invalid(e.to_string()))?;
        builder
            .push_configuration_with_folds(
                &name,
                &records,
                report::ConfigurationSummaries {
                    cards,
                    policies: Some(
                        policies
                            .finish(cancel)
                            .map_err(|e| invalid(e.to_string()))?,
                    ),
                    decision_kinds: decisions
                        .map(|counts| counts.finish(cancel))
                        .transpose()
                        .map_err(|e| invalid(e.to_string()))?,
                },
                cancel,
            )
            .map_err(|e| invalid(e.to_string()))?;
        if spec.mode == Mode::Ab
            && let Some(variant) = spec.variants.get(&name)
        {
            let mut outcomes = report::PairedOutcomeAccumulator::default();
            for (offset, record) in records.iter().enumerate() {
                if offset % 128 == 0 {
                    crate::cancel::check(cancel)?;
                }
                let index = format!("{:020}", record.index);
                let (base_outcome, base_winner) = source
                    .base_pair(&index)?
                    .ok_or_else(|| corrupt("paired base scratch omitted an original game"))?;
                if base_outcome == Outcome::Capped || record.outcome == Outcome::Capped {
                    continue;
                }
                let base_won = base_winner.as_deref() == Some(variant.base.as_str());
                let winner = record
                    .winner
                    .map(|seat| {
                        record
                            .seats
                            .get(seat)
                            .ok_or_else(|| corrupt("saved winner seat differs from lineup"))
                    })
                    .transpose()?;
                let variant_won = winner.is_some_and(|deck| deck == &name);
                outcomes
                    .observe(base_won, variant_won)
                    .map_err(|e| invalid(e.to_string()))?;
            }
            drop(records); // the bootstrap needs ordered differences only
            let comparison = outcomes
                .finish(spec, &name, &variant.base, cancel)
                .map_err(|e| invalid(e.to_string()))?;
            builder
                .push_paired(comparison)
                .map_err(|e| invalid(e.to_string()))?;
        }
        // This configuration's raw records/differences drop before the next.
    }
    if count != manifest.games_total || count != manifest.games_done {
        return Err(corrupt(
            "partitioned report count differs from completed originals",
        ));
    }
    let report = builder.finish(cancel).map_err(|e| invalid(e.to_string()))?;
    let mut reserve_error = None;
    let result = report::write_report_artifacts_checked(directory, &report, cancel, || {
        if let Some(reason) = workspace.storage_policy().report_reason(workspace.root()) {
            reserve_error = Some(reason.clone());
            return Err(kiln_sim::experiment::ExperimentError::Run(reason));
        }
        Ok(())
    });
    if let Some(reason) = reserve_error {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    result.map_err(|e| invalid(e.to_string()))?;
    if spec.outputs.tables == TableFormat::Csv {
        let mut csv = GameCsvWriter::new(std::fs::File::create(directory.join("games.csv"))?)?;
        let mut written = 0u64;
        source.visit(None, cancel, |record| {
            if written.is_multiple_of(128) {
                super::report_space(workspace)?;
            }
            csv.write_game(&record)?;
            written = written
                .checked_add(1)
                .ok_or_else(|| corrupt("CSV record count overflow"))?;
            Ok(())
        })?;
        if written != count {
            return Err(corrupt("streamed CSV omitted original records"));
        }
        csv.finish()?;
    }
    crate::cancel::check(cancel)
}
struct Records {
    connection: Connection,
}
impl Records {
    fn visit(
        &self,
        configuration: Option<&str>,
        cancel: &AtomicBool,
        mut visit: impl FnMut(GameRecord) -> Result<()>,
    ) -> Result<()> {
        let sql = if configuration.is_some() {
            "SELECT config,game_index,data,sha256 FROM records WHERE config=?1 ORDER BY game_index"
        } else {
            "SELECT config,game_index,data,sha256 FROM records ORDER BY config COLLATE BINARY,game_index"
        };
        let mut statement = self.connection.prepare(sql)?;
        let mut rows = if let Some(name) = configuration {
            statement.query([name])?
        } else {
            statement.query([])?
        };
        let mut previous = None;
        while let Some(row) = rows.next()? {
            crate::cancel::check(cancel)?;
            let config: String = row.get(0)?;
            let index: String = row.get(1)?;
            let data: String = row.get(2)?;
            let hash: String = row.get(3)?;
            if super::row_hash(&config, &index, &data) != hash
                || previous
                    .as_ref()
                    .is_some_and(|key: &(String, String)| key >= &(config.clone(), index.clone()))
            {
                return Err(corrupt("report scratch row checksum/order differs"));
            }
            let record: GameRecord = serde_json::from_str(&data)
                .map_err(|_| corrupt("invalid saved record in report scratch"))?;
            if record.config != config || format!("{:020}", record.index) != index {
                return Err(corrupt("report scratch key differs from its record"));
            }
            previous = Some((config, index));
            visit(record)?;
        }
        crate::cancel::check(cancel)
    }
    fn base_pair(&self, index: &str) -> Result<Option<(Outcome, Option<String>)>> {
        let row = self
            .connection
            .prepare_cached("SELECT outcome,winner,sha256 FROM base_pairs WHERE game_index=?1")?
            .query_row([index], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .optional()?;
        let Some((outcome, winner, hash)) = row else {
            return Ok(None);
        };
        if super::pair_hash(index, &outcome, winner.as_deref())? != hash {
            return Err(corrupt("paired base scratch checksum differs"));
        }
        Ok(Some((
            serde_json::from_str(&outcome)
                .map_err(|_| corrupt("invalid base outcome in report scratch"))?,
            winner,
        )))
    }
}
fn corrupt(message: &str) -> crate::Error {
    WorkspaceError::new(ErrorCode::ArtifactCorrupt, message).into()
}
