//! Property-based robustness tests for termpeek-store code that reads files from disk
//! (`sessions.json`, `settings.json`) and validates user/imported strings.
//! Raise cases with `PROPTEST_CASES=100000`.

use proptest::collection::vec;
use proptest::prelude::*;
use termpeek_store::{
    normalize_folder, parse_id, valid_chord, valid_command_id, valid_font_family, Secrets,
    SessionStore, SettingsStore, MAX_FOLDER_DEPTH, MAX_FOLDER_LEN, SESSIONS_FILE, SETTINGS_FILE,
};

fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(64)
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    let leaf = prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(Into::into),
        any::<i64>().prop_map(Into::into),
        any::<f64>().prop_map(
            |f| serde_json::Number::from_f64(f).map_or(serde_json::Value::Null, Into::into)
        ),
        "[ -~]{0,30}".prop_map(Into::into),
    ];
    leaf.prop_recursive(4, 64, 6, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..6).prop_map(serde_json::Value::Array),
            vec(("[a-zA-Z]{1,12}", inner), 0..6)
                .prop_map(|kv| serde_json::Value::Object(kv.into_iter().collect())),
        ]
    })
}

/// Near-valid sessions.json: right version/keys, hostile field values.
fn sessions_doc() -> impl Strategy<Value = Vec<u8>> {
    let session = (
        prop_oneof![
            Just("11111111-1111-4111-8111-111111111111".to_string()),
            "[ -~]{0,40}"
        ],
        "[ -~]{0,300}",
        "[ -~]{0,300}",
        "[ -~]{0,50}",
        any::<u32>(),
        prop_oneof![
            Just("password"),
            Just("key"),
            Just("agent"),
            Just("none"),
            Just("zzz")
        ],
        vec("[ -~]{0,40}", 0..6),
    )
        .prop_map(|(id, name, folder, host, port, kind, jumps)| {
            serde_json::json!({
                "id": id, "name": name, "folder": folder, "host": host, "port": port,
                "user": "u", "auth": {"kind": kind}, "jumps": jumps, "forwards": [],
                "env": [], "startupCommand": null,
            })
        });
    (any::<u32>(), vec(session, 0..20), json_value()).prop_map(|(ver, sessions, extra)| {
        serde_json::to_vec(&serde_json::json!({
            "version": ver % 4, "sessions": sessions, "extra": extra
        }))
        .unwrap()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn normalize_folder_invariants(
        raw in prop_oneof![any::<String>(), "[a-z/\\\\ .]{0,300}", "(\\.\\./|\\./|a/|/|\\\\){0,60}"],
    ) {
        if let Ok(out) = normalize_folder(&raw) {
            prop_assert!(out.len() <= MAX_FOLDER_LEN);
            prop_assert!(!out.starts_with('/') && !out.ends_with('/'));
            prop_assert!(!out.contains('\\'));
            let segs: Vec<&str> = if out.is_empty() { vec![] } else { out.split('/').collect() };
            prop_assert!(segs.len() <= MAX_FOLDER_DEPTH);
            prop_assert!(segs.iter().all(|s| !s.is_empty() && *s != "." && *s != ".."));
            // Idempotent.
            prop_assert_eq!(normalize_folder(&out).unwrap(), out);
        }
    }

    #[test]
    fn validators_never_panic(s in any::<String>(), t in "[ -~]{0,100}") {
        for x in [&s, &t] {
            let _ = valid_font_family(x);
            let _ = valid_command_id(x);
            let _ = valid_chord(x);
            let _ = parse_id("id", x);
        }
    }

    #[test]
    fn sessions_file_arbitrary_bytes(bytes in vec(any::<u8>(), 0..2048)) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(SESSIONS_FILE), &bytes).unwrap();
        if let Ok(store) = SessionStore::open(d.path(), Secrets::unavailable()) {
            let _ = store.list();
        }
    }

    #[test]
    fn sessions_file_structured(doc in sessions_doc()) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(SESSIONS_FILE), &doc).unwrap();
        if let Ok(store) = SessionStore::open(d.path(), Secrets::unavailable()) {
            for s in store.list() {
                prop_assert!(!s.id.is_empty());
            }
        }
    }

    #[test]
    fn settings_file_arbitrary_bytes(bytes in vec(any::<u8>(), 0..2048)) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(SETTINGS_FILE), &bytes).unwrap();
        if let Ok(store) = SettingsStore::open(d.path()) {
            let _ = store.get();
        }
    }

    #[test]
    fn settings_file_structured(v in json_value(), ver in 0u32..4) {
        let d = tempfile::tempdir().unwrap();
        let doc = serde_json::json!({"version": ver, "settings": v.clone(), "fonts": v});
        std::fs::write(d.path().join(SETTINGS_FILE), serde_json::to_vec(&doc).unwrap()).unwrap();
        if let Ok(store) = SettingsStore::open(d.path()) {
            let _ = store.get();
        }
    }
}

#[test]
fn deeply_nested_json_does_not_overflow_stack() {
    for depth in [200usize, 5_000, 100_000] {
        let doc = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(SESSIONS_FILE), &doc).unwrap();
        let _ = SessionStore::open(d.path(), Secrets::unavailable());
        std::fs::write(d.path().join(SETTINGS_FILE), &doc).unwrap();
        let _ = SettingsStore::open(d.path());
    }
}
