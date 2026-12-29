//! Persistent state for the SSH client: saved sessions (`sessions.json`),
//! settings (`settings.json`) and secrets in the OS credential store.
//! No Tauri dependency and no network access.
//!
//! # Rule: the session file never contains a secret
//!
//! Passwords, key passphrases and private keys are never part of [`Session`],
//! [`AuthConfig`] or [`Forward`] and are never written to any file by this
//! crate. They are kept only in the OS credential store via [`Secrets`] and
//! referenced from a session by an opaque `credentialId` (docs/security-requirements.md S1 to S3).
//! The `no_secret_fields` test below enforces this.
//!
//! # Usage
//!
//! ```no_run
//! use termpeek_store::{default_config_dir, Secrets, SessionStore, SettingsStore};
//! let dir = default_config_dir()?;
//! let sessions = SessionStore::open(&dir, Secrets::os())?;
//! let settings = SettingsStore::open(&dir)?;
//! # Ok::<(), termpeek_store::StoreError>(())
//! ```

mod error;
mod fsutil;
mod model;
mod secrets;
mod sessions;
mod settings;
mod tabs;

pub use error::{ErrorCode, Result, StoreError};
pub use fsutil::{default_config_dir, APP_NAME};
pub use model::{
    is_network_or_device_path, new_id, normalize_folder, parse_id, validate_graph, AuthConfig, Env,
    Forward, ForwardKind, Session, DEFAULT_BIND_HOST, MAX_FOLDER_DEPTH, MAX_FOLDER_LEN,
    MAX_FOLDER_SEGMENT_LEN, MAX_FORWARDS, MAX_HOST_LEN, MAX_JUMPS, MAX_NAME_LEN, MAX_PATH_LEN,
    MAX_SESSIONS, MAX_STARTUP_COMMAND_LEN, MAX_USER_LEN,
};
#[cfg(any(test, feature = "test-support"))]
pub use secrets::memory::MemoryBackend;
pub use secrets::{BackendError, SecretBackend, Secrets, MAX_SECRET_LEN, SERVICE};
pub use sessions::{
    ImportItem, SessionStore, MAX_SESSIONS_FILE_BYTES, SESSIONS_FILE, SESSIONS_VERSION,
};
pub use settings::{
    valid_chord, valid_command_id, valid_font_family, valid_style_name, AgentControl, Cursor,
    CursorStyle, CustomIcon, FolderStyle, Fonts, HighlightRule, Highlights, Layout, SessionLogs,
    Settings, SettingsStore, Snippet, LETTER_SPACING_RANGE, LINE_HEIGHT_RANGE, MAX_CHORD_LEN,
    MAX_COMMAND_ID_LEN, MAX_FONT_FAMILY_LEN, MAX_KEYBINDINGS, SCROLLBACK_MAX, SETTINGS_FILE,
    SETTINGS_VERSION, TERMINAL_SIZE_RANGE, UI_SIZE_RANGE,
};

pub use tabs::{load_tabs, save_tabs, MAX_TABS_BYTES, TABS_FILE};

/// Re-exported so callers construct secrets with the same type.
pub use secrecy::{ExposeSecret, SecretString};

#[cfg(test)]
mod no_secret_tests {
    use super::*;
    use serde_json::Value;
    use std::sync::Arc;

    /// Field names that would indicate a secret value being serialised.
    const FORBIDDEN: &[&str] = &[
        "password",
        "passphrase",
        "secret",
        "privatekey",
        "private_key",
        "token",
        "pass",
        "pwd",
        "key",
    ];

    fn collect_keys(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                for (k, v) in m {
                    out.push(k.clone());
                    collect_keys(v, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|v| collect_keys(v, out)),
            _ => {}
        }
    }

    fn every_auth_kind() -> Vec<AuthConfig> {
        let cred = Some(new_id());
        vec![
            AuthConfig::Agent {},
            AuthConfig::Key {
                key_path: "~/.ssh/id_ed25519".into(),
                cert_path: Some("~/.ssh/id_ed25519-cert.pub".into()),
                credential_id: cred.clone(),
            },
            AuthConfig::Password {
                credential_id: cred,
            },
            AuthConfig::Interactive {},
        ]
    }

    /// Exhaustive match: adding an AuthConfig variant forces a review of this test.
    fn allowed_fields(a: &AuthConfig) -> &'static [&'static str] {
        match a {
            AuthConfig::Agent {} => &["kind"],
            AuthConfig::Key { .. } => &["kind", "keyPath", "certPath", "credentialId"],
            AuthConfig::Password { .. } => &["kind", "credentialId"],
            AuthConfig::Interactive {} => &["kind"],
        }
    }

    #[test]
    fn no_secret_fields() {
        let mut sessions = Vec::new();
        for auth in every_auth_kind() {
            let mut s = Session::new("n", "h", "u");
            s.id = new_id();
            s.auth = auth.clone();
            s.startup_command = Some("uptime".into());
            s.forwards.push(Forward {
                id: new_id(),
                kind: ForwardKind::Local,
                bind_host: DEFAULT_BIND_HOST.into(),
                bind_port: 1,
                target_host: Some("t".into()),
                target_port: Some(2),
                auto_start: false,
                allow_non_loopback: false,
            });
            let v = serde_json::to_value(&s).unwrap();
            let auth_keys: Vec<String> = v["auth"].as_object().unwrap().keys().cloned().collect();
            for k in &auth_keys {
                assert!(
                    allowed_fields(&auth).contains(&k.as_str()),
                    "unexpected auth field {k}"
                );
            }
            sessions.push(s);
        }
        let v = serde_json::to_value(&sessions).unwrap();
        let mut keys = Vec::new();
        collect_keys(&v, &mut keys);
        for k in keys {
            let lower = k.to_lowercase();
            assert!(
                !FORBIDDEN.contains(&lower.as_str()),
                "secret-bearing field {k} in session JSON"
            );
            assert!(
                !lower.contains("password")
                    && !lower.contains("passphrase")
                    && !lower.contains("secret"),
                "secret-bearing field {k} in session JSON"
            );
        }
    }

    #[test]
    fn saved_file_contains_no_secret_for_any_auth_kind() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(MemoryBackend::new());
        let store = SessionStore::open(dir.path(), Secrets::with_backend(backend.clone())).unwrap();
        let marker = "S3cr3t-Marker-Value";
        for auth in every_auth_kind() {
            let mut s = Session::new("n", "h", "u");
            s.auth = auth;
            let s = store.save(s).unwrap();
            if s.auth.supports_credential() {
                store
                    .set_credential(&s.id, SecretString::from(marker))
                    .unwrap();
            }
        }
        assert_eq!(backend.len(), 2);
        let raw = std::fs::read_to_string(dir.path().join(SESSIONS_FILE)).unwrap();
        assert!(!raw.contains(marker));
        // Nothing else in the directory holds it either.
        for e in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(e.unwrap().path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(marker));
        }
        let mut keys = Vec::new();
        collect_keys(&serde_json::from_str(&raw).unwrap(), &mut keys);
        assert!(keys
            .iter()
            .all(|k| !FORBIDDEN.contains(&k.to_lowercase().as_str())));
    }
}
