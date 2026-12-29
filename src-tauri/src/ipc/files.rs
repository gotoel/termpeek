//! SFTP browser, transfers and native file pickers.
//!
//! Local paths never cross IPC (ipc.md "Files"): `pick_upload_files` and
//! `pick_download_dir` open native dialogs from Rust and return a single-use
//! token; `sftp_upload` / `sftp_download` redeem that token (single use).
//! Remote paths are validated as strings (bounded, no NUL or control
//! characters) and passed to the server as data; termpeek-core applies the S11
//! rules to every server-supplied name written locally. Transfer progress
//! goes out as `transfer` events on the connection's channel.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State, Window};
use tauri_plugin_dialog::DialogExt;

use super::error::{AppError, AppResult};
use super::types::{ConflictChoice, FileEntry, Id, PickedDir, PickedFiles, SftpListing};
use super::validate as v;
use crate::app::{blocking, AppCore, Pick};

// ---------------------------------------------------------------- picks

fn display_name(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// Registers files the user chose in a native dialog. Only absolute paths of
/// regular files are kept. `None` if nothing usable was chosen.
pub fn register_upload(
    core: &AppCore,
    owner: &str,
    paths: Vec<PathBuf>,
) -> AppResult<Option<PickedFiles>> {
    if paths.len() > termpeek_core::transfer::MAX_ITEMS_PER_CALL {
        return Err(AppError::invalid("too many files selected (at most 1000)"));
    }
    let files: Vec<PathBuf> = paths
        .into_iter()
        .filter(|p| p.is_absolute() && p.is_file())
        .collect();
    if files.is_empty() {
        return Ok(None);
    }
    let names = files.iter().map(|p| display_name(p)).collect();
    let token = core.picks.insert(owner, Pick::Upload(files));
    Ok(Some(PickedFiles {
        token: token.to_string(),
        names,
    }))
}

/// Registers files and folders dropped from the OS onto the window. Only
/// absolute paths of existing files or folders are kept; the upload itself
/// applies the usual rules (links to folders refused, links inside folders
/// skipped, bounded tree scan, conflict prompt). `None` if nothing usable.
pub fn register_drop(
    core: &AppCore,
    owner: &str,
    paths: Vec<PathBuf>,
) -> AppResult<Option<PickedFiles>> {
    if paths.len() > termpeek_core::transfer::MAX_ITEMS_PER_CALL {
        return Err(AppError::invalid("too many items dropped (at most 1000)"));
    }
    let items: Vec<PathBuf> = paths
        .into_iter()
        .filter(|p| p.is_absolute() && (p.is_file() || p.is_dir()))
        .collect();
    if items.is_empty() {
        return Ok(None);
    }
    let names = items.iter().map(|p| display_name(p)).collect();
    let token = core.picks.insert(owner, Pick::Upload(items));
    Ok(Some(PickedFiles {
        token: token.to_string(),
        names,
    }))
}

/// Registers a folder the user chose as a download target.
pub fn register_download_dir(
    core: &AppCore,
    owner: &str,
    dir: PathBuf,
) -> AppResult<Option<PickedDir>> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Ok(None);
    }
    let label = display_name(&dir);
    let token = core.picks.insert(owner, Pick::DownloadDir(dir));
    Ok(Some(PickedDir {
        token: token.to_string(),
        label,
    }))
}

/// Checks that `token` is a live pick of the wanted kind without redeeming it.
fn check_pick(core: &AppCore, owner: &str, token: &str, upload: bool) -> AppResult<()> {
    let id = v::id("pickToken", token)?;
    let kind_ok = core.picks.with(owner, &id, |p| {
        matches!(
            (p, upload),
            (Pick::Upload(_), true) | (Pick::DownloadDir(_), false)
        )
    })?;
    if !kind_ok {
        return Err(AppError::invalid("pickToken: wrong kind of selection"));
    }
    Ok(())
}

#[tauri::command]
pub async fn pick_upload_files(
    core: State<'_, Arc<AppCore>>,
    app: AppHandle,
    window: Window,
) -> AppResult<Option<PickedFiles>> {
    let parent = window.clone();
    let picked = blocking(move || {
        Ok(app
            .dialog()
            .file()
            .set_parent(&parent)
            .set_title("Choose files to upload")
            .blocking_pick_files())
    })
    .await?;
    let Some(picked) = picked else {
        return Ok(None);
    };
    let paths = picked
        .into_iter()
        .filter_map(|f| f.into_path().ok())
        .collect();
    register_upload(&core, window.label(), paths)
}

#[tauri::command]
pub async fn pick_download_dir(
    core: State<'_, Arc<AppCore>>,
    app: AppHandle,
    window: Window,
) -> AppResult<Option<PickedDir>> {
    let parent = window.clone();
    let picked = blocking(move || {
        Ok(app
            .dialog()
            .file()
            .set_parent(&parent)
            .set_title("Choose a download folder")
            .blocking_pick_folder())
    })
    .await?;
    match picked.and_then(|f| f.into_path().ok()) {
        Some(dir) => register_download_dir(&core, window.label(), dir),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------- drag and drop

/// OS drag-and-drop as seen by the webview. Positions are CSS pixels from
/// the window's top-left corner. Paths never appear here: a drop carries a
/// single-use upload token (as `pick_upload_files` returns) and bare names.
///
/// Tauri also emits its own `tauri://drag-drop` events with full paths to JS
/// listeners; the capability file grants no `core:event` permission, so the
/// webview cannot subscribe to them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DropEvent {
    Enter {
        x: f64,
        y: f64,
        count: usize,
    },
    Over {
        x: f64,
        y: f64,
    },
    Leave,
    Drop {
        token: Id,
        names: Vec<String>,
        x: f64,
        y: f64,
    },
}

/// One drop channel per window (the latest `drop_subscribe` wins).
#[derive(Default)]
pub struct DropHub {
    subs: Mutex<HashMap<String, Channel<DropEvent>>>,
}

impl DropHub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Channel<DropEvent>>> {
        self.subs.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self, owner: &str, ch: Channel<DropEvent>) {
        self.lock().insert(owner.to_string(), ch);
    }

    pub fn forget_owner(&self, owner: &str) {
        self.lock().remove(owner);
    }

    pub fn is_subscribed(&self, owner: &str) -> bool {
        self.lock().contains_key(owner)
    }

    fn send(&self, owner: &str, ev: DropEvent) {
        let mut subs = self.lock();
        let dead = subs.get(owner).is_some_and(|ch| ch.send(ev).is_err());
        if dead {
            subs.remove(owner);
        }
    }

    /// Turns a native drag-and-drop event into a [`DropEvent`] for `owner`.
    /// Dropped paths become a pick token only if the window listens.
    /// `scale` converts the physical position to CSS pixels.
    pub fn handle(&self, core: &AppCore, owner: &str, ev: &tauri::DragDropEvent, scale: f64) {
        if !self.is_subscribed(owner) {
            return;
        }
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let pos = |p: &tauri::PhysicalPosition<f64>| (p.x / scale, p.y / scale);
        let out = match ev {
            tauri::DragDropEvent::Enter { paths, position } => {
                let (x, y) = pos(position);
                DropEvent::Enter {
                    x,
                    y,
                    count: paths.len(),
                }
            }
            tauri::DragDropEvent::Over { position } => {
                let (x, y) = pos(position);
                DropEvent::Over { x, y }
            }
            tauri::DragDropEvent::Drop { paths, position } => {
                let (x, y) = pos(position);
                match register_drop(core, owner, paths.clone()) {
                    Ok(Some(p)) => DropEvent::Drop {
                        token: p.token,
                        names: p.names,
                        x,
                        y,
                    },
                    Ok(None) => DropEvent::Leave,
                    Err(e) => {
                        log::warn!("drop ignored: {}", e.message);
                        DropEvent::Leave
                    }
                }
            }
            _ => DropEvent::Leave,
        };
        self.send(owner, out);
    }
}

/// Subscribes the calling window to OS drag-and-drop events.
#[tauri::command]
pub async fn drop_subscribe(
    drops: State<'_, Arc<DropHub>>,
    window: Window,
    events: Channel<DropEvent>,
) -> AppResult<()> {
    drops.subscribe(window.label(), events);
    Ok(())
}

// ---------------------------------------------------------------- SFTP

async fn sftp_of(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: &str,
) -> AppResult<(Arc<crate::registry::ConnEntry>, Arc<termpeek_core::Sftp>)> {
    let cid = v::id("connectionId", connection_id)?;
    let conn = core.registry.conn(owner, &cid)?;
    let sftp = conn.conn.sftp().await?;
    Ok((conn, sftp))
}

pub async fn sftp_list_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    path: String,
) -> AppResult<SftpListing> {
    v::id("connectionId", &connection_id)?;
    v::remote_path("path", &path)?;
    let (_, sftp) = sftp_of(core, owner, &connection_id).await?;
    let l = sftp.list(&path).await?;
    Ok(SftpListing {
        path: l.path,
        entries: l.entries.into_iter().map(FileEntry::from).collect(),
        truncated: l.truncated,
    })
}

pub async fn sftp_mkdir_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    path: String,
) -> AppResult<()> {
    v::id("connectionId", &connection_id)?;
    v::remote_path("path", &path)?;
    let (_, sftp) = sftp_of(core, owner, &connection_id).await?;
    Ok(sftp.mkdir(&path).await?)
}

pub async fn sftp_rename_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    from: String,
    to: String,
) -> AppResult<()> {
    v::id("connectionId", &connection_id)?;
    v::remote_path("from", &from)?;
    v::remote_path("to", &to)?;
    let (_, sftp) = sftp_of(core, owner, &connection_id).await?;
    Ok(sftp.rename(&from, &to).await?)
}

/// Recursive delete never follows symlinks (termpeek-core) and is bounded in
/// depth and entry count.
pub async fn sftp_delete_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    path: String,
    recursive: bool,
) -> AppResult<()> {
    v::id("connectionId", &connection_id)?;
    v::remote_path("path", &path)?;
    let (_, sftp) = sftp_of(core, owner, &connection_id).await?;
    Ok(sftp.remove(&path, recursive).await?)
}

pub async fn sftp_upload_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    pick_token: Id,
    remote_dir: String,
) -> AppResult<Vec<Id>> {
    v::id("connectionId", &connection_id)?;
    v::remote_path("remoteDir", &remote_dir)?;
    check_pick(core, owner, &pick_token, true)?;
    let (conn, sftp) = sftp_of(core, owner, &connection_id).await?;
    let token = v::id("pickToken", &pick_token)?;
    let Pick::Upload(paths) = core.picks.take(owner, &token)? else {
        return Err(AppError::invalid("pickToken: wrong kind of selection"));
    };
    conn.transfers.forget_finished();
    Ok(conn.transfers.upload(sftp, paths, remote_dir)?)
}

pub async fn sftp_download_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    remote_paths: Vec<String>,
    pick_token: Id,
) -> AppResult<Vec<Id>> {
    v::id("connectionId", &connection_id)?;
    if remote_paths.is_empty() || remote_paths.len() > termpeek_core::transfer::MAX_ITEMS_PER_CALL {
        return Err(AppError::invalid("remotePaths: must have 1 to 1000 items"));
    }
    for p in &remote_paths {
        v::remote_path("remotePaths", p)?;
    }
    check_pick(core, owner, &pick_token, false)?;
    let (conn, sftp) = sftp_of(core, owner, &connection_id).await?;
    let token = v::id("pickToken", &pick_token)?;
    let Pick::DownloadDir(dir) = core.picks.take(owner, &token)? else {
        return Err(AppError::invalid("pickToken: wrong kind of selection"));
    };
    conn.transfers.forget_finished();
    Ok(conn.transfers.download(sftp, remote_paths, dir)?)
}

pub async fn transfer_cancel_impl(
    core: &Arc<AppCore>,
    owner: &str,
    transfer_id: Id,
) -> AppResult<()> {
    let tid = v::id("transferId", &transfer_id)?.hyphenated().to_string();
    let conn = core.registry.conn_for_transfer(owner, &tid)?;
    Ok(conn.transfers.cancel(&tid)?)
}

pub async fn transfer_resolve_impl(
    core: &Arc<AppCore>,
    owner: &str,
    transfer_id: Id,
    choice: ConflictChoice,
) -> AppResult<()> {
    let tid = v::id("transferId", &transfer_id)?.hyphenated().to_string();
    let conn = core.registry.conn_for_transfer(owner, &tid)?;
    let choice = match choice {
        ConflictChoice::Overwrite => termpeek_core::ConflictChoice::Overwrite,
        ConflictChoice::Skip => termpeek_core::ConflictChoice::Skip,
        ConflictChoice::Rename => termpeek_core::ConflictChoice::Rename,
    };
    Ok(conn.transfers.resolve(&tid, choice)?)
}

#[tauri::command]
pub async fn sftp_list(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    path: String,
) -> AppResult<SftpListing> {
    sftp_list_impl(&core, window.label(), connection_id, path).await
}

#[tauri::command]
pub async fn sftp_mkdir(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    path: String,
) -> AppResult<()> {
    sftp_mkdir_impl(&core, window.label(), connection_id, path).await
}

#[tauri::command]
pub async fn sftp_rename(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    from: String,
    to: String,
) -> AppResult<()> {
    sftp_rename_impl(&core, window.label(), connection_id, from, to).await
}

#[tauri::command]
pub async fn sftp_delete(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    path: String,
    recursive: bool,
) -> AppResult<()> {
    sftp_delete_impl(&core, window.label(), connection_id, path, recursive).await
}

#[tauri::command]
pub async fn sftp_upload(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    pick_token: Id,
    remote_dir: String,
) -> AppResult<Vec<Id>> {
    sftp_upload_impl(&core, window.label(), connection_id, pick_token, remote_dir).await
}

#[tauri::command]
pub async fn sftp_download(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    remote_paths: Vec<String>,
    pick_token: Id,
) -> AppResult<Vec<Id>> {
    sftp_download_impl(
        &core,
        window.label(),
        connection_id,
        remote_paths,
        pick_token,
    )
    .await
}

#[tauri::command]
pub async fn transfer_cancel(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    transfer_id: Id,
) -> AppResult<()> {
    transfer_cancel_impl(&core, window.label(), transfer_id).await
}

#[tauri::command]
pub async fn transfer_resolve(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    transfer_id: Id,
    choice: ConflictChoice,
) -> AppResult<()> {
    transfer_resolve_impl(&core, window.label(), transfer_id, choice).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tauri::{DragDropEvent, PhysicalPosition};

    fn core() -> (Arc<AppCore>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = crate::app::AppConfig::demo(dir.path().join("cfg"));
        cfg.token_ttl = Duration::from_secs(60);
        (Arc::new(AppCore::open(cfg)), dir)
    }

    fn sink() -> (Channel<DropEvent>, Arc<Mutex<Vec<serde_json::Value>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let ch = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(j) = body {
                s.lock().unwrap().push(serde_json::from_str(&j).unwrap());
            }
            Ok(())
        });
        (ch, seen)
    }

    #[test]
    fn drop_mints_a_single_use_token_without_paths() {
        let (core, dir) = core();
        let local = dir.path().join("local");
        std::fs::create_dir_all(local.join("folder")).unwrap();
        let file = local.join("notes.txt");
        std::fs::write(&file, b"x").unwrap();
        let hub = DropHub::default();
        let at = PhysicalPosition::new(200.0, 100.0);

        // Not subscribed: nothing minted.
        hub.handle(
            &core,
            "main",
            &DragDropEvent::Drop {
                paths: vec![file.clone()],
                position: at,
            },
            2.0,
        );
        assert!(core.picks.is_empty());

        let (ch, seen) = sink();
        hub.subscribe("main", ch);
        hub.handle(
            &core,
            "main",
            &DragDropEvent::Enter {
                paths: vec![file.clone()],
                position: at,
            },
            2.0,
        );
        hub.handle(&core, "main", &DragDropEvent::Over { position: at }, 2.0);
        hub.handle(
            &core,
            "main",
            &DragDropEvent::Drop {
                paths: vec![
                    file.clone(),
                    local.join("folder"),
                    local.join("missing.txt"),
                    PathBuf::from("relative.txt"),
                ],
                position: at,
            },
            2.0,
        );
        let evs = seen.lock().unwrap().clone();
        assert_eq!(evs[0]["kind"], "enter");
        assert_eq!(evs[0]["count"], 1);
        assert_eq!(evs[1]["kind"], "over");
        assert_eq!(evs[1]["x"], 100.0);
        assert_eq!(evs[1]["y"], 50.0);
        assert_eq!(evs[2]["kind"], "drop");
        assert_eq!(evs[2]["names"], serde_json::json!(["notes.txt", "folder"]));
        let all = serde_json::to_string(&evs).unwrap();
        assert!(
            !all.contains(local.to_str().unwrap()),
            "no local path: {all}"
        );

        // The token is an upload pick of this window only, and single use.
        let tok = evs[2]["token"].as_str().unwrap().to_string();
        check_pick(&core, "main", &tok, true).unwrap();
        assert!(check_pick(&core, "main", &tok, false).is_err());
        assert!(check_pick(&core, "other", &tok, true).is_err());
        let id = v::id("pickToken", &tok).unwrap();
        let Pick::Upload(paths) = core.picks.take("main", &id).unwrap() else {
            panic!("wrong kind")
        };
        assert_eq!(paths, vec![file, local.join("folder")]);
        assert!(core.picks.take("main", &id).is_err());

        // Nothing usable: a leave, no token.
        hub.handle(
            &core,
            "main",
            &DragDropEvent::Drop {
                paths: vec![local.join("missing.txt")],
                position: at,
            },
            1.0,
        );
        assert_eq!(seen.lock().unwrap().last().unwrap()["kind"], "leave");
        assert!(core.picks.is_empty());

        hub.forget_owner("main");
        assert!(!hub.is_subscribed("main"));
    }

    #[test]
    fn drop_is_bounded() {
        let (core, _dir) = core();
        let many = vec![PathBuf::from("/x"); termpeek_core::transfer::MAX_ITEMS_PER_CALL + 1];
        assert!(register_drop(&core, "main", many).is_err());
    }
}
