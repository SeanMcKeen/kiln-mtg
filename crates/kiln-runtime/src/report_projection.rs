//! Deterministic legacy games.jsonl projection from the authoritative ledger.
//! Spill record ordering to disposable SQLite; no original policies/replays run.
use crate::{InputSnapshot, Registry, Result, Workspace, artifacts::ArtifactStore, invalid};
use kiln_protocol::workspace::{ErrorCode, Job, U64, WorkspaceError};
use rusqlite::{Connection, params};
mod statistics;
use sha2::{Digest, Sha256};
pub(crate) use statistics::write_report;
use std::{
    fs::OpenOptions,
    io::{BufWriter, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

pub(crate) fn write_records(
    workspace: &Workspace,
    store: &ArtifactStore<'_>,
    registry: &Registry<'_>,
    job: &Job,
    input: &InputSnapshot,
    directory: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    crate::cancel::check(cancel)?;
    report_space(workspace)?;
    let configurations = crate::registry::configuration_names(&input.spec);
    // This database is derived, private scratch. It is never recovered or used
    // as evidence and requires no durable transaction acknowledgement.
    let connection = Connection::open(directory.join("record-order.sqlite"))?;
    connection.pragma_update(None, "journal_mode", "OFF")?;
    connection.pragma_update(None, "synchronous", "OFF")?;
    connection.pragma_update(None, "cache_size", -2048)?;
    connection.execute_batch(
        "CREATE TABLE records(config TEXT COLLATE BINARY NOT NULL,game_index TEXT NOT NULL,
         data TEXT NOT NULL,sha256 TEXT NOT NULL,PRIMARY KEY(config,game_index));
         CREATE TABLE base_pairs(game_index TEXT PRIMARY KEY,outcome TEXT NOT NULL,winner TEXT,sha256 TEXT NOT NULL); BEGIN;",
    )?;
    let mut after = U64(0);
    let mut count = 0u64;
    loop {
        crate::cancel::check(cancel)?;
        report_space(workspace)?;
        let page = registry.evidence_page(job.run_id, after)?;
        if page.is_empty() {
            break;
        }
        for (sequence, path, expected_hash) in page {
            let bundle = store.verify_directory_controlled(&workspace.root().join(path), cancel)?;
            if bundle.commit_hash() != expected_hash || bundle.manifest().failure.is_some() {
                return Err(WorkspaceError::new(
                    ErrorCode::ArtifactCorrupt,
                    "report evidence differs from the committed-game ledger",
                )
                .into());
            }
            crate::registry::validate_original_bundle(
                workspace,
                job,
                input,
                &configurations,
                &bundle,
            )?;
            let record = bundle.recorded_game();
            let index = format!("{:020}", record.index);
            let data = serde_json::to_string(record)?;
            let hash = row_hash(&record.config, &index, &data);
            connection
                .prepare_cached("INSERT INTO records VALUES(?1,?2,?3,?4)")?
                .execute(params![record.config, index, data, hash])?;
            if input.spec.mode == kiln_protocol::spec::Mode::Ab
                && record.config == kiln_protocol::record::BASE_CONFIG
            {
                let outcome = serde_json::to_string(&record.outcome)?;
                let winner =
                    record
                        .winner
                        .map(|seat| {
                            record.seats.get(seat).map(String::as_str).ok_or_else(|| {
                                invalid("original winner seat is outside the lineup")
                            })
                        })
                        .transpose()?;
                let hash = pair_hash(&index, &outcome, winner)?;
                connection
                    .prepare_cached("INSERT INTO base_pairs VALUES(?1,?2,?3,?4)")?
                    .execute(params![index, outcome, winner, hash])?;
            }
            count = count
                .checked_add(1)
                .ok_or_else(|| invalid("report record count overflow"))?;
            after = sequence;
        }
    }
    if count != job.planned_games.0 || count != job.committed_games.0 {
        return Err(invalid("report requires every planned committed record"));
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = BufWriter::new(options.open(directory.join("games.jsonl"))?);
    let mut statement = connection.prepare(
        "SELECT config,game_index,data,sha256 FROM records ORDER BY config COLLATE BINARY,game_index",
    )?;
    let mut rows = statement.query([])?;
    let mut previous = None::<(String, String)>;
    let mut written = 0u64;
    let mut since_check = 8 * 1024 * 1024usize;
    while let Some(row) = rows.next()? {
        crate::cancel::check(cancel)?;
        let config: String = row.get(0)?;
        let index: String = row.get(1)?;
        let data: String = row.get(2)?;
        let hash: String = row.get(3)?;
        if since_check >= 8 * 1024 * 1024 {
            report_space(workspace)?;
            since_check = 0;
        }
        since_check = since_check.saturating_add(data.len());
        if row_hash(&config, &index, &data) != hash
            || previous.as_ref().is_some_and(|(old_config, old_index)| {
                (old_config.as_str(), old_index.as_str()) >= (config.as_str(), index.as_str())
            })
        {
            return Err(invalid("report ordering scratch checksum/sequence differs"));
        }
        output.write_all(data.as_bytes())?;
        output.write_all(b"\n")?;
        written = written
            .checked_add(1)
            .ok_or_else(|| invalid("report output count overflow"))?;
        previous = Some((config, index));
    }
    if written != count {
        return Err(invalid(
            "report ordering scratch omitted or repeated records",
        ));
    }
    output.flush()?;
    output.get_ref().sync_all()?;
    crate::cancel::check(cancel)?;
    connection.execute_batch("COMMIT;")?;
    Ok(())
}

fn row_hash(config: &str, index: &str, data: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"kiln-report-row/1\0");
    hash.update((config.len() as u64).to_be_bytes());
    hash.update(config.as_bytes());
    hash.update(index.as_bytes());
    hash.update(data.as_bytes());
    format!("{:x}", hash.finalize())
}

fn pair_hash(index: &str, outcome: &str, winner: Option<&str>) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"kiln-report-pair/1\0");
    hash.update(serde_json::to_vec(&(index, outcome, winner))?);
    Ok(format!("{:x}", hash.finalize()))
}

fn report_space(workspace: &Workspace) -> Result<()> {
    if let Some(reason) = workspace.storage_policy().report_reason(workspace.root()) {
        return Err(WorkspaceError::new(ErrorCode::ResourceLimit, reason).into());
    }
    Ok(())
}
