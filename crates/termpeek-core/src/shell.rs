//! Interactive PTY shells (docs/design.md, "Terminal and tabs").
//!
//! [`Connection::open_shell`](crate::Connection::open_shell) returns a
//! [`Shell`] (input side: write, resize, close) and a [`ShellOutput`]
//! (output side: a stream of [`ShellEvent`]s). Output passes through an
//! [`Osc7Parser`] that only observes; bytes are forwarded unchanged, except
//! that the echo of the folder-tracking setup line is left out ([`SetupEcho`]).
//!
//! # Flow control (why terminal output can be skipped)
//!
//! russh 0.66 grants the server more window as soon as data *arrives*, not
//! when it is consumed, and its connection loop `await`s on each channel's
//! internal queue. A channel whose reader stops therefore stalls the whole
//! connection: every other shell, the SFTP channel, all port forwards and
//! even keepalive replies. With SFTP and forwards sharing the connection, a
//! frozen or slow terminal view (a webview that stopped draining, `cat` of a
//! huge log) must not do that.
//!
//! Options considered:
//! 1. A second SSH connection for bulk SFTP. Rejected: it doubles logins,
//!    which means a second MFA / keyboard-interactive round for many users,
//!    and it would not protect port forwards or other shells at all.
//! 2. Real per-channel backpressure (delay the window adjust until the
//!    consumer catches up). Not possible without patching russh.
//! 3. **Chosen:** the pump task always drains the SSH channel immediately
//!    into a per-shell buffer capped at [`OUTPUT_BUFFER_CAP`] (8 MiB, far
//!    more than any terminal can show). If the consumer falls further behind,
//!    the *oldest* output is dropped and the consumer receives an in-band,
//!    visible marker ([`skipped_marker`]) saying how many bytes were skipped.
//!    Terminal output is a view, so losing the middle of a flood is
//!    acceptable; freezing transfers is not. Memory stays bounded, the
//!    connection never stalls on a terminal, and the [`ShellOutput`] API is
//!    unchanged (the marker arrives as ordinary [`ShellEvent::Data`]).
//!    Port forwards cannot drop bytes, so they use a capped buffer that
//!    closes the one forwarded TCP connection instead (see `forward.rs`);
//!    SFTP replies are matched to bounded in-flight requests and never block.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, ChannelWriteHalf};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::cwd::{shell_integration_line, CwdChange, Osc7Parser, SetupEcho, ShellKind};
use crate::error::{Error, Result};
use crate::x11::{X11Request, X11State, X11Status, AUTH_PROTOCOL};

/// Terminal type requested for every shell.
pub const TERM: &str = "xterm-256color";
/// Chunks buffered before the shell's start reply (early output bound).
pub const OUTPUT_QUEUE: usize = 64;
/// Terminal output buffered for a slow consumer before the oldest output is
/// dropped (see the module docs).
pub const OUTPUT_BUFFER_CAP: usize = 8 * 1024 * 1024;
/// Undelivered cwd events kept; older ones are superseded anyway.
const MAX_PENDING_CWD: usize = 16;
/// Folder tracking: the shell counts as waiting at its prompt after this much silence.
const PROMPT_QUIET: Duration = Duration::from_millis(200);
/// Folder tracking: longest wait for the prompt, and then for the setup line to finish.
const SETUP_WAIT: Duration = Duration::from_secs(3);
/// Upper bound for cols/rows accepted from the UI.
pub const MAX_DIMENSION: u16 = 2000;

/// How the remote process ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitStatus {
    Code(u32),
    Signal {
        name: String,
        core_dumped: bool,
    },
    /// The channel closed without an exit status (e.g. connection lost).
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    /// Raw terminal output.
    Data(Vec<u8>),
    /// The shell reported a new working directory via OSC 7.
    Cwd(CwdChange),
    /// Final event; the stream ends after it.
    Exit(ExitStatus),
}

/// The visible, in-band notice inserted where output was dropped.
pub fn skipped_marker(bytes: u64) -> Vec<u8> {
    format!(
        "\r\n\x1b[0m\x1b[7m[termpeek: {bytes} bytes of output skipped; the terminal was not keeping up]\x1b[0m\r\n"
    )
    .into_bytes()
}

#[derive(Default)]
struct OutputState {
    events: VecDeque<ShellEvent>,
    data_bytes: usize,
    /// Dropped bytes not yet announced to the consumer.
    skipped_pending: u64,
    skipped_total: u64,
    /// A cwd event dropped with old output, re-delivered after the marker.
    dropped_cwd: Option<CwdChange>,
    finished: bool,
    consumer_gone: bool,
}

struct OutputBuf {
    state: Mutex<OutputState>,
    notify: Notify,
    cap: usize,
}

impl OutputBuf {
    fn new(cap: usize) -> Self {
        Self {
            state: Mutex::new(OutputState::default()),
            notify: Notify::new(),
            cap,
        }
    }

    /// Queue an event, dropping the oldest output beyond the cap. Returns
    /// false once the consumer is gone (the pump then stops).
    fn push(&self, ev: ShellEvent) -> bool {
        let Ok(mut st) = self.state.lock() else {
            return false;
        };
        if st.consumer_gone {
            return false;
        }
        match &ev {
            ShellEvent::Data(d) => st.data_bytes += d.len(),
            ShellEvent::Cwd(_) => {
                let cwds = st
                    .events
                    .iter()
                    .filter(|e| matches!(e, ShellEvent::Cwd(_)))
                    .count();
                if cwds >= MAX_PENDING_CWD {
                    if let Some(i) = st
                        .events
                        .iter()
                        .position(|e| matches!(e, ShellEvent::Cwd(_)))
                    {
                        st.events.remove(i);
                    }
                }
            }
            ShellEvent::Exit(_) => st.finished = true,
        }
        st.events.push_back(ev);
        while st.data_bytes > self.cap {
            match st.events.pop_front() {
                Some(ShellEvent::Data(d)) => {
                    st.data_bytes -= d.len();
                    st.skipped_pending += d.len() as u64;
                    st.skipped_total += d.len() as u64;
                }
                Some(ShellEvent::Cwd(c)) => st.dropped_cwd = Some(c),
                Some(e @ ShellEvent::Exit(_)) => {
                    // Cannot happen (Exit is last), but never lose it.
                    st.events.push_front(e);
                    break;
                }
                None => break,
            }
        }
        drop(st);
        self.notify.notify_one();
        true
    }

    fn finish(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.finished = true;
        }
        self.notify.notify_one();
    }

    fn consumer_gone(&self) -> bool {
        self.state.lock().map(|s| s.consumer_gone).unwrap_or(true)
    }
}

/// Output side of a shell.
pub struct ShellOutput {
    buf: Arc<OutputBuf>,
}

impl std::fmt::Debug for ShellOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellOutput")
            .field("skipped_bytes", &self.skipped_bytes())
            .finish_non_exhaustive()
    }
}

impl ShellOutput {
    /// Next event, or `None` after [`ShellEvent::Exit`] has been delivered.
    /// If output had to be dropped because this consumer fell more than
    /// [`OUTPUT_BUFFER_CAP`] behind, a [`skipped_marker`] arrives as `Data`
    /// at the point of the gap.
    pub async fn recv(&mut self) -> Option<ShellEvent> {
        loop {
            {
                let Ok(mut st) = self.buf.state.lock() else {
                    return None;
                };
                if st.skipped_pending > 0 {
                    let n = std::mem::take(&mut st.skipped_pending);
                    return Some(ShellEvent::Data(skipped_marker(n)));
                }
                if let Some(c) = st.dropped_cwd.take() {
                    return Some(ShellEvent::Cwd(c));
                }
                if let Some(ev) = st.events.pop_front() {
                    if let ShellEvent::Data(d) = &ev {
                        st.data_bytes -= d.len();
                    }
                    return Some(ev);
                }
                if st.finished {
                    return None;
                }
            }
            self.buf.notify.notified().await;
        }
    }

    /// Total bytes of output dropped so far because the consumer lagged.
    pub fn skipped_bytes(&self) -> u64 {
        self.buf.state.lock().map(|s| s.skipped_total).unwrap_or(0)
    }
}

impl Drop for ShellOutput {
    fn drop(&mut self) {
        if let Ok(mut st) = self.buf.state.lock() {
            st.consumer_gone = true;
            st.events.clear();
        }
    }
}

/// Shared by [`Shell`] and its pump while folder tracking is being set up.
#[derive(Default)]
struct Setup {
    echo: SetupEcho,
    deadline: Option<Instant>,
    last_output: Option<Instant>,
}

/// Input side of a shell. Dropping it does not close the channel; call
/// [`Shell::close`].
pub struct Shell {
    writer: ChannelWriteHalf<Msg>,
    setup: Arc<Mutex<Setup>>,
    x11: Option<X11Status>,
}

impl std::fmt::Debug for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shell")
            .field("channel", &self.writer.id())
            .finish()
    }
}

fn check_dims(cols: u16, rows: u16) -> Result<()> {
    if cols == 0 || rows == 0 || cols > MAX_DIMENSION || rows > MAX_DIMENSION {
        return Err(Error::InvalidInput(format!(
            "terminal size {cols}x{rows} out of range"
        )));
    }
    Ok(())
}

impl Shell {
    /// How the X11 request went; `None` if the connection has X11 off.
    pub fn x11_status(&self) -> Option<X11Status> {
        self.x11
    }

    /// Send keystrokes / pasted text.
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        self.writer
            .data_bytes(data.to_vec())
            .await
            .map_err(Error::from)
    }

    /// Installs the prompt hook that reports the working directory, without
    /// showing the command. Waits for the shell to be at its prompt first.
    pub async fn enable_folder_tracking(&self, kind: ShellKind) -> Result<()> {
        let give_up = Instant::now() + SETUP_WAIT;
        while Instant::now() < give_up {
            let last = self.setup.lock().ok().and_then(|s| s.last_output);
            if last.is_some_and(|t| t.elapsed() >= PROMPT_QUIET) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if let Ok(mut s) = self.setup.lock() {
            s.echo.begin();
            s.deadline = Some(Instant::now() + SETUP_WAIT);
        }
        self.write(shell_integration_line(kind).as_bytes()).await
    }

    /// Send `window-change`.
    pub async fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        check_dims(cols, rows)?;
        self.writer
            .window_change(u32::from(cols), u32::from(rows), 0, 0)
            .await
            .map_err(Error::from)
    }

    /// Send EOF and close the channel.
    pub async fn close(&self) -> Result<()> {
        let _ = self.writer.eof().await;
        self.writer.close().await.map_err(Error::from)
    }
}

/// Wait for the reply to a `want_reply` request, keeping any data that
/// arrives first.
pub(crate) async fn wait_reply(ch: &mut Channel<Msg>, early: &mut Vec<ChannelMsg>) -> Result<bool> {
    loop {
        match ch.wait().await {
            Some(ChannelMsg::Success) => return Ok(true),
            Some(ChannelMsg::Failure) => return Ok(false),
            Some(ChannelMsg::Close) | None => {
                return Err(Error::Network(
                    "channel closed while opening the shell".into(),
                ))
            }
            Some(other) => {
                if early.len() >= OUTPUT_QUEUE {
                    return Err(Error::Network(
                        "server sent too much before replying".into(),
                    ));
                }
                early.push(other);
            }
        }
    }
}

pub(crate) async fn start(
    mut ch: Channel<Msg>,
    cols: u16,
    rows: u16,
    x11: &Arc<X11State>,
) -> Result<(Shell, ShellOutput)> {
    check_dims(cols, rows)?;
    let mut early = Vec::new();
    ch.request_pty(true, TERM, u32::from(cols), u32::from(rows), 0, 0, &[])
        .await?;
    // Look for the local X server while the server allocates the terminal.
    let (pty, screen) = tokio::join!(wait_reply(&mut ch, &mut early), x11.probe());
    if !pty? {
        let _ = ch.close().await;
        return Err(Error::Unsupported(
            "the server refused to allocate a terminal".into(),
        ));
    }
    let mut x11_request: Option<X11Request> = None;
    let x11_status = match screen {
        _ if !x11.enabled() => None,
        None => Some(X11Status::NoServer),
        Some(screen) => {
            let (mut req, fake_cookie) = x11.begin()?;
            ch.request_x11(true, false, AUTH_PROTOCOL, fake_cookie, screen)
                .await?;
            if wait_reply(&mut ch, &mut early).await? {
                req.activate();
                x11_request = Some(req);
                Some(X11Status::Active)
            } else {
                Some(X11Status::Refused)
            }
        }
    };
    ch.request_shell(true).await?;
    if !wait_reply(&mut ch, &mut early).await? {
        let _ = ch.close().await;
        return Err(Error::PermissionDenied(
            "the server refused to start a shell".into(),
        ));
    }
    let (read, writer) = ch.split();
    let buf = Arc::new(OutputBuf::new(OUTPUT_BUFFER_CAP));
    let setup = Arc::new(Mutex::new(Setup::default()));
    tokio::spawn(pump(read, early, buf.clone(), x11_request, setup.clone()));
    Ok((
        Shell {
            writer,
            setup,
            x11: x11_status,
        },
        ShellOutput { buf },
    ))
}

/// Stops holding output for the setup line. False once the consumer is gone.
fn flush_setup(setup: &Mutex<Setup>, buf: &OutputBuf) -> bool {
    let held = match setup.lock() {
        Ok(mut s) => {
            s.deadline = None;
            s.echo.abandon()
        }
        Err(_) => Vec::new(),
    };
    held.is_empty() || buf.push(ShellEvent::Data(held))
}

/// Drains the SSH channel as fast as it delivers, never waiting on the
/// consumer (see the module docs on flow control). Holds the shell's X11
/// request, so X11 is withdrawn when the shell ends.
async fn pump(
    mut read: russh::ChannelReadHalf,
    early: Vec<ChannelMsg>,
    buf: Arc<OutputBuf>,
    x11: Option<X11Request>,
    setup: Arc<Mutex<Setup>>,
) {
    let mut parser = Osc7Parser::new();
    let mut status = ExitStatus::Unknown;
    let mut queue = early.into_iter();
    loop {
        if buf.consumer_gone() {
            // Dropping the read half makes russh discard further data for
            // this channel instead of blocking on it.
            return;
        }
        let msg = match queue.next() {
            Some(m) => Some(m),
            None => match setup.lock().ok().and_then(|s| s.deadline) {
                None => read.wait().await,
                Some(at) => match tokio::time::timeout_at(at, read.wait()).await {
                    Ok(m) => m,
                    Err(_) => {
                        // The setup line never finished: show what was held.
                        if !flush_setup(&setup, &buf) {
                            return;
                        }
                        continue;
                    }
                },
            },
        };
        let Some(msg) = msg else { break };
        match msg {
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                let changes = parser.feed(&data);
                let shown = match setup.lock() {
                    Ok(mut s) => {
                        s.last_output = Some(Instant::now());
                        let shown = s.echo.feed(&data);
                        if !s.echo.active() {
                            s.deadline = None;
                        }
                        shown
                    }
                    Err(_) => data.to_vec(),
                };
                if !shown.is_empty() && !buf.push(ShellEvent::Data(shown)) {
                    return;
                }
                for c in changes {
                    if !buf.push(ShellEvent::Cwd(c)) {
                        return;
                    }
                }
            }
            ChannelMsg::ExitStatus { exit_status } => status = ExitStatus::Code(exit_status),
            ChannelMsg::ExitSignal {
                signal_name,
                core_dumped,
                ..
            } => {
                status = ExitStatus::Signal {
                    name: format!("{signal_name:?}"),
                    core_dumped,
                }
            }
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    flush_setup(&setup, &buf);
    // Before the exit event, so its receiver sees the X11 state without us.
    drop(x11);
    if !buf.push(ShellEvent::Exit(status)) {
        buf.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(n: usize, b: u8) -> ShellEvent {
        ShellEvent::Data(vec![b; n])
    }

    #[tokio::test]
    async fn slow_consumer_gets_marker_and_newest_output() {
        let buf = Arc::new(OutputBuf::new(100));
        let mut out = ShellOutput { buf: buf.clone() };
        assert!(buf.push(data(60, b'a')));
        assert!(buf.push(ShellEvent::Cwd(CwdChange {
            host: "h".into(),
            path: "/old".into()
        })));
        assert!(buf.push(data(60, b'b')));
        assert!(buf.push(data(60, b'c')));
        assert!(buf.push(ShellEvent::Exit(ExitStatus::Code(0))));
        // 'a' and 'b' were dropped (cap 100), the marker says so first.
        match out.recv().await {
            Some(ShellEvent::Data(d)) => {
                assert_eq!(d, skipped_marker(120));
                assert!(String::from_utf8_lossy(&d).contains("120 bytes of output skipped"));
            }
            other => panic!("{other:?}"),
        }
        // The cwd event dropped with old output is still delivered.
        assert!(matches!(out.recv().await, Some(ShellEvent::Cwd(c)) if c.path == "/old"));
        assert_eq!(out.recv().await, Some(data(60, b'c')));
        assert_eq!(
            out.recv().await,
            Some(ShellEvent::Exit(ExitStatus::Code(0)))
        );
        assert_eq!(out.recv().await, None);
        assert_eq!(out.skipped_bytes(), 120);
    }

    #[tokio::test]
    async fn push_fails_after_consumer_dropped() {
        let buf = Arc::new(OutputBuf::new(100));
        let out = ShellOutput { buf: buf.clone() };
        assert!(buf.push(data(1, b'x')));
        drop(out);
        assert!(!buf.push(data(1, b'x')));
        assert!(buf.consumer_gone());
    }

    #[tokio::test]
    async fn recv_waits_for_data() {
        let buf = Arc::new(OutputBuf::new(100));
        let mut out = ShellOutput { buf: buf.clone() };
        let b2 = buf.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            b2.push(data(3, b'z'));
        });
        assert_eq!(out.recv().await, Some(data(3, b'z')));
    }

    #[test]
    fn dims_bounds() {
        assert!(check_dims(80, 24).is_ok());
        assert!(check_dims(0, 24).is_err());
        assert!(check_dims(80, 0).is_err());
        assert!(check_dims(MAX_DIMENSION + 1, 24).is_err());
    }
}
