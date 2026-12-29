//! Port forwards over termpeek-core's `Forwards` (docs/design.md, "Port forwarding", S8).
//!
//! Only forwards saved in the connection's session can run: the frontend
//! names a forward by id, and the spec (bind address, target, the
//! `allowNonLoopback` opt-in) is read from termpeek-store, never from the
//! frontend. A non-loopback bind without the opt-in is refused here and
//! again by termpeek-core. Status changes go out as `forward` events on the
//! connection's channel.

use std::sync::Arc;

use tauri::{State, Window};

use super::error::{AppError, AppResult};
use super::types::{ForwardState, ForwardStatus, Id};
use super::validate as v;
use crate::app::AppCore;
use crate::registry::ConnEntry;

/// The connection and the stored forward it may run.
fn lookup(
    core: &AppCore,
    owner: &str,
    connection_id: &str,
    forward_id: &str,
) -> AppResult<(Arc<ConnEntry>, termpeek_store::Forward)> {
    let cid = v::id("connectionId", connection_id)?;
    let fid = v::id("forwardId", forward_id)?.hyphenated().to_string();
    let conn = core.registry.conn(owner, &cid)?;
    let sid = conn
        .session_id
        .clone()
        .ok_or_else(|| AppError::not_found("forward"))?;
    let session = core.sessions()?.get(&sid)?;
    let fwd = session
        .forwards
        .into_iter()
        .find(|f| f.id == fid)
        .ok_or_else(|| AppError::not_found("forward"))?;
    Ok((conn, fwd))
}

/// termpeek-core spec from a stored forward (S8 checks included).
pub fn spec_for(f: &termpeek_store::Forward) -> AppResult<termpeek_core::ForwardSpec> {
    if !f.allow_non_loopback && !v::is_loopback(&f.bind_host) {
        return Err(AppError::new(
            super::ErrorCode::PermissionDenied,
            "This tunnel listens on an address other people's computers can reach. \
             Allow that explicitly in the tunnel's settings first.",
        ));
    }
    let spec = termpeek_core::ForwardSpec {
        id: f.id.clone(),
        kind: match f.kind {
            termpeek_store::ForwardKind::Local => termpeek_core::ForwardKind::Local,
            termpeek_store::ForwardKind::Remote => termpeek_core::ForwardKind::Remote,
            termpeek_store::ForwardKind::Dynamic => termpeek_core::ForwardKind::Dynamic,
        },
        bind_host: f.bind_host.clone(),
        bind_port: f.bind_port,
        target_host: f.target_host.clone(),
        target_port: f.target_port,
        allow_non_loopback: f.allow_non_loopback,
    };
    spec.validate()?;
    Ok(spec)
}

pub async fn forward_start_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    forward_id: Id,
) -> AppResult<ForwardStatus> {
    let (conn, fwd) = lookup(core, owner, &connection_id, &forward_id)?;
    let spec = spec_for(&fwd)?;
    let st = conn.forwards.start(spec).await?;
    Ok((&st).into())
}

pub async fn forward_stop_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
    forward_id: Id,
) -> AppResult<()> {
    let (conn, fwd) = lookup(core, owner, &connection_id, &forward_id)?;
    match conn.forwards.stop(&fwd.id).await {
        Ok(()) => Ok(()),
        // Never started: already stopped.
        Err(e) if e.code() == termpeek_core::ErrorCode::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// One status per forward saved in the session, in the session's order;
/// forwards never started report `stopped`.
pub async fn forwards_status_impl(
    core: &Arc<AppCore>,
    owner: &str,
    connection_id: Id,
) -> AppResult<Vec<ForwardStatus>> {
    let cid = v::id("connectionId", &connection_id)?;
    let conn = core.registry.conn(owner, &cid)?;
    let Some(sid) = conn.session_id.clone() else {
        return Ok(Vec::new());
    };
    let session = core.sessions()?.get(&sid)?;
    Ok(session
        .forwards
        .iter()
        .map(|f| match conn.forwards.status_of(&f.id) {
            Some(st) => (&st).into(),
            None => ForwardStatus {
                forward_id: f.id.clone(),
                state: ForwardState::Stopped,
                error: None,
                bound_port: None,
                bytes_in: 0,
                bytes_out: 0,
                connections: 0,
            },
        })
        .collect())
}

/// Starts the session's `autoStart` forwards after connect, in the
/// background. Failures show up as `forward` events in state `error`.
pub fn auto_start(core: &Arc<AppCore>, entry: &Arc<ConnEntry>, session_id: &str) {
    let Ok(session) = core.sessions().and_then(|s| Ok(s.get(session_id)?)) else {
        return;
    };
    let wanted: Vec<termpeek_store::Forward> = session
        .forwards
        .into_iter()
        .filter(|f| f.auto_start)
        .collect();
    if wanted.is_empty() {
        return;
    }
    let entry = entry.clone();
    tokio::spawn(async move {
        for f in wanted {
            match spec_for(&f) {
                Ok(spec) => {
                    // Errors are reported through the forward sink as well.
                    if let Err(e) = entry.forwards.start(spec).await {
                        log::info!("auto-start of a tunnel failed: {e}");
                    }
                }
                Err(e) => entry.events.emit(&super::types::ConnEvent::Forward {
                    status: ForwardStatus {
                        forward_id: f.id.clone(),
                        state: ForwardState::Error,
                        error: Some(e.message),
                        bound_port: None,
                        bytes_in: 0,
                        bytes_out: 0,
                        connections: 0,
                    },
                }),
            }
        }
    });
}

#[tauri::command]
pub async fn forward_start(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    forward_id: Id,
) -> AppResult<()> {
    forward_start_impl(&core, window.label(), connection_id, forward_id)
        .await
        .map(|_| ())
}

#[tauri::command]
pub async fn forward_stop(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
    forward_id: Id,
) -> AppResult<()> {
    forward_stop_impl(&core, window.label(), connection_id, forward_id).await
}

#[tauri::command]
pub async fn forwards_status(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
) -> AppResult<Vec<ForwardStatus>> {
    forwards_status_impl(&core, window.label(), connection_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fwd(bind: &str, allow: bool) -> termpeek_store::Forward {
        termpeek_store::Forward {
            id: termpeek_store::new_id(),
            kind: termpeek_store::ForwardKind::Local,
            bind_host: bind.into(),
            bind_port: 8080,
            target_host: Some("db".into()),
            target_port: Some(5432),
            auto_start: false,
            allow_non_loopback: allow,
        }
    }

    #[test]
    fn non_loopback_needs_the_flag() {
        assert!(spec_for(&fwd("127.0.0.1", false)).is_ok());
        assert!(spec_for(&fwd("::1", false)).is_ok());
        let e = spec_for(&fwd("0.0.0.0", false)).unwrap_err();
        assert_eq!(e.code, super::super::ErrorCode::PermissionDenied);
        let s = spec_for(&fwd("0.0.0.0", true)).unwrap();
        assert!(s.allow_non_loopback);
    }
}
