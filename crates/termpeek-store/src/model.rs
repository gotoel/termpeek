//! Session data types, exactly as in `docs/ipc.md`, plus per-record validation.
//!
//! # Rule: no secrets in these types
//!
//! `Session`, `AuthConfig` and `Forward` are written verbatim to `sessions.json`
//! and sent to the webview. They must never hold a password, passphrase, private
//! key or any other secret (docs/security-requirements.md S1, S2). Secrets live only in the OS
//! credential store and are referenced by an opaque `credentialId`. All three
//! types use `deny_unknown_fields`, so a secret-bearing field smuggled in from
//! the frontend or a hand-edited file is rejected rather than stored.

use serde::{Deserialize, Serialize};

use crate::error::{Result, StoreError};

pub const MAX_ID_LEN: usize = 45;
pub const MAX_NAME_LEN: usize = 128;
pub const MAX_HOST_LEN: usize = 253;
pub const MAX_USER_LEN: usize = 128;
pub const MAX_PATH_LEN: usize = 4096;
pub const MAX_FOLDER_LEN: usize = 512;
pub const MAX_FOLDER_SEGMENT_LEN: usize = 64;
pub const MAX_FOLDER_DEPTH: usize = 16;
pub const MAX_JUMPS: usize = 8;
pub const MAX_FORWARDS: usize = 64;
pub const MAX_STARTUP_COMMAND_LEN: usize = 4096;
pub const MAX_SESSIONS: usize = 10_000;

/// Default bind address for forwards (S8).
pub const DEFAULT_BIND_HOST: &str = "127.0.0.1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AuthConfig {
    Agent {},
    Key {
        key_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cert_path: Option<String>,
        /// Saved passphrase, as an opaque id into the OS store.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_id: Option<String>,
    },
    Password {
        /// Saved password, as an opaque id into the OS store. Absent = prompt every time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_id: Option<String>,
    },
    Interactive {},
}

impl AuthConfig {
    pub fn credential_id(&self) -> Option<&str> {
        match self {
            AuthConfig::Key { credential_id, .. } | AuthConfig::Password { credential_id } => {
                credential_id.as_deref()
            }
            AuthConfig::Agent {} | AuthConfig::Interactive {} => None,
        }
    }

    /// Whether this auth kind can reference a saved secret.
    pub fn supports_credential(&self) -> bool {
        matches!(self, AuthConfig::Key { .. } | AuthConfig::Password { .. })
    }

    /// Sets the credential id; ignored for kinds that cannot hold one.
    pub(crate) fn set_credential_id(&mut self, id: Option<String>) {
        match self {
            AuthConfig::Key { credential_id, .. } | AuthConfig::Password { credential_id } => {
                *credential_id = id
            }
            AuthConfig::Agent {} | AuthConfig::Interactive {} => {}
        }
    }

    pub(crate) fn same_kind(&self, other: &AuthConfig) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    fn normalize(&mut self) -> Result<()> {
        match self {
            AuthConfig::Key {
                key_path,
                cert_path,
                credential_id,
            } => {
                check_path("auth.keyPath", key_path)?;
                if let Some(c) = cert_path.as_mut() {
                    if c.is_empty() {
                        *cert_path = None;
                    } else {
                        check_path("auth.certPath", c)?;
                    }
                }
                normalize_opt_id("auth.credentialId", credential_id)?;
            }
            AuthConfig::Password { credential_id } => {
                normalize_opt_id("auth.credentialId", credential_id)?;
            }
            AuthConfig::Agent {} | AuthConfig::Interactive {} => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
}

fn default_bind_host() -> String {
    DEFAULT_BIND_HOST.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Forward {
    /// Empty on input means "mint a new id".
    #[serde(default)]
    pub id: String,
    pub kind: ForwardKind,
    #[serde(default = "default_bind_host")]
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_port: Option<u16>,
    #[serde(default)]
    pub auto_start: bool,
    /// The user explicitly allowed a bind address other than loopback
    /// (docs/security-requirements.md S8). Checked again when the forward starts.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_non_loopback: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Forward {
    fn normalize(&mut self) -> Result<()> {
        if self.id.is_empty() {
            self.id = new_id();
        } else {
            self.id = parse_id("forwards.id", &self.id)?;
        }
        let bh = self.bind_host.trim();
        self.bind_host = if bh.is_empty() {
            default_bind_host()
        } else {
            bh.to_string()
        };
        check_host("forwards.bindHost", &self.bind_host)?;
        if self.bind_port == 0 {
            return Err(StoreError::invalid(
                "forwards.bindPort must be between 1 and 65535.",
            ));
        }
        if let Some(t) = self.target_host.as_mut() {
            *t = t.trim().to_string();
        }
        match self.kind {
            ForwardKind::Local | ForwardKind::Remote => {
                let (Some(h), Some(p)) = (&self.target_host, self.target_port) else {
                    return Err(StoreError::invalid(
                        "Local and remote forwards need targetHost and targetPort.",
                    ));
                };
                check_host("forwards.targetHost", h)?;
                if p == 0 {
                    return Err(StoreError::invalid(
                        "forwards.targetPort must be between 1 and 65535.",
                    ));
                }
            }
            ForwardKind::Dynamic => {
                if self.target_host.is_some() || self.target_port.is_some() {
                    return Err(StoreError::invalid(
                        "Dynamic forwards must not have a target.",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Env {
    Production,
    Staging,
    Dev,
}

/// A saved session. See the module docs: this type must never carry a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Session {
    /// Empty on input to `SessionStore::save` means "create".
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// "/"-separated folder path; "" is the root.
    #[serde(default)]
    pub folder: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: String,
    pub auth: AuthConfig,
    /// Session ids of jump hosts, first hop first.
    #[serde(default)]
    pub jump: Vec<String>,
    #[serde(default)]
    pub forwards: Vec<Forward>,
    #[serde(default)]
    pub env: Option<Env>,
    /// File browser follows the terminal's folder. On unless switched off.
    #[serde(default = "default_true")]
    pub follow_cwd: bool,
    #[serde(default)]
    pub x11: bool,
    #[serde(default)]
    pub agent_forward: bool,
    #[serde(default)]
    pub legacy_algos: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_command: Option<String>,
    /// Icon and colour names; `None` = the folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Session {
    /// A minimal session with agent auth, port 22, folder tracking on and every other option off.
    pub fn new(name: &str, host: &str, user: &str) -> Self {
        Session {
            id: String::new(),
            name: name.to_string(),
            folder: String::new(),
            host: host.to_string(),
            port: 22,
            user: user.to_string(),
            auth: AuthConfig::Agent {},
            jump: Vec::new(),
            forwards: Vec::new(),
            env: None,
            follow_cwd: true,
            x11: false,
            agent_forward: false,
            legacy_algos: false,
            startup_command: None,
            icon: None,
            color: None,
        }
    }

    /// Validates and normalises the fields that do not depend on other sessions.
    /// Does not touch `id` (the store owns id assignment) and does not check that
    /// jump ids exist; see [`validate_graph`].
    pub fn normalize(&mut self) -> Result<()> {
        self.host = self.host.trim().to_string();
        check_host("host", &self.host)?;
        if self.port == 0 {
            return Err(StoreError::invalid("port must be between 1 and 65535."));
        }
        self.user = self.user.trim().to_string();
        check_text("user", &self.user, MAX_USER_LEN)?;
        if self.user.chars().any(char::is_whitespace) || self.user.starts_with('-') {
            return Err(StoreError::invalid(
                "user must not contain spaces or start with '-'.",
            ));
        }
        let name = self.name.trim();
        self.name = if name.is_empty() {
            self.host.clone()
        } else {
            name.to_string()
        };
        check_text("name", &self.name, MAX_NAME_LEN)?;
        self.folder = normalize_folder(&self.folder)?;
        self.auth.normalize()?;

        if self.jump.len() > MAX_JUMPS {
            return Err(StoreError::invalid(format!(
                "A session can have at most {MAX_JUMPS} jump hosts."
            )));
        }
        let mut jumps = Vec::with_capacity(self.jump.len());
        for j in &self.jump {
            let j = parse_id("jump", j)?;
            if jumps.contains(&j) {
                return Err(StoreError::invalid("The jump list contains a duplicate."));
            }
            jumps.push(j);
        }
        self.jump = jumps;

        if self.forwards.len() > MAX_FORWARDS {
            return Err(StoreError::invalid(format!(
                "A session can have at most {MAX_FORWARDS} forwards."
            )));
        }
        for f in &mut self.forwards {
            f.normalize()?;
        }
        for (i, f) in self.forwards.iter().enumerate() {
            if self.forwards[..i].iter().any(|g| g.id == f.id) {
                return Err(StoreError::invalid("Two forwards have the same id."));
            }
        }

        if let Some(cmd) = self.startup_command.as_mut() {
            if cmd.trim().is_empty() {
                self.startup_command = None;
            } else {
                check_no_nul("startupCommand", cmd, MAX_STARTUP_COMMAND_LEN)?;
            }
        }
        // Decoration only: an unusable name is dropped, never an error.
        for n in [&mut self.icon, &mut self.color] {
            if n.as_deref().is_some_and(|s| !crate::valid_style_name(s)) {
                *n = None;
            }
        }
        Ok(())
    }
}

/// Mints a new random id.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().hyphenated().to_string()
}

/// Parses a UUID and returns its canonical lowercase hyphenated form.
pub fn parse_id(field: &str, s: &str) -> Result<String> {
    if s.len() > MAX_ID_LEN {
        return Err(StoreError::invalid(format!("{field} is not a valid id.")));
    }
    uuid::Uuid::try_parse(s)
        .map(|u| u.hyphenated().to_string())
        .map_err(|_| StoreError::invalid(format!("{field} is not a valid id.")))
}

fn normalize_opt_id(field: &str, id: &mut Option<String>) -> Result<()> {
    if let Some(s) = id.as_ref() {
        *id = Some(parse_id(field, s)?);
    }
    Ok(())
}

/// Normalises a folder path: "\" becomes "/", leading/trailing separators and
/// whitespace around segments are dropped; empty, "." and ".." segments are
/// rejected, as are over-long paths. "" is the root.
pub fn normalize_folder(raw: &str) -> Result<String> {
    if raw.len() > MAX_FOLDER_LEN * 2 {
        return Err(StoreError::invalid("folder is too long."));
    }
    let replaced = raw.replace('\\', "/");
    let trimmed = replaced.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let mut segs = Vec::new();
    for seg in trimmed.split('/') {
        let seg = seg.trim();
        if seg.is_empty() {
            return Err(StoreError::invalid(
                "folder must not contain empty segments.",
            ));
        }
        if seg == "." || seg == ".." {
            return Err(StoreError::invalid(
                "folder must not contain '.' or '..' segments.",
            ));
        }
        check_text("folder", seg, MAX_FOLDER_SEGMENT_LEN)?;
        segs.push(seg);
    }
    if segs.len() > MAX_FOLDER_DEPTH {
        return Err(StoreError::invalid(format!(
            "folder can be at most {MAX_FOLDER_DEPTH} levels deep."
        )));
    }
    let out = segs.join("/");
    if out.len() > MAX_FOLDER_LEN {
        return Err(StoreError::invalid("folder is too long."));
    }
    Ok(out)
}

/// Checks the cross-session rules for a full session list: unique ids, jump
/// ids exist, no self-reference and no cycle through jump lists.
pub fn validate_graph(sessions: &[Session]) -> Result<()> {
    use std::collections::HashMap;
    if sessions.len() > MAX_SESSIONS {
        return Err(StoreError::invalid(format!(
            "At most {MAX_SESSIONS} sessions can be saved."
        )));
    }
    let mut index: HashMap<&str, usize> = HashMap::with_capacity(sessions.len());
    for (i, s) in sessions.iter().enumerate() {
        if index.insert(s.id.as_str(), i).is_some() {
            return Err(StoreError::AlreadyExists(
                "Two sessions have the same id.".into(),
            ));
        }
    }
    for s in sessions {
        for j in &s.jump {
            if *j == s.id {
                return Err(StoreError::invalid(
                    "A session cannot use itself as a jump host.",
                ));
            }
            if !index.contains_key(j.as_str()) {
                return Err(StoreError::invalid(
                    "A jump host refers to a session that does not exist.",
                ));
            }
        }
    }
    // Iterative three-colour DFS over "session -> its jump hosts".
    const WHITE: u8 = 0;
    const GREY: u8 = 1;
    const BLACK: u8 = 2;
    let mut colour = vec![WHITE; sessions.len()];
    for start in 0..sessions.len() {
        if colour[start] != WHITE {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        colour[start] = GREY;
        while let Some(&mut (node, ref mut next)) = stack.last_mut() {
            if let Some(j) = sessions[node].jump.get(*next) {
                *next += 1;
                let Some(&child) = index.get(j.as_str()) else {
                    continue;
                };
                match colour[child] {
                    GREY => {
                        return Err(StoreError::invalid(
                            "Jump hosts form a loop: a session would connect through itself.",
                        ))
                    }
                    WHITE => {
                        colour[child] = GREY;
                        stack.push((child, 0));
                    }
                    _ => {}
                }
            } else {
                colour[node] = BLACK;
                stack.pop();
            }
        }
    }
    Ok(())
}

fn check_text(field: &str, s: &str, max: usize) -> Result<()> {
    if s.len() > max {
        return Err(StoreError::invalid(format!(
            "{field} must be at most {max} bytes."
        )));
    }
    if s.chars().any(char::is_control) {
        return Err(StoreError::invalid(format!(
            "{field} must not contain control characters."
        )));
    }
    Ok(())
}

fn check_no_nul(field: &str, s: &str, max: usize) -> Result<()> {
    if s.len() > max {
        return Err(StoreError::invalid(format!(
            "{field} must be at most {max} bytes."
        )));
    }
    if s.contains('\0') {
        return Err(StoreError::invalid(format!(
            "{field} must not contain NUL characters."
        )));
    }
    Ok(())
}

/// True for paths that name a network share or a Windows device namespace
/// (`\\server\share`, `\\?\UNC\...`, `\\.\pipe\...`). Opening one on Windows makes the
/// OS authenticate to the remote host (NTLM hash leak), so key and certificate paths
/// must never be one. The two-separator test runs on every OS so that a file imported
/// on Linux and used later on Windows is caught too; on Windows the path prefix is
/// parsed as well, and only plain drive paths pass.
pub fn is_network_or_device_path(s: &str) -> bool {
    let b = s.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    let double_sep = b.len() >= 2 && sep(b[0]) && sep(b[1]);
    #[cfg(windows)]
    if !double_sep {
        use std::path::{Component, Path, Prefix};
        if let Some(Component::Prefix(p)) = Path::new(s).components().next() {
            return !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
        }
    }
    double_sep
}

fn check_path(field: &str, s: &str) -> Result<()> {
    if s.trim().is_empty() {
        return Err(StoreError::invalid(format!("{field} must not be empty.")));
    }
    if is_network_or_device_path(s.trim_start()) {
        return Err(StoreError::invalid(format!(
            "{field} must not be a network share or device path."
        )));
    }
    check_text(field, s, MAX_PATH_LEN)
}

/// Host names, IPv4 and IPv6 literals (optionally bracketed, with zone id).
fn check_host(field: &str, s: &str) -> Result<()> {
    if s.is_empty() {
        return Err(StoreError::invalid(format!("{field} must not be empty.")));
    }
    if s.len() > MAX_HOST_LEN {
        return Err(StoreError::invalid(format!(
            "{field} must be at most {MAX_HOST_LEN} characters."
        )));
    }
    if s.starts_with('-') {
        return Err(StoreError::invalid(format!(
            "{field} must not start with '-'."
        )));
    }
    let ok = s
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']' | '%'));
    if !ok {
        return Err(StoreError::invalid(format!(
            "{field} contains characters that are not allowed in a host name."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_id(mut s: Session) -> Session {
        s.id = new_id();
        s
    }

    #[test]
    fn unc_and_device_key_paths_rejected() {
        for bad in [
            r"\\attacker\s\id_rsa",
            r"\\?\UNC\attacker\s\id_rsa",
            r"\\.\pipe\x",
            "//attacker/s/id_rsa",
            r"/\attacker\s",
        ] {
            assert!(is_network_or_device_path(bad), "{bad}");
            let mut s = with_id(Session::new("a", "h", "u"));
            s.auth = AuthConfig::Key {
                key_path: bad.into(),
                cert_path: None,
                credential_id: None,
            };
            assert!(s.normalize().is_err(), "key {bad}");
            s.auth = AuthConfig::Key {
                key_path: "~/.ssh/id".into(),
                cert_path: Some(bad.into()),
                credential_id: None,
            };
            assert!(s.normalize().is_err(), "cert {bad}");
        }
        for ok in ["~/.ssh/id", "/home/u/.ssh/id", r"C:\Users\u\id", "keys/id"] {
            assert!(!is_network_or_device_path(ok), "{ok}");
        }
    }

    #[test]
    fn json_shape_matches_ipc() {
        let mut s = Session::new("web", "10.0.0.1", "deploy");
        s.id = "6f1c1c1e-0000-4000-8000-000000000001".into();
        s.auth = AuthConfig::Key {
            key_path: "~/.ssh/id_ed25519".into(),
            cert_path: None,
            credential_id: None,
        };
        s.forwards.push(Forward {
            id: "6f1c1c1e-0000-4000-8000-000000000002".into(),
            kind: ForwardKind::Local,
            bind_host: "127.0.0.1".into(),
            bind_port: 5432,
            target_host: Some("db".into()),
            target_port: Some(5432),
            auto_start: false,
            allow_non_loopback: false,
        });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["auth"]["kind"], "key");
        assert_eq!(v["auth"]["keyPath"], "~/.ssh/id_ed25519");
        assert!(v["auth"].get("certPath").is_none());
        assert_eq!(v["forwards"][0]["bindHost"], "127.0.0.1");
        assert_eq!(v["forwards"][0]["targetPort"], 5432);
        assert_eq!(v["forwards"][0]["autoStart"], false);
        assert!(v["env"].is_null());
        assert_eq!(v["followCwd"], true);
        assert_eq!(v["agentForward"], false);
        assert_eq!(v["legacyAlgos"], false);
        assert!(v.get("startupCommand").is_none());
        let back: Session = serde_json::from_value(v).unwrap();
        assert_eq!(back, s);

        let a: AuthConfig = serde_json::from_str(r#"{"kind":"agent"}"#).unwrap();
        assert_eq!(a, AuthConfig::Agent {});
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"kind":"agent"}"#);
        let i: AuthConfig = serde_json::from_str(r#"{"kind":"interactive"}"#).unwrap();
        assert_eq!(i, AuthConfig::Interactive {});
        let e: Env = serde_json::from_str(r#""production""#).unwrap();
        assert_eq!(e, Env::Production);
    }

    #[test]
    fn unknown_fields_are_rejected() {
        for bad in [
            r#"{"kind":"agent","password":"x"}"#,
            r#"{"kind":"password","password":"x"}"#,
            r#"{"kind":"key","keyPath":"/k","passphrase":"x"}"#,
            r#"{"kind":"interactive","secret":"x"}"#,
            r#"{"kind":"cert","keyPath":"/k"}"#,
        ] {
            assert!(serde_json::from_str::<AuthConfig>(bad).is_err(), "{bad}");
        }
        let bad_session = r#"{"host":"h","port":22,"auth":{"kind":"agent"},"password":"x"}"#;
        assert!(serde_json::from_str::<Session>(bad_session).is_err());
        assert!(serde_json::from_str::<Session>(
            r#"{"host":"h","port":70000,"auth":{"kind":"agent"}}"#
        )
        .is_err());
    }

    #[test]
    fn forward_defaults_and_rules() {
        let f: Forward = serde_json::from_str(r#"{"kind":"dynamic","bindPort":1080}"#).unwrap();
        assert_eq!(f.bind_host, DEFAULT_BIND_HOST);
        let mut s = Session::new("n", "h", "u");
        s.forwards.push(f);
        s.forwards.push(Forward {
            id: String::new(),
            kind: ForwardKind::Remote,
            bind_host: "  ".into(),
            bind_port: 8080,
            target_host: Some(" localhost ".into()),
            target_port: Some(80),
            auto_start: true,
            allow_non_loopback: false,
        });
        s.normalize().unwrap();
        assert!(uuid::Uuid::parse_str(&s.forwards[0].id).is_ok());
        assert_eq!(s.forwards[1].bind_host, DEFAULT_BIND_HOST);
        assert_eq!(s.forwards[1].target_host.as_deref(), Some("localhost"));

        let mut bad = s.clone();
        bad.forwards[1].target_port = None;
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards[0].target_host = Some("x".into());
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards[0].bind_port = 0;
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards[1].target_host = Some("a b".into());
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards[1].id = bad.forwards[0].id.clone();
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards[0].id = "not-a-uuid".into();
        assert!(bad.normalize().is_err());
        let mut bad = s.clone();
        bad.forwards = (0..=MAX_FORWARDS).map(|_| s.forwards[0].clone()).collect();
        assert!(bad.normalize().is_err());
    }

    #[test]
    fn session_field_validation() {
        let ok = Session::new("", " example.com ", " root ");
        let mut s = ok.clone();
        s.normalize().unwrap();
        assert_eq!(s.host, "example.com");
        assert_eq!(s.name, "example.com");
        assert_eq!(s.user, "root");

        let mut v6 = Session::new("v6", "[fe80::1%eth0]", "");
        v6.normalize().unwrap();

        type Mutation = Box<dyn Fn(&mut Session)>;
        let cases: Vec<Mutation> = vec![
            Box::new(|s| s.host = "".into()),
            Box::new(|s| s.host = "a".repeat(MAX_HOST_LEN + 1)),
            Box::new(|s| s.host = "-oProxyCommand=x".into()),
            Box::new(|s| s.host = "a;b".into()),
            Box::new(|s| s.port = 0),
            Box::new(|s| s.user = "a".repeat(MAX_USER_LEN + 1)),
            Box::new(|s| s.user = "a b".into()),
            Box::new(|s| s.user = "-l".into()),
            Box::new(|s| s.name = "a\nb".into()),
            Box::new(|s| s.name = "a".repeat(MAX_NAME_LEN + 1)),
            Box::new(|s| s.folder = "a/../b".into()),
            Box::new(|s| s.startup_command = Some("a\0b".into())),
            Box::new(|s| s.startup_command = Some("a".repeat(MAX_STARTUP_COMMAND_LEN + 1))),
            Box::new(|s| {
                s.auth = AuthConfig::Key {
                    key_path: " ".into(),
                    cert_path: None,
                    credential_id: None,
                }
            }),
            Box::new(|s| {
                s.auth = AuthConfig::Password {
                    credential_id: Some("nope".into()),
                }
            }),
            Box::new(|s| s.jump = vec!["nope".into()]),
            Box::new(|s| {
                let id = new_id();
                s.jump = vec![id.clone(), id]
            }),
            Box::new(|s| s.jump = (0..=MAX_JUMPS).map(|_| new_id()).collect()),
        ];
        for (i, f) in cases.iter().enumerate() {
            let mut s = ok.clone();
            f(&mut s);
            let e = s.normalize().expect_err(&format!("case {i}"));
            assert_eq!(e.code(), crate::ErrorCode::InvalidInput, "case {i}");
        }
    }

    #[test]
    fn ids_are_canonicalised() {
        let id = parse_id("id", "6F1C1C1E-0000-4000-8000-000000000001").unwrap();
        assert_eq!(id, "6f1c1c1e-0000-4000-8000-000000000001");
        assert!(parse_id("id", "").is_err());
        assert!(parse_id("id", &"a".repeat(100)).is_err());
    }

    #[test]
    fn folder_normalisation() {
        assert_eq!(normalize_folder("").unwrap(), "");
        assert_eq!(normalize_folder("/").unwrap(), "");
        assert_eq!(normalize_folder("Prod").unwrap(), "Prod");
        assert_eq!(normalize_folder("/Prod/ eu /").unwrap(), "Prod/eu");
        assert_eq!(normalize_folder("Prod\\eu\\db").unwrap(), "Prod/eu/db");
        for bad in ["a//b", "a/./b", "..", "a/..", "a/\u{7}"] {
            assert!(normalize_folder(bad).is_err(), "{bad}");
        }
        let deep = vec!["x"; MAX_FOLDER_DEPTH + 1].join("/");
        assert!(normalize_folder(&deep).is_err());
        let long_seg = "x".repeat(MAX_FOLDER_SEGMENT_LEN + 1);
        assert!(normalize_folder(&long_seg).is_err());
        let long = vec!["y".repeat(60); 9].join("/");
        assert!(normalize_folder(&long).is_err());
    }

    #[test]
    fn graph_detects_self_missing_and_cycles() {
        let a = with_id(Session::new("a", "a", ""));
        let b = with_id(Session::new("b", "b", ""));
        let c = with_id(Session::new("c", "c", ""));

        // Valid chain c -> b -> a, plus a diamond.
        let mut ok = vec![a.clone(), b.clone(), c.clone()];
        ok[1].jump = vec![a.id.clone()];
        ok[2].jump = vec![b.id.clone(), a.id.clone()];
        validate_graph(&ok).unwrap();

        let mut selfref = vec![a.clone()];
        selfref[0].jump = vec![a.id.clone()];
        assert!(validate_graph(&selfref).is_err());

        let mut missing = vec![a.clone()];
        missing[0].jump = vec![new_id()];
        assert!(validate_graph(&missing).is_err());

        let mut two = vec![a.clone(), b.clone()];
        two[0].jump = vec![b.id.clone()];
        two[1].jump = vec![a.id.clone()];
        assert!(validate_graph(&two).is_err());

        let mut three = vec![a.clone(), b.clone(), c.clone()];
        three[0].jump = vec![b.id.clone()];
        three[1].jump = vec![c.id.clone()];
        three[2].jump = vec![a.id.clone()];
        assert!(validate_graph(&three).is_err());

        let dup = vec![a.clone(), a.clone()];
        assert_eq!(
            validate_graph(&dup).unwrap_err().code(),
            crate::ErrorCode::AlreadyExists
        );
    }
}
