//! One authenticated SSH connection.
//!
//! A [`Connection`] owns the russh session and multiplexes channels over it:
//! any number of shells, one lazily opened SFTP channel
//! ([`Connection::sftp`]), `direct-tcpip` channels for jump hosts
//! ([`crate::jump`]) and local/dynamic forwards, and `forwarded-tcpip`
//! channels for remote forwards the user requested ([`crate::forward`]).
//! Two entry points:
//!
//! - [`Connection::connect`] opens a TCP socket with a timeout.
//! - [`Connection::connect_stream`] runs the client over any
//!   `AsyncRead + AsyncWrite` stream, e.g. a `direct-tcpip` channel from
//!   [`Connection::open_direct_tcpip`] on the previous hop (ProxyJump, S6).
//!   Each hop verifies its own host key and authenticates on its own.
//!
//! Host keys are checked in the russh handler against [`KnownHosts`] (S5);
//! a changed or revoked key is refused with no override path. Algorithms
//! follow S9: modern only, unless the session opts into `legacy_algos`.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, Handle, Msg};
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{cipher, kex, mac, Channel, Preferred};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;

use crate::auth::{
    self, AuthConfig, CertInfo, CredentialSource, HostKeyChangedPrompt, HostKeyDecision,
    HostKeyPrompt, Prompter,
};
use crate::error::{Error, ErrorCode, Result};
use crate::forward::{self, RemoteRegistry};
use crate::hostkeys::{self, HostKeyStatus, KnownHosts};
use crate::sftp::{self, Sftp};
use crate::shell::{self, Shell, ShellOutput};
use crate::x11::{X11Display, X11State};

/// Upper bound for one `exec_capture` round trip (open, run, drain, close).
const EXEC_CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default TCP connect + handshake timeout.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Keepalive interval (docs/design.md, "Terminal and tabs").
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// Unanswered keepalives before the connection is declared dead.
pub const KEEPALIVE_MAX: usize = 3;

/// What to connect to and how.
#[derive(Debug, Clone)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthConfig,
    /// Allow ssh-rsa (SHA-1), CBC ciphers, hmac-sha1 and SHA-1 DH groups (S9).
    pub legacy_algos: bool,
    pub connect_timeout: Duration,
    pub keepalive_interval: Duration,
    /// Caller's label for this connection (for example a saved session id),
    /// passed to the [`CredentialSource`] in [`crate::auth::CredentialContext`].
    /// Never sent to the server.
    pub tag: Option<String>,
    /// Forward X11 to this local display (S7). `None` (the default) never
    /// requests it and refuses every X11 channel.
    pub x11: Option<Arc<X11Display>>,
}

impl ConnectParams {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        auth: AuthConfig,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            auth,
            legacy_algos: false,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            keepalive_interval: KEEPALIVE_INTERVAL,
            tag: None,
            x11: None,
        }
    }

    fn validate(&self) -> Result<()> {
        if !valid_host(&self.host) {
            return Err(Error::InvalidInput("host name is not valid".into()));
        }
        if self.port == 0 {
            return Err(Error::InvalidInput("port must be 1-65535".into()));
        }
        if self.user.is_empty() || self.user.len() > 256 || self.user.chars().any(char::is_control)
        {
            return Err(Error::InvalidInput("user name is not valid".into()));
        }
        Ok(())
    }
}

/// Host name or IP literal check shared by connect, forwards and SOCKS:
/// bounded, no leading `-`, only characters that can appear in a DNS name,
/// IPv4 or IPv6 literal (with zone id).
pub(crate) fn valid_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with('-')
        && h.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'))
}

/// Why a connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectReason {
    /// We called [`Connection::disconnect`] (or the server answered it).
    Local,
    /// The server sent a disconnect message. `message` is server-supplied,
    /// sanitised and truncated.
    Server { message: String },
    /// Network failure, keepalive timeout or protocol error.
    Error { code: ErrorCode, message: String },
}

/// Facts about the live connection for the UI.
#[derive(Debug, Clone)]
pub struct ConnectionInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub host_key_type: String,
    pub host_key_fingerprint: String,
    pub legacy_algos: bool,
    /// Present when a certificate was used (or found expired) during auth.
    pub certificate: Option<CertInfo>,
    /// The authentication method that succeeded: `none`, `agent`,
    /// `publickey`, `certificate`, `keyboard-interactive` or `password`.
    pub auth_method: String,
    /// Negotiated key exchange, e.g. `mlkem768x25519-sha256`. Empty if unknown.
    pub kex: String,
    /// Negotiated cipher (client to server), e.g. `chacha20-poly1305@openssh.com`.
    pub cipher: String,
}

impl ConnectionInfo {
    /// Whether the key exchange resists "record now, decrypt later" attacks by a
    /// future quantum computer (hybrid ML-KEM or sntrup761 with X25519).
    pub fn post_quantum(&self) -> bool {
        is_post_quantum_kex(&self.kex)
    }
}

/// Hybrid post-quantum key exchanges (ML-KEM or Streamlined NTRU Prime).
pub fn is_post_quantum_kex(name: &str) -> bool {
    name.starts_with("mlkem") || name.starts_with("sntrup761")
}

// ------------------------------------------------------ algorithm policy

fn modern_kex() -> Vec<kex::Name> {
    vec![
        // Post-quantum hybrids first: ML-KEM (OpenSSH 9.9+, default from 10.0), then
        // sntrup761 (OpenSSH 8.5+, default 9.0 to 9.9).
        kex::MLKEM768X25519_SHA256,
        kex::SNTRUP761X25519_SHA512,
        kex::SNTRUP761X25519_SHA512_OPENSSH,
        kex::CURVE25519,
        kex::CURVE25519_PRE_RFC_8731,
        kex::ECDH_SHA2_NISTP256,
        kex::ECDH_SHA2_NISTP384,
        kex::ECDH_SHA2_NISTP521,
        kex::DH_GEX_SHA256,
        kex::DH_G18_SHA512,
        kex::DH_G17_SHA512,
        kex::DH_G16_SHA512,
        kex::DH_G15_SHA512,
        kex::DH_G14_SHA256,
    ]
}

const LEGACY_KEX: &[kex::Name] = &[kex::DH_G14_SHA1, kex::DH_GEX_SHA1, kex::DH_G1_SHA1];

const KEX_EXTENSIONS: &[kex::Name] = &[
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
];

fn modern_host_keys() -> Vec<Algorithm> {
    vec![
        Algorithm::Ed25519,
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP384,
        },
        Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP521,
        },
        Algorithm::Rsa {
            hash: Some(HashAlg::Sha512),
        },
        Algorithm::Rsa {
            hash: Some(HashAlg::Sha256),
        },
    ]
}

const MODERN_CIPHERS: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];
const LEGACY_CIPHERS: &[cipher::Name] = &[
    cipher::AES_256_CBC,
    cipher::AES_192_CBC,
    cipher::AES_128_CBC,
];

const MODERN_MACS: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
];
const LEGACY_MACS: &[mac::Name] = &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1];

/// Negotiation preferences for S9. `known` are the host key algorithms
/// already recorded for this host; they are moved to the front so a server
/// with several host keys presents the one we can verify.
pub fn algorithm_policy(legacy: bool, known: &[Algorithm]) -> Preferred {
    let mut kexes = modern_kex();
    let mut keys = modern_host_keys();
    let mut ciphers = MODERN_CIPHERS.to_vec();
    let mut macs = MODERN_MACS.to_vec();
    if legacy {
        kexes.extend_from_slice(LEGACY_KEX);
        keys.push(Algorithm::Rsa { hash: None });
        ciphers.extend_from_slice(LEGACY_CIPHERS);
        macs.extend_from_slice(LEGACY_MACS);
    }
    kexes.extend_from_slice(KEX_EXTENSIONS);
    let is_known = |a: &Algorithm| {
        known.iter().any(|k| {
            if k.clone().is_rsa() {
                a.clone().is_rsa()
            } else {
                k == a
            }
        })
    };
    let (mut first, rest): (Vec<_>, Vec<_>) = keys.into_iter().partition(is_known);
    first.extend(rest);
    Preferred {
        kex: Cow::Owned(kexes),
        key: Cow::Owned(first),
        host_key_certificates: Cow::Borrowed(&[]),
        cipher: Cow::Owned(ciphers),
        mac: Cow::Owned(macs),
        compression: Cow::Borrowed(&[russh::compression::NONE]),
    }
}

// --------------------------------------------------------------- handler

/// How the host key check ended, read back after a failed handshake.
#[derive(Debug)]
enum HostKeyOutcome {
    Accepted(PublicKey),
    Changed(HostKeyChangedPrompt),
    Revoked,
    UserRejected,
    Certificate,
    Failed(Error),
}

struct ClientHandler {
    host: String,
    port: u16,
    known_hosts: KnownHosts,
    prompter: Arc<dyn Prompter>,
    outcome: Arc<Mutex<Option<HostKeyOutcome>>>,
    prompting: Arc<AtomicBool>,
    disconnect_tx: watch::Sender<Option<DisconnectReason>>,
    remote_fwd: Arc<RemoteRegistry>,
    x11: Arc<X11State>,
    /// Negotiated (kex, cipher), filled in by `kex_done`.
    negotiated: Arc<Mutex<(String, String)>>,
}

impl ClientHandler {
    fn set_outcome(&self, o: HostKeyOutcome) {
        if let Ok(mut g) = self.outcome.lock() {
            *g = Some(o);
        }
    }

    fn accepted_key(&self) -> Option<PublicKey> {
        match self.outcome.lock().ok()?.as_ref()? {
            HostKeyOutcome::Accepted(k) => Some(k.clone()),
            _ => None,
        }
    }

    async fn verify(&mut self, key: &PublicKey) -> bool {
        // Re-key: the server must keep presenting the key we accepted.
        if let Some(prev) = self.accepted_key() {
            return prev.key_data() == key.key_data();
        }
        let status = match self.known_hosts.check(&self.host, self.port, key) {
            Ok(s) => s,
            Err(e) => {
                self.set_outcome(HostKeyOutcome::Failed(e));
                return false;
            }
        };
        let key_type = hostkeys::key_type(key);
        let fingerprint = hostkeys::fingerprint(key);
        match status {
            HostKeyStatus::Known => {
                self.set_outcome(HostKeyOutcome::Accepted(key.clone()));
                true
            }
            HostKeyStatus::Revoked => {
                self.set_outcome(HostKeyOutcome::Revoked);
                false
            }
            HostKeyStatus::Changed {
                known_key_type,
                known_fingerprint,
            } => {
                let p = HostKeyChangedPrompt {
                    host: self.host.clone(),
                    port: self.port,
                    key_type,
                    fingerprint,
                    known_key_type,
                    known_fingerprint,
                };
                self.prompting.store(true, Ordering::SeqCst);
                self.prompter.host_key_changed(&p).await;
                self.set_outcome(HostKeyOutcome::Changed(p));
                false
            }
            HostKeyStatus::Unknown => {
                let p = HostKeyPrompt {
                    host: self.host.clone(),
                    port: self.port,
                    key_type,
                    fingerprint,
                };
                self.prompting.store(true, Ordering::SeqCst);
                match self.prompter.host_key_unknown(&p).await {
                    HostKeyDecision::Accept { remember } => {
                        if remember {
                            if let Err(e) = self.known_hosts.add(&self.host, self.port, key) {
                                log::warn!("could not record host key: {e}");
                            }
                        }
                        self.set_outcome(HostKeyOutcome::Accepted(key.clone()));
                        true
                    }
                    HostKeyDecision::Reject => {
                        self.set_outcome(HostKeyOutcome::UserRejected);
                        false
                    }
                }
            }
        }
    }
}

impl client::Handler for ClientHandler {
    type Error = Error;

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<()> {
        if let Ok(mut g) = self.negotiated.lock() {
            *g = (
                names.kex.as_ref().to_string(),
                names.client_cipher.as_ref().to_string(),
            );
        }
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool> {
        match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => Ok(self.verify(key).await),
            // We never advertise host-certificate algorithms, so this is unexpected.
            PublicKeyOrCertificate::Certificate(_) => {
                self.set_outcome(HostKeyOutcome::Certificate);
                Ok(false)
            }
        }
    }

    async fn disconnected(&mut self, reason: client::DisconnectReason<Self::Error>) -> Result<()> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                let r = if matches!(info.reason_code, russh::Disconnect::ByApplication)
                    && info.message.is_empty()
                {
                    DisconnectReason::Local
                } else {
                    DisconnectReason::Server {
                        message: auth::sanitize_server_text(&info.message, 512),
                    }
                };
                self.disconnect_tx.send_replace(Some(r));
                Ok(())
            }
            client::DisconnectReason::Error(e) => {
                self.disconnect_tx
                    .send_replace(Some(DisconnectReason::Error {
                        code: e.code(),
                        message: e.to_string(),
                    }));
                Err(e)
            }
        }
    }

    // Server-initiated channel opens. russh 0.66's defaults ACCEPT these, so
    // every one is overridden to reject (S7, S8, S10). `forwarded-tcpip` is
    // accepted only for a remote forward the user started on this connection
    // (exact address and port), and is then connected only to that forward's
    // configured local target. `x11` is accepted only while a shell on this
    // connection has X11 forwarding requested, and must then present the fake
    // cookie (see `x11.rs`). Agent stays rejected (not implemented).

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        match self.remote_fwd.lookup(connected_address, connected_port) {
            Some(target) => {
                reply.accept().await;
                tokio::spawn(forward::serve_remote(channel, target));
                Ok(())
            }
            None => reject(reply).await,
        }
    }

    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        reject(reply).await
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        _channel: Channel<Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        reject(reply).await
    }

    async fn server_channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        reject(reply).await
    }

    async fn server_channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        reject(reply).await
    }

    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _channel: Channel<Msg>,
        _socket_path: &str,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        reject(reply).await
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        match self.x11.admit() {
            Some(a) => {
                reply.accept().await;
                tokio::spawn(a.serve(channel));
                Ok(())
            }
            None => reject(reply).await,
        }
    }
}

async fn reject(reply: client::ChannelOpenHandle) -> Result<()> {
    log::debug!("rejected a server-initiated channel open");
    reply
        .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
        .await;
    Ok(())
}

// ------------------------------------------------------------ connection

/// A live, authenticated SSH connection. Cheap to share behind an `Arc`;
/// all methods take `&self`.
pub struct Connection {
    handle: Handle<ClientHandler>,
    closed_rx: watch::Receiver<Option<DisconnectReason>>,
    info: ConnectionInfo,
    local_close: AtomicBool,
    sftp: tokio::sync::Mutex<Option<Arc<Sftp>>>,
    remote_fwd: Arc<RemoteRegistry>,
    x11: Arc<X11State>,
    /// Jump hosts this connection runs through (first hop first) and
    /// whether this connection owns (and so closes) each.
    parents: Mutex<Vec<(Arc<Connection>, bool)>>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Open a TCP connection to `params.host:params.port` and run the SSH
    /// handshake and authentication over it.
    pub async fn connect(
        params: ConnectParams,
        known_hosts: KnownHosts,
        prompter: Arc<dyn Prompter>,
        creds: Arc<dyn CredentialSource>,
    ) -> Result<Connection> {
        params.validate()?;
        let target = (params.host.as_str(), params.port);
        let stream = tokio::time::timeout(
            params.connect_timeout,
            tokio::net::TcpStream::connect(target),
        )
        .await
        .map_err(|_| Error::Timeout(format!("connecting to {}:{}", params.host, params.port)))?
        .map_err(|e| Error::io(&format!("{}:{}", params.host, params.port), &e))?;
        let _ = stream.set_nodelay(true);
        Self::connect_stream(stream, params, known_hosts, prompter, creds).await
    }

    /// Run the SSH client over an already-established stream (jump hosts,
    /// proxies, tests). `params.host`/`port` are still used for host-key
    /// lookup, so they must name the final target, not the transport.
    pub async fn connect_stream<S>(
        stream: S,
        params: ConnectParams,
        known_hosts: KnownHosts,
        prompter: Arc<dyn Prompter>,
        creds: Arc<dyn CredentialSource>,
    ) -> Result<Connection>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        params.validate()?;
        let known_algos = known_hosts
            .known_algorithms(&params.host, params.port)
            .unwrap_or_default();
        let config = client::Config {
            preferred: algorithm_policy(params.legacy_algos, &known_algos),
            keepalive_interval: Some(params.keepalive_interval),
            keepalive_max: KEEPALIVE_MAX,
            inactivity_timeout: None,
            nodelay: true,
            ..Default::default()
        };
        let outcome = Arc::new(Mutex::new(None));
        let prompting = Arc::new(AtomicBool::new(false));
        let (disconnect_tx, closed_rx) = watch::channel(None);
        let remote_fwd = Arc::new(RemoteRegistry::default());
        let x11 = Arc::new(X11State::new(params.x11.clone()));
        let negotiated = Arc::new(Mutex::new((String::new(), String::new())));
        let handler = ClientHandler {
            negotiated: negotiated.clone(),
            remote_fwd: remote_fwd.clone(),
            x11: x11.clone(),
            host: params.host.clone(),
            port: params.port,
            known_hosts,
            prompter: prompter.clone(),
            outcome: outcome.clone(),
            prompting: prompting.clone(),
            disconnect_tx,
        };

        // The handshake deadline is suspended once a host-key prompt is up:
        // the user may take as long as the server allows.
        let deadline = {
            let prompting = prompting.clone();
            let t = params.connect_timeout;
            async move {
                tokio::time::sleep(t).await;
                if prompting.load(Ordering::SeqCst) {
                    std::future::pending::<()>().await;
                }
            }
        };
        let handshake = client::connect_stream(Arc::new(config), stream, handler);
        let res = tokio::select! {
            r = handshake => r,
            _ = deadline => {
                return Err(Error::Timeout(format!("SSH handshake with {}:{}", params.host, params.port)));
            }
        };

        let taken = outcome.lock().ok().and_then(|mut g| g.take());
        let mut handle = match (res, taken) {
            (Ok(h), Some(HostKeyOutcome::Accepted(k))) => {
                // Keep the accepted key for re-key checks.
                if let Ok(mut g) = outcome.lock() {
                    *g = Some(HostKeyOutcome::Accepted(k));
                }
                h
            }
            (Ok(_), _) => return Err(Error::HostKeyRejected("host key was not verified".into())),
            (Err(e), o) => return Err(host_key_error(&params, o).unwrap_or(e)),
        };

        let host_key = match outcome.lock().ok().and_then(|g| match g.as_ref() {
            Some(HostKeyOutcome::Accepted(k)) => Some(k.clone()),
            _ => None,
        }) {
            Some(k) => k,
            None => return Err(Error::Internal("host key state lost".into())),
        };

        prompter.progress(auth::ConnectStage::Authenticating).await;
        // The auth phase gets its own deadline, paused while a secret prompt is open.
        let auth_paused = AtomicBool::new(false);
        let pausing = auth::PausingPrompter {
            inner: prompter.as_ref(),
            paused: &auth_paused,
        };
        let ctx = auth::AuthContext {
            host: &params.host,
            user: &params.user,
            cfg: &params.auth,
            legacy_algos: params.legacy_algos,
            prompter: &pausing,
            creds: creds.as_ref(),
            cred_ctx: auth::CredentialContext {
                host: params.host.clone(),
                port: params.port,
                user: params.user.clone(),
                tag: params.tag.clone(),
            },
        };
        let authed = tokio::select! {
            r = auth::authenticate(&mut handle, ctx) => r,
            _ = auth::active_deadline(
                &auth_paused,
                auth::AUTH_TIMEOUT,
                Duration::from_millis(250),
            ) => Err(Error::Timeout(format!(
                "authentication with {}:{}",
                params.host, params.port
            ))),
        };
        let success = match authed {
            Ok(s) => s,
            Err(e) => {
                let _ = handle
                    .disconnect(russh::Disconnect::ByApplication, "", "en")
                    .await;
                return Err(e);
            }
        };

        Ok(Connection {
            handle,
            closed_rx,
            info: ConnectionInfo {
                host: params.host,
                port: params.port,
                user: params.user,
                host_key_type: hostkeys::key_type(&host_key),
                host_key_fingerprint: hostkeys::fingerprint(&host_key),
                legacy_algos: params.legacy_algos,
                certificate: success.cert_info,
                auth_method: success.method.to_string(),
                kex: negotiated.lock().map(|g| g.0.clone()).unwrap_or_default(),
                cipher: negotiated.lock().map(|g| g.1.clone()).unwrap_or_default(),
            },
            local_close: AtomicBool::new(false),
            sftp: tokio::sync::Mutex::new(None),
            remote_fwd,
            x11,
            parents: Mutex::new(Vec::new()),
        })
    }

    pub fn info(&self) -> &ConnectionInfo {
        &self.info
    }

    /// True once the transport has gone away.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed() || self.closed_rx.borrow().is_some()
    }

    /// Wait until the connection ends and say why. Returns immediately if it
    /// already has. Use this for drop detection (docs/design.md, "Terminal and tabs": show
    /// disconnected state, no silent auto-reconnect).
    pub async fn closed(&self) -> DisconnectReason {
        let mut rx = self.closed_rx.clone();
        let r = rx.wait_for(|v| v.is_some()).await;
        let reason = match r {
            Ok(v) => v.clone(),
            Err(_) => None,
        };
        match reason {
            Some(DisconnectReason::Error { .. }) | None
                if self.local_close.load(Ordering::SeqCst) =>
            {
                DisconnectReason::Local
            }
            Some(r) => r,
            None => DisconnectReason::Error {
                code: ErrorCode::Network,
                message: "connection closed".into(),
            },
        }
    }

    /// Send SSH_MSG_DISCONNECT and close. Jump hosts this connection opened
    /// for itself ([`crate::jump`]) are closed afterwards, last hop first;
    /// reused jump connections stay open.
    pub async fn disconnect(&self) -> Result<()> {
        self.local_close.store(true, Ordering::SeqCst);
        if let Some(s) = self.sftp.lock().await.take() {
            s.close();
        }
        let r = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await
            .map_err(Error::from);
        let parents: Vec<Arc<Connection>> = self
            .parents
            .lock()
            .map(|mut p| {
                p.drain(..)
                    .filter(|(_, owned)| *owned)
                    .map(|(c, _)| c)
                    .collect()
            })
            .unwrap_or_default();
        for p in parents.into_iter().rev() {
            let _ = Box::pin(p.disconnect()).await;
        }
        r
    }

    /// The SFTP session of this connection, opened on first use and
    /// reopened if the previous channel died (docs/design.md, "Files and folder tracking").
    pub async fn sftp(&self) -> Result<Arc<Sftp>> {
        let mut g = self.sftp.lock().await;
        if let Some(s) = g.as_ref() {
            if !s.is_closed() {
                return Ok(s.clone());
            }
        }
        if self.is_closed() {
            return Err(Error::Network("connection closed".into()));
        }
        let ch = self.handle.channel_open_session().await?;
        let s = Arc::new(sftp::open_on_channel(ch).await?);
        *g = Some(s.clone());
        Ok(s)
    }

    /// `host:port` of this connection, as used to label jump hops.
    pub fn label(&self) -> String {
        format!("{}:{}", self.info.host, self.info.port)
    }

    /// Jump hosts this connection runs through, first hop first.
    pub fn route(&self) -> Vec<Arc<Connection>> {
        self.parents
            .lock()
            .map(|p| p.iter().map(|(c, _)| c.clone()).collect())
            .unwrap_or_default()
    }

    pub(crate) fn set_parents(&self, parents: Vec<(Arc<Connection>, bool)>) {
        if let Ok(mut p) = self.parents.lock() {
            *p = parents;
        }
    }

    pub(crate) fn remote_forwards(&self) -> &RemoteRegistry {
        &self.remote_fwd
    }

    pub(crate) async fn request_tcpip_forward(
        &self,
        addr: &str,
        port: u32,
    ) -> std::result::Result<u32, russh::Error> {
        self.handle.tcpip_forward(addr, port).await
    }

    pub(crate) async fn cancel_tcpip_forward(
        &self,
        addr: &str,
        port: u32,
    ) -> std::result::Result<(), russh::Error> {
        self.handle.cancel_tcpip_forward(addr, port).await
    }

    pub(crate) async fn open_direct_tcpip_channel(
        &self,
        host: &str,
        port: u16,
        originator: &str,
        originator_port: u32,
    ) -> std::result::Result<Channel<Msg>, russh::Error> {
        self.handle
            .channel_open_direct_tcpip(host, u32::from(port), originator, originator_port)
            .await
    }

    /// True while the server forwards X11 for an open shell.
    pub fn x11_active(&self) -> bool {
        self.x11.is_active()
    }

    /// Open an interactive PTY shell (`TERM=xterm-256color`). With
    /// [`ConnectParams::x11`] set it also requests X11 forwarding; the shell
    /// opens whether or not that works, see [`Shell::x11_status`].
    pub async fn open_shell(&self, cols: u16, rows: u16) -> Result<(Shell, ShellOutput)> {
        let ch = self.handle.channel_open_session().await?;
        shell::start(ch, cols, rows, &self.x11).await
    }

    /// Run a command without a PTY and capture up to `max_bytes` of stdout.
    /// Returns the output and the exit status if the server sent one. The
    /// command string must come from this application, never from imported
    /// or server-supplied data.
    pub async fn exec_capture(
        &self,
        command: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, Option<u32>)> {
        tokio::time::timeout(
            EXEC_CAPTURE_TIMEOUT,
            self.exec_capture_inner(command, max_bytes),
        )
        .await
        .map_err(|_| Error::Timeout("running a command on the server".into()))?
    }

    async fn exec_capture_inner(
        &self,
        command: &str,
        max_bytes: usize,
    ) -> Result<(Vec<u8>, Option<u32>)> {
        let mut ch = self.handle.channel_open_session().await?;
        ch.exec(true, command).await?;
        let mut out = Vec::new();
        let mut status = None;
        while let Some(msg) = ch.wait().await {
            match msg {
                russh::ChannelMsg::Data { data } => {
                    let room = max_bytes.saturating_sub(out.len());
                    out.extend_from_slice(data.get(..room.min(data.len())).unwrap_or_default());
                }
                russh::ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                russh::ChannelMsg::Failure => {
                    return Err(Error::PermissionDenied(
                        "server refused to run the command".into(),
                    ));
                }
                russh::ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok((out, status))
    }

    /// Ask the login shell's `$SHELL` to pick an integration snippet.
    pub async fn detect_login_shell(&self) -> Result<Option<crate::cwd::ShellKind>> {
        let (out, _) = self.exec_capture("echo $SHELL", 256).await?;
        Ok(crate::cwd::ShellKind::from_shell_path(
            &String::from_utf8_lossy(&out),
        ))
    }

    /// Open a `direct-tcpip` channel to `host:port` as seen from the server,
    /// returned as a byte stream. Building block for jump hosts (feed it to
    /// [`Connection::connect_stream`]) and local/dynamic forwards.
    pub async fn open_direct_tcpip(&self, host: &str, port: u16) -> Result<TcpipStream> {
        let ch = self
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await?;
        Ok(ch.into_stream())
    }
}

/// A `direct-tcpip` channel as `AsyncRead + AsyncWrite`.
pub type TcpipStream = russh::ChannelStream<Msg>;

fn host_key_error(params: &ConnectParams, o: Option<HostKeyOutcome>) -> Option<Error> {
    Some(match o? {
        HostKeyOutcome::Changed(p) => Error::HostKeyChanged {
            host: hostkeys::lookup_name(&params.host, params.port),
            key_type: p.key_type,
            fingerprint: p.fingerprint,
            known_fingerprint: p.known_fingerprint,
        },
        HostKeyOutcome::Revoked => {
            Error::HostKeyRejected("the server's key is marked @revoked".into())
        }
        HostKeyOutcome::UserRejected => Error::HostKeyRejected("rejected by user".into()),
        HostKeyOutcome::Certificate => Error::HostKeyRejected(
            "server presented a host certificate, which is not supported".into(),
        ),
        HostKeyOutcome::Failed(e) => e,
        HostKeyOutcome::Accepted(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modern_policy_excludes_legacy() {
        let p = algorithm_policy(false, &[]);
        assert!(!p.kex.iter().any(|k| LEGACY_KEX.contains(k)));
        assert!(!p.key.contains(&Algorithm::Rsa { hash: None }));
        assert!(!p.cipher.iter().any(|c| LEGACY_CIPHERS.contains(c)));
        assert!(!p.mac.iter().any(|m| LEGACY_MACS.contains(m)));
        assert_eq!(p.compression.as_ref(), &[russh::compression::NONE]);
        assert!(p.host_key_certificates.is_empty());
    }

    #[test]
    fn legacy_policy_appends_legacy_last() {
        let p = algorithm_policy(true, &[]);
        assert!(p.kex.contains(&kex::DH_G14_SHA1));
        assert_eq!(p.kex.first(), Some(&kex::MLKEM768X25519_SHA256));
        assert_eq!(p.kex.get(1), Some(&kex::SNTRUP761X25519_SHA512));
        assert!(is_post_quantum_kex("mlkem768x25519-sha256"));
        assert!(is_post_quantum_kex("sntrup761x25519-sha512@openssh.com"));
        assert!(!is_post_quantum_kex("curve25519-sha256"));
        assert!(p.key.contains(&Algorithm::Rsa { hash: None }));
        assert_eq!(p.cipher.first(), Some(&cipher::CHACHA20_POLY1305));
        assert!(p.cipher.contains(&cipher::AES_128_CBC));
        assert!(p.mac.contains(&mac::HMAC_SHA1));
    }

    #[test]
    fn known_algorithms_go_first() {
        let p = algorithm_policy(false, &[Algorithm::Rsa { hash: None }]);
        assert!(p.key[0].clone().is_rsa() && p.key[1].clone().is_rsa());
        assert!(!p.key.contains(&Algorithm::Rsa { hash: None }));
        let p = algorithm_policy(
            false,
            &[Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256,
            }],
        );
        assert_eq!(
            p.key[0],
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256
            }
        );
        assert_eq!(p.key[1], Algorithm::Ed25519);
    }

    #[test]
    fn params_validation() {
        let ok = ConnectParams::new("example.com", 22, "u", AuthConfig::Agent);
        assert!(ok.validate().is_ok());
        for h in ["", "-oProxyCommand=x", "a b", "a\nb", "a;b"] {
            let p = ConnectParams::new(h, 22, "u", AuthConfig::Agent);
            assert!(p.validate().is_err(), "{h:?}");
        }
        assert!(ConnectParams::new("h", 0, "u", AuthConfig::Agent)
            .validate()
            .is_err());
        assert!(ConnectParams::new("h", 22, "", AuthConfig::Agent)
            .validate()
            .is_err());
        assert!(ConnectParams::new("h", 22, "a\u{0}", AuthConfig::Agent)
            .validate()
            .is_err());
    }
}
