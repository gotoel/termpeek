//! Shared helpers: an `AppCore` on a temp dir with the in-memory credential
//! backend, and channels that feed test-side queues instead of a webview.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use termpeek_app_lib::app::{AppConfig, AppCore};
use termpeek_app_lib::ipc::types::ConnEvent;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

pub const OWNER: &str = "main";

pub struct TestApp {
    pub core: Arc<AppCore>,
    pub backend: Arc<termpeek_store::MemoryBackend>,
    pub dir: tempfile::TempDir,
}

pub fn app_with(user_known_hosts: Vec<PathBuf>, token_ttl: Duration) -> TestApp {
    app_cfg(user_known_hosts, token_ttl, |_| {})
}

/// Like [`app_with`], with a last chance to adjust the config.
pub fn app_cfg(
    user_known_hosts: Vec<PathBuf>,
    token_ttl: Duration,
    adjust: impl FnOnce(&mut AppConfig),
) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(termpeek_store::MemoryBackend::new());
    let cfg = AppConfig {
        config_dir: dir.path().join("config"),
        user_known_hosts,
        secrets: termpeek_store::Secrets::with_backend(backend.clone()),
        prompt_timeout: Duration::from_secs(30),
        token_ttl,
        mobaxterm_master_check: None,
        demo: false,
    };
    let mut cfg = cfg;
    adjust(&mut cfg);
    TestApp {
        core: Arc::new(AppCore::open(cfg)),
        backend,
        dir,
    }
}

pub fn app() -> TestApp {
    app_with(vec![], Duration::from_secs(600))
}

pub fn events() -> (Channel<ConnEvent>, UnboundedReceiver<Value>) {
    let (tx, rx) = unbounded_channel();
    let ch = Channel::new(move |body| {
        if let InvokeResponseBody::Json(s) = body {
            if let Ok(v) = serde_json::from_str::<Value>(&s) {
                let _ = tx.send(v);
            }
        }
        Ok(())
    });
    (ch, rx)
}

pub fn data() -> (Channel<InvokeResponseBody>, UnboundedReceiver<Vec<u8>>) {
    let (tx, rx) = unbounded_channel();
    let ch = Channel::new(move |body| {
        if let InvokeResponseBody::Raw(b) = body {
            let _ = tx.send(b);
        }
        Ok(())
    });
    (ch, rx)
}

/// Reads pane output until `needle` shows up, the pane ends (zero-length
/// message), or `secs` pass. Returns everything read and whether it ended.
pub async fn read_until(
    rx: &mut UnboundedReceiver<Vec<u8>>,
    needle: &str,
    secs: u64,
) -> (String, bool) {
    let mut buf = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(b)) if b.is_empty() => {
                return (String::from_utf8_lossy(&buf).into_owned(), true);
            }
            Ok(Some(b)) => buf.extend_from_slice(&b),
            Ok(None) | Err(_) => return (String::from_utf8_lossy(&buf).into_owned(), false),
        }
        if !needle.is_empty() && String::from_utf8_lossy(&buf).contains(needle) {
            return (String::from_utf8_lossy(&buf).into_owned(), false);
        }
    }
}

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/termpeek-import/tests/fixtures")
        .join(name)
}
