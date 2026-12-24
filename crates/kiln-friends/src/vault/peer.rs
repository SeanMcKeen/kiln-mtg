use super::*;
use crate::tls;
use kiln_protocol::workspace::{
    ErrorCode, FriendHostingInfo, FriendMutationParams, FriendMutationReceipt, FriendSecret,
    WorkspaceError,
};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Clone, Serialize, Deserialize)]
enum Format {
    #[serde(rename = "kiln-friend-credential/1")]
    V1,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: Format,
    pairing: FriendHostingInfo,
    invitation: FriendSecret,
    reconnect: FriendSecret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_move: Option<FriendMutationParams>,
}
/// Created only after validated native storage/read-back, never a renderer DTO.
pub struct SavedPeer {
    verified: VerifiedRecord,
    record: Record,
}
impl std::fmt::Debug for SavedPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedPeer([REDACTED])")
    }
}
impl SavedPeer {
    /// Pure native preflight before creating any profile reference or OS entry.
    pub fn validate_input(
        info: &FriendHostingInfo,
        approved: &str,
        invitation: &FriendSecret,
    ) -> Result<()> {
        pairing(info, approved)?;
        token(invitation, "kiln-invite-1")
    }
    pub fn id(&self) -> CredentialId {
        self.verified.id()
    }
    pub fn pairing(&self) -> &FriendHostingInfo {
        &self.record.pairing
    }
    pub fn parent(&self) -> Option<CredentialId> {
        self.record
            .parent
            .as_deref()
            .and_then(|value| CredentialId::parse(value).ok())
    }
    pub fn pending_move(&self) -> Option<&FriendMutationParams> {
        self.record.pending_move.as_ref()
    }
    pub(crate) fn invitation(&self) -> &FriendSecret {
        &self.record.invitation
    }
    pub(crate) fn reconnect(&self) -> &FriendSecret {
        &self.record.reconnect
    }
}
fn pairing(info: &FriendHostingInfo, approved: &str) -> Result<()> {
    if approved.len() != 64 || approved != info.root_sha256 {
        return Err(VaultError::InvalidPairing);
    }
    let address: SocketAddr = info
        .address
        .parse()
        .map_err(|_| VaultError::InvalidPairing)?;
    if address.port() == 0 {
        return Err(VaultError::InvalidPairing);
    }
    tls::validate_address(address).map_err(|_| VaultError::InvalidPairing)?;
    tls::client_config(&info.root_certificate, approved).map_err(|_| VaultError::InvalidPairing)?;
    Ok(())
}
fn token(value: &FriendSecret, prefix: &str) -> Result<()> {
    let mut parts = value.expose_secret().split(':');
    if parts.next() != Some(prefix) {
        return Err(VaultError::InvalidRecord);
    }
    let id = parts.next().ok_or(VaultError::InvalidRecord)?;
    CredentialId::parse(id).map_err(|_| VaultError::InvalidRecord)?;
    let hex = parts.next().ok_or(VaultError::InvalidRecord)?;
    if parts.next().is_some()
        || hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(VaultError::InvalidRecord);
    }
    Ok(())
}
fn decode(verified: VerifiedRecord) -> Result<SavedPeer> {
    let record: Record =
        serde_json::from_slice(verified.expose()).map_err(|_| VaultError::InvalidRecord)?;
    pairing(&record.pairing, &record.pairing.root_sha256)?;
    token(&record.invitation, "kiln-invite-1")?;
    token(&record.reconnect, "kiln-reconnect-1")?;
    if let Some(parent) = &record.parent {
        CredentialId::parse(parent).map_err(|_| VaultError::InvalidRecord)?;
        if parent == &verified.id().to_string() {
            return Err(VaultError::InvalidRecord);
        }
    }
    if let Some(pending) = &record.pending_move {
        valid_move(pending, &record.pairing)?;
    }
    Ok(SavedPeer { verified, record })
}
impl<S: CredentialStore> Vault<S> {
    /// The caller persists id before this call, then calls Client::join_saved only
    /// with the returned proof. Approval must come from the user's trusted channel.
    pub fn prepare_peer(
        &self,
        id: CredentialId,
        info: FriendHostingInfo,
        approved_full_fingerprint: &str,
        invitation: FriendSecret,
    ) -> Result<SavedPeer> {
        SavedPeer::validate_input(&info, approved_full_fingerprint, &invitation)?;
        let mut random = Zeroizing::new([0u8; 32]);
        getrandom::fill(random.as_mut()).map_err(|_| VaultError::Randomness)?;
        use std::fmt::Write;
        let mut encoded = Zeroizing::new(format!("kiln-reconnect-1:{}:", uuid::Uuid::new_v4()));
        for byte in random.iter() {
            write!(&mut *encoded, "{byte:02x}").map_err(|_| VaultError::Randomness)?;
        }
        let reconnect = FriendSecret::new(encoded.as_str().to_owned())
            .map_err(|_| VaultError::InvalidRecord)?;
        self.persist_peer(
            id,
            &Record {
                format: Format::V1,
                pairing: info,
                invitation,
                reconnect,
                parent: None,
                pending_move: None,
            },
        )
    }
    fn persist_peer(&self, id: CredentialId, record: &Record) -> Result<SavedPeer> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(record).map_err(|_| VaultError::InvalidRecord)?);
        decode(self.create_verified(id, &bytes)?)
    }
    pub fn recover_peer(&self, id: CredentialId) -> Result<Option<SavedPeer>> {
        self.recover(id)?.map(decode).transpose()
    }
    /// Explicit new root/address approval creates a new immutable record. Keep the
    /// original id until the new reference is saved; failure never deletes it.
    pub fn approve_replacement(
        &self,
        new_id: CredentialId,
        original: &SavedPeer,
        info: FriendHostingInfo,
        approved_full_fingerprint: &str,
    ) -> Result<SavedPeer> {
        if info.session_id != original.pairing().session_id {
            return Err(VaultError::InvalidPairing);
        }
        pairing(&info, approved_full_fingerprint)?;
        let mut record = original.record.clone();
        record.pairing = info;
        record.parent = Some(original.id().to_string());
        self.persist_peer(new_id, &record)
    }
    /// Save and promote this record before sending the contained exact request.
    pub fn checkpoint_move(
        &self,
        new_id: CredentialId,
        original: &SavedPeer,
        request: FriendMutationParams,
    ) -> Result<SavedPeer> {
        if original.pending_move().is_some() {
            return Err(VaultError::PendingMove);
        }
        valid_move(&request, original.pairing())?;
        let mut record = original.record.clone();
        record.pending_move = Some(request);
        record.parent = Some(original.id().to_string());
        self.persist_peer(new_id, &record)
    }
    pub fn checkpoint_acknowledged(
        &self,
        new_id: CredentialId,
        original: &SavedPeer,
        receipt: &FriendMutationReceipt,
    ) -> Result<SavedPeer> {
        let pending = original.pending_move().ok_or(VaultError::InvalidReceipt)?;
        if receipt.session_id != pending.session_id
            || pending.expected_revision.0.checked_add(1) != Some(receipt.revision.0)
        {
            return Err(VaultError::InvalidReceipt);
        }
        self.clear_move(new_id, original)
    }
    /// Only definite native server rejections can release a pending action. Queue,
    /// transport, permission and internal failures may hide a previously accepted
    /// request and therefore never authorize a different move/key.
    pub fn checkpoint_rejected(
        &self,
        new_id: CredentialId,
        original: &SavedPeer,
        error: &WorkspaceError,
    ) -> Result<SavedPeer> {
        if original.pending_move().is_none()
            || error.retryable
            || !matches!(
                error.code,
                ErrorCode::ValidationFailed
                    | ErrorCode::RevisionConflict
                    | ErrorCode::StaleDecision
                    | ErrorCode::ControllerRequired
                    | ErrorCode::InvalidTransition
            )
        {
            return Err(VaultError::InvalidReceipt);
        }
        self.clear_move(new_id, original)
    }
    fn clear_move(&self, new_id: CredentialId, original: &SavedPeer) -> Result<SavedPeer> {
        let mut record = original.record.clone();
        record.pending_move = None;
        record.parent = Some(original.id().to_string());
        self.persist_peer(new_id, &record)
    }
}
fn valid_move(request: &FriendMutationParams, info: &FriendHostingInfo) -> Result<()> {
    if request.session_id != info.session_id
        || request.idempotency_key.is_empty()
        || request.idempotency_key.len() > 256
        || request.expected_revision.0 == 0
    {
        return Err(VaultError::InvalidRecord);
    }
    Ok(())
}
