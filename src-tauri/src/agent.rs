//! AI agent control (off by default): an agent opens terminals in Termpeek and
//! types in them, where the user watches and can stop it.
//!
//! The agent talks MCP to `termpeek-app mcp` ([`crate::mcp`]), which passes each
//! tool call on through a Unix socket in the user-only config folder. There is
//! no network port. An agent
//!   - only reaches terminals it opened itself, as tabs the user sees;
//!   - never gets a password, key or credential id: Termpeek connects, and any
//!     question (host key, password) goes to the user;
//!   - is asked for by the user on first use of each server, unless they turned
//!     that off;
//!   - loses a terminal the moment the user presses Stop.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::ipc::Channel;
use tauri::{State, Window};
use uuid::Uuid;

use crate::app::AppCore;
use crate::ipc::validate as v;
use crate::ipc::{AppError, AppResult};
use crate::registry::{lock, PaneEntry, PaneIo, PaneTap};
use crate::termtext::TermText;

pub const SOCKET: &str = "agent.sock";
/// One request line, and the text of one answer.
pub const MAX_REQUEST: usize = 64 * 1024;
const MAX_ANSWER: usize = 60 * 1024;
const MAX_LINES: usize = 5000;
const MAX_LINES_BYTES: usize = 1024 * 1024;
const MAX_TERMINALS: usize = 16;
/// Time for the user to answer, and for the server to connect.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const DEFAULT_RUN: u64 = 60;
const MAX_RUN: u64 = 600;
/// Silence after which a prompt-like last line means the command is done.
const QUIET: Duration = Duration::from_millis(350);
const POLL: Duration = Duration::from_millis(60);

// ---------------------------------------------------------------- what an agent reads

/// The text of one terminal, from the moment it was handed to an agent.
pub struct AgentScreen {
    text: TermText,
    lines: VecDeque<String>,
    bytes: usize,
    /// Lines ever finished; `lines` holds the last of them.
    total: usize,
    last_output: Instant,
}

impl AgentScreen {
    /// `prompt` is the line the cursor is in now.
    pub fn new(cols: u16, prompt: &str) -> Self {
        let mut text = TermText::new(cols);
        text.feed(prompt.as_bytes(), &mut |_| {});
        Self {
            text,
            lines: VecDeque::new(),
            bytes: 0,
            total: 0,
            last_output: Instant::now(),
        }
    }

    pub fn resize(&mut self, cols: u16) {
        self.text.resize(cols);
    }

    pub fn output(&mut self, data: &[u8]) {
        let mut done = Vec::new();
        self.text.feed(data, &mut |l| done.push(l));
        self.last_output = Instant::now();
        for l in done {
            self.bytes += l.len();
            self.total += 1;
            self.lines.push_back(l);
            while self.lines.len() > MAX_LINES || self.bytes > MAX_LINES_BYTES {
                match self.lines.pop_front() {
                    Some(old) => self.bytes -= old.len(),
                    None => break,
                }
            }
        }
    }

    /// Lines finished after line number `from`, then the unfinished one.
    fn since(&self, from: usize) -> Vec<String> {
        let first = self.total - self.lines.len();
        let mut out: Vec<String> = self
            .lines
            .iter()
            .skip(from.saturating_sub(first))
            .cloned()
            .collect();
        out.push(self.text.current());
        out
    }

    fn at_prompt(&self, before: Option<&str>) -> bool {
        let cur = self.text.current();
        !self.text.full_screen()
            && self.last_output.elapsed() >= QUIET
            && !cur.is_empty()
            && (before == Some(cur.as_str()) || looks_like_prompt(&cur))
    }
}

fn looks_like_prompt(line: &str) -> bool {
    line.ends_with(['$', '#', '%', '>', '❯', '➜', 'λ', '»', '›']) && !line.ends_with("100%")
}

/// The last part that fits, on whole lines.
fn tail(lines: &[String]) -> String {
    let mut size = 0;
    let mut from = lines.len();
    while from > 0 && size + lines[from - 1].len() < MAX_ANSWER {
        from -= 1;
        size += lines[from].len() + 1;
    }
    let text = lines[from..].join("\n");
    if from > 0 {
        format!("[{from} earlier lines left out]\n{text}")
    } else {
        text
    }
}

// ---------------------------------------------------------------- the user's side

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentEvent {
    /// Ask the user if needed, connect, open a tab, then `agent_reply`.
    Open {
        request_id: String,
        agent: String,
        session_id: String,
    },
    /// What the agent typed, for the log.
    Typed {
        pane_id: String,
        agent: String,
        text: String,
    },
    Close {
        pane_id: String,
    },
    /// The agent no longer waits for this `Open`: withdraw the question.
    Cancel {
        request_id: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    /// False where this is not built yet (Windows).
    pub available: bool,
    pub running: bool,
    pub problem: Option<String>,
    /// Program to register as an MCP server, with the argument `mcp`.
    pub program: String,
}

struct Terminal {
    owner: String,
    client: String,
    server: String,
    /// A `run_command` is going on.
    busy: bool,
    /// The agent typed something that may still be running.
    typed: bool,
}

const STOPPED: &str = "The user stopped you in this terminal. Ask them before going on.";

/// A terminal an agent may use right now.
type Held = (Uuid, Arc<PaneEntry>, Arc<Mutex<PaneTap>>);
type OpenReply = Result<Uuid, String>;

pub struct AgentHub {
    path: PathBuf,
    ui: Mutex<Option<(String, Channel<AgentEvent>)>>,
    waiting: Mutex<HashMap<Uuid, tokio::sync::oneshot::Sender<OpenReply>>>,
    terminals: Mutex<HashMap<Uuid, Terminal>>,
    listener: Mutex<Listener>,
}

#[derive(Default)]
struct Listener {
    task: Option<tauri::async_runtime::JoinHandle<()>>,
    problem: Option<String>,
}

/// One tool call, as the bridge sends it.
#[derive(Serialize, Deserialize)]
pub struct Request {
    /// Random per bridge process: tells agents apart.
    pub client: String,
    pub name: String,
    pub tool: String,
    pub args: Value,
}

#[derive(Serialize, Deserialize)]
pub struct Answer {
    pub ok: bool,
    pub text: String,
}

/// Agent names come from the agent; shown in the window.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
        .take(40)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() {
        "AI agent".into()
    } else {
        s
    }
}

impl AgentHub {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            path: config_dir.join(SOCKET),
            ui: Mutex::default(),
            waiting: Mutex::default(),
            terminals: Mutex::default(),
            listener: Mutex::default(),
        }
    }

    /// Starts or stops listening. Switching off also takes every terminal back.
    pub fn sync(self: &Arc<Self>, core: &Arc<AppCore>, enabled: bool) {
        let mut l = lock(&self.listener);
        if !enabled {
            if let Some(t) = l.task.take() {
                t.abort();
                let _ = std::fs::remove_file(&self.path);
            }
            l.problem = None;
            drop(l);
            let running = self.revoke(core, None);
            tauri::async_runtime::spawn(interrupt(running));
            return;
        }
        if l.task.is_some() {
            return;
        }
        match serve(self.clone(), core.clone(), &self.path) {
            Ok(task) => {
                *l = Listener {
                    task: Some(task),
                    problem: None,
                }
            }
            Err(e) => {
                log::warn!("agent control not started: {e}");
                l.problem = Some(e);
            }
        }
    }

    /// Program ends.
    pub fn stop(&self) {
        if let Some(t) = lock(&self.listener).task.take() {
            t.abort();
            let _ = std::fs::remove_file(&self.path);
        }
    }

    pub fn info(&self) -> AgentInfo {
        let l = lock(&self.listener);
        AgentInfo {
            available: cfg!(unix),
            running: l.task.is_some(),
            problem: l.problem.clone(),
            program: program(),
        }
    }

    pub fn subscribe(&self, owner: &str, ch: Channel<AgentEvent>) {
        *lock(&self.ui) = Some((owner.to_string(), ch));
    }

    pub fn forget_owner(&self, owner: &str) {
        let mut ui = lock(&self.ui);
        if ui.as_ref().is_some_and(|(o, _)| o == owner) {
            *ui = None;
            lock(&self.waiting).clear();
        }
        lock(&self.terminals).retain(|_, t| t.owner != owner);
    }

    fn emit(&self, ev: AgentEvent) -> Option<String> {
        let ui = lock(&self.ui);
        let (owner, ch) = ui.as_ref()?;
        ch.send(ev).ok().map(|()| owner.clone())
    }

    /// Takes one terminal back from its agent, or all of them. Returns those in
    /// which something the agent started may still be running.
    pub fn revoke(&self, core: &AppCore, pane: Option<Uuid>) -> Vec<Arc<PaneEntry>> {
        let taken: Vec<(Uuid, Terminal)> = {
            let mut t = lock(&self.terminals);
            let ids: Vec<Uuid> = t
                .keys()
                .filter(|k| pane.is_none_or(|p| p == **k))
                .copied()
                .collect();
            ids.into_iter()
                .filter_map(|id| t.remove(&id).map(|x| (id, x)))
                .collect()
        };
        taken
            .into_iter()
            .filter_map(|(id, t)| {
                let entry = core.registry.pane(&t.owner, &id).ok()?;
                let screen = match &entry.io {
                    PaneIo::Remote { tap, .. } => lock(tap).agent.take(),
                    PaneIo::Local(_) => None,
                };
                let idle = screen.is_some_and(|s| s.at_prompt(None));
                (t.typed && !idle).then_some(entry)
            })
            .collect()
    }

    fn held_by_agent(&self, id: &Uuid) -> bool {
        lock(&self.terminals).contains_key(id)
    }

    /// Forgets terminals that were closed in the window or lost their connection.
    fn drop_closed(&self, core: &AppCore) {
        lock(&self.terminals).retain(|id, t| core.registry.pane(&t.owner, id).is_ok());
    }

    pub fn reply(&self, request: &Uuid, answer: OpenReply) -> AppResult<()> {
        let tx = lock(&self.waiting)
            .remove(request)
            .ok_or_else(|| AppError::not_found("agent request"))?;
        let _ = tx.send(answer);
        Ok(())
    }

    /// The terminal, if this agent may use it and it is still open.
    fn terminal(&self, core: &AppCore, client: &str, args: &Value) -> Result<Held, String> {
        const GONE: &str = "This terminal is not available: it was closed, or the user took it back. Do not reopen it without asking the user.";
        let id = Uuid::parse_str(text(args, "terminal")?).map_err(|_| GONE)?;
        let owner = lock(&self.terminals)
            .get(&id)
            .filter(|t| t.client == client)
            .map(|t| t.owner.clone())
            .ok_or(GONE)?;
        let Ok(pane) = core.registry.pane(&owner, &id) else {
            lock(&self.terminals).remove(&id);
            return Err(GONE.into());
        };
        let PaneIo::Remote { tap, .. } = &pane.io else {
            return Err(GONE.into());
        };
        let tap = tap.clone();
        Ok((id, pane, tap))
    }

    pub async fn call(self: &Arc<Self>, core: &Arc<AppCore>, r: Request) -> Answer {
        let name = clean_name(&r.name);
        let out = match r.tool.as_str() {
            "list_servers" => list_servers(core),
            "open_terminal" => self.open(core, &r.client, &name, &r.args).await,
            "run_command" => self.run(core, &r.client, &name, &r.args).await,
            "send_keys" => self.keys(core, &r.client, &name, &r.args).await,
            "read_terminal" => self.read(core, &r.client, &r.args),
            "list_terminals" => {
                self.drop_closed(core);
                Ok(self.list(&r.client))
            }
            "close_terminal" => self.close(core, &r.client, &r.args),
            _ => Err("There is no such tool.".to_string()),
        };
        match out {
            Ok(text) => Answer { ok: true, text },
            Err(text) => Answer { ok: false, text },
        }
    }

    async fn open(
        &self,
        core: &Arc<AppCore>,
        client: &str,
        name: &str,
        args: &Value,
    ) -> Result<String, String> {
        let session = find_server(core, text(args, "server")?)?;
        self.drop_closed(core);
        let id = Uuid::new_v4();
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            // Requests still being answered count too.
            let mut waiting = lock(&self.waiting);
            if lock(&self.terminals).len() + waiting.len() >= MAX_TERMINALS {
                return Err("Too many terminals are open. Close one first.".into());
            }
            waiting.insert(id, tx);
        }
        let _waiting = Waiting { hub: self, id };
        let owner = self.emit(AgentEvent::Open {
            request_id: id.to_string(),
            agent: name.into(),
            session_id: session.id.clone(),
        });
        let Some(owner) = owner else {
            return Err("The Termpeek window is not ready.".into());
        };
        let answer = tokio::time::timeout(OPEN_TIMEOUT, rx).await;
        let pane = match answer {
            Ok(Ok(a)) => a?,
            _ => return Err("The user did not answer.".into()),
        };
        let gone = || "The terminal closed again.".to_string();
        let entry = core.registry.pane(&owner, &pane).map_err(|_| gone())?;
        let PaneIo::Remote { tap, .. } = &entry.io else {
            return Err(gone());
        };
        lock(tap).hand_to_agent();
        lock(&self.terminals).insert(
            pane,
            Terminal {
                owner,
                client: client.into(),
                server: session.name.clone(),
                busy: false,
                typed: false,
            },
        );
        Ok(format!(
            "Opened a terminal on {}. The user sees everything in it.\nterminal: {pane}",
            session.name
        ))
    }

    fn list(&self, client: &str) -> String {
        let t = lock(&self.terminals);
        let mine: Vec<String> = t
            .iter()
            .filter(|(_, t)| t.client == client)
            .map(|(id, t)| format!("{id}  {}", t.server))
            .collect();
        if mine.is_empty() {
            "You have no open terminals.".into()
        } else {
            mine.join("\n")
        }
    }

    fn close(&self, core: &AppCore, client: &str, args: &Value) -> Result<String, String> {
        let (id, ..) = self.terminal(core, client, args)?;
        lock(&self.terminals).remove(&id);
        self.emit(AgentEvent::Close {
            pane_id: id.to_string(),
        });
        Ok("Closed.".into())
    }

    fn read(&self, core: &AppCore, client: &str, args: &Value) -> Result<String, String> {
        let (_, _, tap) = self.terminal(core, client, args)?;
        let n = number(args, "lines", 100, MAX_LINES as u64)? as usize;
        let tap = lock(&tap);
        let s = tap.agent.as_ref().ok_or("Nothing to read.")?;
        let lines = s.since(s.total.saturating_sub(n));
        let mut out = tail(&lines);
        if s.text.full_screen() {
            out.push_str("\n[A full-screen program is running; its screen cannot be read. Leave it with send_keys.]");
        }
        Ok(out)
    }

    async fn type_in(
        &self,
        id: Uuid,
        pane: &PaneEntry,
        name: &str,
        shown: &str,
        data: &[u8],
    ) -> Result<(), String> {
        let PaneIo::Remote { shell, .. } = &pane.io else {
            return Err("This terminal is not available.".into());
        };
        // The user may have pressed Stop while the agent waited for a prompt.
        match lock(&self.terminals).get_mut(&id) {
            Some(t) => t.typed = true,
            None => return Err(STOPPED.into()),
        }
        let visible = self.emit(AgentEvent::Typed {
            pane_id: id.to_string(),
            agent: name.into(),
            text: shown.into(),
        });
        // Nothing is typed where nobody can see it.
        if visible.is_none() {
            return Err("The Termpeek window is not ready.".into());
        }
        shell
            .write(data)
            .await
            .map_err(|e| AppError::from(e).message)?;
        if !self.held_by_agent(&id) {
            // Stop came while this was being sent.
            let _ = shell.write(b"\x03").await;
            return Err(STOPPED.into());
        }
        Ok(())
    }

    async fn keys(
        &self,
        core: &AppCore,
        client: &str,
        name: &str,
        args: &Value,
    ) -> Result<String, String> {
        let (id, pane, tap) = self.terminal(core, client, args)?;
        let typed = args.get("text").and_then(Value::as_str).unwrap_or_default();
        if typed.len() > 8192 || typed.chars().any(|c| c.is_control() && c != '\t') {
            return Err(
                "text: one line, without control characters. Use keys for Enter and the like."
                    .into(),
            );
        }
        let mut data = typed.as_bytes().to_vec();
        let mut shown = typed.to_string();
        for k in args
            .get("keys")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(50)
        {
            let k = k.as_str().unwrap_or_default();
            data.extend_from_slice(&key(k).ok_or_else(|| format!("Unknown key {k:?}. Known: enter, tab, escape, backspace, delete, space, up, down, left, right, home, end, pageup, pagedown, ctrl+a to ctrl+z."))?);
            shown.push_str(&format!("<{}>", k.to_lowercase()));
        }
        if data.is_empty() {
            return Err("Give text, keys or both.".into());
        }
        let from = lock(&tap).agent.as_ref().map_or(0, |s| s.total);
        self.type_in(id, &pane, name, &shown, &data).await?;
        // Long enough for the program to answer, so the reply is useful.
        tokio::time::sleep(Duration::from_millis(500)).await;
        if !self.held_by_agent(&id) {
            return Err(STOPPED.into());
        }
        let tap = lock(&tap);
        Ok(tap
            .agent
            .as_ref()
            .map(|s| tail(&s.since(from)))
            .unwrap_or_default())
    }

    async fn run(
        &self,
        core: &AppCore,
        client: &str,
        name: &str,
        args: &Value,
    ) -> Result<String, String> {
        let (id, pane, tap) = self.terminal(core, client, args)?;
        let command = text(args, "command")?;
        if command.len() > 8192 || command.chars().any(|c| c.is_control() && c != '\t') {
            return Err(
                "command: one line, without control characters. Join several with && or ;.".into(),
            );
        }
        let limit = Duration::from_secs(number(args, "timeout_seconds", DEFAULT_RUN, MAX_RUN)?);
        {
            let mut t = lock(&self.terminals);
            match t.get_mut(&id) {
                Some(t) if t.busy => {
                    return Err("A command is already running in this terminal.".into())
                }
                Some(t) => t.busy = true,
                None => return Err(STOPPED.into()),
            }
        }
        let _done = Busy { hub: self, id };
        let start = Instant::now();
        // A new shell may still be printing its greeting.
        let (before, from) = loop {
            if !self.held_by_agent(&id) {
                return Err(STOPPED.into());
            }
            {
                let tap = lock(&tap);
                let s = tap.agent.as_ref().ok_or("Nothing to read.")?;
                // An unusual prompt is still a prompt if nothing moves for a while.
                let still =
                    s.last_output.elapsed() > Duration::from_secs(3) && !s.text.full_screen();
                if s.at_prompt(None) || still {
                    break (s.text.current(), s.total);
                }
            }
            if start.elapsed() > Duration::from_secs(10) {
                return Err("The terminal is busy with another program. Look with read_terminal, or press ctrl+c with send_keys.".into());
            }
            tokio::time::sleep(POLL).await;
        };
        self.type_in(id, &pane, name, command, format!("{command}\r").as_bytes())
            .await?;
        let sent = Instant::now();
        loop {
            tokio::time::sleep(POLL).await;
            if !self.held_by_agent(&id) {
                return Err(STOPPED.into());
            }
            let ended = core.registry.pane(&self.owner_of(&id), &id).is_err();
            let tap = lock(&tap);
            let Some(s) = tap.agent.as_ref() else {
                return Err("The terminal closed.".into());
            };
            let finished = s.total > from
                && s.at_prompt(Some(&before).filter(|b| !b.is_empty()).map(String::as_str));
            if !finished && !ended && sent.elapsed() < limit {
                continue;
            }
            let mut lines = s.since(from);
            if finished {
                lines.pop(); // the next prompt
                if let Some(t) = lock(&self.terminals).get_mut(&id) {
                    t.typed = false;
                }
            }
            // The first line is the prompt with the command itself.
            if lines
                .first()
                .is_some_and(|l| l.ends_with(command.trim_end()))
            {
                lines.remove(0);
            }
            let out = tail(&lines);
            return Ok(if ended {
                format!("{out}\n[The terminal closed.]")
            } else if !finished {
                format!("{out}\n[Still running after {} seconds. Read on with read_terminal, answer with send_keys, or stop it with ctrl+c.]", limit.as_secs())
            } else if out.trim().is_empty() {
                "[No output]".into()
            } else {
                out
            });
        }
    }

    fn owner_of(&self, id: &Uuid) -> String {
        lock(&self.terminals)
            .get(id)
            .map(|t| t.owner.clone())
            .unwrap_or_default()
    }
}

/// An `Open` the user has not answered yet; also ends when the call is cut off.
struct Waiting<'a> {
    hub: &'a AgentHub,
    id: Uuid,
}
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if lock(&self.hub.waiting).remove(&self.id).is_some() {
            self.hub.emit(AgentEvent::Cancel {
                request_id: self.id.to_string(),
            });
        }
    }
}

struct Busy<'a> {
    hub: &'a AgentHub,
    id: Uuid,
}
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        if let Some(t) = lock(&self.hub.terminals).get_mut(&self.id) {
            t.busy = false;
        }
    }
}

fn text<'a>(args: &'a Value, name: &str) -> Result<&'a str, String> {
    args.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{name} is missing."))
}

fn number(args: &Value, name: &str, default: u64, max: u64) -> Result<u64, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(n) => n
            .as_u64()
            .filter(|n| *n > 0)
            .map(|n| n.min(max))
            .ok_or_else(|| format!("{name} must be a whole number above 0.")),
    }
}

fn key(name: &str) -> Option<Vec<u8>> {
    let n = name.trim().to_ascii_lowercase();
    if let Some(c) = n.strip_prefix("ctrl+").or_else(|| n.strip_prefix("ctrl-")) {
        return match c.as_bytes() {
            [c @ b'a'..=b'z'] => Some(vec![c - b'a' + 1]),
            _ => None,
        };
    }
    let s: &[u8] = match n.as_str() {
        "enter" | "return" => b"\r",
        "tab" => b"\t",
        "escape" | "esc" => b"\x1b",
        "backspace" => b"\x7f",
        "delete" => b"\x1b[3~",
        "space" => b" ",
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "right" => b"\x1b[C",
        "left" => b"\x1b[D",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        "pageup" => b"\x1b[5~",
        "pagedown" => b"\x1b[6~",
        _ => return None,
    };
    Some(s.to_vec())
}

fn full_name(s: &termpeek_store::Session) -> String {
    if s.folder.is_empty() {
        s.name.clone()
    } else {
        format!("{}/{}", s.folder, s.name)
    }
}

fn list_servers(core: &AppCore) -> Result<String, String> {
    let all = core.sessions().map_err(|e| e.message)?.list();
    if all.is_empty() {
        return Ok("The user has no saved servers.".into());
    }
    let mut lines: Vec<String> = all
        .iter()
        .map(|s| {
            let env = match s.env {
                Some(termpeek_store::Env::Production) => "  [production]",
                Some(termpeek_store::Env::Staging) => "  [staging]",
                Some(termpeek_store::Env::Dev) => "  [dev]",
                None => "",
            };
            format!("{}  ({}@{}){env}", full_name(s), s.user, s.host)
        })
        .collect();
    lines.sort();
    Ok(tail(&lines))
}

fn find_server(core: &AppCore, wanted: &str) -> Result<termpeek_store::Session, String> {
    let all = core.sessions().map_err(|e| e.message)?.list();
    let w = wanted.trim().to_lowercase();
    let by = |f: &dyn Fn(&termpeek_store::Session) -> bool| {
        all.iter().filter(|s| f(s)).cloned().collect::<Vec<_>>()
    };
    for found in [
        by(&|s| full_name(s).to_lowercase() == w),
        by(&|s| s.name.to_lowercase() == w),
        by(&|s| s.host.to_lowercase() == w),
    ] {
        match found.as_slice() {
            [] => {}
            [one] => return Ok(one.clone()),
            many => {
                let names: Vec<String> = many.iter().map(full_name).collect();
                return Err(format!(
                    "Several servers match. Use the full name: {}",
                    names.join(", ")
                ));
            }
        }
    }
    Err("No saved server has this name. See list_servers; the user can add one in Termpeek.".into())
}

/// How to start this program again, also after an update replaced the file.
fn program() -> String {
    if let Some(p) = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()) {
        return p.to_string_lossy().into_owned();
    }
    std::env::current_exe()
        .map(|p| {
            p.to_string_lossy()
                .trim_end_matches(" (deleted)")
                .to_string()
        })
        .unwrap_or_else(|_| "termpeek-app".into())
}

// ---------------------------------------------------------------- socket

#[cfg(not(unix))]
fn serve(
    _: Arc<AgentHub>,
    _: Arc<AppCore>,
    _: &Path,
) -> Result<tauri::async_runtime::JoinHandle<()>, String> {
    Err("AI agent control is not available on this system yet.".into())
}

#[cfg(unix)]
fn serve(
    hub: Arc<AgentHub>,
    core: Arc<AppCore>,
    path: &Path,
) -> Result<tauri::async_runtime::JoinHandle<()>, String> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err("Another Termpeek window already has agent control.".into());
    }
    let failed =
        |e: std::io::Error| format!("The agent connection could not be set up ({}).", e.kind());
    // Left over from a crash. The folder is user-only (termpeek-store).
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
        _ => {}
    }
    let std = std::os::unix::net::UnixListener::bind(path).map_err(failed)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(failed)?;
    std.set_nonblocking(true).map_err(failed)?;
    Ok(tauri::async_runtime::spawn(async move {
        let Ok(listener) = tokio::net::UnixListener::from_std(std) else {
            return;
        };
        let slots = Arc::new(tokio::sync::Semaphore::new(32));
        // Aborting this task drops the set, which ends every call in progress.
        let mut calls = tokio::task::JoinSet::new();
        loop {
            while calls.try_join_next().is_some() {}
            let Ok((stream, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let (hub, core) = (hub.clone(), core.clone());
            calls.spawn(async move {
                let _slot = slot;
                let (r, mut w) = stream.into_split();
                let mut line = String::new();
                let mut r = BufReader::new(r.take(MAX_REQUEST as u64));
                let read =
                    tokio::time::timeout(Duration::from_secs(10), r.read_line(&mut line)).await;
                if !matches!(read, Ok(Ok(n)) if n > 0) {
                    return;
                }
                let answer = match serde_json::from_str::<Request>(&line) {
                    Ok(q) => hub.call(&core, q).await,
                    Err(_) => Answer {
                        ok: false,
                        text: "The request was not understood.".into(),
                    },
                };
                if let Ok(mut out) = serde_json::to_vec(&answer) {
                    out.push(b'\n');
                    let _ = w.write_all(&out).await;
                }
            });
        }
    }))
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub async fn agent_subscribe(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    events: Channel<AgentEvent>,
) -> AppResult<()> {
    core.agents.subscribe(window.label(), events);
    Ok(())
}

pub fn agent_reply_impl(
    core: &AppCore,
    owner: &str,
    request_id: Id,
    pane_id: Option<Id>,
    error: Option<String>,
) -> AppResult<()> {
    let id = v::id("requestId", &request_id)?;
    let answer = match pane_id {
        Some(p) => {
            let p = v::id("paneId", &p)?;
            core.registry.pane(owner, &p)?;
            Ok(p)
        }
        None => Err(v::display(
            error.as_deref().unwrap_or("The user said no."),
            300,
        )),
    };
    core.agents.reply(&id, answer)
}

/// The opened terminal, or why there is none.
#[tauri::command]
pub async fn agent_reply(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    request_id: Id,
    pane_id: Option<Id>,
    error: Option<String>,
) -> AppResult<()> {
    agent_reply_impl(&core, window.label(), request_id, pane_id, error)
}

#[tauri::command]
pub async fn agent_info(core: State<'_, Arc<AppCore>>) -> AppResult<AgentInfo> {
    Ok(core.agents.info())
}

pub async fn agent_revoke_impl(core: &AppCore, pane_id: Option<Id>) -> AppResult<()> {
    let pane = pane_id.map(|p| v::id("paneId", &p)).transpose()?;
    interrupt(core.agents.revoke(core, pane)).await;
    Ok(())
}

/// Ctrl+C for what the agent started; the terminal stays with the user.
async fn interrupt(panes: Vec<Arc<PaneEntry>>) {
    for p in panes {
        if let PaneIo::Remote { shell, .. } = &p.io {
            let _ = shell.write(b"\x03").await;
        }
    }
}

/// The Stop button: takes one terminal back, or all of them.
#[tauri::command]
pub async fn agent_revoke(core: State<'_, Arc<AppCore>>, pane_id: Option<Id>) -> AppResult<()> {
    agent_revoke_impl(&core, pane_id).await
}

use crate::ipc::types::Id;

/// Terminals agents hold now; for tests.
impl AgentHub {
    pub fn held(&self) -> HashSet<Uuid> {
        lock(&self.terminals).keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_done_at_the_prompt() {
        let mut s = AgentScreen::new(80, "");
        s.output(b"me@web:~$ ");
        assert!(!s.at_prompt(None), "output just arrived");
        s.last_output -= Duration::from_secs(1);
        assert!(s.at_prompt(None));
        let from = s.total;
        s.output(b"ls\r\na.txt\r\nb.txt\r\n");
        s.last_output -= Duration::from_secs(1);
        assert!(!s.at_prompt(Some("me@web:~$")), "no prompt yet");
        s.output(b"me@web:~$ ");
        s.last_output -= Duration::from_secs(1);
        assert!(s.at_prompt(Some("me@web:~$")));
        assert_eq!(
            s.since(from),
            ["me@web:~$ ls", "a.txt", "b.txt", "me@web:~$"]
        );
        s.output(b"\x1b[?1049h");
        s.last_output -= Duration::from_secs(1);
        assert!(!s.at_prompt(None), "vim is not a prompt");
    }

    #[test]
    fn output_is_bounded() {
        let mut s = AgentScreen::new(80, "");
        for i in 0..MAX_LINES + 100 {
            s.output(format!("{i}\r\n").as_bytes());
        }
        assert_eq!(s.lines.len(), MAX_LINES);
        assert_eq!(s.since(0).len(), MAX_LINES + 1);
        assert_eq!(s.since(s.total - 1)[0], (MAX_LINES + 99).to_string());
        let t = tail(&vec!["x".repeat(1000); 200]);
        assert!(t.len() < MAX_ANSWER + 100 && t.starts_with("[1"));
    }

    #[test]
    fn keys_and_names() {
        assert_eq!(key("Ctrl+C"), Some(vec![3]));
        assert_eq!(key("enter"), Some(vec![13]));
        assert_eq!(key("ctrl+1"), None);
        assert_eq!(key("f13"), None);
        assert_eq!(clean_name("Claude\u{202e}<b>\n Code"), "Claudeb Code");
        assert_eq!(clean_name("\n"), "AI agent");
    }
}
