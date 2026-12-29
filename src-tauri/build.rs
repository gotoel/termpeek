//! Build script.
//!
//! 1. Declares every app command in an `AppManifest`. With a manifest present,
//!    Tauri generates one `allow-<command>` permission per command and denies any
//!    command not granted in `capabilities/`, so the capability file is the single
//!    allowlist (docs/security-requirements.md S13). Keep `COMMANDS` in sync with
//!    `generate_handler!` in src/lib.rs; a unit test checks both lists match.
//!
//! 2. Placeholder frontend. `tauri.conf.json` points `frontendDist` at
//!    `../frontend/dist`, which only exists after `npm run build` in `frontend/`.
//!    `generate_context!` refuses to compile if that folder is missing, so when
//!    `../frontend/dist/index.html` is absent we override `frontendDist` (through
//!    the `TAURI_CONFIG` merge mechanism both tauri-build and the codegen macro
//!    honour) to `placeholder-dist/`, a one-page stub committed in this crate.
//!    Nothing is written outside src-tauri, and as soon as the real build output
//!    exists it is used unchanged.

const COMMANDS: &[&str] = &[
    // sessions
    "sessions_list",
    "session_save",
    "session_delete",
    "folder_rename",
    "folder_delete",
    "credential_set",
    "credential_clear",
    // settings
    "settings_get",
    "settings_set",
    "tabs_load",
    "tabs_save",
    "logs_open_folder",
    // connections
    "connect",
    "quick_connect",
    "disconnect",
    "prompt_reply",
    "conn_stats",
    // panes
    "shell_open",
    "local_shell_list",
    "local_shell_open",
    "pane_write",
    "pane_resize",
    "pane_close",
    "shell_integration_enable",
    // files
    "sftp_list",
    "sftp_mkdir",
    "sftp_rename",
    "sftp_delete",
    "sftp_upload",
    "sftp_download",
    "transfer_cancel",
    "transfer_resolve",
    "pick_upload_files",
    "pick_download_dir",
    "drop_subscribe",
    // remote edit
    "remote_edit_open",
    "remote_edit_upload",
    "remote_edit_close",
    // tunnels
    "forward_start",
    "forward_stop",
    "forwards_status",
    // import
    "import_pick_file",
    "import_detect",
    "import_preview",
    "import_commit",
    // sharing, links, agents
    "share_export",
    "share_pick_file",
    "share_preview",
    "share_commit",
    "open_requests_subscribe",
    "agent_subscribe",
    "agent_reply",
    "agent_info",
    "agent_revoke",
    // misc
    "fonts_list",
    "open_external",
];

fn main() {
    let real_dist = std::path::Path::new("../frontend/dist/index.html");
    println!("cargo:rerun-if-changed=../frontend/dist/index.html");
    println!("cargo:rerun-if-changed=placeholder-dist/index.html");
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");

    if !real_dist.exists() && std::env::var_os("TAURI_CONFIG").is_none() {
        let overlay = r#"{"build":{"frontendDist":"placeholder-dist"}}"#;
        // Seen by tauri_build::try_build below (same process) ...
        std::env::set_var("TAURI_CONFIG", overlay);
        // ... and by tauri::generate_context!() when rustc expands it.
        println!("cargo:rustc-env=TAURI_CONFIG={overlay}");
        println!(
            "cargo:warning=frontend/dist not built yet; embedding src-tauri/placeholder-dist instead"
        );
    }

    let attrs = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    tauri_build::try_build(attrs).expect("tauri-build failed");
}
