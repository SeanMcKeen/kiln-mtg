//! Ordered native storage operations. The networking actor owns one session and
//! calls Client::*_published only after these operations finish successfully.
use super::*;
use crate::vault::{CredentialStore, Vault, VaultError};
use kiln_protocol::workspace::{
    FriendMutationParams, FriendMutationReceipt, FriendSecret, WorkspaceError,
};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error("native credential worker stopped; recover the staged reference")]
    Worker,
}
type SessionResult<T> = std::result::Result<T, SessionError>;
pub struct ProfileSession<S: CredentialStore + 'static> {
    registry: Registry,
    lease: Arc<ProfileLease>,
    vault: Arc<Vault<S>>,
    peer: Option<Arc<SavedPeer>>,
}
impl<S: CredentialStore> std::fmt::Debug for ProfileSession<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativeProfileSession([REDACTED])")
    }
}
impl<S: CredentialStore + 'static> ProfileSession<S> {
    /// Input must already be reviewed/validated. Only nonsecret metadata is
    /// committed here; caller receives a recoverable id before any OS operation.
    pub fn create(
        root: &Path,
        vault: Arc<Vault<S>>,
        info: &FriendHostingInfo,
    ) -> SessionResult<Self> {
        let mut registry = Registry::open(root)?;
        let lease = Arc::new(registry.lease(CredentialId::new())?);
        registry.create(&lease, info, CredentialId::new())?;
        Ok(Self {
            registry,
            lease,
            vault,
            peer: None,
        })
    }
    pub fn open(root: &Path, vault: Arc<Vault<S>>, id: CredentialId) -> SessionResult<Self> {
        let registry = Registry::open(root)?;
        let lease = Arc::new(registry.lease(id)?);
        registry.get(id)?;
        Ok(Self {
            registry,
            lease,
            vault,
            peer: None,
        })
    }
    pub fn reference(&self) -> SessionResult<Profile> {
        Ok(self.registry.get(self.lease.id())?)
    }
    pub fn published(&self) -> SessionResult<PublishedPeer<'_>> {
        let peer = self.peer.as_deref().ok_or(ProfileError::RecoveryRequired)?;
        Ok(self.registry.published(&self.lease, peer)?)
    }
    pub fn peer(&self) -> SessionResult<&SavedPeer> {
        self.published()?;
        self.peer
            .as_deref()
            .ok_or(ProfileError::RecoveryRequired.into())
    }
    /// A blocking OS call retains the OS profile lease even if its awaiting
    /// network task is cancelled. No second window may replace that account while
    /// an old native Keychain operation is still running.
    async fn os<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Vault<S>) -> std::result::Result<T, VaultError> + Send + 'static,
    ) -> SessionResult<T> {
        let vault = Arc::clone(&self.vault);
        let lease = Arc::clone(&self.lease);
        tokio::task::spawn_blocking(move || {
            let _lease = lease;
            operation(&vault)
        })
        .await
        .map_err(|_| SessionError::Worker)?
        .map_err(Into::into)
    }
    pub async fn prepare_initial(
        &mut self,
        info: FriendHostingInfo,
        approved: String,
        invitation: FriendSecret,
    ) -> SessionResult<()> {
        let row = self.reference()?;
        if row.state != ProfileState::Active
            || row.current.is_some()
            || row.session_id != info.session_id
            || row.address != info.address
            || row.root_sha256 != info.root_sha256
        {
            return Err(ProfileError::Scope.into());
        }
        let credential = id(row
            .staged
            .as_deref()
            .ok_or(ProfileError::RecoveryRequired)?)?;
        let peer = self
            .os(move |vault| {
                if let Some(saved) = vault.recover_peer(credential)? {
                    // Recover original credentials; never replace them with a newly
                    // pasted invitation or reconnect secret after an uncertain write.
                    if saved.pairing() != &info || approved != info.root_sha256 {
                        return Err(VaultError::InvalidPairing);
                    }
                    Ok(saved)
                } else {
                    vault.prepare_peer(credential, info, &approved, invitation)
                }
            })
            .await?;
        self.registry.promote(&self.lease, row.revision, &peer)?;
        self.peer = Some(Arc::new(peer));
        Ok(())
    }
    pub async fn recover(&mut self) -> SessionResult<()> {
        let mut row = self.reference()?;
        if row.state != ProfileState::Active {
            return Err(ProfileError::RecoveryRequired.into());
        }
        if let Some(staged) = row.staged.as_deref() {
            let staged = id(staged)?;
            let peer = self
                .os(move |vault| vault.recover_peer(staged))
                .await?
                .ok_or(ProfileError::RecoveryRequired)?;
            row = self.registry.promote(&self.lease, row.revision, &peer)?;
        }
        let current = id(row
            .current
            .as_deref()
            .ok_or(ProfileError::RecoveryRequired)?)?;
        let peer = self
            .os(move |vault| vault.recover_peer(current))
            .await?
            .ok_or(ProfileError::RecoveryRequired)?;
        self.registry.published(&self.lease, &peer)?;
        self.peer = Some(Arc::new(peer));
        self.cleanup_retired().await
    }
    pub async fn cleanup_retired(&mut self) -> SessionResult<()> {
        let row = self.reference()?;
        let Some(retired) = row.retired.as_deref() else {
            return Ok(());
        };
        let retired = id(retired)?;
        self.os(move |vault| vault.forget(retired)).await?;
        self.registry
            .retired_deleted(&self.lease, row.revision, retired)?;
        Ok(())
    }
    async fn checkpoint(
        &mut self,
        operation: impl FnOnce(
            &Vault<S>,
            CredentialId,
            &SavedPeer,
        ) -> std::result::Result<SavedPeer, VaultError>
        + Send
        + 'static,
    ) -> SessionResult<()> {
        self.cleanup_retired().await?;
        let original = Arc::clone(self.peer.as_ref().ok_or(ProfileError::RecoveryRequired)?);
        self.registry.published(&self.lease, &original)?;
        let row = self.reference()?;
        let next = CredentialId::new();
        let staged = self.registry.stage(&self.lease, row.revision, next)?;
        let peer = self
            .os(move |vault| operation(vault, next, &original))
            .await?;
        self.registry.promote(&self.lease, staged.revision, &peer)?;
        self.peer = Some(Arc::new(peer));
        self.cleanup_retired().await
    }
    pub async fn prepare_move(&mut self, request: FriendMutationParams) -> SessionResult<()> {
        let peer = self.peer()?;
        if peer.pending_move().is_some() {
            return Err(VaultError::PendingMove.into());
        }
        if request.session_id != peer.pairing().session_id
            || request.idempotency_key.is_empty()
            || request.idempotency_key.len() > 256
            || request.expected_revision.0 == 0
        {
            return Err(VaultError::InvalidRecord.into());
        }
        self.checkpoint(move |vault, next, original| vault.checkpoint_move(next, original, request))
            .await
    }
    /// receipt must be the correlated native socket response, never renderer input.
    pub async fn acknowledge_move(&mut self, receipt: FriendMutationReceipt) -> SessionResult<()> {
        let pending = self
            .peer()?
            .pending_move()
            .ok_or(VaultError::InvalidReceipt)?;
        if receipt.session_id != pending.session_id
            || pending.expected_revision.0.checked_add(1) != Some(receipt.revision.0)
        {
            return Err(VaultError::InvalidReceipt.into());
        }
        self.checkpoint(move |vault, next, original| {
            vault.checkpoint_acknowledged(next, original, &receipt)
        })
        .await
    }
    pub async fn reject_move(&mut self, error: WorkspaceError) -> SessionResult<()> {
        use kiln_protocol::workspace::ErrorCode;
        if self.peer()?.pending_move().is_none()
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
            return Err(VaultError::InvalidReceipt.into());
        }
        self.checkpoint(move |vault, next, original| {
            vault.checkpoint_rejected(next, original, &error)
        })
        .await
    }
    pub async fn approve_replacement(
        &mut self,
        info: FriendHostingInfo,
        approved: String,
    ) -> SessionResult<()> {
        let current = self.peer()?;
        if current.pairing().session_id != info.session_id
            || approved != info.root_sha256
            || approved.len() != 64
        {
            return Err(VaultError::InvalidPairing.into());
        }
        let address = info
            .address
            .parse()
            .map_err(|_| VaultError::InvalidPairing)?;
        crate::tls::validate_address(address).map_err(|_| VaultError::InvalidPairing)?;
        if address.port() == 0 {
            return Err(VaultError::InvalidPairing.into());
        }
        crate::tls::client_config(&info.root_certificate, &approved)
            .map_err(|_| VaultError::InvalidPairing)?;
        self.checkpoint(move |vault, next, original| {
            vault.approve_replacement(next, original, info, &approved)
        })
        .await
    }
    /// Explicit user action; the staged record has never been a published send
    /// authority. An older published pending move is preserved and still blocks
    /// a replacement key. Initial preparation can only be recovered or forgotten.
    pub async fn discard_unpublished(&mut self) -> SessionResult<()> {
        let row = self.reference()?;
        if row.state != ProfileState::Active || row.current.is_none() || row.retired.is_some() {
            return Err(ProfileError::RecoveryRequired.into());
        }
        let staged = id(row
            .staged
            .as_deref()
            .ok_or(ProfileError::RecoveryRequired)?)?;
        self.os(move |vault| vault.forget(staged)).await?;
        self.registry
            .staged_deleted(&self.lease, row.revision, staged)?;
        self.recover().await
    }
    /// Networking actor must close its client before calling Forget. Membership
    /// revocation is a distinct host operation; local erasure never invents loss.
    pub async fn forget(&mut self) -> SessionResult<()> {
        self.peer = None;
        let row = self.reference()?;
        let row = self.registry.begin_forget(&self.lease, row.revision)?;
        let accounts = [
            row.current.as_deref(),
            row.staged.as_deref(),
            row.retired.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(id)
        .collect::<Result<Vec<_>>>()?;
        self.os(move |vault| {
            for account in accounts {
                vault.forget(account)?;
            }
            Ok(())
        })
        .await?;
        self.registry.finish_forget(&self.lease, row.revision)?;
        Ok(())
    }
}
