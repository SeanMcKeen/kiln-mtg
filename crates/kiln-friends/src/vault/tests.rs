use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
#[derive(Clone, Default)]
struct Memory {
    rows: Arc<Mutex<BTreeMap<CredentialId, Zeroizing<Vec<u8>>>>>,
    read_error: Option<VaultError>,
    corrupt: bool,
}
impl CredentialStore for Memory {
    fn create(&self, id: CredentialId, value: &[u8]) -> Result<()> {
        let mut rows = self.rows.lock().expect("rows");
        if rows.contains_key(&id) {
            return Err(VaultError::AlreadyExists);
        }
        rows.insert(id, Zeroizing::new(value.to_vec()));
        Ok(())
    }
    fn read(&self, id: CredentialId) -> Result<Option<Zeroizing<Vec<u8>>>> {
        if let Some(error) = self.read_error {
            return Err(error);
        }
        if self.corrupt {
            return Ok(Some(Zeroizing::new(vec![42])));
        }
        Ok(self.rows.lock().expect("rows").get(&id).cloned())
    }
    fn delete(&self, id: CredentialId) -> Result<()> {
        self.rows.lock().expect("rows").remove(&id);
        Ok(())
    }
}
#[test]
fn ids_are_nonsecret_canonical_and_bound_to_distinct_accounts() {
    let a = CredentialId::new();
    let b = CredentialId::new();
    assert_ne!(a, b);
    assert_eq!(CredentialId::parse(&a.to_string()).expect("id"), a);
    for bad in [
        "",
        "00000000-0000-0000-0000-000000000000",
        " 04522a19-f011-42ef-8e47-d67f99b46492",
        "04522A19-F011-42EF-8E47-D67F99B46492",
    ] {
        assert_eq!(CredentialId::parse(bad), Err(VaultError::InvalidId));
    }
}
#[test]
fn successful_readback_is_required_and_debug_does_not_reveal_payload() {
    let vault = Vault::new(Memory::default());
    let id = CredentialId::new();
    let record = vault
        .create_verified(id, b"canned-secret")
        .expect("verified");
    assert_eq!(record.id(), id);
    assert_eq!(record.expose(), b"canned-secret");
    assert!(!format!("{record:?}").contains("canned-secret"));
    assert_eq!(
        vault.recover(id).expect("read").expect("saved").expose(),
        record.expose()
    );
}
#[test]
fn duplicate_create_never_overwrites_original_and_different_ids_stay_independent() {
    let vault = Vault::new(Memory::default());
    let a = CredentialId::new();
    let b = CredentialId::new();
    vault.create_verified(a, b"original").expect("create");
    assert!(matches!(
        vault.create_verified(a, b"replacement"),
        Err(VaultError::AlreadyExists)
    ));
    vault.create_verified(b, b"other").expect("other");
    assert_eq!(
        vault.recover(a).expect("read").expect("saved").expose(),
        b"original"
    );
    vault.forget(b).expect("forget");
    assert!(vault.recover(b).expect("read").is_none());
    assert!(vault.recover(a).expect("read").is_some());
    vault.forget(b).expect("missing delete");
}
#[test]
fn locked_denied_and_unavailable_readback_leave_original_recoverable() {
    for error in [
        VaultError::Locked,
        VaultError::Denied,
        VaultError::Unavailable,
    ] {
        let store = Memory {
            read_error: Some(error),
            ..Memory::default()
        };
        let id = CredentialId::new();
        let vault = Vault::new(store.clone());
        assert!(matches!(vault.create_verified(id,b"original"),Err(actual) if actual==error));
        let healthy = Vault::new(Memory {
            read_error: None,
            ..store
        });
        assert_eq!(
            healthy
                .recover(id)
                .expect("unlock")
                .expect("saved")
                .expose(),
            b"original"
        );
        assert!(matches!(
            healthy.create_verified(id, b"replacement"),
            Err(VaultError::AlreadyExists)
        ));
    }
}
#[test]
fn corrupt_readback_never_issues_verified_record() {
    let store = Memory {
        corrupt: true,
        ..Memory::default()
    };
    let id = CredentialId::new();
    let vault = Vault::new(store.clone());
    assert!(matches!(
        vault.create_verified(id, b"original"),
        Err(VaultError::ReadbackMismatch)
    ));
    let healthy = Vault::new(Memory {
        corrupt: false,
        ..store
    });
    assert_eq!(
        healthy.recover(id).expect("read").expect("saved").expose(),
        b"original"
    );
}
#[test]
fn size_limits_apply_before_write_and_on_recovery() {
    let store = Memory::default();
    let vault = Vault::new(store.clone());
    let id = CredentialId::new();
    for bytes in [vec![], vec![0; MAX_RECORD_BYTES + 1]] {
        assert!(matches!(
            vault.create_verified(id, &bytes),
            Err(VaultError::RecordSize)
        ));
        assert!(store.rows.lock().expect("rows").is_empty());
    }
    store
        .rows
        .lock()
        .expect("rows")
        .insert(id, Zeroizing::new(vec![0; MAX_RECORD_BYTES + 1]));
    assert!(matches!(vault.recover(id), Err(VaultError::RecordSize)));
}

#[cfg(feature = "host")]
mod peers {
    use super::*;
    use crate::tls::HostIdentity;
    use kiln_protocol::workspace::{FriendHostingInfo, FriendSecret, Id};
    fn info() -> FriendHostingInfo {
        let identity = HostIdentity::generate("127.0.0.1".parse().expect("ip")).expect("identity");
        FriendHostingInfo {
            hosting_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),
            session_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),
            address: "127.0.0.1:7443".into(),
            root_certificate: identity.root_certificate,
            root_sha256: identity.root_sha256,
            ephemeral_identity: true,
        }
    }
    fn invitation() -> FriendSecret {
        FriendSecret::new(format!(
            "kiln-invite-1:{}:{}",
            uuid::Uuid::new_v4(),
            "ab".repeat(32)
        ))
        .expect("invite")
    }
    #[test]
    fn preparation_requires_full_approved_pin_and_valid_tokens_before_writing() {
        let store = Memory::default();
        let vault = Vault::new(store.clone());
        let good = info();
        for pin in ["", &good.root_sha256[..16], &"0".repeat(64)] {
            assert!(matches!(
                vault.prepare_peer(CredentialId::new(), good.clone(), pin, invitation()),
                Err(VaultError::InvalidPairing)
            ));
        }
        let mut bad = good.clone();
        bad.address = "0.0.0.0:7443".into();
        assert!(matches!(
            vault.prepare_peer(CredentialId::new(), bad, &good.root_sha256, invitation()),
            Err(VaultError::InvalidPairing)
        ));
        assert!(matches!(
            vault.prepare_peer(
                CredentialId::new(),
                good.clone(),
                &good.root_sha256,
                FriendSecret::new("bad-token".into()).expect("bounded")
            ),
            Err(VaultError::InvalidRecord)
        ));
        assert!(store.rows.lock().expect("rows").is_empty());
    }
    #[test]
    fn peer_readback_recovers_original_reconnect_and_redacts_debug() {
        let vault = Vault::new(Memory::default());
        let info = info();
        let id = CredentialId::new();
        let invite = invitation();
        let peer = vault
            .prepare_peer(id, info.clone(), &info.root_sha256, invite.clone())
            .expect("saved");
        assert_eq!(peer.id(), id);
        assert_eq!(peer.pairing(), &info);
        assert_eq!(peer.invitation(), &invite);
        assert!(
            peer.reconnect()
                .expose_secret()
                .starts_with("kiln-reconnect-1:")
        );
        let saved = vault.recover_peer(id).expect("read").expect("peer");
        assert_eq!(saved.reconnect(), peer.reconnect());
        assert!(!format!("{peer:?}").contains(invite.expose_secret()));
        assert!(!format!("{peer:?}").contains(peer.reconnect().expose_secret()));
    }
    #[test]
    fn duplicate_preparation_cannot_replace_original_join_credentials() {
        let vault = Vault::new(Memory::default());
        let info = info();
        let id = CredentialId::new();
        let original = vault
            .prepare_peer(id, info.clone(), &info.root_sha256, invitation())
            .expect("original");
        assert!(matches!(
            vault.prepare_peer(id, info.clone(), &info.root_sha256, invitation()),
            Err(VaultError::AlreadyExists)
        ));
        let recovered = vault.recover_peer(id).expect("read").expect("peer");
        assert_eq!(recovered.reconnect(), original.reconnect());
        assert_eq!(recovered.invitation(), original.invitation());
        let other = vault
            .prepare_peer(
                CredentialId::new(),
                info.clone(),
                &info.root_sha256,
                invitation(),
            )
            .expect("other");
        assert_ne!(other.reconnect(), original.reconnect());
    }
    #[test]
    fn failed_peer_readback_produces_no_join_proof_and_can_recover_after_unlock() {
        let store = Memory {
            read_error: Some(VaultError::Locked),
            ..Memory::default()
        };
        let vault = Vault::new(store.clone());
        let info = info();
        let id = CredentialId::new();
        let invite = invitation();
        assert!(matches!(
            vault.prepare_peer(id, info.clone(), &info.root_sha256, invite.clone()),
            Err(VaultError::Locked)
        ));
        let healthy = Vault::new(Memory {
            read_error: None,
            ..store
        });
        let recovered = healthy.recover_peer(id).expect("unlock").expect("peer");
        assert_eq!(recovered.invitation(), &invite);
        assert!(matches!(
            healthy.prepare_peer(id, info.clone(), &info.root_sha256, invitation()),
            Err(VaultError::AlreadyExists)
        ));
    }
    #[test]
    fn replacement_requires_same_session_and_explicit_new_pin_keeps_old_record() {
        let vault = Vault::new(Memory::default());
        let first = info();
        let original = vault
            .prepare_peer(
                CredentialId::new(),
                first.clone(),
                &first.root_sha256,
                invitation(),
            )
            .expect("original");
        let mut second = info();
        let id = CredentialId::new();
        assert!(matches!(
            vault.approve_replacement(id, &original, second.clone(), &second.root_sha256),
            Err(VaultError::InvalidPairing)
        ));
        second.session_id = first.session_id;
        assert!(matches!(
            vault.approve_replacement(id, &original, second.clone(), &first.root_sha256),
            Err(VaultError::InvalidPairing)
        ));
        let next = vault
            .approve_replacement(id, &original, second.clone(), &second.root_sha256)
            .expect("approved");
        assert_eq!(next.reconnect(), original.reconnect());
        assert_eq!(next.invitation(), original.invitation());
        assert_eq!(next.pairing(), &second);
        assert_eq!(
            vault
                .recover_peer(original.id())
                .expect("read old")
                .expect("old")
                .pairing(),
            &first
        );
    }
    #[test]
    fn unknown_stored_format_fields_and_malformed_secrets_fail_closed() {
        let store = Memory::default();
        let vault = Vault::new(store.clone());
        let info = info();
        let id = CredentialId::new();
        vault
            .prepare_peer(id, info.clone(), &info.root_sha256, invitation())
            .expect("saved");
        let original = store
            .rows
            .lock()
            .expect("rows")
            .get(&id)
            .expect("record")
            .clone();
        for (field, value) in [
            ("format", serde_json::json!("v2")),
            ("unexpected", serde_json::json!(true)),
            ("reconnect", serde_json::json!("bad-secret")),
        ] {
            let mut changed: serde_json::Value = serde_json::from_slice(&original).expect("JSON");
            changed[field] = value;
            store.rows.lock().expect("rows").insert(
                id,
                Zeroizing::new(serde_json::to_vec(&changed).expect("encode")),
            );
            assert!(matches!(
                vault.recover_peer(id),
                Err(VaultError::InvalidRecord)
            ));
        }
        assert!(
            vault
                .recover_peer(CredentialId::new())
                .expect("missing")
                .is_none()
        );
    }
    #[test]
    fn pending_move_checkpoint_preserves_exact_request_and_blocks_replacement() {
        use kiln_protocol::workspace::{FriendInput, FriendMutationParams};
        let vault = Vault::new(Memory::default());
        let info = info();
        let original = vault
            .prepare_peer(
                CredentialId::new(),
                info.clone(),
                &info.root_sha256,
                invitation(),
            )
            .expect("original");
        let request = FriendMutationParams {
            session_id: info.session_id,
            expected_revision: 1.into(),
            idempotency_key: "original-key".into(),
            input: FriendInput::Choose {
                decision_id: 1.into(),
                option: 1.into(),
            },
        };
        let pending = vault
            .checkpoint_move(CredentialId::new(), &original, request.clone())
            .expect("saved before send");
        assert_eq!(pending.parent(), Some(original.id()));
        assert_eq!(pending.pending_move(), Some(&request));
        assert!(original.pending_move().is_none());
        assert_eq!(
            vault
                .recover_peer(pending.id())
                .expect("recover")
                .expect("saved")
                .pending_move(),
            Some(&request)
        );
        let mut changed = request;
        changed.idempotency_key = "replacement".into();
        assert!(matches!(
            vault.checkpoint_move(CredentialId::new(), &pending, changed),
            Err(VaultError::PendingMove)
        ));
    }
    #[test]
    fn acknowledgement_requires_original_session_and_next_revision_without_erasing_old_record() {
        use kiln_protocol::workspace::{
            FriendInput, FriendMutationParams, FriendMutationReceipt, SessionState,
        };
        let vault = Vault::new(Memory::default());
        let info = info();
        let original = vault
            .prepare_peer(
                CredentialId::new(),
                info.clone(),
                &info.root_sha256,
                invitation(),
            )
            .expect("original");
        let pending = vault
            .checkpoint_move(
                CredentialId::new(),
                &original,
                FriendMutationParams {
                    session_id: info.session_id,
                    expected_revision: 1.into(),
                    idempotency_key: "original".into(),
                    input: FriendInput::Concede {},
                },
            )
            .expect("pending");
        let mut receipt = FriendMutationReceipt {
            session_id: info.session_id,
            revision: 3.into(),
            state: SessionState::Complete,
            choice_offset: 0.into(),
        };
        assert!(matches!(
            vault.checkpoint_acknowledged(CredentialId::new(), &pending, &receipt),
            Err(VaultError::InvalidReceipt)
        ));
        receipt.revision = 2.into();
        let ack = vault
            .checkpoint_acknowledged(CredentialId::new(), &pending, &receipt)
            .expect("ack");
        assert!(ack.pending_move().is_none());
        assert_eq!(ack.parent(), Some(pending.id()));
        assert!(
            vault
                .recover_peer(pending.id())
                .expect("old")
                .expect("retained")
                .pending_move()
                .is_some()
        );
        receipt.session_id =
            kiln_protocol::workspace::Id::from_uuid(uuid::Uuid::new_v4()).expect("id");
        assert!(matches!(
            vault.checkpoint_acknowledged(CredentialId::new(), &pending, &receipt),
            Err(VaultError::InvalidReceipt)
        ));
    }
    #[test]
    fn transport_permission_retryable_and_internal_errors_never_clear_uncertain_action() {
        use kiln_protocol::workspace::{
            ErrorCode, FriendInput, FriendMutationParams, WorkspaceError,
        };
        let vault = Vault::new(Memory::default());
        let info = info();
        let original = vault
            .prepare_peer(
                CredentialId::new(),
                info.clone(),
                &info.root_sha256,
                invitation(),
            )
            .expect("original");
        let pending = vault
            .checkpoint_move(
                CredentialId::new(),
                &original,
                FriendMutationParams {
                    session_id: info.session_id,
                    expected_revision: 1.into(),
                    idempotency_key: "original".into(),
                    input: FriendInput::Concede {},
                },
            )
            .expect("pending");
        for code in [
            ErrorCode::Internal,
            ErrorCode::PermissionDenied,
            ErrorCode::OperationCancelled,
            ErrorCode::ResourceLimit,
            ErrorCode::IdempotencyConflict,
        ] {
            assert!(matches!(
                vault.checkpoint_rejected(
                    CredentialId::new(),
                    &pending,
                    &WorkspaceError::new(code, "canned")
                ),
                Err(VaultError::InvalidReceipt)
            ));
        }
        let mut retryable = WorkspaceError::new(ErrorCode::RevisionConflict, "canned");
        retryable.retryable = true;
        assert!(matches!(
            vault.checkpoint_rejected(CredentialId::new(), &pending, &retryable),
            Err(VaultError::InvalidReceipt)
        ));
        retryable.retryable = false;
        assert!(
            vault
                .checkpoint_rejected(CredentialId::new(), &pending, &retryable)
                .expect("definite rejection")
                .pending_move()
                .is_none()
        );
    }
    #[test]
    fn approved_replacement_preserves_pending_key_and_parent_corruption_fails_closed() {
        use kiln_protocol::workspace::{FriendInput, FriendMutationParams};
        let store = Memory::default();
        let vault = Vault::new(store.clone());
        let first = info();
        let original = vault
            .prepare_peer(
                CredentialId::new(),
                first.clone(),
                &first.root_sha256,
                invitation(),
            )
            .expect("original");
        let pending = vault
            .checkpoint_move(
                CredentialId::new(),
                &original,
                FriendMutationParams {
                    session_id: first.session_id,
                    expected_revision: 1.into(),
                    idempotency_key: "original".into(),
                    input: FriendInput::Concede {},
                },
            )
            .expect("pending");
        let mut second = info();
        second.session_id = first.session_id;
        let replacement = vault
            .approve_replacement(
                CredentialId::new(),
                &pending,
                second.clone(),
                &second.root_sha256,
            )
            .expect("approved replacement");
        assert_eq!(replacement.pending_move(), pending.pending_move());
        assert_eq!(replacement.reconnect(), pending.reconnect());
        let bytes = store
            .rows
            .lock()
            .expect("rows")
            .get(&replacement.id())
            .expect("record")
            .clone();
        let mut damaged: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        damaged["parent"] = serde_json::json!(replacement.id().to_string());
        store.rows.lock().expect("rows").insert(
            replacement.id(),
            Zeroizing::new(serde_json::to_vec(&damaged).expect("encode")),
        );
        assert!(matches!(
            vault.recover_peer(replacement.id()),
            Err(VaultError::InvalidRecord)
        ));
    }
}
