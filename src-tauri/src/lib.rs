//! Termpeek Tauri shell. Thin: commands validate input and delegate to the
//! `termpeek-*` crates (see docs/ipc.md). Security posture: docs/security-requirements.md S13 to S15.

pub mod agent;
pub mod app;
pub mod ipc;
pub mod local_pty;
pub mod logs;
pub mod mcp;
pub mod openreq;
pub mod prompts;
pub mod redact;
pub mod registry;
pub mod termtext;
pub mod title;
pub mod tokens;

/// Single list of registered commands. Expands to both the invoke handler and a
/// name list that tests compare against build.rs (`AppManifest`) and
/// capabilities/default.json, so the three cannot drift apart.
macro_rules! commands {
    ($mac:ident) => {
        $mac![
            sessions::sessions_list,
            sessions::session_save,
            sessions::session_delete,
            sessions::folder_rename,
            sessions::folder_delete,
            sessions::credential_set,
            sessions::credential_clear,
            settings::settings_get,
            settings::settings_set,
            settings::tabs_load,
            settings::tabs_save,
            settings::logs_open_folder,
            connections::connect,
            connections::quick_connect,
            connections::disconnect,
            connections::prompt_reply,
            stats::conn_stats,
            panes::shell_open,
            panes::local_shell_list,
            panes::local_shell_open,
            panes::pane_write,
            panes::pane_resize,
            panes::pane_close,
            panes::shell_integration_enable,
            files::sftp_list,
            files::sftp_mkdir,
            files::sftp_rename,
            files::sftp_delete,
            files::sftp_upload,
            files::sftp_download,
            files::transfer_cancel,
            files::transfer_resolve,
            files::pick_upload_files,
            files::pick_download_dir,
            files::drop_subscribe,
            edit::remote_edit_open,
            edit::remote_edit_upload,
            edit::remote_edit_close,
            tunnels::forward_start,
            tunnels::forward_stop,
            tunnels::forwards_status,
            import::import_pick_file,
            import::import_detect,
            import::import_preview,
            import::import_commit,
            share::share_export,
            share::share_pick_file,
            share::share_preview,
            share::share_commit,
            openreq::open_requests_subscribe,
            agent::agent_subscribe,
            agent::agent_reply,
            agent::agent_info,
            agent::agent_revoke,
            misc::fonts_list,
            misc::open_external,
        ]
    };
}

macro_rules! handler {
    [$($m:ident :: $c:ident),* $(,)?] => {
        tauri::generate_handler![$(ipc::$m::$c),*]
    };
}

#[cfg(test)]
macro_rules! names {
    [$($m:ident :: $c:ident),* $(,)?] => {
        &[$(stringify!($c)),*]
    };
}

#[cfg(test)]
pub(crate) const COMMAND_NAMES: &[&str] = commands!(names);

pub fn run() {
    let core = match app::AppConfig::for_os() {
        Ok(cfg) => std::sync::Arc::new(app::AppCore::open(cfg)),
        Err(e) => {
            // No config directory at all: nothing can be stored. Fail loudly.
            eprintln!("termpeek: {}", e.message);
            std::process::exit(1);
        }
    };
    let on_close = core.clone();
    // Remote edits (temp copies) and OS drag-and-drop subscriptions.
    let edits = std::sync::Arc::new(ipc::edit::EditRegistry::new());
    let drops = std::sync::Arc::new(ipc::files::DropHub::default());
    let (win_edits, win_drops, exit_edits) = (edits.clone(), drops.clone(), edits.clone());
    let requests = std::sync::Arc::new(openreq::OpenRequests::default());
    let args: Vec<String> = std::env::args().skip(1).collect();
    requests.from_args(&core, &args);
    let win_requests = requests.clone();
    core.start_agents();
    let exit_core = core.clone();
    let mut builder = tauri::Builder::default();
    // Must be the first plugin. A second start hands its address to the first
    // window and ends. Demo mode and development builds run beside the real one.
    if !core.cfg.demo && !cfg!(debug_assertions) {
        let (core, requests) = (core.clone(), requests.clone());
        builder = builder.plugin(tauri_plugin_single_instance::init(
            move |app, args, _dir| {
                use tauri::Manager;
                requests.from_args(&core, args.get(1..).unwrap_or_default());
                if let Some(w) = app.webview_windows().values().next() {
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            },
        ));
    }
    builder
        // Rust-side native dialogs only; no dialog permission is granted to the
        // webview (capabilities/default.json).
        .plugin(tauri_plugin_dialog::init())
        .manage(core)
        .manage(requests)
        .manage(edits)
        .manage(drops)
        .setup(|app| {
            create_windows(app)?;
            std::thread::spawn(|| {
                ipc::edit::remove_leftovers(&std::env::temp_dir(), std::time::SystemTime::now())
            });
            #[cfg(all(debug_assertions, target_os = "linux"))]
            forward_webview_console(app);
            let _ = app;
            Ok(())
        })
        .on_window_event(move |window, event| match event {
            tauri::WindowEvent::Destroyed => {
                // Cancel prompts, forget tokens, close connections and panes,
                // delete edit temp copies.
                win_edits.close_owner(window.label());
                win_drops.forget_owner(window.label());
                win_requests.forget_owner(window.label());
                let core = on_close.clone();
                let label = window.label().to_string();
                tauri::async_runtime::spawn(async move { core.close_owner(&label).await });
            }
            tauri::WindowEvent::DragDrop(ev) => {
                // Paths become a single-use upload token (ipc::files::DropHub).
                let scale = window.scale_factor().unwrap_or(1.0);
                win_drops.handle(&on_close, window.label(), ev, scale);
            }
            _ => {}
        })
        .invoke_handler(commands!(handler))
        .build(tauri::generate_context!())
        .expect("error while running termpeek")
        .run(move |_app, event| {
            if let tauri::RunEvent::Exit = event {
                exit_edits.close_all();
                exit_core.agents.stop();
            }
        });
}

/// Whether the webview may navigate to `url`: only the app's own origin
/// (`tauri://localhost` on macOS/Linux, `http(s)://tauri.localhost` on Windows and
/// Android) and, in debug builds only, the Vite dev server. Everything else (remote
/// pages, `file:`, `data:`, `javascript:`, `blob:`) is refused so a bug in the
/// frontend cannot hand the IPC bridge to a remote page (S13).
pub(crate) fn navigation_allowed(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => url.host_str() == Some("localhost") && url.port().is_none(),
        "http" | "https" => {
            (url.host_str() == Some("tauri.localhost") && url.port().is_none())
                || (cfg!(debug_assertions)
                    && url.scheme() == "http"
                    && url.host_str() == Some("localhost")
                    && url.port() == Some(1420))
        }
        _ => false,
    }
}

/// Builds the windows declared in tauri.conf.json (they are marked `create: false`
/// so that the navigation and new-window guards can be attached; a window created
/// by the config alone has neither). Pages may not open new windows at all.
fn create_windows(app: &tauri::App) -> tauri::Result<()> {
    use tauri::webview::NewWindowResponse;
    for cfg in app.config().app.windows.iter().filter(|w| !w.create) {
        tauri::WebviewWindowBuilder::from_config(app.handle(), cfg)?
            .on_navigation(navigation_allowed)
            .on_new_window(|_url, _features| NewWindowResponse::Deny)
            .build()?;
    }
    Ok(())
}

/// Debug builds on Linux: WebKitGTK writes the webview's console messages
/// (including CSP violation reports) to stdout, so they show up next to the
/// Rust logs during development. Never in release builds.
#[cfg(all(debug_assertions, target_os = "linux"))]
fn forward_webview_console(app: &tauri::App) {
    use tauri::Manager;
    for w in app.webview_windows().values() {
        let _ = w.with_webview(|wv| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            if let Some(s) = WebViewExt::settings(&wv.inner()) {
                s.set_enable_write_console_messages_to_stdout(true);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{navigation_allowed, COMMAND_NAMES};
    use serde_json::Value;

    fn manifest_commands() -> Vec<String> {
        let src = include_str!("../build.rs");
        let start = src.find("const COMMANDS").unwrap();
        let end = start + src[start..].find("];").unwrap();
        src[start..end]
            .lines()
            .filter_map(|l| {
                let l = l.trim();
                l.strip_prefix('"')?.strip_suffix("\",").map(str::to_string)
            })
            .collect()
    }

    #[test]
    fn navigation_guard_allows_only_the_app_origin() {
        let ok = |u: &str| navigation_allowed(&tauri::Url::parse(u).unwrap());
        assert!(ok("tauri://localhost/"));
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/"));
        assert!(ok("https://tauri.localhost/index.html"));
        assert_eq!(ok("http://localhost:1420/"), cfg!(debug_assertions));
        for bad in [
            "https://example.com/",
            "http://localhost:8080/",
            "http://localhost/",
            "https://localhost:1420/",
            "http://tauri.localhost.evil.com/",
            "http://tauri.localhost:8080/",
            "tauri://evil/",
            "tauri://localhost:99/",
            "file:///etc/passwd",
            "data:text/html,hi",
            "javascript:alert(1)",
            "blob:http://tauri.localhost/x",
            "about:blank",
            "ftp://tauri.localhost/",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn handler_matches_app_manifest() {
        let mut a: Vec<String> = COMMAND_NAMES.iter().map(|s| s.to_string()).collect();
        let mut b = manifest_commands();
        a.sort();
        b.sort();
        assert_eq!(a, b, "build.rs COMMANDS and lib.rs commands! differ");
        assert_eq!(a.len(), 56);
    }

    #[test]
    fn capabilities_grant_exactly_the_app_commands() {
        let cap: Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let perms: Vec<&str> = cap["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().expect("permissions are plain identifiers"))
            .collect();
        // No core:event permission: Tauri emits OS drag-and-drop events with
        // local paths to JS listeners; the webview must not be able to listen.
        let mut expected: Vec<String> = vec![
            "core:window:default".into(),
            // F11 / Ctrl+Cmd+F full screen; core:window:default only reads state.
            "core:window:allow-set-fullscreen".into(),
        ];
        expected.extend(
            COMMAND_NAMES
                .iter()
                .map(|c| format!("allow-{}", c.replace('_', "-"))),
        );
        let mut got: Vec<String> = perms.iter().map(|s| s.to_string()).collect();
        expected.sort();
        got.sort();
        assert_eq!(got, expected);
        assert!(cap.get("remote").is_none(), "no remote IPC access (S13)");
    }

    /// docs/security-requirements.md S13/S15: self-only CSP, no remote origins.
    ///
    /// `style-src 'unsafe-inline'` is the one relaxation: xterm.js injects
    /// `<style>` elements at runtime (DOM renderer, character measurement, and the
    /// webgl addon's helper styles) and React sets inline `style` attributes. Script
    /// execution stays locked to 'self'. Because Tauri would otherwise append a
    /// nonce to style-src (which makes browsers ignore 'unsafe-inline'),
    /// `dangerousDisableAssetCspModification` is limited to `["style-src"]`;
    /// script-src still gets Tauri's hashes/nonces.
    #[test]
    fn csp_is_locked_down() {
        let conf: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let sec = &conf["app"]["security"];
        for key in ["csp", "devCsp"] {
            let csp = sec[key].as_object().unwrap();
            assert_eq!(csp["default-src"], "'self'");
            assert_eq!(csp["script-src"], "'self'");
            assert_eq!(csp["object-src"], "'none'");
            for (directive, value) in csp {
                let v = value.as_str().unwrap();
                assert!(!v.contains("unsafe-eval"), "{key} {directive}");
                assert!(!v.contains('*'), "{key} {directive}: no wildcards");
                for src in v.split_whitespace() {
                    let remote = (src.starts_with("http") || src.starts_with("ws"))
                        && !src.starts_with("http://ipc.localhost")
                        && !(key == "devCsp" && src.contains("://localhost:1420"));
                    assert!(!remote, "{key} {directive}: remote source {src}");
                }
                if v.contains("unsafe-inline") {
                    assert_eq!(directive, "style-src", "unsafe-inline only for styles");
                }
            }
        }
        assert_eq!(
            sec["dangerousDisableAssetCspModification"],
            serde_json::json!(["style-src"])
        );
        assert!(sec.get("dangerousRemoteDomainIpcAccess").is_none());
        assert_eq!(conf["app"]["withGlobalTauri"], false);
        assert!(conf
            .get("plugins")
            .is_none_or(|p| p.as_object().unwrap().is_empty()));
    }
}
