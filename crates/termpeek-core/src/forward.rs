//! Port forwarding (docs/design.md, "Port forwarding", S8): local (`-L`), remote (`-R`) and dynamic
//! (`-D`, SOCKS5) forwards over one [`Connection`].
//!
//! - Listeners bind to `127.0.0.1` unless the [`ForwardSpec`] names another
//!   address *and* sets `allow_non_loopback` (the UI shows a warning first).
//!   The same rule applies to the address a remote forward asks the server
//!   to listen on.
//! - Remote forwards: the server's `forwarded-tcpip` channel opens are
//!   accepted only if they match the exact address and port of a forward we
//!   requested and still run; each is connected to that forward's single
//!   configured local target and nothing else. Every other server-initiated
//!   channel (unrequested forwards, agent, X11, sessions, direct-tcpip,
//!   streamlocal) is rejected in the connection's handler.
//! - Dynamic forwards speak SOCKS5 with no authentication and CONNECT only;
//!   the handshake is parsed strictly (version, reserved bytes, address
//!   types, non-empty valid host names, non-zero port) and must complete
//!   within [`SOCKS_HANDSHAKE_TIMEOUT`].
//! - Flow control: a forwarded connection never blocks the SSH connection.
//!   Data from the server is drained at once into a buffer of at most
//!   [`FORWARD_BUFFER_CAP`]; if the local peer stops reading beyond that,
//!   that one forwarded connection is closed (bytes cannot be dropped the
//!   way terminal output can; see `shell.rs` for the overall rationale).
//! - Each forward reports [`ForwardStatus`] (state, error, bytes in/out,
//!   live connections) to an optional sink and via [`Forwards::status`].
//!   When the SSH connection drops, every forward stops and reports it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::connection::{valid_host, Connection};
use crate::error::{Error, Result};

/// A SOCKS client must finish its handshake within this time.
pub const SOCKS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Data from the server buffered for one slow local peer before that
/// forwarded connection is closed.
pub const FORWARD_BUFFER_CAP: usize = 4 * 1024 * 1024;
/// Simultaneous connections per forward; more are refused.
pub const MAX_CONNECTIONS_PER_FORWARD: u32 = 256;
/// Timeout for connecting to a remote forward's local target.
pub const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often byte counters are pushed to the sink while traffic flows.
pub const STATUS_INTERVAL: Duration = Duration::from_secs(1);
const IO_CHUNK: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
}

/// One configured tunnel. Mirrors `Forward` in docs/ipc.md, plus the
/// explicit non-loopback acknowledgement S8 requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardSpec {
    pub id: String,
    pub kind: ForwardKind,
    /// Local listen address (local, dynamic) or the address the server
    /// listens on (remote). Empty means `127.0.0.1`.
    pub bind_host: String,
    /// 0 lets the OS (or server) pick; the result is in
    /// [`ForwardStatus::bound_port`].
    pub bind_port: u16,
    /// Local/remote: where connections go (as seen from the server for
    /// local forwards, from this computer for remote forwards).
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    /// The user explicitly chose a non-loopback bind address (S8).
    pub allow_non_loopback: bool,
}

impl ForwardSpec {
    pub fn local(
        id: impl Into<String>,
        bind_port: u16,
        target_host: &str,
        target_port: u16,
    ) -> Self {
        Self {
            id: id.into(),
            kind: ForwardKind::Local,
            bind_host: String::new(),
            bind_port,
            target_host: Some(target_host.into()),
            target_port: Some(target_port),
            allow_non_loopback: false,
        }
    }

    pub fn remote(
        id: impl Into<String>,
        bind_port: u16,
        target_host: &str,
        target_port: u16,
    ) -> Self {
        Self {
            kind: ForwardKind::Remote,
            ..Self::local(id, bind_port, target_host, target_port)
        }
    }

    pub fn dynamic(id: impl Into<String>, bind_port: u16) -> Self {
        Self {
            id: id.into(),
            kind: ForwardKind::Dynamic,
            bind_host: String::new(),
            bind_port,
            target_host: None,
            target_port: None,
            allow_non_loopback: false,
        }
    }

    fn bind_host(&self) -> &str {
        if self.bind_host.is_empty() {
            "127.0.0.1"
        } else {
            &self.bind_host
        }
    }

    fn target(&self) -> Result<(String, u16)> {
        match (&self.target_host, self.target_port) {
            (Some(h), Some(p)) if p != 0 && valid_host(h) => Ok((h.clone(), p)),
            _ => Err(Error::InvalidInput(
                "this tunnel needs a valid target host and port".into(),
            )),
        }
    }

    /// Check the spec against S8 and basic sanity.
    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty() || self.id.len() > 128 {
            return Err(Error::InvalidInput("tunnel id is not valid".into()));
        }
        let host = self.bind_host();
        if !valid_host(host) {
            return Err(Error::InvalidInput("bind address is not valid".into()));
        }
        if !is_loopback_name(host) && !self.allow_non_loopback {
            return Err(Error::InvalidInput(format!(
                "binding to {host} would let other computers use this tunnel; \
                 choose it explicitly for this tunnel to allow that"
            )));
        }
        match self.kind {
            ForwardKind::Local | ForwardKind::Remote => {
                self.target()?;
            }
            ForwardKind::Dynamic => {}
        }
        Ok(())
    }
}

fn is_loopback_name(h: &str) -> bool {
    h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ForwardState {
    Stopped,
    Starting,
    Active,
    Error,
}

impl ForwardState {
    pub fn as_str(self) -> &'static str {
        match self {
            ForwardState::Stopped => "stopped",
            ForwardState::Starting => "starting",
            ForwardState::Active => "active",
            ForwardState::Error => "error",
        }
    }
}

/// Mirrors `ForwardStatus` in docs/ipc.md (`bound_port` is an addition).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardStatus {
    pub forward_id: String,
    pub state: ForwardState,
    pub error: Option<String>,
    /// Bytes from the SSH side to the local side.
    pub bytes_in: u64,
    /// Bytes from the local side to the SSH side.
    pub bytes_out: u64,
    pub connections: u32,
    pub bound_port: Option<u16>,
}

/// Receives forward status changes. Must not block.
pub type ForwardSink = Arc<dyn Fn(&ForwardStatus) + Send + Sync>;

pub(crate) struct Shared {
    id: String,
    state: Mutex<(ForwardState, Option<String>, Option<u16>)>,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
    conns: AtomicU32,
    sink: Option<ForwardSink>,
}

impl Shared {
    pub(crate) fn new(id: &str, sink: Option<ForwardSink>) -> Self {
        Self {
            id: id.to_string(),
            state: Mutex::new((ForwardState::Starting, None, None)),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
            conns: AtomicU32::new(0),
            sink,
        }
    }

    fn status(&self) -> ForwardStatus {
        let (state, error, bound) = self.state.lock().map(|g| g.clone()).unwrap_or((
            ForwardState::Error,
            Some("internal".into()),
            None,
        ));
        ForwardStatus {
            forward_id: self.id.clone(),
            state,
            error,
            bytes_in: self.bytes_in.load(Ordering::Relaxed),
            bytes_out: self.bytes_out.load(Ordering::Relaxed),
            connections: self.conns.load(Ordering::Relaxed),
            bound_port: bound,
        }
    }

    fn emit(&self) {
        if let Some(s) = &self.sink {
            s(&self.status());
        }
    }

    fn set(&self, state: ForwardState, error: Option<String>) {
        if let Ok(mut g) = self.state.lock() {
            // A stop or error is final; later events cannot revive it.
            if matches!(g.0, ForwardState::Stopped | ForwardState::Error)
                && state != ForwardState::Starting
            {
                return;
            }
            g.0 = state;
            g.1 = error;
        }
        self.emit();
    }

    fn set_bound(&self, port: u16) {
        if let Ok(mut g) = self.state.lock() {
            g.2 = Some(port);
        }
    }

    /// Reserve a connection slot.
    pub(crate) fn try_open(&self) -> bool {
        let prev = self.conns.fetch_add(1, Ordering::SeqCst);
        if prev >= MAX_CONNECTIONS_PER_FORWARD {
            self.conns.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        self.emit();
        true
    }

    pub(crate) fn closed_one(&self) {
        self.conns.fetch_sub(1, Ordering::SeqCst);
        self.emit();
    }
}

// ------------------------------------------------- remote forward registry

#[derive(Clone)]
pub(crate) struct RemoteTarget {
    host: String,
    port: u16,
    shared: Arc<Shared>,
    cancel: CancellationToken,
}

/// The remote forwards currently requested on a connection. Consulted by
/// the connection's handler for every server-opened `forwarded-tcpip`.
#[derive(Default)]
pub(crate) struct RemoteRegistry {
    map: Mutex<HashMap<(String, u32), RemoteTarget>>,
}

impl RemoteRegistry {
    fn insert(&self, addr: &str, port: u32, t: RemoteTarget) {
        if let Ok(mut m) = self.map.lock() {
            m.insert((addr.to_string(), port), t);
        }
    }

    fn remove(&self, addr: &str, port: u32) {
        if let Ok(mut m) = self.map.lock() {
            m.remove(&(addr.to_string(), port));
        }
    }

    /// Exact match on the address string and port we requested.
    pub(crate) fn lookup(&self, addr: &str, port: u32) -> Option<RemoteTarget> {
        let m = self.map.lock().ok()?;
        let t = m.get(&(addr.to_string(), port))?;
        if t.cancel.is_cancelled() {
            None
        } else {
            Some(t.clone())
        }
    }
}

/// Handle an accepted `forwarded-tcpip` channel: connect it to the
/// forward's configured local target only.
pub(crate) async fn serve_remote(ch: Channel<Msg>, t: RemoteTarget) {
    if !t.shared.try_open() {
        let _ = ch.close().await;
        return;
    }
    let tcp = tokio::time::timeout(
        LOCAL_CONNECT_TIMEOUT,
        TcpStream::connect((t.host.as_str(), t.port)),
    )
    .await;
    match tcp {
        Ok(Ok(tcp)) => {
            let _ = tcp.set_nodelay(true);
            pump(
                ch,
                tcp,
                t.shared.clone(),
                t.cancel.clone(),
                FORWARD_BUFFER_CAP,
            )
            .await;
        }
        _ => {
            log::debug!("remote forward: local target unreachable");
            let _ = ch.close().await;
        }
    }
    t.shared.closed_one();
}

// ------------------------------------------------------------------ pump

/// Copy between an SSH channel and a local stream until either side closes.
/// Server data is drained immediately (never blocking the connection) into
/// a buffer of at most `cap` bytes.
pub(crate) async fn pump<S: AsyncRead + AsyncWrite + Send>(
    ch: Channel<Msg>,
    local: S,
    shared: Arc<Shared>,
    cancel: CancellationToken,
    cap: usize,
) {
    let (mut rd, wr) = ch.split();
    let (mut tr, mut tw) = tokio::io::split(local);
    let (tx, mut rx) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
    let buffered = Arc::new(AtomicUsize::new(0));

    let reader = {
        let shared = shared.clone();
        let buffered = buffered.clone();
        async move {
            let overflow = loop {
                match rd.wait().await {
                    Some(ChannelMsg::Data { data }) => {
                        let n = data.len();
                        shared.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
                        if buffered.fetch_add(n, Ordering::SeqCst) + n > cap {
                            break true;
                        }
                        if tx.send(Some(data.to_vec())).is_err() {
                            break false;
                        }
                    }
                    Some(ChannelMsg::Eof) => {
                        let _ = tx.send(None);
                    }
                    Some(ChannelMsg::Close) | None => break false,
                    Some(_) => {}
                }
            };
            drop(tx);
            overflow
        }
    };
    let writer = {
        let buffered = buffered.clone();
        async move {
            while let Some(m) = rx.recv().await {
                match m {
                    Some(d) => {
                        if tw.write_all(&d).await.is_err() {
                            return;
                        }
                        buffered.fetch_sub(d.len(), Ordering::SeqCst);
                    }
                    None => {
                        let _ = tw.shutdown().await;
                    }
                }
            }
            let _ = tw.shutdown().await;
        }
    };
    let upstream = async {
        let mut buf = vec![0u8; IO_CHUNK];
        loop {
            match tr.read(&mut buf).await {
                Ok(0) => {
                    let _ = wr.eof().await;
                    // Half-closed: keep delivering the server's reply.
                    std::future::pending::<()>().await;
                }
                Ok(n) => {
                    let chunk = buf.get(..n).unwrap_or_default().to_vec();
                    if wr.data_bytes(chunk).await.is_err() {
                        return;
                    }
                    shared.bytes_out.fetch_add(n as u64, Ordering::Relaxed);
                }
                Err(_) => return,
            }
        }
    };
    let remote_side = async {
        tokio::pin!(reader, writer);
        let mut reader_done = false;
        loop {
            tokio::select! {
                overflow = &mut reader, if !reader_done => {
                    if overflow {
                        log::warn!("forwarded connection closed: local peer is not reading");
                        return;
                    }
                    reader_done = true;
                }
                () = &mut writer => return,
            }
        }
    };
    tokio::select! {
        _ = cancel.cancelled() => {}
        () = remote_side => {}
        () = upstream => {}
    }
    let _ = wr.eof().await;
    let _ = wr.close().await;
}

// ----------------------------------------------------------------- SOCKS

/// Why a SOCKS handshake failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SocksError {
    Malformed,
    NoAcceptableMethod,
    CommandNotSupported,
    AddressTypeNotSupported,
    BadTarget,
    Io,
}

pub(crate) const SOCKS_OK: u8 = 0x00;
const SOCKS_GENERAL_FAILURE: u8 = 0x01;
const SOCKS_NOT_ALLOWED: u8 = 0x02;
const SOCKS_HOST_UNREACHABLE: u8 = 0x04;
const SOCKS_REFUSED: u8 = 0x05;
const SOCKS_CMD_UNSUPPORTED: u8 = 0x07;
const SOCKS_ATYP_UNSUPPORTED: u8 = 0x08;

pub(crate) async fn socks_reply<S: AsyncWrite + Unpin>(s: &mut S, code: u8) {
    let _ = s.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    let _ = s.flush().await;
}

/// Parse a SOCKS5 greeting and CONNECT request; replies to failures itself
/// (the success reply is sent by the caller once the channel is open).
pub(crate) async fn socks5_handshake<S>(s: &mut S) -> std::result::Result<(String, u16), SocksError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let io = |_| SocksError::Io;
    let mut hdr = [0u8; 2];
    s.read_exact(&mut hdr).await.map_err(io)?;
    if hdr[0] != 5 || hdr[1] == 0 {
        return Err(SocksError::Malformed);
    }
    let mut methods = vec![0u8; usize::from(hdr[1])];
    s.read_exact(&mut methods).await.map_err(io)?;
    if !methods.contains(&0) {
        let _ = s.write_all(&[5, 0xff]).await;
        return Err(SocksError::NoAcceptableMethod);
    }
    s.write_all(&[5, 0]).await.map_err(io)?;
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await.map_err(io)?;
    if req[0] != 5 || req[2] != 0 {
        socks_reply(s, SOCKS_GENERAL_FAILURE).await;
        return Err(SocksError::Malformed);
    }
    if req[1] != 1 {
        socks_reply(s, SOCKS_CMD_UNSUPPORTED).await;
        return Err(SocksError::CommandNotSupported);
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await.map_err(io)?;
            Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await.map_err(io)?;
            Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            s.read_exact(&mut len).await.map_err(io)?;
            let mut name = vec![0u8; usize::from(len[0])];
            s.read_exact(&mut name).await.map_err(io)?;
            match String::from_utf8(name) {
                Ok(n) if valid_host(&n) && !n.contains(':') && !n.contains('%') => n,
                _ => {
                    socks_reply(s, SOCKS_GENERAL_FAILURE).await;
                    return Err(SocksError::BadTarget);
                }
            }
        }
        _ => {
            socks_reply(s, SOCKS_ATYP_UNSUPPORTED).await;
            return Err(SocksError::AddressTypeNotSupported);
        }
    };
    let mut port = [0u8; 2];
    s.read_exact(&mut port).await.map_err(io)?;
    let port = u16::from_be_bytes(port);
    if port == 0 {
        socks_reply(s, SOCKS_GENERAL_FAILURE).await;
        return Err(SocksError::BadTarget);
    }
    Ok((host, port))
}

// -------------------------------------------------------------- manager

struct Running {
    shared: Arc<Shared>,
    cancel: CancellationToken,
    remote_key: Option<(String, u32)>,
    /// The task that owns the local listener; the port is free once it ends.
    listener: Option<tokio::task::JoinHandle<()>>,
}

/// The forwards of one connection.
pub struct Forwards {
    conn: Arc<Connection>,
    sink: Option<ForwardSink>,
    map: Mutex<HashMap<String, Running>>,
}

impl std::fmt::Debug for Forwards {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forwards").finish_non_exhaustive()
    }
}

fn bind_error(host: &str, port: u16, e: &std::io::Error) -> Error {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::AddrInUse => Error::AlreadyExists(format!("port {port} on {host} is already in use")),
        K::PermissionDenied => Error::PermissionDenied(format!(
            "not allowed to listen on port {port}; ports below 1024 usually need administrator rights"
        )),
        K::AddrNotAvailable => {
            Error::InvalidInput(format!("address {host} is not available on this computer"))
        }
        _ => Error::io(&format!("listening on {host}:{port}"), e),
    }
}

impl Forwards {
    pub fn new(conn: Arc<Connection>, sink: Option<ForwardSink>) -> Self {
        Self {
            conn,
            sink,
            map: Mutex::new(HashMap::new()),
        }
    }

    /// Start a forward. Resolves once it is listening (local, dynamic) or
    /// the server accepted the request (remote).
    pub async fn start(&self, spec: ForwardSpec) -> Result<ForwardStatus> {
        spec.validate()?;
        if self.conn.is_closed() {
            return Err(Error::Network("the connection is closed".into()));
        }
        {
            let m = self
                .map
                .lock()
                .map_err(|_| Error::Internal("forward table".into()))?;
            if let Some(r) = m.get(&spec.id) {
                let st = r.shared.status().state;
                if matches!(st, ForwardState::Active | ForwardState::Starting) {
                    return Err(Error::AlreadyExists(
                        "this tunnel is already running".into(),
                    ));
                }
            }
        }
        let shared = Arc::new(Shared::new(&spec.id, self.sink.clone()));
        shared.emit();
        let cancel = CancellationToken::new();
        let res = match spec.kind {
            ForwardKind::Local | ForwardKind::Dynamic => self
                .start_listener(&spec, shared.clone(), cancel.clone())
                .await
                .map(|task| (None, Some(task))),
            ForwardKind::Remote => self
                .start_remote(&spec, shared.clone(), cancel.clone())
                .await
                .map(|key| (Some(key), None)),
        };
        let (remote_key, listener) = match res {
            Ok(k) => k,
            Err(e) => {
                shared.set(ForwardState::Error, Some(e.to_string()));
                if let Ok(mut m) = self.map.lock() {
                    m.insert(
                        spec.id.clone(),
                        Running {
                            shared,
                            cancel,
                            remote_key: None,
                            listener: None,
                        },
                    );
                }
                return Err(e);
            }
        };
        shared.set(ForwardState::Active, None);
        let status = shared.status();
        if let Ok(mut m) = self.map.lock() {
            m.insert(
                spec.id.clone(),
                Running {
                    shared,
                    cancel,
                    remote_key,
                    listener,
                },
            );
        }
        Ok(status)
    }

    async fn start_listener(
        &self,
        spec: &ForwardSpec,
        shared: Arc<Shared>,
        cancel: CancellationToken,
    ) -> Result<tokio::task::JoinHandle<()>> {
        let host = spec.bind_host();
        let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            host.parse().map_err(|_| {
                Error::InvalidInput("bind address must be an IP address or localhost".into())
            })?
        };
        let listener = TcpListener::bind(SocketAddr::new(ip, spec.bind_port))
            .await
            .map_err(|e| bind_error(host, spec.bind_port, &e))?;
        if let Ok(a) = listener.local_addr() {
            shared.set_bound(a.port());
        }
        let conn = self.conn.clone();
        let kind = spec.kind;
        let target = match kind {
            ForwardKind::Local => Some(spec.target()?),
            _ => None,
        };
        Ok(tokio::spawn(async move {
            let mut tick = tokio::time::interval(STATUS_INTERVAL);
            let mut last = (0, 0);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        drop(listener); // "stopped" means the port is free
                        shared.set(ForwardState::Stopped, None);
                        break;
                    }
                    _ = conn.closed() => {
                        cancel.cancel();
                        drop(listener);
                        shared.set(ForwardState::Stopped, Some("the SSH connection closed".into()));
                        break;
                    }
                    _ = tick.tick() => {
                        let now = (shared.bytes_in.load(Ordering::Relaxed), shared.bytes_out.load(Ordering::Relaxed));
                        if now != last {
                            last = now;
                            shared.emit();
                        }
                    }
                    acc = listener.accept() => {
                        let Ok((sock, peer)) = acc else { continue };
                        if !shared.try_open() {
                            drop(sock);
                            continue;
                        }
                        let _ = sock.set_nodelay(true);
                        let conn = conn.clone();
                        let shared = shared.clone();
                        let cancel = cancel.clone();
                        let target = target.clone();
                        tokio::spawn(async move {
                            match target {
                                Some((h, p)) => serve_local(&conn, sock, peer, &h, p, &shared, &cancel).await,
                                None => serve_socks(&conn, sock, peer, &shared, &cancel).await,
                            }
                            shared.closed_one();
                        });
                    }
                }
            }
        }))
    }

    async fn start_remote(
        &self,
        spec: &ForwardSpec,
        shared: Arc<Shared>,
        cancel: CancellationToken,
    ) -> Result<(String, u32)> {
        let (host, port) = spec.target()?;
        let addr = spec.bind_host().to_string();
        let target = RemoteTarget {
            host,
            port,
            shared: shared.clone(),
            cancel: cancel.clone(),
        };
        let bound = self
            .conn
            .request_tcpip_forward(&addr, u32::from(spec.bind_port))
            .await
            .map_err(|e| match e {
                russh::Error::RequestDenied => Error::PermissionDenied(
                    "the server refused the remote forward (port in use, or forwarding disabled)"
                        .into(),
                ),
                other => Error::from(other),
            })?;
        let port = if spec.bind_port == 0 {
            bound
        } else {
            u32::from(spec.bind_port)
        };
        shared.set_bound(u16::try_from(port).unwrap_or(0));
        self.conn.remote_forwards().insert(&addr, port, target);
        let conn = self.conn.clone();
        let key = (addr.clone(), port);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(STATUS_INTERVAL);
            let mut last = (0, 0);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => {
                        shared.set(ForwardState::Stopped, None);
                        break;
                    }
                    _ = conn.closed() => {
                        cancel.cancel();
                        shared.set(ForwardState::Stopped, Some("the SSH connection closed".into()));
                        break;
                    }
                    _ = tick.tick() => {
                        let now = (shared.bytes_in.load(Ordering::Relaxed), shared.bytes_out.load(Ordering::Relaxed));
                        if now != last {
                            last = now;
                            shared.emit();
                        }
                    }
                }
            }
            conn.remote_forwards().remove(&key.0, key.1);
        });
        Ok((addr, port))
    }

    /// Stop a forward: close its listener (or cancel the server-side
    /// forward) and every live connection.
    pub async fn stop(&self, id: &str) -> Result<()> {
        let r = self
            .map
            .lock()
            .ok()
            .and_then(|mut m| m.remove(id))
            .ok_or_else(|| Error::NotFound("tunnel".into()))?;
        r.cancel.cancel();
        if let Some(task) = r.listener {
            let _ = task.await;
        }
        if let Some((addr, port)) = &r.remote_key {
            self.conn.remote_forwards().remove(addr, *port);
            if !self.conn.is_closed() {
                let _ = self.conn.cancel_tcpip_forward(addr, *port).await;
            }
        }
        r.shared.set(ForwardState::Stopped, None);
        Ok(())
    }

    /// Stop every forward.
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self
            .map
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        for id in ids {
            let _ = self.stop(&id).await;
        }
    }

    /// Status of every forward started through this manager.
    pub fn status(&self) -> Vec<ForwardStatus> {
        self.map
            .lock()
            .map(|m| m.values().map(|r| r.shared.status()).collect())
            .unwrap_or_default()
    }

    pub fn status_of(&self, id: &str) -> Option<ForwardStatus> {
        self.map.lock().ok()?.get(id).map(|r| r.shared.status())
    }
}

impl Drop for Forwards {
    fn drop(&mut self) {
        if let Ok(m) = self.map.lock() {
            for r in m.values() {
                r.cancel.cancel();
                if let Some((a, p)) = &r.remote_key {
                    self.conn.remote_forwards().remove(a, *p);
                }
            }
        }
    }
}

fn originator(peer: SocketAddr) -> (String, u32) {
    (peer.ip().to_string(), u32::from(peer.port()))
}

async fn serve_local(
    conn: &Connection,
    sock: TcpStream,
    peer: SocketAddr,
    host: &str,
    port: u16,
    shared: &Arc<Shared>,
    cancel: &CancellationToken,
) {
    let (oh, op) = originator(peer);
    match conn.open_direct_tcpip_channel(host, port, &oh, op).await {
        Ok(ch) => pump(ch, sock, shared.clone(), cancel.clone(), FORWARD_BUFFER_CAP).await,
        Err(_) => log::debug!("local forward: server refused the connection"),
    }
}

async fn serve_socks(
    conn: &Connection,
    mut sock: TcpStream,
    peer: SocketAddr,
    shared: &Arc<Shared>,
    cancel: &CancellationToken,
) {
    let target = tokio::select! {
        r = tokio::time::timeout(SOCKS_HANDSHAKE_TIMEOUT, socks5_handshake(&mut sock)) => r,
        _ = cancel.cancelled() => return,
    };
    let (host, port) = match target {
        Ok(Ok(t)) => t,
        Ok(Err(e)) => {
            log::debug!("SOCKS handshake rejected: {e:?}");
            return;
        }
        Err(_) => {
            log::debug!("SOCKS handshake timed out");
            return;
        }
    };
    let (oh, op) = originator(peer);
    match conn.open_direct_tcpip_channel(&host, port, &oh, op).await {
        Ok(ch) => {
            socks_reply(&mut sock, SOCKS_OK).await;
            pump(ch, sock, shared.clone(), cancel.clone(), FORWARD_BUFFER_CAP).await;
        }
        Err(russh::Error::ChannelOpenFailure(f)) => {
            let code = match f {
                russh::ChannelOpenFailure::AdministrativelyProhibited => SOCKS_NOT_ALLOWED,
                russh::ChannelOpenFailure::ConnectFailed => SOCKS_REFUSED,
                _ => SOCKS_HOST_UNREACHABLE,
            };
            socks_reply(&mut sock, code).await;
        }
        Err(_) => socks_reply(&mut sock, SOCKS_GENERAL_FAILURE).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn run_handshake(
        input: Vec<u8>,
    ) -> (std::result::Result<(String, u16), SocksError>, Vec<u8>) {
        let (mut client, mut server) = tokio::io::duplex(4096);
        client.write_all(&input).await.unwrap();
        client.shutdown().await.unwrap();
        let r = socks5_handshake(&mut server).await;
        drop(server);
        let mut out = Vec::new();
        client.read_to_end(&mut out).await.unwrap();
        (r, out)
    }

    #[tokio::test]
    async fn socks_connect_ipv4_ipv6_domain() {
        let (r, out) = run_handshake(vec![5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 22]).await;
        assert_eq!(r, Ok(("127.0.0.1".into(), 22)));
        assert_eq!(out, vec![5, 0]);
        let mut v6 = vec![5, 2, 2, 0, 5, 1, 0, 4];
        v6.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        v6.extend_from_slice(&[0x1f, 0x90]);
        assert_eq!(run_handshake(v6).await.0, Ok(("::1".into(), 8080)));
        let mut d = vec![5, 1, 0, 5, 1, 0, 3, 9];
        d.extend_from_slice(b"localhost");
        d.extend_from_slice(&[0, 80]);
        assert_eq!(run_handshake(d).await.0, Ok(("localhost".into(), 80)));
    }

    #[tokio::test]
    async fn socks_rejects_malformed() {
        // SOCKS4.
        assert_eq!(
            run_handshake(vec![4, 1, 0, 80, 127, 0, 0, 1, 0]).await.0,
            Err(SocksError::Malformed)
        );
        // Zero methods.
        assert_eq!(
            run_handshake(vec![5, 0]).await.0,
            Err(SocksError::Malformed)
        );
        // Only username/password offered.
        let (r, out) = run_handshake(vec![5, 1, 2]).await;
        assert_eq!(r, Err(SocksError::NoAcceptableMethod));
        assert_eq!(out, vec![5, 0xff]);
        // BIND / UDP ASSOCIATE.
        let (r, out) = run_handshake(vec![5, 1, 0, 5, 2, 0, 1, 127, 0, 0, 1, 0, 22]).await;
        assert_eq!(r, Err(SocksError::CommandNotSupported));
        assert_eq!(out.get(2..4), Some(&[5, SOCKS_CMD_UNSUPPORTED][..]));
        assert_eq!(
            run_handshake(vec![5, 1, 0, 5, 3, 0, 1, 127, 0, 0, 1, 0, 22])
                .await
                .0,
            Err(SocksError::CommandNotSupported)
        );
        // Unknown address type.
        let (r, out) = run_handshake(vec![5, 1, 0, 5, 1, 0, 9, 1, 2]).await;
        assert_eq!(r, Err(SocksError::AddressTypeNotSupported));
        assert_eq!(out.get(2..4), Some(&[5, SOCKS_ATYP_UNSUPPORTED][..]));
        // Non-zero reserved byte.
        assert_eq!(
            run_handshake(vec![5, 1, 0, 5, 1, 7, 1, 127, 0, 0, 1, 0, 22])
                .await
                .0,
            Err(SocksError::Malformed)
        );
        // Empty domain, bad characters, port 0.
        assert_eq!(
            run_handshake(vec![5, 1, 0, 5, 1, 0, 3, 0, 0, 22]).await.0,
            Err(SocksError::BadTarget)
        );
        let mut d = vec![5, 1, 0, 5, 1, 0, 3, 5];
        d.extend_from_slice(b"a b\nc");
        d.extend_from_slice(&[0, 22]);
        assert_eq!(run_handshake(d).await.0, Err(SocksError::BadTarget));
        let mut d = vec![5, 1, 0, 5, 1, 0, 3, 2];
        d.extend_from_slice(b"-x");
        d.extend_from_slice(&[0, 22]);
        assert_eq!(run_handshake(d).await.0, Err(SocksError::BadTarget));
        assert_eq!(
            run_handshake(vec![5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .0,
            Err(SocksError::BadTarget)
        );
        // Truncated input.
        assert_eq!(
            run_handshake(vec![5, 1, 0, 5, 1, 0, 1, 127]).await.0,
            Err(SocksError::Io)
        );
    }

    #[tokio::test]
    async fn socks_silent_client_does_not_complete() {
        // serve_socks wraps this in SOCKS_HANDSHAKE_TIMEOUT; a client that
        // sends nothing must leave the handshake pending, not succeed.
        let (_client, mut server) = tokio::io::duplex(64);
        let r =
            tokio::time::timeout(Duration::from_millis(100), socks5_handshake(&mut server)).await;
        assert!(r.is_err());
    }

    #[test]
    fn spec_validation_follows_s8() {
        assert!(ForwardSpec::local("a", 0, "db", 5432).validate().is_ok());
        assert!(ForwardSpec::dynamic("d", 1080).validate().is_ok());
        let mut s = ForwardSpec::local("a", 0, "db", 5432);
        s.bind_host = "0.0.0.0".into();
        assert!(s.validate().is_err());
        s.allow_non_loopback = true;
        assert!(s.validate().is_ok());
        let mut s = ForwardSpec::local("a", 0, "db", 5432);
        s.bind_host = "::1".into();
        assert!(s.validate().is_ok());
        s.bind_host = "localhost".into();
        assert!(s.validate().is_ok());
        assert!(ForwardSpec::local("a", 0, "-oProxy", 1).validate().is_err());
        assert!(ForwardSpec::local("a", 0, "db", 0).validate().is_err());
        let mut r = ForwardSpec::remote("r", 0, "127.0.0.1", 80);
        assert!(r.validate().is_ok());
        r.target_host = None;
        assert!(r.validate().is_err());
    }

    #[test]
    fn bind_errors_are_user_safe() {
        let e = bind_error(
            "127.0.0.1",
            80,
            &std::io::Error::from(std::io::ErrorKind::AddrInUse),
        );
        assert_eq!(e.code(), crate::ErrorCode::AlreadyExists);
        assert!(e.to_string().contains("already in use"));
        let e = bind_error(
            "127.0.0.1",
            80,
            &std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert_eq!(e.code(), crate::ErrorCode::PermissionDenied);
    }
}
