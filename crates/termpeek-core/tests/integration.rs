//! Integration tests against a real OpenSSH server. Skipped (pass with a
//! message) unless TERMPEEK_TEST_TARGET_PORT is set. Start the shared hosts
//! with `tests/docker/setup.sh && . tests/docker/.secrets/env` (the older
//! `crates/termpeek-core/tests/support/start.sh` container also works).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use termpeek_core::*;

macro_rules! env_or_skip {
    () => {
        match Env::get() {
            Some(e) => e,
            None => return,
        }
    };
}

macro_rules! some_or_skip {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return,
        }
    };
}

fn key_cfg(path: std::path::PathBuf) -> AuthConfig {
    AuthConfig::Key {
        key_path: path,
        cert_path: None,
        credential_id: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unknown_host_key_prompts_then_connects_and_is_remembered() {
    let env = env_or_skip!();
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let kh = known_hosts(dir.path());

    let p = TestPrompter::new().password(&pw).arc();
    let conn = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        kh.clone(),
        p.clone(),
        no_creds(),
    )
    .await
    .expect("connect");
    {
        let calls = p.calls.lock().unwrap();
        assert_eq!(calls.unknown.len(), 1);
        let prompt = &calls.unknown[0];
        assert_eq!(prompt.port, env.target_port);
        assert!(prompt.fingerprint.starts_with("SHA256:"));
        assert_eq!(prompt.fingerprint, conn.info().host_key_fingerprint);
        // Modern server presents ed25519 first with our preferences.
        assert_eq!(prompt.key_type, "ssh-ed25519");
    }
    conn.disconnect().await.unwrap();
    assert_eq!(conn.closed().await, DisconnectReason::Local);

    // Remembered: second connect does not prompt.
    let p2 = TestPrompter::new()
        .host_key(HostKeyDecision::Reject)
        .password(&pw)
        .arc();
    let conn2 = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        kh,
        p2.clone(),
        no_creds(),
    )
    .await
    .expect("second connect");
    assert!(p2.calls.lock().unwrap().unknown.is_empty());
    conn2.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_unknown_host_key_is_refused() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let p = TestPrompter::new().host_key(HostKeyDecision::Reject).arc();
    let e = Connection::connect(
        env.params(AuthConfig::Interactive),
        known_hosts(dir.path()),
        p.clone(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::HostKeyRejected);
    assert_eq!(
        p.calls.lock().unwrap().password,
        0,
        "no auth after rejection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn accept_once_does_not_write_known_hosts() {
    let env = env_or_skip!();
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let kh = known_hosts(dir.path());
    let p = TestPrompter::new()
        .host_key(HostKeyDecision::Accept { remember: false })
        .password(&pw)
        .arc();
    let c = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        kh.clone(),
        p,
        no_creds(),
    )
    .await
    .unwrap();
    c.disconnect().await.unwrap();
    assert!(!kh.app_file().exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn changed_host_key_is_refused_and_cannot_be_overridden() {
    let env = env_or_skip!();
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let kh = known_hosts(dir.path());
    // Record a different ed25519 key for this host:port.
    let impostor = russh::keys::PublicKey::from_openssh(
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILpvaU4dNx3m4H6X949UiucDEreyEKQak3pPXPAQ9+TX",
    )
    .unwrap();
    kh.add("127.0.0.1", env.target_port, &impostor).unwrap();

    // A prompter that would accept anything still cannot get through.
    let p = TestPrompter::new()
        .host_key(HostKeyDecision::Accept { remember: true })
        .password(&pw)
        .arc();
    let e = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        kh.clone(),
        p.clone(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::HostKeyChanged);
    let calls = p.calls.lock().unwrap();
    assert!(calls.unknown.is_empty(), "must not offer an accept prompt");
    assert_eq!(calls.changed.len(), 1);
    assert_eq!(
        calls.changed[0].known_fingerprint,
        "SHA256:rF/w03E0EHc3uyhUmRqPXaKUFjmWNLjDXD3K/kkuwXg"
    );
    assert_eq!(calls.password, 0, "no credentials sent to an impostor");
    assert!(e.to_string().contains("changed"));
    // Nothing was added to the app file.
    let content = std::fs::read_to_string(kh.app_file()).unwrap();
    assert_eq!(content.lines().count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_host_key_is_refused() {
    let env = env_or_skip!();
    let ed = some_or_skip!(env.read("target_host_ed25519.pub"));
    let dir = tempfile::tempdir().unwrap();
    let kh = known_hosts(dir.path());
    std::fs::create_dir_all(kh.app_file().parent().unwrap()).unwrap();
    std::fs::write(kh.app_file(), format!("@revoked * {ed}\n")).unwrap();
    let p = TestPrompter::new().arc();
    let e = Connection::connect(
        env.params(AuthConfig::Interactive),
        kh,
        p.clone(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::HostKeyRejected);
    assert!(p.calls.lock().unwrap().unknown.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn known_rsa_host_key_is_preferred() {
    // Only the RSA host key is recorded; the policy must put RSA first so the
    // connection verifies instead of reporting "changed".
    let env = env_or_skip!();
    let rsa = some_or_skip!(env.read("target_host_rsa.pub"));
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let kh = known_hosts(dir.path());
    kh.add(
        "127.0.0.1",
        env.target_port,
        &russh::keys::PublicKey::from_openssh(&rsa).unwrap(),
    )
    .unwrap();
    let p = TestPrompter::new().password(&pw).arc();
    let c = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        kh,
        p.clone(),
        no_creds(),
    )
    .await
    .expect("connect with known rsa key");
    assert_eq!(c.info().host_key_type, "ssh-rsa");
    assert!(p.calls.lock().unwrap().unknown.is_empty());
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn key_auth_ed25519_ecdsa_rsa() {
    let env = env_or_skip!();
    for name in ["id_ed25519", "id_ecdsa", "id_rsa"] {
        // The shared hosts have no ecdsa user key.
        let Some(key) = env.file(name) else { continue };
        let dir = tempfile::tempdir().unwrap();
        let p = TestPrompter::new().arc();
        let c = Connection::connect(
            env.params(key_cfg(key)),
            trusted_known_hosts(&env, dir.path()),
            p.clone(),
            no_creds(),
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        {
            let calls = p.calls.lock().unwrap();
            assert_eq!(
                calls.password + calls.passphrase + calls.interactive.len(),
                0,
                "{name}"
            );
        }
        c.disconnect().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_key_prompts_for_passphrase_and_retries() {
    let env = env_or_skip!();
    let key = some_or_skip!(env.file("id_ed25519_enc"));
    let pass = some_or_skip!(env.read("passphrase"));
    let dir = tempfile::tempdir().unwrap();
    let creds = Arc::new(MemCreds::default());
    let p = TestPrompter::new()
        .passphrase("wrong-passphrase")
        .passphrase(&pass)
        .saving()
        .arc();
    let c = Connection::connect(
        env.params(key_cfg(key.clone())),
        trusted_known_hosts(&env, dir.path()),
        p.clone(),
        creds.clone(),
    )
    .await
    .expect("connect with encrypted key");
    assert_eq!(p.calls.lock().unwrap().passphrase, 2);
    assert_eq!(c.info().auth_method, "publickey");
    c.disconnect().await.unwrap();
    // Saved after success, as a passphrase for that key.
    {
        let saved = creds.saved.lock().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].0,
            CredentialKind::Passphrase {
                key_path: key.clone()
            }
        );
        assert_eq!(saved[0].1, pass);
    }

    // Saved passphrase is used without prompting.
    creds
        .stored
        .lock()
        .unwrap()
        .push(("cred-1".into(), pass.clone()));
    let p2 = TestPrompter::new().arc();
    let c2 = Connection::connect(
        env.params(AuthConfig::Key {
            key_path: key,
            cert_path: None,
            credential_id: Some("cred-1".into()),
        }),
        trusted_known_hosts(&env, dir.path()),
        p2.clone(),
        creds,
    )
    .await
    .expect("connect with saved passphrase");
    assert_eq!(p2.calls.lock().unwrap().passphrase, 0);
    c2.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn encrypted_key_cancel_is_cancelled() {
    let env = env_or_skip!();
    let key = some_or_skip!(env.file("id_ed25519_enc"));
    let dir = tempfile::tempdir().unwrap();
    let e = Connection::connect(
        env.params(key_cfg(key)),
        trusted_known_hosts(&env, dir.path()),
        TestPrompter::new().arc(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn password_auth_and_saved_password() {
    let env = env_or_skip!();
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let creds = Arc::new(MemCreds::default());
    creds
        .stored
        .lock()
        .unwrap()
        .push(("pw-1".into(), pw.clone()));
    let p = TestPrompter::new().arc();
    let c = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: Some("pw-1".into()),
        }),
        trusted_known_hosts(&env, dir.path()),
        p.clone(),
        creds,
    )
    .await
    .expect("saved password");
    assert_eq!(p.calls.lock().unwrap().password, 0);
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_fails_with_auth_failed_and_no_secret_in_error() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let bad = "Wr0ng-S3cret-Value";
    let p = TestPrompter::new()
        .password(bad)
        .password(bad)
        .password(bad)
        .answers(&[bad])
        .answers(&[bad])
        .answers(&[bad])
        .arc();
    let e = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        trusted_known_hosts(&env, dir.path()),
        p,
        no_creds(),
    )
    .await
    .unwrap_err();
    // Once all scripted answers are used up the prompter "cancels"; both
    // outcomes are acceptable, but most servers fail first.
    assert!(
        matches!(e.code(), ErrorCode::AuthFailed | ErrorCode::Cancelled),
        "{e}"
    );
    let shown = format!("{e} {e:?}");
    assert!(!shown.contains(bad), "secret leaked: {shown}");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_only_is_auth_failed() {
    // Password-only server path: limit to the password method by giving no
    // interactive answers but checking the code when the server gives up.
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let bad = "another-Wrong-one";
    let mut p = TestPrompter::new()
        .password(bad)
        .password(bad)
        .password(bad);
    for _ in 0..16 {
        p = p.answers(&[bad]);
    }
    let e = Connection::connect(
        env.params(AuthConfig::Password {
            credential_id: None,
        }),
        trusted_known_hosts(&env, dir.path()),
        p.arc(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::AuthFailed, "{e}");
    assert!(!format!("{e} {e:?}").contains(bad));
}

#[tokio::test(flavor = "multi_thread")]
async fn keyboard_interactive() {
    let env = env_or_skip!();
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let p = TestPrompter::new().answers(&[&pw]).arc();
    let c = Connection::connect(
        env.params(AuthConfig::Interactive),
        trusted_known_hosts(&env, dir.path()),
        p.clone(),
        no_creds(),
    )
    .await
    .expect("keyboard-interactive");
    {
        let calls = p.calls.lock().unwrap();
        assert_eq!(calls.interactive.len(), 1);
        assert_eq!(calls.interactive[0].fields.len(), 1);
        assert!(
            !calls.interactive[0].fields[0].echo,
            "password prompt must not echo"
        );
        assert!(calls.interactive[0].fields[0]
            .prompt
            .to_lowercase()
            .contains("password"));
    }
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn certificate_auth_and_expiry() {
    let env = env_or_skip!();
    let key = some_or_skip!(env.file("id_cert"));
    let cert = some_or_skip!(env.file("id_cert-cert.pub"));
    let info = auth::read_certificate_info(&cert).unwrap();
    assert!(info.is_valid_now());
    assert_eq!(info.principals, vec![env.user.clone()]);

    let dir = tempfile::tempdir().unwrap();
    let c = Connection::connect(
        env.params(AuthConfig::Key {
            key_path: key.clone(),
            cert_path: Some(cert),
            credential_id: None,
        }),
        trusted_known_hosts(&env, dir.path()),
        TestPrompter::new().arc(),
        no_creds(),
    )
    .await
    .expect("certificate auth");
    let ci = c.info().certificate.clone().expect("cert info");
    assert_eq!(ci.key_id, info.key_id);
    assert_eq!(c.info().auth_method, "certificate");
    c.disconnect().await.unwrap();

    // Expired certificate: reported as invalid, not accepted.
    let expired_key = some_or_skip!(env.file("id_cert_expired"));
    let expired = some_or_skip!(env.file("id_cert_expired-cert.pub"));
    assert!(!auth::read_certificate_info(&expired)
        .unwrap()
        .is_valid_now());
    let e = Connection::connect(
        env.params(AuthConfig::Key {
            key_path: expired_key,
            cert_path: Some(expired),
            credential_id: None,
        }),
        trusted_known_hosts(&env, dir.path()),
        TestPrompter::new().arc(),
        no_creds(),
    )
    .await
    .unwrap_err();
    // The bare key is not authorized and prompts are declined.
    assert!(
        matches!(e.code(), ErrorCode::AuthFailed | ErrorCode::Cancelled),
        "{e}"
    );
}

async fn shell_conn(env: &Env, dir: &std::path::Path) -> Option<Connection> {
    let key = env.file("id_ed25519")?;
    Some(
        Connection::connect(
            env.params(key_cfg(key)),
            trusted_known_hosts(env, dir),
            TestPrompter::new().arc(),
            no_creds(),
        )
        .await
        .expect("connect"),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_echo_round_trip_resize_and_exit() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    let (sh, mut out) = c.open_shell(80, 24).await.unwrap();
    sh.write(b"echo \"TERM=$TERM\"; echo termpeek-$((40+2))\n")
        .await
        .unwrap();
    let (text, _) = read_until(&mut out, "termpeek-42\r\n", 10).await;
    assert!(text.contains("termpeek-42"), "{text}");
    assert!(text.contains("TERM=xterm-256color"), "{text}");

    sh.resize(100, 40).await.unwrap();
    sh.write(b"stty size\n").await.unwrap();
    let (text, _) = read_until(&mut out, "40 100", 10).await;
    assert!(text.contains("40 100"), "{text}");

    sh.write(b"exit 7\n").await.unwrap();
    let mut status = None;
    while let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(10), out.recv()).await {
        if let ShellEvent::Exit(s) = ev {
            status = Some(s);
        }
    }
    assert_eq!(status, Some(ExitStatus::Code(7)));
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn multiple_shells_share_one_connection() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    let (a, mut ao) = c.open_shell(80, 24).await.unwrap();
    let (b, mut bo) = c.open_shell(80, 24).await.unwrap();
    a.write(b"echo pane-$((1+1))\n").await.unwrap();
    b.write(b"echo pane-$((2+1))\n").await.unwrap();
    let (ta, _) = read_until(&mut ao, "pane-2\r\n", 10).await;
    let (tb, _) = read_until(&mut bo, "pane-3\r\n", 10).await;
    assert!(ta.contains("pane-2") && !ta.contains("pane-3"));
    assert!(tb.contains("pane-3") && !tb.contains("pane-2"));
    a.close().await.unwrap();
    b.close().await.unwrap();
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn osc7_cwd_events_bash() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    assert_eq!(c.detect_login_shell().await.unwrap(), Some(ShellKind::Bash));
    let (sh, mut out) = c.open_shell(80, 24).await.unwrap();
    sh.enable_folder_tracking(ShellKind::Bash).await.unwrap();
    sh.write(b"cd /tmp\n").await.unwrap();
    sh.write(b"mkdir -p '/tmp/sp ace/%x' && cd '/tmp/sp ace/%x'\n")
        .await
        .unwrap();
    sh.write(b"echo done-$((5*5))\n").await.unwrap();
    let (text, cwds) = read_until(&mut out, "done-25\r\n", 10).await;
    let (_, more) = read_until(&mut out, "\u{7}", 2).await;
    let all: Vec<String> = cwds.into_iter().chain(more).map(|c| c.path).collect();
    assert!(all.contains(&"/tmp".to_string()), "{all:?} / {text:?}");
    assert!(all.contains(&"/tmp/sp ace/%x".to_string()), "{all:?}");
    assert!(
        !text.contains("__termpeek"),
        "setup line is hidden: {text:?}"
    );
    // The OSC 7 sequence is still in the data.
    assert!(text.contains("\u{1b}]7;file://"), "{text:?}");
    c.disconnect().await.unwrap();
}

/// The setup line must not show or reach the history, whatever the width and prompt.
#[tokio::test(flavor = "multi_thread")]
async fn folder_tracking_setup_leaves_no_trace_bash() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    for cols in [20, 57, 80, 98, 200] {
        let (sh, mut out) = c.open_shell(cols, 24).await.unwrap();
        // A shell that records everything, with a long prompt.
        sh.write(
            b"unset HISTCONTROL; PS1='someone@a-long-host-name:~/dir$ '; echo before-$((1+1))\n",
        )
        .await
        .unwrap();
        read_until(&mut out, "before-2\r\n", 10).await;
        sh.enable_folder_tracking(ShellKind::Bash).await.unwrap();
        sh.write(b"history | tail -n 5; echo after-$((1+1))\n")
            .await
            .unwrap();
        let (text, cwds) = read_until(&mut out, "after-2\r\n", 10).await;
        // Not just "termpeek": other tests leave that in the shared history file.
        assert!(!text.contains("__termpeek"), "{cols}: {text:?}");
        assert!(text.contains("echo before-"), "history kept: {text:?}");
        // A folder event follows the output it arrived with, so it may still be queued.
        let (_, more) = read_until(&mut out, "\u{7}", 2).await;
        assert!(
            !cwds.is_empty() || !more.is_empty(),
            "{cols}: tracking works"
        );
        sh.close().await.unwrap();
    }
    c.disconnect().await.unwrap();
}

/// Same for zsh and fish, which redraw and colour the line while it is typed.
#[tokio::test(flavor = "multi_thread")]
async fn folder_tracking_setup_is_hidden_zsh_and_fish() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    for (name, start, kind) in [
        ("zsh", "exec zsh -f\n", ShellKind::Zsh),
        ("fish", "exec fish\n", ShellKind::Fish),
    ] {
        let (path, _) = c
            .exec_capture(&format!("command -v {name}"), 256)
            .await
            .unwrap();
        if path.is_empty() {
            eprintln!("skipping: {name} not installed on the test host");
            continue;
        }
        for cols in [57, 80, 200] {
            let (sh, mut out) = c.open_shell(cols, 24).await.unwrap();
            sh.write(start.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            sh.enable_folder_tracking(kind).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            sh.write(b"cd /usr/share\n").await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            let (text, cwds) = read_until(&mut out, "never printed", 3).await;
            assert!(!text.contains("__termpeek"), "{name} {cols}: {text:?}");
            assert!(
                cwds.iter().any(|c| c.path == "/usr/share"),
                "{name} {cols}: {cwds:?} {text:?}"
            );
            sh.close().await.unwrap();
        }
    }
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn osc7_cwd_events_zsh() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    let (zsh, _) = c.exec_capture("command -v zsh", 256).await.unwrap();
    if zsh.is_empty() {
        eprintln!("skipping: zsh not installed on the test host");
        return;
    }
    let (sh, mut out) = c.open_shell(80, 24).await.unwrap();
    sh.write(b"exec zsh -f\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    sh.enable_folder_tracking(ShellKind::Zsh).await.unwrap();
    sh.write(b"cd /usr/share\n").await.unwrap();
    sh.write(b"echo zdone-$((6*7))\n").await.unwrap();
    let (text, cwds) = read_until(&mut out, "zdone-42", 10).await;
    let (_, more) = read_until(&mut out, "\u{7}", 2).await;
    let all: Vec<String> = cwds.into_iter().chain(more).map(|c| c.path).collect();
    assert!(
        all.contains(&"/usr/share".to_string()),
        "{all:?} / {text:?}"
    );
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn drop_detection_when_server_kills_session() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let c = some_or_skip!(shell_conn(&env, dir.path()).await);
    let (sh, _out) = c.open_shell(80, 24).await.unwrap();
    // Kill this session's sshd process from inside (simulates a drop).
    sh.write(b"kill -9 $PPID\n").await.unwrap();
    let r = tokio::time::timeout(Duration::from_secs(10), c.closed())
        .await
        .expect("drop not detected");
    assert_ne!(r, DisconnectReason::Local);
    assert!(c.is_closed());
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_host_refused_by_default_accepted_with_flag() {
    let env = env_or_skip!();
    let Some(port) = env.legacy_port else {
        eprintln!("skipping: TERMPEEK_TEST_LEGACY_PORT not set");
        return;
    };
    let pw = some_or_skip!(env.read("password"));
    let dir = tempfile::tempdir().unwrap();
    let mut params = env.params(AuthConfig::Password {
        credential_id: None,
    });
    params.port = port;

    let p = TestPrompter::new().password(&pw).arc();
    let e = Connection::connect(
        params.clone(),
        known_hosts(dir.path()),
        p.clone(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Unsupported, "{e}");
    assert!(e.to_string().contains("legacy"), "{e}");
    assert!(p.calls.lock().unwrap().unknown.is_empty());

    params.legacy_algos = true;
    let p = TestPrompter::new().password(&pw).arc();
    let c = Connection::connect(params, known_hosts(dir.path()), p.clone(), no_creds())
        .await
        .expect("legacy connect with flag");
    assert_eq!(c.info().host_key_type, "ssh-rsa");
    assert!(c.info().legacy_algos);
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn connect_timeout_and_refused() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    // Closed port on loopback: refused quickly.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut params = env.params(AuthConfig::Interactive);
    params.port = port;
    let e = Connection::connect(
        params,
        known_hosts(dir.path()),
        TestPrompter::new().arc(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Network, "{e}");

    // A listener that never speaks SSH: handshake times out.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let hold = tokio::spawn(async move {
        let _s = silent.accept().await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let mut params = env.params(AuthConfig::Interactive);
    params.port = port;
    params.connect_timeout = Duration::from_secs(1);
    let e = Connection::connect(
        params,
        known_hosts(dir.path()),
        TestPrompter::new().arc(),
        no_creds(),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Timeout, "{e}");
    hold.abort();
}
