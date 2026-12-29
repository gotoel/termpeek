//! Property-based robustness tests for termpeek-core code that reads hostile input:
//! the OSC 7 cwd parser (terminal output from the remote), known_hosts parsing and
//! matching (files on disk) and remote file-name validation (SFTP listings).
//!
//! No network or Docker needed. Raise cases with `PROPTEST_CASES=100000`.

use std::time::{Duration, Instant};

use proptest::collection::vec;
use proptest::prelude::*;
use russh::keys::PublicKey;
use termpeek_core::cwd::{parse_osc7_payload, percent_decode, MAX_OSC7_PAYLOAD};
use termpeek_core::hostkeys::lookup_name;
use termpeek_core::pathsafe::{check_file_name, safe_local_path_for, Platform};
use termpeek_core::{KnownHosts, Osc7Parser};

const MAX_CALL: Duration = Duration::from_secs(10);

const KEY_A: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGRBPVS2az7zTp+d5G1ScpclmBl+zOLyXdc68/h/lIjV";
const KEY_B: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILpvaU4dNx3m4H6X949UiucDEreyEKQak3pPXPAQ9+TX";

// ------------------------------------------------------------------ OSC 7

fn check_changes(changes: &[termpeek_core::CwdChange]) {
    for c in changes {
        assert!(c.path.starts_with('/'), "relative path: {c:?}");
        assert!(!c.path.chars().any(char::is_control), "control char: {c:?}");
        assert!(
            c.path.len() <= MAX_OSC7_PAYLOAD,
            "path too long: {}",
            c.path.len()
        );
        assert!(!c.host.contains(['%', '@', '?', '#']), "bad host: {c:?}");
    }
}

fn osc_fragment() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        3 => Just(b"\x1b]7;file://host/tmp/a%20b\x07".to_vec()),
        3 => Just(b"\x1b]7;file:///home/u\x1b\\".to_vec()),
        1 => Just(b"\x1b]".to_vec()),
        1 => Just(b"\x1b]7;".to_vec()),
        1 => Just(b"\x1b\\".to_vec()),
        1 => Just(vec![0x07]),
        1 => Just(vec![0x18]),
        1 => Just(vec![0x1a]),
        1 => Just(vec![0x1b]),
        1 => Just(b"file://".to_vec()),
        1 => "(%[0-9a-fA-F]{2}|%|%z){1,10}".prop_map(String::into_bytes),
        2 => "[ -~]{0,30}".prop_map(String::into_bytes),
        1 => "[0-9;]{0,12}".prop_map(String::into_bytes),
        2 => vec(any::<u8>(), 0..32),
        1 => Just(vec![b'a'; MAX_OSC7_PAYLOAD + 10]),
        1 => Just(vec![b'/'; MAX_OSC7_PAYLOAD]),
    ]
}

proptest! {
    #[test]
    fn osc7_arbitrary_bytes_any_chunking(
        data in vec(any::<u8>(), 0..8192),
        cuts in vec(any::<prop::sample::Index>(), 0..16),
    ) {
        let mut whole = Osc7Parser::new();
        let all = whole.feed(&data);
        check_changes(&all);

        // The result must not depend on how the stream is split into chunks.
        let mut pts: Vec<usize> = cuts.iter().map(|i| i.index(data.len() + 1)).collect();
        pts.sort_unstable();
        let mut split = Osc7Parser::new();
        let mut got = Vec::new();
        let mut prev = 0;
        for p in pts.into_iter().chain(std::iter::once(data.len())) {
            got.extend(split.feed(&data[prev..p]));
            prev = p;
        }
        prop_assert_eq!(all, got);
    }

    #[test]
    fn osc7_structured_streams(frags in vec(osc_fragment(), 0..64)) {
        let mut p = Osc7Parser::new();
        for f in &frags {
            check_changes(&p.feed(f));
        }
        // After arbitrary garbage the parser must still recognise a clean sequence
        // once it has been reset by a terminator (BEL/CAN/SUB then ESC \).
        let mut reset = vec![0x1b, b'\\', 0x18, 0x1a, 0x07];
        reset.extend_from_slice(b"\x1b]7;file://h/ok\x07");
        let out = p.feed(&reset);
        prop_assert!(
            out.iter().any(|c| c.path == "/ok"),
            "parser stuck after garbage, got {:?}", out
        );
    }

    #[test]
    fn osc7_payload_and_percent_decode(
        payload in prop_oneof![
            vec(any::<u8>(), 0..300),
            "file://[a-z.]{0,10}/[ -~]{0,100}".prop_map(String::into_bytes),
            "file://h/(%[0-9a-fA-F]{2}|[a-z/]|%|\\?|#){0,80}".prop_map(String::into_bytes),
        ],
    ) {
        if let Some(c) = parse_osc7_payload(&payload) {
            check_changes(&[c]);
        }
        if let Some(d) = percent_decode(&payload) {
            prop_assert!(d.len() <= payload.len());
        }
    }
}

#[test]
fn osc7_memory_bounded_on_endless_payload() {
    let mut p = Osc7Parser::new();
    let mut chunk = b"\x1b]7;".to_vec();
    chunk.extend(std::iter::repeat_n(b'a', 1 << 20));
    for _ in 0..16 {
        let _ = p.feed(&chunk); // 16 MiB with no terminator
    }
    // Unterminated generic OSC and CSI flood too.
    for _ in 0..16 {
        let _ = p.feed(&[b"\x1b]0;".as_slice(), &vec![b'x'; 1 << 20]].concat());
    }
    let out = p.feed(b"\x07\x1b]7;file://h/x\x07");
    assert_eq!(out.len(), 1);
}

// -------------------------------------------------------------- known_hosts

fn host_field() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[a-z0-9.*?!,\\[\\]:|-]{0,60}",
        1 => Just("example.com,*.example.org,!bad.example.org".to_string()),
        1 => "(\\*|\\?|a){1,200}".prop_map(|s| s),
        1 => "\\|1\\|[A-Za-z0-9+/=]{0,40}\\|[A-Za-z0-9+/=]{0,40}",
        1 => any::<String>(),
    ]
}

fn kh_line() -> impl Strategy<Value = String> {
    (
        prop_oneof![
            Just(""),
            Just("@revoked "),
            Just("@cert-authority "),
            Just("@bogus ")
        ],
        host_field(),
        prop_oneof![
            Just(KEY_A.to_string()),
            Just(KEY_B.to_string()),
            "[ -~]{0,100}"
        ],
        prop_oneof![Just(""), Just(" comment"), Just("\t\t x")],
    )
        .prop_map(|(m, h, k, c)| format!("{m}{h} {k}{c}"))
}

fn kh_file() -> impl Strategy<Value = Vec<u8>> {
    vec(
        prop_oneof![
            6 => kh_line().prop_map(String::into_bytes),
            1 => vec(any::<u8>(), 0..80),
            1 => Just(vec![b'a'; 20_000]),
            1 => Just(Vec::new()),
            1 => Just(b"# comment".to_vec()),
        ],
        0..40,
    )
    .prop_map(|lines| lines.join(&b'\n'))
}

fn run_known_hosts(dir: &std::path::Path, content: &[u8], host: &str, port: u16) {
    let user = dir.join("user_known_hosts");
    let app = dir.join("app_known_hosts");
    std::fs::write(&user, content).unwrap();
    std::fs::write(&app, content).unwrap();
    let kh = KnownHosts::new(vec![user], app);
    let key = PublicKey::from_openssh(KEY_A).unwrap();
    let t = Instant::now();
    let _ = kh.check(host, port, &key);
    let _ = kh.known_algorithms(host, port);
    assert!(t.elapsed() < MAX_CALL, "known_hosts took {:?}", t.elapsed());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(96)
    ))]

    #[test]
    fn known_hosts_arbitrary_file(
        content in vec(any::<u8>(), 0..4096),
        host in "[ -~]{0,40}",
        port in any::<u16>(),
    ) {
        let d = tempfile::tempdir().unwrap();
        run_known_hosts(d.path(), &content, &host, port);
    }

    #[test]
    fn known_hosts_structured_file(
        content in kh_file(),
        host in prop_oneof!["[a-z.]{1,20}", Just("example.com".to_string()), "[a]{1,300}"],
        port in prop_oneof![Just(22u16), any::<u16>()],
    ) {
        let d = tempfile::tempdir().unwrap();
        run_known_hosts(d.path(), &content, &host, port);
    }

    #[test]
    fn lookup_name_never_panics(host in any::<String>(), port in any::<u16>()) {
        let n = lookup_name(&host, port);
        prop_assert!(!n.is_empty() || host.is_empty());
    }
}

#[test]
fn known_hosts_wildcard_pathological_patterns_are_fast() {
    let d = tempfile::tempdir().unwrap();
    // Classic exponential-backtracking shapes, near the 16 KiB line limit.
    let pat = format!("{}b", "*a".repeat(6000));
    let line = format!("{pat} {KEY_B}\n");
    let host = "a".repeat(5000);
    run_known_hosts(d.path(), line.as_bytes(), &host, 22);
    let many = line.repeat(200);
    run_known_hosts(d.path(), many.as_bytes(), &host, 22);
    let q = format!("{} {KEY_B}\n", "?*".repeat(7000)).repeat(100);
    run_known_hosts(d.path(), q.as_bytes(), &host, 22);
}

#[test]
fn known_hosts_oversized_file_is_error_not_oom() {
    let d = tempfile::tempdir().unwrap();
    let user = d.path().join("k");
    // Sparse 17 MiB file: just over the 16 MiB limit; must be rejected from metadata.
    let f = std::fs::File::create(&user).unwrap();
    f.set_len(17 * 1024 * 1024).unwrap();
    let kh = KnownHosts::new(vec![user], d.path().join("app"));
    let key = PublicKey::from_openssh(KEY_A).unwrap();
    assert!(kh.check("h", 22, &key).is_err());
}

// ---------------------------------------------------------------- pathsafe

proptest! {
    #[test]
    fn check_file_name_never_panics(
        name in prop_oneof![
            any::<String>(),
            "[ -~]{0,300}",
            "(\\.|/|\\\\|CON|nul|COM1|:|\u{202e}|\u{0}| |\\.\\.){1,12}",
            "[A-Za-z]{1,10}(\\.|\u{b2}|\u{b9}| ){0,3}",
        ],
    ) {
        for pf in [Platform::Unix, Platform::Windows] {
            let ok = check_file_name(&name, pf).is_ok();
            if ok {
                // Accepted names must be a single, harmless path component.
                prop_assert!(!name.is_empty());
                prop_assert!(!name.contains(['/', '\0']));
                prop_assert!(name != "." && name != "..");
                if pf == Platform::Windows {
                    prop_assert!(!name.contains('\\'));
                }
            }
        }
    }

    #[test]
    fn safe_local_path_stays_inside(name in "[ -~]{0,40}|(\\.\\./|\\.\\.\\\\|/|\\\\|a){1,8}") {
        let d = tempfile::tempdir().unwrap();
        for pf in [Platform::Unix, Platform::Windows] {
            if let Ok(p) = safe_local_path_for(d.path(), &name, pf) {
                let base = d.path().canonicalize().unwrap();
                prop_assert_eq!(p.parent(), Some(base.as_path()));
            }
        }
    }
}
