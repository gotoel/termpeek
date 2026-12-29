//! Live connections and terminal panes, keyed by Rust-minted UUIDs.
//!
//! Every entry records the window that created it; lookups from another
//! window fail with `notFound`, and closing a window tears down everything it
//! owns (see [`crate::app::AppCore::close_owner`]). Remote (SSH) and local
//! (PTY) panes share one table so `pane_write` / `pane_resize` / `pane_close`
//! work for both.
//!
//! Terminal output: one pump task per pane forwards bytes to the pane's
//! channel as raw binary. Upstream queues are bounded (termpeek-core's shell
//! queue and the PTY reader queue), so when the pump is slow, reading from
//! the SSH channel / PTY pauses. Tauri's `Channel::send` itself does not
//! report webview lag, so true end-to-end backpressure needs a frontend
//! acknowledgement.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tauri::ipc::{Channel, InvokeResponseBody};
use uuid::Uuid;

use crate::agent::AgentScreen;
use crate::ipc::stats::CpuTimes;
use crate::ipc::types::{ConnEvent, ConnState, X11State};
use crate::ipc::{AppError, AppResult, ErrorCode};
use crate::local_pty::LocalPane;
use crate::logs::PaneLog;

/// Upper bounds on live resources (S14: a compromised frontend cannot
/// exhaust the machine by opening connections or panes in a loop).
pub const MAX_CONNECTIONS: usize = 64;
pub const MAX_PANES: usize = 256;
/// Most event channels attached to one connection (connect reuse adds one).
pub const MAX_SUBSCRIBERS: usize = 16;

/// Fan-out of connection events to every channel attached to a connection.
pub struct EventHub {
    subs: Mutex<Vec<Channel<ConnEvent>>>,
}

impl EventHub {
    pub fn new(first: Channel<ConnEvent>) -> Self {
        Self {
            subs: Mutex::new(vec![first]),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Channel<ConnEvent>>> {
        self.subs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sends to every subscriber; ones whose webview is gone are dropped.
    pub fn emit(&self, ev: &ConnEvent) {
        self.lock().retain(|ch| ch.send(ev.clone()).is_ok());
    }

    pub fn subscribe(&self, ch: Channel<ConnEvent>) -> AppResult<()> {
        let mut subs = self.lock();
        if subs.len() >= MAX_SUBSCRIBERS {
            return Err(AppError::invalid("too many listeners on this connection"));
        }
        subs.push(ch);
        Ok(())
    }
}

/// A live, authenticated connection.
pub struct ConnEntry {
    pub id: Uuid,
    pub owner: String,
    /// Saved session it was opened for; `None` for quick connect.
    pub session_id: Option<String>,
    /// The target (last hop of `chain`).
    pub conn: Arc<termpeek_core::Connection>,
    /// The route, first hop first, target last. Disconnecting the target
    /// closes the jump hosts the chain opened (termpeek-core `jump`).
    pub chain: termpeek_core::Chain,
    pub events: Arc<EventHub>,
    /// The `connInfo` event, replayed to channels that attach on reuse.
    pub info: ConnEvent,
    /// SFTP transfers on this connection; status goes out as `transfer`
    /// events on `events`.
    pub transfers: termpeek_core::TransferManager,
    /// Port forwards on this connection; status goes out as `forward` events.
    pub forwards: termpeek_core::Forwards,
    /// Last X11 state sent; `None` until a shell asked for forwarding.
    x11: Mutex<Option<X11State>>,
    /// CPU counters of the last `conn_stats`.
    cpu: Mutex<Option<CpuTimes>>,
    ended: AtomicBool,
}

impl ConnEntry {
    pub fn new(
        owner: &str,
        session_id: Option<String>,
        chain: termpeek_core::Chain,
        events: Arc<EventHub>,
        info: ConnEvent,
    ) -> Self {
        let conn = chain.target().clone();
        let tx_events = events.clone();
        let transfers = termpeek_core::TransferManager::new(Arc::new(move |t| {
            tx_events.emit(&ConnEvent::Transfer { transfer: t.into() });
        }));
        let fw_events = events.clone();
        let forwards = termpeek_core::Forwards::new(
            conn.clone(),
            Some(Arc::new(move |f| {
                fw_events.emit(&ConnEvent::Forward { status: f.into() });
            })),
        );
        Self {
            id: Uuid::new_v4(),
            owner: owner.to_string(),
            session_id,
            conn,
            chain,
            events,
            info,
            transfers,
            forwards,
            x11: Mutex::new(None),
            cpu: Mutex::new(None),
            ended: AtomicBool::new(false),
        }
    }

    /// Stores the counters and returns the previous ones.
    pub fn swap_cpu(&self, now: CpuTimes) -> Option<CpuTimes> {
        lock(&self.cpu).replace(now)
    }

    pub fn x11_state(&self) -> Option<X11State> {
        *lock(&self.x11)
    }

    /// A shell opened and asked for X11 forwarding.
    pub fn x11_opened(&self, status: termpeek_core::X11Status) {
        let mut last = lock(&self.x11);
        // A failure does not hide that an earlier shell still forwards.
        let state = match status {
            _ if self.conn.x11_active() => X11State::Active,
            termpeek_core::X11Status::Active => X11State::Off, // already ended
            termpeek_core::X11Status::NoServer => X11State::NoServer,
            termpeek_core::X11Status::Refused => X11State::Refused,
        };
        self.x11_set(&mut last, state);
    }

    /// A shell ended; forwarding ends with the last one that had it.
    fn x11_shell_ended(&self) {
        let mut last = lock(&self.x11);
        if *last == Some(X11State::Active) && !self.conn.x11_active() {
            self.x11_set(&mut last, X11State::Off);
        }
    }

    fn x11_set(&self, last: &mut Option<X11State>, state: X11State) {
        if *last != Some(state) {
            *last = Some(state);
            self.events.emit(&ConnEvent::X11 { state });
        }
    }

    /// Emits the final `disconnected` state once. `hop` names the jump host
    /// that dropped, if it was not the target.
    fn announce_end(&self, hop: Option<String>, reason: Option<String>) {
        if !self.ended.swap(true, Ordering::SeqCst) {
            self.events.emit(&ConnEvent::State {
                state: ConnState::Disconnected,
                hop,
                reason,
            });
        }
    }

    async fn shutdown(&self) {
        self.transfers.cancel_all();
        self.forwards.stop_all().await;
        let _ = self.chain.disconnect().await;
    }
}

pub enum PaneIo {
    Remote {
        conn_id: Uuid,
        shell: termpeek_core::Shell,
        /// Follows the output as text: the log, and what an agent may read.
        tap: Arc<Mutex<PaneTap>>,
    },
    Local(LocalPane),
}

/// Everything that reads a remote terminal's output next to the terminal itself.
pub struct PaneTap {
    pub log: PaneLog,
    /// Only while an agent has this terminal.
    pub agent: Option<AgentScreen>,
    pub cols: u16,
}

impl PaneTap {
    pub fn resize(&mut self, cols: u16) {
        self.cols = cols;
        self.log.resize(cols);
        if let Some(a) = &mut self.agent {
            a.resize(cols);
        }
    }

    pub fn hand_to_agent(&mut self) {
        self.agent = Some(AgentScreen::new(self.cols, &self.log.prompt()));
    }

    fn output(&mut self, data: &[u8]) {
        self.log.output(data);
        if let Some(a) = &mut self.agent {
            a.output(data);
        }
    }
}

pub struct PaneEntry {
    pub id: Uuid,
    pub owner: String,
    pub io: PaneIo,
}

impl PaneEntry {
    pub fn is_remote(&self) -> bool {
        matches!(self.io, PaneIo::Remote { .. })
    }

    async fn close(&self) {
        match &self.io {
            PaneIo::Remote { shell, .. } => {
                let _ = shell.close().await;
            }
            PaneIo::Local(p) => p.close(),
        }
    }
}

#[derive(Default)]
pub struct Registry {
    conns: Mutex<HashMap<Uuid, Arc<ConnEntry>>>,
    panes: Mutex<HashMap<Uuid, Arc<PaneEntry>>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Maps are changed by whole-entry insert/remove, so they stay consistent
    // even if a holder panicked.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Registry {
    pub fn conn(&self, owner: &str, id: &Uuid) -> AppResult<Arc<ConnEntry>> {
        match lock(&self.conns).get(id) {
            Some(c) if c.owner == owner => Ok(c.clone()),
            _ => Err(AppError::not_found("connection")),
        }
    }

    /// A live connection of `owner` for `session_id`, for reuse.
    pub fn live_for_session(&self, owner: &str, session_id: &str) -> Option<Arc<ConnEntry>> {
        lock(&self.conns)
            .values()
            .find(|c| {
                c.owner == owner
                    && c.session_id.as_deref() == Some(session_id)
                    && !c.conn.is_closed()
                    && !c.ended.load(Ordering::SeqCst)
            })
            .cloned()
    }

    pub fn check_conn_capacity(&self) -> AppResult<()> {
        if lock(&self.conns).len() >= MAX_CONNECTIONS {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "Too many open connections; close some first.",
            ));
        }
        Ok(())
    }

    /// Registers a connection and starts watching for it to drop.
    pub fn insert_conn(self: &Arc<Self>, entry: ConnEntry) -> AppResult<Arc<ConnEntry>> {
        let entry = Arc::new(entry);
        {
            let mut map = lock(&self.conns);
            if map.len() >= MAX_CONNECTIONS {
                return Err(AppError::new(
                    ErrorCode::PermissionDenied,
                    "Too many open connections; close some first.",
                ));
            }
            map.insert(entry.id, entry.clone());
        }
        let reg = self.clone();
        let watched = entry.clone();
        tokio::spawn(async move {
            let end = watched.chain.closed().await;
            let last = watched.chain.hops().len().saturating_sub(1);
            let hop = (end.index < last).then(|| end.hop.clone());
            let text = match end.reason {
                termpeek_core::DisconnectReason::Local => None,
                termpeek_core::DisconnectReason::Server { message } => {
                    Some(if message.is_empty() {
                        "closed by the server".to_string()
                    } else {
                        format!("closed by the server: {message}")
                    })
                }
                termpeek_core::DisconnectReason::Error { message, .. } => Some(message),
            };
            reg.drop_conn(&watched.id, hop, text).await;
        });
        Ok(entry)
    }

    /// Removes a connection (if present), closes its panes, disconnects it
    /// and its jump hosts, and announces `disconnected` once.
    async fn drop_conn(&self, id: &Uuid, hop: Option<String>, reason: Option<String>) {
        let entry = lock(&self.conns).remove(id);
        let Some(entry) = entry else { return };
        let panes: Vec<Arc<PaneEntry>> = {
            let mut map = lock(&self.panes);
            let ids: Vec<Uuid> = map
                .values()
                .filter(|p| matches!(&p.io, PaneIo::Remote { conn_id, .. } if conn_id == id))
                .map(|p| p.id)
                .collect();
            ids.iter().filter_map(|i| map.remove(i)).collect()
        };
        for p in panes {
            p.close().await;
        }
        entry.shutdown().await;
        entry.announce_end(hop, reason);
    }

    /// `disconnect` command.
    pub async fn disconnect(&self, owner: &str, id: &Uuid) -> AppResult<()> {
        self.conn(owner, id)?;
        self.drop_conn(id, None, None).await;
        Ok(())
    }

    pub fn pane(&self, owner: &str, id: &Uuid) -> AppResult<Arc<PaneEntry>> {
        match lock(&self.panes).get(id) {
            Some(p) if p.owner == owner => Ok(p.clone()),
            _ => Err(AppError::not_found("pane")),
        }
    }

    pub fn check_pane_capacity(&self) -> AppResult<()> {
        if lock(&self.panes).len() >= MAX_PANES {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "Too many open terminals; close some first.",
            ));
        }
        Ok(())
    }

    pub fn insert_pane(&self, owner: &str, io: PaneIo) -> AppResult<Arc<PaneEntry>> {
        let entry = Arc::new(PaneEntry {
            id: Uuid::new_v4(),
            owner: owner.to_string(),
            io,
        });
        let mut map = lock(&self.panes);
        if map.len() >= MAX_PANES {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "Too many open terminals; close some first.",
            ));
        }
        map.insert(entry.id, entry.clone());
        Ok(entry)
    }

    fn forget_pane(&self, id: &Uuid) {
        lock(&self.panes).remove(id);
    }

    /// `pane_close` command.
    pub async fn close_pane(&self, owner: &str, id: &Uuid) -> AppResult<()> {
        let pane = self.pane(owner, id)?;
        self.forget_pane(id);
        pane.close().await;
        Ok(())
    }

    /// Tears down everything a window owns.
    pub async fn close_owner(&self, owner: &str) {
        let conn_ids: Vec<Uuid> = lock(&self.conns)
            .values()
            .filter(|c| c.owner == owner)
            .map(|c| c.id)
            .collect();
        for id in conn_ids {
            self.drop_conn(&id, None, Some("window closed".into()))
                .await;
        }
        let panes: Vec<Arc<PaneEntry>> = {
            let mut map = lock(&self.panes);
            let ids: Vec<Uuid> = map
                .values()
                .filter(|p| p.owner == owner)
                .map(|p| p.id)
                .collect();
            ids.iter().filter_map(|i| map.remove(i)).collect()
        };
        for p in panes {
            p.close().await;
        }
    }

    /// The connection of `owner` that runs transfer `transfer_id`.
    pub fn conn_for_transfer(&self, owner: &str, transfer_id: &str) -> AppResult<Arc<ConnEntry>> {
        lock(&self.conns)
            .values()
            .find(|c| c.owner == owner && c.transfers.status(transfer_id).is_some())
            .cloned()
            .ok_or_else(|| AppError::not_found("transfer"))
    }

    pub fn counts(&self) -> (usize, usize) {
        (lock(&self.conns).len(), lock(&self.panes).len())
    }

    /// Forwards a remote shell's output to its data channel and `cwd` events
    /// to the connection. Ends with a zero-length message (ipc.md: pane exit).
    pub fn spawn_remote_pump(
        self: &Arc<Self>,
        pane_id: Uuid,
        mut out: termpeek_core::ShellOutput,
        data: Channel<InvokeResponseBody>,
        entry: Arc<ConnEntry>,
        tap: Arc<Mutex<PaneTap>>,
    ) {
        let reg = self.clone();
        let (conn, events) = (entry.conn.clone(), entry.events.clone());
        tokio::spawn(async move {
            let pane = pane_id.to_string();
            let mut titles = crate::title::TitleParser::new();
            // Reachable = the login user can open the folder over SFTP
            // (docs/design.md, "Files and folder tracking": not after `sudo -i`, `su`, nested ssh). A small
            // bounded queue; under a flood of cd's extra checks are
            // dropped, never output.
            let (cwd_tx, mut cwd_rx) = tokio::sync::mpsc::channel::<String>(8);
            {
                let (conn, events, pane) = (conn.clone(), events.clone(), pane.clone());
                tokio::spawn(async move {
                    while let Some(path) = cwd_rx.recv().await {
                        let reachable =
                            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                                let sftp = conn.sftp().await.ok()?;
                                sftp.stat(&path).await.ok()
                            })
                            .await
                            .ok()
                            .flatten()
                            .is_some_and(|e| e.kind == termpeek_core::FileKind::Dir);
                        events.emit(&ConnEvent::Cwd {
                            pane_id: pane.clone(),
                            path,
                            reachable,
                        });
                    }
                });
            }
            while let Some(ev) = out.recv().await {
                match ev {
                    termpeek_core::ShellEvent::Data(d) => {
                        if let Some(title) = titles.feed(&d) {
                            events.emit(&ConnEvent::Title {
                                pane_id: pane.clone(),
                                title,
                            });
                        }
                        lock(&tap).output(&d);
                        if data.send(InvokeResponseBody::Raw(d)).is_err() {
                            break; // webview gone
                        }
                    }
                    termpeek_core::ShellEvent::Cwd(c) => {
                        // Checked in order by one worker, off the output path.
                        let _ = cwd_tx.try_send(c.path);
                    }
                    termpeek_core::ShellEvent::Exit(_) => break,
                }
            }
            drop(out);
            lock(&tap).log.end();
            entry.x11_shell_ended();
            let _ = data.send(InvokeResponseBody::Raw(Vec::new()));
            let removed = lock(&reg.panes).remove(&pane_id);
            if let Some(p) = removed {
                p.close().await;
            }
        });
    }

    /// Same for a local PTY.
    pub fn spawn_local_pump(
        self: &Arc<Self>,
        pane_id: Uuid,
        mut out: tokio::sync::mpsc::Receiver<Vec<u8>>,
        data: Channel<InvokeResponseBody>,
    ) {
        let reg = self.clone();
        tokio::spawn(async move {
            while let Some(chunk) = out.recv().await {
                if data.send(InvokeResponseBody::Raw(chunk)).is_err() {
                    break;
                }
            }
            let _ = data.send(InvokeResponseBody::Raw(Vec::new()));
            let removed = lock(&reg.panes).remove(&pane_id);
            if let Some(p) = removed {
                p.close().await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(ok: bool, hits: Arc<std::sync::atomic::AtomicUsize>) -> Channel<ConnEvent> {
        Channel::new(move |_| {
            hits.fetch_add(1, Ordering::SeqCst);
            if ok {
                Ok(())
            } else {
                Err(tauri::Error::WebviewNotFound)
            }
        })
    }

    #[test]
    fn event_hub_fans_out_drops_dead_channels_and_is_bounded() {
        use std::sync::atomic::AtomicUsize;
        let a = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(AtomicUsize::new(0));
        let hub = EventHub::new(channel(true, a.clone()));
        hub.subscribe(channel(false, b.clone())).unwrap();
        let ev = ConnEvent::State {
            state: ConnState::Connected,
            hop: None,
            reason: None,
        };
        hub.emit(&ev);
        hub.emit(&ev);
        assert_eq!(a.load(Ordering::SeqCst), 2);
        assert_eq!(
            b.load(Ordering::SeqCst),
            1,
            "dead channel dropped after first failure"
        );
        for _ in 1..MAX_SUBSCRIBERS {
            hub.subscribe(channel(true, a.clone())).unwrap();
        }
        assert!(hub.subscribe(channel(true, a)).is_err());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn panes_are_owner_scoped_and_removed_on_close() {
        let reg = Arc::new(Registry::default());
        let spec = crate::local_pty::ShellSpec {
            name: "sh".into(),
            program: "/bin/sh".into(),
            args: vec![],
        };
        if !spec.program.is_file() {
            return;
        }
        let (io, out) = crate::local_pty::spawn(&spec, 80, 24).unwrap();
        let pane = reg.insert_pane("main", PaneIo::Local(io)).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let data = Channel::new(move |b| {
            if let InvokeResponseBody::Raw(v) = b {
                let _ = tx.send(v);
            }
            Ok(())
        });
        reg.spawn_local_pump(pane.id, out, data);
        assert!(!pane.is_remote());
        assert_eq!(
            reg.pane("other", &pane.id).err().map(|e| e.code),
            Some(ErrorCode::NotFound)
        );
        assert!(reg.conn("main", &pane.id).is_err());
        reg.close_pane("main", &pane.id).await.unwrap();
        assert!(reg.pane("main", &pane.id).is_err());
        assert!(reg.close_pane("main", &pane.id).await.is_err());
        // Pump finishes with the zero-length end marker.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(v)) if v.is_empty() => break,
                Ok(Some(_)) => continue,
                other => panic!("pane did not end: {other:?}"),
            }
        }
        assert_eq!(reg.counts(), (0, 0));
    }
}
