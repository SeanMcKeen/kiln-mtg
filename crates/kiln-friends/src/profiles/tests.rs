use super::*;
use crate::{
    tls::HostIdentity,
    vault::{CredentialStore, SecretBytes, Vault, VaultError},
};
use kiln_protocol::workspace::{FriendInput, FriendMutationParams, FriendSecret};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[derive(Default, Clone)]
struct Store(Arc<Mutex<BTreeMap<CredentialId, SecretBytes>>>);
impl CredentialStore for Store {
    fn create(&self, id: CredentialId, value: &[u8]) -> std::result::Result<(), VaultError> {
        let mut rows = self.0.lock().expect("rows");
        match rows.entry(id) {
            std::collections::btree_map::Entry::Vacant(e) => {
                e.insert(SecretBytes::new(value.to_vec()));
                Ok(())
            }
            std::collections::btree_map::Entry::Occupied(_) => Err(VaultError::AlreadyExists),
        }
    }
    fn read(&self, id: CredentialId) -> std::result::Result<Option<SecretBytes>, VaultError> {
        Ok(self.0.lock().expect("rows").get(&id).cloned())
    }
    fn delete(&self, id: CredentialId) -> std::result::Result<(), VaultError> {
        self.0.lock().expect("rows").remove(&id);
        Ok(())
    }
}
fn info() -> FriendHostingInfo {
    let identity = HostIdentity::generate("127.0.0.1".parse().expect("ip")).expect("TLS");
    FriendHostingInfo {
        hosting_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),
        session_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),
        address: "127.0.0.1:7443".into(),
        root_certificate: identity.root_certificate,
        root_sha256: identity.root_sha256,
        ephemeral_identity: true,
    }
}
fn saved(vault: &Vault<Store>, id: CredentialId, info: &FriendHostingInfo) -> SavedPeer {
    vault
        .prepare_peer(
            id,
            info.clone(),
            &info.root_sha256,
            FriendSecret::new(format!(
                "kiln-invite-1:{}:{}",
                uuid::Uuid::new_v4(),
                "ab".repeat(32)
            ))
            .expect("invite"),
        )
        .expect("saved")
}
fn request(info: &FriendHostingInfo) -> FriendMutationParams {
    FriendMutationParams {
        session_id: info.session_id,
        expected_revision: 1.into(),
        idempotency_key: "original-key".into(),
        input: FriendInput::Choose {
            decision_id: 1.into(),
            option: 1.into(),
        },
    }
}
#[test]
fn staged_id_is_durable_before_any_credential_write_and_lease_excludes_other_windows() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    let credential = CredentialId::new();
    let info = info();
    let row = registry
        .create(&lease, &info, credential)
        .expect("create reference");
    assert!(row.current.is_none());
    assert_eq!(row.staged, Some(credential.to_string()));
    let other = Registry::open(dir.path()).expect("second handle");
    assert_eq!(other.get(lease.id()).expect("durable"), row);
    assert!(matches!(other.lease(lease.id()), Err(ProfileError::Busy)));
    let id = lease.id();
    drop(lease);
    assert!(other.lease(id).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(dir.path().join("friend-profiles.sqlite"))
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}
#[test]
fn promotion_publishes_verified_lineage_before_old_record_cleanup_and_never_stores_payloads() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    let vault = Vault::new(Store::default());
    let info = info();
    let first = CredentialId::new();
    let row = registry.create(&lease, &info, first).expect("stage first");
    let original = saved(&vault, first, &info);
    assert!(matches!(
        registry.published(&lease, &original),
        Err(ProfileError::RecoveryRequired)
    ));
    let row = registry
        .promote(&lease, row.revision, &original)
        .expect("promote first");
    assert!(registry.published(&lease, &original).is_ok());
    let next = CredentialId::new();
    let row = registry
        .stage(&lease, row.revision, next)
        .expect("stage move");
    let moved = vault
        .checkpoint_move(next, &original, request(&info))
        .expect("persist move");
    let row = registry
        .promote(&lease, row.revision, &moved)
        .expect("publish new");
    assert_eq!(row.current, Some(next.to_string()));
    assert_eq!(row.retired, Some(first.to_string()));
    assert!(matches!(
        registry.stage(&lease, row.revision, CredentialId::new()),
        Err(ProfileError::RecoveryRequired)
    ));
    assert!(vault.recover_peer(first).expect("read").is_some());
    let body: String = registry
        .db
        .query_row("SELECT CAST(body AS TEXT) FROM profiles", [], |r| r.get(0))
        .expect("body");
    for secret in [
        original.invitation().expose_secret(),
        original.reconnect().expose_secret(),
        "decision_id",
        "original-key",
    ] {
        assert!(!body.contains(secret));
    }
    vault.forget(first).expect("delete old");
    let profile_id = lease.id();
    drop(lease);
    drop(registry);
    let mut registry =
        Registry::open(dir.path()).expect("restart after OS delete before metadata cleanup");
    let lease = registry.lease(profile_id).expect("reacquire");
    assert_eq!(
        registry
            .get(profile_id)
            .expect("retained cleanup reference")
            .retired,
        Some(first.to_string())
    );
    vault.forget(first).expect("repeat missing delete is safe");
    let row = registry
        .retired_deleted(&lease, row.revision, first)
        .expect("cleanup recorded");
    assert!(row.retired.is_none());
    assert!(
        vault
            .recover_peer(next)
            .expect("read current")
            .expect("current")
            .pending_move()
            .is_some()
    );
}
#[test]
fn interrupted_os_write_preserves_staged_reference_and_recovers_original_move_after_restart() {
    let dir = tempfile::tempdir().expect("temp");
    let vault = Vault::new(Store::default());
    let info = info();
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    let profile = lease.id();
    let first = CredentialId::new();
    let row = registry.create(&lease, &info, first).expect("create");
    let original = saved(&vault, first, &info);
    let row = registry
        .promote(&lease, row.revision, &original)
        .expect("promote");
    let next = CredentialId::new();
    let staged = registry.stage(&lease, row.revision, next).expect("stage");
    drop(lease);
    drop(registry);
    let mut registry = Registry::open(dir.path()).expect("reopen");
    let lease = registry.lease(profile).expect("lease recovered");
    let recovered = registry.get(profile).expect("reference survived");
    assert_eq!(recovered, staged);
    assert!(vault.recover_peer(next).expect("not saved yet").is_none());
    assert!(matches!(
        registry.stage(&lease, recovered.revision, CredentialId::new()),
        Err(ProfileError::RecoveryRequired)
    ));
    let moved = vault
        .checkpoint_move(next, &original, request(&info))
        .expect("same staged account");
    let row = registry
        .promote(&lease, recovered.revision, &moved)
        .expect("publish recovered");
    assert_eq!(row.current, Some(next.to_string()));
    assert_eq!(
        vault
            .recover_peer(next)
            .expect("read")
            .expect("saved")
            .pending_move(),
        Some(&request(&info))
    );
}
#[test]
fn wrong_scope_parent_stale_revision_and_foreign_lease_cannot_advance_reference() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    let info = info();
    let vault = Vault::new(Store::default());
    let first = CredentialId::new();
    let row = registry.create(&lease, &info, first).expect("create");
    let original = saved(&vault, first, &info);
    assert!(matches!(
        registry.promote(&lease, 2.into(), &original),
        Err(ProfileError::Conflict)
    ));
    let row = registry
        .promote(&lease, row.revision, &original)
        .expect("publish");
    let next = CredentialId::new();
    let row = registry.stage(&lease, row.revision, next).expect("stage");
    let unrelated = saved(&vault, next, &info);
    assert!(matches!(
        registry.promote(&lease, row.revision, &unrelated),
        Err(ProfileError::Scope)
    ));
    assert_eq!(registry.get(lease.id()).expect("unchanged"), row);
    let elsewhere = tempfile::tempdir().expect("other dir");
    let mut other = Registry::open(elsewhere.path()).expect("other registry");
    assert!(matches!(
        other.create(&lease, &info, CredentialId::new()),
        Err(ProfileError::Scope)
    ));
}
#[test]
fn corruption_and_independent_revision_damage_fail_closed() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    registry
        .create(&lease, &info(), CredentialId::new())
        .expect("create");
    registry
        .db
        .execute("UPDATE profiles SET revision=revision+1", [])
        .expect("damage column");
    assert_eq!(registry.get(lease.id()), Err(ProfileError::Corrupt));
    registry
        .db
        .execute("UPDATE profiles SET revision=1,checksum='damaged'", [])
        .expect("damage checksum");
    assert_eq!(registry.list(), Err(ProfileError::Corrupt));
    drop(lease);
    registry
        .db
        .pragma_update(None, "user_version", 99)
        .expect("unsupported");
    drop(registry);
    assert!(matches!(
        Registry::open(dir.path()),
        Err(ProfileError::Corrupt)
    ));
}
#[test]
fn forget_tombstone_is_durable_and_blocks_new_work_until_explicit_cleanup() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let lease = registry.lease(CredentialId::new()).expect("lease");
    let profile = lease.id();
    let row = registry
        .create(&lease, &info(), CredentialId::new())
        .expect("create");
    assert!(matches!(
        registry.finish_forget(&lease, row.revision),
        Err(ProfileError::RecoveryRequired)
    ));
    let row = registry
        .begin_forget(&lease, row.revision)
        .expect("tombstone");
    assert_eq!(row.state, ProfileState::Forgetting);
    drop(lease);
    drop(registry);
    let mut registry = Registry::open(dir.path()).expect("restart");
    let lease = registry.lease(profile).expect("reacquire");
    assert_eq!(registry.get(profile).expect("read"), row);
    assert!(matches!(
        registry.stage(&lease, row.revision, CredentialId::new()),
        Err(ProfileError::RecoveryRequired)
    ));
    assert_eq!(
        registry
            .begin_forget(&lease, row.revision)
            .expect("same tombstone"),
        row
    );
    registry
        .finish_forget(&lease, row.revision)
        .expect("after native deletes");
    assert_eq!(registry.get(profile), Err(ProfileError::NotFound));
}
#[test]
fn bounded_registry_refuses_unlimited_profile_growth() {
    let dir = tempfile::tempdir().expect("temp");
    let mut registry = Registry::open(dir.path()).expect("registry");
    let info = info();
    for _ in 0..MAX_PROFILES {
        let lease = registry.lease(CredentialId::new()).expect("lease");
        registry
            .create(&lease, &info, CredentialId::new())
            .expect("bounded create");
    }
    assert_eq!(registry.list().expect("list").len(), MAX_PROFILES as usize);
    let lease = registry.lease(CredentialId::new()).expect("last lease");
    assert_eq!(
        registry.create(&lease, &info, CredentialId::new()),
        Err(ProfileError::Limit)
    );
}

#[derive(Clone, Default)]
struct FaultStore {
    inner: Store,
    unavailable: Arc<std::sync::atomic::AtomicBool>,
    locked: Arc<std::sync::atomic::AtomicBool>,
    lock_after_create: Arc<std::sync::atomic::AtomicBool>,
    deny_delete: Arc<std::sync::atomic::AtomicBool>,
}
impl CredentialStore for FaultStore {
    fn create(&self, id: CredentialId, value: &[u8]) -> std::result::Result<(), VaultError> {
        use std::sync::atomic::Ordering;
        if self.unavailable.load(Ordering::Acquire) {
            return Err(VaultError::Unavailable);
        }
        self.inner.create(id, value)?;
        if self.lock_after_create.swap(false, Ordering::AcqRel) {
            self.locked.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn read(&self, id: CredentialId) -> std::result::Result<Option<SecretBytes>, VaultError> {
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            Err(VaultError::Locked)
        } else {
            self.inner.read(id)
        }
    }
    fn delete(&self, id: CredentialId) -> std::result::Result<(), VaultError> {
        if self.deny_delete.load(std::sync::atomic::Ordering::Acquire) {
            Err(VaultError::Denied)
        } else {
            self.inner.delete(id)
        }
    }
}
fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}
fn invite() -> FriendSecret {
    FriendSecret::new(format!(
        "kiln-invite-1:{}:{}",
        uuid::Uuid::new_v4(),
        "ab".repeat(32)
    ))
    .expect("invite")
}
#[test]
fn native_profile_session_orders_publish_cleanup_and_acknowledgement_without_losing_pending_move() {
    use kiln_protocol::workspace::{FriendMutationReceipt, SessionState};
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().expect("temp");
    let store = FaultStore::default();
    let vault = Arc::new(Vault::new(store.clone()));
    let info = info();
    let mut session = ProfileSession::create(dir.path(), vault.clone(), &info).expect("draft");
    assert!(
        session
            .reference()
            .expect("reference first")
            .current
            .is_none()
    );
    assert!(store.inner.0.lock().expect("rows").is_empty());
    rt().block_on(async {
        session
            .prepare_initial(info.clone(), info.root_sha256.clone(), invite())
            .await
            .expect("stored then published");
        assert!(session.published().is_ok());
        let initial = session.peer().expect("peer").id();
        store.deny_delete.store(true, Ordering::Release);
        assert!(matches!(
            session.prepare_move(request(&info)).await,
            Err(SessionError::Vault(VaultError::Denied))
        ));
        let pending = session
            .peer()
            .expect("published pending survives cleanup error");
        assert_eq!(pending.pending_move(), Some(&request(&info)));
        assert_eq!(
            session.reference().expect("reference").retired,
            Some(initial.to_string())
        );
        assert!(matches!(
            session.prepare_move(request(&info)).await,
            Err(SessionError::Vault(VaultError::PendingMove))
        ));
        store.deny_delete.store(false, Ordering::Release);
        session
            .cleanup_retired()
            .await
            .expect("cleanup recoverable");
        let receipt = FriendMutationReceipt {
            session_id: info.session_id,
            revision: 2.into(),
            state: SessionState::Running,
            choice_offset: 1.into(),
        };
        session
            .acknowledge_move(receipt)
            .await
            .expect("acknowledgement saved and published");
        assert!(session.peer().expect("peer").pending_move().is_none());
        assert!(session.reference().expect("reference").retired.is_none());
        assert!(vault.recover_peer(initial).expect("old removed").is_none());
    });
}
#[test]
fn failed_initial_write_and_later_unpublished_move_can_be_recovered_without_overwriting_current() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().expect("temp");
    let store = FaultStore::default();
    store.unavailable.store(true, Ordering::Release);
    let vault = Arc::new(Vault::new(store.clone()));
    let info = info();
    let mut session = ProfileSession::create(dir.path(), vault.clone(), &info).expect("draft");
    let id = CredentialId::parse(&session.reference().expect("reference").id).expect("id");
    let staged = session.reference().expect("reference").staged;
    rt().block_on(async {
        assert!(matches!(
            session
                .prepare_initial(info.clone(), info.root_sha256.clone(), invite())
                .await,
            Err(SessionError::Vault(VaultError::Unavailable))
        ));
        assert_eq!(
            session.reference().expect("original staged pointer").staged,
            staged
        );
    });
    drop(session);
    let mut session = ProfileSession::open(dir.path(), vault.clone(), id).expect("reopen");
    rt().block_on(async {
        assert!(matches!(
            session.recover().await,
            Err(SessionError::Profile(ProfileError::RecoveryRequired))
        ));
        store.unavailable.store(false, Ordering::Release);
        session
            .prepare_initial(info.clone(), info.root_sha256.clone(), invite())
            .await
            .expect("same staged account retry");
        let original = session.peer().expect("peer").id();
        store.unavailable.store(true, Ordering::Release);
        assert!(matches!(
            session.prepare_move(request(&info)).await,
            Err(SessionError::Vault(VaultError::Unavailable))
        ));
        assert_eq!(
            session.reference().expect("retained current").current,
            Some(original.to_string())
        );
        assert!(session.published().is_err());
        store.unavailable.store(false, Ordering::Release);
        session
            .discard_unpublished()
            .await
            .expect("explicit discard of unsent staged change");
        assert_eq!(session.peer().expect("original current").id(), original);
        assert!(session.peer().expect("peer").pending_move().is_none());
    });
}
#[test]
fn readback_failure_recovers_original_invitation_from_staged_os_record_after_restart() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().expect("temp");
    let store = FaultStore::default();
    store.lock_after_create.store(true, Ordering::Release);
    let vault = Arc::new(Vault::new(store.clone()));
    let info = info();
    let invitation = invite();
    let mut session = ProfileSession::create(dir.path(), vault.clone(), &info).expect("draft");
    let id = CredentialId::parse(&session.reference().expect("reference").id).expect("id");
    rt().block_on(async {
        assert!(matches!(
            session
                .prepare_initial(info.clone(), info.root_sha256.clone(), invitation.clone())
                .await,
            Err(SessionError::Vault(VaultError::Locked))
        ));
    });
    drop(session);
    store.locked.store(false, Ordering::Release);
    let mut session = ProfileSession::open(dir.path(), vault, id).expect("reopen");
    rt().block_on(async {
        session
            .prepare_initial(info.clone(), info.root_sha256.clone(), invite())
            .await
            .expect("recover staged original");
        assert_eq!(session.peer().expect("peer").invitation(), &invitation);
    });
}
#[test]
fn failed_forget_keeps_durable_tombstone_and_can_resume_without_reconnecting() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().expect("temp");
    let store = FaultStore::default();
    let vault = Arc::new(Vault::new(store.clone()));
    let info = info();
    let mut session = ProfileSession::create(dir.path(), vault.clone(), &info).expect("draft");
    let id = CredentialId::parse(&session.reference().expect("reference").id).expect("id");
    rt().block_on(async {
        session
            .prepare_initial(info.clone(), info.root_sha256.clone(), invite())
            .await
            .expect("ready");
        store.deny_delete.store(true, Ordering::Release);
        assert!(matches!(
            session.forget().await,
            Err(SessionError::Vault(VaultError::Denied))
        ));
        assert_eq!(
            session.reference().expect("tombstone").state,
            ProfileState::Forgetting
        );
        assert!(session.published().is_err());
    });
    drop(session);
    let mut session = ProfileSession::open(dir.path(), vault, id).expect("reopen");
    rt().block_on(async {
        assert!(matches!(
            session.recover().await,
            Err(SessionError::Profile(ProfileError::RecoveryRequired))
        ));
        store.deny_delete.store(false, Ordering::Release);
        session
            .forget()
            .await
            .expect("retry deletes only own accounts");
    });
    assert!(
        Registry::open(dir.path())
            .expect("registry")
            .list()
            .expect("list")
            .is_empty()
    );
}
#[test]
fn cancelled_os_write_keeps_profile_lease_until_blocking_worker_finishes() {
    struct Blocking {
        inner: Store,
        entered: std::sync::mpsc::SyncSender<()>,
        gate: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }
    impl CredentialStore for Blocking {
        fn create(&self, id: CredentialId, value: &[u8]) -> std::result::Result<(), VaultError> {
            self.entered.send(()).expect("entered");
            let (lock, signal) = &*self.gate;
            let mut ready = lock.lock().expect("gate");
            while !*ready {
                ready = signal.wait(ready).expect("gate wait");
            }
            self.inner.create(id, value)
        }
        fn read(&self, id: CredentialId) -> std::result::Result<Option<SecretBytes>, VaultError> {
            self.inner.read(id)
        }
        fn delete(&self, id: CredentialId) -> std::result::Result<(), VaultError> {
            self.inner.delete(id)
        }
    }
    let dir = tempfile::tempdir().expect("temp");
    let (entered, receive) = std::sync::mpsc::sync_channel(1);
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let vault = Arc::new(Vault::new(Blocking {
        inner: Store::default(),
        entered,
        gate: gate.clone(),
    }));
    let info = info();
    let mut session = ProfileSession::create(dir.path(), vault.clone(), &info).expect("draft");
    let profile = CredentialId::parse(&session.reference().expect("reference").id).expect("id");
    rt().block_on(async{
        struct ReleaseGate(Arc<(Mutex<bool>,std::sync::Condvar)>);
        impl Drop for ReleaseGate{fn drop(&mut self){let(lock,signal)=&*self.0;if let Ok(mut ready)=lock.lock(){*ready=true;signal.notify_all();}}}
        let _release_on_panic=ReleaseGate(Arc::clone(&gate));
        let mut preparing=Box::pin(session.prepare_initial(info.clone(),info.root_sha256.clone(),invite()));
        tokio::select!{result=&mut preparing=>panic!("blocking operation unexpectedly returned {result:?}"),_=tokio::time::sleep(Duration::from_secs(5))=>panic!("blocking worker did not enter"),_=async{loop{if receive.try_recv().is_ok(){break;}tokio::task::yield_now().await;}}=>{}}
        drop(preparing);drop(session);
        let registry=Registry::open(dir.path()).expect("another window");assert!(matches!(registry.lease(profile),Err(ProfileError::Busy)),"cancelled await cannot release the blocking worker's profile lease");
        {let(lock,signal)=&*gate;*lock.lock().expect("release")=true;signal.notify_all();}
        let deadline=tokio::time::Instant::now()+Duration::from_secs(5);
        loop{match registry.lease(profile){Ok(lease)=>{drop(lease);break;},Err(ProfileError::Busy)=>{assert!(tokio::time::Instant::now()<deadline,"worker lease release");tokio::time::sleep(Duration::from_millis(2)).await;},Err(error)=>panic!("lease {error}")}}
        let mut recovered=ProfileSession::open(dir.path(),vault,profile).expect("recover context");recovered.recover().await.expect("saved original staged record is recoverable");assert!(recovered.published().is_ok());
    });
}
