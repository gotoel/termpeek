//! End-to-end command tests against the tests/docker OpenSSH hosts.
//!
//! Run: `tests/docker/setup.sh && . tests/docker/.secrets/env && cargo test -p termpeek-app`.
//! Without `TERMPEEK_TEST_TARGET_PORT` they skip, unless
//! `TERMPEEK_TEST_REQUIRE_DOCKER=1`, which turns a missing variable into a failure.
//! They drive the same functions the `#[tauri::command]` wrappers call, with
//! channels that feed the test instead of a webview, and termpeek-store's
//! in-memory credential backend.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use secrecy::SecretString;
use serde_json::Value;
use termpeek_app_lib::app::AppCore;
use termpeek_app_lib::ipc::connections::*;
use termpeek_app_lib::ipc::files::*;
use termpeek_app_lib::ipc::panes::*;
use termpeek_app_lib::ipc::sessions::*;
use termpeek_app_lib::ipc::tunnels::*;
use termpeek_app_lib::ipc::types::*;
use termpeek_app_lib::ipc::ErrorCode;
use tokio::sync::mpsc::UnboundedReceiver;

struct Env {
    target: u16,
    bastion: Option<u16>,
    secrets: PathBuf,
    user: String,
}

fn env() -> Option<Env> {
    let required = std::env::var("TERMPEEK_TEST_REQUIRE_DOCKER").as_deref() == Ok("1");
    let port = std::env::var("TERMPEEK_TEST_TARGET_PORT")
        .ok()
        .and_then(|p| p.parse().ok());
    let secrets = std::env::var("TERMPEEK_TEST_SECRETS_DIR")
        .ok()
        .map(PathBuf::from);
    match (port, secrets) {
        (Some(target), Some(secrets)) => Some(Env {
            target,
            bastion: std::env::var("TERMPEEK_TEST_BASTION_PORT")
                .ok()
                .and_then(|p| p.parse().ok()),
            secrets,
            user: std::env::var("TERMPEEK_TEST_USER").unwrap_or_else(|_| "tester".into()),
        }),
        _ if required => {
            panic!("docker test hosts required; run tests/docker/setup.sh and load .secrets/env")
        }
        _ => {
            eprintln!("skipping: tests/docker not running (TERMPEEK_TEST_TARGET_PORT unset)");
            None
        }
    }
}

impl Env {
    fn password(&self) -> String {
        std::env::var("TERMPEEK_TEST_PASSWORD").unwrap_or_else(|_| {
            std::fs::read_to_string(self.secrets.join("password"))
                .unwrap()
                .trim()
                .to_string()
        })
    }
    fn key(&self) -> String {
        self.secrets.join("id_ed25519").display().to_string()
    }
    fn session(&self, name: &str, port: u16, auth: AuthConfig) -> Session {
        Session {
            id: String::new(),
            name: name.into(),
            folder: "Docker".into(),
            host: "127.0.0.1".into(),
            port,
            user: self.user.clone(),
            auth,
            jump: vec![],
            forwards: vec![],
            env: Some(EnvTag::Dev),
            follow_cwd: true,
            x11: false,
            agent_forward: false,
            legacy_algos: false,
            startup_command: None,
            icon: None,
            color: None,
        }
    }
}

type Policy = Arc<dyn Fn(&Value) -> Option<PromptReply> + Send + Sync>;

/// Answers prompts with `policy` (None = leave unanswered) and records every
/// event seen.
fn responder(
    core: Arc<AppCore>,
    mut rx: UnboundedReceiver<Value>,
    policy: Policy,
) -> Arc<Mutex<Vec<Value>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            log.lock().unwrap().push(ev.clone());
            if ev["kind"] == "prompt" {
                if let Some(reply) = policy(&ev["prompt"]) {
                    let id = ev["promptId"].as_str().unwrap().to_string();
                    let _ = prompt_reply_impl(&core, OWNER, id, reply).await;
                }
            }
        }
    });
    seen
}

fn kinds(seen: &Arc<Mutex<Vec<Value>>>, kind: &str) -> Vec<Value> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "prompt" && e["prompt"]["kind"] == kind)
        .cloned()
        .collect()
}

fn accept_host_keys() -> Policy {
    Arc::new(|p: &Value| match p["kind"].as_str() {
        Some("hostKeyUnknown") => Some(PromptReply::Accept { remember: true }),
        _ => None,
    })
}

async fn wait_for(
    seen: &Arc<Mutex<Vec<Value>>>,
    secs: u64,
    f: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = seen.lock().unwrap().iter().find(|e| f(e)).cloned() {
            return Some(v);
        }
        if tokio::time::Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn key_auth_unknown_host_shell_resize_cwd_reuse_and_disconnect() {
    let Some(env) = env() else { return };
    let t = app(); // empty known_hosts: the target is unknown
    let c = &t.core;
    let s = session_save_impl(
        c,
        env.session(
            "target",
            env.target,
            AuthConfig::Key {
                key_path: env.key(),
                cert_path: None,
                credential_id: None,
            },
        ),
    )
    .await
    .unwrap();

    let (ev, rx) = events();
    let seen = responder(c.clone(), rx, accept_host_keys());
    let conn = connect_impl(c, OWNER, s.id.clone(), ev)
        .await
        .unwrap()
        .connection_id;
    let unknown = kinds(&seen, "hostKeyUnknown");
    assert_eq!(unknown.len(), 1);
    assert!(unknown[0]["prompt"]["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("SHA256:"));
    assert_eq!(
        unknown[0]["prompt"]["hop"],
        format!("127.0.0.1:{}", env.target)
    );
    let info = wait_for(&seen, 5, |e| e["kind"] == "connInfo")
        .await
        .expect("connInfo");
    assert_eq!(info["hops"].as_array().unwrap().len(), 1);
    assert_eq!(info["authMethod"], "publickey");
    assert!(wait_for(&seen, 5, |e| e["kind"] == "state"
        && e["state"] == "connected")
    .await
    .is_some());

    // Shell: echo, resize, shell integration, cwd event.
    let (d, mut out) = data();
    let pane = shell_open_impl(c, OWNER, conn.clone(), 80, 24, d)
        .await
        .unwrap()
        .pane_id;
    pane_write_impl(c, OWNER, pane.clone(), b"echo h''i-termpeek\n".to_vec())
        .await
        .unwrap();
    let (text, _) = read_until(&mut out, "hi-termpeek", 10).await;
    assert!(text.contains("hi-termpeek"), "{text}");
    pane_resize_impl(c, OWNER, pane.clone(), 132, 40)
        .await
        .unwrap();
    shell_integration_enable_impl(c, OWNER, pane.clone(), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    pane_write_impl(c, OWNER, pane.clone(), b"cd /tmp\n".to_vec())
        .await
        .unwrap();
    let cwd = wait_for(&seen, 10, |e| e["kind"] == "cwd" && e["path"] == "/tmp").await;
    let cwd = cwd.expect("cwd event after cd /tmp");
    assert_eq!(cwd["paneId"], pane.as_str());

    // Reuse: same session, same connection, no new prompt.
    let (ev2, rx2) = events();
    let seen2 = responder(c.clone(), rx2, accept_host_keys());
    let again = connect_impl(c, OWNER, s.id.clone(), ev2)
        .await
        .unwrap()
        .connection_id;
    assert_eq!(again, conn);
    assert!(wait_for(&seen2, 5, |e| e["kind"] == "connInfo")
        .await
        .is_some());
    assert!(kinds(&seen2, "hostKeyUnknown").is_empty());

    // Disconnect: both listeners hear it, the pane ends, ids are gone.
    disconnect_impl(c, OWNER, conn.clone()).await.unwrap();
    assert!(wait_for(&seen2, 5, |e| e["kind"] == "state"
        && e["state"] == "disconnected")
    .await
    .is_some());
    let (_, ended) = read_until(&mut out, "", 10).await;
    assert!(ended, "pane ends with a zero-length message");
    assert_eq!(c.registry.counts(), (0, 0));
    assert_eq!(
        code_of(pane_write_impl(c, OWNER, pane, b"x".to_vec()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(disconnect_impl(c, OWNER, conn).await),
        ErrorCode::NotFound
    );

    // The host key was remembered in the app's known_hosts.
    let (ev3, rx3) = events();
    let seen3 = responder(c.clone(), rx3, Arc::new(|_: &Value| None));
    let conn3 = connect_impl(c, OWNER, s.id, ev3)
        .await
        .unwrap()
        .connection_id;
    assert!(kinds(&seen3, "hostKeyUnknown").is_empty());
    c.close_owner(OWNER).await;
    assert!(wait_for(&seen3, 5, |e| e["kind"] == "state"
        && e["state"] == "disconnected")
    .await
    .is_some());
    assert_eq!(
        code_of(disconnect_impl(c, OWNER, conn3).await),
        ErrorCode::NotFound
    );
}

fn code_of<T: std::fmt::Debug>(r: Result<T, termpeek_app_lib::ipc::AppError>) -> ErrorCode {
    r.unwrap_err().code
}

fn trusted(env: &Env) -> TestApp {
    app_with(
        vec![env.secrets.join("known_hosts")],
        Duration::from_secs(600),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn password_saved_then_reused_without_prompt() {
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let s = session_save_impl(
        c,
        env.session(
            "pw",
            env.target,
            AuthConfig::Password {
                credential_id: None,
            },
        ),
    )
    .await
    .unwrap();
    let pw = env.password();
    let (ev, rx) = events();
    let seen = responder(
        c.clone(),
        rx,
        Arc::new(move |p: &Value| match p["kind"].as_str() {
            Some("password") => {
                assert_eq!(p["canSave"], true);
                Some(PromptReply::Secret {
                    value: SecretString::from(pw.clone()),
                    save: true,
                })
            }
            _ => None,
        }),
    );
    let conn = connect_impl(c, OWNER, s.id.clone(), ev)
        .await
        .unwrap()
        .connection_id;
    assert_eq!(kinds(&seen, "password").len(), 1);
    assert!(
        kinds(&seen, "hostKeyUnknown").is_empty(),
        "trusted via user known_hosts"
    );
    let stored = sessions_list_impl(c).await.unwrap();
    let cred = match &stored.iter().find(|x| x.id == s.id).unwrap().auth {
        AuthConfig::Password {
            credential_id: Some(id),
        } => id.clone(),
        other => panic!("credential not attached: {other:?}"),
    };
    assert_eq!(t.backend.len(), 1);
    // The secret never reaches the webview.
    let all = serde_json::to_string(&*seen.lock().unwrap()).unwrap();
    assert!(!all.contains(&env.password()));
    disconnect_impl(c, OWNER, conn).await.unwrap();

    let (ev, rx) = events();
    let seen = responder(c.clone(), rx, Arc::new(|_: &Value| None));
    connect_impl(c, OWNER, s.id.clone(), ev).await.unwrap();
    assert!(kinds(&seen, "password").is_empty(), "saved credential used");
    let after = sessions_list_impl(c).await.unwrap();
    assert!(matches!(&after.iter().find(|x| x.id == s.id).unwrap().auth,
        AuthConfig::Password { credential_id: Some(id) } if *id == cred));
    c.close_owner(OWNER).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_is_auth_failed() {
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let s = session_save_impl(
        c,
        env.session(
            "bad",
            env.target,
            AuthConfig::Password {
                credential_id: None,
            },
        ),
    )
    .await
    .unwrap();
    let (ev, rx) = events();
    let seen = responder(
        c.clone(),
        rx,
        Arc::new(|p: &Value| match p["kind"].as_str() {
            Some("password") => Some(PromptReply::Secret {
                value: SecretString::from("Wr0ng-S3cret"),
                save: true,
            }),
            Some("interactive") => Some(PromptReply::Answers {
                values: p["fields"]
                    .as_array()
                    .map(|f| {
                        f.iter()
                            .map(|_| SecretString::from("Wr0ng-S3cret"))
                            .collect()
                    })
                    .unwrap_or_default(),
            }),
            _ => None,
        }),
    );
    let e = connect_impl(c, OWNER, s.id, ev).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::AuthFailed, "{e:?}");
    assert!(!e.message.contains("Wr0ng"));
    assert!(t.backend.is_empty(), "a rejected password is never saved");
    assert!(wait_for(&seen, 5, |e| e["kind"] == "state"
        && e["state"] == "disconnected")
    .await
    .is_some());
    assert!(c.prompts.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_host_key_is_refused() {
    let Some(env) = env() else { return };
    // A known_hosts that records a different key for the target.
    let dir = tempfile::tempdir().unwrap();
    let wrong = std::fs::read_to_string(env.secrets.join("id_ed25519.pub")).unwrap();
    let mut parts = wrong.split_whitespace();
    let line = format!(
        "[127.0.0.1]:{} {} {}\n",
        env.target,
        parts.next().unwrap(),
        parts.next().unwrap()
    );
    let kh = dir.path().join("known_hosts");
    std::fs::write(&kh, line).unwrap();
    let t = app_with(vec![kh], Duration::from_secs(600));
    let c = &t.core;
    let s = session_save_impl(
        c,
        env.session(
            "changed",
            env.target,
            AuthConfig::Key {
                key_path: env.key(),
                cert_path: None,
                credential_id: None,
            },
        ),
    )
    .await
    .unwrap();
    let (ev, rx) = events();
    // Even a frontend that tries to accept cannot get through.
    let seen = responder(
        c.clone(),
        rx,
        Arc::new(|_: &Value| Some(PromptReply::Accept { remember: true })),
    );
    let e = connect_impl(c, OWNER, s.id, ev).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::HostKeyChanged, "{e:?}");
    let changed = wait_for(&seen, 5, |e| {
        e["kind"] == "prompt" && e["prompt"]["kind"] == "hostKeyChanged"
    })
    .await
    .expect("informational hostKeyChanged prompt");
    assert!(changed["prompt"]["knownFingerprint"]
        .as_str()
        .unwrap()
        .starts_with("SHA256:"));
    assert_eq!(c.registry.counts().0, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn jump_host_route_reaches_hidden() {
    let Some(env) = env() else { return };
    let Some(bastion_port) = env.bastion else {
        eprintln!("skipping: no bastion port");
        return;
    };
    let t = trusted(&env);
    let c = &t.core;
    let key = AuthConfig::Key {
        key_path: env.key(),
        cert_path: None,
        credential_id: None,
    };
    let bastion = session_save_impl(c, env.session("bastion", bastion_port, key.clone()))
        .await
        .unwrap();
    let mut hidden = env.session("hidden", 22, key);
    hidden.host = "hidden".into();
    hidden.jump = vec![bastion.id.clone()];
    let hidden = session_save_impl(c, hidden).await.unwrap();
    let (ev, rx) = events();
    let seen = responder(c.clone(), rx, Arc::new(|_: &Value| None));
    let conn = connect_impl(c, OWNER, hidden.id, ev)
        .await
        .unwrap()
        .connection_id;
    let info = wait_for(&seen, 5, |e| e["kind"] == "connInfo")
        .await
        .unwrap();
    let hops = info["hops"].as_array().unwrap();
    assert_eq!(hops.len(), 2);
    assert_eq!(hops[1]["host"], "hidden");
    let (d, mut out) = data();
    let pane = shell_open_impl(c, OWNER, conn, 80, 24, d)
        .await
        .unwrap()
        .pane_id;
    pane_write_impl(
        c,
        OWNER,
        pane,
        b"echo \"at-$(cat ~/whoami.txt)\"\n".to_vec(),
    )
    .await
    .unwrap();
    let (text, _) = read_until(&mut out, "at-hidden", 10).await;
    assert!(text.contains("at-hidden"), "{text}");
    c.close_owner(OWNER).await;
}

// ---------------------------------------------------------------- round two

fn key_auth(env: &Env) -> AuthConfig {
    AuthConfig::Key {
        key_path: env.key(),
        cert_path: None,
        credential_id: None,
    }
}

/// Saves a key session for the target and connects to it.
async fn connect_target(
    t: &TestApp,
    env: &Env,
    tweak: impl FnOnce(&mut Session),
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let c = &t.core;
    let mut sess = env.session("target", env.target, key_auth(env));
    tweak(&mut sess);
    let s = session_save_impl(c, sess).await.unwrap();
    let (ev, rx) = events();
    let seen = responder(c.clone(), rx, Arc::new(|_: &Value| None));
    let conn = connect_impl(c, OWNER, s.id, ev)
        .await
        .unwrap()
        .connection_id;
    (conn, seen)
}

fn sha256(p: &std::path::Path) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(std::fs::read(p).unwrap()).to_vec()
}

async fn wait_transfer(t: &TestApp, conn: &str, tid: &str) -> termpeek_core::TransferStatus {
    let entry = t
        .core
        .registry
        .conn(OWNER, &uuid::Uuid::parse_str(conn).unwrap())
        .unwrap();
    tokio::time::timeout(Duration::from_secs(60), entry.transfers.wait(tid))
        .await
        .expect("transfer finished in time")
        .expect("transfer known")
}

fn upload_pick(t: &TestApp, files: Vec<PathBuf>) -> String {
    register_upload(&t.core, OWNER, files)
        .unwrap()
        .unwrap()
        .token
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_list_upload_download_conflict_cancel_delete() {
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let (conn, seen) = connect_target(&t, &env, |_| {}).await;

    // List the home folder: canonical path, whoami.txt present, not truncated.
    let home = sftp_list_impl(c, OWNER, conn.clone(), ".".into())
        .await
        .unwrap();
    assert!(home.path.starts_with('/'), "{}", home.path);
    assert!(!home.truncated);
    let who = home
        .entries
        .iter()
        .find(|e| e.name == "whoami.txt")
        .expect("whoami.txt listed");
    assert_eq!(who.kind, FileKind::File);
    assert!(who.modified.is_some());

    // Fresh remote folder.
    let dir = format!("{}/termpeek-{}", home.path, uuid::Uuid::new_v4());
    sftp_mkdir_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .unwrap();
    // OpenSSH reports an existing folder as a generic failure.
    assert!(sftp_mkdir_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .is_err());

    // Upload a 3 MiB file through a pick token.
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("blob.bin");
    let data: Vec<u8> = (0..3 * 1024 * 1024u32)
        .map(|i| (i * 7 % 251) as u8)
        .collect();
    std::fs::write(&src, &data).unwrap();
    let tok = upload_pick(&t, vec![src.clone()]);
    let ids = sftp_upload_impl(c, OWNER, conn.clone(), tok.clone(), dir.clone())
        .await
        .unwrap();
    assert_eq!(ids.len(), 1);
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Done, "{st:?}");
    assert_eq!(st.bytes_done, data.len() as u64);
    // The token was single-use.
    assert_eq!(
        code_of(sftp_upload_impl(c, OWNER, conn.clone(), tok, dir.clone()).await),
        ErrorCode::NotFound
    );
    // Progress reached the connection's channel as `transfer` events.
    let done = wait_for(&seen, 5, |e| {
        e["kind"] == "transfer"
            && e["transfer"]["transferId"] == ids[0].as_str()
            && e["transfer"]["state"] == "done"
    })
    .await
    .expect("transfer done event");
    assert_eq!(done["transfer"]["direction"], "upload");
    assert_eq!(done["transfer"]["name"], "blob.bin");
    let all = serde_json::to_string(&*seen.lock().unwrap()).unwrap();
    assert!(
        !all.contains(local.path().to_str().unwrap()),
        "no local path in events"
    );

    // Download it back into a picked folder and compare hashes.
    let down = tempfile::tempdir().unwrap();
    let dtok = register_download_dir(c, OWNER, down.path().to_path_buf())
        .unwrap()
        .unwrap()
        .token;
    let remote_file = format!("{dir}/blob.bin");
    let ids = sftp_download_impl(c, OWNER, conn.clone(), vec![remote_file.clone()], dtok)
        .await
        .unwrap();
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Done, "{st:?}");
    assert_eq!(sha256(&down.path().join("blob.bin")), sha256(&src));

    // Upload again: conflict, resolved with "rename".
    let ids = sftp_upload_impl(
        c,
        OWNER,
        conn.clone(),
        upload_pick(&t, vec![src.clone()]),
        dir.clone(),
    )
    .await
    .unwrap();
    let entry = c
        .registry
        .conn(OWNER, &uuid::Uuid::parse_str(&conn).unwrap())
        .unwrap();
    let st = tokio::time::timeout(
        Duration::from_secs(30),
        entry
            .transfers
            .wait_for(&ids[0], termpeek_core::TransferState::Conflict),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(st.state, termpeek_core::TransferState::Conflict);
    assert!(wait_for(&seen, 5, |e| e["kind"] == "transfer"
        && e["transfer"]["state"] == "conflict"
        && e["transfer"]["conflictName"] == "blob.bin")
    .await
    .is_some());
    // Another window cannot answer it.
    assert_eq!(
        code_of(transfer_resolve_impl(c, "other", ids[0].clone(), ConflictChoice::Rename).await),
        ErrorCode::NotFound
    );
    transfer_resolve_impl(c, OWNER, ids[0].clone(), ConflictChoice::Rename)
        .await
        .unwrap();
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Done, "{st:?}");
    // Not waiting any more: a second answer is refused.
    assert_eq!(
        code_of(transfer_resolve_impl(c, OWNER, ids[0].clone(), ConflictChoice::Skip).await),
        ErrorCode::InvalidInput
    );
    // And "skip" on a third upload leaves things as they are.
    let ids = sftp_upload_impl(
        c,
        OWNER,
        conn.clone(),
        upload_pick(&t, vec![src.clone()]),
        dir.clone(),
    )
    .await
    .unwrap();
    entry
        .transfers
        .wait_for(&ids[0], termpeek_core::TransferState::Conflict)
        .await
        .unwrap();
    transfer_resolve_impl(c, OWNER, ids[0].clone(), ConflictChoice::Skip)
        .await
        .unwrap();
    assert_eq!(
        wait_transfer(&t, &conn, &ids[0]).await.state,
        termpeek_core::TransferState::Skipped
    );
    let names: Vec<String> = sftp_list_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(sorted, vec!["blob (1).bin", "blob.bin"], "{names:?}");

    // Cancel: a large upload cancelled right away leaves no file behind.
    let big = local.path().join("big.bin");
    std::fs::write(&big, vec![0x5a; 64 * 1024 * 1024]).unwrap();
    let ids = sftp_upload_impl(
        c,
        OWNER,
        conn.clone(),
        upload_pick(&t, vec![big]),
        dir.clone(),
    )
    .await
    .unwrap();
    transfer_cancel_impl(c, OWNER, ids[0].clone())
        .await
        .unwrap();
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Cancelled, "{st:?}");
    assert!(wait_for(&seen, 5, |e| e["kind"] == "transfer"
        && e["transfer"]["transferId"] == ids[0].as_str()
        && e["transfer"]["state"] == "cancelled")
    .await
    .is_some());
    let after: Vec<String> = sftp_list_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(after.len(), 2, "no partial upload left: {after:?}");
    assert_eq!(
        code_of(transfer_cancel_impl(c, OWNER, uuid::Uuid::new_v4().to_string()).await),
        ErrorCode::NotFound
    );

    // Rename, then delete: non-recursive delete of a non-empty folder fails,
    // recursive succeeds.
    sftp_rename_impl(
        c,
        OWNER,
        conn.clone(),
        format!("{dir}/blob (1).bin"),
        format!("{dir}/renamed.bin"),
    )
    .await
    .unwrap();
    assert!(sftp_delete_impl(c, OWNER, conn.clone(), dir.clone(), false)
        .await
        .is_err());
    sftp_delete_impl(c, OWNER, conn.clone(), dir.clone(), true)
        .await
        .unwrap();
    assert!(!sftp_list_impl(c, OWNER, conn.clone(), home.path.clone())
        .await
        .unwrap()
        .entries
        .iter()
        .any(|e| dir.ends_with(&e.name)));
    assert_eq!(
        code_of(sftp_list_impl(c, OWNER, conn.clone(), "/a\0b".into()).await),
        ErrorCode::InvalidInput
    );
    c.close_owner(OWNER).await;
}

// ---------------------------------------------------------------- remote edit

fn edit_events() -> (
    tauri::ipc::Channel<termpeek_app_lib::ipc::edit::EditEvent>,
    Arc<Mutex<Vec<Value>>>,
) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let ch = tauri::ipc::Channel::new(move |body| {
        if let tauri::ipc::InvokeResponseBody::Json(s) = body {
            log.lock().unwrap().push(serde_json::from_str(&s).unwrap());
        }
        Ok(())
    });
    (ch, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_edit_open_save_upload_close() {
    use termpeek_app_lib::ipc::edit::*;
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let (conn, _seen) = connect_target(&t, &env, |_| {}).await;
    let home = sftp_list_impl(c, OWNER, conn.clone(), ".".into())
        .await
        .unwrap()
        .path;
    let dir = format!("{home}/termpeek-edit-{}", uuid::Uuid::new_v4());
    sftp_mkdir_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .unwrap();

    // Put a 0640 text file and a script on the server.
    let local = tempfile::tempdir().unwrap();
    let src = local.path().join("app.conf");
    std::fs::write(&src, b"port = 80\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o640)).unwrap();
    }
    let script = local.path().join("deploy.sh");
    std::fs::write(&script, b"echo hi\n").unwrap();
    let ids = sftp_upload_impl(
        c,
        OWNER,
        conn.clone(),
        upload_pick(&t, vec![src.clone(), script]),
        dir.clone(),
    )
    .await
    .unwrap();
    for id in &ids {
        assert_eq!(
            wait_transfer(&t, &conn, id).await.state,
            termpeek_core::TransferState::Done
        );
    }

    let root = tempfile::tempdir().unwrap();
    let opened = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let o = opened.clone();
    let edits = Arc::new(EditRegistry::with(
        root.path().to_path_buf(),
        Arc::new(move |p: &std::path::Path| {
            o.lock().unwrap().push(p.to_path_buf());
            Ok(())
        }),
    ));

    // Executable types and folders are refused before anything is fetched.
    let (ch, _) = edit_events();
    assert_eq!(
        code_of(
            remote_edit_open_impl(
                c,
                &edits,
                OWNER,
                conn.clone(),
                format!("{dir}/deploy.sh"),
                ch
            )
            .await
        ),
        ErrorCode::Unsupported
    );
    let (ch, _) = edit_events();
    assert!(
        remote_edit_open_impl(c, &edits, OWNER, conn.clone(), dir.clone(), ch)
            .await
            .is_err()
    );
    // Another window cannot use this connection.
    let (ch, _) = edit_events();
    assert_eq!(
        code_of(
            remote_edit_open_impl(
                c,
                &edits,
                "other",
                conn.clone(),
                format!("{dir}/app.conf"),
                ch
            )
            .await
        ),
        ErrorCode::NotFound
    );
    assert!(opened.lock().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);

    // Open: downloaded into a private folder, handed to the opener.
    let (ch, events) = edit_events();
    let info = remote_edit_open_impl(
        c,
        &edits,
        OWNER,
        conn.clone(),
        format!("{dir}/app.conf"),
        ch,
    )
    .await
    .unwrap();
    assert_eq!(info.remote_path, format!("{dir}/app.conf"));
    assert_eq!(info.name, "app.conf");
    assert_eq!(info.host, format!("127.0.0.1:{}", env.target));
    let json = serde_json::to_string(&info).unwrap();
    assert!(!json.contains(root.path().to_str().unwrap()), "{json}");
    let file = opened.lock().unwrap()[0].clone();
    assert!(file.starts_with(root.path().canonicalize().unwrap()));
    assert_eq!(std::fs::read(&file).unwrap(), b"port = 80\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(m(&file), 0o600);
        assert_eq!(m(file.parent().unwrap()), 0o700);
    }
    // Opening it again reuses the same copy.
    let (ch, events) = {
        let _ = events;
        edit_events()
    };
    let again = remote_edit_open_impl(
        c,
        &edits,
        OWNER,
        conn.clone(),
        format!("{dir}/app.conf"),
        ch,
    )
    .await
    .unwrap();
    assert_eq!(again.edit_id, info.edit_id);
    assert_eq!(edits.len(), 1);

    // Save in the "editor": a `changed` event follows within a few polls.
    std::fs::write(&file, b"port = 8080 # edited\n").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "changed" && e["editId"] == info.edit_id.as_str())
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no changed event");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        code_of(remote_edit_upload_impl(c, &edits, "other", info.edit_id.clone(), false).await),
        ErrorCode::NotFound
    );
    let ids = remote_edit_upload_impl(c, &edits, OWNER, info.edit_id.clone(), false)
        .await
        .unwrap();
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Done, "{st:?}");

    // The server has the edit, under the same name, with its mode kept.
    let listing = sftp_list_impl(c, OWNER, conn.clone(), dir.clone())
        .await
        .unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let conf = listing
        .entries
        .iter()
        .find(|e| e.name == "app.conf")
        .unwrap();
    assert_eq!(conf.mode.map(|m| m & 0o777), Some(0o640));
    let down = tempfile::tempdir().unwrap();
    let dtok = register_download_dir(c, OWNER, down.path().to_path_buf())
        .unwrap()
        .unwrap()
        .token;
    let ids = sftp_download_impl(
        c,
        OWNER,
        conn.clone(),
        vec![format!("{dir}/app.conf")],
        dtok,
    )
    .await
    .unwrap();
    wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(
        std::fs::read(down.path().join("app.conf")).unwrap(),
        b"port = 8080 # edited\n"
    );

    // Somebody else changes the file on the server: our next upload is refused
    // until it is forced. Our own upload above did not count as such a change.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let other = tempfile::tempdir().unwrap();
    let theirs = other.path().join("app.conf");
    std::fs::write(&theirs, b"port = 9090 # somebody else\n").unwrap();
    let entry = c
        .registry
        .conn(OWNER, &conn.parse::<uuid::Uuid>().unwrap())
        .unwrap();
    let sftp = entry.conn.sftp().await.unwrap();
    sftp.remove_file(&format!("{dir}/app.conf")).await.unwrap();
    std::fs::write(&file, b"port = 1 # mine\n").unwrap();
    let up = |force| remote_edit_upload_impl(c, &edits, OWNER, info.edit_id.clone(), force);
    let gone = up(false).await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::AlreadyExists);
    assert!(gone.message.contains("deleted"), "{}", gone.message);
    let ids = entry
        .transfers
        .upload(sftp, vec![theirs], dir.clone())
        .unwrap();
    entry.transfers.wait(&ids[0]).await;
    let newer = up(false).await.unwrap_err();
    assert_eq!(newer.code, ErrorCode::AlreadyExists);
    assert!(newer.message.contains("changed"), "{}", newer.message);
    let ids = up(true).await.unwrap();
    let st = wait_transfer(&t, &conn, &ids[0]).await;
    assert_eq!(st.state, termpeek_core::TransferState::Done, "{st:?}");
    // The forced upload is the new baseline.
    tokio::time::sleep(Duration::from_millis(500)).await;
    std::fs::write(&file, b"port = 2 # mine again\n").unwrap();
    let ids = up(false).await.unwrap();
    wait_transfer(&t, &conn, &ids[0]).await;

    // Close deletes the temp folder; another window cannot close it.
    assert_eq!(
        code_of(remote_edit_close_impl(&edits, "other", info.edit_id.clone()).await),
        ErrorCode::NotFound
    );
    remote_edit_close_impl(&edits, OWNER, info.edit_id.clone())
        .await
        .unwrap();
    assert!(!file.exists() && !file.parent().unwrap().exists());

    // A disconnect ends open edits and deletes their folders.
    let (ch, events) = edit_events();
    let info = remote_edit_open_impl(
        c,
        &edits,
        OWNER,
        conn.clone(),
        format!("{dir}/app.conf"),
        ch,
    )
    .await
    .unwrap();
    let file = opened.lock().unwrap().last().unwrap().clone();
    sftp_delete_impl(c, OWNER, conn.clone(), dir.clone(), true)
        .await
        .unwrap();
    disconnect_impl(c, OWNER, conn.clone()).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !edits.is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "edit not ended");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!file.parent().unwrap().exists());
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "closed" && e["editId"] == info.edit_id.as_str()));
    c.close_owner(OWNER).await;
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test(flavor = "multi_thread")]
async fn local_forward_carries_data_and_reports_status() {
    use tokio::io::AsyncReadExt;
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let (manual_port, auto_port) = (free_port(), free_port());
    let manual = termpeek_store::new_id();
    let auto = termpeek_store::new_id();
    let (conn, seen) = connect_target(&t, &env, |s| {
        // Both forward to the target's own sshd (as seen from the target).
        s.forwards = vec![
            Forward {
                id: manual.clone(),
                kind: ForwardKind::Local,
                bind_host: "127.0.0.1".into(),
                bind_port: manual_port,
                target_host: Some("127.0.0.1".into()),
                target_port: Some(22),
                auto_start: false,
                allow_non_loopback: false,
            },
            Forward {
                id: auto.clone(),
                kind: ForwardKind::Local,
                bind_host: "127.0.0.1".into(),
                bind_port: auto_port,
                target_host: Some("127.0.0.1".into()),
                target_port: Some(22),
                auto_start: true,
                allow_non_loopback: false,
            },
        ];
    })
    .await;

    // autoStart forward comes up by itself.
    assert!(wait_for(&seen, 10, |e| e["kind"] == "forward"
        && e["status"]["forwardId"] == auto.as_str()
        && e["status"]["state"] == "active")
    .await
    .is_some());
    let st = forwards_status_impl(c, OWNER, conn.clone()).await.unwrap();
    assert_eq!(st.len(), 2);
    assert_eq!(st[0].forward_id, manual);
    assert_eq!(st[0].state, ForwardState::Stopped);
    assert_eq!(st[1].state, ForwardState::Active);

    let started = forward_start_impl(c, OWNER, conn.clone(), manual.clone())
        .await
        .unwrap();
    assert_eq!(started.state, ForwardState::Active);
    assert_eq!(started.bound_port, Some(manual_port));
    // Starting twice is refused.
    assert_eq!(
        code_of(forward_start_impl(c, OWNER, conn.clone(), manual.clone()).await),
        ErrorCode::AlreadyExists
    );

    // Data flows: the sshd banner arrives through the tunnel.
    let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", manual_port))
        .await
        .unwrap();
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(10), sock.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(buf[..n].starts_with(b"SSH-2.0-"), "{:?}", &buf[..n]);
    drop(sock);
    // Byte counters are reported (status updates are throttled to ~1 s).
    let mut counted = false;
    for _ in 0..30 {
        let st = forwards_status_impl(c, OWNER, conn.clone()).await.unwrap();
        if st[0].bytes_in >= n as u64 {
            counted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(counted, "bytes_in reported in forwards_status");

    // Stop: listener closed, reported stopped; stopping again is fine.
    forward_stop_impl(c, OWNER, conn.clone(), manual.clone())
        .await
        .unwrap();
    forward_stop_impl(c, OWNER, conn.clone(), manual.clone())
        .await
        .unwrap();
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", manual_port))
        .await
        .is_err());
    let st = forwards_status_impl(c, OWNER, conn.clone()).await.unwrap();
    assert_eq!(st[0].state, ForwardState::Stopped);
    // Unknown forward id and foreign window: notFound.
    assert_eq!(
        code_of(forward_start_impl(c, OWNER, conn.clone(), termpeek_store::new_id()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code_of(forward_start_impl(c, "other", conn.clone(), manual.clone()).await),
        ErrorCode::NotFound
    );
    // Disconnect closes the auto-started listener too.
    disconnect_impl(c, OWNER, conn).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", auto_port))
        .await
        .is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn non_loopback_forward_needs_explicit_opt_in() {
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let fwd = |allow: bool| Forward {
        id: termpeek_store::new_id(),
        kind: ForwardKind::Dynamic,
        bind_host: "0.0.0.0".into(),
        bind_port: free_port(),
        target_host: None,
        target_port: None,
        auto_start: true,
        allow_non_loopback: allow,
    };
    // The command layer refuses to save it without the flag.
    let mut sess = env.session("open", env.target, key_auth(&env));
    sess.forwards = vec![fwd(false)];
    assert_eq!(
        code_of(session_save_impl(c, sess).await),
        ErrorCode::InvalidInput
    );
    // A sessions file that has one anyway (older version, hand edit) still
    // cannot start it: not by auto-start, not by forward_start.
    let bad = fwd(false);
    let bad_id = bad.id.clone();
    let mut stored: termpeek_store::Session =
        env.session("open", env.target, key_auth(&env)).into();
    stored.forwards = vec![bad.into()];
    let stored = c.sessions().unwrap().save(stored).unwrap();
    let (ev, rx) = events();
    let seen = responder(c.clone(), rx, Arc::new(|_: &Value| None));
    let conn = connect_impl(c, OWNER, stored.id.clone(), ev)
        .await
        .unwrap()
        .connection_id;
    let err = wait_for(&seen, 10, |e| {
        e["kind"] == "forward" && e["status"]["forwardId"] == bad_id.as_str()
    })
    .await
    .expect("auto-start reports the refusal");
    assert_eq!(err["status"]["state"], "error");
    assert_eq!(
        code_of(forward_start_impl(c, OWNER, conn.clone(), bad_id.clone()).await),
        ErrorCode::PermissionDenied
    );
    let st = forwards_status_impl(c, OWNER, conn.clone()).await.unwrap();
    assert_ne!(st[0].state, ForwardState::Active);
    c.close_owner(OWNER).await;

    // With the flag it is allowed (bound on all interfaces).
    let mut sess = env.session("open-ok", env.target, key_auth(&env));
    let ok = fwd(true);
    let ok_id = ok.id.clone();
    sess.forwards = vec![Forward {
        auto_start: false,
        ..ok
    }];
    let s = session_save_impl(c, sess).await.unwrap();
    let (ev, rx) = events();
    let _seen = responder(c.clone(), rx, Arc::new(|_: &Value| None));
    let conn = connect_impl(c, OWNER, s.id, ev)
        .await
        .unwrap()
        .connection_id;
    let st = forward_start_impl(c, OWNER, conn, ok_id).await.unwrap();
    assert_eq!(st.state, ForwardState::Active);
    c.close_owner(OWNER).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_through_bastion_labels_every_hop() {
    let Some(env) = env() else { return };
    let Some(bastion_port) = env.bastion else {
        eprintln!("skipping: no bastion port");
        return;
    };
    // Empty known_hosts: both hops ask about their host key.
    let t = app();
    let c = &t.core;
    let bastion = session_save_impl(c, env.session("bastion", bastion_port, key_auth(&env)))
        .await
        .unwrap();
    // The target uses password auth with a prompt, so its prompt must be
    // labelled with the target, not the bastion.
    let mut hidden = env.session(
        "hidden",
        22,
        AuthConfig::Password {
            credential_id: None,
        },
    );
    hidden.host = "hidden".into();
    hidden.jump = vec![bastion.id.clone()];
    let hidden = session_save_impl(c, hidden).await.unwrap();
    let pw = env.password();
    let (ev, rx) = events();
    let seen = responder(
        c.clone(),
        rx,
        Arc::new(move |p: &Value| match p["kind"].as_str() {
            Some("hostKeyUnknown") => Some(PromptReply::Accept { remember: false }),
            Some("password") => Some(PromptReply::Secret {
                value: SecretString::from(pw.clone()),
                save: false,
            }),
            _ => None,
        }),
    );
    let conn = connect_impl(c, OWNER, hidden.id, ev)
        .await
        .unwrap()
        .connection_id;
    let b = format!("127.0.0.1:{bastion_port}");
    let h = "hidden:22".to_string();
    let hk: Vec<String> = kinds(&seen, "hostKeyUnknown")
        .iter()
        .map(|e| e["prompt"]["hop"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(hk, vec![b.clone(), h.clone()]);
    let pwp = kinds(&seen, "password");
    assert_eq!(pwp.len(), 1);
    assert_eq!(pwp[0]["prompt"]["hop"], h.as_str());
    // Saving is offered for the target's own password (its session uses
    // password auth), and was declined, so nothing is stored.
    assert_eq!(pwp[0]["prompt"]["canSave"], true);
    assert!(t.backend.is_empty());
    // The responder task logs events asynchronously: wait for the last one.
    assert!(wait_for(&seen, 5, |e| e["kind"] == "state"
        && e["state"] == "connected")
    .await
    .is_some());
    // State events in order, each naming its hop.
    let states: Vec<(String, String)> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "state")
        .map(|e| {
            (
                e["state"].as_str().unwrap().to_string(),
                e["hop"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        states,
        vec![
            ("connecting".into(), b.clone()),
            ("authenticating".into(), b.clone()),
            ("connecting".into(), h.clone()),
            ("authenticating".into(), h.clone()),
            ("connected".into(), String::new()),
        ]
    );
    // authenticating only after the host key was accepted.
    let log = seen.lock().unwrap().clone();
    let pos = |f: &dyn Fn(&Value) -> bool| log.iter().position(f).unwrap();
    assert!(
        pos(&|e| e["kind"] == "prompt" && e["prompt"]["hop"] == h.as_str())
            < pos(&|e| e["state"] == "authenticating" && e["hop"] == h.as_str())
    );
    let info = wait_for(&seen, 5, |e| e["kind"] == "connInfo")
        .await
        .unwrap();
    let hops = info["hops"].as_array().unwrap();
    assert_eq!(hops.len(), 2);
    assert_eq!(hops[0]["port"], bastion_port);
    assert_eq!(hops[1]["host"], "hidden");
    assert!(hops[1]["fingerprint"]
        .as_str()
        .unwrap()
        .starts_with("SHA256:"));
    assert_ne!(hops[0]["fingerprint"], hops[1]["fingerprint"]);
    // The method that actually worked on the target.
    assert_eq!(info["authMethod"], "password");
    // Proof we are on hidden, over SFTP this time.
    let home = sftp_list_impl(c, OWNER, conn.clone(), ".".into())
        .await
        .unwrap();
    assert!(home.entries.iter().any(|e| e.name == "whoami.txt"));
    c.close_owner(OWNER).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn title_events_from_osc() {
    let Some(env) = env() else { return };
    let t = trusted(&env);
    let c = &t.core;
    let (conn, seen) = connect_target(&t, &env, |_| {}).await;
    let (d, mut out) = data();
    let pane = shell_open_impl(c, OWNER, conn, 80, 24, d)
        .await
        .unwrap()
        .pane_id;
    pane_write_impl(
        c,
        OWNER,
        pane.clone(),
        // Pauses keep each title in its own output chunk: within one chunk
        // only the latest title is reported.
        b"printf '\\033]2;termpeek-title\\007'; sleep 0.4; printf '\\033]0;ev\\001il\\302\\205x\\007'; sleep 0.4; echo marker-done\n"
            .to_vec(),
    )
    .await
    .unwrap();
    let _ = read_until(&mut out, "marker-done", 10).await;
    let ev = wait_for(&seen, 5, |e| {
        e["kind"] == "title" && e["title"] == "termpeek-title"
    })
    .await
    .expect("title event");
    assert_eq!(ev["paneId"], pane.as_str());
    // Control characters (C0 \001 and C1 NEL) are stripped in Rust.
    assert!(
        wait_for(&seen, 5, |e| e["kind"] == "title" && e["title"] == "evilx")
            .await
            .is_some()
    );
    c.close_owner(OWNER).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn demo_mode_uses_keys_and_never_the_store() {
    let Some(env) = env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = termpeek_app_lib::app::AppConfig::demo(dir.path().join("demo"));
    cfg.prompt_timeout = Duration::from_secs(30);
    let core = Arc::new(AppCore::open(cfg));
    let s = session_save_impl(
        &core,
        env.session("app-prod-01", env.target, key_auth(&env)),
    )
    .await
    .unwrap();
    // Saving a password is refused with storeUnavailable.
    assert_eq!(
        code_of(credential_set_impl(&core, s.id.clone(), "x-demo".to_string()).await),
        ErrorCode::StoreUnavailable
    );
    let (ev, rx) = events();
    let seen = responder(core.clone(), rx, accept_host_keys());
    let conn = connect_impl(&core, OWNER, s.id, ev)
        .await
        .unwrap()
        .connection_id;
    assert_eq!(
        kinds(&seen, "hostKeyUnknown").len(),
        1,
        "user known_hosts not read"
    );
    // The accepted key went to the demo dir's own known_hosts.
    let kh = std::fs::read_to_string(dir.path().join("demo").join("known_hosts")).unwrap();
    assert!(kh.contains(&format!("[127.0.0.1]:{}", env.target)));
    disconnect_impl(&core, OWNER, conn).await.unwrap();
}

/// tests/docker/demo-seed.sh writes a config the app opens in demo mode and
/// connects with, through the jump host, without any prompt.
#[tokio::test(flavor = "multi_thread")]
async fn demo_seed_script_produces_a_working_config() {
    let Some(_env) = env() else { return };
    let dir = tempfile::tempdir().unwrap();
    let demo = dir.path().join("demo");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/docker/demo-seed.sh");
    let st = std::process::Command::new("bash")
        .arg(&script)
        .arg(&demo)
        .status()
        .unwrap();
    assert!(st.success());
    let core = Arc::new(AppCore::open(termpeek_app_lib::app::AppConfig::demo(demo)));
    let list = sessions_list_impl(&core).await.unwrap();
    let mut names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["app-prod-01", "bastion-eu", "db-staging-02"]);
    let db = list.iter().find(|s| s.name == "db-staging-02").unwrap();
    let (ev, rx) = events();
    let seen = responder(core.clone(), rx, Arc::new(|_: &Value| None));
    let conn = connect_impl(&core, OWNER, db.id.clone(), ev)
        .await
        .unwrap()
        .connection_id;
    assert!(seen.lock().unwrap().iter().all(|e| e["kind"] != "prompt"));
    let home = sftp_list_impl(&core, OWNER, conn, ".".into())
        .await
        .unwrap();
    assert!(home.entries.iter().any(|e| e.name == "whoami.txt"));
    core.close_owner(OWNER).await;
}
