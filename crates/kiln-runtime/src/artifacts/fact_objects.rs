//! Disposable disk-backed metric associations. This is derived scratch, never
//! original evidence: no fsync/commit acknowledgement depends on this database.
use super::private_directory;
use crate::Result;
use kiln_engine::{
    DefId,
    history::{HistoryError, HistoryResult},
};
use kiln_sim::experiment::facts::ObjectFactStore;
use kiln_types::ObjectId;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug)]
pub(super) struct DiskObjectFacts {
    // Connection closes before removal on all supported platforms.
    connection: Connection,
    _directory: tempfile::TempDir,
}
fn failure(error: impl std::fmt::Display) -> HistoryError {
    HistoryError::Archive(format!("metric object scratch: {error}"))
}
impl DiskObjectFacts {
    pub fn create(parent: &Path) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("fact-objects-")
            .tempdir_in(parent)?;
        private_directory(directory.path())?;
        let connection = Connection::open(directory.path().join("objects.sqlite"))?;
        connection.pragma_update(None, "journal_mode", "OFF")?;
        connection.pragma_update(None, "synchronous", "OFF")?;
        connection.pragma_update(None, "cache_size", -2048)?;
        // One disposable transaction avoids a per-event commit. Never reopen or
        // recover this map after interruption; rebuild from original events.
        connection.execute_batch("CREATE TABLE objects(object TEXT PRIMARY KEY,data TEXT NOT NULL,sha256 TEXT NOT NULL); BEGIN;")?;
        Ok(Self {
            connection,
            _directory: directory,
        })
    }
}
impl ObjectFactStore for DiskObjectFacts {
    fn remember(&mut self, object: ObjectId, def: DefId, seat: usize) -> HistoryResult<()> {
        let data = serde_json::to_string(&(def, seat)).map_err(failure)?;
        let digest = format!("{:x}", Sha256::digest(data.as_bytes()));
        self.connection
            .prepare_cached(
                "INSERT INTO objects VALUES(?1,?2,?3) ON CONFLICT(object)
             DO UPDATE SET data=excluded.data,sha256=excluded.sha256",
            )
            .map_err(failure)?
            .execute(params![object.to_string(), data, digest])
            .map_err(failure)?;
        Ok(())
    }
    fn lookup(&self, object: ObjectId) -> HistoryResult<Option<(DefId, usize)>> {
        let row = self
            .connection
            .prepare_cached("SELECT data,sha256 FROM objects WHERE object=?1")
            .map_err(failure)?
            .query_row([object.to_string()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .optional()
            .map_err(failure)?;
        row.map(|(data, digest)| {
            if data.len() > 128 || format!("{:x}", Sha256::digest(data.as_bytes())) != digest {
                return Err(failure("association checksum differs"));
            }
            serde_json::from_str(&data).map_err(failure)
        })
        .transpose()
    }
}
