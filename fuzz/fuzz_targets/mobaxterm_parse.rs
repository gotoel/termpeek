#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_import::{mobaxterm, Limits};

fuzz_target!(|data: &[u8]| {
    let limits = Limits::default();
    if let Ok(p) = mobaxterm::parse_bytes(data, &limits, None) {
        assert!(p.sessions.len() <= limits.max_sessions);
        assert!(p.sessions.iter().all(|s| !s.source_id.is_empty()));
    }
    let resolver = |n: &str| Some(format!("/r/{n}"));
    let _ = mobaxterm::parse_bytes(data, &limits, Some(&resolver));
});
