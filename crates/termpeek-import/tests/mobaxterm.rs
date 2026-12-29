//! MobaXterm parser tests, driven by the fixtures in `tests/fixtures/`.

use termpeek_import::{mobaxterm, Gateway, ImportError, Limits, PlaceholderResolver, SessionKind};

const BASIC: &[u8] = include_bytes!("fixtures/mobaxterm_basic.ini");
const BOM: &[u8] = include_bytes!("fixtures/mobaxterm_bom_utf8.ini");
const HUGE: &[u8] = include_bytes!("fixtures/mobaxterm_huge_line.ini");

fn resolver() -> impl Fn(&str) -> Option<String> {
    |name: &str| match name {
        "ProfileDir" => Some("/home/user".to_string()),
        "CurrentDrive" => Some("C".to_string()),
        _ => None,
    }
}

fn parse(bytes: &[u8]) -> termpeek_import::ImportPreview {
    let r = resolver();
    let res: PlaceholderResolver = &r;
    mobaxterm::parse_bytes(bytes, &Limits::default(), Some(res)).expect("parse")
}

#[test]
fn parses_basic_ssh_fields() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "Prod web (app-prod-01)")
        .unwrap();
    assert_eq!(s.host, "app-prod-01");
    assert_eq!(s.port, 22);
    assert_eq!(s.user, "deploy");
    assert_eq!(s.kind, SessionKind::Ssh);
    assert!(s.warnings.is_empty(), "warnings: {:?}", s.warnings);
}

#[test]
fn decodes_windows_1252_accents() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name.starts_with("Café"))
        .unwrap();
    assert_eq!(s.name, "Café-Prod éàü");
    assert_eq!(s.user, "déploy");
    assert_eq!(s.port, 2222);
}

#[test]
fn decodes_command_escapes() {
    let p = parse(BASIC);
    let s = p.sessions.iter().find(|s| s.name == "Run script").unwrap();
    assert_eq!(
        s.startup_command.as_deref(),
        Some(r#"cd /srv ; ./run.sh | tee log "out""#)
    );
}

#[test]
fn expands_key_placeholders_and_gateway() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "DB via bastion")
        .unwrap();
    assert_eq!(
        s.private_key_path.as_deref(),
        Some(r"/home/user\keys\id_ed25519")
    );
    assert!(s.x11);
    assert!(s.agent_forward);
    assert_eq!(
        s.gateway,
        Some(Gateway {
            host: "bastion-01".into(),
            port: 22,
            user: "jump".into(),
            private_key_path: Some(r"C:\keys\bastion.pem".into()),
        })
    );
}

#[test]
fn multiple_gateways_are_all_imported() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "Multi gateway")
        .unwrap();
    let hosts: Vec<&str> = s.gateway_chain.iter().map(|g| g.host.as_str()).collect();
    assert_eq!(hosts, ["gw1", "gw2"]);
    let users: Vec<&str> = s.gateway_chain.iter().map(|g| g.user.as_str()).collect();
    assert_eq!(users, ["a", "b"]);
    assert_eq!(s.gateway.as_ref(), s.gateway_chain.first());
    assert!(!s.warnings.iter().any(|w| w.contains("gateway")));
}

#[test]
fn too_many_gateways_are_not_imported() {
    let line = |n: usize| {
        let hosts = vec!["gw"; n].join("__PIPE__");
        let ports = vec!["22"; n].join("__PIPE__");
        let users = vec!["u"; n].join("__PIPE__");
        format!(
            "[Bookmarks]\nSubRep=\nImgNum=42\nm= #109#0%h%22%u%%0%0%%{hosts}%{ports}%{users}%0%0%0%%%-1%0%0%0%%1080%%0%0%1%%0%%%%0%-1%-1%0%%%0%#MobaFont%10%0%0%-1%15%236,236,236%30,30,30%180,180,192%0%-1%0%%xterm%-1%0%_Std_Colors_0_%80%24%0%0%-1%<none>%%0%1%-1%-1#0# #-1\n"
        )
    };
    let ok = parse(line(8).as_bytes());
    assert_eq!(ok.sessions[0].gateway_chain.len(), 8);
    let p = parse(line(9).as_bytes());
    let s = &p.sessions[0];
    assert!(s.gateway.is_none() && s.gateway_chain.is_empty());
    assert!(s
        .warnings
        .iter()
        .any(|w| w.contains("more than 8 gateways")));
}

#[test]
fn unsupported_types_kept_with_warning() {
    let p = parse(BASIC);
    for (name, label) in [
        ("RDP server", "RDP"),
        ("VNC box", "VNC"),
        ("Telnet thing", "type 1"),
    ] {
        let s = p.sessions.iter().find(|s| s.name == name).unwrap();
        assert!(matches!(s.kind, SessionKind::Unsupported(_)));
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains(&format!("not imported: {label}"))),
            "{name} warnings: {:?}",
            s.warnings
        );
    }
}

#[test]
fn sftp_supported() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "Files (sftp)")
        .unwrap();
    assert_eq!(s.kind, SessionKind::Sftp);
    assert_eq!(s.host, "app-files-01");
    assert_eq!(s.user, "ftpuser");
    assert_eq!(
        s.private_key_path.as_deref(),
        Some(r"/home/user\keys\sftp.key")
    );
}

#[test]
fn truncated_line_does_not_panic_and_warns() {
    let p = parse(BASIC);
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "Truncated line")
        .unwrap();
    assert!(matches!(s.kind, SessionKind::Unsupported(_)));
    assert!(!s.warnings.is_empty());
}

#[test]
fn folder_tree_nested() {
    let p = parse(BASIC);
    // Production/Databases should exist as a nested path.
    let prod = p
        .tree
        .folders
        .iter()
        .find(|f| f.name == "Production")
        .unwrap();
    let db = prod.folders.iter().find(|f| f.name == "Databases").unwrap();
    assert_eq!(db.path, "Production/Databases");
    assert!(!db.session_ids.is_empty());
    // Root sessions live directly on the root node.
    assert!(!p.tree.session_ids.is_empty());
}

#[test]
fn source_ids_are_stable_and_unique() {
    let p1 = parse(BASIC);
    let p2 = parse(BASIC);
    let ids1: Vec<_> = p1.sessions.iter().map(|s| &s.source_id).collect();
    let ids2: Vec<_> = p2.sessions.iter().map(|s| &s.source_id).collect();
    assert_eq!(ids1, ids2, "ids must be stable across runs");
    let mut uniq = ids1.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), ids1.len(), "ids must be unique");
}

#[test]
fn utf8_bom_decoded() {
    let p = parse(BOM);
    let s = &p.sessions[0];
    assert_eq!(s.name, "Unicode ✓ Tōkyō");
    assert_eq!(s.host, "app-tokyo-01");
}

#[test]
fn huge_line_rejected_by_default_limits() {
    // The whole line exceeds max_line_len, which is checked before per-field limits.
    let err = mobaxterm::parse_bytes(HUGE, &Limits::default(), None).unwrap_err();
    assert!(matches!(err, ImportError::LineTooLong));
}

#[test]
fn huge_line_accepted_with_raised_limits() {
    let limits = Limits {
        max_line_len: 1024 * 1024,
        max_field_len: 1024 * 1024,
        ..Limits::default()
    };
    let p = mobaxterm::parse_bytes(HUGE, &limits, None).expect("parse huge");
    assert_eq!(p.sessions.len(), 1);
    assert!(p.sessions[0].startup_command.as_deref().unwrap().len() > 100_000);
}

#[test]
fn oversized_field_within_line_limit_rejected() {
    // A line under max_line_len (64 KiB) but with one field over max_field_len (8 KiB).
    let big = "A".repeat(20_000);
    let file = format!(
        "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\nS= #109#0%host%22%u%%%0%0%{big}#T#0# #-1\r\n"
    );
    let err = mobaxterm::parse_bytes(file.as_bytes(), &Limits::default(), None).unwrap_err();
    assert!(matches!(err, ImportError::FieldTooLong));
}

#[test]
fn non_bookmark_file_rejected() {
    let err =
        mobaxterm::parse_bytes(b"[General]\nFoo=bar\n", &Limits::default(), None).unwrap_err();
    assert!(matches!(err, ImportError::NotRecognized("MobaXterm")));
}

#[test]
fn oversized_file_rejected() {
    let limits = Limits {
        max_file_size: 10,
        ..Limits::default()
    };
    let err = mobaxterm::parse_bytes(BASIC, &limits, None).unwrap_err();
    assert!(matches!(err, ImportError::FileTooLarge));
}

#[test]
fn session_count_limit() {
    let limits = Limits {
        max_sessions: 1,
        ..Limits::default()
    };
    let err = mobaxterm::parse_bytes(BASIC, &limits, None).unwrap_err();
    assert!(matches!(err, ImportError::TooManySessions));
}

#[test]
fn unresolved_placeholder_left_intact_with_warning() {
    // No resolver supplied: placeholders stay, a warning is emitted, nothing expands.
    let p = mobaxterm::parse_bytes(BASIC, &Limits::default(), None).unwrap();
    let s = p
        .sessions
        .iter()
        .find(|s| s.name == "DB via bastion")
        .unwrap();
    assert_eq!(
        s.private_key_path.as_deref(),
        Some(r"_ProfileDir_\keys\id_ed25519")
    );
    assert!(s.warnings.iter().any(|w| w.contains("placeholder")));
}

#[test]
fn credential_references_resolve_to_their_user_name() {
    let line = |name: &str, user: &str| {
        format!("{name}= #109#0%h-{name}%22%{user}%%0%0%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1%%0%%%%0%-1%-1%0%%%0%#MobaFont%10#0# #-1\r\n")
    };
    let ini = format!(
        "[Bookmarks]\r\nSubRep=\r\n{}{}{}\r\n[Credentials]\r\nWork prod=deploy:_@AAAAAAAAAAAAAAAAxxQUJD\r\nNo pw=admin:\r\n\r\n[Passwords]\r\nroot@h=QUJD\r\n",
        line("a", "[Work prod]"),
        line("b", "[Missing]"),
        line("c", "plain"),
    );
    let p = parse(ini.as_bytes());
    let by = |n: &str| p.sessions.iter().find(|s| s.name == n).unwrap();
    assert_eq!(by("a").user, "deploy");
    assert_eq!(by("a").credential.as_deref(), Some("Work prod"));
    assert_eq!(by("b").user, "");
    assert_eq!(by("b").credential.as_deref(), Some("Missing"));
    assert!(by("b").warnings.iter().any(|w| w.contains("Missing")));
    assert_eq!(by("c").user, "plain");
    assert_eq!(by("c").credential, None);
    // One encrypted credential plus one [Passwords] entry; the empty one does not count.
    assert_eq!(p.saved_passwords, 2);
}
