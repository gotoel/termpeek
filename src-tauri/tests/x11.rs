//! End to end: a session with X11 on runs `xeyes` on a real OpenSSH server
//! and its window appears on a local X server. Run by `tests/docker/x11.sh`,
//! which sets the variables; skipped otherwise.

mod common;

use std::process::Command;
use std::time::Duration;

use common::*;
use serde_json::Value;
use termpeek_app_lib::ipc::connections::*;
use termpeek_app_lib::ipc::panes::*;
use termpeek_app_lib::ipc::sessions::*;
use termpeek_app_lib::ipc::types::*;
use tokio::sync::mpsc::UnboundedReceiver;

fn windows() -> String {
    let out = Command::new("xwininfo")
        .args(["-root", "-tree"])
        .output()
        .expect("xwininfo");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

async fn x11_state(rx: &mut UnboundedReceiver<Value>) -> String {
    let next = async {
        loop {
            let ev = rx.recv().await.expect("events open");
            if ev["kind"] == "x11" {
                return ev["state"].as_str().unwrap().to_string();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("x11 event")
}

#[tokio::test(flavor = "multi_thread")]
async fn xeyes_over_openssh_appears_on_the_local_display() {
    let Ok(port) = std::env::var("TERMPEEK_TEST_X11_PORT") else {
        eprintln!("skipping: run tests/docker/x11.sh");
        return;
    };
    let real_cookie = std::env::var("TERMPEEK_TEST_X11_REAL_COOKIE").unwrap();
    let t = app();
    let c = &t.core;
    let session = Session {
        id: String::new(),
        name: "x11".into(),
        folder: String::new(),
        host: "127.0.0.1".into(),
        port: port.parse().unwrap(),
        user: "tester".into(),
        auth: AuthConfig::Key {
            key_path: std::env::var("TERMPEEK_TEST_X11_KEY").unwrap(),
            cert_path: None,
            credential_id: None,
        },
        jump: vec![],
        forwards: vec![],
        env: None,
        follow_cwd: false,
        x11: true,
        agent_forward: false,
        legacy_algos: false,
        startup_command: None,
        icon: None,
        color: None,
    };
    let s = session_save_impl(c, session).await.unwrap();

    let (ev, mut raw) = events();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let core = c.clone();
    tokio::spawn(async move {
        while let Some(ev) = raw.recv().await {
            if ev["kind"] == "prompt" {
                let id = ev["promptId"].as_str().unwrap().to_string();
                let yes = PromptReply::Accept { remember: true };
                prompt_reply_impl(&core, OWNER, id, yes).await.unwrap();
            }
            let _ = tx.send(ev);
        }
    });
    let conn = connect_impl(c, OWNER, s.id, ev)
        .await
        .unwrap()
        .connection_id;
    let (d, mut out) = data();
    let pane = shell_open_impl(c, OWNER, conn, 200, 24, d)
        .await
        .unwrap()
        .pane_id;
    assert_eq!(x11_state(&mut rx).await, "active");
    let write = |s: &str| pane_write_impl(c, OWNER, pane.clone(), s.as_bytes().to_vec());

    // The server only ever gets a fake cookie.
    write("xauth list; echo DISPLAY=$DISPLAY do''ne\n")
        .await
        .unwrap();
    let (text, _) = read_until(&mut out, " done", 15).await;
    println!("{text}");
    assert!(text.contains("MIT-MAGIC-COOKIE-1"), "{text}");
    assert!(!text.contains(&real_cookie), "real cookie on the server");

    assert!(!windows().contains("xeyes"));
    write("xeyes -geometry 300x200+150+120 &\n").await.unwrap();
    let mut found = false;
    for _ in 0..100 {
        if windows().contains("xeyes") {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(found, "no xeyes window:\n{}", windows());
    tokio::time::sleep(Duration::from_secs(1)).await; // let it draw
    println!("{}", windows());
    if let Ok(shot) = std::env::var("TERMPEEK_TEST_X11_SHOT") {
        let st = Command::new("xwd")
            .args(["-root", "-silent", "-out", &shot])
            .status()
            .unwrap();
        assert!(st.success());
    }

    // An app with a wrong cookie is turned away.
    write("cp ~/.Xauthority /tmp/bad; xauth -f /tmp/bad add $DISPLAY . $(printf '0%.0s' {1..32}); XAUTHORITY=/tmp/bad xeyes; echo exit=$? do''ne\n")
        .await
        .unwrap();
    let (text, _) = read_until(&mut out, " done", 15).await;
    println!("{text}");
    assert!(text.contains("exit=1 done"), "{text}");

    write("kill %1; exit\n").await.unwrap();
    assert_eq!(x11_state(&mut rx).await, "off");
}
