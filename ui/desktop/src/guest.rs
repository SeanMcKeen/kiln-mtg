use kiln_friends::{
    guest::Manager,
    vault::{CredentialStore, OsCredentialStore},
};
use std::{path::PathBuf, sync::Arc};
pub(crate) type Guest = Manager<Arc<dyn CredentialStore>>;
pub(crate) fn production(root: PathBuf) -> Guest {
    Manager::new(root, Arc::new(OsCredentialStore::default()))
}

/// This branch exists only in an explicit verification build, only for the stdio
/// harness. It is never a fallback after an OS error or used by the actual GUI.
pub(crate) fn verification() -> Guest {
    let root = std::env::var_os("KILN_QA_GUEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("kiln-guest-bridge-{}", std::process::id()))
        });
    #[cfg(feature = "qa-fixtures")]
    if std::env::var("KILN_QA_GUEST_MEMORY").as_deref() == Ok("1") {
        return Manager::new(root, Arc::new(memory::Store::default()));
    }
    production(root)
}
#[cfg(feature = "qa-fixtures")]
mod memory {
    use kiln_friends::vault::*;
    use std::{collections::BTreeMap, sync::Mutex};
    #[derive(Default)]
    pub(super) struct Store(Mutex<BTreeMap<CredentialId, SecretBytes>>);
    impl CredentialStore for Store {
        fn create(&self, id: CredentialId, value: &[u8]) -> Result<()> {
            let mut rows = self.0.lock().map_err(|_| VaultError::Unavailable)?;
            match rows.entry(id) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(SecretBytes::new(value.to_vec()));
                    Ok(())
                }
                std::collections::btree_map::Entry::Occupied(_) => Err(VaultError::AlreadyExists),
            }
        }
        fn read(&self, id: CredentialId) -> Result<Option<SecretBytes>> {
            Ok(self
                .0
                .lock()
                .map_err(|_| VaultError::Unavailable)?
                .get(&id)
                .cloned())
        }
        fn delete(&self, id: CredentialId) -> Result<()> {
            self.0
                .lock()
                .map_err(|_| VaultError::Unavailable)?
                .remove(&id);
            Ok(())
        }
    }
}
