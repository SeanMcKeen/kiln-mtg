//! Durable event-time audience journal. Shares the accepted-input transaction.
//! Nothing in this module forwards owner history or calls a policy/model.
use super::{FriendPrincipal, FriendRole, Sessions};
use crate::{Result, invalid};
use kiln_engine::{Game, temporal::TemporalError};
use kiln_protocol::workspace::*;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod query;
#[cfg(test)]
mod tests;
const MAX_TEXT: usize = 64 * 1024;
const MAX_BATCH: usize = 32 * 1024 * 1024;
const MAX_SESSION_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_SESSION_ROWS: u64 = 2_000_000;
fn corrupt() -> crate::Error {
    WorkspaceError::new(
        ErrorCode::ArtifactCorrupt,
        "projected session journal is inconsistent",
    )
    .into()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    CaptureUnavailable,
    RowLimit,
    BatchLimit,
    AdmissionLimit,
    Skipped,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    epoch: Id,
    revision: U64,
    end: U64,
    rows: U64,
    bytes: U64,
    failure: Option<Failure>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchRecord {
    start: Option<U64>,
    end: Option<U64>,
    digest: String,
    rows: U64,
    bytes: U64,
    failure: Option<Failure>,
}
struct Row {
    audience: i32,
    entry: FriendLogEntry,
    data: String,
    checksum: String,
}
pub(in crate::sessions) struct Capture {
    record: BatchRecord,
    rows: Vec<Row>,
}
pub(in crate::sessions) fn initialize(connection: &Connection) -> Result<()> {
    let existing:bool=connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='friend_log_format' AND type='table')",[],|r|r.get(0))?;
    if existing
        && connection.query_row("SELECT version FROM friend_log_format", [], |r| {
            r.get::<_, i64>(0)
        })? != 1
    {
        return Err(WorkspaceError::new(
            ErrorCode::VersionMismatch,
            "unsupported projected session journal version",
        )
        .into());
    }
    connection.execute_batch("BEGIN IMMEDIATE;
      CREATE TABLE IF NOT EXISTS friend_log_format(version INTEGER NOT NULL);
      INSERT INTO friend_log_format SELECT 1 WHERE NOT EXISTS(SELECT 1 FROM friend_log_format);
      CREATE TABLE IF NOT EXISTS friend_log_heads(session TEXT PRIMARY KEY,data TEXT NOT NULL,checksum TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS friend_log_batches(session TEXT NOT NULL,revision INTEGER NOT NULL,data TEXT NOT NULL,checksum TEXT NOT NULL,PRIMARY KEY(session,revision));
      CREATE TABLE IF NOT EXISTS friend_log_rows(session TEXT NOT NULL,audience INTEGER NOT NULL CHECK(audience>=-1 AND audience<8),emission INTEGER NOT NULL,revision INTEGER NOT NULL,data TEXT NOT NULL,checksum TEXT NOT NULL,PRIMARY KEY(session,audience,emission)) WITHOUT ROWID;
      CREATE INDEX IF NOT EXISTS friend_log_revision ON friend_log_rows(session,revision,emission,audience);
      CREATE INDEX IF NOT EXISTS friend_log_emissions ON friend_log_rows(session,emission,audience);
      CREATE TABLE IF NOT EXISTS friend_log_members(member TEXT PRIMARY KEY,floor_revision INTEGER NOT NULL CHECK(floor_revision>0));
      COMMIT;")?;
    Ok(())
}
fn row_digest(session: Id, audience: i32, data: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"kiln-friend-log-row/1\0");
    hash.update(session.to_string().as_bytes());
    hash.update(audience.to_be_bytes());
    hash.update(data.as_bytes());
    format!("{:x}", hash.finalize())
}
fn failed(failure: Failure, start: Option<U64>, end: Option<U64>) -> Capture {
    Capture {
        record: BatchRecord {
            start,
            end,
            digest: format!("unavailable:{failure:?}"),
            rows: 0.into(),
            bytes: 0.into(),
            failure: Some(failure),
        },
        rows: Vec::new(),
    }
}
pub(in crate::sessions) fn capture(game: &mut Game, session: &PlaySession) -> Result<Capture> {
    let batch = match game.drain_temporal_capture() {
        Ok(batch) => batch,
        Err(TemporalError::Disabled | TemporalError::ResourceLimit) => {
            return Ok(failed(Failure::CaptureUnavailable, None, None));
        }
    };
    if batch.end_index.checked_sub(batch.start_index) != Some(batch.events.len() as u64) {
        return Err(corrupt());
    }
    let start = Some(batch.start_index.into());
    let end = Some(batch.end_index.into());
    let mut rows = Vec::new();
    let mut bytes = 0usize;
    let mut digest = Sha256::new();
    digest.update(b"kiln-friend-log-batch/1\0");
    for (offset, event) in batch.events.into_iter().enumerate() {
        if event.index != batch.start_index + offset as u64
            || event.seat_text.len() != session.assignments.len()
        {
            return Err(corrupt());
        }
        for (index, text) in std::iter::once(event.public_text)
            .chain(event.seat_text)
            .enumerate()
        {
            if text.len() > MAX_TEXT {
                return Ok(failed(Failure::RowLimit, start, end));
            }
            let entry = FriendLogEntry {
                event_index: event.index.into(),
                revision: session.revision,
                choice_offset: session.choice_offset,
                turn: event.turn,
                step: event.step.clone(),
                rule: event.cr.to_string(),
                text,
            };
            let data = serde_json::to_string(&entry)?;
            bytes = bytes.saturating_add(data.len());
            if bytes > MAX_BATCH {
                return Ok(failed(Failure::BatchLimit, start, end));
            }
            let audience = index as i32 - 1;
            let checksum = row_digest(session.session_id, audience, &data);
            digest.update(checksum.as_bytes());
            rows.push(Row {
                audience,
                entry,
                data,
                checksum,
            });
        }
    }
    Ok(Capture {
        record: BatchRecord {
            start,
            end,
            digest: format!("{:x}", digest.finalize()),
            rows: (rows.len() as u64).into(),
            bytes: (bytes as u64).into(),
            failure: None,
        },
        rows,
    })
}
fn read_head(connection: &Connection, session: Id) -> Result<Option<Head>> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT data,checksum FROM friend_log_heads WHERE session=?1",
            params![session.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((data, checksum)) => {
            if crate::json_hash::hash(&(session, &data))? != checksum {
                return Err(corrupt());
            }
            Ok(Some(serde_json::from_str(&data).map_err(|_| corrupt())?))
        }
        None => Ok(None),
    }
}
fn read_batch(connection: &Connection, session: Id, revision: U64) -> Result<Option<BatchRecord>> {
    let row: Option<(String, String)> = connection
        .query_row(
            "SELECT data,checksum FROM friend_log_batches WHERE session=?1 AND revision=?2",
            params![session.to_string(), revision.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((data, checksum)) => {
            if crate::json_hash::hash(&(session, revision, &data))? != checksum {
                return Err(corrupt());
            }
            Ok(Some(serde_json::from_str(&data).map_err(|_| corrupt())?))
        }
        None => Ok(None),
    }
}
/// Existing rows are compared against regenerated event-time projections rather
/// than overwritten. New rows/head/failure publish with accepted-input completion.
pub(in crate::sessions) fn persist(
    tx: &Transaction<'_>,
    session: &PlaySession,
    capture: Capture,
) -> Result<()> {
    let id = session.session_id;
    if let Some(saved) = read_batch(tx, id, session.revision)? {
        if (
            saved.start,
            saved.end,
            &saved.digest,
            saved.rows,
            saved.bytes,
        ) != (
            capture.record.start,
            capture.record.end,
            &capture.record.digest,
            capture.record.rows,
            capture.record.bytes,
        ) {
            return Err(corrupt());
        }
        if saved.failure.is_none() {
            let mut statement=tx.prepare("SELECT audience,emission,revision,data,checksum FROM friend_log_rows WHERE session=?1 AND revision=?2 ORDER BY emission,audience")?;
            let mut existing = statement.query(params![id.to_string(), session.revision.0])?;
            for expected in &capture.rows {
                let row = existing.next()?.ok_or_else(corrupt)?;
                if row.get::<_, i32>(0)? != expected.audience
                    || row.get::<_, u64>(1)? != expected.entry.event_index.0
                    || row.get::<_, u64>(2)? != session.revision.0
                    || row.get::<_, String>(3)? != expected.data
                    || row.get::<_, String>(4)? != expected.checksum
                {
                    return Err(corrupt());
                }
            }
            if existing.next()?.is_some() {
                return Err(corrupt());
            }
        }
        return Ok(());
    }
    let mut head = match read_head(tx, id)? {
        Some(head) => {
            if head.revision.0 + 1 != session.revision.0 {
                return Err(corrupt());
            }
            head
        }
        None => {
            if session.revision != U64(1) {
                return Err(corrupt());
            }
            Head {
                epoch: crate::new_id(),
                revision: 0.into(),
                end: 0.into(),
                rows: 0.into(),
                bytes: 0.into(),
                failure: None,
            }
        }
    };
    let mut record = capture.record;
    if head.failure.is_none() && record.failure.is_none() && record.start != Some(head.end) {
        return Err(corrupt());
    }
    if head.failure.is_some() {
        record.failure = Some(Failure::Skipped);
    }
    if record.failure.is_none()
        && (head.rows.0.saturating_add(record.rows.0) > MAX_SESSION_ROWS
            || head.bytes.0.saturating_add(record.bytes.0) > MAX_SESSION_BYTES)
    {
        record.failure = Some(Failure::AdmissionLimit);
    }
    if record.failure.is_none() {
        let mut insert=tx.prepare("INSERT INTO friend_log_rows(session,audience,emission,revision,data,checksum) VALUES(?1,?2,?3,?4,?5,?6)")?;
        for row in capture.rows {
            insert.execute(params![
                id.to_string(),
                row.audience,
                row.entry.event_index.0,
                session.revision.0,
                row.data,
                row.checksum
            ])?;
        }
        head.rows.0 += record.rows.0;
        head.bytes.0 += record.bytes.0;
    } else if head.failure.is_none() {
        head.failure = record.failure;
    }
    if let Some(end) = record.end {
        head.end = end;
    }
    head.revision = session.revision;
    let data = serde_json::to_string(&record)?;
    let checksum = crate::json_hash::hash(&(id, session.revision, &data))?;
    tx.execute(
        "INSERT INTO friend_log_batches(session,revision,data,checksum) VALUES(?1,?2,?3,?4)",
        params![id.to_string(), session.revision.0, data, checksum],
    )?;
    let data = serde_json::to_string(&head)?;
    let checksum = crate::json_hash::hash(&(id, &data))?;
    tx.execute("INSERT INTO friend_log_heads(session,data,checksum) VALUES(?1,?2,?3) ON CONFLICT(session) DO UPDATE SET data=excluded.data,checksum=excluded.checksum",params![id.to_string(),data,checksum])?;
    Ok(())
}

/// Explicit local-owner seat analysis. Unlike friend queries, the owner may
/// inspect any seat's full recorded history; concealment requests do not call it.
pub(in crate::sessions) fn recent_owner(
    connection: &Connection,
    session: &PlaySession,
    seat: u32,
) -> Result<Vec<String>> {
    let head = read_head(connection, session.session_id)?.ok_or_else(corrupt)?;
    if head.revision != session.revision {
        return Err(corrupt());
    }
    if head.failure.is_some() {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "projected session history is unavailable",
        )
        .into());
    }
    let first = head.end.0.saturating_sub(100);
    let mut expected = first;
    let mut out = std::collections::VecDeque::new();
    let mut preview_bytes = 0usize;
    let mut statement=connection.prepare("SELECT emission,revision,data,checksum FROM friend_log_rows WHERE session=?1 AND audience=?2 AND emission>=?3 AND emission<?4 ORDER BY emission LIMIT 100")?;
    let mut rows = statement.query(params![
        session.session_id.to_string(),
        seat,
        first,
        head.end.0
    ])?;
    while let Some(row) = rows.next()? {
        let index: u64 = row.get(0)?;
        let revision: u64 = row.get(1)?;
        let data: String = row.get(2)?;
        let checksum: String = row.get(3)?;
        if index != expected
            || data.len() > MAX_TEXT * 6 + 4096
            || checksum != row_digest(session.session_id, seat as i32, &data)
        {
            return Err(corrupt());
        }
        let entry: FriendLogEntry = serde_json::from_str(&data).map_err(|_| corrupt())?;
        if entry.event_index.0 != index
            || entry.revision.0 != revision
            || entry.revision > session.revision
        {
            return Err(corrupt());
        }
        let text = format!("{} (CR {})", entry.text, entry.rule);
        let bytes = serde_json::to_vec(&text)?.len() + 1;
        preview_bytes += bytes;
        out.push_back((text, bytes));
        while preview_bytes > 256 * 1024 {
            let (_, bytes) = out.pop_front().ok_or_else(corrupt)?;
            preview_bytes -= bytes;
        }
        expected += 1;
    }
    if expected != head.end.0 {
        return Err(corrupt());
    }
    if out.is_empty() && head.end.0 > 0 {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "event preview exceeds its response bound",
        )
        .into());
    }
    Ok(out.into_iter().map(|(text, _)| text).collect())
}
