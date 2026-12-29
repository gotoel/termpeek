#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_store::{
    normalize_folder, Secrets, SessionStore, SettingsStore, SESSIONS_FILE, SETTINGS_FILE,
};

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = normalize_folder(s);
    }
    let Ok(dir) = tempfile::tempdir() else { return };
    let _ = std::fs::write(dir.path().join(SESSIONS_FILE), data);
    let _ = SessionStore::open(dir.path(), Secrets::unavailable());
    let _ = std::fs::write(dir.path().join(SETTINGS_FILE), data);
    let _ = SettingsStore::open(dir.path());
});
