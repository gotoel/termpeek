#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_import::{ssh_config, Limits};

fuzz_target!(|data: &[u8]| {
    let limits = Limits::default();
    if let Ok(p) = ssh_config::parse_bytes(data, &limits) {
        assert!(p.sessions.len() <= limits.max_sessions);
        assert!(p.sessions.iter().all(|s| !s.source_id.is_empty()));
    }
});
