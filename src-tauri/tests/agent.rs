//! Agent control, session logs, server stats and sharing against the
//! tests/docker OpenSSH hosts (see docker.rs for how to run them).
#![cfg(unix)]

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::*;
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use termpeek_app_lib::agent::{agent_reply_impl, agent_revoke_impl, Answer, Request, SOCKET};
use termpeek_app_lib::app::AppCore;
use termpeek_app_lib::ipc::connections::*;
use termpeek_app_lib::ipc::panes::*;
use termpeek_app_lib::ipc::sessions::*;
use termpeek_app_lib::ipc::settings::*;
use termpeek_app_lib::ipc::stats::conn_stats_impl;
use termpeek_app_lib::ipc::types::*;
use termpeek_app_lib::registry::PaneIo;

fn host() -> Option<(u16, String, PathBuf)> {
    let port = std::env::var("TERMPEEK_TEST_TARGET_PORT")
        .ok()
        .and_then(|p| p.parse().ok());
    let dir = std::env::var("TERMPEEK_TEST_SECRETS_DIR")
        .ok()
        .map(PathBuf::from);
    match port.zip(dir) {
        Some((port, dir)) => Some((
            port,
            std::env::var("TERMPEEK_TEST_USER").unwrap_or_else(|_| "tester".into()),
            dir,
        )),
        None if std::env::var("TERMPEEK_TEST_REQUIRE_DOCKER").as_deref() == Ok("1") => {
            panic!("docker test hosts required")
        }
        None => {
            eprintln!("skipping: tests/docker not running");
            None
        }
    }
}

async fn saved(core: &Arc<AppCore>, name: &str) -> Option<Session> {
    let (port, user, dir) = host()?;
    let s: Session = serde_json::from_value(json!({
        "id": "", "name": name, "folder": "Docker", "host": "127.0.0.1", "port": port, "user": user,
        "auth": {"kind": "key", "keyPath": dir.join("id_ed25519")},
        "jump": [], "forwards": [], "env": null, "followCwd": true, "x11": false,
        "agentForward": false, "legacyAlgos": false
    }))
    .unwrap();
    Some(session_save_impl(core, s).await.unwrap())
}

/// Connects (accepting the host key) and opens a shell.
async fn open(
    core: &Arc<AppCore>,
    id: &str,
) -> (
    String,
    String,
    tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let (ch, mut rx) = events();
    let c = core.clone();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            if ev["kind"] == "prompt" {
                let id = ev["promptId"].as_str().unwrap().to_string();
                let _ =
                    prompt_reply_impl(&c, OWNER, id, PromptReply::Accept { remember: true }).await;
            }
        }
    });
    let conn = connect_impl(core, OWNER, id.into(), ch)
        .await
        .unwrap()
        .connection_id;
    let (d, out) = data();
    let pane = shell_open_impl(core, OWNER, conn.clone(), 100, 30, d)
        .await
        .unwrap()
        .pane_id;
    (conn, pane, out)
}

async fn set(core: &Arc<AppCore>, patch: Value) {
    let mut s = serde_json::to_value(settings_get_impl(core).await.unwrap()).unwrap();
    for (k, v) in patch.as_object().unwrap() {
        s[k] = v.clone();
    }
    settings_set_impl(core, serde_json::from_value(s).unwrap())
        .await
        .unwrap();
}

/// What `termpeek-app mcp` does for one tool call.
async fn call(app: &TestApp, client: &str, tool: &str, args: Value) -> Answer {
    let path = app.core.cfg.config_dir.join(SOCKET);
    let r = Request {
        client: client.into(),
        name: "Test agent".into(),
        tool: tool.into(),
        args,
    };
    tokio::task::spawn_blocking(move || {
        use std::io::{BufRead, BufReader, Write};
        let mut s = std::os::unix::net::UnixStream::connect(path).unwrap();
        let mut l = serde_json::to_vec(&r).unwrap();
        l.push(b'\n');
        s.write_all(&l).unwrap();
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(&out).unwrap()
    })
    .await
    .unwrap()
}

/// Plays the window: opens a terminal for every request, or says no.
fn window(core: &Arc<AppCore>, allow: bool) -> Arc<Mutex<Vec<Value>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    core.agents.subscribe(
        OWNER,
        Channel::new(move |b| {
            if let InvokeResponseBody::Json(s) = b {
                let _ = tx.send(serde_json::from_str(&s).unwrap());
            }
            Ok(())
        }),
    );
    let (core, log) = (core.clone(), seen.clone());
    tokio::spawn(async move {
        let mut keep = Vec::new();
        while let Some(ev) = rx.recv().await {
            log.lock().unwrap().push(ev.clone());
            if ev["kind"] != "open" {
                continue;
            }
            let req = ev["requestId"].as_str().unwrap().to_string();
            if allow {
                let (_, pane, out) = open(&core, ev["sessionId"].as_str().unwrap()).await;
                keep.push(out);
                agent_reply_impl(&core, OWNER, req, Some(pane), None).unwrap();
            } else {
                agent_reply_impl(&core, OWNER, req, None, Some("The user said no.".into()))
                    .unwrap();
            }
        }
    });
    seen
}

async fn open_for_agent(app: &TestApp) -> String {
    let a = call(app, "a", "open_terminal", json!({"server": "box"})).await;
    assert!(a.ok, "{}", a.text);
    a.text.rsplit(' ').next().unwrap().trim().to_string()
}

/// The terminal shows an empty prompt, and still does a moment later.
async fn back_at_prompt(core: &AppCore, pane: &str) {
    let entry = core.registry.pane(OWNER, &pane.parse().unwrap()).unwrap();
    let PaneIo::Remote { tap, .. } = &entry.io else {
        panic!("not remote");
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let line = tap.lock().unwrap().log.prompt();
    assert!(line.trim_end().ends_with(['$', '#', '>']), "{line:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_works_only_in_its_own_visible_terminals() {
    let app = app();
    let Some(s) = saved(&app.core, "box").await else {
        return;
    };
    let socket = app.core.cfg.config_dir.join(SOCKET);
    app.core.start_agents();
    assert!(!socket.exists(), "off by default");
    set(
        &app.core,
        json!({"agentControl": {"enabled": true, "ask": true}}),
    )
    .await;
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let a = call(&app, "a", "open_terminal", json!({"server": "box"})).await;
    assert!(!a.ok, "no window is watching: {}", a.text);

    let seen = window(&app.core, true);
    let list = call(&app, "a", "list_servers", json!({})).await.text;
    assert!(list.contains("Docker/box"), "{list}");
    assert!(!list.contains("id_ed25519") && !list.contains(&s.id));

    let a = call(&app, "a", "open_terminal", json!({"server": "docker/BOX"})).await;
    assert!(a.ok, "{}", a.text);
    let term = a.text.rsplit(' ').next().unwrap().trim().to_string();

    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "echo one; echo $((20+3))"}),
    )
    .await;
    assert_eq!((a.ok, a.text.as_str()), (true, "one\n23"));
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "true"}),
    )
    .await;
    assert_eq!(a.text, "[No output]");
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "cd /tmp && sleep 1 && pwd"}),
    )
    .await;
    assert_eq!(a.text, "/tmp");
    let typed: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "typed")
        .cloned()
        .collect();
    assert_eq!(typed.len(), 3);
    assert_eq!(typed[1]["text"], "true");

    // Another agent, and terminals the user opened, are out of reach.
    let b = call(&app, "b", "read_terminal", json!({"terminal": term})).await;
    assert!(!b.ok);
    let (_, mine, _out) = open(&app.core, &s.id).await;
    let a = call(&app, "a", "read_terminal", json!({"terminal": mine})).await;
    assert!(!a.ok);
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "a\nb"}),
    )
    .await;
    assert!(!a.ok);

    // A command that goes on, then ctrl+c.
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "sleep 300", "timeout_seconds": 1}),
    )
    .await;
    assert!(a.ok && a.text.contains("Still running"), "{}", a.text);
    let a = call(
        &app,
        "a",
        "send_keys",
        json!({"terminal": term, "keys": ["ctrl+c"]}),
    )
    .await;
    assert!(a.text.contains("^C"), "{}", a.text);

    // Stop: the running command is interrupted and the agent is locked out.
    let started = Instant::now();
    let (core, args) = (
        app.core.clone(),
        json!({"terminal": term, "command": "sleep 60"}),
    );
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        agent_revoke_impl(&core, None).await.unwrap();
    });
    let a = call(&app, "a", "run_command", args).await;
    stopper.await.unwrap();
    assert!(!a.ok && a.text.contains("stopped you"), "{}", a.text);
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(
        !call(&app, "a", "read_terminal", json!({"terminal": term}))
            .await
            .ok
    );
    assert!(app.core.agents.held().is_empty());

    // Stop while a command waits for the prompt: it is never typed.
    let term = open_for_agent(&app).await;
    call(
        &app,
        "a",
        "send_keys",
        json!({"terminal": term, "text": "sleep 90", "keys": ["enter"]}),
    )
    .await;
    let core = app.core.clone();
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        agent_revoke_impl(&core, None).await.unwrap();
    });
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "sleep 77"}),
    )
    .await;
    stopper.await.unwrap();
    assert!(!a.ok && a.text.contains("stopped you"), "{}", a.text);
    // `sleep 90` was interrupted, though it was started with send_keys.
    back_at_prompt(&app.core, &term).await;

    // Stop after a command outlived its time limit.
    let term = open_for_agent(&app).await;
    let a = call(
        &app,
        "a",
        "run_command",
        json!({"terminal": term, "command": "sleep 80", "timeout_seconds": 1}),
    )
    .await;
    assert!(a.text.contains("Still running"), "{}", a.text);
    agent_revoke_impl(&app.core, Some(term.clone()))
        .await
        .unwrap();
    back_at_prompt(&app.core, &term).await;

    // Terminals the user closed do not count against the agent.
    let term = open_for_agent(&app).await;
    app.core
        .registry
        .close_pane(OWNER, &term.parse().unwrap())
        .await
        .unwrap();
    let a = call(&app, "a", "list_terminals", json!({})).await;
    assert_eq!(a.text, "You have no open terminals.");
    assert!(app.core.agents.held().is_empty());

    set(
        &app.core,
        json!({"agentControl": {"enabled": false, "ask": true}}),
    )
    .await;
    assert!(!socket.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_is_refused_when_the_user_says_no() {
    let app = app();
    if saved(&app.core, "box").await.is_none() {
        return;
    }
    set(
        &app.core,
        json!({"agentControl": {"enabled": true, "ask": true}}),
    )
    .await;
    window(&app.core, false);
    let a = call(&app, "a", "open_terminal", json!({"server": "box"})).await;
    assert_eq!((a.ok, a.text.as_str()), (false, "The user said no."));
    let a = call(&app, "a", "open_terminal", json!({"server": "nope"})).await;
    assert!(!a.ok);
    app.core.agents.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn stats_and_logs_of_a_real_server() {
    let app = app();
    let Some(s) = saved(&app.core, "log box").await else {
        return;
    };
    let (conn, pane, mut out) = open(&app.core, &s.id).await;
    let st = conn_stats_impl(&app.core, OWNER, conn.clone())
        .await
        .unwrap();
    assert!(
        st.mem_total.unwrap() > st.mem_used.unwrap()
            && st.disk_total.is_some()
            && st.load.is_some()
    );
    assert_eq!(st.cpu, None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        conn_stats_impl(&app.core, OWNER, conn)
            .await
            .unwrap()
            .cpu
            .unwrap()
            <= 100
    );

    let logs = app.core.cfg.config_dir.join("logs");
    let mut say = async |line: &str, wait: &str| {
        pane_write_impl(
            &app.core,
            OWNER,
            pane.clone(),
            format!("{line}\r").into_bytes(),
        )
        .await
        .unwrap();
        let (got, _) = read_until(&mut out, wait, 15).await;
        assert!(got.contains(wait), "{got}");
    };
    say("echo not''logged", "notlogged").await;
    assert!(!logs.exists(), "off by default");
    set(
        &app.core,
        json!({"sessionLogs": {"enabled": true, "keepDays": 7}}),
    )
    .await;
    say("echo logged''1", "logged1").await;
    say("export DB_PASSWORD=Hunter2x; echo next''1", "next1").await;
    // Typed without echo: never in the output, so never in the log.
    say("read -s x && echo got''it", "\n").await;
    say("Hidden-Hunter2x", "gotit").await;
    pane_close_impl(&app.core, OWNER, pane.clone())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let files: Vec<_> = std::fs::read_dir(&logs).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    let text = std::fs::read_to_string(files[0].path()).unwrap();
    assert!(
        text.contains("logged1") && text.contains("DB_PASSWORD=[hidden]"),
        "{text}"
    );
    assert!(
        !text.contains("Hunter2x") && !text.contains("notlogged"),
        "{text}"
    );
}
