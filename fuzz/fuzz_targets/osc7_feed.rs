#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_core::Osc7Parser;

fuzz_target!(|data: &[u8]| {
    // First byte is a chunk size, so the same stream is fed in several pieces.
    let Some((&n, rest)) = data.split_first() else {
        return;
    };
    let size = (n as usize % 64) + 1;
    let mut whole = Osc7Parser::new();
    let all = whole.feed(rest);
    let mut split = Osc7Parser::new();
    let mut got = Vec::new();
    for c in rest.chunks(size) {
        got.extend(split.feed(c));
    }
    assert_eq!(all, got, "result depends on chunking");
    for c in &all {
        assert!(c.path.starts_with('/'));
        assert!(!c.path.chars().any(char::is_control));
    }
});
