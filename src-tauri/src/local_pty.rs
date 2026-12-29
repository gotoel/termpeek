//! Local terminal tabs (docs/design.md, "Local terminals") on `portable-pty` (ConPTY on Windows,
//! forkpty elsewhere).
//!
//! Discovery builds the list of shells; each gets a Rust-minted id. The
//! frontend opens a shell by id only, so the executable and its arguments
//! always come from this list and never from the webview (S14).
//!
//! Output is read on a dedicated thread into a small bounded channel: when the
//! consumer lags, the thread blocks and the PTY (and so the child) is paused
//! instead of buffering without bound.

use std::collections::HashMap;
use std::io::{Read, Write};
#[cfg(not(windows))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::ipc::types::LocalShell;
use crate::ipc::{AppError, AppResult};

/// Chunks queued between the reader thread and the pump.
pub const OUTPUT_QUEUE: usize = 32;
const READ_CHUNK: usize = 16 * 1024;
const MAX_SHELLS: usize = 64;
/// `/etc/shells` is tiny; anything bigger is not read.
#[cfg(not(windows))]
const MAX_ETC_SHELLS_BYTES: u64 = 64 * 1024;

/// One launchable shell: program plus fixed arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSpec {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ShellSpec {
    fn display_path(&self) -> String {
        let mut s = self.program.display().to_string();
        for a in &self.args {
            s.push(' ');
            s.push_str(a);
        }
        s
    }
}

// ---------------------------------------------------------------- discovery

#[cfg(not(windows))]
fn base_name(p: &Path) -> String {
    p.file_stem()
        .or_else(|| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// Parses `/etc/shells` content: absolute paths, comments and blanks skipped,
/// first occurrence kept.
pub fn parse_etc_shells(text: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || !line.starts_with('/') || line.chars().any(char::is_control) {
            continue;
        }
        let p = PathBuf::from(line);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// `$SHELL` first (if absolute and present), then every `/etc/shells` entry
/// that exists. Symlinked duplicates (e.g. `/bin/bash` and `/usr/bin/bash`)
/// are collapsed by canonical path.
#[cfg(unix)]
pub fn discover() -> Vec<ShellSpec> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(sh) = std::env::var_os("SHELL").map(PathBuf::from) {
        if sh.is_absolute() {
            candidates.push(sh);
        }
    }
    if let Ok(meta) = std::fs::metadata("/etc/shells") {
        if meta.len() <= MAX_ETC_SHELLS_BYTES {
            if let Ok(text) = std::fs::read_to_string("/etc/shells") {
                candidates.extend(parse_etc_shells(&text));
            }
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for c in candidates {
        let Ok(meta) = std::fs::metadata(&c) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let canon = std::fs::canonicalize(&c).unwrap_or_else(|_| c.clone());
        if seen.contains(&canon) {
            continue;
        }
        // Login-shell helpers that are not interactive shells.
        let name = base_name(&c);
        if matches!(name.as_str(), "nologin" | "false" | "git-shell") {
            continue;
        }
        seen.push(canon);
        out.push(ShellSpec {
            name,
            program: c,
            args: Vec::new(),
        });
        if out.len() >= MAX_SHELLS {
            break;
        }
    }
    out
}

/// Decodes `wsl.exe -l -q` output (UTF-16LE, sometimes with a BOM and NULs)
/// into distro names. Names with characters outside a conservative set are
/// dropped, since they become a process argument.
pub fn parse_wsl_list(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let text = String::from_utf16_lossy(&units);
    text.lines()
        .map(|l| l.trim_matches(|c: char| c == '\u{feff}' || c == '\0' || c.is_whitespace()))
        .filter(|l| {
            !l.is_empty()
                && l.len() <= 64
                && !l.starts_with('-')
                && l.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .map(str::to_string)
        .take(MAX_SHELLS)
        .collect()
}

/// Extracts `InstallPath` from `reg query ... /v InstallPath` output.
pub fn parse_reg_install_path(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("InstallPath")?.trim_start();
        let rest = rest.strip_prefix("REG_SZ")?.trim();
        (!rest.is_empty()).then(|| rest.to_string())
    })
}

#[cfg(windows)]
pub fn discover() -> Vec<ShellSpec> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let env_path = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let system_root = env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let system32 = system_root.join("System32");
    let mut out = Vec::new();
    let mut push = |name: &str, program: PathBuf, args: Vec<String>| {
        if program.is_file() && out.len() < MAX_SHELLS {
            out.push(ShellSpec {
                name: name.to_string(),
                program,
                args,
            });
        }
    };

    // PowerShell 7 (default install locations).
    for base in ["ProgramFiles", "ProgramW6432"] {
        if let Some(pf) = env_path(base) {
            let p = pf.join("PowerShell").join("7").join("pwsh.exe");
            if p.is_file() {
                push("PowerShell 7", p, vec!["-NoLogo".into()]);
                break;
            }
        }
    }
    push(
        "Windows PowerShell",
        system32
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe"),
        vec!["-NoLogo".into()],
    );
    push("Command Prompt", system32.join("cmd.exe"), Vec::new());

    // WSL distros. Fixed argv, absolute path, no shell.
    let wsl = system32.join("wsl.exe");
    if wsl.is_file() {
        if let Ok(o) = std::process::Command::new(&wsl)
            .args(["-l", "-q"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if o.status.success() {
                for d in parse_wsl_list(&o.stdout) {
                    push(
                        &format!("WSL: {d}"),
                        wsl.clone(),
                        vec!["-d".into(), d, "--cd".into(), "~".into()],
                    );
                }
            }
        }
    }

    // Git Bash: Git for Windows' registry key, then the default path.
    let reg = system32.join("reg.exe");
    let mut git_bash = None;
    if reg.is_file() {
        for key in [
            r"HKLM\SOFTWARE\GitForWindows",
            r"HKCU\SOFTWARE\GitForWindows",
        ] {
            if let Ok(o) = std::process::Command::new(&reg)
                .args(["query", key, "/v", "InstallPath"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                if let Some(p) = parse_reg_install_path(&String::from_utf8_lossy(&o.stdout)) {
                    let bash = PathBuf::from(p).join("bin").join("bash.exe");
                    if bash.is_file() {
                        git_bash = Some(bash);
                        break;
                    }
                }
            }
        }
    }
    if git_bash.is_none() {
        if let Some(pf) = env_path("ProgramFiles") {
            git_bash = Some(pf.join("Git").join("bin").join("bash.exe"));
        }
    }
    if let Some(b) = git_bash {
        push("Git Bash", b, vec!["--login".into(), "-i".into()]);
    }
    out
}

#[cfg(not(any(unix, windows)))]
pub fn discover() -> Vec<ShellSpec> {
    Vec::new()
}

// ---------------------------------------------------------------- id table

/// Shell list with stable Rust-minted ids: listing again keeps the id of a
/// shell that is still present, so an open "new tab" menu stays valid.
#[derive(Default)]
pub struct LocalShellTable {
    inner: Mutex<HashMap<Uuid, ShellSpec>>,
}

impl LocalShellTable {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, ShellSpec>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Replaces the table with `specs`, reusing ids of unchanged entries.
    pub fn refresh(&self, specs: Vec<ShellSpec>) -> Vec<LocalShell> {
        let mut map = self.lock();
        let mut next = HashMap::new();
        let mut out = Vec::new();
        for spec in specs {
            let id = map
                .iter()
                .find(|(_, s)| **s == spec)
                .map(|(k, _)| *k)
                .unwrap_or_else(Uuid::new_v4);
            map.remove(&id);
            out.push(LocalShell {
                id: id.to_string(),
                name: spec.name.clone(),
                path: spec.display_path(),
            });
            next.insert(id, spec);
        }
        *map = next;
        out
    }

    pub fn get(&self, id: &Uuid) -> AppResult<ShellSpec> {
        self.lock()
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("local shell"))
    }
}

// ---------------------------------------------------------------- panes

/// Input side of a running local shell.
pub struct LocalPane {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

fn pty_err(what: &str) -> AppError {
    AppError::internal(&format!("could not {what} the local terminal"))
}

impl LocalPane {
    /// Blocking: call from a blocking-capable thread.
    pub fn write(&self, data: &[u8]) -> AppResult<()> {
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(data)
            .and_then(|_| w.flush())
            .map_err(|_| pty_err("write to"))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> AppResult<()> {
        self.master
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| pty_err("resize"))
    }

    /// Kills the child; the reader then sees EOF and the pump finishes.
    pub fn close(&self) {
        let _ = self.killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Starts `spec` in a new PTY. Returns the input side and the output stream;
/// the stream ends when the child exits (or is killed).
pub fn spawn(
    spec: &ShellSpec,
    cols: u16,
    rows: u16,
) -> AppResult<(LocalPane, mpsc::Receiver<Vec<u8>>)> {
    let system = portable_pty::native_pty_system();
    let pair = system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|_| pty_err("open"))?;
    let mut cmd = CommandBuilder::new(&spec.program);
    cmd.args(&spec.args);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(home) = home_dir() {
        cmd.cwd(home);
    }
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|_| pty_err("start"))?;
    // Our copy of the slave side must go, or the reader never sees EOF.
    drop(pair.slave);
    let killer = child.clone_killer();
    let mut reader = match pair.master.try_clone_reader() {
        Ok(r) => r,
        Err(_) => {
            let _ = child.kill();
            return Err(pty_err("read from"));
        }
    };
    let writer = match pair.master.take_writer() {
        Ok(w) => w,
        Err(_) => {
            let _ = child.kill();
            return Err(pty_err("write to"));
        }
    };
    let (tx, rx) = mpsc::channel::<Vec<u8>>(OUTPUT_QUEUE);
    std::thread::Builder::new()
        .name("termpeek-pty-reader".into())
        .spawn(move || {
            let mut buf = vec![0u8; READ_CHUNK];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = buf.get(..n).map(<[u8]>::to_vec).unwrap_or_default();
                        // Blocks while the queue is full: backpressure to the PTY.
                        if tx.blocking_send(chunk).is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait(); // reap
        })
        .map_err(|_| pty_err("start a reader for"))?;
    Ok((
        LocalPane {
            writer: Mutex::new(writer),
            master: Mutex::new(pair.master),
            killer: Mutex::new(killer),
        },
        rx,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etc_shells_parsing() {
        let t =
            "# comment\n/bin/sh\n\n/bin/bash # trailing\nrelative/sh\n/bin/sh\n/bin/z\u{1b}sh\n";
        assert_eq!(
            parse_etc_shells(t),
            vec![PathBuf::from("/bin/sh"), PathBuf::from("/bin/bash")]
        );
    }

    #[test]
    fn wsl_list_utf16_with_bom_and_nuls() {
        let mut bytes = vec![0xFF, 0xFE];
        for s in [
            "Ubuntu-22.04\r\n",
            "Debian\r\n",
            "bad name\r\n",
            "-evil\r\n",
            "\0\r\n",
        ] {
            for u in s.encode_utf16() {
                bytes.extend_from_slice(&u.to_le_bytes());
            }
        }
        assert_eq!(parse_wsl_list(&bytes), vec!["Ubuntu-22.04", "Debian"]);
        assert!(parse_wsl_list(&[0x41]).is_empty());
    }

    #[test]
    fn reg_query_output() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\GitForWindows\r\n    InstallPath    REG_SZ    C:\\Program Files\\Git\r\n\r\n";
        assert_eq!(
            parse_reg_install_path(out).as_deref(),
            Some("C:\\Program Files\\Git")
        );
        assert_eq!(parse_reg_install_path("ERROR: not found"), None);
    }

    #[test]
    fn table_keeps_ids_stable() {
        let t = LocalShellTable::default();
        let a = ShellSpec {
            name: "sh".into(),
            program: "/bin/sh".into(),
            args: vec![],
        };
        let b = ShellSpec {
            name: "bash".into(),
            program: "/bin/bash".into(),
            args: vec!["--login".into()],
        };
        let first = t.refresh(vec![a.clone(), b.clone()]);
        assert_eq!(first[1].path, "/bin/bash --login");
        let second = t.refresh(vec![a.clone()]);
        assert_eq!(first[0].id, second[0].id);
        let gone = Uuid::parse_str(&first[1].id).unwrap();
        assert!(t.get(&gone).is_err());
        let kept = Uuid::parse_str(&second[0].id).unwrap();
        assert_eq!(t.get(&kept).unwrap(), a);
    }

    #[cfg(unix)]
    #[test]
    fn discover_finds_existing_shells_only() {
        for s in discover() {
            assert!(s.program.is_absolute());
            assert!(s.program.is_file(), "{}", s.program.display());
        }
    }
}
