//! Native immutable credential records. Never use a workspace/renderer file fallback.
//! Calls may block on OS authentication; run them on a dedicated blocking worker.
use zeroize::Zeroizing;

#[cfg(all(target_os = "macos", feature = "credentials"))]
const SERVICE: &str = "org.kiln.friends.credentials.v1";
pub const MAX_RECORD_BYTES: usize = 128 * 1024;
pub type SecretBytes = Zeroizing<Vec<u8>>;
mod peer;
pub use peer::SavedPeer;

/// Nonsecret random identifier, safe to persist before writing a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CredentialId(uuid::Uuid);
impl CredentialId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
    pub fn parse(value: &str) -> Result<Self> {
        let id = uuid::Uuid::parse_str(value).map_err(|_| VaultError::InvalidId)?;
        if id.is_nil() || value != id.to_string() {
            return Err(VaultError::InvalidId);
        }
        Ok(Self(id))
    }
    #[cfg(all(target_os = "macos", feature = "credentials"))]
    fn account(self) -> String {
        format!("record-v1:{}", self.0)
    }
}
impl Default for CredentialId {
    fn default() -> Self {
        Self::new()
    }
}
impl std::fmt::Display for CredentialId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("invalid native credential identifier")]
    InvalidId,
    #[error("credential record must be 1–131072 bytes")]
    RecordSize,
    #[error("credential already exists; recover the original record")]
    AlreadyExists,
    #[error("credential storage is locked or requires an interactive login")]
    Locked,
    #[error("credential storage access was denied or cancelled")]
    Denied,
    #[error("native credential storage is unavailable; no file fallback is permitted")]
    Unavailable,
    #[error("credential read-back did not match; do not send Join")]
    ReadbackMismatch,
    #[error("pairing requires the approved full root fingerprint and a valid direct host address")]
    InvalidPairing,
    #[error("stored friend credential format or scope is invalid")]
    InvalidRecord,
    #[error("secure reconnect randomness is unavailable")]
    Randomness,
    #[error("recover the original pending friend action before creating another")]
    PendingMove,
    #[error("friend action acknowledgement does not prove the original outcome")]
    InvalidReceipt,
    #[error("native credential storage rejected its request; no credential was sent")]
    NativeRequestRejected,
}
pub type Result<T> = std::result::Result<T, VaultError>;

/// Create MUST be atomic and fail on duplicate. No update/upsert operation exists.
/// Implementations return only sanitized status errors, never payloads or OS paths.
pub trait CredentialStore: Send + Sync {
    fn create(&self, id: CredentialId, value: &[u8]) -> Result<()>;
    fn read(&self, id: CredentialId) -> Result<Option<Zeroizing<Vec<u8>>>>;
    fn delete(&self, id: CredentialId) -> Result<()>;
}
impl<S: CredentialStore + ?Sized> CredentialStore for std::sync::Arc<S> {
    fn create(&self, id: CredentialId, value: &[u8]) -> Result<()> {
        (**self).create(id, value)
    }
    fn read(&self, id: CredentialId) -> Result<Option<Zeroizing<Vec<u8>>>> {
        (**self).read(id)
    }
    fn delete(&self, id: CredentialId) -> Result<()> {
        (**self).delete(id)
    }
}

pub struct Vault<S: CredentialStore> {
    store: S,
}
impl<S: CredentialStore> std::fmt::Debug for Vault<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CredentialVault([REDACTED])")
    }
}
/// Proof that an exact record was read back. It is not serializable or clonable.
pub struct VerifiedRecord {
    id: CredentialId,
    bytes: Zeroizing<Vec<u8>>,
}
impl std::fmt::Debug for VerifiedRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VerifiedCredentialRecord([REDACTED])")
    }
}
impl VerifiedRecord {
    pub fn id(&self) -> CredentialId {
        self.id
    }
    /// Native-only access. Do not return these bytes through a renderer bridge.
    pub fn expose(&self) -> &[u8] {
        &self.bytes
    }
}
fn valid(value: &[u8]) -> Result<()> {
    if value.is_empty() || value.len() > MAX_RECORD_BYTES {
        Err(VaultError::RecordSize)
    } else {
        Ok(())
    }
}
impl<S: CredentialStore> Vault<S> {
    pub fn new(store: S) -> Self {
        Self { store }
    }
    /// Persist the nonsecret id first. On an uncertain failure, recover this id;
    /// never generate replacement reconnect credentials and overwrite the record.
    pub fn create_verified(&self, id: CredentialId, value: &[u8]) -> Result<VerifiedRecord> {
        valid(value)?;
        self.store.create(id, value)?;
        let bytes = self.store.read(id)?.ok_or(VaultError::ReadbackMismatch)?;
        valid(&bytes)?;
        if bytes.as_slice() != value {
            return Err(VaultError::ReadbackMismatch);
        }
        Ok(VerifiedRecord { id, bytes })
    }
    pub fn recover(&self, id: CredentialId) -> Result<Option<VerifiedRecord>> {
        let Some(bytes) = self.store.read(id)? else {
            return Ok(None);
        };
        valid(&bytes)?;
        Ok(Some(VerifiedRecord { id, bytes }))
    }
    /// Explicit native Forget only. Deletion does not revoke the host membership.
    pub fn forget(&self, id: CredentialId) -> Result<()> {
        self.store.delete(id)
    }
}

#[derive(Default)]
pub struct OsCredentialStore {
    #[cfg(all(target_os = "macos", feature = "credentials"))]
    keychain: std::sync::Mutex<Option<security_framework::os::macos::keychain::SecKeychain>>,
}
impl std::fmt::Debug for OsCredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OsCredentialStore([REDACTED])")
    }
}

#[cfg(all(target_os = "macos", feature = "credentials"))]
mod macos;
#[cfg(not(all(target_os = "macos", feature = "credentials")))]
impl CredentialStore for OsCredentialStore {
    fn create(&self, _: CredentialId, _: &[u8]) -> Result<()> {
        Err(VaultError::Unavailable)
    }
    fn read(&self, _: CredentialId) -> Result<Option<Zeroizing<Vec<u8>>>> {
        Err(VaultError::Unavailable)
    }
    fn delete(&self, _: CredentialId) -> Result<()> {
        Err(VaultError::Unavailable)
    }
}

#[cfg(test)]
mod tests;
