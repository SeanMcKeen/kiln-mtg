//! Explicit local acceptance probe. No real credentials; only one new random item.
//! Run with --features credentials --example vault_probe. Never unlocks Keychain.
#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use kiln_friends::vault::{
        CredentialId, CredentialStore, OsCredentialStore, Vault, VaultError,
    };
    use security_framework::os::macos::keychain::SecKeychain;
    // This affects only this short-lived probe, never the app or system settings.
    let _no_prompts = SecKeychain::disable_user_interaction()?;
    let id = CredentialId::new();
    println!("Probe nonsecret record ID: {id}");
    let store = OsCredentialStore::default();
    if let Err(error) = store.create(id, b"kiln canned credential probe; not an account token") {
        eprintln!("Keychain atomic create failed: {error}");
        return Err(error.into());
    }
    let vault = Vault::new(store);
    let result = (|| -> Result<(), VaultError> {
        let record = vault.recover(id)?.ok_or(VaultError::ReadbackMismatch)?;
        if record.expose() != b"kiln canned credential probe; not an account token" {
            return Err(VaultError::ReadbackMismatch);
        }
        if !matches!(
            vault.create_verified(id, b"must not overwrite"),
            Err(VaultError::AlreadyExists)
        ) {
            return Err(VaultError::ReadbackMismatch);
        }
        let saved = vault.recover(id)?.ok_or(VaultError::ReadbackMismatch)?;
        if saved.expose() != record.expose() {
            return Err(VaultError::ReadbackMismatch);
        }
        Ok(())
    })();
    let cleanup = vault.forget(id);
    if let Err(error) = result {
        eprintln!("Keychain read-back/duplicate/recovery failed: {error}");
    }
    if let Err(error) = cleanup {
        eprintln!("Probe cleanup failed for nonsecret ID {id}: {error}");
    }
    result?;
    cleanup?;
    if vault.recover(id)?.is_some() {
        return Err(VaultError::ReadbackMismatch.into());
    }
    println!(
        "Keychain create/read-back/duplicate rejection/recovery/forget passed; no real credential used."
    );
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Keychain probe requires macOS; no file fallback exists.");
    std::process::exit(1);
}
