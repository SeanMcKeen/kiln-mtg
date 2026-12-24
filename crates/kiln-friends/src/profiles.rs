//! Nonsecret native profile references. Credential bytes stay in the OS vault.
//! A process-scoped OS file lease and durable CAS prevent competing windows from
//! replacing the reference or losing an uncertain join/move credential record.
use crate::vault::{CredentialId, SavedPeer};
use kiln_protocol::workspace::{FriendHostingInfo, Id, U64};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    time::Duration,
};

const FORMAT: i64 = 1;
const MAX_PROFILES: i64 = 128;
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("native friend profile storage is unavailable")]
    Storage,
    #[error("native friend profile references are corrupt or unsupported")]
    Corrupt,
    #[error("friend profile is open in another window or process")]
    Busy,
    #[error("friend profile changed; reload its original reference")]
    Conflict,
    #[error("friend profile does not exist")]
    NotFound,
    #[error("recover the staged credential or clean up the retired record before continuing")]
    RecoveryRequired,
    #[error("native friend profile limit reached")]
    Limit,
    #[error("credential proof does not match the staged profile and session")]
    Scope,
}
pub type Result<T> = std::result::Result<T, ProfileError>;
mod session;
pub use session::{ProfileSession, SessionError};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileState {
    #[default]
    Active,
    Forgetting,
}
/// Only public scope and opaque account identifiers may be serialized here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub revision: U64,
    pub session_id: Id,
    pub address: String,
    pub root_sha256: String,
    pub current: Option<String>,
    pub staged: Option<String>,
    pub retired: Option<String>,
    #[serde(default)]
    pub state: ProfileState,
}
/// Keep this guard for the entire native guest connection, including reconnect.
#[derive(Debug)]
pub struct ProfileLease {
    id: CredentialId,
    root: PathBuf,
    _file: File,
}
impl ProfileLease {
    pub fn id(&self) -> CredentialId {
        self.id
    }
}
pub struct Registry {
    db: Connection,
    root: PathBuf,
}
/// Proof that the OS read-back is the durable current reference, with its process
/// lease held. Borrowing the registry prevents local publication changes while a
/// network action uses this proof. No renderer can serialize or construct it.
pub struct PublishedPeer<'a> {
    _registry: &'a Registry,
    _lease: &'a ProfileLease,
    peer: &'a SavedPeer,
}
impl std::fmt::Debug for PublishedPeer<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PublishedPeer([REDACTED])")
    }
}
impl PublishedPeer<'_> {
    pub(crate) fn peer(&self) -> &SavedPeer {
        self.peer
    }
}
impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeFriendProfiles([PATH REDACTED])")
    }
}
fn storage<T>(_: T) -> ProfileError {
    ProfileError::Storage
}
fn id(value: &str) -> Result<CredentialId> {
    CredentialId::parse(value).map_err(|_| ProfileError::Corrupt)
}
fn checked(row: &Profile) -> Result<()> {
    id(&row.id)?;
    if row.revision.0 == 0
        || row.revision.0 > i64::MAX as u64
        || row.address.len() > 128
        || row.root_sha256.len() != 64
        || !row
            .root_sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ProfileError::Corrupt);
    }
    for value in [&row.current, &row.staged, &row.retired]
        .into_iter()
        .flatten()
    {
        id(value)?;
    }
    if row.current.is_none() && row.staged.is_none() {
        return Err(ProfileError::Corrupt);
    }
    if row.current.is_some() && (row.current == row.staged || row.current == row.retired)
        || row.staged.is_some() && row.staged == row.retired
    {
        return Err(ProfileError::Corrupt);
    }
    Ok(())
}
fn encoded(row: &Profile) -> Result<(Vec<u8>, String)> {
    checked(row)?;
    let bytes = serde_json::to_vec(row).map_err(storage)?;
    let checksum = format!("{:x}", Sha256::digest(&bytes));
    Ok((bytes, checksum))
}
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(storage)
}
impl Registry {
    pub fn published<'a>(
        &'a self,
        lease: &'a ProfileLease,
        peer: &'a SavedPeer,
    ) -> Result<PublishedPeer<'a>> {
        self.authorized(lease)?;
        let row = self.get(lease.id)?;
        if row.state != ProfileState::Active || row.staged.is_some() {
            return Err(ProfileError::RecoveryRequired);
        }
        if row.current.as_deref() != Some(&peer.id().to_string())
            || row.session_id != peer.pairing().session_id
            || row.root_sha256 != peer.pairing().root_sha256
            || row.address != peer.pairing().address
        {
            return Err(ProfileError::Scope);
        }
        Ok(PublishedPeer {
            _registry: self,
            _lease: lease,
            peer,
        })
    }
    /// The directory is chosen by native app configuration, never renderer input.
    pub fn open(root: &Path) -> Result<Self> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(root).map_err(storage)?;
        let root = std::fs::canonicalize(root).map_err(storage)?;
        let path = root.join("friend-profiles.sqlite");
        let file = private_file(&path)?;
        drop(file);
        let mut db = Connection::open(&path).map_err(storage)?;
        db.busy_timeout(Duration::from_millis(50))
            .map_err(storage)?;
        db.pragma_update(None, "journal_mode", "WAL")
            .map_err(storage)?;
        db.pragma_update(None, "synchronous", "FULL")
            .map_err(storage)?;
        let mode: String = db
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(storage)?;
        let synchronous: i64 = db
            .pragma_query_value(None, "synchronous", |row| row.get(0))
            .map_err(storage)?;
        if mode != "wal" || synchronous != 2 {
            return Err(ProfileError::Storage);
        }
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(storage)?;
        if version == 0 {
            let tables: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                    [],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if tables != 0 {
                return Err(ProfileError::Corrupt);
            }
            tx.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY,revision INTEGER NOT NULL,body BLOB NOT NULL,checksum TEXT NOT NULL);PRAGMA user_version=1;").map_err(storage)?;
        } else if version != FORMAT {
            return Err(ProfileError::Corrupt);
        }
        tx.commit().map_err(storage)?;
        Ok(Self { db, root })
    }
    pub fn lease(&self, profile_id: CredentialId) -> Result<ProfileLease> {
        let file = private_file(&self.root.join(format!("{profile_id}.lock")))?;
        file.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => ProfileError::Busy,
            _ => ProfileError::Storage,
        })?;
        Ok(ProfileLease {
            id: profile_id,
            root: self.root.clone(),
            _file: file,
        })
    }
    fn authorized(&self, lease: &ProfileLease) -> Result<()> {
        if self.root != lease.root {
            Err(ProfileError::Scope)
        } else {
            Ok(())
        }
    }
    pub fn get(&self, profile_id: CredentialId) -> Result<Profile> {
        let raw: Option<(i64, Vec<u8>, String)> = self
            .db
            .query_row(
                "SELECT revision,body,checksum FROM profiles WHERE id=?1",
                [profile_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        let (revision, bytes, checksum) = raw.ok_or(ProfileError::NotFound)?;
        if bytes.len() > 4096 || checksum != format!("{:x}", Sha256::digest(&bytes)) {
            return Err(ProfileError::Corrupt);
        }
        let row: Profile = serde_json::from_slice(&bytes).map_err(|_| ProfileError::Corrupt)?;
        checked(&row)?;
        if row.id != profile_id.to_string() || revision <= 0 || row.revision.0 != revision as u64 {
            return Err(ProfileError::Corrupt);
        }
        Ok(row)
    }
    pub fn list(&self) -> Result<Vec<Profile>> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM profiles ORDER BY id LIMIT 129")
            .map_err(storage)?;
        let ids = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        if ids.len() > MAX_PROFILES as usize {
            return Err(ProfileError::Limit);
        }
        ids.into_iter().map(|value| self.get(id(&value)?)).collect()
    }
    /// Commit this staging pointer before attempting the OS credential write.
    pub fn create(
        &mut self,
        lease: &ProfileLease,
        info: &FriendHostingInfo,
        credential: CredentialId,
    ) -> Result<Profile> {
        self.authorized(lease)?;
        let row = Profile {
            id: lease.id.to_string(),
            revision: 1.into(),
            session_id: info.session_id,
            address: info.address.clone(),
            root_sha256: info.root_sha256.clone(),
            current: None,
            staged: Some(credential.to_string()),
            retired: None,
            state: ProfileState::Active,
        };
        let (bytes, checksum) = encoded(&row)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
            .map_err(storage)?;
        if count >= MAX_PROFILES {
            return Err(ProfileError::Limit);
        }
        if tx
            .execute(
                "INSERT OR IGNORE INTO profiles(id,revision,body,checksum) VALUES(?1,1,?2,?3)",
                params![row.id, bytes, checksum],
            )
            .map_err(storage)?
            != 1
        {
            return Err(ProfileError::Conflict);
        }
        tx.commit().map_err(storage)?;
        Ok(row)
    }
    fn write(&mut self, lease: &ProfileLease, expected: U64, mut row: Profile) -> Result<Profile> {
        self.authorized(lease)?;
        if row.id != lease.id.to_string() {
            return Err(ProfileError::Scope);
        }
        row.revision = expected
            .0
            .checked_add(1)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or(ProfileError::Limit)?
            .into();
        let (bytes, checksum) = encoded(&row)?;
        if self
            .db
            .execute(
                "UPDATE profiles SET revision=?1,body=?2,checksum=?3 WHERE id=?4 AND revision=?5",
                params![
                    row.revision.0 as i64,
                    bytes,
                    checksum,
                    row.id,
                    expected.0 as i64
                ],
            )
            .map_err(storage)?
            != 1
        {
            return Err(ProfileError::Conflict);
        }
        Ok(row)
    }
    pub fn stage(
        &mut self,
        lease: &ProfileLease,
        expected: U64,
        credential: CredentialId,
    ) -> Result<Profile> {
        let mut row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.state != ProfileState::Active || row.staged.is_some() || row.retired.is_some() {
            return Err(ProfileError::RecoveryRequired);
        }
        if row.current.as_deref() == Some(&credential.to_string()) {
            return Err(ProfileError::Scope);
        }
        row.staged = Some(credential.to_string());
        self.write(lease, expected, row)
    }
    /// A read-back proof must match staged account, session, and credential lineage.
    pub fn promote(
        &mut self,
        lease: &ProfileLease,
        expected: U64,
        proof: &SavedPeer,
    ) -> Result<Profile> {
        let mut row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.state != ProfileState::Active || row.retired.is_some() {
            return Err(ProfileError::RecoveryRequired);
        }
        if row.staged.as_deref() != Some(&proof.id().to_string())
            || row.session_id != proof.pairing().session_id
            || proof.parent().map(|id| id.to_string()) != row.current
            || row.current.is_none()
                && (row.root_sha256 != proof.pairing().root_sha256
                    || row.address != proof.pairing().address)
        {
            return Err(ProfileError::Scope);
        }
        row.retired = row.current.take();
        row.current = row.staged.take();
        row.address = proof.pairing().address.clone();
        row.root_sha256 = proof.pairing().root_sha256.clone();
        self.write(lease, expected, row)
    }
    /// Call only after OS deletion succeeds. A failed cleanup stays discoverable.
    pub fn retired_deleted(
        &mut self,
        lease: &ProfileLease,
        expected: U64,
        deleted: CredentialId,
    ) -> Result<Profile> {
        let mut row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.retired.as_deref() != Some(&deleted.to_string()) {
            return Err(ProfileError::Scope);
        }
        row.retired = None;
        self.write(lease, expected, row)
    }
    /// Explicitly discard an unpublished staged change only after its OS item is
    /// deleted. The durable current record (including any older pending move)
    /// remains authoritative. This is never a way to clear a published move.
    pub fn staged_deleted(
        &mut self,
        lease: &ProfileLease,
        expected: U64,
        deleted: CredentialId,
    ) -> Result<Profile> {
        let mut row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.state != ProfileState::Active
            || row.current.is_none()
            || row.retired.is_some()
            || row.staged.as_deref() != Some(&deleted.to_string())
        {
            return Err(ProfileError::RecoveryRequired);
        }
        row.staged = None;
        self.write(lease, expected, row)
    }
    /// Commit the tombstone before deleting any OS items. Reconnect/moves must
    /// reject Forgetting even if some credential entries remain accessible.
    pub fn begin_forget(&mut self, lease: &ProfileLease, expected: U64) -> Result<Profile> {
        let mut row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.state == ProfileState::Forgetting {
            return Ok(row);
        }
        row.state = ProfileState::Forgetting;
        self.write(lease, expected, row)
    }
    /// Native caller invokes only after deleting current/staged/retired entries.
    /// Repeating those OS deletes after a crash is safe; missing items succeed.
    pub fn finish_forget(&mut self, lease: &ProfileLease, expected: U64) -> Result<()> {
        self.authorized(lease)?;
        let row = self.get(lease.id)?;
        if row.revision != expected {
            return Err(ProfileError::Conflict);
        }
        if row.state != ProfileState::Forgetting {
            return Err(ProfileError::RecoveryRequired);
        }
        if self
            .db
            .execute(
                "DELETE FROM profiles WHERE id=?1 AND revision=?2",
                params![row.id, expected.0 as i64],
            )
            .map_err(storage)?
            != 1
        {
            return Err(ProfileError::Conflict);
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "host"))]
mod tests;
