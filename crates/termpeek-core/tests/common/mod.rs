//! Shared helpers for integration tests. Tests are skipped unless
//! TERMPEEK_TEST_TARGET_PORT is set (panic instead with
//! TERMPEEK_TEST_REQUIRE_DOCKER=1).
//!
//! Preferred hosts: the shared `tests/docker` set (target, bastion, hidden,
//! legacy): `tests/docker/setup.sh && . tests/docker/.secrets/env`. The
//! crate's older single-container setup (`tests/support/start.sh`) still
//! works; secret file names are mapped between the two layouts in
//! [`Env::file`].
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use termpeek_core::secrecy::SecretString;
use termpeek_core::*;

pub struct Env {
    pub target_port: u16,
    pub bastion_port: Option<u16>,
    pub legacy_port: Option<u16>,
    pub secrets: PathBuf,
    pub user: String,
    /// True for the shared tests/docker layout.
    pub shared: bool,
}

fn port_var(name: &str) -> Option<u16> {
    std::env::var(name).ok().and_then(|p| p.parse().ok())
}

impl Env {
    pub fn get() -> Option<Env> {
        let Some(port) = port_var("TERMPEEK_TEST_TARGET_PORT") else {
            if std::env::var("TERMPEEK_TEST_REQUIRE_DOCKER").as_deref() == Ok("1") {
                panic!("docker test hosts required; run tests/docker/setup.sh");
            }
            eprintln!(
                "skipping integration test: TERMPEEK_TEST_TARGET_PORT not set \
                 (tests/docker/setup.sh && . tests/docker/.secrets/env)"
            );
            return None;
        };
        let secrets = PathBuf::from(std::env::var("TERMPEEK_TEST_SECRETS_DIR").ok()?);
        let user = std::env::var("TERMPEEK_TEST_USER").unwrap_or_else(|_| "termpeek".into());
        let shared = secrets.join("hostkeys").is_dir() && secrets.join("known_hosts").is_file();
        Some(Env {
            target_port: port,
            bastion_port: port_var("TERMPEEK_TEST_BASTION_PORT"),
            legacy_port: port_var("TERMPEEK_TEST_LEGACY_PORT"),
            secrets,
            user,
            shared,
        })
    }

    /// Map the crate's historical secret names onto the shared layout.
    fn alias(&self, name: &str) -> Option<PathBuf> {
        if !self.shared {
            return Some(self.secrets.join(name));
        }
        let mapped = match name {
            "id_ed25519_enc" => "id_ed25519_passphrase",
            "passphrase" => "password",
            "id_cert" => "cert_ed25519",
            "id_cert-cert.pub" => "cert_ed25519-cert.pub",
            "target_host_ed25519.pub" => "hostkeys/target/ssh_host_ed25519_key.pub",
            "id_cert_expired" | "id_cert_expired-cert.pub" => {
                return expired_cert_dir(&self.secrets).map(|d| d.join(name));
            }
            other => other,
        };
        Some(self.secrets.join(mapped))
    }

    pub fn file(&self, name: &str) -> Option<PathBuf> {
        match self.alias(name) {
            Some(p) if p.exists() => Some(p),
            _ => {
                eprintln!(
                    "skipping: {} not present in TERMPEEK_TEST_SECRETS_DIR",
                    name
                );
                None
            }
        }
    }

    pub fn read(&self, name: &str) -> Option<String> {
        self.file(name)
            .map(|p| std::fs::read_to_string(p).unwrap().trim().to_string())
    }

    pub fn params(&self, auth: AuthConfig) -> ConnectParams {
        let mut p = ConnectParams::new("127.0.0.1", self.target_port, self.user.clone(), auth);
        p.connect_timeout = Duration::from_secs(10);
        p
    }
}

/// Fresh known_hosts setup in a temp dir, never touching ~/.ssh.
pub fn known_hosts(dir: &Path) -> KnownHosts {
    KnownHosts::new(vec![], dir.join("app").join("known_hosts"))
}

/// Pre-trust all of the target's host keys (from the secrets dir). With the
/// shared hosts this reads their generated known_hosts (all hosts).
pub fn trusted_known_hosts(env: &Env, dir: &Path) -> KnownHosts {
    if env.shared {
        return KnownHosts::new(
            vec![env.secrets.join("known_hosts")],
            dir.join("app").join("known_hosts"),
        );
    }
    let kh = known_hosts(dir);
    for f in [
        "target_host_ed25519.pub",
        "target_host_ecdsa.pub",
        "target_host_rsa.pub",
    ] {
        if let Some(t) = env.read(f) {
            let k = russh::keys::PublicKey::from_openssh(&t).unwrap();
            kh.add("127.0.0.1", env.target_port, &k).unwrap();
        }
    }
    kh
}

/// An expired certificate for `cert_ed25519`, signed with the shared test
/// user CA into a private temp dir (needs `ssh-keygen`).
fn expired_cert_dir(secrets: &Path) -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("termpeek-core-expired-{}", std::process::id()));
        std::fs::create_dir_all(&d).ok()?;
        let key = d.join("id_cert_expired");
        std::fs::copy(secrets.join("cert_ed25519"), &key).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).ok()?;
        }
        std::fs::copy(
            secrets.join("cert_ed25519.pub"),
            d.join("id_cert_expired.pub"),
        )
        .ok()?;
        let ok = std::process::Command::new("ssh-keygen")
            .args(["-q", "-s"])
            .arg(secrets.join("user_ca"))
            .args([
                "-I",
                "termpeek-expired",
                "-n",
                "tester",
                "-V",
                "20200101:20200102",
            ])
            .arg(d.join("id_cert_expired.pub"))
            .status()
            .ok()?
            .success();
        ok.then_some(d)
    })
    .clone()
}

/// Key auth with the shared hosts' authorised ed25519 key.
pub fn key_auth(env: &Env) -> Option<AuthConfig> {
    Some(AuthConfig::Key {
        key_path: env.file("id_ed25519")?,
        cert_path: None,
        credential_id: None,
    })
}

/// Connect, retrying a few times on a dropped handshake: the shared test
/// sshd keeps OpenSSH's default `MaxStartups 10:30:100`, so parallel tests
/// sometimes get their unauthenticated connection dropped.
pub async fn connect_retry(
    params: ConnectParams,
    kh: KnownHosts,
    prompter: Arc<dyn Prompter>,
) -> Result<Connection> {
    let mut last = None;
    for attempt in 0..4 {
        match Connection::connect(params.clone(), kh.clone(), prompter.clone(), no_creds()).await {
            Err(e) if e.code() == ErrorCode::Network => {
                last = Some(e);
                tokio::time::sleep(Duration::from_millis(300 * (attempt + 1))).await;
            }
            r => return r,
        }
    }
    Err(last.unwrap_or_else(|| Error::Network("retries exhausted".into())))
}

/// A key-authenticated connection to the target with trusted host keys.
pub async fn target_conn(env: &Env, dir: &Path) -> Option<Arc<Connection>> {
    let auth = key_auth(env)?;
    Some(Arc::new(
        connect_retry(
            env.params(auth),
            trusted_known_hosts(env, dir),
            TestPrompter::new().arc(),
        )
        .await
        .expect("connect to target"),
    ))
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(data);
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// Deterministic pseudo-random bytes (xorshift), so tests need no RNG crate.
pub fn pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x & 0xff) as u8
        })
        .collect()
}

pub fn secret(s: &str) -> SecretString {
    SecretString::from(s.to_string())
}

#[derive(Default)]
pub struct Calls {
    pub unknown: Vec<HostKeyPrompt>,
    pub changed: Vec<HostKeyChangedPrompt>,
    pub password: usize,
    pub passphrase: usize,
    pub interactive: Vec<InteractivePrompt>,
}

/// Scripted prompter. Empty queues mean "cancel".
pub struct TestPrompter {
    pub host_key: HostKeyDecision,
    pub passwords: Mutex<VecDeque<String>>,
    pub passphrases: Mutex<VecDeque<String>>,
    pub answers: Mutex<VecDeque<Vec<String>>>,
    pub save: bool,
    pub calls: Mutex<Calls>,
}

impl TestPrompter {
    pub fn new() -> Self {
        Self {
            host_key: HostKeyDecision::Accept { remember: true },
            passwords: Mutex::new(VecDeque::new()),
            passphrases: Mutex::new(VecDeque::new()),
            answers: Mutex::new(VecDeque::new()),
            save: false,
            calls: Mutex::new(Calls::default()),
        }
    }
    pub fn host_key(mut self, d: HostKeyDecision) -> Self {
        self.host_key = d;
        self
    }
    pub fn password(self, p: &str) -> Self {
        self.passwords.lock().unwrap().push_back(p.into());
        self
    }
    pub fn passphrase(self, p: &str) -> Self {
        self.passphrases.lock().unwrap().push_back(p.into());
        self
    }
    pub fn answers(self, a: &[&str]) -> Self {
        self.answers
            .lock()
            .unwrap()
            .push_back(a.iter().map(|s| s.to_string()).collect());
        self
    }
    pub fn saving(mut self) -> Self {
        self.save = true;
        self
    }
    pub fn arc(self) -> Arc<Self> {
        Arc::new(self)
    }
}

#[async_trait]
impl Prompter for TestPrompter {
    async fn host_key_unknown(&self, p: &HostKeyPrompt) -> HostKeyDecision {
        self.calls.lock().unwrap().unknown.push(p.clone());
        self.host_key
    }
    async fn host_key_changed(&self, p: &HostKeyChangedPrompt) {
        self.calls.lock().unwrap().changed.push(p.clone());
    }
    async fn password(&self, _host: &str, _user: &str, _can_save: bool) -> Option<SecretReply> {
        self.calls.lock().unwrap().password += 1;
        let p = self.passwords.lock().unwrap().pop_front()?;
        Some(SecretReply {
            value: secret(&p),
            save: self.save,
        })
    }
    async fn passphrase(&self, _key: &Path, _can_save: bool) -> Option<SecretReply> {
        self.calls.lock().unwrap().passphrase += 1;
        let p = self.passphrases.lock().unwrap().pop_front()?;
        Some(SecretReply {
            value: secret(&p),
            save: self.save,
        })
    }
    async fn interactive(&self, p: &InteractivePrompt) -> Option<Vec<SecretString>> {
        self.calls.lock().unwrap().interactive.push(p.clone());
        let a = self.answers.lock().unwrap().pop_front()?;
        Some(a.iter().map(|s| secret(s)).collect())
    }
}

/// In-memory credential source that records saves.
#[derive(Default)]
pub struct MemCreds {
    pub stored: Mutex<Vec<(String, String)>>,
    pub saved: Mutex<Vec<(CredentialKind, String)>>,
}

#[async_trait]
impl CredentialSource for MemCreds {
    async fn get(&self, id: &str) -> Result<Option<SecretString>> {
        Ok(self
            .stored
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == id)
            .map(|(_, v)| secret(v)))
    }
    fn can_save(&self) -> bool {
        true
    }
    async fn save(&self, kind: &CredentialKind, s: &SecretString) -> Result<()> {
        use termpeek_core::secrecy::ExposeSecret;
        self.saved
            .lock()
            .unwrap()
            .push((kind.clone(), s.expose_secret().to_string()));
        Ok(())
    }
}

pub fn no_creds() -> Arc<dyn CredentialSource> {
    Arc::new(NoCredentials)
}

/// Read shell output until `needle` appears (or time out). Returns all
/// data seen and any cwd events.
pub async fn read_until(
    out: &mut ShellOutput,
    needle: &str,
    secs: u64,
) -> (String, Vec<CwdChange>) {
    let mut buf = Vec::new();
    let mut cwds = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let ev = tokio::time::timeout_at(deadline, out.recv()).await;
        match ev {
            Ok(Some(ShellEvent::Data(d))) => buf.extend_from_slice(&d),
            Ok(Some(ShellEvent::Cwd(c))) => cwds.push(c),
            Ok(Some(ShellEvent::Exit(_))) | Ok(None) => break,
            Err(_) => break,
        }
        if String::from_utf8_lossy(&buf).contains(needle) {
            break;
        }
    }
    (String::from_utf8_lossy(&buf).into_owned(), cwds)
}
