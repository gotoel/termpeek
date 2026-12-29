//! Remote (SSH) and local (PTY, docs/design.md, "Local terminals") terminal panes. Both kinds share
//! one registry, so `pane_write` / `pane_resize` / `pane_close` work for
//! either.

use std::sync::{Arc, Mutex};

use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{State, Window};

use super::error::{AppError, AppResult, ErrorCode};
use super::types::{Id, IntegrationShell, LocalShell, PaneOpened};
use super::validate as v;
use crate::app::{blocking, AppCore};
use crate::local_pty;
use crate::logs::PaneLog;
use crate::registry::{lock, PaneIo, PaneTap};

pub async fn shell_open_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    cols: u16,
    rows: u16,
    data: Channel<InvokeResponseBody>,
) -> AppResult<PaneOpened> {
    let cid = v::id("connectionId", &connection_id)?;
    v::term_size(cols, rows)?;
    let conn = core.registry.conn(owner, &cid)?;
    core.registry.check_pane_capacity()?;
    let (shell, out) = conn.conn.open_shell(cols, rows).await?;
    let x11 = shell.x11_status();
    let name = conn
        .session_id
        .as_deref()
        .and_then(|id| core.sessions().ok()?.get(id).ok())
        .map(|s| s.name)
        .unwrap_or_else(|| conn.conn.info().host.clone());
    let tap = Arc::new(Mutex::new(PaneTap {
        log: PaneLog::new(core.logs.clone(), &name, cols),
        agent: None,
        cols,
    }));
    let pane = match core.registry.insert_pane(
        owner,
        PaneIo::Remote {
            conn_id: cid,
            shell,
            tap: tap.clone(),
        },
    ) {
        Ok(p) => p,
        Err(e) => return Err(e), // dropping `out` ends the channel's pump
    };
    if let Some(status) = x11 {
        conn.x11_opened(status);
    }
    core.registry
        .spawn_remote_pump(pane.id, out, data, conn.clone(), tap);
    Ok(PaneOpened {
        pane_id: pane.id.to_string(),
    })
}

pub async fn local_shell_list_impl(core: &Arc<AppCore>) -> AppResult<Vec<LocalShell>> {
    let specs = blocking(|| Ok(local_pty::discover())).await?;
    Ok(core.local_shells.refresh(specs))
}

pub async fn local_shell_open_impl(
    core: &Arc<AppCore>,
    owner: &str,
    shell_id: Id,
    cols: u16,
    rows: u16,
    data: Channel<InvokeResponseBody>,
) -> AppResult<PaneOpened> {
    // The id must be one local_shell_list minted; the program and its
    // arguments come from that Rust-side list only (S14).
    let sid = v::id("shellId", &shell_id)?;
    v::term_size(cols, rows)?;
    let spec = core.local_shells.get(&sid)?;
    core.registry.check_pane_capacity()?;
    let (pane_io, out) = blocking(move || local_pty::spawn(&spec, cols, rows)).await?;
    let pane = match core.registry.insert_pane(owner, PaneIo::Local(pane_io)) {
        Ok(p) => p,
        Err(e) => return Err(e),
    };
    core.registry.spawn_local_pump(pane.id, out, data);
    Ok(PaneOpened {
        pane_id: pane.id.to_string(),
    })
}

pub async fn pane_write_impl(
    core: &Arc<AppCore>,
    owner: &str,
    pane_id: Id,
    data: Vec<u8>,
) -> AppResult<()> {
    let id = v::id("paneId", &pane_id)?;
    if data.len() > v::MAX_PANE_WRITE {
        return Err(AppError::invalid("data: too large"));
    }
    let pane = core.registry.pane(owner, &id)?;
    if data.is_empty() {
        return Ok(());
    }
    match &pane.io {
        PaneIo::Remote { shell, .. } => shell.write(&data).await.map_err(AppError::from),
        PaneIo::Local(_) => {
            blocking(move || match &pane.io {
                PaneIo::Local(p) => p.write(&data),
                PaneIo::Remote { .. } => Ok(()),
            })
            .await
        }
    }
}

pub async fn pane_resize_impl(
    core: &Arc<AppCore>,
    owner: &str,
    pane_id: Id,
    cols: u16,
    rows: u16,
) -> AppResult<()> {
    let id = v::id("paneId", &pane_id)?;
    v::term_size(cols, rows)?;
    let pane = core.registry.pane(owner, &id)?;
    match &pane.io {
        PaneIo::Remote { shell, tap, .. } => {
            shell.resize(cols, rows).await?;
            lock(tap).resize(cols);
        }
        PaneIo::Local(p) => p.resize(cols, rows)?,
    }
    Ok(())
}

pub async fn pane_close_impl(core: &Arc<AppCore>, owner: &str, pane_id: Id) -> AppResult<()> {
    let id = v::id("paneId", &pane_id)?;
    core.registry.close_pane(owner, &id).await
}

/// Sends the OSC 7 prompt hook (docs/design.md, "Files and folder tracking") to a remote pane. The hook text
/// is fixed by termpeek-core; nothing from the frontend is written to the shell.
pub async fn shell_integration_enable_impl(
    core: &Arc<AppCore>,
    owner: &str,
    pane_id: Id,
    shell: Option<IntegrationShell>,
) -> AppResult<()> {
    let id = v::id("paneId", &pane_id)?;
    let pane = core.registry.pane(owner, &id)?;
    let PaneIo::Remote {
        conn_id, shell: sh, ..
    } = &pane.io
    else {
        return Err(AppError::new(
            ErrorCode::Unsupported,
            "Shell integration is only available for SSH terminals.",
        ));
    };
    let kind = match shell {
        Some(IntegrationShell::Bash) => termpeek_core::ShellKind::Bash,
        Some(IntegrationShell::Zsh) => termpeek_core::ShellKind::Zsh,
        Some(IntegrationShell::Fish) => termpeek_core::ShellKind::Fish,
        None => {
            let conn = core.registry.conn(owner, conn_id)?;
            conn.conn.detect_login_shell().await?.ok_or_else(|| {
                AppError::new(
                    ErrorCode::Unsupported,
                    "The remote login shell is not bash, zsh or fish; choose one explicitly.",
                )
            })?
        }
    };
    sh.enable_folder_tracking(kind).await?;
    Ok(())
}

/// `data` carries raw terminal bytes (`ArrayBuffer` on the JS side).
#[tauri::command]
pub async fn shell_open(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    cols: u16,
    rows: u16,
    data: Channel,
) -> AppResult<PaneOpened> {
    shell_open_impl(&core, window.label(), connection_id, cols, rows, data).await
}

#[tauri::command]
pub async fn local_shell_list(core: State<'_, Arc<AppCore>>) -> AppResult<Vec<LocalShell>> {
    local_shell_list_impl(&core).await
}

#[tauri::command]
pub async fn local_shell_open(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    shell_id: Id,
    cols: u16,
    rows: u16,
    data: Channel,
) -> AppResult<PaneOpened> {
    local_shell_open_impl(&core, window.label(), shell_id, cols, rows, data).await
}

#[tauri::command]
pub async fn pane_write(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    pane_id: Id,
    data: Vec<u8>,
) -> AppResult<()> {
    pane_write_impl(&core, window.label(), pane_id, data).await
}

#[tauri::command]
pub async fn pane_resize(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    pane_id: Id,
    cols: u16,
    rows: u16,
) -> AppResult<()> {
    pane_resize_impl(&core, window.label(), pane_id, cols, rows).await
}

#[tauri::command]
pub async fn pane_close(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    pane_id: Id,
) -> AppResult<()> {
    pane_close_impl(&core, window.label(), pane_id).await
}

#[tauri::command]
pub async fn shell_integration_enable(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    pane_id: Id,
    shell: Option<IntegrationShell>,
) -> AppResult<()> {
    shell_integration_enable_impl(&core, window.label(), pane_id, shell).await
}
