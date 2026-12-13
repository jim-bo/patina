//! Server sign-in tokens in the operating system's credential store: the
//! macOS Keychain, Windows Credential Manager, or the Secret Service
//! (GNOME Keyring, KWallet) on Linux.
//!
//! Where there is none (a Linux server with no keyring, CI), the token
//! stays in `servers.json`, readable only by the user, as before. Setting
//! `PATINA_NO_KEYCHAIN` forces that, for tests and scripts.

use std::sync::OnceLock;

const SERVICE: &str = "Patina";

/// Whether a store is available. Set up once.
fn ready() -> bool {
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        if std::env::var_os("PATINA_NO_KEYCHAIN").is_some() {
            return false;
        }
        match platform_store() {
            Ok(Some(s)) => {
                keyring_core::set_default_store(s);
                true
            }
            Ok(None) => false,
            Err(e) => {
                log::warn!("no credential store ({e}); server tokens stay in servers.json");
                false
            }
        }
    })
}

#[cfg(target_os = "macos")]
fn platform_store() -> keyring_core::Result<Option<std::sync::Arc<keyring_core::CredentialStore>>> {
    Ok(Some(apple_native_keyring_store::keychain::Store::new()?))
}

#[cfg(windows)]
fn platform_store() -> keyring_core::Result<Option<std::sync::Arc<keyring_core::CredentialStore>>> {
    Ok(Some(windows_native_keyring_store::Store::new()?))
}

#[cfg(target_os = "linux")]
fn platform_store() -> keyring_core::Result<Option<std::sync::Arc<keyring_core::CredentialStore>>> {
    Ok(Some(zbus_secret_service_keyring_store::Store::new()?))
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn platform_store() -> keyring_core::Result<Option<std::sync::Arc<keyring_core::CredentialStore>>> {
    Ok(None)
}

/// One account on one server.
fn entry(url: &str, login: &str) -> Option<keyring_core::Entry> {
    if !ready() {
        return None;
    }
    keyring_core::Entry::new(SERVICE, &format!("{login} @ {url}"))
        .map_err(|e| log::warn!("credential store: {e}"))
        .ok()
}

/// Keep a token. False if there is no store or it refused.
pub fn save(url: &str, login: &str, token: &str) -> bool {
    let Some(e) = entry(url, login) else {
        return false;
    };
    match e.set_password(token) {
        Ok(()) => true,
        Err(err) => {
            log::warn!("could not keep the token for {url} in the credential store: {err}");
            false
        }
    }
}

pub fn load(url: &str, login: &str) -> Option<String> {
    entry(url, login)?.get_password().ok()
}

pub fn delete(url: &str, login: &str) {
    if let Some(e) = entry(url, login) {
        let _ = e.delete_credential();
    }
}
