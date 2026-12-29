//! OS credential store wrapper (docs/security-requirements.md S1 to S3).
//!
//! Secrets are held as [`SecretString`] (zeroized on drop, no `Debug` that
//! reveals content, no `Serialize`). They are stored only in the OS credential
//! store under the service name [`SERVICE`]; this module never writes a secret
//! to disk itself and has no file fallback. Errors never contain secret data:
//! backend errors are mapped to fixed variants and the originals are dropped.
//!
//! All calls block (the OS store may show an unlock prompt); call them from a
//! blocking-capable thread, e.g. `tokio::task::spawn_blocking`.

use std::sync::Arc;

use secrecy::{ExposeSecret, SecretString};

use crate::error::{Result, StoreError};
use crate::model::{new_id, parse_id};

/// Service name under which every credential is stored.
pub const SERVICE: &str = "termpeek-ssh";

/// Upper bound on a stored secret, in bytes.
pub const MAX_SECRET_LEN: usize = 16 * 1024;

/// Failure kinds a backend reports. Deliberately carries no data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    NotFound,
    Unavailable,
    Failed,
}

/// Minimal credential-store interface; `account` is the credential id.
pub trait SecretBackend: Send + Sync {
    fn set(&self, account: &str, secret: &SecretString) -> std::result::Result<(), BackendError>;
    fn get(&self, account: &str) -> std::result::Result<SecretString, BackendError>;
    fn delete(&self, account: &str) -> std::result::Result<(), BackendError>;
    /// Whether the store can be used right now.
    fn available(&self) -> bool;
}

/// Backend with no storage at all (see [`Secrets::unavailable`]).
struct NoStore;

impl SecretBackend for NoStore {
    fn set(&self, _: &str, _: &SecretString) -> std::result::Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
    fn get(&self, _: &str) -> std::result::Result<SecretString, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn delete(&self, _: &str) -> std::result::Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
    fn available(&self) -> bool {
        false
    }
}

/// Handle to the credential store. Cheap to clone.
#[derive(Clone)]
pub struct Secrets {
    backend: Arc<dyn SecretBackend>,
}

impl Secrets {
    /// The native OS store: Keychain (macOS), Credential Manager (Windows),
    /// Secret Service (Linux/BSD).
    pub fn os() -> Self {
        Self::with_backend(Arc::new(KeyringBackend))
    }

    /// A store that is never available: every read and write fails with
    /// `storeUnavailable`. Used by demo mode, which must not touch the OS
    /// credential store and must not fall back to a file (S2).
    pub fn unavailable() -> Self {
        Self::with_backend(Arc::new(NoStore))
    }

    pub fn with_backend(backend: Arc<dyn SecretBackend>) -> Self {
        Secrets { backend }
    }

    pub fn is_available(&self) -> bool {
        self.backend.available()
    }

    /// Stores `secret` for `session_id` under a newly minted credential id and returns it.
    /// The session id is validated; linking the credential to the session is the
    /// caller's job (see `SessionStore::set_credential`).
    pub fn set(&self, session_id: &str, secret: SecretString) -> Result<String> {
        parse_id("sessionId", session_id)?;
        let len = secret.expose_secret().len();
        if len == 0 {
            return Err(StoreError::invalid("The secret must not be empty."));
        }
        if len > MAX_SECRET_LEN {
            return Err(StoreError::invalid(format!(
                "The secret must be at most {MAX_SECRET_LEN} bytes."
            )));
        }
        let id = new_id();
        self.backend.set(&id, &secret).map_err(map_backend)?;
        Ok(id)
    }

    pub fn get(&self, credential_id: &str) -> Result<SecretString> {
        let id = parse_id("credentialId", credential_id)?;
        self.backend.get(&id).map_err(map_backend)
    }

    /// Deletes a credential. Deleting one that does not exist succeeds.
    pub fn delete(&self, credential_id: &str) -> Result<()> {
        let id = parse_id("credentialId", credential_id)?;
        match self.backend.delete(&id) {
            Ok(()) | Err(BackendError::NotFound) => Ok(()),
            Err(e) => Err(map_backend(e)),
        }
    }
}

fn map_backend(e: BackendError) -> StoreError {
    match e {
        BackendError::NotFound => StoreError::NotFound { what: "credential" },
        BackendError::Unavailable => StoreError::StoreUnavailable,
        BackendError::Failed => {
            StoreError::Internal("the system credential store reported an error")
        }
    }
}

/// Backend over the `keyring` crate's native stores.
struct KeyringBackend;

impl KeyringBackend {
    fn entry(account: &str) -> std::result::Result<keyring::Entry, BackendError> {
        if keyring::Entry::store_status().is_err() {
            return Err(BackendError::Unavailable);
        }
        keyring::Entry::new(SERVICE, account).map_err(classify)
    }
}

/// Maps a keyring error to a data-free kind, zeroizing any secret bytes it carries.
fn classify(e: keyring::Error) -> BackendError {
    use secrecy::zeroize::Zeroize;
    match e {
        keyring::Error::NoEntry => BackendError::NotFound,
        keyring::Error::NoDefaultStore | keyring::Error::NoStorageAccess(_) => {
            BackendError::Unavailable
        }
        keyring::Error::PlatformFailure(_) => BackendError::Unavailable,
        keyring::Error::BadEncoding(mut bytes) => {
            bytes.zeroize();
            BackendError::Failed
        }
        keyring::Error::BadDataFormat(mut bytes, _) => {
            bytes.zeroize();
            BackendError::Failed
        }
        _ => BackendError::Failed,
    }
}

impl SecretBackend for KeyringBackend {
    fn set(&self, account: &str, secret: &SecretString) -> std::result::Result<(), BackendError> {
        Self::entry(account)?
            .set_password(secret.expose_secret())
            .map_err(classify)
    }

    fn get(&self, account: &str) -> std::result::Result<SecretString, BackendError> {
        use secrecy::zeroize::Zeroize;
        let mut plain = Self::entry(account)?.get_password().map_err(classify)?;
        // Copy into the zeroizing box, then wipe the intermediate String.
        let secret = SecretString::from(plain.as_str());
        plain.zeroize();
        Ok(secret)
    }

    fn delete(&self, account: &str) -> std::result::Result<(), BackendError> {
        Self::entry(account)?.delete_credential().map_err(classify)
    }

    fn available(&self) -> bool {
        // Probe with a lookup of an account that never exists: "no entry" means
        // the store answered.
        match Self::entry("availability-probe").and_then(|e| e.get_password().map_err(classify)) {
            Ok(mut s) => {
                use secrecy::zeroize::Zeroize;
                s.zeroize();
                true
            }
            Err(BackendError::NotFound) => true,
            Err(_) => false,
        }
    }
}

/// In-memory backend for tests. Not persistent; never use it in the app.
#[cfg(any(test, feature = "test-support"))]
pub mod memory {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct MemoryBackend {
        map: Mutex<HashMap<String, SecretString>>,
        unavailable: std::sync::atomic::AtomicBool,
    }

    impl MemoryBackend {
        pub fn new() -> Self {
            Self::default()
        }

        /// Simulates a missing OS store.
        pub fn set_unavailable(&self, v: bool) {
            self.unavailable
                .store(v, std::sync::atomic::Ordering::SeqCst);
        }

        pub fn len(&self) -> usize {
            self.map.lock().map(|m| m.len()).unwrap_or(0)
        }

        pub fn is_empty(&self) -> bool {
            self.len() == 0
        }

        fn check(&self) -> std::result::Result<(), BackendError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                Err(BackendError::Unavailable)
            } else {
                Ok(())
            }
        }
    }

    impl SecretBackend for MemoryBackend {
        fn set(
            &self,
            account: &str,
            secret: &SecretString,
        ) -> std::result::Result<(), BackendError> {
            self.check()?;
            let mut m = self.map.lock().map_err(|_| BackendError::Failed)?;
            m.insert(
                account.to_string(),
                SecretString::from(secret.expose_secret()),
            );
            Ok(())
        }

        fn get(&self, account: &str) -> std::result::Result<SecretString, BackendError> {
            self.check()?;
            let m = self.map.lock().map_err(|_| BackendError::Failed)?;
            m.get(account)
                .map(|s| SecretString::from(s.expose_secret()))
                .ok_or(BackendError::NotFound)
        }

        fn delete(&self, account: &str) -> std::result::Result<(), BackendError> {
            self.check()?;
            let mut m = self.map.lock().map_err(|_| BackendError::Failed)?;
            m.remove(account).map(|_| ()).ok_or(BackendError::NotFound)
        }

        fn available(&self) -> bool {
            self.check().is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemoryBackend;
    use super::*;

    fn sid() -> String {
        new_id()
    }

    #[test]
    fn set_get_delete_roundtrip() {
        let backend = Arc::new(MemoryBackend::new());
        let s = Secrets::with_backend(backend.clone());
        assert!(s.is_available());
        let id = s.set(&sid(), SecretString::from("hunter2")).unwrap();
        assert!(uuid::Uuid::parse_str(&id).is_ok());
        assert_eq!(s.get(&id).unwrap().expose_secret(), "hunter2");
        s.delete(&id).unwrap();
        assert_eq!(s.get(&id).unwrap_err().code(), crate::ErrorCode::NotFound);
        // Idempotent delete.
        s.delete(&id).unwrap();
        assert!(backend.is_empty());
    }

    #[test]
    fn input_validation() {
        let s = Secrets::with_backend(Arc::new(MemoryBackend::new()));
        assert!(s.set("not-an-id", SecretString::from("x")).is_err());
        assert!(s.set(&sid(), SecretString::from("")).is_err());
        let big = "x".repeat(MAX_SECRET_LEN + 1);
        assert!(s.set(&sid(), SecretString::from(big)).is_err());
        assert!(s.get("../../etc").is_err());
    }

    #[test]
    fn unavailable_store_is_reported() {
        let backend = Arc::new(MemoryBackend::new());
        backend.set_unavailable(true);
        let s = Secrets::with_backend(backend);
        assert!(!s.is_available());
        let e = s.set(&sid(), SecretString::from("pw")).unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::StoreUnavailable);
        assert!(!e.to_string().contains("pw"));
    }

    #[test]
    fn errors_never_contain_the_secret() {
        let s = Secrets::with_backend(Arc::new(MemoryBackend::new()));
        let secret = "correct horse battery staple";
        let e = s.set("bad id", SecretString::from(secret)).unwrap_err();
        assert!(!e.to_string().contains(secret));
        assert!(!format!("{e:?}").contains(secret));
        let dbg = format!("{:?}", SecretString::from(secret));
        assert!(!dbg.contains(secret));
    }

    #[test]
    fn keyring_errors_are_classified_without_data() {
        assert_eq!(classify(keyring::Error::NoEntry), BackendError::NotFound);
        assert_eq!(
            classify(keyring::Error::NoDefaultStore),
            BackendError::Unavailable
        );
        assert_eq!(
            classify(keyring::Error::BadEncoding(b"secret".to_vec())),
            BackendError::Failed
        );
    }

    /// Exercises the real OS store. Run with `cargo test -p termpeek-store -- --ignored`
    /// on a desktop session with an unlocked keychain / Secret Service.
    #[test]
    #[ignore = "touches the real OS credential store"]
    fn real_os_store_roundtrip() {
        let s = Secrets::os();
        assert!(s.is_available(), "no OS credential store available");
        let id = s
            .set(&sid(), SecretString::from("termpeek-test-secret"))
            .unwrap();
        assert_eq!(s.get(&id).unwrap().expose_secret(), "termpeek-test-secret");
        s.delete(&id).unwrap();
        assert_eq!(s.get(&id).unwrap_err().code(), crate::ErrorCode::NotFound);
    }
}

#[cfg(test)]
mod unavailable_tests {
    use super::*;

    #[test]
    fn unavailable_store_refuses_everything() {
        let s = Secrets::unavailable();
        assert!(!s.is_available());
        let sid = crate::new_id();
        assert_eq!(
            s.set(&sid, SecretString::from("x")).unwrap_err().code(),
            crate::ErrorCode::StoreUnavailable
        );
        assert_eq!(
            s.get(&crate::new_id()).unwrap_err().code(),
            crate::ErrorCode::StoreUnavailable
        );
    }
}
