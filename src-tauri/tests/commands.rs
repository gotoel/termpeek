//! Command-level tests that need no SSH server: sessions, credentials,
//! settings, import, pick tokens, local shells and input validation. They
//! call the same functions the `#[tauri::command]` wrappers call.

mod common;

use std::time::Duration;

use common::*;
use secrecy::SecretString;
use termpeek_app_lib::ipc::connections::*;
use termpeek_app_lib::ipc::files::*;
use termpeek_app_lib::ipc::import::*;
use termpeek_app_lib::ipc::panes::*;
use termpeek_app_lib::ipc::sessions::*;
use termpeek_app_lib::ipc::settings::*;
use termpeek_app_lib::ipc::types::*;
use termpeek_app_lib::ipc::ErrorCode;

const U1: &str = "6f1c2a8e-0d3b-4b8e-9a51-2f7c1d9e4a10";

fn session(name: &str, auth: AuthConfig) -> Session {
    Session {
        id: String::new(),
        name: name.into(),
        folder: "Prod/EU".into(),
        host: "app-01.example.com".into(),
        port: 22,
        user: "deploy".into(),
        auth,
        jump: vec![],
        forwards: vec![],
        env: None,
        follow_cwd: true,
        x11: false,
        agent_forward: false,
        legacy_algos: false,
        startup_command: None,
        icon: None,
        color: None,
    }
}

fn code<T: std::fmt::Debug>(r: Result<T, termpeek_app_lib::ipc::AppError>) -> ErrorCode {
    r.unwrap_err().code
}

#[tokio::test]
async fn sessions_and_credentials() {
    let t = app();
    let c = &t.core;
    // A credentialId from the frontend is ignored on create.
    let s = session_save_impl(
        c,
        session(
            "web",
            AuthConfig::Password {
                credential_id: Some(U1.into()),
            },
        ),
    )
    .await
    .unwrap();
    assert!(matches!(
        s.auth,
        AuthConfig::Password {
            credential_id: None
        }
    ));
    assert_eq!(sessions_list_impl(c).await.unwrap().len(), 1);

    // credential_set is the only way to attach one.
    let cred = credential_set_impl(c, s.id.clone(), "hunter2".into())
        .await
        .unwrap();
    assert_eq!(t.backend.len(), 1);
    let listed = sessions_list_impl(c).await.unwrap();
    assert_eq!(
        listed[0].auth,
        AuthConfig::Password {
            credential_id: Some(cred.clone())
        }
    );
    // No secret anywhere in what the webview gets.
    assert!(!serde_json::to_string(&listed).unwrap().contains("hunter2"));

    // Saving again with someone else's credential id keeps the stored one.
    let mut edited = listed[0].clone();
    edited.auth = AuthConfig::Password {
        credential_id: Some(U1.into()),
    };
    edited.name = "web-renamed".into();
    let saved = session_save_impl(c, edited).await.unwrap();
    assert_eq!(
        saved.auth,
        AuthConfig::Password {
            credential_id: Some(cred)
        }
    );

    // Validation and wrong state.
    assert_eq!(
        code(credential_set_impl(c, s.id.clone(), String::new()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(credential_set_impl(c, s.id.clone(), "x".repeat(9000)).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(credential_set_impl(c, "nope".into(), "pw".into()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(credential_set_impl(c, U1.into(), "pw".into()).await),
        ErrorCode::NotFound
    );
    let agent = session_save_impl(c, session("agent", AuthConfig::Agent))
        .await
        .unwrap();
    assert_eq!(
        code(credential_set_impl(c, agent.id.clone(), "pw".into()).await),
        ErrorCode::InvalidInput
    );
    let mut bad = session("x", AuthConfig::Agent);
    bad.jump = vec![U1.into()];
    assert_eq!(
        code(session_save_impl(c, bad).await),
        ErrorCode::InvalidInput
    );
    let mut bad = session("x", AuthConfig::Agent);
    bad.id = U1.into();
    assert_eq!(code(session_save_impl(c, bad).await), ErrorCode::NotFound);
    let mut bad = session("x", AuthConfig::Agent);
    bad.host = "-oProxyCommand=x".into();
    assert_eq!(
        code(session_save_impl(c, bad).await),
        ErrorCode::InvalidInput
    );
    let mut bad = session("x", AuthConfig::Agent);
    bad.name = "n".repeat(300);
    assert_eq!(
        code(session_save_impl(c, bad).await),
        ErrorCode::InvalidInput
    );

    // No OS store: refuse, never fall back (S2).
    t.backend.set_unavailable(true);
    assert_eq!(
        code(credential_set_impl(c, s.id.clone(), "pw".into()).await),
        ErrorCode::StoreUnavailable
    );
    t.backend.set_unavailable(false);

    credential_clear_impl(c, s.id.clone()).await.unwrap();
    assert!(t.backend.is_empty());

    // Folders.
    folder_rename_impl(c, "Prod/EU".into(), "Production".into())
        .await
        .unwrap();
    assert!(sessions_list_impl(c)
        .await
        .unwrap()
        .iter()
        .all(|s| s.folder == "Production"));
    assert_eq!(
        code(folder_rename_impl(c, "".into(), "x".into()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(folder_rename_impl(c, "a/../b".into(), "x".into()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(folder_rename_impl(c, "Missing".into(), "x".into()).await),
        ErrorCode::NotFound
    );
    folder_delete_impl(c, "Production".into()).await.unwrap();
    assert!(sessions_list_impl(c)
        .await
        .unwrap()
        .iter()
        .all(|s| s.folder.is_empty()));

    session_delete_impl(c, agent.id.clone()).await.unwrap();
    assert_eq!(
        code(session_delete_impl(c, agent.id).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(session_delete_impl(c, "bad".into()).await),
        ErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn corrupt_and_newer_files_are_reported_and_left_alone() {
    let t = app();
    drop(t.core);
    let cfg_dir = t.dir.path().join("config");
    std::fs::write(cfg_dir.join("sessions.json"), b"{ not json").unwrap();
    let t2 = app_reusing(&t.dir);
    let e = sessions_list_impl(&t2).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Internal);
    assert!(e.message.contains("left unchanged"), "{}", e.message);
    assert_eq!(
        std::fs::read(cfg_dir.join("sessions.json")).unwrap(),
        b"{ not json"
    );
    // Writes fail the same way instead of overwriting the file.
    assert_eq!(
        code(session_save_impl(&t2, session("x", AuthConfig::Agent)).await),
        ErrorCode::Internal
    );
    assert_eq!(
        std::fs::read(cfg_dir.join("sessions.json")).unwrap(),
        b"{ not json"
    );
    // Settings are independent.
    assert!(settings_get_impl(&t2).await.is_ok());

    std::fs::write(
        cfg_dir.join("sessions.json"),
        br#"{"version": 999, "sessions": []}"#,
    )
    .unwrap();
    let t3 = app_reusing(&t.dir);
    assert_eq!(code(sessions_list_impl(&t3).await), ErrorCode::Unsupported);
}

fn app_reusing(dir: &tempfile::TempDir) -> std::sync::Arc<termpeek_app_lib::app::AppCore> {
    let cfg = termpeek_app_lib::app::AppConfig {
        config_dir: dir.path().join("config"),
        user_known_hosts: vec![],
        secrets: termpeek_store::Secrets::with_backend(std::sync::Arc::new(
            termpeek_store::MemoryBackend::new(),
        )),
        prompt_timeout: Duration::from_secs(5),
        token_ttl: Duration::from_secs(60),
        mobaxterm_master_check: None,
        demo: false,
    };
    std::sync::Arc::new(termpeek_app_lib::app::AppCore::open(cfg))
}

#[tokio::test]
async fn settings_round_trip_and_validation() {
    let t = app();
    let mut s = settings_get_impl(&t.core).await.unwrap();
    assert_eq!(s.layout, Layout::Classic);
    assert_eq!(s.fonts.terminal_size, 14.0);
    assert_eq!(s.cursor.style, CursorStyle::Bar);
    assert!(s.cursor.blink);
    assert!(s.keybindings.is_empty());
    s.layout = Layout::Native;
    s.fonts.terminal = Some("Cascadia Code".into());
    s.fonts.ui = Some("Atkinson Hyperlegible Mono".into());
    s.fonts.terminal_size = 15.0;
    s.fonts.terminal_line_height = 1.4;
    s.fonts.ligatures = true;
    s.cursor = CursorSettings {
        style: CursorStyle::Block,
        blink: false,
    };
    s.keybindings
        .insert("pane.splitRight".into(), Some("Ctrl+Shift+D".into()));
    s.keybindings.insert("tab.close".into(), None);
    settings_set_impl(&t.core, s.clone()).await.unwrap();
    assert_eq!(settings_get_impl(&t.core).await.unwrap(), s);
    // Survives a restart: the file round-trips.
    let again = app_reusing(&t.dir);
    assert_eq!(settings_get_impl(&again).await.unwrap(), s);

    // Out-of-range numbers are clamped, not refused.
    let mut wide = s.clone();
    wide.fonts.terminal_size = 500.0;
    wide.fonts.terminal_letter_spacing = -9.0;
    settings_set_impl(&t.core, wide).await.unwrap();
    let got = settings_get_impl(&t.core).await.unwrap();
    assert_eq!(got.fonts.terminal_size, 32.0);
    assert_eq!(got.fonts.terminal_letter_spacing, -1.0);

    type Tweak = Box<dyn Fn(&mut Settings)>;
    let bad_cases: Vec<Tweak> = vec![
        Box::new(|b| b.theme = "Upper".into()), // store allows [a-z0-9-] only
        Box::new(|b| b.auto_dark = "../x".into()),
        Box::new(|b| b.fonts.terminal = Some("Mono\"; background:url(x)".into())),
        Box::new(|b| b.fonts.ui = Some("a".repeat(100))),
        Box::new(|b| {
            b.keybindings
                .insert("x.y".into(), Some("Ctrl+Shift+".into()));
        }),
        Box::new(|b| {
            b.keybindings.insert("bad id".into(), None);
        }),
        Box::new(|b| b.fonts.terminal_line_height = f64::INFINITY),
    ];
    for f in bad_cases {
        let mut bad = s.clone();
        f(&mut bad);
        assert_eq!(
            code(settings_set_impl(&t.core, bad).await),
            ErrorCode::InvalidInput
        );
    }
}

#[test]
fn settings_file_from_v1_migrates() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("config");
    std::fs::create_dir_all(&cfg).unwrap();
    std::fs::write(
        cfg.join("settings.json"),
        r#"{"version":1,"settings":{"layout":"editor","fontSize":16,"copyOnSelect":true}}"#,
    )
    .unwrap();
    let core = app_reusing(&dir);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let s = rt.block_on(settings_get_impl(&core)).unwrap();
    assert_eq!(s.layout, Layout::Editor);
    assert_eq!(s.fonts.terminal_size, 16.0);
    assert!(s.copy_on_select);
    let v = serde_json::to_value(&s).unwrap();
    assert!(v.get("fontSize").is_none());
    assert_eq!(v["cursor"]["style"], "bar");
}

#[tokio::test]
async fn open_external_and_fonts_list() {
    use termpeek_app_lib::ipc::misc::*;
    for bad in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,<b>x</b>",
    ] {
        assert_eq!(
            open_external_target(bad).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }
    let t = app();
    let fonts = fonts_list_impl(&t.core).await.unwrap();
    assert!(fonts.len() <= MAX_FONTS);
    assert!(fonts.iter().filter(|f| f.bundled).count() == BUNDLED_FONTS.len());
    for f in &fonts {
        assert!(termpeek_store::valid_font_family(&f.family));
    }
    // Cached: the same list twice.
    assert_eq!(fonts_list_impl(&t.core).await.unwrap(), fonts);
}

#[tokio::test]
async fn connection_and_pane_commands_validate_ids_sizes_and_state() {
    let t = app();
    let c = &t.core;
    let (ev, _rx) = events();
    assert_eq!(
        code(connect_impl(c, OWNER, "x".into(), ev.clone()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(connect_impl(c, OWNER, U1.into(), ev.clone()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(quick_connect_impl(c, OWNER, "-oProxyCommand=x@h".into(), ev.clone()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(quick_connect_impl(c, OWNER, "a".repeat(2000), ev).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(disconnect_impl(c, OWNER, U1.into()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(disconnect_impl(c, OWNER, "".into()).await),
        ErrorCode::InvalidInput
    );

    // Session whose stored key path is unusable fails before any network I/O.
    let s = session_save_impl(
        c,
        session(
            "k",
            AuthConfig::Key {
                key_path: "/home/me/../../etc/shadow".into(),
                cert_path: None,
                credential_id: None,
            },
        ),
    )
    .await;
    assert_eq!(code(s), ErrorCode::InvalidInput);

    let (d, _drx) = data();
    assert_eq!(
        code(shell_open_impl(c, OWNER, U1.into(), 80, 24, d.clone()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(shell_open_impl(c, OWNER, U1.into(), 0, 24, d.clone()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(shell_open_impl(c, OWNER, U1.into(), 80, 5000, d.clone()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(local_shell_open_impl(c, OWNER, U1.into(), 80, 24, d.clone()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(local_shell_open_impl(c, OWNER, "/bin/sh".into(), 80, 24, d).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(pane_write_impl(c, OWNER, U1.into(), b"ls\n".to_vec()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(pane_write_impl(c, OWNER, U1.into(), vec![0; 2 * 1024 * 1024]).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(pane_resize_impl(c, OWNER, U1.into(), 80, 24).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(pane_resize_impl(c, OWNER, U1.into(), 1001, 24).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(pane_close_impl(c, OWNER, U1.into()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(pane_close_impl(c, OWNER, "x".into()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(shell_integration_enable_impl(c, OWNER, U1.into(), None).await),
        ErrorCode::NotFound
    );

    // prompt_reply
    assert_eq!(
        code(prompt_reply_impl(c, OWNER, "x".into(), PromptReply::Reject).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(prompt_reply_impl(c, OWNER, U1.into(), PromptReply::Reject).await),
        ErrorCode::NotFound
    );
    let big = PromptReply::Secret {
        value: SecretString::from("x".repeat(9000)),
        save: false,
    };
    assert_eq!(
        code(prompt_reply_impl(c, OWNER, U1.into(), big).await),
        ErrorCode::InvalidInput
    );
    let many = PromptReply::Answers {
        values: (0..40).map(|_| SecretString::from("a")).collect(),
    };
    assert_eq!(
        code(prompt_reply_impl(c, OWNER, U1.into(), many).await),
        ErrorCode::InvalidInput
    );

    // Files: pick tokens.
    assert_eq!(
        code(sftp_upload_impl(c, OWNER, U1.into(), U1.into(), "/tmp".into()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(sftp_download_impl(c, OWNER, U1.into(), vec![], U1.into()).await),
        ErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn pick_tokens_are_single_use_and_keep_paths_in_rust() {
    let t = app();
    let f = t.dir.path().join("a.txt");
    std::fs::write(&f, b"x").unwrap();
    let picked = register_upload(
        &t.core,
        OWNER,
        vec![f.clone(), "relative".into(), t.dir.path().to_path_buf()],
    )
    .unwrap()
    .unwrap();
    assert_eq!(picked.names, vec!["a.txt"]);
    let json = serde_json::to_string(&picked).unwrap();
    assert!(
        !json.contains(t.dir.path().to_str().unwrap()),
        "no local path crosses IPC"
    );
    let id = uuid::Uuid::parse_str(&picked.token).unwrap();
    assert!(t.core.picks.take("other", &id).is_err());
    assert!(
        matches!(t.core.picks.take(OWNER, &id).unwrap(), termpeek_app_lib::app::Pick::Upload(p) if p == vec![f.clone()])
    );
    assert!(t.core.picks.take(OWNER, &id).is_err());
    assert!(register_upload(&t.core, OWNER, vec!["relative".into()])
        .unwrap()
        .is_none());
    assert!(register_download_dir(&t.core, OWNER, f).unwrap().is_none());
    let d = register_download_dir(&t.core, OWNER, t.dir.path().to_path_buf())
        .unwrap()
        .unwrap();
    assert!(!d.label.contains('/'));
}

#[tokio::test]
async fn import_mobaxterm_fixture() {
    let t = app();
    let c = &t.core;
    let tok = register_file(c, OWNER, fixture("mobaxterm_basic.ini"))
        .unwrap()
        .token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    assert!(p
        .candidates
        .iter()
        .any(|x| x.name.contains("RDP") && !x.supported));
    let all: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    for id in &all {
        assert!(id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
    }
    let n_supported = p.candidates.iter().filter(|x| x.supported).count() as u32;

    // Decrypt is not in the default build; the token survives that refusal.
    #[cfg(not(feature = "mobaxterm_pw"))]
    {
        let e = import_commit_impl(
            c,
            OWNER,
            tok.clone(),
            all.clone(),
            PasswordMode::Decrypt {
                master_password: SecretString::from("m"),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Unsupported);
    }

    let r = import_commit_impl(c, OWNER, tok.clone(), all.clone(), PasswordMode::Skip)
        .await
        .unwrap();
    assert!(r.imported >= 4, "{r:?}");
    assert!(r.imported <= n_supported);
    assert!(
        r.skipped >= 3,
        "unsupported RDP/VNC/telnet are skipped: {r:?}"
    );
    assert!(r.warnings.iter().any(|w| w.contains("jump host")), "{r:?}");
    assert!(t.backend.is_empty(), "no secrets in skip mode");

    let list = sessions_list_impl(c).await.unwrap();
    let db = list.iter().find(|s| s.name == "DB via bastion").unwrap();
    assert_eq!(db.folder, "Production/Databases");
    assert_eq!(db.jump.len(), 1);
    let bastion = list.iter().find(|s| s.id == db.jump[0]).unwrap();
    assert_eq!(
        (bastion.host.as_str(), bastion.user.as_str()),
        ("bastion-01", "jump")
    );
    assert!(list.iter().all(|s| s.host != "win-01"), "RDP not imported");

    // Single use.
    assert_eq!(
        code(import_commit_impl(c, OWNER, tok, all, PasswordMode::Skip).await),
        ErrorCode::NotFound
    );

    // Second import: names de-duplicated, bastion reused.
    let tok = register_file(c, OWNER, fixture("mobaxterm_basic.ini"))
        .unwrap()
        .token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    let all: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    let before = sessions_list_impl(c).await.unwrap().len();
    let r = import_commit_impl(c, OWNER, tok, all, PasswordMode::Skip)
        .await
        .unwrap();
    let list = sessions_list_impl(c).await.unwrap();
    assert_eq!(
        list.len(),
        before + r.imported as usize,
        "no new jump sessions"
    );
    assert!(list.iter().any(|s| s.name == "DB via bastion (2)"));
}

#[tokio::test]
async fn import_ssh_config_multi_hop_chain_and_selection() {
    let t = app();
    let c = &t.core;
    let f = t.dir.path().join("ssh_config");
    std::fs::write(
        &f,
        "Host target\n  HostName 10.0.0.9\n  User app\n  ProxyJump a@hop1:2201,hop2\nHost other\n  HostName o\n",
    )
    .unwrap();
    let tok = register_file(c, OWNER, f).unwrap().token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    let target = p
        .candidates
        .iter()
        .find(|x| x.name == "target")
        .unwrap()
        .id
        .clone();
    let r = import_commit_impl(
        c,
        OWNER,
        tok,
        vec![target, "unknown-id".into()],
        PasswordMode::Skip,
    )
    .await
    .unwrap();
    assert_eq!(r.imported, 1);
    assert_eq!(r.skipped, 1);
    let list = sessions_list_impl(c).await.unwrap();
    assert_eq!(
        list.len(),
        3,
        "target plus two jump sessions; `other` not selected"
    );
    let s = list.iter().find(|s| s.name == "target").unwrap();
    let hops: Vec<(String, u16)> = s
        .jump
        .iter()
        .map(|j| {
            let h = list.iter().find(|x| &x.id == j).unwrap();
            (h.host.clone(), h.port)
        })
        .collect();
    assert_eq!(
        hops,
        vec![("hop1".to_string(), 2201), ("hop2".to_string(), 22)]
    );
    assert_eq!(s.auth, AuthConfig::Agent);
}

#[tokio::test]
async fn import_tokens_validate_and_expire() {
    let t = app_with(vec![], Duration::from_millis(50));
    let c = &t.core;
    assert_eq!(
        code(import_preview_impl(c, OWNER, "nope".into()).await),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(import_preview_impl(c, OWNER, U1.into()).await),
        ErrorCode::NotFound
    );
    assert!(register_file(c, OWNER, "relative/file.ini".into()).is_err());
    let tok = register_file(c, OWNER, fixture("mobaxterm_basic.ini"))
        .unwrap()
        .token;
    assert_eq!(
        code(
            import_commit_impl(
                c,
                OWNER,
                tok.clone(),
                vec!["../x".into()],
                PasswordMode::Skip
            )
            .await
        ),
        ErrorCode::InvalidInput
    );
    assert_eq!(
        code(import_preview_impl(c, "other-window", tok.clone()).await),
        ErrorCode::NotFound
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        code(import_preview_impl(c, OWNER, tok).await),
        ErrorCode::NotFound
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn local_shell_echo_resize_exit() {
    let t = app();
    let c = &t.core;
    let shells = local_shell_list_impl(c).await.unwrap();
    let Some(sh) = shells
        .iter()
        .find(|s| s.path.ends_with("/sh") || s.path.ends_with("/bash"))
        .or(shells.first())
    else {
        eprintln!("skipping: no local shell found");
        return;
    };
    let (d, mut rx) = data();
    let pane = local_shell_open_impl(c, OWNER, sh.id.clone(), 80, 24, d)
        .await
        .unwrap()
        .pane_id;
    pane_write_impl(
        c,
        OWNER,
        pane.clone(),
        b"echo termpeek-$((40+2))\n".to_vec(),
    )
    .await
    .unwrap();
    let (out, ended) = read_until(&mut rx, "termpeek-42", 10).await;
    assert!(out.contains("termpeek-42") && !ended, "{out}");
    pane_resize_impl(c, OWNER, pane.clone(), 120, 40)
        .await
        .unwrap();
    assert_eq!(
        code(shell_integration_enable_impl(c, OWNER, pane.clone(), None).await),
        ErrorCode::Unsupported
    );
    // Another window cannot touch it.
    assert_eq!(
        code(pane_write_impl(c, "other", pane.clone(), b"x".to_vec()).await),
        ErrorCode::NotFound
    );
    pane_write_impl(c, OWNER, pane.clone(), b"exit\n".to_vec())
        .await
        .unwrap();
    let (_, ended) = read_until(&mut rx, "", 10).await;
    assert!(ended, "zero-length message marks pane exit");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        code(pane_write_impl(c, OWNER, pane, b"x".to_vec()).await),
        ErrorCode::NotFound
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn window_close_tears_down_panes() {
    let t = app();
    let c = &t.core;
    let shells = local_shell_list_impl(c).await.unwrap();
    let Some(sh) = shells.first() else { return };
    let (d, mut rx) = data();
    let pane = local_shell_open_impl(c, OWNER, sh.id.clone(), 80, 24, d)
        .await
        .unwrap()
        .pane_id;
    assert_eq!(c.registry.counts().1, 1);
    c.close_owner(OWNER).await;
    assert_eq!(c.registry.counts().1, 0);
    let (_, ended) = read_until(&mut rx, "", 10).await;
    assert!(ended);
    assert_eq!(
        code(pane_close_impl(c, OWNER, pane).await),
        ErrorCode::NotFound
    );
}

/// Option (b) of docs/design.md, "MobaXterm import", only in builds with `--features mobaxterm_pw`.
/// The decrypted password goes straight to the credential store and is linked
/// to the session; nothing in the result or the session list carries it.
#[cfg(feature = "mobaxterm_pw")]
fn pw_ini(t: &TestApp) -> std::path::PathBuf {
    let basic = String::from_utf8_lossy(&std::fs::read(fixture("mobaxterm_basic.ini")).unwrap())
        .into_owned();
    let first = basic.lines().nth(3).unwrap(); // "Prod web (app-prod-01)= #109#0%app-prod-01%22%deploy..."
    let ini = format!(
        "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n{first}\r\n\r\n[Passwords]\r\nssh22:deploy@app-prod-01=1du11XKQBOxud/FWh4ouWA==\r\n"
    );
    let f = t.dir.path().join("pw.ini");
    std::fs::write(&f, ini).unwrap();
    f
}

/// MobaXterm's check value for master password "12345678" (SHA-512).
#[cfg(feature = "mobaxterm_pw")]
fn check_value() -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha512::digest(b"12345678").to_vec()
}

/// Option (b) of docs/design.md, "MobaXterm import", only in builds with `--features mobaxterm_pw`.
/// The decrypted password goes straight to the credential store and is linked
/// to the session; nothing in the result or the session list carries it.
#[cfg(feature = "mobaxterm_pw")]
#[tokio::test]
async fn import_decrypts_passwords_into_the_store_only() {
    use secrecy::ExposeSecret;
    let t = app_cfg(vec![], Duration::from_secs(600), |c| {
        c.mobaxterm_master_check = Some(check_value())
    });
    let c = &t.core;
    let tok = register_file(c, OWNER, pw_ini(&t)).unwrap().token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    let ids: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    let r = import_commit_impl(
        c,
        OWNER,
        tok,
        ids,
        PasswordMode::Decrypt {
            master_password: SecretString::from("12345678"),
        },
    )
    .await
    .unwrap();
    assert_eq!(r.imported, 1, "{r:?}");
    assert_eq!(t.backend.len(), 1);
    let list = sessions_list_impl(c).await.unwrap();
    let AuthConfig::Password {
        credential_id: Some(cred),
    } = &list[0].auth
    else {
        panic!("no credential linked: {:?}", list[0].auth);
    };
    assert_eq!(
        c.cfg.secrets.get(cred).unwrap().expose_secret(),
        "Lw3+cZ2s.w@U@f]U"
    );
    let shown = format!("{r:?} {}", serde_json::to_string(&list).unwrap());
    assert!(!shown.contains("Lw3+cZ2s"));
}

/// A wrong master password never stores garbage: with the check value it is
/// refused outright (token kept for a retry); without a check value decrypt
/// mode is refused because nothing could be verified.
#[cfg(feature = "mobaxterm_pw")]
#[tokio::test]
async fn import_wrong_master_password_saves_nothing() {
    let t = app_cfg(vec![], Duration::from_secs(600), |c| {
        c.mobaxterm_master_check = Some(check_value())
    });
    let c = &t.core;
    let tok = register_file(c, OWNER, pw_ini(&t)).unwrap().token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    let ids: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    for wrong in ["1234567", "123456789", "wrong"] {
        let e = import_commit_impl(
            c,
            OWNER,
            tok.clone(),
            ids.clone(),
            PasswordMode::Decrypt {
                master_password: SecretString::from(wrong),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::AuthFailed);
        assert!(!e.message.contains(wrong));
    }
    assert!(t.backend.is_empty());
    assert!(sessions_list_impl(c).await.unwrap().is_empty());
    // The token survived the refusals: import without passwords still works.
    let r = import_commit_impl(c, OWNER, tok, ids, PasswordMode::Skip)
        .await
        .unwrap();
    assert_eq!(r.imported, 1);
    assert!(t.backend.is_empty());

    // No check value (Linux, macOS, a copied file) and one saved password: too
    // little to confirm the master password, so decrypt is refused.
    let t = app();
    let c = &t.core;
    let tok = register_file(c, OWNER, pw_ini(&t)).unwrap().token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    let ids: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    let e = import_commit_impl(
        c,
        OWNER,
        tok,
        ids,
        PasswordMode::Decrypt {
            master_password: SecretString::from("12345678"),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::Unsupported);
    assert!(t.backend.is_empty());
}

/// Without a check value, enough saved passwords verify the master password
/// together (termpeek_import::mobaxterm_pw::unlock); a wrong one saves nothing.
#[cfg(feature = "mobaxterm_pw")]
#[tokio::test]
async fn import_verifies_master_password_from_all_saved_passwords() {
    use secrecy::ExposeSecret;
    let t = app();
    let c = &t.core;
    let f = pw_ini(&t);
    let mut ini = std::fs::read_to_string(&f).unwrap();
    ini.push_str(
        "ssh22:ops@db-01=1du11XKQBOxud/FWh4ouWA==\r\nroot@10.0.0.9=1du11XKQBOxud/FWh4ouWA==\r\n",
    );
    std::fs::write(&f, ini).unwrap();
    let tok = register_file(c, OWNER, f).unwrap().token;
    let p = import_preview_impl(c, OWNER, tok.clone()).await.unwrap();
    assert_eq!(p.saved_passwords, 3);
    assert!(p.can_decrypt);
    let ids: Vec<String> = p.candidates.iter().map(|x| x.id.clone()).collect();
    let e = import_commit_impl(
        c,
        OWNER,
        tok.clone(),
        ids.clone(),
        PasswordMode::Decrypt {
            master_password: SecretString::from("wrong"),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, ErrorCode::AuthFailed);
    assert!(t.backend.is_empty());
    let r = import_commit_impl(
        c,
        OWNER,
        tok,
        ids,
        PasswordMode::Decrypt {
            master_password: SecretString::from("12345678"),
        },
    )
    .await
    .unwrap();
    assert_eq!(r.imported, 1, "{r:?}");
    let list = sessions_list_impl(c).await.unwrap();
    let AuthConfig::Password {
        credential_id: Some(cred),
    } = &list[0].auth
    else {
        panic!("no credential linked: {:?}", list[0].auth);
    };
    assert_eq!(
        c.cfg.secrets.get(cred).unwrap().expose_secret(),
        "Lw3+cZ2s.w@U@f]U"
    );
}
