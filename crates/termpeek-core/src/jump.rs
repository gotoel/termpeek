//! Jump hosts / ProxyJump chains (docs/design.md, "Jump hosts", S6).
//!
//! [`connect_chain`] connects hop 1 normally (or reuses an open connection
//! to it), opens a `direct-tcpip` channel from it to hop 2, runs a fresh SSH
//! client over that channel with hop 2's own parameters, and repeats until
//! the target. Consequences:
//!
//! - Every hop verifies its own host key against known_hosts under its own
//!   `host:port` (S5/S6) and authenticates with its own method and
//!   credentials. Each hop's SSH session is end-to-end encrypted through the
//!   previous hops, so a jump host only relays ciphertext: the target's
//!   password, key signatures or interactive answers never reach it. Agent
//!   forwarding is never requested for this.
//! - Prompts are labelled: the caller supplies a prompter per hop (see
//!   [`HopPrompters`]), so the UI can set `hop` on every `Prompt` event
//!   (docs/ipc.md).
//! - The target keeps its hops alive. Disconnecting the target closes the
//!   hops the chain opened, last first; a reused jump connection is left
//!   open. If the target goes away without a disconnect call, a watcher does
//!   the same.
//! - [`Chain::closed`] names the hop that failed first, so a dropped middle
//!   hop is reported as such rather than as a generic target disconnect.

use std::sync::Arc;
use std::time::Duration;

use crate::auth::{CredentialSource, Prompter};
use crate::connection::{ConnectParams, Connection, DisconnectReason};
use crate::error::{Error, ErrorCode, Result};
use crate::hostkeys::KnownHosts;

/// Longest chain accepted (hops including the target).
pub const MAX_HOPS: usize = 8;

/// One element of a chain.
#[derive(Debug, Clone)]
pub enum HopSpec {
    /// Connect with these parameters.
    Connect(ConnectParams),
    /// Use this already-open connection (for example a jump host the user is
    /// also logged into). Earlier hops in the list are then ignored, since
    /// that connection already has its own route.
    Reuse(Arc<Connection>),
}

impl HopSpec {
    fn label(&self) -> String {
        match self {
            HopSpec::Connect(p) => format!("{}:{}", p.host, p.port),
            HopSpec::Reuse(c) => c.label(),
        }
    }
}

/// Returns the prompter to use for a hop, given its `host:port` label and
/// its index (0 = first hop). Lets the UI tag each prompt with its hop.
pub type HopPrompters = dyn Fn(&str, usize) -> Arc<dyn Prompter> + Send + Sync;

/// A connect failure, naming the hop it happened on.
#[derive(Debug)]
pub struct ChainError {
    /// Index of the failing hop (0 = first hop).
    pub index: usize,
    /// `host:port` of the failing hop.
    pub hop: String,
    pub error: Box<Error>,
}

impl ChainError {
    pub fn code(&self) -> ErrorCode {
        self.error.code()
    }
}

impl std::fmt::Display for ChainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.hop, self.error)
    }
}

impl std::error::Error for ChainError {}

impl From<ChainError> for Error {
    /// Keeps the error code; the message gains the hop name where the
    /// variant has free text.
    fn from(c: ChainError) -> Self {
        let hop = c.hop;
        match *c.error {
            Error::Network(m) => Error::Network(format!("{hop}: {m}")),
            Error::Timeout(m) => Error::Timeout(format!("{hop}: {m}")),
            Error::HostKeyRejected(m) => Error::HostKeyRejected(format!("{hop}: {m}")),
            Error::PermissionDenied(m) => Error::PermissionDenied(format!("{hop}: {m}")),
            Error::Unsupported(m) => Error::Unsupported(format!("{hop}: {m}")),
            other => other,
        }
    }
}

/// How a chain ended: which hop went first and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainDisconnect {
    pub index: usize,
    pub hop: String,
    pub reason: DisconnectReason,
}

/// An established chain. Hops are listed first hop first, target last.
#[derive(Debug, Clone)]
pub struct Chain {
    hops: Vec<Arc<Connection>>,
    owned: Vec<bool>,
}

impl Chain {
    /// The final connection (use it for shells, SFTP, forwards).
    pub fn target(&self) -> &Arc<Connection> {
        // A chain always has at least one hop (checked in connect_chain).
        &self.hops[self.hops.len() - 1]
    }

    /// All connections, first hop first, target last.
    pub fn hops(&self) -> &[Arc<Connection>] {
        &self.hops
    }

    /// `host:port` of each hop, for the route display.
    pub fn labels(&self) -> Vec<String> {
        self.hops.iter().map(|c| c.label()).collect()
    }

    /// Disconnect the target and every hop this chain opened.
    pub async fn disconnect(&self) -> Result<()> {
        self.target().disconnect().await
    }

    /// Wait until any part of the chain ends and report the hop that ended
    /// first (closest to this computer, since a dropped hop takes the rest
    /// down with it).
    pub async fn closed(&self) -> ChainDisconnect {
        {
            let futs = self.hops.iter().map(|c| Box::pin(c.closed()));
            let _ = futures_select_all(futs).await;
        }
        // Let the failure propagate down the chain before deciding.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let idx = self
            .hops
            .iter()
            .position(|c| c.is_closed())
            .unwrap_or(self.hops.len() - 1);
        let c = &self.hops[idx];
        ChainDisconnect {
            index: idx,
            hop: c.label(),
            reason: c.closed().await,
        }
    }

    /// Whether hop `i` was opened by this chain (and is closed with it).
    pub fn owns(&self, i: usize) -> bool {
        self.owned.get(i).copied().unwrap_or(false)
    }
}

/// Minimal select over boxed futures (avoids a `futures` dependency).
async fn futures_select_all<F>(futs: impl Iterator<Item = std::pin::Pin<Box<F>>>) -> usize
where
    F: std::future::Future + ?Sized,
{
    let mut futs: Vec<std::pin::Pin<Box<F>>> = futs.collect();
    std::future::poll_fn(move |cx| {
        for (i, f) in futs.iter_mut().enumerate() {
            if f.as_mut().poll(cx).is_ready() {
                return std::task::Poll::Ready(i);
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// Connect through a chain of jump hosts (first hop first, target last).
pub async fn connect_chain(
    hops: Vec<HopSpec>,
    known_hosts: KnownHosts,
    prompters: &HopPrompters,
    creds: Arc<dyn CredentialSource>,
) -> std::result::Result<Chain, ChainError> {
    let fail = |index: usize, hop: String, error: Error| ChainError {
        index,
        hop,
        error: Box::new(error),
    };
    if hops.is_empty() || hops.len() > MAX_HOPS {
        return Err(fail(
            0,
            String::new(),
            Error::InvalidInput(format!("a route needs 1 to {MAX_HOPS} hosts")),
        ));
    }
    if matches!(hops.last(), Some(HopSpec::Reuse(_))) && hops.len() > 1 {
        return Err(fail(
            hops.len() - 1,
            hops[hops.len() - 1].label(),
            Error::InvalidInput("the target cannot be a reused connection".into()),
        ));
    }
    // Start after the last reused connection, if any.
    let start = hops
        .iter()
        .rposition(|h| matches!(h, HopSpec::Reuse(_)))
        .unwrap_or(0);
    let mut conns: Vec<Arc<Connection>> = Vec::new();
    let mut owned: Vec<bool> = Vec::new();

    // On failure, close what this call opened (last first).
    async fn unwind(conns: &[Arc<Connection>], owned: &[bool]) {
        for (c, o) in conns.iter().zip(owned).rev() {
            if *o {
                let _ = c.disconnect().await;
            }
        }
    }

    for (i, spec) in hops.into_iter().enumerate().skip(start) {
        let label = spec.label();
        let params = match spec {
            HopSpec::Reuse(c) => {
                if c.is_closed() {
                    return Err(fail(i, label, Error::Network("connection closed".into())));
                }
                conns.push(c);
                owned.push(false);
                continue;
            }
            HopSpec::Connect(p) => p,
        };
        let prompter = prompters(&label, i);
        let res = match conns.last() {
            None => Connection::connect(params, known_hosts.clone(), prompter, creds.clone()).await,
            Some(prev) => match prev.open_direct_tcpip(&params.host, params.port).await {
                Ok(stream) => {
                    Connection::connect_stream(
                        stream,
                        params,
                        known_hosts.clone(),
                        prompter,
                        creds.clone(),
                    )
                    .await
                }
                Err(e) => Err(match e {
                    Error::Network(m) => {
                        Error::Network(format!("{} could not reach this host ({m})", prev.label()))
                    }
                    other => other,
                }),
            },
        };
        match res {
            Ok(c) => {
                let c = Arc::new(c);
                let parents: Vec<(Arc<Connection>, bool)> =
                    conns.iter().cloned().zip(owned.iter().copied()).collect();
                c.set_parents(parents);
                conns.push(c);
                owned.push(true);
            }
            Err(e) => {
                unwind(&conns, &owned).await;
                return Err(fail(i, label, e));
            }
        }
    }

    // Close owned hops when the target goes away without disconnect().
    // The watcher holds only the hops, never the target.
    if conns.len() > 1 {
        let target = Arc::downgrade(&conns[conns.len() - 1]);
        let hops_owned: Vec<Arc<Connection>> = conns[..conns.len() - 1]
            .iter()
            .zip(&owned)
            .filter(|(_, o)| **o)
            .map(|(c, _)| c.clone())
            .collect();
        if !hops_owned.is_empty() {
            tokio::spawn(async move {
                loop {
                    match target.upgrade() {
                        Some(t) if !t.is_closed() => {}
                        _ => break,
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                for c in hops_owned.iter().rev() {
                    if !c.is_closed() {
                        let _ = c.disconnect().await;
                    }
                }
            });
        }
    }
    Ok(Chain { hops: conns, owned })
}

/// Convenience form: connect through `hops` (first hop first, target last)
/// with one prompter for every hop. Prompts still identify the host:
/// host-key prompts carry host and port, password prompts the host.
pub async fn connect_via(
    hops: &[ConnectParams],
    known_hosts: KnownHosts,
    prompter: Arc<dyn Prompter>,
    creds: Arc<dyn CredentialSource>,
) -> Result<Vec<Arc<Connection>>> {
    let specs = hops.iter().cloned().map(HopSpec::Connect).collect();
    let f = move |_: &str, _: usize| prompter.clone();
    let chain = connect_chain(specs, known_hosts, &f, creds).await?;
    Ok(chain.hops)
}
