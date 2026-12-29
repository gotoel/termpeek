#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_core::pathsafe::{check_file_name, Platform};

fuzz_target!(|data: &[u8]| {
    let name = String::from_utf8_lossy(data);
    for p in [Platform::Unix, Platform::Windows] {
        if check_file_name(&name, p).is_ok() {
            assert!(!name.is_empty() && !name.contains(['/', '\0']) && name != "." && name != "..");
        }
    }
});
