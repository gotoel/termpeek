#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_import::mobaxterm_pw::SecretStringOut as SecretString;
use termpeek_import::mobaxterm_pw::{
    decrypt_credential_no_master, decrypt_password_no_master, decrypt_with_master, unlock,
};

fuzz_target!(|data: &[u8]| {
    // First byte picks the master password length; the rest is file content.
    let Some((&n, rest)) = data.split_first() else {
        return;
    };
    let n = (n as usize).min(rest.len());
    let (m, file) = rest.split_at(n);
    let master = SecretString::from(String::from_utf8_lossy(m).into_owned());
    let _ = unlock(file, &master, None);
    let _ = unlock(file, &master, Some(m));
    let text = String::from_utf8_lossy(file);
    let _ = decrypt_with_master(&text, &master);
    let _ = decrypt_password_no_master(&text, &text, "u", "h", &text);
    let _ = decrypt_credential_no_master(&text, &text);
});
