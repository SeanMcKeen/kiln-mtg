use super::*;
use security_framework::{
    item::{ItemClass, ItemSearchOptions},
    os::macos::keychain::SecKeychain,
};
use security_framework_sys::base::{
    errSecAuthFailed as ERR_SEC_AUTH_FAILED, errSecDuplicateItem, errSecItemNotFound,
    errSecParam as ERR_SEC_PARAM,
};

// Values absent from security-framework-sys, checked against Xcode SecBase.h.
fn status(code: i32) -> VaultError {
    match code {
        -25308 | -25315 => VaultError::Locked,
        ERR_SEC_AUTH_FAILED | -128 => VaultError::Denied,
        ERR_SEC_PARAM => VaultError::NativeRequestRejected,
        _ => VaultError::Unavailable,
    }
}
impl OsCredentialStore {
    fn keychain(&self) -> Result<SecKeychain> {
        // Bind once to one local login Keychain. Never silently switch stores
        // between exclusive create/read/delete if the system default changes.
        let mut slot = self.keychain.lock().map_err(|_| VaultError::Unavailable)?;
        if slot.is_none() {
            *slot = Some(SecKeychain::default().map_err(|error| status(error.code()))?);
        }
        slot.clone().ok_or(VaultError::Unavailable)
    }
}
impl CredentialStore for OsCredentialStore {
    fn create(&self, id: CredentialId, value: &[u8]) -> Result<()> {
        valid(value)?;
        // The local-file Keychain's exclusive add API rejects duplicates; never
        // call set_generic_password, which upserts. The generic ItemAddOptions
        // request returned errSecParam on this supported local Keychain.
        self.keychain()?
            .add_generic_password(SERVICE, &id.account(), value)
            .map_err(|error| {
                if error.code() == errSecDuplicateItem {
                    VaultError::AlreadyExists
                } else {
                    status(error.code())
                }
            })
    }
    fn read(&self, id: CredentialId) -> Result<Option<Zeroizing<Vec<u8>>>> {
        match self
            .keychain()?
            .find_generic_password(SERVICE, &id.account())
        {
            Ok((password, _item)) => {
                let value = Zeroizing::new(password.to_vec());
                valid(&value)?;
                Ok(Some(value))
            }
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            Err(error) => Err(status(error.code())),
        }
    }
    fn delete(&self, id: CredentialId) -> Result<()> {
        // Unlike SecKeychainItem::delete (which discards its OS status in this
        // wrapper version), the scoped search-delete API preserves failures.
        let keychain = self.keychain()?;
        let mut query = ItemSearchOptions::new();
        query
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .account(&id.account());
        match query.delete() {
            Ok(()) => Ok(()),
            Err(error) if error.code() == errSecItemNotFound => Ok(()),
            Err(error) => Err(status(error.code())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keychain_statuses_are_explicit_and_sanitized() {
        assert_eq!(status(-25308), VaultError::Locked);
        assert_eq!(status(-25315), VaultError::Locked);
        assert_eq!(status(ERR_SEC_AUTH_FAILED), VaultError::Denied);
        assert_eq!(status(-128), VaultError::Denied);
        assert_eq!(status(ERR_SEC_PARAM), VaultError::NativeRequestRejected);
        for code in [-25291, -34018, -1] {
            assert_eq!(status(code), VaultError::Unavailable);
        }
    }
}
