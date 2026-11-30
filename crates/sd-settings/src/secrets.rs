use crate::Error;
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

/// Which password. Each maps to one named entry in Windows Credential Manager.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SecretKey {
    LiftingCast { meet_id: String },
    Obs,
    /// The meet's key for Attempt's live timings (`ATTEMPT-LIVE-TIMINGS-SPEC.md`).
    Attempt { meet_id: String },
}

impl SecretKey {
    /// The entry's name as the user sees it in Credential Manager. Stable: changing it would
    /// orphan saved passwords.
    pub fn target_name(&self) -> String {
        match self {
            SecretKey::LiftingCast { meet_id } => format!("Stream Desk: LiftingCast {meet_id}"),
            SecretKey::Obs => "Stream Desk: OBS".to_string(),
            SecretKey::Attempt { meet_id } => format!("Stream Desk: Attempt {meet_id}"),
        }
    }
}

/// A password. Debug shows `Secret(***)`; there is no Display. Call [`expose`](Self::expose) to
/// read it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// Where passwords are kept. Blocking; call off the UI thread.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &SecretKey) -> Result<Option<Secret>, Error>;
    fn set(&self, key: &SecretKey, value: &Secret) -> Result<(), Error>;
    /// Deleting an entry that does not exist is `Ok`.
    fn delete(&self, key: &SecretKey) -> Result<(), Error>;
}

/// In-memory store for tests and headless runs. Nothing is persisted.
#[derive(Default)]
pub struct MemorySecrets {
    map: Mutex<HashMap<SecretKey, Secret>>,
}

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SecretKey, Secret>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl fmt::Debug for MemorySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MemorySecrets({} entries)", self.lock().len())
    }
}

impl SecretStore for MemorySecrets {
    fn get(&self, key: &SecretKey) -> Result<Option<Secret>, Error> {
        Ok(self.lock().get(key).cloned())
    }
    fn set(&self, key: &SecretKey, value: &Secret) -> Result<(), Error> {
        self.lock().insert(key.clone(), value.clone());
        Ok(())
    }
    fn delete(&self, key: &SecretKey) -> Result<(), Error> {
        self.lock().remove(key);
        Ok(())
    }
}

/// Windows Credential Manager. Entries show up under "Credential Manager" > "Windows
/// Credentials" with the names from [`SecretKey::target_name`]. On other platforms every call
/// returns [`Error::Unsupported`].
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowsCredentials;

impl WindowsCredentials {
    pub fn new() -> Self {
        WindowsCredentials
    }

    /// Credential for an arbitrary target name (the self-test uses this too).
    #[cfg(windows)]
    fn entry_for(target: &str) -> Result<keyring::Entry, Error> {
        keyring::Entry::new_with_target(target, "Stream Desk", target).map_err(map_err)
    }
}

/// Fixed descriptions only: keyring's `BadEncoding` carries the stored bytes, so the original
/// error text is never forwarded.
#[cfg(windows)]
fn map_err(e: keyring::Error) -> Error {
    use keyring::Error as K;
    let text = match e {
        K::PlatformFailure(_) => "the Windows credential service reported a failure",
        K::NoStorageAccess(_) => "the Windows credential store is not accessible",
        K::NoEntry => "no saved password was found",
        K::BadEncoding(_) => "the saved password could not be decoded",
        K::TooLong(..) => "a credential field was too long",
        K::Invalid(..) => "a credential field was not valid",
        K::Ambiguous(_) => "more than one matching credential was found",
        _ => "unknown credential store error",
    };
    Error::Credential(text.to_string())
}

#[cfg(windows)]
impl SecretStore for WindowsCredentials {
    fn get(&self, key: &SecretKey) -> Result<Option<Secret>, Error> {
        match Self::entry_for(&key.target_name())?.get_password() {
            Ok(v) => Ok(Some(Secret(v))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(map_err(e)),
        }
    }
    fn set(&self, key: &SecretKey, value: &Secret) -> Result<(), Error> {
        Self::entry_for(&key.target_name())?.set_password(value.expose()).map_err(map_err)
    }
    fn delete(&self, key: &SecretKey) -> Result<(), Error> {
        match Self::entry_for(&key.target_name())?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }
}

#[cfg(not(windows))]
impl SecretStore for WindowsCredentials {
    fn get(&self, _: &SecretKey) -> Result<Option<Secret>, Error> {
        Err(Error::Unsupported)
    }
    fn set(&self, _: &SecretKey, _: &Secret) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    fn delete(&self, _: &SecretKey) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_debug_hides_value() {
        let s = Secret::new("hunter2-pass");
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(s.expose(), "hunter2-pass");
    }

    #[test]
    fn errors_and_stores_do_not_contain_secret() {
        let secret = "hunter2-pass";
        for e in [
            Error::Credential("the Windows credential service reported a failure".into()),
            Error::Unsupported,
            Error::NoAppData,
        ] {
            assert!(!format!("{e}").contains(secret));
            assert!(!format!("{e:?}").contains(secret));
        }
        let store = MemorySecrets::new();
        store.set(&SecretKey::Obs, &Secret::new(secret)).unwrap();
        assert!(!format!("{store:?}").contains(secret));
        let r = store.get(&SecretKey::Obs);
        assert!(!format!("{r:?}").contains(secret));
    }

    #[test]
    fn memory_set_get_delete() {
        let s = MemorySecrets::new();
        let k = SecretKey::LiftingCast { meet_id: "abc".into() };
        assert!(s.get(&k).unwrap().is_none());
        s.set(&k, &Secret::new("one")).unwrap();
        s.set(&k, &Secret::new("two")).unwrap();
        assert_eq!(s.get(&k).unwrap().unwrap().expose(), "two");
        assert!(s.get(&SecretKey::Obs).unwrap().is_none());
        s.delete(&k).unwrap();
        s.delete(&k).unwrap();
        assert!(s.get(&k).unwrap().is_none());
    }

    #[test]
    fn target_names_are_stable_and_distinct() {
        assert_eq!(SecretKey::Obs.target_name(), "Stream Desk: OBS");
        let a = SecretKey::LiftingCast { meet_id: "m1".into() }.target_name();
        let b = SecretKey::LiftingCast { meet_id: "m2".into() }.target_name();
        assert_eq!(a, "Stream Desk: LiftingCast m1");
        assert_ne!(a, b);
        assert_ne!(a, SecretKey::Obs.target_name());
        let k = SecretKey::Attempt { meet_id: "m1".into() }.target_name();
        assert_eq!(k, "Stream Desk: Attempt m1");
        assert_ne!(k, a);
    }

    /// Talks to the real Windows Credential Manager. Run with `-- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_windows_credential_manager_round_trip() {
        const TARGET: &str = "Stream Desk: self-test (safe to delete)";
        struct Cleanup;
        impl Drop for Cleanup {
            fn drop(&mut self) {
                if let Ok(e) = WindowsCredentials::entry_for(TARGET) {
                    let _ = e.delete_credential();
                }
            }
        }
        let _cleanup = Cleanup;
        let entry = WindowsCredentials::entry_for(TARGET).unwrap();
        let _ = entry.delete_credential();
        entry.set_password("self-test-value").unwrap();
        assert_eq!(entry.get_password().unwrap(), "self-test-value");
        entry.delete_credential().unwrap();
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
}
