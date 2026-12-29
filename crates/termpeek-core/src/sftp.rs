//! SFTP (docs/design.md, "Files and folder tracking", S11): one `sftp` subsystem channel per connection.
//!
//! [`Connection::sftp`](crate::Connection::sftp) opens the channel lazily
//! and reopens it if it died; [`Sftp`] offers the browsing operations
//! (canonicalise, list, stat, mkdir, rename, delete). File and folder
//! transfers live in [`crate::transfer`].
//!
//! Everything the server sends is data. Listings are bounded
//! ([`MAX_LIST_ENTRIES`], plus a cap on `readdir` rounds so a server cannot
//! keep us looping), server error text is sanitised and truncated before it
//! reaches an error message, and names are returned exactly as sent (so they
//! can be used for later operations) but never interpreted locally: every
//! local write goes through [`crate::pathsafe`] in the transfer code.
//! Recursive delete never follows symlinks and refuses entry names that
//! could address anything outside the folder being deleted.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::client::Msg;
use russh::Channel;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::rawsession::Limits;
use russh_sftp::client::RawSftpSession;
use russh_sftp::protocol::{FileAttributes, FileType, StatusCode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::auth::sanitize_server_text;
use crate::error::{Error, Result};

/// Most entries returned by one [`Sftp::list`]; the listing is then marked
/// truncated.
pub const MAX_LIST_ENTRIES: usize = 10_000;
/// Longest remote path accepted from the caller.
pub const MAX_REMOTE_PATH: usize = 4096;
/// Symlink targets resolved per listing (one round trip each).
pub const MAX_READLINKS_PER_LIST: usize = 256;
/// Entries visited by one recursive delete or transfer scan.
pub const MAX_TREE_ENTRIES: usize = 100_000;
/// Folder depth for recursive operations.
pub const MAX_TREE_DEPTH: usize = 64;
/// Reply timeout for a single SFTP request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Chunk size used when the server does not announce limits (the SFTP v3
/// minimum every server must accept).
const DEFAULT_CHUNK: u32 = 32 * 1024;
/// Upper bound for read/write chunks even if the server allows more.
const MAX_CHUNK: u32 = 64 * 1024;
/// `readdir` replies with no entries tolerated before giving up.
const MAX_EMPTY_READDIR: usize = 16;

/// Kind of a remote entry. Mirrors `FileEntry.kind` in docs/ipc.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

impl FileKind {
    /// Wire name used in docs/ipc.md.
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::File => "file",
            FileKind::Dir => "dir",
            FileKind::Symlink => "symlink",
            FileKind::Other => "other",
        }
    }

    fn from_attrs(a: &FileAttributes) -> Self {
        match a.permissions {
            None => FileKind::Other,
            Some(p) => match FileType::from(p) {
                FileType::Dir => FileKind::Dir,
                FileType::File => FileKind::File,
                FileType::Symlink => FileKind::Symlink,
                FileType::Other => FileKind::Other,
            },
        }
    }
}

/// One remote entry. Mirrors `FileEntry` in docs/ipc.md. `name` and
/// `link_target` are server-supplied data: render them as plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<u64>,
    /// Permission bits only (`& 0o7777`).
    pub mode: Option<u32>,
    pub link_target: Option<String>,
}

impl FileEntry {
    pub(crate) fn from_attrs(name: String, a: &FileAttributes) -> Self {
        Self {
            name,
            kind: FileKind::from_attrs(a),
            size: a.size.unwrap_or(0),
            modified: a.mtime.map(u64::from),
            mode: a.permissions.map(|p| p & 0o7777),
            link_target: None,
        }
    }
}

/// Result of [`Sftp::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Canonical (absolute) path of the folder as reported by the server.
    pub path: String,
    /// Folders first, then by name. `.` and `..` are omitted.
    pub entries: Vec<FileEntry>,
    /// True if the folder had more than the requested maximum.
    pub truncated: bool,
}

/// Validate a remote path supplied by the caller (frontend).
pub fn check_remote_path(p: &str) -> Result<()> {
    if p.is_empty() {
        return Err(Error::InvalidInput("remote path is empty".into()));
    }
    if p.len() > MAX_REMOTE_PATH {
        return Err(Error::InvalidInput("remote path is too long".into()));
    }
    if p.contains('\0') {
        return Err(Error::InvalidInput("remote path contains NUL".into()));
    }
    Ok(())
}

/// Join a remote folder and a single entry name with `/`.
pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Last component of a remote path (trailing slashes ignored), if any.
pub fn remote_basename(path: &str) -> Option<&str> {
    let t = path.trim_end_matches('/');
    let name = t.rsplit('/').next()?;
    if name.is_empty() || name == "." || name == ".." {
        None
    } else {
        Some(name)
    }
}

/// Parent folder of a remote path (`/` for top-level entries).
pub fn remote_parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => t[..i].to_string(),
        None => ".".into(),
    }
}

/// A server-supplied entry name that may be appended to a remote folder
/// path for a follow-up operation without addressing anything else.
pub(crate) fn is_plain_remote_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

fn show(s: &str) -> String {
    sanitize_server_text(s, 200).escape_debug().to_string()
}

/// Map an SFTP client error to a user-safe error. `ctx` names the path or
/// operation; server-supplied messages are sanitised and truncated.
pub(crate) fn map_err(ctx: &str, e: SftpError) -> Error {
    let ctx = show(ctx);
    match e {
        SftpError::Status(s) => match s.status_code {
            StatusCode::NoSuchFile => Error::NotFound(ctx),
            StatusCode::PermissionDenied => Error::PermissionDenied(ctx),
            StatusCode::OpUnsupported => {
                Error::Unsupported(format!("{ctx}: not supported by the server"))
            }
            StatusCode::NoConnection | StatusCode::ConnectionLost => {
                Error::Network(format!("{ctx}: SFTP connection lost"))
            }
            StatusCode::Eof => Error::Network(format!("{ctx}: unexpected end of file")),
            _ => {
                let msg = sanitize_server_text(&s.error_message, 160);
                let msg = msg.trim();
                if msg.is_empty() {
                    Error::PermissionDenied(format!("{ctx}: the server refused the operation"))
                } else {
                    Error::PermissionDenied(format!(
                        "{ctx}: the server refused the operation ({})",
                        msg.escape_debug()
                    ))
                }
            }
        },
        SftpError::Timeout => Error::Timeout(format!("SFTP request for {ctx}")),
        SftpError::Limited(_) => Error::InvalidInput(format!("{ctx}: exceeds the server's limits")),
        SftpError::IO(_) | SftpError::UnexpectedPacket | SftpError::UnexpectedBehavior(_) => {
            Error::Network(format!("{ctx}: SFTP channel failed"))
        }
    }
}

pub(crate) fn is_status(e: &SftpError, code: StatusCode) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == code)
}

/// Marks the session dead when the underlying stream ends or fails, so
/// [`Connection::sftp`](crate::Connection::sftp) can reopen it.
struct Watched<S> {
    inner: S,
    dead: Arc<AtomicBool>,
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        match &r {
            Poll::Ready(Ok(())) if buf.filled().len() == before && buf.remaining() > 0 => {
                self.dead.store(true, Ordering::SeqCst)
            }
            Poll::Ready(Err(_)) => self.dead.store(true, Ordering::SeqCst),
            _ => {}
        }
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Err(_)) = &r {
            self.dead.store(true, Ordering::SeqCst);
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.dead.store(true, Ordering::SeqCst);
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// An SFTP session. Cheap to share behind an `Arc`; all methods take
/// `&self` and may run concurrently (requests are multiplexed).
pub struct Sftp {
    pub(crate) raw: Arc<RawSftpSession>,
    dead: Arc<AtomicBool>,
    pub(crate) read_chunk: u32,
    pub(crate) write_chunk: usize,
    posix_rename: bool,
}

impl std::fmt::Debug for Sftp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sftp")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

/// Open the `sftp` subsystem on a fresh session channel.
pub(crate) async fn open_on_channel(mut ch: Channel<Msg>) -> Result<Sftp> {
    let mut early = Vec::new();
    ch.request_subsystem(true, "sftp").await?;
    let ok = tokio::time::timeout(
        REQUEST_TIMEOUT,
        crate::shell::wait_reply(&mut ch, &mut early),
    )
    .await
    .map_err(|_| Error::Timeout("starting SFTP".into()))??;
    if !ok {
        let _ = ch.close().await;
        return Err(Error::Unsupported(
            "the server refused the SFTP subsystem".into(),
        ));
    }
    // Window adjustments and similar are harmless; payload before the
    // client's INIT is not.
    if early.iter().any(|m| {
        matches!(
            m,
            russh::ChannelMsg::Data { .. }
                | russh::ChannelMsg::ExtendedData { .. }
                | russh::ChannelMsg::Eof
        )
    }) {
        let _ = ch.close().await;
        return Err(Error::Network(
            "server sent data before the SFTP handshake".into(),
        ));
    }
    Sftp::from_stream(ch.into_stream()).await
}

impl Sftp {
    /// Run the SFTP protocol over any byte stream (normally a subsystem
    /// channel; also useful for tests and proxies).
    pub async fn from_stream<S>(stream: S) -> Result<Sftp>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let dead = Arc::new(AtomicBool::new(false));
        let watched = Watched {
            inner: stream,
            dead: dead.clone(),
        };
        let cfg = russh_sftp::client::Config {
            request_timeout_secs: REQUEST_TIMEOUT.as_secs(),
            ..Default::default()
        };
        let mut raw = RawSftpSession::new_with_config(watched, cfg);
        let version = tokio::time::timeout(REQUEST_TIMEOUT, raw.init())
            .await
            .map_err(|_| Error::Timeout("SFTP handshake".into()))?
            .map_err(|e| map_err("SFTP handshake", e))?;
        let has = |name: &str, ver: &str| version.extensions.get(name).is_some_and(|v| v == ver);
        let mut read_chunk = DEFAULT_CHUNK;
        let mut write_chunk = DEFAULT_CHUNK;
        if has(russh_sftp::extensions::LIMITS, "1") {
            if let Ok(l) = raw.limits().await {
                let limits = Limits::from(l);
                raw.set_limits(limits);
                let clamp = |v: Option<u64>| {
                    v.map(|v| u32::try_from(v).unwrap_or(MAX_CHUNK).clamp(1024, MAX_CHUNK))
                        .unwrap_or(DEFAULT_CHUNK)
                };
                read_chunk = clamp(limits.read_len);
                write_chunk = clamp(limits.write_len);
                // A write packet carries ~64 bytes of framing besides the data.
                if let Some(p) = limits.packet_len {
                    let p = u32::try_from(p).unwrap_or(u32::MAX).saturating_sub(1024);
                    write_chunk = write_chunk.min(p.max(1024));
                }
            }
        }
        Ok(Sftp {
            raw: Arc::new(raw),
            dead,
            read_chunk,
            write_chunk: write_chunk as usize,
            posix_rename: has(russh_sftp::extensions::POSIX_RENAME, "1"),
        })
    }

    /// True once the channel ended; [`Connection::sftp`](crate::Connection::sftp)
    /// then opens a new one.
    pub fn is_closed(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    /// Close the channel.
    pub fn close(&self) {
        self.dead.store(true, Ordering::SeqCst);
        let _ = self.raw.close_session();
    }

    fn note(&self, e: &SftpError) {
        if matches!(e, SftpError::IO(_) | SftpError::UnexpectedBehavior(_)) {
            self.dead.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn err(&self, ctx: &str, e: SftpError) -> Error {
        self.note(&e);
        map_err(ctx, e)
    }

    /// Resolve `path` (relative to the login folder, `.` = home) to an
    /// absolute path as the server sees it.
    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        check_remote_path(path)?;
        let name = self
            .raw
            .realpath(path)
            .await
            .map_err(|e| self.err(path, e))?;
        let p = name
            .files
            .into_iter()
            .next()
            .map(|f| f.filename)
            .ok_or_else(|| Error::Network("server sent an empty path".into()))?;
        check_remote_path(&p).map_err(|_| Error::Network("server sent an unusable path".into()))?;
        Ok(p)
    }

    /// Attributes of `path`, following symlinks.
    pub async fn stat(&self, path: &str) -> Result<FileEntry> {
        check_remote_path(path)?;
        let a = self.raw.stat(path).await.map_err(|e| self.err(path, e))?;
        Ok(FileEntry::from_attrs(
            remote_basename(path).unwrap_or(path).to_string(),
            &a.attrs,
        ))
    }

    /// Attributes of `path` itself (a symlink is reported as a symlink).
    pub async fn lstat(&self, path: &str) -> Result<FileEntry> {
        check_remote_path(path)?;
        let a = self.raw.lstat(path).await.map_err(|e| self.err(path, e))?;
        let mut e =
            FileEntry::from_attrs(remote_basename(path).unwrap_or(path).to_string(), &a.attrs);
        if e.kind == FileKind::Symlink {
            e.link_target = self.read_link(path).await.ok();
        }
        Ok(e)
    }

    /// `Ok(None)` if nothing exists at `path`.
    pub(crate) async fn lstat_opt(&self, path: &str) -> Result<Option<FileEntry>> {
        match self.raw.lstat(path).await {
            Ok(a) => Ok(Some(FileEntry::from_attrs(
                remote_basename(path).unwrap_or(path).to_string(),
                &a.attrs,
            ))),
            Err(e) if is_status(&e, StatusCode::NoSuchFile) => Ok(None),
            Err(e) => Err(self.err(path, e)),
        }
    }

    /// Target of a symlink, as text. Data only: never followed locally.
    pub async fn read_link(&self, path: &str) -> Result<String> {
        check_remote_path(path)?;
        let n = self
            .raw
            .readlink(path)
            .await
            .map_err(|e| self.err(path, e))?;
        n.files
            .into_iter()
            .next()
            .map(|f| sanitize_server_text(&f.filename, MAX_REMOTE_PATH))
            .ok_or_else(|| Error::Network("server sent an empty link target".into()))
    }

    /// List a folder: canonical path, up to [`MAX_LIST_ENTRIES`] entries.
    pub async fn list(&self, path: &str) -> Result<Listing> {
        self.list_bounded(path, MAX_LIST_ENTRIES).await
    }

    /// [`Sftp::list`] with an explicit entry cap (at most
    /// [`MAX_LIST_ENTRIES`]).
    pub async fn list_bounded(&self, path: &str, max: usize) -> Result<Listing> {
        let canonical = self.canonicalize(path).await?;
        let (mut entries, truncated) = self
            .read_dir_raw(&canonical, max.min(MAX_LIST_ENTRIES))
            .await?;
        let mut links = 0;
        for e in entries.iter_mut() {
            if e.kind == FileKind::Symlink && links < MAX_READLINKS_PER_LIST {
                links += 1;
                e.link_target = self.read_link(&join_remote(&canonical, &e.name)).await.ok();
            }
        }
        entries.sort_by(|a, b| {
            (b.kind == FileKind::Dir)
                .cmp(&(a.kind == FileKind::Dir))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Listing {
            path: canonical,
            entries,
            truncated,
        })
    }

    /// Raw directory read with `readdir`-supplied (lstat-like) attributes,
    /// no symlink resolution, no sorting. Bounded by `max` entries and by
    /// the number of empty replies.
    pub(crate) async fn read_dir_raw(
        &self,
        path: &str,
        max: usize,
    ) -> Result<(Vec<FileEntry>, bool)> {
        check_remote_path(path)?;
        let handle = self
            .raw
            .opendir(path)
            .await
            .map_err(|e| self.err(path, e))?
            .handle;
        let mut entries = Vec::new();
        let mut truncated = false;
        let mut empty_rounds = 0;
        let result = loop {
            match self.raw.readdir(handle.clone()).await {
                Ok(name) => {
                    if name.files.is_empty() {
                        empty_rounds += 1;
                        if empty_rounds > MAX_EMPTY_READDIR {
                            break Err(Error::Network(
                                "server keeps sending empty folder listings".into(),
                            ));
                        }
                        continue;
                    }
                    for f in name.files {
                        if f.filename == "." || f.filename == ".." {
                            continue;
                        }
                        if entries.len() >= max {
                            truncated = true;
                            break;
                        }
                        entries.push(FileEntry::from_attrs(f.filename, &f.attrs));
                    }
                    if truncated {
                        break Ok(());
                    }
                }
                Err(e) if is_status(&e, StatusCode::Eof) => break Ok(()),
                Err(e) => break Err(self.err(path, e)),
            }
        };
        let _ = self.raw.close(handle).await;
        result.map(|()| (entries, truncated))
    }

    /// Create a folder.
    pub async fn mkdir(&self, path: &str) -> Result<()> {
        check_remote_path(path)?;
        self.raw
            .mkdir(path, FileAttributes::empty())
            .await
            .map(|_| ())
            .map_err(|e| self.err(path, e))
    }

    /// Rename or move. Fails if `to` exists (SFTP v3 semantics).
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        check_remote_path(from)?;
        check_remote_path(to)?;
        self.raw
            .rename(from, to)
            .await
            .map(|_| ())
            .map_err(|e| self.err(from, e))
    }

    /// Rename replacing an existing file at `to` (atomic with the OpenSSH
    /// `posix-rename` extension, otherwise remove-then-rename). Never
    /// replaces a folder.
    pub(crate) async fn rename_replace(&self, from: &str, to: &str) -> Result<()> {
        if self.posix_rename {
            if let Some(e) = self.lstat_opt(to).await? {
                if e.kind == FileKind::Dir {
                    return Err(Error::AlreadyExists(format!("{} is a folder", show(to))));
                }
            }
            return self
                .raw
                .posix_rename(from, to)
                .await
                .map(|_| ())
                .map_err(|e| self.err(to, e));
        }
        match self.lstat_opt(to).await? {
            Some(e) if e.kind == FileKind::Dir => {
                return Err(Error::AlreadyExists(format!("{} is a folder", show(to))))
            }
            Some(_) => self.remove_file(to).await?,
            None => {}
        }
        self.rename(from, to).await
    }

    /// Remove a file or symlink (a symlink itself, never its target).
    pub async fn remove_file(&self, path: &str) -> Result<()> {
        check_remote_path(path)?;
        self.raw
            .remove(path)
            .await
            .map(|_| ())
            .map_err(|e| self.err(path, e))
    }

    /// Remove an empty folder.
    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        check_remote_path(path)?;
        self.raw
            .rmdir(path)
            .await
            .map(|_| ())
            .map_err(|e| self.err(path, e))
    }

    /// Delete `path`. A file or symlink is removed directly (a symlink is
    /// never followed). A folder needs `recursive`; its contents are removed
    /// depth first, each child re-checked with `lstat` so a symlink is
    /// unlinked rather than descended into, and entry names that could
    /// address anything outside the folder (`..`, `/`) abort the delete.
    pub async fn remove(&self, path: &str, recursive: bool) -> Result<()> {
        check_remote_path(path)?;
        if remote_basename(path).is_none() {
            return Err(Error::InvalidInput(
                "refusing to delete a root or relative-only path".into(),
            ));
        }
        let e = self
            .lstat_opt(path)
            .await?
            .ok_or_else(|| Error::NotFound(show(path)))?;
        if e.kind != FileKind::Dir {
            return self.remove_file(path).await;
        }
        if !recursive {
            return self.remove_dir(path).await;
        }
        let mut visited = 0usize;
        self.remove_tree(path.to_string(), &mut visited).await
    }

    async fn remove_tree(&self, root: String, visited: &mut usize) -> Result<()> {
        // Iterative post-order: (path, depth, children_done).
        let mut stack: Vec<(String, usize, bool)> = vec![(root, 0, false)];
        while let Some((dir, depth, done)) = stack.pop() {
            if done {
                self.remove_dir(&dir).await?;
                continue;
            }
            if depth > MAX_TREE_DEPTH {
                return Err(Error::InvalidInput(
                    "folder tree is too deep to delete".into(),
                ));
            }
            let (entries, truncated) = self.read_dir_raw(&dir, MAX_LIST_ENTRIES).await?;
            let mut subdirs = Vec::new();
            for ent in entries {
                *visited += 1;
                if *visited > MAX_TREE_ENTRIES {
                    return Err(Error::InvalidInput(
                        "folder has too many entries to delete in one go".into(),
                    ));
                }
                if !is_plain_remote_name(&ent.name) {
                    return Err(Error::InvalidInput(format!(
                        "server listed an unsafe name {} in {}; nothing more was deleted",
                        show(&ent.name),
                        show(&dir)
                    )));
                }
                let child = join_remote(&dir, &ent.name);
                // Never trust readdir's type: re-check the entry itself.
                match self.lstat_opt(&child).await? {
                    Some(c) if c.kind == FileKind::Dir => subdirs.push(child),
                    Some(_) => self.remove_file(&child).await?,
                    None => {}
                }
            }
            // Truncated listing: read this folder again after its subfolders
            // are gone; otherwise remove it then.
            stack.push((dir, depth, !truncated));
            stack.extend(subdirs.into_iter().map(|s| (s, depth + 1, false)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_path_helpers() {
        assert_eq!(join_remote("/a", "b"), "/a/b");
        assert_eq!(join_remote("/", "b"), "/b");
        assert_eq!(remote_basename("/a/b/"), Some("b"));
        assert_eq!(remote_basename("/"), None);
        assert_eq!(remote_basename("/a/.."), None);
        assert_eq!(remote_basename("x"), Some("x"));
        assert_eq!(remote_parent("/a/b"), "/a");
        assert_eq!(remote_parent("/a"), "/");
        assert_eq!(remote_parent("a"), ".");
        assert!(check_remote_path("").is_err());
        assert!(check_remote_path("a\0b").is_err());
        assert!(check_remote_path(&"a".repeat(MAX_REMOTE_PATH + 1)).is_err());
        assert!(check_remote_path("/home/x y").is_ok());
    }

    #[test]
    fn plain_names() {
        for bad in ["", ".", "..", "a/b", "../x", "/abs", "nul\0"] {
            assert!(!is_plain_remote_name(bad), "{bad:?}");
        }
        assert!(is_plain_remote_name("..hidden"));
        assert!(is_plain_remote_name("a\\b"));
    }

    #[test]
    fn kinds_from_mode() {
        let mut a = FileAttributes::empty();
        a.permissions = Some(0o040755);
        assert_eq!(FileKind::from_attrs(&a), FileKind::Dir);
        a.permissions = Some(0o100644);
        assert_eq!(FileKind::from_attrs(&a), FileKind::File);
        a.permissions = Some(0o120777);
        assert_eq!(FileKind::from_attrs(&a), FileKind::Symlink);
        a.permissions = Some(0o020666);
        assert_eq!(FileKind::from_attrs(&a), FileKind::Other);
        a.permissions = Some(0o104755);
        let e = FileEntry::from_attrs("x".into(), &a);
        assert_eq!(e.mode, Some(0o4755));
    }

    #[test]
    fn server_error_text_is_sanitised() {
        let e = map_err(
            "/x\u{1b}[2J",
            SftpError::Status(russh_sftp::protocol::Status {
                id: 1,
                status_code: StatusCode::Failure,
                error_message: "bad\u{1b}]0;title\u{7} thing".into(),
                language_tag: String::new(),
            }),
        );
        let s = e.to_string();
        assert!(!s.contains('\u{1b}') && !s.contains('\u{7}'), "{s:?}");
    }
}
