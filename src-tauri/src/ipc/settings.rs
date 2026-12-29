//! Appearance and terminal settings, over termpeek-store.

use std::sync::Arc;

use tauri::State;

use super::error::{AppError, AppResult};
use super::types::Settings;
use super::validate as v;
use crate::app::{blocking, AppCore};

pub async fn settings_get_impl(core: &Arc<AppCore>) -> AppResult<Settings> {
    Ok(core.settings()?.get().into())
}

pub async fn settings_set_impl(core: &Arc<AppCore>, settings: Settings) -> AppResult<()> {
    v::settings(&settings)?;
    let store = core.settings()?;
    let core = core.clone();
    blocking(move || {
        let saved = store.set(settings.into()).map_err(AppError::from)?;
        core.apply_settings(&saved);
        core.start_agents();
        Ok(())
    })
    .await
}

pub async fn tabs_load_impl(core: &Arc<AppCore>) -> AppResult<Option<String>> {
    let dir = core.cfg.config_dir.clone();
    blocking(move || termpeek_store::load_tabs(&dir).map_err(AppError::from)).await
}

pub async fn tabs_save_impl(core: &Arc<AppCore>, data: String) -> AppResult<()> {
    let dir = core.cfg.config_dir.clone();
    blocking(move || termpeek_store::save_tabs(&dir, &data).map_err(AppError::from)).await
}

/// The open tabs, kept next to the settings (termpeek-store `tabs`).
#[tauri::command]
pub async fn tabs_load(core: State<'_, Arc<AppCore>>) -> AppResult<Option<String>> {
    tabs_load_impl(&core).await
}

#[tauri::command]
pub async fn tabs_save(core: State<'_, Arc<AppCore>>, data: String) -> AppResult<()> {
    tabs_save_impl(&core, data).await
}

/// Shows the session logs in the file manager. The path is Rust's own.
#[tauri::command]
pub async fn logs_open_folder(core: State<'_, Arc<AppCore>>) -> AppResult<()> {
    let logs = core.logs.clone();
    blocking(move || {
        logs.make_dir()
            .and_then(|()| open::that_detached(logs.dir()))
            .map_err(|_| AppError::internal("The log folder could not be opened."))
    })
    .await
}

#[tauri::command]
pub async fn settings_get(core: State<'_, Arc<AppCore>>) -> AppResult<Settings> {
    settings_get_impl(&core).await
}

#[tauri::command]
pub async fn settings_set(core: State<'_, Arc<AppCore>>, settings: Settings) -> AppResult<()> {
    settings_set_impl(&core, settings).await
}
