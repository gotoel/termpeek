//! Sessions, folders and saved credentials, over termpeek-store.
//!
//! Every store call runs on a blocking thread: they write files, and the
//! credential calls may wait on an OS keychain unlock prompt.

use std::sync::Arc;

use secrecy::SecretString;
use tauri::State;

use super::error::{AppError, AppResult};
use super::types::{AuthConfig, Id, Session};
use super::validate as v;
use crate::app::{blocking, AppCore};

pub async fn sessions_list_impl(core: &Arc<AppCore>) -> AppResult<Vec<Session>> {
    let store = core.sessions()?;
    Ok(store.list().into_iter().map(Session::from).collect())
}

/// `credentialId` from the frontend is always dropped: only `credential_set`
/// and `credential_clear` change credentials (ipc.md), so a compromised UI
/// cannot point one session at another session's secret.
pub async fn session_save_impl(core: &Arc<AppCore>, mut session: Session) -> AppResult<Session> {
    v::session(&session)?;
    session.auth = match session.auth {
        AuthConfig::Key {
            key_path,
            cert_path,
            ..
        } => AuthConfig::Key {
            key_path,
            cert_path,
            credential_id: None,
        },
        AuthConfig::Password { .. } => AuthConfig::Password {
            credential_id: None,
        },
        other => other,
    };
    let store = core.sessions()?;
    let saved = blocking(move || store.save(session.into()).map_err(AppError::from)).await?;
    Ok(saved.into())
}

pub async fn session_delete_impl(core: &Arc<AppCore>, id: Id) -> AppResult<()> {
    v::id("id", &id)?;
    let store = core.sessions()?;
    blocking(move || store.delete(&id).map_err(AppError::from)).await
}

pub async fn folder_rename_impl(core: &Arc<AppCore>, from: String, to: String) -> AppResult<()> {
    v::folder("from", &from)?;
    v::folder("to", &to)?;
    if from.is_empty() || to.is_empty() {
        return Err(AppError::invalid("the root folder cannot be renamed"));
    }
    let store = core.sessions()?;
    blocking(move || store.folder_rename(&from, &to).map_err(AppError::from)).await
}

pub async fn folder_delete_impl(core: &Arc<AppCore>, path: String) -> AppResult<()> {
    v::folder("path", &path)?;
    if path.is_empty() {
        return Err(AppError::invalid("the root folder cannot be deleted"));
    }
    let store = core.sessions()?;
    blocking(move || store.folder_delete(&path).map_err(AppError::from)).await
}

/// The only inbound secret path (docs/security-requirements.md S1). The secret is moved straight
/// into a zeroizing `SecretString`, written to the OS store (S2: refused with
/// `storeUnavailable` when there is none, never written to a file) and never
/// returned or logged.
pub async fn credential_set_impl(
    core: &Arc<AppCore>,
    session_id: Id,
    secret: String,
) -> AppResult<Id> {
    v::id("sessionId", &session_id)?;
    v::secret("secret", &secret)?;
    let secret = SecretString::from(secret);
    let store = core.sessions()?;
    blocking(move || {
        store
            .set_credential(&session_id, secret)
            .map_err(AppError::from)
    })
    .await
}

pub async fn credential_clear_impl(core: &Arc<AppCore>, session_id: Id) -> AppResult<()> {
    v::id("sessionId", &session_id)?;
    let store = core.sessions()?;
    blocking(move || store.clear_credential(&session_id).map_err(AppError::from)).await
}

#[tauri::command]
pub async fn sessions_list(core: State<'_, Arc<AppCore>>) -> AppResult<Vec<Session>> {
    sessions_list_impl(&core).await
}

#[tauri::command]
pub async fn session_save(core: State<'_, Arc<AppCore>>, session: Session) -> AppResult<Session> {
    session_save_impl(&core, session).await
}

#[tauri::command]
pub async fn session_delete(core: State<'_, Arc<AppCore>>, id: Id) -> AppResult<()> {
    session_delete_impl(&core, id).await
}

#[tauri::command]
pub async fn folder_rename(
    core: State<'_, Arc<AppCore>>,
    from: String,
    to: String,
) -> AppResult<()> {
    folder_rename_impl(&core, from, to).await
}

#[tauri::command]
pub async fn folder_delete(core: State<'_, Arc<AppCore>>, path: String) -> AppResult<()> {
    folder_delete_impl(&core, path).await
}

#[tauri::command]
pub async fn credential_set(
    core: State<'_, Arc<AppCore>>,
    session_id: Id,
    secret: String,
) -> AppResult<Id> {
    credential_set_impl(&core, session_id, secret).await
}

#[tauri::command]
pub async fn credential_clear(core: State<'_, Arc<AppCore>>, session_id: Id) -> AppResult<()> {
    credential_clear_impl(&core, session_id).await
}
