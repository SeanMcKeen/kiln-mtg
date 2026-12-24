//! Host-owned scratch event archive for the opt-in engine history interface.
//! SQLite commits precede acknowledgement; reads stream one checked row at a
//! time. This does not enable archival capture in the managed runner by itself.
use crate::{Result, Workspace};
use kiln_engine::{
    DefId, Event,
    history::{
        EventArchive, HistoryError, HistoryResult, HistoryVisitor, is_causal_event,
        object_definitions,
    },
};
use kiln_types::ObjectId;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
    borrow::Borrow,
    fmt,
    ops::Range,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
const MAX_ROW: usize = 1024 * 1024;

pub struct EventSpool {
    // Close SQLite before TempDir removes files, including on Windows.
    writer: Mutex<Connection>,
    directory: tempfile::TempDir,
    end: AtomicU64,
}
impl fmt::Debug for EventSpool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventSpool")
            .field("directory", &self.directory.path())
            .field("acknowledged_end", &self.end.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}
fn archive(error: impl fmt::Display) -> HistoryError {
    HistoryError::Archive(error.to_string())
}
impl EventSpool {
    /// Scratch storage remains private and is removed when the last archive
    /// handle drops. A process crash can leave scratch; it is not committed game
    /// evidence and must never increase statistical counters during recovery.
    pub fn create(workspace: &Workspace) -> Result<Arc<Self>> {
        Self::create_in(&workspace.root().join(".kiln"))
    }
    pub(super) fn create_in(parent: &Path) -> Result<Arc<Self>> {
        let directory = tempfile::Builder::new()
            .prefix("event-spool-")
            .tempdir_in(parent)?;
        super::private_directory(directory.path())?;
        let writer = Connection::open(directory.path().join("events.sqlite"))?;
        writer.busy_timeout(std::time::Duration::from_secs(5))?;
        writer.pragma_update(None, "journal_mode", "WAL")?;
        writer.pragma_update(None, "synchronous", "FULL")?;
        writer.pragma_update(None, "foreign_keys", true)?;
        writer.pragma_update(None, "cache_size", -2048)?;
        writer.pragma_update(None, "wal_autocheckpoint", 64)?;
        writer.execute_batch(
            "CREATE TABLE events(seq TEXT PRIMARY KEY,data TEXT NOT NULL,sha256 TEXT NOT NULL);
             CREATE TABLE object_mentions(object TEXT NOT NULL,seq TEXT NOT NULL,
               PRIMARY KEY(object,seq), FOREIGN KEY(seq) REFERENCES events(seq));
             CREATE TABLE causes(seq TEXT PRIMARY KEY, FOREIGN KEY(seq) REFERENCES events(seq));",
        )?;
        Ok(Arc::new(Self {
            directory,
            writer: Mutex::new(writer),
            end: AtomicU64::new(0),
        }))
    }
    /// Caller supplies the exact next absolute cursor. Failed appends roll back
    /// together; acknowledgement never advances on a partial/failed batch.
    pub fn append<I>(&self, from: u64, events: I) -> HistoryResult<u64>
    where
        I: IntoIterator,
        I::Item: Borrow<Event>,
    {
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| archive("event spool writer poisoned"))?;
        if from != self.end.load(Ordering::Acquire) {
            return Err(HistoryError::Range);
        }
        let tx = writer.transaction().map_err(archive)?;
        let mut next = from;
        {
            let mut insert = tx
                .prepare_cached("INSERT INTO events VALUES(?1,?2,?3)")
                .map_err(archive)?;
            for event in events {
                let event = event.borrow();
                let data = serde_json::to_string(event).map_err(archive)?;
                if data.len() > MAX_ROW {
                    return Err(archive(
                        "event exceeds the initial 1 MiB archival row limit",
                    ));
                }
                let digest = format!("{:x}", Sha256::digest(data.as_bytes()));
                let end = next.checked_add(1).ok_or(HistoryError::Range)?;
                insert
                    .execute(params![format!("{next:020}"), data, digest])
                    .map_err(archive)?;
                for (object, _) in object_definitions(event) {
                    tx.execute(
                        "INSERT OR IGNORE INTO object_mentions VALUES(?1,?2)",
                        params![object.to_string(), format!("{next:020}")],
                    )
                    .map_err(archive)?;
                }
                if is_causal_event(event) {
                    tx.execute("INSERT INTO causes VALUES(?1)", [format!("{next:020}")])
                        .map_err(archive)?;
                }
                next = end;
            }
        }
        tx.commit().map_err(archive)?;
        self.end.store(next, Ordering::Release);
        Ok(next)
    }
    fn indexed_event(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> HistoryResult<Option<(u64, Event)>> {
        // Queries are bounded and callbacks run after releasing this lock.
        let writer = self
            .writer
            .lock()
            .map_err(|_| archive("event spool writer poisoned"))?;
        let row = writer
            .prepare_cached(sql)
            .map_err(archive)?
            .query_row(params, |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .optional()
            .map_err(archive)?;
        row.map(|(seq, data, hash)| checked_event(&seq, &data, &hash))
            .transpose()
    }
}
impl EventArchive for EventSpool {
    fn acknowledged_end(&self) -> u64 {
        self.end.load(Ordering::Acquire)
    }
    fn object_definition_at(&self, index: u64, object: ObjectId) -> HistoryResult<Option<DefId>> {
        if index >= self.acknowledged_end() {
            return Err(HistoryError::Range);
        }
        let row = self.indexed_event(
            "SELECT e.seq,e.data,e.sha256 FROM object_mentions m JOIN events e ON e.seq=m.seq
             WHERE m.object=?1 AND m.seq<=?2 ORDER BY m.seq DESC LIMIT 1",
            params![object.to_string(), format!("{index:020}")],
        )?;
        row.map(|(seq, event)| {
            if seq > index {
                return Err(HistoryError::Range);
            }
            object_definitions(&event)
                .find(|(id, _)| *id == object)
                .map(|(_, def)| def)
                .ok_or_else(|| archive("spooled object index differs from original event"))
        })
        .transpose()
    }
    fn cause_before(&self, end: u64) -> HistoryResult<Option<u64>> {
        if end > self.acknowledged_end() {
            return Err(HistoryError::Range);
        }
        let row = self.indexed_event(
            "SELECT e.seq,e.data,e.sha256 FROM causes c JOIN events e ON e.seq=c.seq
             WHERE c.seq<?1 ORDER BY c.seq DESC LIMIT 1",
            [format!("{end:020}")],
        )?;
        row.map(|(seq, event)| {
            if seq >= end || !is_causal_event(&event) {
                return Err(archive("spooled cause index differs from original event"));
            }
            Ok(seq)
        })
        .transpose()
    }
    fn visit(&self, range: Range<u64>, visitor: &mut HistoryVisitor<'_>) -> HistoryResult<()> {
        if range.start > range.end || range.end > self.acknowledged_end() {
            return Err(HistoryError::Range);
        }
        // A separate read connection avoids holding the writer mutex while a
        // caller visits rows, including nested readonly history/name lookups.
        let reader = Connection::open_with_flags(
            self.directory.path().join("events.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(archive)?;
        reader
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(archive)?;
        reader
            .pragma_update(None, "cache_size", -512)
            .map_err(archive)?;
        let mut statement = reader
            .prepare("SELECT seq,data,sha256 FROM events WHERE seq>=?1 AND seq<?2 ORDER BY seq")
            .map_err(archive)?;
        let mut rows = statement
            .query(params![
                format!("{:020}", range.start),
                format!("{:020}", range.end)
            ])
            .map_err(archive)?;
        let mut expected = range.start;
        while let Some(row) = rows.next().map_err(archive)? {
            let sequence: String = row.get(0).map_err(archive)?;
            let data: String = row.get(1).map_err(archive)?;
            let digest: String = row.get(2).map_err(archive)?;
            let (sequence, event) = checked_event(&sequence, &data, &digest)?;
            if sequence != expected {
                return Err(archive("spooled event sequence differs"));
            }
            visitor(expected, &event)?;
            expected += 1;
        }
        if expected != range.end {
            return Err(HistoryError::NotAcknowledged);
        }
        Ok(())
    }
}

fn checked_event(sequence: &str, data: &str, digest: &str) -> HistoryResult<(u64, Event)> {
    let seq: u64 = sequence.parse().map_err(archive)?;
    if sequence != format!("{seq:020}")
        || data.len() > MAX_ROW
        || format!("{:x}", Sha256::digest(data.as_bytes())) != digest
    {
        return Err(archive("spooled event identity/checksum differs"));
    }
    let event: Event = serde_json::from_str(data).map_err(archive)?;
    Ok((seq, event))
}
