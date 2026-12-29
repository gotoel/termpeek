//! Edit a remote file in the user's own editor (docs/design.md, "Files and folder tracking").
//!
//! `remote_edit_open` downloads one remote file (through the connection's
//! transfer manager, so the S11 name rules and the atomic temp-file rename
//! apply) into a fresh private folder (`0700` on Unix; the per-user temp dir
//! on Windows), then hands the file to the OS default handler. A poll task
//! watches the file's size and mtime; a settled change goes to the webview
//! as `{kind: "changed", editId}` on the edit's channel. Nothing is uploaded
//! until the webview calls `remote_edit_upload` after the user confirmed.
//!
//! Security decisions:
//! - The webview only ever sees the `editId`, the remote path and the base
//!   name; the local temp path stays in Rust (S13, S14).
//! - Names that fail the local file-name rules, and names whose extension the
//!   OS would execute rather than edit ([`BLOCKED_EXTENSIONS`]), are refused
//!   before anything is downloaded (S11: never auto-execute a download).
//! - Files above [`MAX_EDIT_BYTES`], non-regular files and files that look
//!   binary (a NUL byte in the first 8 KiB) are refused.
//! - Edits belong to the window that opened them; the table is bounded by
//!   [`MAX_EDITS`]. The temp folder is deleted on `remote_edit_close`, when
//!   the connection goes away (poll task), when the window closes and when
//!   the app exits.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{State, Window};
use termpeek_core::pathsafe::{self, Platform};
use termpeek_core::sftp::{remote_basename, remote_parent};
use termpeek_core::{FileKind, TransferState};
use uuid::Uuid;

use super::error::{AppError, AppResult, ErrorCode};
use super::types::{ConnEvent, Id};
use super::validate as v;
use crate::app::{blocking, AppCore};

/// Most edits open at once (all windows together).
pub const MAX_EDITS: usize = 32;
/// Largest file that can be opened for editing.
pub const MAX_EDIT_BYTES: u64 = 10 * 1024 * 1024;
/// How often the temp file is checked for changes.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Longest the initial download may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Bytes inspected for the binary check.
const SNIFF_BYTES: usize = 8192;
/// Prefix of every per-edit temp folder.
pub const DIR_PREFIX: &str = "termpeek-edit-";

/// Extensions the OS default handler would run, install or follow instead of
/// opening in an editor, on any platform we ship on. Compared
/// case-insensitively against the last extension.
pub const BLOCKED_EXTENSIONS: &[&str] = &[
    // Windows executables, installers, scripts and shell links
    "exe",
    "com",
    "bat",
    "cmd",
    "scr",
    "pif",
    "cpl",
    "msi",
    "msp",
    "mst",
    "msc",
    "ps1",
    "psm1",
    "psd1",
    "ps1xml",
    "psc1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "wsc",
    "hta",
    "lnk",
    "url",
    "reg",
    "inf",
    "scf",
    "appref-ms",
    "application",
    "gadget",
    "msix",
    "msixbundle",
    "appx",
    "appxbundle",
    "diagcab",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "chm",
    "sys",
    "dll",
    "ocx",
    "drv",
    "jar",
    "jnlp", // interpreters often associated with "run"
    "py",
    "pyw",
    "pyz",
    "pyc",
    "pyo",
    "pl",
    "rb",
    "php",
    "tcl",
    "lua",
    // Unix shells and launchers
    "sh",
    "bash",
    "zsh",
    "csh",
    "tcsh",
    "ksh",
    "fish",
    "run",
    "bin",
    "out",
    "elf",
    "desktop",
    "appimage",
    "deb",
    "rpm",
    "snap",
    "flatpak",
    "flatpakref",
    // macOS
    "app",
    "command",
    "tool",
    "workflow",
    "action",
    "pkg",
    "mpkg",
    "dmg",
    "terminal",
    "webloc",
    "inetloc",
    "fileloc",
    "scpt",
    "scptd",
    "applescript",
    "osax",
    "prefpane",
    "kext",
];

/// Last extension of `name`, lowercased (trailing dots and spaces ignored,
/// as Windows ignores them when it picks a handler).
pub fn extension(name: &str) -> Option<String> {
    let t = name.trim_end_matches(['.', ' ']);
    let (_, ext) = t.rsplit_once('.')?;
    (!ext.is_empty()).then(|| ext.to_ascii_lowercase())
}

/// The base name may be written locally (S11 rules for this platform) and
/// opened with the default handler (not an executable type).
pub fn check_editable_name(name: &str) -> AppResult<()> {
    pathsafe::check_file_name(name, Platform::current())?;
    if let Some(ext) = extension(name) {
        if BLOCKED_EXTENSIONS.contains(&ext.as_str()) {
            return Err(AppError::new(
                ErrorCode::Unsupported,
                format!(".{ext} files are not opened for editing because the system would run them; download the file instead."),
            ));
        }
    }
    Ok(())
}

/// True if the first bytes look like a binary file.
pub fn looks_binary(head: &[u8]) -> bool {
    head.contains(&0)
}

/// Creates a new private folder for one edit directly inside `root`.
/// Fails rather than reuse anything that already exists there.
pub fn create_edit_dir(root: &Path) -> AppResult<PathBuf> {
    let dir = root.join(format!("{DIR_PREFIX}{}", Uuid::new_v4().simple()));
    #[cfg(unix)]
    let made = {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)
    };
    #[cfg(not(unix))]
    let made = std::fs::create_dir(&dir);
    made.map_err(|_| AppError::internal("the temporary folder for editing"))?;
    Ok(dir)
}

/// Edit folders a crash left behind are kept this long: they can hold changes
/// that never reached the server.
const KEEP_LEFTOVERS: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// Deletes edit folders in `root` that nothing has touched for [`KEEP_LEFTOVERS`].
pub fn remove_leftovers(root: &Path, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        // `file_type` does not follow links, so a planted link is not a folder.
        if !e.file_name().to_string_lossy().starts_with(DIR_PREFIX)
            || !e.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let dir = e.path();
        let files = std::fs::read_dir(&dir).into_iter().flatten().flatten();
        let last = std::iter::once(e.metadata())
            .chain(files.map(|f| f.metadata()))
            .filter_map(|m| m.ok()?.modified().ok())
            .max();
        let old = last
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > KEEP_LEFTOVERS);
        if old {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_mode(_p: &Path, _mode: u32) {}

/// Checks the downloaded file and locks its permissions down to the owner.
pub fn check_local_file(file: &Path) -> AppResult<()> {
    use std::io::Read;
    let meta =
        std::fs::symlink_metadata(file).map_err(|_| AppError::internal("the downloaded file"))?;
    if !meta.is_file() {
        return Err(AppError::invalid(
            "the downloaded item is not a regular file",
        ));
    }
    if meta.len() > MAX_EDIT_BYTES {
        return Err(too_big());
    }
    set_mode(file, 0o600);
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    std::fs::File::open(file)
        .and_then(|f| f.take(SNIFF_BYTES as u64).read_to_end(&mut head))
        .map_err(|_| AppError::internal("the downloaded file"))?;
    if looks_binary(&head) {
        return Err(AppError::new(
            ErrorCode::Unsupported,
            "This looks like a binary file; download it instead.",
        ));
    }
    Ok(())
}

fn too_big() -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        format!(
            "Files over {} MiB are not opened for editing; download the file instead.",
            MAX_EDIT_BYTES / (1024 * 1024)
        ),
    )
}

/// Size and modification time of the temp file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
}

pub fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok()?;
    Some(Stamp {
        len: m.len(),
        modified: m.modified().ok(),
    })
}

/// Change detector: reports a change once the file differs from the last
/// reported state and has stayed the same for one poll (editors often
/// write in several steps). A missing file (mid-save rename) is ignored.
#[derive(Debug, Clone)]
pub struct Watch {
    acked: Option<Stamp>,
    prev: Option<Stamp>,
}

impl Watch {
    pub fn new(baseline: Option<Stamp>) -> Self {
        Self {
            acked: baseline,
            prev: baseline,
        }
    }

    pub fn observe(&mut self, cur: Option<Stamp>) -> bool {
        let settled = cur.is_some() && cur == self.prev;
        self.prev = cur;
        if settled && cur != self.acked {
            self.acked = cur;
            return true;
        }
        false
    }
}

// ---------------------------------------------------------------- types

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditEvent {
    /// The local copy was saved; ask the user whether to upload it.
    Changed { edit_id: Id },
    /// The edit ended without a `remote_edit_close` (connection closed).
    Closed { edit_id: Id, reason: String },
}

/// `remote_edit_open` result. No local path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEditInfo {
    pub edit_id: Id,
    pub connection_id: Id,
    /// Canonical remote path (links resolved); uploads go back here.
    pub remote_path: String,
    pub name: String,
    /// `host` or `host:port` of the target.
    pub host: String,
}

// ---------------------------------------------------------------- registry

pub struct EditEntry {
    pub id: Uuid,
    pub owner: String,
    pub conn_id: Uuid,
    pub remote_path: String,
    pub name: String,
    pub host: String,
    dir: PathBuf,
    file: PathBuf,
    events: Mutex<Channel<EditEvent>>,
    watch: Mutex<Watch>,
    /// The remote file as it was when opened, or after our last upload.
    remote: Mutex<Option<RemoteStamp>>,
    /// Uploads of ours still running: the remote file is changing because of us.
    uploading: AtomicUsize,
}

/// Size and modification time of the file on the server, to notice that
/// somebody else changed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteStamp {
    pub size: u64,
    pub modified: Option<u64>,
}

impl From<&termpeek_core::FileEntry> for RemoteStamp {
    fn from(e: &termpeek_core::FileEntry) -> Self {
        Self {
            size: e.size,
            modified: e.modified,
        }
    }
}

impl EditEntry {
    pub fn info(&self) -> RemoteEditInfo {
        RemoteEditInfo {
            edit_id: self.id.to_string(),
            connection_id: self.conn_id.to_string(),
            remote_path: self.remote_path.clone(),
            name: self.name.clone(),
            host: self.host.clone(),
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    fn emit(&self, ev: EditEvent) {
        let _ = lock(&self.events).send(ev);
    }

    /// One poll step; emits `changed` when the file settled on new content.
    pub fn poll(&self) -> bool {
        let changed = lock(&self.watch).observe(stamp(&self.file));
        if changed {
            self.emit(EditEvent::Changed {
                edit_id: self.id.to_string(),
            });
        }
        changed
    }

    fn remove_files(&self) {
        if let Err(e) = std::fs::remove_dir_all(&self.dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::warn!("could not remove an edit temp folder: {e}");
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Opens a local file with the OS default handler.
pub type Opener = Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

pub struct EditRegistry {
    map: Mutex<HashMap<Uuid, Arc<EditEntry>>>,
    root: PathBuf,
    opener: Opener,
}

impl Default for EditRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl EditRegistry {
    /// Temp folders under the user's temp dir; files opened with the OS
    /// default handler (the same `open` crate `open_external` uses: one
    /// argument, never interpolated into a shell command line).
    pub fn new() -> Self {
        Self::with(
            std::env::temp_dir(),
            Arc::new(|p: &Path| open::that_detached(p)),
        )
    }

    pub fn with(root: PathBuf, opener: Opener) -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
            root,
            opener,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn len(&self) -> usize {
        lock(&self.map).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn full() -> AppError {
        AppError::new(
            ErrorCode::PermissionDenied,
            format!("At most {MAX_EDITS} files can be edited at once; close some first."),
        )
    }

    pub fn check_capacity(&self) -> AppResult<()> {
        if self.len() >= MAX_EDITS {
            return Err(Self::full());
        }
        Ok(())
    }

    pub fn get(&self, owner: &str, id: &Uuid) -> AppResult<Arc<EditEntry>> {
        match lock(&self.map).get(id) {
            Some(e) if e.owner == owner => Ok(e.clone()),
            _ => Err(AppError::not_found("edit")),
        }
    }

    fn peek(&self, id: &Uuid) -> Option<Arc<EditEntry>> {
        lock(&self.map).get(id).cloned()
    }

    /// An open edit of `owner` for the same remote file.
    pub fn find(&self, owner: &str, conn_id: &Uuid, remote_path: &str) -> Option<Arc<EditEntry>> {
        lock(&self.map)
            .values()
            .find(|e| e.owner == owner && e.conn_id == *conn_id && e.remote_path == remote_path)
            .cloned()
    }

    /// Registers a downloaded file. `file` must be inside `dir`, which the
    /// entry then owns (deleted when the edit ends).
    #[allow(clippy::too_many_arguments)]
    pub fn insert(
        &self,
        owner: &str,
        conn_id: Uuid,
        remote_path: String,
        host: String,
        dir: PathBuf,
        file: PathBuf,
        events: Channel<EditEvent>,
    ) -> AppResult<Arc<EditEntry>> {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if file.parent() != Some(dir.as_path()) {
            return Err(AppError::internal("edit file outside its folder"));
        }
        let entry = Arc::new(EditEntry {
            id: Uuid::new_v4(),
            owner: owner.to_string(),
            conn_id,
            remote_path,
            name,
            host,
            watch: Mutex::new(Watch::new(stamp(&file))),
            dir,
            file,
            events: Mutex::new(events),
            remote: Mutex::new(None),
            uploading: AtomicUsize::new(0),
        });
        let mut map = lock(&self.map);
        if map.len() >= MAX_EDITS {
            return Err(Self::full());
        }
        map.insert(entry.id, entry.clone());
        Ok(entry)
    }

    /// Ends an edit of `owner` and deletes its files.
    pub fn close(&self, owner: &str, id: &Uuid) -> AppResult<()> {
        self.get(owner, id)?;
        if let Some(e) = lock(&self.map).remove(id) {
            e.remove_files();
        }
        Ok(())
    }

    fn end(&self, id: &Uuid, reason: &str) {
        let e = lock(&self.map).remove(id);
        if let Some(e) = e {
            e.emit(EditEvent::Closed {
                edit_id: e.id.to_string(),
                reason: reason.to_string(),
            });
            e.remove_files();
        }
    }

    fn drain(&self, f: impl Fn(&EditEntry) -> bool) -> Vec<Arc<EditEntry>> {
        let mut map = lock(&self.map);
        let ids: Vec<Uuid> = map.values().filter(|e| f(e)).map(|e| e.id).collect();
        ids.iter().filter_map(|i| map.remove(i)).collect()
    }

    /// Window closed: end its edits.
    pub fn close_owner(&self, owner: &str) {
        for e in self.drain(|e| e.owner == owner) {
            e.remove_files();
        }
    }

    /// Connection closed: end its edits and tell the webview.
    pub fn close_conn(&self, conn_id: &Uuid) {
        for e in self.drain(|e| e.conn_id == *conn_id) {
            e.emit(EditEvent::Closed {
                edit_id: e.id.to_string(),
                reason: "connection closed".into(),
            });
            e.remove_files();
        }
    }

    /// App exit: delete every temp folder.
    pub fn close_all(&self) {
        for e in self.drain(|_| true) {
            e.remove_files();
        }
    }

    fn open_file(&self, p: &Path) -> AppResult<()> {
        (self.opener)(p).map_err(|_| {
            AppError::new(
                ErrorCode::Unsupported,
                "No application could open this file; download it instead.",
            )
        })
    }
}

// ---------------------------------------------------------------- commands

fn host_of(info: &ConnEvent) -> String {
    match info {
        ConnEvent::ConnInfo { hops, .. } => hops
            .last()
            .map(|h| {
                if h.port == 22 {
                    h.host.clone()
                } else {
                    format!("{}:{}", h.host, h.port)
                }
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Polls an edit until it ends; ends it when its connection is gone.
pub fn spawn_watch(core: Arc<AppCore>, edits: Arc<EditRegistry>, id: Uuid) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(POLL_INTERVAL).await;
            let Some(e) = edits.peek(&id) else { break };
            let alive = core
                .registry
                .conn(&e.owner, &e.conn_id)
                .is_ok_and(|c| !c.conn.is_closed());
            if !alive {
                edits.end(&id, "connection closed");
                break;
            }
            e.poll();
        }
    });
}

pub async fn remote_edit_open_impl(
    core: &Arc<AppCore>,
    edits: &Arc<EditRegistry>,
    owner: &str,
    connection_id: Id,
    remote_path: String,
    events: Channel<EditEvent>,
) -> AppResult<RemoteEditInfo> {
    let cid = v::id("connectionId", &connection_id)?;
    v::remote_path("remotePath", &remote_path)?;
    let conn = core.registry.conn(owner, &cid)?;
    let sftp = conn.conn.sftp().await?;
    // Links resolved: the name checked, opened and uploaded to is the target's.
    let canonical = sftp.canonicalize(&remote_path).await?;
    let name = remote_basename(&canonical)
        .ok_or_else(|| AppError::invalid("remotePath: not a file"))?
        .to_string();
    check_editable_name(&name)?;
    let meta = sftp.stat(&canonical).await?;
    if meta.kind != FileKind::File {
        return Err(AppError::invalid("Only regular files can be edited."));
    }
    if meta.size > MAX_EDIT_BYTES {
        return Err(too_big());
    }

    // Already open: show the same local copy again.
    if let Some(e) = edits.find(owner, &cid, &canonical) {
        *lock(&e.events) = events;
        let file = e.file.clone();
        let reg = edits.clone();
        blocking(move || reg.open_file(&file)).await?;
        return Ok(e.info());
    }
    edits.check_capacity()?;

    let root = edits.root().to_path_buf();
    let dir = blocking(move || create_edit_dir(&root)).await?;
    let cleanup = |d: &Path| {
        let _ = std::fs::remove_dir_all(d);
    };
    conn.transfers.forget_finished();
    let ids = match conn
        .transfers
        .download(sftp, vec![canonical.clone()], dir.clone())
    {
        Ok(ids) => ids,
        Err(e) => {
            cleanup(&dir);
            return Err(e.into());
        }
    };
    let tid = ids.first().cloned().unwrap_or_default();
    let status = tokio::time::timeout(DOWNLOAD_TIMEOUT, conn.transfers.wait(&tid)).await;
    let status = match status {
        Ok(Some(s)) => s,
        Ok(None) => {
            cleanup(&dir);
            return Err(AppError::internal("the download"));
        }
        Err(_) => {
            let _ = conn.transfers.cancel(&tid);
            cleanup(&dir);
            return Err(AppError::new(
                ErrorCode::Timeout,
                "The download took too long.",
            ));
        }
    };
    if status.state != TransferState::Done {
        cleanup(&dir);
        return Err(match status.state {
            TransferState::Cancelled => AppError::new(ErrorCode::Cancelled, "Download cancelled."),
            _ => AppError::new(
                ErrorCode::Internal,
                status
                    .error
                    .unwrap_or_else(|| "The file could not be downloaded.".into()),
            ),
        });
    }

    let file = match pathsafe::safe_local_path(&dir, &name) {
        Ok(f) => f,
        Err(e) => {
            cleanup(&dir);
            return Err(e.into());
        }
    };
    let checked = {
        let file = file.clone();
        blocking(move || check_local_file(&file)).await
    };
    if let Err(e) = checked {
        cleanup(&dir);
        return Err(e);
    }
    // `safe_local_path` canonicalised the folder; keep that form.
    let dir = file.parent().map(Path::to_path_buf).unwrap_or(dir);
    let entry = match edits.insert(
        owner,
        cid,
        canonical,
        host_of(&conn.info),
        dir.clone(),
        file.clone(),
        events,
    ) {
        Ok(e) => e,
        Err(e) => {
            cleanup(&dir);
            return Err(e);
        }
    };
    // Taken before the download: a change made during it is noticed too.
    *lock(&entry.remote) = Some(RemoteStamp::from(&meta));
    let reg = edits.clone();
    if let Err(e) = blocking(move || reg.open_file(&file)).await {
        let _ = edits.close(owner, &entry.id);
        return Err(e);
    }
    spawn_watch(core.clone(), edits.clone(), entry.id);
    Ok(entry.info())
}

/// Uploads the local copy over the remote file. The user already confirmed
/// the overwrite in the webview, so the expected "already exists" conflict
/// is answered with overwrite here. The remote file keeps its permission
/// bits (rwx for user, group, other; setuid/setgid/sticky are never set).
///
/// Without `force`, a remote file that changed (or was deleted) since it was
/// opened or last uploaded is refused with `alreadyExists`, so the webview can
/// ask before somebody else's work is replaced.
pub async fn remote_edit_upload_impl(
    core: &Arc<AppCore>,
    edits: &Arc<EditRegistry>,
    owner: &str,
    edit_id: Id,
    force: bool,
) -> AppResult<Vec<Id>> {
    let id = v::id("editId", &edit_id)?;
    let e = edits.get(owner, &id)?;
    let conn = core.registry.conn(owner, &e.conn_id)?;
    let sftp = conn.conn.sftp().await?;
    let meta =
        std::fs::symlink_metadata(&e.file).map_err(|_| AppError::not_found("edited file"))?;
    if !meta.is_file() {
        return Err(AppError::invalid(
            "the edited file is no longer a regular file",
        ));
    }
    if meta.len() > MAX_EDIT_BYTES {
        return Err(too_big());
    }
    // The upload copies the local mode (& 0755); give it the remote mode for
    // the length of the transfer, inside the private folder.
    let current = match sftp.stat(&e.remote_path).await {
        Ok(m) => Some(m),
        Err(err) if err.code() == termpeek_core::ErrorCode::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    if !force && e.uploading.load(Ordering::SeqCst) == 0 {
        let known = *lock(&e.remote);
        if known.is_some() && known != current.as_ref().map(RemoteStamp::from) {
            return Err(AppError::new(
                ErrorCode::AlreadyExists,
                if current.is_some() {
                    format!("{} changed on the server after you opened it.", e.name)
                } else {
                    format!("{} was deleted on the server after you opened it.", e.name)
                },
            ));
        }
    }
    let remote_mode = current.and_then(|m| m.mode);
    let upload_mode = remote_mode.map_or(0o600, |m| (m & 0o755) | 0o600);
    set_mode(&e.file, upload_mode);
    conn.transfers.forget_finished();
    let ids = match conn.transfers.upload(
        sftp.clone(),
        vec![e.file.clone()],
        remote_parent(&e.remote_path),
    ) {
        Ok(ids) => ids,
        Err(err) => {
            set_mode(&e.file, 0o600);
            return Err(err.into());
        }
    };
    let transfers = conn.transfers.clone();
    let tid = ids.first().cloned().unwrap_or_default();
    e.uploading.fetch_add(1, Ordering::SeqCst);
    tokio::spawn(async move {
        if let Some(s) = transfers.wait_for(&tid, TransferState::Conflict).await {
            if s.state == TransferState::Conflict {
                let _ = transfers.resolve(&tid, termpeek_core::ConflictChoice::Overwrite);
            }
        }
        let done = transfers
            .wait(&tid)
            .await
            .is_some_and(|s| s.state == TransferState::Done);
        set_mode(&e.file, 0o600);
        if done {
            if let Ok(m) = sftp.stat(&e.remote_path).await {
                *lock(&e.remote) = Some(RemoteStamp::from(&m));
            }
        }
        e.uploading.fetch_sub(1, Ordering::SeqCst);
    });
    Ok(ids)
}

pub async fn remote_edit_close_impl(
    edits: &EditRegistry,
    owner: &str,
    edit_id: Id,
) -> AppResult<()> {
    let id = v::id("editId", &edit_id)?;
    edits.close(owner, &id)
}

#[tauri::command]
pub async fn remote_edit_open(
    core: State<'_, Arc<AppCore>>,
    edits: State<'_, Arc<EditRegistry>>,
    window: Window,
    connection_id: Id,
    remote_path: String,
    events: Channel<EditEvent>,
) -> AppResult<RemoteEditInfo> {
    remote_edit_open_impl(
        &core,
        &edits,
        window.label(),
        connection_id,
        remote_path,
        events,
    )
    .await
}

#[tauri::command]
pub async fn remote_edit_upload(
    core: State<'_, Arc<AppCore>>,
    edits: State<'_, Arc<EditRegistry>>,
    window: Window,
    edit_id: Id,
    force: bool,
) -> AppResult<Vec<Id>> {
    remote_edit_upload_impl(&core, &edits, window.label(), edit_id, force).await
}

#[tauri::command]
pub async fn remote_edit_close(
    edits: State<'_, Arc<EditRegistry>>,
    window: Window,
    edit_id: Id,
) -> AppResult<()> {
    remote_edit_close_impl(&edits, window.label(), edit_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn sink() -> (Channel<EditEvent>, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let ch = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(j) = body {
                s.lock().unwrap().push(j);
            }
            Ok(())
        });
        (ch, seen)
    }

    fn registry(root: &Path) -> (EditRegistry, Arc<AtomicUsize>) {
        let opened = Arc::new(AtomicUsize::new(0));
        let o = opened.clone();
        let reg = EditRegistry::with(
            root.to_path_buf(),
            Arc::new(move |_: &Path| {
                o.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        );
        (reg, opened)
    }

    fn local_edit(
        reg: &EditRegistry,
        owner: &str,
        conn: Uuid,
        name: &str,
    ) -> AppResult<Arc<EditEntry>> {
        let dir = create_edit_dir(reg.root())?;
        let file = dir.join(name);
        std::fs::write(&file, b"hello\n").unwrap();
        let (ch, _) = sink();
        reg.insert(
            owner,
            conn,
            format!("/srv/{name}"),
            "h".into(),
            dir,
            file,
            ch,
        )
    }

    #[test]
    fn executable_extensions_are_refused() {
        for bad in [
            "setup.exe",
            "RUN.BAT",
            "x.cmd",
            "a.com",
            "p.ps1",
            "i.sh",
            "My.App",
            "l.lnk",
            "m.msi",
            "s.scr",
            "j.js",
            "v.vbs",
            "k.jar",
            "e.desktop",
            "evil.exe.",
            "evil.exe ",
            "t.py",
            ".sh",
        ] {
            let e = check_editable_name(bad).unwrap_err();
            assert!(
                matches!(e.code, ErrorCode::Unsupported | ErrorCode::InvalidInput),
                "{bad}"
            );
        }
        for ok in [
            "nginx.conf",
            "README",
            ".bashrc",
            "notes.txt",
            "app.yaml",
            "x.json",
            "Makefile",
            "exe",
            "site.html",
            "a.exe.txt",
        ] {
            check_editable_name(ok).unwrap_or_else(|e| panic!("{ok}: {e:?}"));
        }
        assert_eq!(extension("A.TXT"), Some("txt".into()));
        assert_eq!(extension("noext"), None);
        assert_eq!(extension("trail."), None);
    }

    #[test]
    fn unsafe_names_are_refused() {
        for bad in [
            "..",
            ".",
            "a/b",
            "a\\b",
            "nul",
            "COM1.txt",
            "a\u{202e}txt.exe",
            "x\0",
            "",
        ] {
            assert!(check_editable_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn binary_sniff() {
        assert!(looks_binary(b"\x7fELF\0\0"));
        assert!(!looks_binary("plain text, ünïcode\n".as_bytes()));
    }

    #[test]
    fn edit_dir_is_private_and_fresh() {
        let root = tempfile::tempdir().unwrap();
        let a = create_edit_dir(root.path()).unwrap();
        let b = create_edit_dir(root.path()).unwrap();
        assert_ne!(a, b);
        assert!(a
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(DIR_PREFIX));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(&a).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o700);
            let f = a.join("x.txt");
            std::fs::write(&f, b"hi").unwrap();
            set_mode(&f, 0o644);
            check_local_file(&f).unwrap();
            let m = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
            assert_eq!(m, 0o600);
        }
    }

    #[test]
    fn only_old_leftovers_are_removed() {
        let root = tempfile::tempdir().unwrap();
        let edit = create_edit_dir(root.path()).unwrap();
        std::fs::write(edit.join("notes.txt"), b"unsaved").unwrap();
        let other = root.path().join("somebody-else");
        std::fs::create_dir(&other).unwrap();
        let now = std::time::SystemTime::now();
        remove_leftovers(root.path(), now + KEEP_LEFTOVERS / 2);
        assert!(edit.join("notes.txt").exists());
        remove_leftovers(root.path(), now + KEEP_LEFTOVERS * 2);
        assert!(!edit.exists());
        assert!(other.exists());
    }

    #[test]
    fn local_file_checks() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("b.dat");
        std::fs::write(&bin, b"abc\0def").unwrap();
        assert_eq!(
            check_local_file(&bin).unwrap_err().code,
            ErrorCode::Unsupported
        );
        let big = root.path().join("big.txt");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_EDIT_BYTES + 1).unwrap();
        assert_eq!(
            check_local_file(&big).unwrap_err().code,
            ErrorCode::Unsupported
        );
        assert!(check_local_file(root.path()).is_err(), "folder refused");
    }

    #[test]
    fn watch_reports_settled_changes_once() {
        let t0 = SystemTime::UNIX_EPOCH;
        let s = |len, secs| {
            Some(Stamp {
                len,
                modified: Some(t0 + Duration::from_secs(secs)),
            })
        };
        let mut w = Watch::new(s(5, 1));
        assert!(!w.observe(s(5, 1)), "unchanged");
        assert!(!w.observe(s(9, 2)), "changed, not yet settled");
        assert!(w.observe(s(9, 2)), "settled");
        assert!(!w.observe(s(9, 2)), "reported once");
        assert!(!w.observe(None), "missing mid-save");
        assert!(!w.observe(s(9, 2)), "back to the reported state");
        assert!(!w.observe(s(12, 3)));
        assert!(!w.observe(s(13, 4)), "still being written");
        assert!(w.observe(s(13, 4)));
    }

    #[test]
    fn registry_owner_checks_limits_and_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let (reg, _) = registry(root.path());
        let conn = Uuid::new_v4();
        let e = local_edit(&reg, "main", conn, "a.txt").unwrap();
        assert_eq!(e.name, "a.txt");
        let dir = e.dir.clone();
        assert!(dir.is_dir());
        // Another window cannot see, use or close it.
        assert_eq!(
            reg.get("other", &e.id).err().unwrap().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            reg.close("other", &e.id).unwrap_err().code,
            ErrorCode::NotFound
        );
        assert!(reg.find("other", &conn, "/srv/a.txt").is_none());
        assert_eq!(reg.find("main", &conn, "/srv/a.txt").unwrap().id, e.id);
        // Info carries no local path.
        let json = serde_json::to_string(&e.info()).unwrap();
        assert!(!json.contains(root.path().to_str().unwrap()), "{json}");
        // Close deletes the folder.
        reg.close("main", &e.id).unwrap();
        assert!(!dir.exists());
        assert!(reg.close("main", &e.id).is_err());

        // Bounded.
        for i in 0..MAX_EDITS {
            local_edit(&reg, "main", conn, &format!("f{i}.txt")).unwrap();
        }
        assert_eq!(
            reg.check_capacity().unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            local_edit(&reg, "main", conn, "more.txt")
                .err()
                .unwrap()
                .code,
            ErrorCode::PermissionDenied
        );
        reg.close_all();
        assert!(reg.is_empty());
        let left: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .collect();
        // Only the one the refused insert created and the test cleans up.
        assert!(left.len() <= 1, "{left:?}");
    }

    #[test]
    fn close_owner_and_close_conn() {
        let root = tempfile::tempdir().unwrap();
        let (reg, _) = registry(root.path());
        let c1 = Uuid::new_v4();
        let c2 = Uuid::new_v4();
        let a = local_edit(&reg, "main", c1, "a.txt").unwrap();
        let b = local_edit(&reg, "main", c2, "b.txt").unwrap();
        let o = local_edit(&reg, "other", c1, "o.txt").unwrap();
        reg.close_owner("other");
        assert!(!o.dir.exists());
        assert_eq!(reg.len(), 2);
        let (ch, seen) = sink();
        *lock(&a.events) = ch;
        reg.close_conn(&c1);
        assert!(!a.dir.exists() && b.dir.exists());
        let ev = seen.lock().unwrap().join("");
        assert!(ev.contains("\"kind\":\"closed\""), "{ev}");
        assert!(ev.contains(&a.id.to_string()));
        reg.close_all();
        assert!(!b.dir.exists());
    }

    #[test]
    fn poll_emits_changed_after_save() {
        let root = tempfile::tempdir().unwrap();
        let (reg, opened) = registry(root.path());
        let e = local_edit(&reg, "main", Uuid::new_v4(), "c.txt").unwrap();
        let (ch, seen) = sink();
        *lock(&e.events) = ch;
        assert!(!e.poll());
        std::fs::write(e.file(), b"hello, edited and longer\n").unwrap();
        assert!(!e.poll(), "first sighting");
        assert!(e.poll(), "settled");
        let ev = seen.lock().unwrap().join("");
        assert!(ev.contains("\"kind\":\"changed\""), "{ev}");
        assert!(!ev.contains(root.path().to_str().unwrap()), "no local path");
        reg.open_file(e.file()).unwrap();
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        reg.close_all();
    }

    #[test]
    fn insert_refuses_file_outside_its_dir() {
        let root = tempfile::tempdir().unwrap();
        let (reg, _) = registry(root.path());
        let dir = create_edit_dir(root.path()).unwrap();
        let (ch, _) = sink();
        let r = reg.insert(
            "main",
            Uuid::new_v4(),
            "/x".into(),
            "h".into(),
            dir,
            root.path().join("x.txt"),
            ch,
        );
        assert!(r.is_err());
    }
}
