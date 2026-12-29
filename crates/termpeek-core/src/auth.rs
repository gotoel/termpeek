//! Authentication: configuration, the caller-facing `Prompter` and
//! `CredentialSource` traits, key / certificate loading, and the auth
//! sequence (docs/security-requirements.md S4, 5.6).
//!
//! Secrets (passwords, passphrases, interactive answers) only ever travel in
//! [`SecretString`]. None of the types here derive `Debug` over secret data,
//! and no error built here contains secret material (S3).
//!
//! Known limitation: russh's `authenticate_password` and
//! `authenticate_keyboard_interactive_respond` take plain `String`s, so the
//! secret is copied into a non-zeroizing buffer inside russh for the duration
//! of the request. We expose it as late as possible and drop our copy at once.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::{Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{MethodKind, MethodSet};
use secrecy::{ExposeSecret, SecretString};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

/// Largest key / certificate file we will read.
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;
/// How many times to re-prompt for a password or passphrase.
const MAX_SECRET_PROMPTS: usize = 3;
/// Bound on keyboard-interactive rounds (a hostile server could loop forever).
const MAX_KBD_ROUNDS: usize = 16;
/// Bound on agent identities offered (servers cut off after MaxAuthTries).
const MAX_AGENT_IDENTITIES: usize = 8;

/// How a session authenticates. Mirrors `AuthConfig` in docs/ipc.md.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthConfig {
    /// ssh-agent identities.
    Agent,
    /// A private key file by path (never copied, S4), optionally with an
    /// OpenSSH certificate. `credential_id` refers to a saved passphrase.
    Key {
        key_path: PathBuf,
        cert_path: Option<PathBuf>,
        credential_id: Option<String>,
    },
    /// Password; `credential_id` refers to a saved password, absent means
    /// prompt every time.
    Password { credential_id: Option<String> },
    /// Keyboard-interactive (MFA, device codes, PAM prompts).
    Interactive,
}

// ---------------------------------------------------------------- prompts

/// Data for an unknown-host-key prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    /// `SHA256:...`
    pub fingerprint: String,
}

/// Data for the (informational) changed-host-key notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyChangedPrompt {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub known_key_type: String,
    pub known_fingerprint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKeyDecision {
    Accept { remember: bool },
    Reject,
}

/// A secret typed by the user, plus whether they ticked "save".
pub struct SecretReply {
    pub value: SecretString,
    pub save: bool,
}

impl std::fmt::Debug for SecretReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretReply")
            .field("value", &"[redacted]")
            .field("save", &self.save)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractiveField {
    /// Server-supplied text, control characters removed.
    pub prompt: String,
    /// Whether the answer may be shown while typed.
    pub echo: bool,
}

/// One keyboard-interactive round. All strings are server-supplied and have
/// had control characters (other than newline and tab) removed; render them
/// as plain text only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractivePrompt {
    pub name: String,
    pub instructions: String,
    pub fields: Vec<InteractiveField>,
}

/// Answers questions during connect. Implemented by the UI layer; each method
/// maps to a `Prompt` kind in docs/ipc.md. Returning `None` means the user
/// cancelled, which aborts the connection with [`Error::Cancelled`].
#[async_trait]
pub trait Prompter: Send + Sync {
    async fn host_key_unknown(&self, prompt: &HostKeyPrompt) -> HostKeyDecision;
    /// Informational only: the connection is always refused afterwards.
    async fn host_key_changed(&self, prompt: &HostKeyChangedPrompt);
    async fn password(&self, host: &str, user: &str, can_save: bool) -> Option<SecretReply>;
    async fn passphrase(&self, key_path: &Path, can_save: bool) -> Option<SecretReply>;
    /// Must return exactly one answer per field.
    async fn interactive(&self, prompt: &InteractivePrompt) -> Option<Vec<SecretString>>;
    /// Progress notice: called when the connection reaches `stage` (for
    /// example right after the host key was verified, before the first
    /// authentication request). Default: ignored.
    async fn progress(&self, _stage: ConnectStage) {}
}

/// Milestones of a connection attempt reported through
/// [`Prompter::progress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectStage {
    /// Host key verified; user authentication starts now.
    Authenticating,
}

/// Which connection a [`CredentialSource`] call is for. With jump hosts one
/// source serves every hop of a chain, so it needs to know which hop asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialContext {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// The caller's own label for this hop ([`crate::ConnectParams::tag`]),
    /// for example the saved session id. Never shown to the server.
    pub tag: Option<String>,
}

/// What a saved secret is for, when the user asks to save one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialKind {
    Password,
    Passphrase { key_path: PathBuf },
}

/// Access to saved secrets by opaque id (implemented by termpeek-store on top
/// of the OS credential store, S2).
#[async_trait]
pub trait CredentialSource: Send + Sync {
    /// Fetch a saved secret. `Ok(None)` if the id has no secret.
    async fn get(&self, credential_id: &str) -> Result<Option<SecretString>>;
    /// Whether [`CredentialSource::save`] can work (drives `canSave`).
    fn can_save(&self) -> bool {
        false
    }
    /// Save a secret the user asked to keep. Called only after the secret
    /// was accepted by the server.
    async fn save(&self, _kind: &CredentialKind, _secret: &SecretString) -> Result<()> {
        Err(Error::Unsupported("saving credentials".into()))
    }
    /// Like [`CredentialSource::get`], told which connection asks. Default:
    /// ignores the context.
    async fn get_for(
        &self,
        _ctx: &CredentialContext,
        credential_id: &str,
    ) -> Result<Option<SecretString>> {
        self.get(credential_id).await
    }
    /// Like [`CredentialSource::can_save`], for one connection.
    fn can_save_for(&self, _ctx: &CredentialContext) -> bool {
        self.can_save()
    }
    /// Like [`CredentialSource::save`], for one connection.
    async fn save_for(
        &self,
        _ctx: &CredentialContext,
        kind: &CredentialKind,
        secret: &SecretString,
    ) -> Result<()> {
        self.save(kind, secret).await
    }
}

/// A `CredentialSource` with nothing saved and no saving.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoCredentials;

#[async_trait]
impl CredentialSource for NoCredentials {
    async fn get(&self, _credential_id: &str) -> Result<Option<SecretString>> {
        Ok(None)
    }
}

/// Remove control characters (keeping `\n` and `\t`) and cap the length.
pub(crate) fn sanitize_server_text(s: &str, max_chars: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(max_chars)
        .collect()
}

// ------------------------------------------------------- keys and certs

/// True for network-share and device-namespace paths (`\\host\share`, `\\?\UNC\...`,
/// `\\.\pipe\...`). Touching one on Windows makes the OS authenticate to the remote
/// host, so it is refused before any stat or read. Checked on every OS (a session
/// file may travel between machines); mirrors `termpeek_store::is_network_or_device_path`.
fn is_network_or_device_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let b = s.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    let double_sep = b.len() >= 2 && sep(b[0]) && sep(b[1]);
    #[cfg(windows)]
    if !double_sep {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(p)) = path.components().next() {
            return !matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_));
        }
    }
    double_sep
}

fn read_bounded(path: &Path) -> Result<Zeroizing<String>> {
    let ctx = path.display().to_string();
    if is_network_or_device_path(path) {
        return Err(Error::InvalidInput(format!(
            "{ctx} is a network or device path; key files must be on a local drive"
        )));
    }
    let meta = std::fs::metadata(path).map_err(|e| Error::io(&ctx, &e))?;
    if !meta.is_file() || meta.len() > MAX_KEY_FILE_BYTES {
        return Err(Error::InvalidInput(format!("{ctx} is not a key file")));
    }
    let bytes = Zeroizing::new(std::fs::read(path).map_err(|e| Error::io(&ctx, &e))?);
    match std::str::from_utf8(&bytes) {
        Ok(s) => Ok(Zeroizing::new(s.to_owned())),
        Err(_) => Err(Error::InvalidInput(format!("{ctx} is not a key file"))),
    }
}

/// A private key file read from disk, possibly still encrypted.
pub struct KeyFile {
    path: PathBuf,
    text: Zeroizing<String>,
    openssh: Option<PrivateKey>,
}

impl KeyFile {
    pub fn read(path: &Path) -> Result<Self> {
        let text = read_bounded(path)?;
        let openssh = if text
            .trim_start()
            .starts_with("-----BEGIN OPENSSH PRIVATE KEY-----")
        {
            Some(PrivateKey::from_openssh(text.as_bytes()).map_err(|_| {
                Error::InvalidInput(format!("{} is not a valid OpenSSH key", path.display()))
            })?)
        } else {
            None
        };
        Ok(Self {
            path: path.to_path_buf(),
            text,
            openssh,
        })
    }

    /// Whether a passphrase is needed. For non-OpenSSH (PEM/PKCS#8) formats
    /// this is detected by attempting to decode without one.
    pub fn is_encrypted(&self) -> bool {
        match &self.openssh {
            Some(k) => k.is_encrypted(),
            None => russh::keys::decode_secret_key(&self.text, None).is_err(),
        }
    }

    /// Public half, available without the passphrase for OpenSSH-format keys
    /// (or from a neighbouring `.pub` file).
    pub fn public_key(&self) -> Option<PublicKey> {
        if let Some(k) = &self.openssh {
            return Some(k.public_key().clone());
        }
        let mut pub_path = self.path.clone().into_os_string();
        pub_path.push(".pub");
        let text = read_bounded(Path::new(&pub_path)).ok()?;
        PublicKey::from_openssh(text.trim()).ok()
    }

    /// Decrypt (or just decode) the key.
    pub fn decrypt(&self, passphrase: Option<&SecretString>) -> Result<PrivateKey> {
        let wrong = || Error::WrongPassphrase {
            path: self.path.display().to_string(),
        };
        match &self.openssh {
            Some(k) if k.is_encrypted() => {
                let pass = passphrase.ok_or_else(wrong)?;
                k.decrypt(pass.expose_secret().as_bytes())
                    .map_err(|_| wrong())
            }
            Some(k) => Ok(k.clone()),
            None => {
                let pass = passphrase.map(|p| p.expose_secret());
                russh::keys::decode_secret_key(&self.text, pass).map_err(|e| match e {
                    russh::keys::Error::KeyIsEncrypted => wrong(),
                    _ if passphrase.is_some() => wrong(),
                    _ => Error::InvalidInput(format!(
                        "{} is not a supported private key",
                        self.path.display()
                    )),
                })
            }
        }
    }
}

/// Validity of an OpenSSH certificate, for showing in the UI and warning
/// before connecting with an expired one (docs/design.md, "Authentication").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    pub key_id: String,
    pub principals: Vec<String>,
    /// Unix seconds; 0 means "always".
    pub valid_after: u64,
    /// Unix seconds; u64::MAX means "forever".
    pub valid_before: u64,
}

impl CertInfo {
    pub fn from_cert(c: &Certificate) -> Self {
        Self {
            key_id: c.key_id().to_string(),
            principals: c.valid_principals().to_vec(),
            valid_after: c.valid_after(),
            valid_before: c.valid_before(),
        }
    }

    pub fn is_valid_at(&self, unix_secs: u64) -> bool {
        self.valid_after <= unix_secs && unix_secs < self.valid_before
    }

    pub fn is_valid_now(&self) -> bool {
        self.is_valid_at(now_unix())
    }
}

/// `YYYY-MM-DD HH:MM UTC` for a Unix timestamp (no date crate needed).
pub(crate) fn format_utc(unix_secs: u64) -> String {
    // Clamp so the day arithmetic below cannot overflow for u64::MAX-style "forever".
    let secs = unix_secs.min(253_402_300_799) as i64; // 9999-12-31T23:59:59Z
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// Why a certificate is unusable at `now`, in the words used in the auth error.
pub(crate) fn cert_problem(info: &CertInfo, now: u64) -> Option<String> {
    if info.valid_before <= now {
        Some(format!("expired on {}", format_utc(info.valid_before)))
    } else if info.valid_after > now {
        Some(format!(
            "is not valid until {}",
            format_utc(info.valid_after)
        ))
    } else {
        None
    }
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Load an OpenSSH certificate (`*-cert.pub`).
pub fn load_certificate(path: &Path) -> Result<Certificate> {
    let text = read_bounded(path)?;
    Certificate::from_openssh(text.trim()).map_err(|_| {
        Error::InvalidInput(format!("{} is not an OpenSSH certificate", path.display()))
    })
}

/// Read just the validity window of a certificate file.
pub fn read_certificate_info(path: &Path) -> Result<CertInfo> {
    load_certificate(path).map(|c| CertInfo::from_cert(&c))
}

// ------------------------------------------------------------------ agent

/// A connected ssh-agent, type-erased over Unix socket / Windows pipe.
type Agent = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>,
>;

#[cfg(unix)]
async fn connect_agent() -> Option<Agent> {
    let sock = std::env::var_os("SSH_AUTH_SOCK")?;
    russh::keys::agent::client::AgentClient::connect_uds(sock)
        .await
        .ok()
        .map(|a| a.dynamic())
}

#[cfg(windows)]
async fn connect_agent() -> Option<Agent> {
    // Windows OpenSSH agent service; Pageant is a later addition (docs/design.md, "Authentication").
    russh::keys::agent::client::AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")
        .await
        .ok()
        .map(|a| a.dynamic())
}

#[cfg(not(any(unix, windows)))]
async fn connect_agent() -> Option<Agent> {
    None
}

// --------------------------------------------------------- the sequence

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Agent,
    KeyFile,
    Certificate,
    KeyboardInteractive,
    Password,
}

impl Step {
    fn method(self) -> MethodKind {
        match self {
            Step::Agent | Step::KeyFile | Step::Certificate => MethodKind::PublicKey,
            Step::KeyboardInteractive => MethodKind::KeyboardInteractive,
            Step::Password => MethodKind::Password,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Step::Agent => "agent",
            Step::KeyFile => "publickey",
            Step::Certificate => "certificate",
            Step::KeyboardInteractive => "keyboard-interactive",
            Step::Password => "password",
        }
    }
}

/// Order of attempts for a session's AuthConfig, following S4 (agent, key
/// file, certificate, keyboard-interactive, password). The agent is only
/// consulted for `Agent` sessions and, for `Key` sessions, only for the
/// configured key, so unrelated agent keys are not offered to every server.
pub(crate) fn plan(cfg: &AuthConfig) -> Vec<Step> {
    use Step::*;
    match cfg {
        AuthConfig::Agent => vec![Agent, KeyboardInteractive, Password],
        AuthConfig::Key {
            cert_path: None, ..
        } => {
            vec![Agent, KeyFile, KeyboardInteractive, Password]
        }
        AuthConfig::Key {
            cert_path: Some(_), ..
        } => {
            vec![Agent, KeyFile, Certificate, KeyboardInteractive, Password]
        }
        AuthConfig::Password { .. } => vec![Password, KeyboardInteractive],
        AuthConfig::Interactive => vec![KeyboardInteractive, Password],
    }
}

/// Deadline for the whole authentication phase, not counting time the user spends
/// in a password / passphrase / keyboard-interactive prompt.
pub(crate) const AUTH_TIMEOUT: Duration = Duration::from_secs(60);

/// Resolves once `limit` of *active* time has passed: ticks while `paused` is set
/// (a prompt is open) do not count.
pub(crate) async fn active_deadline(paused: &AtomicBool, limit: Duration, tick: Duration) {
    let mut active = Duration::ZERO;
    loop {
        tokio::time::sleep(tick).await;
        if !paused.load(Ordering::SeqCst) {
            active += tick;
            if active >= limit {
                return;
            }
        }
    }
}

/// Wraps a [`Prompter`] and raises `paused` while a secret prompt is waiting for
/// the user, so the auth deadline does not run during it.
pub(crate) struct PausingPrompter<'a> {
    pub inner: &'a dyn Prompter,
    pub paused: &'a AtomicBool,
}

struct PauseGuard<'a>(&'a AtomicBool);

impl<'a> PauseGuard<'a> {
    fn new(f: &'a AtomicBool) -> Self {
        f.store(true, Ordering::SeqCst);
        Self(f)
    }
}

impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[async_trait]
impl Prompter for PausingPrompter<'_> {
    async fn host_key_unknown(&self, prompt: &HostKeyPrompt) -> HostKeyDecision {
        let _g = PauseGuard::new(self.paused);
        self.inner.host_key_unknown(prompt).await
    }
    async fn host_key_changed(&self, prompt: &HostKeyChangedPrompt) {
        self.inner.host_key_changed(prompt).await
    }
    async fn password(&self, host: &str, user: &str, can_save: bool) -> Option<SecretReply> {
        let _g = PauseGuard::new(self.paused);
        self.inner.password(host, user, can_save).await
    }
    async fn passphrase(&self, key_path: &Path, can_save: bool) -> Option<SecretReply> {
        let _g = PauseGuard::new(self.paused);
        self.inner.passphrase(key_path, can_save).await
    }
    async fn interactive(&self, prompt: &InteractivePrompt) -> Option<Vec<SecretString>> {
        let _g = PauseGuard::new(self.paused);
        self.inner.interactive(prompt).await
    }
    async fn progress(&self, stage: ConnectStage) {
        self.inner.progress(stage).await
    }
}

pub(crate) struct AuthContext<'a> {
    pub host: &'a str,
    pub user: &'a str,
    pub cfg: &'a AuthConfig,
    pub legacy_algos: bool,
    pub prompter: &'a dyn Prompter,
    pub creds: &'a dyn CredentialSource,
    pub cred_ctx: CredentialContext,
}

/// What a single step concluded.
enum StepResult {
    Success,
    /// Failed or skipped; continue with remaining methods (possibly updated).
    Continue,
}

struct Runner<'a, 'h, H: russh::client::Handler> {
    ctx: AuthContext<'a>,
    handle: &'h mut Handle<H>,
    remaining: Option<MethodSet>,
    tried: Vec<&'static str>,
    rsa_hash: Option<Option<HashAlg>>,
    key: Option<Arc<PrivateKey>>,
    pending_save: Option<(CredentialKind, SecretString)>,
    cert_info: Option<CertInfo>,
    /// Set when the configured certificate was skipped: (path, "expired on ...").
    cert_problem: Option<(String, String)>,
}

/// Outcome of a successful authentication.
pub(crate) struct AuthSuccess {
    pub cert_info: Option<CertInfo>,
    /// The method that succeeded: `none`, `agent`, `publickey`,
    /// `certificate`, `keyboard-interactive` or `password`.
    pub method: &'static str,
}

pub(crate) async fn authenticate<H: russh::client::Handler>(
    handle: &mut Handle<H>,
    ctx: AuthContext<'_>,
) -> Result<AuthSuccess>
where
    H::Error: Into<Error>,
{
    let mut r = Runner {
        ctx,
        handle,
        remaining: None,
        tried: Vec::new(),
        rsa_hash: None,
        key: None,
        pending_save: None,
        cert_info: None,
        cert_problem: None,
    };
    // `none` tells us which methods the server will accept.
    match r.handle.authenticate_none(r.ctx.user).await? {
        AuthResult::Success => {
            return Ok(AuthSuccess {
                cert_info: None,
                method: "none",
            })
        }
        AuthResult::Failure {
            remaining_methods, ..
        } => r.remaining = Some(remaining_methods),
    }
    for step in plan(r.ctx.cfg) {
        if !r.server_allows(step.method()) {
            continue;
        }
        let res = match step {
            Step::Agent => r.agent().await?,
            Step::KeyFile => r.key_file().await?,
            Step::Certificate => r.certificate().await?,
            Step::KeyboardInteractive => r.keyboard_interactive().await?,
            Step::Password => r.password().await?,
        };
        if let StepResult::Success = res {
            r.save_pending().await;
            if let Some((path, detail)) = &r.cert_problem {
                log::warn!(
                    "The certificate {path} {detail}; authenticated with {} instead",
                    step.name()
                );
            }
            return Ok(AuthSuccess {
                cert_info: r.cert_info.take(),
                method: step.name(),
            });
        }
    }
    match r.cert_problem.take() {
        Some((path, detail)) => Err(Error::CertificateInvalid {
            path,
            detail,
            methods: r.tried,
        }),
        None => Err(Error::AuthFailed { methods: r.tried }),
    }
}

impl<H: russh::client::Handler> Runner<'_, '_, H> {
    fn server_allows(&self, m: MethodKind) -> bool {
        self.remaining.as_ref().is_none_or(|set| set.contains(&m))
    }

    fn note(&mut self, step: Step) {
        let n = step.name();
        if !self.tried.contains(&n) {
            self.tried.push(n);
        }
    }

    fn absorb(&mut self, res: AuthResult) -> StepResult {
        match res {
            AuthResult::Success => StepResult::Success,
            AuthResult::Failure {
                remaining_methods, ..
            } => {
                if !remaining_methods.is_empty() {
                    self.remaining = Some(remaining_methods);
                }
                StepResult::Continue
            }
        }
    }

    async fn save_pending(&mut self) {
        if let Some((kind, secret)) = self.pending_save.take() {
            if let Err(e) = self
                .ctx
                .creds
                .save_for(&self.ctx.cred_ctx, &kind, &secret)
                .await
            {
                log::warn!("could not save credential: {e}");
            }
        }
    }

    async fn rsa_hash(&mut self) -> Option<HashAlg> {
        if let Some(h) = self.rsa_hash {
            return h;
        }
        let best = match self.handle.best_supported_rsa_hash().await {
            Ok(Some(h)) => h,
            // No server-sig-algs: assume a modern server unless legacy is on.
            Ok(None) | Err(_) => {
                if self.ctx.legacy_algos {
                    None
                } else {
                    Some(HashAlg::Sha256)
                }
            }
        };
        // Never sign with SHA-1 unless legacy algorithms are allowed (S9).
        let best = match best {
            None if !self.ctx.legacy_algos => Some(HashAlg::Sha256),
            h => h,
        };
        self.rsa_hash = Some(best);
        best
    }

    fn key_cfg(&self) -> Option<(&Path, Option<&Path>, Option<&str>)> {
        match self.ctx.cfg {
            AuthConfig::Key {
                key_path,
                cert_path,
                credential_id,
            } => Some((key_path, cert_path.as_deref(), credential_id.as_deref())),
            _ => None,
        }
    }

    async fn agent(&mut self) -> Result<StepResult> {
        let only: Option<PublicKey> = match self.key_cfg() {
            Some((path, _, _)) => match KeyFile::read(path).ok().and_then(|k| k.public_key()) {
                Some(p) => Some(p),
                None => return Ok(StepResult::Continue),
            },
            None => None,
        };
        let Some(mut agent) = connect_agent().await else {
            return Ok(StepResult::Continue);
        };
        if let Some(binding) = self.handle.agent_session_binding() {
            // Older agents do not know the extension; that is not fatal.
            let _ = agent.bind_session(binding, false).await;
        }
        let Ok(ids) = agent.request_identities().await else {
            return Ok(StepResult::Continue);
        };
        let ids: Vec<AgentIdentity> = ids
            .into_iter()
            .filter(|id| match (&only, id) {
                (None, _) => true,
                (Some(p), AgentIdentity::PublicKey { key, .. }) => key.key_data() == p.key_data(),
                (Some(p), AgentIdentity::Certificate { certificate, .. }) => {
                    certificate.public_key() == p.key_data()
                }
            })
            .take(MAX_AGENT_IDENTITIES)
            .collect();
        if ids.is_empty() {
            return Ok(StepResult::Continue);
        }
        self.note(Step::Agent);
        for id in ids {
            if !self.server_allows(MethodKind::PublicKey) {
                break;
            }
            let res = match id {
                AgentIdentity::PublicKey { key, .. } => {
                    let hash = if key.algorithm().is_rsa() {
                        self.rsa_hash().await
                    } else {
                        None
                    };
                    self.handle
                        .authenticate_publickey_with(self.ctx.user, key, hash, &mut agent)
                        .await
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    if !CertInfo::from_cert(&certificate).is_valid_now() {
                        continue;
                    }
                    let hash = if certificate.algorithm().is_rsa() {
                        self.rsa_hash().await
                    } else {
                        None
                    };
                    self.handle
                        .authenticate_certificate_with(self.ctx.user, certificate, hash, &mut agent)
                        .await
                }
            };
            match res {
                Ok(r) => {
                    if let StepResult::Success = self.absorb(r) {
                        return Ok(StepResult::Success);
                    }
                }
                // Agent refused to sign (locked, confirm denied): try the next.
                Err(_) => continue,
            }
        }
        Ok(StepResult::Continue)
    }

    /// Load and, if needed, decrypt the configured key (saved passphrase
    /// first, then prompts). Cached for the certificate step.
    async fn load_key(&mut self) -> Result<Option<Arc<PrivateKey>>> {
        if let Some(k) = &self.key {
            return Ok(Some(k.clone()));
        }
        let Some((path, _, cred_id)) = self.key_cfg() else {
            return Ok(None);
        };
        let path = path.to_path_buf();
        let cred_id = cred_id.map(str::to_owned);
        let file = KeyFile::read(&path)?;
        let key = if !file.is_encrypted() {
            file.decrypt(None)?
        } else {
            let mut decrypted = None;
            if let Some(id) = cred_id.as_deref() {
                if let Ok(Some(saved)) = self.ctx.creds.get_for(&self.ctx.cred_ctx, id).await {
                    decrypted = file.decrypt(Some(&saved)).ok();
                }
            }
            let can_save = self.ctx.creds.can_save_for(&self.ctx.cred_ctx);
            let mut attempts = 0;
            while decrypted.is_none() {
                if attempts == MAX_SECRET_PROMPTS {
                    return Err(Error::WrongPassphrase {
                        path: path.display().to_string(),
                    });
                }
                attempts += 1;
                let reply = self
                    .ctx
                    .prompter
                    .passphrase(&path, can_save)
                    .await
                    .ok_or(Error::Cancelled)?;
                if let Ok(k) = file.decrypt(Some(&reply.value)) {
                    if reply.save && can_save {
                        self.pending_save = Some((
                            CredentialKind::Passphrase {
                                key_path: path.clone(),
                            },
                            reply.value,
                        ));
                    }
                    decrypted = Some(k);
                }
            }
            match decrypted {
                Some(k) => k,
                None => return Err(Error::Internal("key decryption state".into())),
            }
        };
        let key = Arc::new(key);
        self.key = Some(key.clone());
        Ok(Some(key))
    }

    async fn key_with_hash(&mut self, key: Arc<PrivateKey>) -> PrivateKeyWithHashAlg {
        let hash = if key.algorithm().is_rsa() {
            self.rsa_hash().await
        } else {
            None
        };
        PrivateKeyWithHashAlg::new(key, hash)
    }

    async fn key_file(&mut self) -> Result<StepResult> {
        let Some(key) = self.load_key().await? else {
            return Ok(StepResult::Continue);
        };
        self.note(Step::KeyFile);
        let k = self.key_with_hash(key).await;
        let res = self.handle.authenticate_publickey(self.ctx.user, k).await?;
        Ok(self.absorb(res))
    }

    async fn certificate(&mut self) -> Result<StepResult> {
        let Some(cert_path) = self
            .key_cfg()
            .and_then(|(_, c, _)| c.map(Path::to_path_buf))
        else {
            return Ok(StepResult::Continue);
        };
        let cert = load_certificate(&cert_path)?;
        let info = CertInfo::from_cert(&cert);
        if let Some(detail) = cert_problem(&info, now_unix()) {
            self.cert_problem = Some((cert_path.display().to_string(), detail));
            self.tried.push("certificate (expired or not yet valid)");
            self.cert_info = Some(info);
            return Ok(StepResult::Continue);
        }
        let Some(key) = self.load_key().await? else {
            return Ok(StepResult::Continue);
        };
        if cert.public_key() != key.public_key().key_data() {
            return Err(Error::InvalidInput(format!(
                "certificate {} does not belong to the configured key",
                cert_path.display()
            )));
        }
        self.note(Step::Certificate);
        let k = self.key_with_hash(key).await;
        let res = self
            .handle
            .authenticate_openssh_cert(self.ctx.user, k, cert)
            .await?;
        let out = self.absorb(res);
        if let StepResult::Success = out {
            self.cert_info = Some(info);
        }
        Ok(out)
    }

    async fn keyboard_interactive(&mut self) -> Result<StepResult> {
        self.note(Step::KeyboardInteractive);
        let mut resp = self
            .handle
            .authenticate_keyboard_interactive_start(self.ctx.user, None::<String>)
            .await?;
        for _ in 0..MAX_KBD_ROUNDS {
            match resp {
                KeyboardInteractiveAuthResponse::Success => return Ok(StepResult::Success),
                KeyboardInteractiveAuthResponse::Failure {
                    remaining_methods, ..
                } => {
                    if !remaining_methods.is_empty() {
                        self.remaining = Some(remaining_methods);
                    }
                    return Ok(StepResult::Continue);
                }
                KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                } => {
                    let answers: Vec<String> = if prompts.is_empty() {
                        Vec::new()
                    } else {
                        let p = InteractivePrompt {
                            name: sanitize_server_text(&name, 256),
                            instructions: sanitize_server_text(&instructions, 4096),
                            fields: prompts
                                .iter()
                                .map(|p| InteractiveField {
                                    prompt: sanitize_server_text(&p.prompt, 1024),
                                    echo: p.echo,
                                })
                                .collect(),
                        };
                        let replies = self
                            .ctx
                            .prompter
                            .interactive(&p)
                            .await
                            .ok_or(Error::Cancelled)?;
                        if replies.len() != prompts.len() {
                            return Err(Error::InvalidInput(
                                "wrong number of answers for the server's questions".into(),
                            ));
                        }
                        replies
                            .iter()
                            .map(|s| s.expose_secret().to_owned())
                            .collect()
                    };
                    resp = self
                        .handle
                        .authenticate_keyboard_interactive_respond(answers)
                        .await?;
                }
            }
        }
        Err(Error::AuthFailed {
            methods: self.tried.clone(),
        })
    }

    async fn try_password(&mut self, secret: &SecretString) -> Result<StepResult> {
        let res = self
            .handle
            .authenticate_password(self.ctx.user, secret.expose_secret().to_owned())
            .await?;
        Ok(self.absorb(res))
    }

    async fn password(&mut self) -> Result<StepResult> {
        self.note(Step::Password);
        let cred_id = match self.ctx.cfg {
            AuthConfig::Password { credential_id } => credential_id.clone(),
            _ => None,
        };
        if let Some(id) = cred_id.as_deref() {
            if let Ok(Some(saved)) = self.ctx.creds.get_for(&self.ctx.cred_ctx, id).await {
                if let StepResult::Success = self.try_password(&saved).await? {
                    return Ok(StepResult::Success);
                }
            }
        }
        let can_save = self.ctx.creds.can_save_for(&self.ctx.cred_ctx);
        for _ in 0..MAX_SECRET_PROMPTS {
            if !self.server_allows(MethodKind::Password) {
                break;
            }
            let reply = self
                .ctx
                .prompter
                .password(self.ctx.host, self.ctx.user, can_save)
                .await
                .ok_or(Error::Cancelled)?;
            if let StepResult::Success = self.try_password(&reply.value).await? {
                if reply.save && can_save {
                    self.pending_save = Some((CredentialKind::Password, reply.value));
                }
                return Ok(StepResult::Success);
            }
        }
        Ok(StepResult::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_follows_s4_order() {
        assert_eq!(
            plan(&AuthConfig::Key {
                key_path: "k".into(),
                cert_path: Some("c".into()),
                credential_id: None
            }),
            vec![
                Step::Agent,
                Step::KeyFile,
                Step::Certificate,
                Step::KeyboardInteractive,
                Step::Password
            ]
        );
        assert_eq!(plan(&AuthConfig::Agent)[0], Step::Agent);
        assert_eq!(
            plan(&AuthConfig::Password {
                credential_id: None
            })[0],
            Step::Password
        );
        assert_eq!(plan(&AuthConfig::Interactive)[0], Step::KeyboardInteractive);
    }

    #[test]
    fn secret_reply_debug_is_redacted() {
        let r = SecretReply {
            value: SecretString::from("hunter2".to_string()),
            save: true,
        };
        let s = format!("{r:?}");
        assert!(!s.contains("hunter2"), "{s}");
    }

    #[test]
    fn sanitize_strips_controls() {
        assert_eq!(
            sanitize_server_text("Pass\u{1b}[2Jword:\n\tok\u{202e}x", 100),
            "Pass[2Jword:\n\tokx"
        );
        assert_eq!(sanitize_server_text("abcdef", 3), "abc");
    }

    #[test]
    fn cert_validity_window() {
        let c = CertInfo {
            key_id: "k".into(),
            principals: vec![],
            valid_after: 100,
            valid_before: 200,
        };
        assert!(!c.is_valid_at(99));
        assert!(c.is_valid_at(100));
        assert!(c.is_valid_at(199));
        assert!(!c.is_valid_at(200));
    }

    // Key generated with: ssh-keygen -t ed25519 -N 'correct horse' -C ''
    // (test-only material).
    const ENC_KEY: &str = include_str!("../tests/fixtures/enc_ed25519");
    const PLAIN_KEY: &str = include_str!("../tests/fixtures/plain_ed25519");

    #[test]
    fn key_file_decrypt_paths() {
        let d = tempfile::tempdir().unwrap();
        let enc = d.path().join("enc");
        let plain = d.path().join("plain");
        std::fs::write(&enc, ENC_KEY).unwrap();
        std::fs::write(&plain, PLAIN_KEY).unwrap();

        let k = KeyFile::read(&plain).unwrap();
        assert!(!k.is_encrypted());
        assert!(k.decrypt(None).is_ok());

        let k = KeyFile::read(&enc).unwrap();
        assert!(k.is_encrypted());
        assert!(k.public_key().is_some());
        let wrong = SecretString::from("nope".to_string());
        let e = k.decrypt(Some(&wrong)).unwrap_err();
        assert_eq!(e.code(), crate::error::ErrorCode::AuthFailed);
        assert!(!e.to_string().contains("nope"));
        assert!(k.decrypt(None).is_err());
        let right = SecretString::from("correct horse".to_string());
        assert!(k.decrypt(Some(&right)).is_ok());
    }

    #[test]
    fn utc_formatting_and_cert_problem() {
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(1_709_210_096), "2024-02-29 12:34 UTC");
        let info = CertInfo {
            valid_after: 1_000,
            valid_before: 1_709_210_096,
            key_id: String::new(),
            principals: vec![],
        };
        assert_eq!(
            cert_problem(&info, 1_800_000_000).as_deref(),
            Some("expired on 2024-02-29 12:34 UTC")
        );
        assert_eq!(
            cert_problem(&info, 500).as_deref(),
            Some("is not valid until 1970-01-01 00:16 UTC")
        );
        assert_eq!(cert_problem(&info, 2_000), None);
        let e = Error::CertificateInvalid {
            path: "/k-cert.pub".into(),
            detail: "expired on 2024-02-29 12:34 UTC".into(),
            methods: vec!["key file"],
        };
        assert!(e
            .to_string()
            .starts_with("The certificate /k-cert.pub expired on 2024-02-29 12:34 UTC"));
        assert_eq!(e.code(), crate::error::ErrorCode::AuthFailed);
    }

    #[tokio::test]
    async fn auth_deadline_ignores_paused_time() {
        let paused = AtomicBool::new(true);
        let tick = Duration::from_millis(5);
        // Paused: never fires within 100ms even though the limit is 20ms.
        let r = tokio::time::timeout(
            Duration::from_millis(100),
            active_deadline(&paused, Duration::from_millis(20), tick),
        )
        .await;
        assert!(r.is_err());
        paused.store(false, Ordering::SeqCst);
        let r = tokio::time::timeout(
            Duration::from_millis(500),
            active_deadline(&paused, Duration::from_millis(20), tick),
        )
        .await;
        assert!(r.is_ok());
    }

    #[test]
    fn network_paths_never_read() {
        for bad in [
            r"\\attacker\s\id_rsa",
            r"\\?\UNC\attacker\s\id_rsa",
            r"\\.\pipe\x",
            "//attacker/s/id_rsa",
        ] {
            let p = Path::new(bad);
            assert!(is_network_or_device_path(p), "{bad}");
            assert!(matches!(
                read_bounded(p),
                Err(Error::InvalidInput(m)) if m.contains("network or device")
            ));
            assert!(KeyFile::read(p).is_err());
            assert!(load_certificate(p).is_err());
        }
        assert!(!is_network_or_device_path(Path::new("/home/u/.ssh/id")));
    }

    #[test]
    fn non_key_files_rejected() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x");
        std::fs::write(&f, "-----BEGIN OPENSSH PRIVATE KEY-----\ngarbage\n").unwrap();
        assert!(KeyFile::read(&f).is_err());
        std::fs::write(&f, vec![b'a'; (MAX_KEY_FILE_BYTES + 1) as usize]).unwrap();
        assert!(KeyFile::read(&f).is_err());
        assert!(KeyFile::read(d.path()).is_err());
        std::fs::write(&f, b"\xff\xfe").unwrap();
        assert!(KeyFile::read(&f).is_err());
    }
}
