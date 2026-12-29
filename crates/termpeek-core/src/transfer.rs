//! SFTP upload and download of files and folder trees (docs/design.md, "Files and folder tracking", S11).
//!
//! A [`TransferManager`] runs transfers as background tasks with bounded
//! concurrency ([`DEFAULT_CONCURRENCY`], FIFO), reports [`TransferStatus`]
//! through a caller-supplied sink (throttled progress), and supports cancel
//! and a conflict prompt: when the top-level destination already exists the
//! transfer enters [`TransferState::Conflict`] until the caller answers with
//! [`TransferManager::resolve`] (overwrite, skip, or rename to a free name).
//! Inside a folder that is being overwritten, existing files are replaced
//! without further prompts (a merge).
//!
//! Every file is written under a temporary name in its destination folder
//! and renamed into place only when complete; a cancelled or failed transfer
//! removes its partial file.
//!
//! Download rules (S11): every server-supplied name passes
//! [`pathsafe::safe_local_path`]; each local folder created is
//! canonicalised and must stay inside the chosen target folder; files are
//! created with `create_new` (never through an existing file or link);
//! server symlinks are never followed during a recursive download (they are
//! listed in [`TransferStatus::skipped`]); local permissions are at most
//! `rw-r--r--` (no executable, setuid, setgid or sticky bits from the
//! server); nothing is ever opened or executed.
//!
//! Upload rules: inside a picked folder, a local symlink is uploaded only if
//! it points to a regular file inside that folder; links that leave the
//! picked tree, and links to folders, are skipped and recorded. Remote
//! permissions are the local ones minus setuid/setgid/sticky and
//! group/other write.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::error::{Error, Result};
use crate::pathsafe::{self, Platform};
use crate::sftp::{
    self, check_remote_path, is_status, join_remote, remote_basename, FileKind, Sftp,
    MAX_LIST_ENTRIES, MAX_TREE_DEPTH, MAX_TREE_ENTRIES,
};

/// Transfers running at the same time per manager; the rest queue.
pub const DEFAULT_CONCURRENCY: usize = 3;
/// SFTP read or write requests in flight per file.
pub const REQUESTS_IN_FLIGHT: usize = 8;
/// Most items accepted by one upload/download call.
pub const MAX_ITEMS_PER_CALL: usize = 1000;
/// Skipped entries recorded in detail per transfer (all are counted).
pub const MAX_SKIPPED_RECORDED: usize = 200;
/// Minimum interval between progress events of one transfer.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransferDirection {
    Upload,
    Download,
}

impl TransferDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            TransferDirection::Upload => "upload",
            TransferDirection::Download => "download",
        }
    }
}

/// Mirrors `TransferStatus.state` in docs/ipc.md, plus `Skipped` (the user
/// chose "skip" at a conflict prompt).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransferState {
    Queued,
    Running,
    Conflict,
    Done,
    Error,
    Cancelled,
    Skipped,
}

impl TransferState {
    pub fn as_str(self) -> &'static str {
        match self {
            TransferState::Queued => "queued",
            TransferState::Running => "running",
            TransferState::Conflict => "conflict",
            TransferState::Done => "done",
            TransferState::Error => "error",
            TransferState::Cancelled => "cancelled",
            TransferState::Skipped => "skipped",
        }
    }

    pub fn is_final(self) -> bool {
        matches!(
            self,
            TransferState::Done
                | TransferState::Error
                | TransferState::Cancelled
                | TransferState::Skipped
        )
    }
}

/// Answer to a conflict prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictChoice {
    /// Replace the existing file (merge into an existing folder).
    Overwrite,
    Skip,
    /// Use a free name such as `report (1).pdf`.
    Rename,
}

/// An entry inside a folder transfer that was deliberately not transferred.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedItem {
    /// Path relative to the transfer root, control characters escaped.
    pub path: String,
    pub reason: String,
}

/// Progress and outcome of one transfer. Mirrors `TransferStatus` in
/// docs/ipc.md (`skipped`, `files_done` and `conflict_name` are additions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferStatus {
    pub transfer_id: String,
    pub direction: TransferDirection,
    /// Top-level item name (display only, control characters escaped).
    pub name: String,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub state: TransferState,
    pub error: Option<String>,
    pub files_done: u64,
    /// Up to [`MAX_SKIPPED_RECORDED`] entries; `skipped_count` has the total.
    pub skipped: Vec<SkippedItem>,
    pub skipped_count: u64,
    /// While in `Conflict`: the existing destination name.
    pub conflict_name: Option<String>,
}

/// Receives every status change and throttled progress. Called from
/// transfer tasks; must not block.
pub type TransferSink = Arc<dyn Fn(&TransferStatus) + Send + Sync>;

struct Ctl {
    status: Mutex<TransferStatus>,
    cancel: CancellationToken,
    resolve: Mutex<Option<oneshot::Sender<ConflictChoice>>>,
    last_emit: Mutex<Instant>,
    state_tx: watch::Sender<TransferState>,
}

struct Inner {
    sink: TransferSink,
    sem: Arc<Semaphore>,
    map: Mutex<HashMap<String, Arc<Ctl>>>,
}

/// Runs and tracks transfers (one per connection, or one per app).
#[derive(Clone)]
pub struct TransferManager {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TransferManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferManager").finish_non_exhaustive()
    }
}

fn display_name(s: &str) -> String {
    s.chars()
        .take(255)
        .collect::<String>()
        .escape_debug()
        .to_string()
}

impl TransferManager {
    pub fn new(sink: TransferSink) -> Self {
        Self::with_concurrency(sink, DEFAULT_CONCURRENCY)
    }

    pub fn with_concurrency(sink: TransferSink, n: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                sink,
                sem: Arc::new(Semaphore::new(n.clamp(1, 16))),
                map: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn register(&self, direction: TransferDirection, name: &str) -> Arc<Ctl> {
        let id = uuid::Uuid::new_v4().to_string();
        let status = TransferStatus {
            transfer_id: id.clone(),
            direction,
            name: display_name(name),
            bytes_done: 0,
            bytes_total: None,
            state: TransferState::Queued,
            error: None,
            files_done: 0,
            skipped: Vec::new(),
            skipped_count: 0,
            conflict_name: None,
        };
        let (state_tx, _) = watch::channel(TransferState::Queued);
        let ctl = Arc::new(Ctl {
            status: Mutex::new(status),
            cancel: CancellationToken::new(),
            resolve: Mutex::new(None),
            last_emit: Mutex::new(Instant::now()),
            state_tx,
        });
        if let Ok(mut m) = self.inner.map.lock() {
            m.insert(id, ctl.clone());
        }
        ctl
    }

    fn ctl(&self, id: &str) -> Result<Arc<Ctl>> {
        self.inner
            .map
            .lock()
            .ok()
            .and_then(|m| m.get(id).cloned())
            .ok_or_else(|| Error::NotFound("transfer".into()))
    }

    /// Download remote files or folders into `local_dir` (which must exist).
    /// Returns one transfer id per remote path.
    pub fn download(
        &self,
        sftp: Arc<Sftp>,
        remote_paths: Vec<String>,
        local_dir: PathBuf,
    ) -> Result<Vec<String>> {
        if remote_paths.is_empty() || remote_paths.len() > MAX_ITEMS_PER_CALL {
            return Err(Error::InvalidInput(
                "wrong number of items to download".into(),
            ));
        }
        for p in &remote_paths {
            check_remote_path(p)?;
        }
        let root = local_dir
            .canonicalize()
            .map_err(|e| Error::io(&local_dir.display().to_string(), &e))?;
        if !root.is_dir() {
            return Err(Error::InvalidInput(
                "download target is not a folder".into(),
            ));
        }
        let mut ids = Vec::new();
        for remote in remote_paths {
            let ctl = self.register(
                TransferDirection::Download,
                remote_basename(&remote).unwrap_or(&remote),
            );
            ids.push(ctl.status_snapshot().transfer_id);
            let task = Task {
                ctl,
                sink: self.inner.sink.clone(),
            };
            let sem = self.inner.sem.clone();
            let sftp = sftp.clone();
            let root = root.clone();
            tokio::spawn(async move {
                task.emit(true);
                let r = task
                    .run(sem, async {
                        download_item(&task, &sftp, &remote, &root).await
                    })
                    .await;
                task.finish(r);
            });
        }
        Ok(ids)
    }

    /// Upload local files or folders into `remote_dir`. Returns one transfer
    /// id per local path.
    pub fn upload(
        &self,
        sftp: Arc<Sftp>,
        local_paths: Vec<PathBuf>,
        remote_dir: String,
    ) -> Result<Vec<String>> {
        if local_paths.is_empty() || local_paths.len() > MAX_ITEMS_PER_CALL {
            return Err(Error::InvalidInput(
                "wrong number of items to upload".into(),
            ));
        }
        check_remote_path(&remote_dir)?;
        let mut ids = Vec::new();
        for local in local_paths {
            let name = local
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ctl = self.register(TransferDirection::Upload, &name);
            ids.push(ctl.status_snapshot().transfer_id);
            let task = Task {
                ctl,
                sink: self.inner.sink.clone(),
            };
            let sem = self.inner.sem.clone();
            let sftp = sftp.clone();
            let remote_dir = remote_dir.clone();
            tokio::spawn(async move {
                task.emit(true);
                let r = task
                    .run(sem, async {
                        upload_item(&task, &sftp, &local, &remote_dir).await
                    })
                    .await;
                task.finish(r);
            });
        }
        Ok(ids)
    }

    /// Cancel a queued, running or conflicted transfer. Partial files are
    /// removed. Cancelling a finished transfer is a no-op.
    pub fn cancel(&self, id: &str) -> Result<()> {
        self.ctl(id)?.cancel.cancel();
        Ok(())
    }

    /// Answer a conflict prompt.
    pub fn resolve(&self, id: &str, choice: ConflictChoice) -> Result<()> {
        let ctl = self.ctl(id)?;
        let tx = ctl.resolve.lock().ok().and_then(|mut g| g.take());
        match tx {
            Some(tx) => {
                let _ = tx.send(choice);
                Ok(())
            }
            None => Err(Error::InvalidInput(
                "this transfer is not waiting for a conflict decision".into(),
            )),
        }
    }

    pub fn status(&self, id: &str) -> Option<TransferStatus> {
        self.ctl(id).ok().map(|c| c.status_snapshot())
    }

    pub fn all(&self) -> Vec<TransferStatus> {
        self.inner
            .map
            .lock()
            .map(|m| m.values().map(|c| c.status_snapshot()).collect())
            .unwrap_or_default()
    }

    /// Wait until the transfer reaches `state` or a final state.
    pub async fn wait_for(&self, id: &str, state: TransferState) -> Option<TransferStatus> {
        let ctl = self.ctl(id).ok()?;
        let mut rx = ctl.state_tx.subscribe();
        let _ = rx.wait_for(|s| *s == state || s.is_final()).await;
        Some(ctl.status_snapshot())
    }

    /// Wait until the transfer finished (done, error, cancelled, skipped).
    pub async fn wait(&self, id: &str) -> Option<TransferStatus> {
        let ctl = self.ctl(id).ok()?;
        let mut rx = ctl.state_tx.subscribe();
        let _ = rx.wait_for(|s| s.is_final()).await;
        Some(ctl.status_snapshot())
    }

    /// Drop finished transfers from the table.
    pub fn forget_finished(&self) {
        if let Ok(mut m) = self.inner.map.lock() {
            m.retain(|_, c| !c.status_snapshot().state.is_final());
        }
    }

    /// Cancel everything (e.g. when the connection closes).
    pub fn cancel_all(&self) {
        if let Ok(m) = self.inner.map.lock() {
            for c in m.values() {
                c.cancel.cancel();
            }
        }
    }
}

impl Ctl {
    fn status_snapshot(&self) -> TransferStatus {
        match self.status.lock() {
            Ok(s) => s.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }
}

/// What a finished transfer concluded.
enum Outcome {
    Done,
    Skipped,
}

struct Task {
    ctl: Arc<Ctl>,
    sink: TransferSink,
}

impl Task {
    fn update(&self, f: impl FnOnce(&mut TransferStatus)) {
        if let Ok(mut s) = self.ctl.status.lock() {
            f(&mut s);
        }
    }

    fn emit(&self, force: bool) {
        if !force {
            let Ok(mut last) = self.ctl.last_emit.lock() else {
                return;
            };
            if last.elapsed() < PROGRESS_INTERVAL {
                return;
            }
            *last = Instant::now();
        } else if let Ok(mut last) = self.ctl.last_emit.lock() {
            *last = Instant::now();
        }
        let s = self.ctl.status_snapshot();
        (self.sink)(&s);
    }

    fn set_state(&self, st: TransferState) {
        self.update(|s| s.state = st);
        self.ctl.state_tx.send_replace(st);
        self.emit(true);
    }

    fn cancelled(&self) -> bool {
        self.ctl.cancel.is_cancelled()
    }

    fn check(&self) -> Result<()> {
        if self.cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    fn add_bytes(&self, n: u64) {
        self.update(|s| s.bytes_done = s.bytes_done.saturating_add(n));
        self.emit(false);
    }

    fn file_done(&self) {
        self.update(|s| s.files_done += 1);
    }

    fn set_total(&self, total: u64) {
        self.update(|s| s.bytes_total = Some(total));
        self.emit(true);
    }

    fn skip(&self, path: &str, reason: &str) {
        self.update(|s| {
            s.skipped_count += 1;
            if s.skipped.len() < MAX_SKIPPED_RECORDED {
                s.skipped.push(SkippedItem {
                    path: display_name(path),
                    reason: reason.to_string(),
                });
            }
        });
    }

    async fn ask_conflict(&self, existing: &str) -> Result<ConflictChoice> {
        let (tx, rx) = oneshot::channel();
        if let Ok(mut g) = self.ctl.resolve.lock() {
            *g = Some(tx);
        }
        self.update(|s| s.conflict_name = Some(display_name(existing)));
        self.set_state(TransferState::Conflict);
        let choice = tokio::select! {
            c = rx => c.map_err(|_| Error::Cancelled)?,
            _ = self.ctl.cancel.cancelled() => return Err(Error::Cancelled),
        };
        self.update(|s| s.conflict_name = None);
        self.set_state(TransferState::Running);
        Ok(choice)
    }

    async fn run<F>(&self, sem: Arc<Semaphore>, work: F) -> Result<Outcome>
    where
        F: std::future::Future<Output = Result<Outcome>>,
    {
        let _permit = tokio::select! {
            p = sem.acquire_owned() => p.map_err(|_| Error::Cancelled)?,
            _ = self.ctl.cancel.cancelled() => return Err(Error::Cancelled),
        };
        self.set_state(TransferState::Running);
        tokio::select! {
            r = work => r,
            _ = self.ctl.cancel.cancelled() => Err(Error::Cancelled),
        }
    }

    fn finish(&self, r: Result<Outcome>) {
        if let Ok(mut g) = self.ctl.resolve.lock() {
            g.take();
        }
        match r {
            Ok(Outcome::Done) => self.set_state(TransferState::Done),
            Ok(Outcome::Skipped) => self.set_state(TransferState::Skipped),
            Err(Error::Cancelled) => self.set_state(TransferState::Cancelled),
            Err(e) => {
                let msg = e.to_string();
                self.update(|s| s.error = Some(msg));
                self.set_state(TransferState::Error);
            }
        }
    }
}

// ------------------------------------------------------------ local files

fn temp_name() -> String {
    format!(".termpeek-{}.part", uuid::Uuid::new_v4().simple())
}

/// Removes a partial file unless disarmed. Runs on drop so a cancelled
/// (dropped) transfer future cleans up too.
struct LocalPartGuard(Option<PathBuf>);

impl Drop for LocalPartGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

struct RemotePartGuard {
    sftp: Option<Arc<Sftp>>,
    path: String,
}

impl Drop for RemotePartGuard {
    fn drop(&mut self) {
        if let Some(sftp) = self.sftp.take() {
            let path = std::mem::take(&mut self.path);
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    let _ = sftp.raw.remove(path).await;
                });
            }
        }
    }
}

async fn create_local_new(path: &Path) -> Result<tokio::fs::File> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path)
        .await
        .map_err(|e| Error::io(&path.display().to_string(), &e))
}

#[cfg(test)]
mod mark_tests {
    use super::*;

    #[test]
    fn zone_identifier_stream_name_and_content() {
        assert_eq!(
            zone_identifier_path(Path::new("C:\\dl\\a.exe")),
            PathBuf::from("C:\\dl\\a.exe:Zone.Identifier")
        );
        assert_eq!(ZONE_IDENTIFIER, "[ZoneTransfer]\r\nZoneId=3\r\n");
        // Never fails or panics on platforms without the feature.
        #[cfg(not(windows))]
        mark_downloaded(Path::new("/nonexistent/file"));
    }
}

/// Local permissions for a downloaded file: owner read/write always,
/// group/other read only if the server had them; never execute, setuid,
/// setgid or sticky (S11).
pub fn local_mode_for(server_mode: Option<u32>) -> u32 {
    0o600 | (server_mode.unwrap_or(0) & 0o044)
}

/// Remote permissions for an uploaded file or folder.
pub fn remote_mode_for(local_mode: u32, is_dir: bool) -> u32 {
    let m = local_mode & 0o755;
    if is_dir {
        m | 0o700
    } else {
        m | 0o600
    }
}

#[cfg(unix)]
fn apply_local_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn apply_local_mode(_path: &Path, _mode: u32) {}

/// Canonical `parent/name` for a folder we created or reuse, verified to be
/// a real folder (not a link) directly inside `parent` and inside `root`.
fn local_dir_inside(root: &Path, parent: &Path, name: &str, may_exist: bool) -> Result<PathBuf> {
    let p = pathsafe::safe_local_path(parent, name)?;
    match std::fs::symlink_metadata(&p) {
        Ok(m) if m.is_dir() && may_exist => {}
        Ok(_) => {
            return Err(Error::AlreadyExists(format!(
                "{} already exists",
                display_name(name)
            )))
        }
        Err(_) => {
            std::fs::create_dir(&p).map_err(|e| Error::io(&p.display().to_string(), &e))?;
        }
    }
    let canon = p
        .canonicalize()
        .map_err(|e| Error::io(&p.display().to_string(), &e))?;
    if !canon.starts_with(root) || canon.parent() != Some(parent) {
        return Err(Error::InvalidInput(format!(
            "{} resolves outside the target folder",
            display_name(name)
        )));
    }
    Ok(canon)
}

fn free_local_name(dir: &Path, name: &str) -> Result<String> {
    let (stem, ext) = split_ext(name);
    for i in 1..1000 {
        let cand = format!("{stem} ({i}){ext}");
        if pathsafe::check_file_name(&cand, Platform::current()).is_err() {
            break;
        }
        if std::fs::symlink_metadata(dir.join(&cand)).is_err() {
            return Ok(cand);
        }
    }
    Err(Error::AlreadyExists(format!(
        "no free name for {}",
        display_name(name)
    )))
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

// ----------------------------------------------------------- download

async fn download_item(
    task: &Task,
    sftp: &Arc<Sftp>,
    remote: &str,
    root: &Path,
) -> Result<Outcome> {
    let name = remote_basename(remote)
        .ok_or_else(|| Error::InvalidInput("cannot download a root folder".into()))?
        .to_string();
    pathsafe::check_file_name(&name, Platform::current())?;
    let mut top = sftp
        .lstat_opt(remote)
        .await?
        .ok_or_else(|| Error::NotFound(display_name(remote)))?;
    if top.kind == FileKind::Symlink {
        // An explicitly chosen link to a file is fetched; never a folder.
        let target = sftp.stat(remote).await?;
        if target.kind != FileKind::File {
            return Err(Error::Unsupported(
                "symbolic links to folders are not downloaded".into(),
            ));
        }
        top = target;
    }
    if !matches!(top.kind, FileKind::File | FileKind::Dir) {
        return Err(Error::Unsupported("not a regular file or folder".into()));
    }

    let mut dest_name = name.clone();
    let mut overwrite = false;
    let existing = pathsafe::safe_local_path(root, &name)?;
    if std::fs::symlink_metadata(&existing).is_ok() {
        match task.ask_conflict(&name).await? {
            ConflictChoice::Skip => return Ok(Outcome::Skipped),
            ConflictChoice::Rename => dest_name = free_local_name(root, &name)?,
            ConflictChoice::Overwrite => overwrite = true,
        }
    }

    if top.kind == FileKind::File {
        task.set_total(top.size);
        download_file(task, sftp, remote, root, &dest_name, top.mode, overwrite).await?;
        task.file_done();
        return Ok(Outcome::Done);
    }

    // Folder: scan first (bounded), then create folders, then files.
    let plan = scan_remote_tree(task, sftp, remote).await?;
    task.set_total(plan.files.iter().map(|f| f.size).sum());
    let top_dir = local_dir_inside(root, root, &dest_name, overwrite)?;
    let mut dirs: HashMap<Vec<String>, PathBuf> = HashMap::new();
    dirs.insert(Vec::new(), top_dir);
    for rel in &plan.dirs {
        task.check()?;
        let Some((last, parent_rel)) = rel.split_last() else {
            continue;
        };
        let Some(parent) = dirs.get(parent_rel).cloned() else {
            continue; // parent was skipped
        };
        match local_dir_inside(root, &parent, last, overwrite) {
            Ok(p) => {
                dirs.insert(rel.clone(), p);
            }
            Err(e) => task.skip(&rel.join("/"), &e.to_string()),
        }
    }
    for f in &plan.files {
        task.check()?;
        let Some((last, parent_rel)) = f.rel.split_last() else {
            continue;
        };
        let Some(parent) = dirs.get(parent_rel) else {
            task.skip(&f.rel.join("/"), "its folder could not be created");
            continue;
        };
        match download_file(task, sftp, &f.remote, parent, last, f.mode, overwrite).await {
            Ok(()) => task.file_done(),
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e @ Error::Network(_)) | Err(e @ Error::Timeout(_)) => return Err(e),
            Err(e) => task.skip(&f.rel.join("/"), &e.to_string()),
        }
    }
    Ok(Outcome::Done)
}

struct RemoteFile {
    remote: String,
    rel: Vec<String>,
    size: u64,
    mode: Option<u32>,
}

struct RemotePlan {
    /// Relative folder paths, parents before children.
    dirs: Vec<Vec<String>>,
    files: Vec<RemoteFile>,
}

async fn scan_remote_tree(task: &Task, sftp: &Sftp, root: &str) -> Result<RemotePlan> {
    let mut plan = RemotePlan {
        dirs: Vec::new(),
        files: Vec::new(),
    };
    let mut queue: VecDeque<(String, Vec<String>)> = VecDeque::new();
    queue.push_back((root.to_string(), Vec::new()));
    let mut seen = 0usize;
    while let Some((dir, rel)) = queue.pop_front() {
        task.check()?;
        let (entries, truncated) = sftp.read_dir_raw(&dir, MAX_LIST_ENTRIES).await?;
        if truncated {
            task.skip(
                &rel.join("/"),
                "folder has too many entries; only the first part was transferred",
            );
        }
        for e in entries {
            seen += 1;
            if seen > MAX_TREE_ENTRIES {
                return Err(Error::InvalidInput(
                    "folder has too many entries to download in one go".into(),
                ));
            }
            let mut child_rel = rel.clone();
            child_rel.push(e.name.clone());
            let shown = child_rel.join("/");
            if let Err(err) = pathsafe::check_file_name(&e.name, Platform::current()) {
                task.skip(&shown, &err.to_string());
                continue;
            }
            match e.kind {
                FileKind::Symlink => task.skip(&shown, "symbolic link not followed"),
                FileKind::Other => task.skip(&shown, "not a regular file"),
                FileKind::Dir => {
                    if child_rel.len() > MAX_TREE_DEPTH {
                        task.skip(&shown, "folder is nested too deeply");
                        continue;
                    }
                    plan.dirs.push(child_rel.clone());
                    queue.push_back((join_remote(&dir, &e.name), child_rel));
                }
                FileKind::File => plan.files.push(RemoteFile {
                    remote: join_remote(&dir, &e.name),
                    rel: child_rel,
                    size: e.size,
                    mode: e.mode,
                }),
            }
        }
    }
    Ok(plan)
}

/// Download one remote file to `dir/name` via a temporary file.
async fn download_file(
    task: &Task,
    sftp: &Sftp,
    remote: &str,
    dir: &Path,
    name: &str,
    mode: Option<u32>,
    overwrite: bool,
) -> Result<()> {
    task.check()?;
    let final_path = pathsafe::safe_local_path(dir, name)?;
    if let Ok(m) = std::fs::symlink_metadata(&final_path) {
        if !overwrite || m.is_dir() {
            return Err(Error::AlreadyExists(display_name(name)));
        }
    }
    let temp = pathsafe::safe_local_path(dir, &temp_name())?;
    let mut file = create_local_new(&temp).await?;
    let mut guard = LocalPartGuard(Some(temp.clone()));

    let handle = sftp
        .raw
        .open(remote, OpenFlags::READ, FileAttributes::empty())
        .await
        .map_err(|e| sftp.err(remote, e))?
        .handle;
    let r = pipelined_read(task, sftp, remote, &handle, &mut file).await;
    let _ = sftp.raw.close(handle).await;
    r?;
    file.flush()
        .await
        .map_err(|e| Error::io(&temp.display().to_string(), &e))?;
    file.sync_all().await.ok();
    drop(file);
    apply_local_mode(&temp, local_mode_for(mode));

    // Re-check right before the rename: never replace a folder or (without
    // overwrite) anything that appeared meanwhile.
    if let Ok(m) = std::fs::symlink_metadata(&final_path) {
        if !overwrite || m.is_dir() {
            return Err(Error::AlreadyExists(display_name(name)));
        }
    }
    std::fs::rename(&temp, &final_path)
        .map_err(|e| Error::io(&final_path.display().to_string(), &e))?;
    guard.0 = None;
    mark_downloaded(&final_path);
    Ok(())
}

/// Content of the NTFS `Zone.Identifier` stream: ZoneId 3 = "Internet".
#[cfg(any(windows, test))]
const ZONE_IDENTIFIER: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

/// `<file>:Zone.Identifier`, the alternate data stream Windows reads for
/// Mark-of-the-Web (SmartScreen, Office Protected View).
#[cfg(any(windows, test))]
fn zone_identifier_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(":Zone.Identifier");
    PathBuf::from(s)
}

/// Marks a finished download as coming from the internet so the OS treats it with
/// suspicion (S11). Best effort: failures (FAT/exFAT volumes, network shares) are
/// only logged at debug level.
#[cfg(windows)]
fn mark_downloaded(path: &Path) {
    if let Err(e) = std::fs::write(zone_identifier_path(path), ZONE_IDENTIFIER) {
        log::debug!("could not write Zone.Identifier for a download: {e}");
    }
}

// TODO(macos): set the `com.apple.quarantine` xattr (flags;time;app;uuid, e.g.
// "0081;<hex time>;Termpeek;") once an xattr crate (or libc::setxattr) is an accepted
// dependency; neither is in the tree today, so macOS is not marked yet.
#[cfg(not(windows))]
fn mark_downloaded(_path: &Path) {}

async fn pipelined_read(
    task: &Task,
    sftp: &Sftp,
    remote: &str,
    handle: &russh_sftp::protocol::SftpHandle,
    file: &mut tokio::fs::File,
) -> Result<()> {
    type ReadJob = tokio::task::JoinHandle<
        std::result::Result<russh_sftp::protocol::Data, russh_sftp::client::error::Error>,
    >;
    let chunk = sftp.read_chunk;
    let mut inflight: VecDeque<(u64, ReadJob)> = VecDeque::new();
    let abort_all = |q: &mut VecDeque<(u64, ReadJob)>| {
        for (_, j) in q.drain(..) {
            j.abort();
        }
    };
    let mut next = 0u64;
    let mut written = 0u64;
    loop {
        while inflight.len() < REQUESTS_IN_FLIGHT {
            let raw = sftp.raw.clone();
            let h = handle.clone();
            let off = next;
            inflight.push_back((
                off,
                tokio::spawn(async move { raw.read(h, off, chunk).await }),
            ));
            next += u64::from(chunk);
        }
        let Some((_off, job)) = inflight.pop_front() else {
            break;
        };
        let res = tokio::select! {
            r = job => r,
            _ = task.ctl.cancel.cancelled() => {
                abort_all(&mut inflight);
                return Err(Error::Cancelled);
            }
        };
        let res = match res {
            Ok(r) => r,
            Err(_) => {
                abort_all(&mut inflight);
                return Err(Error::Internal("read task failed".into()));
            }
        };
        match res {
            Ok(data) => {
                let take = data.data.len().min(chunk as usize);
                let bytes = data.data.get(..take).unwrap_or_default();
                if bytes.is_empty() {
                    abort_all(&mut inflight);
                    break;
                }
                file.write_all(bytes)
                    .await
                    .map_err(|e| Error::io("writing the downloaded file", &e))?;
                written += bytes.len() as u64;
                task.add_bytes(bytes.len() as u64);
                if take < chunk as usize {
                    // Short read: re-request from where it stopped.
                    abort_all(&mut inflight);
                    next = written;
                }
            }
            Err(e) if is_status(&e, StatusCode::Eof) => {
                abort_all(&mut inflight);
                break;
            }
            Err(e) => {
                abort_all(&mut inflight);
                return Err(sftp.err(remote, e));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------- upload

enum LocalKind {
    Dir { mode: u32 },
    File { path: PathBuf, size: u64, mode: u32 },
}

struct LocalItem {
    rel: Vec<String>,
    kind: LocalKind,
}

struct LocalPlan {
    items: Vec<LocalItem>,
    skipped: Vec<(String, String)>,
}

#[cfg(unix)]
fn mode_of(m: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode()
}

#[cfg(not(unix))]
fn mode_of(m: &std::fs::Metadata) -> u32 {
    if m.is_dir() {
        0o755
    } else {
        0o644
    }
}

/// Walk a picked folder without following links out of it. Runs blocking.
fn scan_local_tree(root: &Path) -> Result<LocalPlan> {
    let canon_root = root
        .canonicalize()
        .map_err(|e| Error::io(&root.display().to_string(), &e))?;
    let mut plan = LocalPlan {
        items: Vec::new(),
        skipped: Vec::new(),
    };
    let mut stack: Vec<(PathBuf, Vec<String>)> = vec![(canon_root.clone(), Vec::new())];
    let mut seen = 0usize;
    while let Some((dir, rel)) = stack.pop() {
        let rd = std::fs::read_dir(&dir).map_err(|e| Error::io(&dir.display().to_string(), &e))?;
        for ent in rd {
            let ent = ent.map_err(|e| Error::io(&dir.display().to_string(), &e))?;
            seen += 1;
            if seen > MAX_TREE_ENTRIES {
                return Err(Error::InvalidInput(
                    "folder has too many entries to upload in one go".into(),
                ));
            }
            let os_name = ent.file_name();
            let mut child_rel = rel.clone();
            let Some(name) = os_name.to_str() else {
                child_rel.push(os_name.to_string_lossy().into_owned());
                plan.skipped
                    .push((child_rel.join("/"), "name is not valid UTF-8".into()));
                continue;
            };
            child_rel.push(name.to_string());
            let shown = child_rel.join("/");
            let path = ent.path();
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    plan.skipped
                        .push((shown, Error::io("reading", &e).to_string()));
                    continue;
                }
            };
            if meta.file_type().is_symlink() {
                match std::fs::canonicalize(&path) {
                    Ok(t) if t.starts_with(&canon_root) => match std::fs::metadata(&t) {
                        Ok(tm) if tm.is_file() => plan.items.push(LocalItem {
                            rel: child_rel,
                            kind: LocalKind::File {
                                path: t,
                                size: tm.len(),
                                mode: mode_of(&tm),
                            },
                        }),
                        Ok(_) => plan
                            .skipped
                            .push((shown, "symbolic link to a folder not followed".into())),
                        Err(_) => plan.skipped.push((shown, "broken symbolic link".into())),
                    },
                    Ok(_) => plan.skipped.push((
                        shown,
                        "symbolic link points outside the selected folder".into(),
                    )),
                    Err(_) => plan.skipped.push((shown, "broken symbolic link".into())),
                }
            } else if meta.is_dir() {
                if child_rel.len() > MAX_TREE_DEPTH {
                    plan.skipped
                        .push((shown, "folder is nested too deeply".into()));
                    continue;
                }
                plan.items.push(LocalItem {
                    rel: child_rel.clone(),
                    kind: LocalKind::Dir {
                        mode: mode_of(&meta),
                    },
                });
                stack.push((path, child_rel));
            } else if meta.is_file() {
                plan.items.push(LocalItem {
                    rel: child_rel,
                    kind: LocalKind::File {
                        path,
                        size: meta.len(),
                        mode: mode_of(&meta),
                    },
                });
            } else {
                plan.skipped.push((shown, "not a regular file".into()));
            }
        }
    }
    // Parents before children for folder creation.
    plan.items.sort_by_key(|i| i.rel.len());
    Ok(plan)
}

async fn free_remote_name(sftp: &Sftp, dir: &str, name: &str) -> Result<String> {
    let (stem, ext) = split_ext(name);
    for i in 1..1000 {
        let cand = format!("{stem} ({i}){ext}");
        if sftp.lstat_opt(&join_remote(dir, &cand)).await?.is_none() {
            return Ok(cand);
        }
    }
    Err(Error::AlreadyExists(format!(
        "no free name for {}",
        display_name(name)
    )))
}

async fn upload_item(
    task: &Task,
    sftp: &Arc<Sftp>,
    local: &Path,
    remote_dir: &str,
) -> Result<Outcome> {
    let name = local
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidInput("local name is not valid UTF-8".into()))?
        .to_string();
    if !sftp::is_plain_remote_name(&name) {
        return Err(Error::InvalidInput(
            "local name cannot be used remotely".into(),
        ));
    }
    let lmeta = std::fs::symlink_metadata(local)
        .map_err(|e| Error::io(&local.display().to_string(), &e))?;
    // A picked link is followed only to a regular file.
    let (is_dir, src, size, mode) = if lmeta.file_type().is_symlink() {
        let m = std::fs::metadata(local).map_err(|e| Error::io(&name, &e))?;
        if !m.is_file() {
            return Err(Error::Unsupported(
                "symbolic links to folders are not uploaded".into(),
            ));
        }
        (false, local.to_path_buf(), m.len(), mode_of(&m))
    } else if lmeta.is_dir() {
        (true, local.to_path_buf(), 0, mode_of(&lmeta))
    } else if lmeta.is_file() {
        (false, local.to_path_buf(), lmeta.len(), mode_of(&lmeta))
    } else {
        return Err(Error::Unsupported("not a regular file or folder".into()));
    };

    let dir = sftp.canonicalize(remote_dir).await?;
    let mut dest_name = name.clone();
    let mut overwrite = false;
    if sftp.lstat_opt(&join_remote(&dir, &name)).await?.is_some() {
        match task.ask_conflict(&name).await? {
            ConflictChoice::Skip => return Ok(Outcome::Skipped),
            ConflictChoice::Rename => dest_name = free_remote_name(sftp, &dir, &name).await?,
            ConflictChoice::Overwrite => overwrite = true,
        }
    }

    if !is_dir {
        task.set_total(size);
        upload_file(task, sftp, &src, &dir, &dest_name, mode, overwrite).await?;
        task.file_done();
        return Ok(Outcome::Done);
    }

    let root = src.clone();
    let plan = tokio::task::spawn_blocking(move || scan_local_tree(&root))
        .await
        .map_err(|_| Error::Internal("folder scan failed".into()))??;
    for (p, r) in &plan.skipped {
        task.skip(p, r);
    }
    let total: u64 = plan
        .items
        .iter()
        .map(|i| match &i.kind {
            LocalKind::File { size, .. } => *size,
            LocalKind::Dir { .. } => 0,
        })
        .sum();
    task.set_total(total);
    let top = join_remote(&dir, &dest_name);
    ensure_remote_dir(sftp, &top, mode, overwrite).await?;
    let mut failed_dirs: Vec<Vec<String>> = Vec::new();
    for item in &plan.items {
        task.check()?;
        let shown = item.rel.join("/");
        if failed_dirs.iter().any(|d| item.rel.starts_with(d)) {
            task.skip(&shown, "its folder could not be created");
            continue;
        }
        let Some((last, parent_rel)) = item.rel.split_last() else {
            continue;
        };
        if !sftp::is_plain_remote_name(last) {
            task.skip(&shown, "name cannot be used remotely");
            continue;
        }
        let mut parent = top.clone();
        for c in parent_rel {
            parent = join_remote(&parent, c);
        }
        match &item.kind {
            LocalKind::Dir { mode } => {
                if let Err(e) =
                    ensure_remote_dir(sftp, &join_remote(&parent, last), *mode, overwrite).await
                {
                    task.skip(&shown, &e.to_string());
                    failed_dirs.push(item.rel.clone());
                }
            }
            LocalKind::File { path, mode, .. } => {
                match upload_file(task, sftp, path, &parent, last, *mode, overwrite).await {
                    Ok(()) => task.file_done(),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e @ Error::Network(_)) | Err(e @ Error::Timeout(_)) => return Err(e),
                    Err(e) => task.skip(&shown, &e.to_string()),
                }
            }
        }
    }
    Ok(Outcome::Done)
}

async fn ensure_remote_dir(sftp: &Sftp, path: &str, mode: u32, may_exist: bool) -> Result<()> {
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(remote_mode_for(mode, true));
    match sftp.raw.mkdir(path, attrs).await {
        Ok(_) => Ok(()),
        Err(e) => match sftp.lstat_opt(path).await? {
            Some(ent) if ent.kind == FileKind::Dir && may_exist => Ok(()),
            Some(_) => Err(Error::AlreadyExists(display_name(path))),
            None => Err(sftp.err(path, e)),
        },
    }
}

async fn upload_file(
    task: &Task,
    sftp: &Arc<Sftp>,
    local: &Path,
    dir: &str,
    name: &str,
    mode: u32,
    overwrite: bool,
) -> Result<()> {
    task.check()?;
    let final_path = join_remote(dir, name);
    if !overwrite && sftp.lstat_opt(&final_path).await?.is_some() {
        return Err(Error::AlreadyExists(display_name(name)));
    }
    let mut src = tokio::fs::File::open(local)
        .await
        .map_err(|e| Error::io(&local.display().to_string(), &e))?;
    let temp = join_remote(dir, &temp_name());
    let mut attrs = FileAttributes::empty();
    attrs.permissions = Some(remote_mode_for(mode, false));
    let handle = sftp
        .raw
        .open(
            temp.as_str(),
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            attrs,
        )
        .await
        .map_err(|e| sftp.err(&final_path, e))?
        .handle;
    let mut guard = RemotePartGuard {
        sftp: Some(sftp.clone()),
        path: temp.clone(),
    };
    let r = pipelined_write(task, sftp, &final_path, &handle, &mut src).await;
    let closed = sftp.raw.close(handle).await;
    r?;
    closed.map_err(|e| sftp.err(&final_path, e))?;
    if overwrite {
        sftp.rename_replace(&temp, &final_path).await?;
    } else {
        sftp.rename(&temp, &final_path).await?;
    }
    guard.sftp = None;
    Ok(())
}

async fn pipelined_write(
    task: &Task,
    sftp: &Sftp,
    ctx: &str,
    handle: &russh_sftp::protocol::SftpHandle,
    src: &mut tokio::fs::File,
) -> Result<()> {
    let mut pending: VecDeque<(usize, russh_sftp::client::rawsession::PendingWrite)> =
        VecDeque::new();
    let mut buf = vec![0u8; sftp.write_chunk];
    let mut off = 0u64;
    loop {
        task.check()?;
        let n = src
            .read(&mut buf)
            .await
            .map_err(|e| Error::io("reading the local file", &e))?;
        if n == 0 {
            break;
        }
        let chunk = buf.get(..n).unwrap_or_default();
        let w = sftp
            .raw
            .write_nowait(handle, off, chunk)
            .map_err(|e| sftp.err(ctx, e))?;
        pending.push_back((n, w));
        off += n as u64;
        if pending.len() >= REQUESTS_IN_FLIGHT {
            if let Some((len, w)) = pending.pop_front() {
                await_write(task, sftp, ctx, w).await?;
                task.add_bytes(len as u64);
            }
        }
    }
    while let Some((len, w)) = pending.pop_front() {
        await_write(task, sftp, ctx, w).await?;
        task.add_bytes(len as u64);
    }
    Ok(())
}

async fn await_write(
    task: &Task,
    sftp: &Sftp,
    ctx: &str,
    w: russh_sftp::client::rawsession::PendingWrite,
) -> Result<()> {
    tokio::select! {
        r = w => r.map(|_| ()).map_err(|e| sftp.err(ctx, e)),
        _ = task.ctl.cancel.cancelled() => Err(Error::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_never_executable_or_setuid() {
        for m in [0o7777, 0o4755, 0o777, 0o100755, 0] {
            let l = local_mode_for(Some(m));
            assert_eq!(l & 0o7111, 0, "{m:o} -> {l:o}");
            assert_eq!(l & 0o600, 0o600);
        }
        assert_eq!(local_mode_for(None), 0o600);
        assert_eq!(remote_mode_for(0o4777, false), 0o755);
        assert_eq!(remote_mode_for(0o600, true), 0o700);
    }

    #[test]
    fn free_names() {
        assert_eq!(split_ext("a.tar.gz"), ("a.tar", ".gz"));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("r.txt"), b"x").unwrap();
        std::fs::write(d.path().join("r (1).txt"), b"x").unwrap();
        assert_eq!(free_local_name(d.path(), "r.txt").unwrap(), "r (2).txt");
    }

    #[cfg(unix)]
    #[test]
    fn local_scan_skips_links_leaving_tree() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("pick");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::write(d.path().join("outside.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(d.path().join("outside.txt"), root.join("out")).unwrap();
        std::os::unix::fs::symlink(root.join("a.txt"), root.join("sub/in")).unwrap();
        std::os::unix::fs::symlink(root.join("sub"), root.join("dirlink")).unwrap();
        let plan = scan_local_tree(&root).unwrap();
        let names: Vec<String> = plan.items.iter().map(|i| i.rel.join("/")).collect();
        assert!(names.contains(&"a.txt".to_string()));
        assert!(names.contains(&"sub".to_string()));
        assert!(names.contains(&"sub/in".to_string()));
        assert!(
            !names.iter().any(|n| n == "out" || n == "dirlink"),
            "{names:?}"
        );
        let skipped: Vec<&str> = plan.skipped.iter().map(|(p, _)| p.as_str()).collect();
        assert!(
            skipped.contains(&"out") && skipped.contains(&"dirlink"),
            "{skipped:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn local_dir_inside_refuses_links() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::os::unix::fs::symlink("/tmp", root.join("l")).unwrap();
        assert!(local_dir_inside(&root, &root, "l", true).is_err());
        assert!(local_dir_inside(&root, &root, "..", true).is_err());
        let ok = local_dir_inside(&root, &root, "new", false).unwrap();
        assert_eq!(ok, root.join("new"));
        assert!(local_dir_inside(&root, &root, "new", false).is_err());
        assert!(local_dir_inside(&root, &root, "new", true).is_ok());
    }
}
