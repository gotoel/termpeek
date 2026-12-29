//! Property-based robustness tests for the untrusted-input parsers.
//!
//! Invariants: no panic, bounded time, output within [`Limits`], every session has a
//! non-empty `source_id`, and the folder tree references exactly the sessions returned.
//! Raise the case count with `PROPTEST_CASES=100000 cargo test -p termpeek-import ...`.

use std::time::{Duration, Instant};

use proptest::collection::vec;
use proptest::prelude::*;
use termpeek_import::{mobaxterm, ssh_config, ImportPreview, Limits};

/// Generous wall-clock ceiling per call, to catch hangs / quadratic blowups in debug builds.
const MAX_CALL: Duration = Duration::from_secs(10);

fn tight_limits() -> Limits {
    Limits {
        max_file_size: 256 * 1024,
        max_line_len: 4 * 1024,
        max_sessions: 50,
        max_field_len: 512,
    }
}

fn tree_ids(node: &termpeek_import::FolderNode, out: &mut Vec<String>) {
    out.extend(node.session_ids.iter().cloned());
    for f in &node.folders {
        tree_ids(f, out);
    }
}

fn check_preview(p: &ImportPreview, limits: &Limits) {
    assert!(
        p.sessions.len() <= limits.max_sessions,
        "{} sessions exceeds limit {}",
        p.sessions.len(),
        limits.max_sessions
    );
    for s in &p.sessions {
        assert!(!s.source_id.is_empty(), "empty source_id: {s:?}");
        assert!(s.gateway_chain.len() <= ssh_config::MAX_PROXY_JUMP_HOPS.max(64));
        assert_eq!(s.gateway.as_ref(), s.gateway_chain.first());
    }
    let mut ids = Vec::new();
    tree_ids(&p.tree, &mut ids);
    assert_eq!(ids.len(), p.sessions.len(), "tree/session count mismatch");
}

fn run_moba(bytes: &[u8], limits: &Limits) {
    let t = Instant::now();
    if let Ok(p) = mobaxterm::parse_bytes(bytes, limits, None) {
        check_preview(&p, limits);
    }
    let resolver = |n: &str| Some(format!("/r/{n}"));
    let _ = mobaxterm::parse_bytes(bytes, limits, Some(&resolver));
    assert!(
        t.elapsed() < MAX_CALL,
        "mobaxterm parse took {:?}",
        t.elapsed()
    );
}

fn run_ssh(bytes: &[u8], limits: &Limits) {
    let t = Instant::now();
    if let Ok(p) = ssh_config::parse_bytes(bytes, limits) {
        check_preview(&p, limits);
    }
    assert!(
        t.elapsed() < MAX_CALL,
        "ssh_config parse took {:?}",
        t.elapsed()
    );
}

// ---------------------------------------------------------------- generators

fn utf16(s: &str, le: bool) -> Vec<u8> {
    let mut out = if le {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for u in s.encode_utf16() {
        let b = if le { u.to_le_bytes() } else { u.to_be_bytes() };
        out.extend_from_slice(&b);
    }
    out
}

/// Wrap text in a random encoding (plain, UTF-8 BOM, UTF-16 LE/BE BOM).
fn encode(text: String, mode: u8) -> Vec<u8> {
    match mode % 4 {
        0 => text.into_bytes(),
        1 => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend(text.into_bytes());
            v
        }
        2 => utf16(&text, true),
        _ => utf16(&text, false),
    }
}

fn value() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => "[ -~]{0,40}",
        2 => "[a-z0-9._%#=@:\\\\/ -]{0,60}",
        1 => any::<String>(),
        1 => "_@[ -~]{0,40}",
        1 => Just("9999999999999999999999".to_string()),
        1 => "(__PIPE__|__PTVIRG__|__DBLQUO__|_ProfileDir_|_CurrentDrive_|%|#){1,20}",
        1 => "[a-z]{1,40}".prop_map(|s| s.repeat(200)),
    ]
}

fn moba_session_line() -> impl Strategy<Value = String> {
    (
        "[ -~]{0,30}",
        vec(value(), 0..40),
        prop_oneof![
            Just("#109#"),
            Just("#91#"),
            Just("#128#"),
            Just("#"),
            Just("")
        ],
        0u8..12,
    )
        .prop_map(|(name, fields, pre, ty)| {
            format!("{name}= {pre}{ty}%{}#0# #-1", fields.join("%"))
        })
}

fn moba_file() -> impl Strategy<Value = String> {
    let section = (
        prop_oneof![
            Just("Bookmarks".to_string()),
            (0u32..5).prop_map(|n| format!("Bookmarks_{n}")),
            Just("Credentials".to_string()),
            Just("Passwords".to_string()),
            "[ -~]{0,12}",
        ],
        prop_oneof![Just(String::new()), "[A-Za-z0-9\\\\/ ]{0,40}", value()],
        vec(
            prop_oneof![
                4 => moba_session_line(),
                1 => (value(), value()).prop_map(|(k, v)| format!("{k}={v}")),
                1 => value(),
                1 => (value(), value(), value()).prop_map(|(k, u, e)| format!("{k}={u}:{e}")),
            ],
            0..12,
        ),
    )
        .prop_map(|(name, subrep, lines)| {
            format!("[{name}]\r\nSubRep={subrep}\r\n{}\r\n", lines.join("\r\n"))
        });
    vec(section, 0..8).prop_map(|v| v.concat())
}

fn ssh_directive() -> impl Strategy<Value = String> {
    let key = prop_oneof![
        Just("Host".to_string()),
        Just("HostName".to_string()),
        Just("Port".to_string()),
        Just("User".to_string()),
        Just("IdentityFile".to_string()),
        Just("CertificateFile".to_string()),
        Just("ProxyJump".to_string()),
        Just("ProxyCommand".to_string()),
        Just("ForwardAgent".to_string()),
        Just("ForwardX11".to_string()),
        Just("Include".to_string()),
        Just("Match".to_string()),
        Just("host".to_string()),
        "[A-Za-z]{1,12}",
    ];
    let val = prop_oneof![
        3 => "[ -~]{0,60}",
        2 => "[a-z0-9.,@:\\[\\]*!?\"' =-]{0,60}",
        1 => any::<String>(),
        1 => "(a@h:22,){0,30}[a-z]{1,5}",
        1 => "[0-9]{1,30}",
        1 => "\"[ -~]{0,30}",
    ];
    let sep = prop_oneof![Just(" "), Just("="), Just("  =  "), Just("\t")];
    (key, sep, val, "[ \t]{0,4}").prop_map(|(k, s, v, ind)| format!("{ind}{k}{s}{v}"))
}

fn ssh_file() -> impl Strategy<Value = String> {
    vec(
        prop_oneof![
            6 => ssh_directive(),
            1 => "#[ -~]{0,40}",
            1 => Just(String::new()),
            1 => any::<String>(),
        ],
        0..60,
    )
    .prop_map(|v| v.join("\n"))
}

// ---------------------------------------------------------------- properties

proptest! {
    #[test]
    fn moba_arbitrary_bytes(bytes in vec(any::<u8>(), 0..4096)) {
        run_moba(&bytes, &Limits::default());
        run_moba(&bytes, &tight_limits());
    }

    #[test]
    fn moba_bom_prefixed_bytes(
        bom in prop_oneof![Just(vec![0xEFu8, 0xBB, 0xBF]), Just(vec![0xFF, 0xFE]), Just(vec![0xFE, 0xFF])],
        rest in vec(any::<u8>(), 0..2048),
    ) {
        let mut b = bom;
        b.extend(rest);
        run_moba(&b, &Limits::default());
        run_ssh(&b, &Limits::default());
    }

    #[test]
    fn moba_structured(text in moba_file(), mode in any::<u8>()) {
        run_moba(&encode(text, mode), &Limits::default());
    }

    #[test]
    fn moba_structured_tight_limits(text in moba_file(), mode in any::<u8>()) {
        run_moba(&encode(text, mode), &tight_limits());
    }

    #[test]
    fn moba_odd_utf16(text in moba_file(), cut in any::<prop::sample::Index>()) {
        // Odd-length / truncated UTF-16 and lone surrogates.
        let mut b = utf16(&text, true);
        if b.len() > 2 {
            let n = 2 + cut.index(b.len() - 2);
            b.truncate(n);
        }
        run_moba(&b, &Limits::default());
        let mut c = vec![0xFF, 0xFE, 0x00, 0xD8, 0x41, 0x00, 0x00, 0xDC];
        c.extend(b);
        run_moba(&c, &Limits::default());
    }

    #[test]
    fn ssh_arbitrary_bytes(bytes in vec(any::<u8>(), 0..4096)) {
        run_ssh(&bytes, &Limits::default());
        run_ssh(&bytes, &tight_limits());
    }

    #[test]
    fn ssh_structured(text in ssh_file(), mode in any::<u8>()) {
        run_ssh(&encode(text.clone(), mode), &Limits::default());
        run_ssh(&encode(text, mode), &tight_limits());
    }

    #[test]
    fn mutated_real_fixtures(
        which in any::<bool>(),
        edits in vec((any::<prop::sample::Index>(), any::<u8>(), 0u8..3), 0..16),
    ) {
        let mut buf: Vec<u8> = if which {
            include_bytes!("fixtures/mobaxterm_basic.ini").to_vec()
        } else {
            include_bytes!("fixtures/ssh_config").to_vec()
        };
        for (idx, b, op) in edits {
            if buf.is_empty() { break; }
            let i = idx.index(buf.len());
            match op {
                0 => buf[i] = b,
                1 => buf.insert(i, b),
                _ => { buf.remove(i); }
            }
        }
        run_moba(&buf, &Limits::default());
        run_ssh(&buf, &Limits::default());
    }
}

// ------------------------------------------------- deterministic stress cases

#[test]
fn very_long_lines_hit_limit_not_panic() {
    let limits = Limits::default();
    let long = "a".repeat(limits.max_line_len + 1);
    for text in [
        format!("[Bookmarks]\r\nSubRep=\r\nx= #109#0%{long}%22#0#\r\n"),
        format!("Host {long}\n"),
        format!("{long}\n"),
    ] {
        run_moba(text.as_bytes(), &limits);
        run_ssh(text.as_bytes(), &limits);
    }
    // One long line, no newline, at exactly the file-size limit.
    let big = vec![b'x'; limits.max_file_size];
    run_moba(&big, &limits);
    run_ssh(&big, &limits);
    let over = vec![b'x'; limits.max_file_size + 1];
    assert!(mobaxterm::parse_bytes(&over, &limits, None).is_err());
    assert!(ssh_config::parse_bytes(&over, &limits).is_err());
}

#[test]
fn huge_number_of_sections_and_hosts() {
    let limits = Limits::default();
    let mut m = String::new();
    for i in 0..30_000 {
        m.push_str(&format!(
            "[Bookmarks_{i}]\nSubRep=f{i}\\g\nn{i}= #109#0%h{i}%22%u#0# #-1\n"
        ));
    }
    let t = Instant::now();
    let p = mobaxterm::parse_bytes(m.as_bytes(), &limits, None);
    if let Ok(p) = &p {
        check_preview(p, &limits);
    }
    assert!(t.elapsed() < MAX_CALL, "{:?}", t.elapsed());

    let mut s = String::new();
    for i in 0..40_000 {
        s.push_str(&format!("Host h{i}\n  HostName x{i}\n  Port {i}\n"));
    }
    let t = Instant::now();
    if let Ok(p) = ssh_config::parse_bytes(s.as_bytes(), &limits) {
        check_preview(&p, &limits);
    }
    assert!(t.elapsed() < MAX_CALL, "{:?}", t.elapsed());
}

#[test]
fn deep_folder_paths_and_many_gateways() {
    let limits = Limits::default();
    let deep = "a\\".repeat(3000);
    let m = format!("[Bookmarks_1]\nSubRep={deep}\nn= #109#0%h%22%u#0# #-1\n");
    run_moba(m.as_bytes(), &limits);
    let hops = vec!["u@h:22"; 5000].join(",");
    run_ssh(format!("Host a\n ProxyJump {hops}\n").as_bytes(), &limits);
    let pats = vec!["p"; 20_000].join(" ");
    run_ssh(format!("Host {pats}\n").as_bytes(), &limits);
}

// ------------------------------------------------------------ mobaxterm_pw

#[cfg(feature = "mobaxterm_pw")]
mod pw {
    use super::*;
    use secrecy::SecretString;
    use termpeek_import::mobaxterm_pw::{
        decrypt_credential_no_master, decrypt_password_no_master, decrypt_with_master, unlock,
    };

    fn ct() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => "[ -~]{0,200}",
            3 => "[A-Za-z0-9+/=]{0,200}",
            3 => "[0-9a-fA-F]{0,200}",
            1 => any::<String>(),
            1 => "[A-Za-z0-9+/]{4}".prop_map(|s| s.repeat(5000)),
            1 => Just(String::new()),
        ]
    }

    fn sec() -> impl Strategy<Value = SecretString> {
        prop_oneof!["[ -~]{0,40}", any::<String>(), Just(String::new())]
            .prop_map(SecretString::from)
    }

    fn pw_file() -> impl Strategy<Value = String> {
        (
            vec((value(), ct()), 0..10),
            vec((value(), value(), ct()), 0..10),
        )
            .prop_map(|(p, c)| {
                let mut s = String::from("[Passwords]\r\n");
                for (k, v) in p {
                    s.push_str(&format!("{k}={v}\r\n"));
                }
                s.push_str("[Credentials]\r\n");
                for (k, u, e) in c {
                    s.push_str(&format!("{k}={u}:{e}\r\n"));
                }
                s
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(
            std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(64)
        ))]

        #[test]
        fn decrypt_with_master_never_panics(c in ct(), m in sec()) {
            let _ = decrypt_with_master(&c, &m);
        }

        #[test]
        fn decrypt_no_master_never_panics(
            c in ct(), a in value(), b in value(), d in value(), e in value(),
        ) {
            let _ = decrypt_password_no_master(&c, &a, &b, &d, &e);
            let _ = decrypt_credential_no_master(&c, &a);
        }

        #[test]
        fn unlock_arbitrary_bytes(bytes in vec(any::<u8>(), 0..2048), m in sec()) {
            let _ = unlock(&bytes, &m, None);
            let _ = unlock(&bytes, &m, Some(&bytes[..bytes.len().min(32)]));
        }

        #[test]
        fn unlock_structured(text in pw_file(), mode in any::<u8>(), m in sec()) {
            let t = Instant::now();
            let _ = unlock(&encode(text, mode), &m, None);
            prop_assert!(t.elapsed() < MAX_CALL, "unlock took {:?}", t.elapsed());
        }
    }

    #[test]
    fn unlock_many_entries() {
        let mut s = String::from("[Passwords]\n");
        for i in 0..20_000 {
            s.push_str(&format!("u{i}@h{i}=AAAAAAAAAAAAAAAAAAAAAAAA\n"));
        }
        let t = Instant::now();
        let _ = unlock(s.as_bytes(), &SecretString::from("pw".to_string()), None);
        assert!(t.elapsed() < Duration::from_secs(60), "{:?}", t.elapsed());
    }
}
