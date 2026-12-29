#![no_main]
use libfuzzer_sys::fuzz_target;
use termpeek_core::KnownHosts;

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGRBPVS2az7zTp+d5G1ScpclmBl+zOLyXdc68/h/lIjV";

fuzz_target!(|data: &[u8]| {
    let key = russh::keys::PublicKey::from_openssh(KEY).unwrap();
    let dir = std::env::temp_dir().join(format!("termpeek-fuzz-kh-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let user = dir.join("user");
    let app = dir.join("app");
    if std::fs::write(&user, data).is_err() {
        return;
    }
    let kh = KnownHosts::new(vec![user], app);
    let _ = kh.check("example.com", 22, &key);
    let _ = kh.check("[h]:2222", 2222, &key);
    let _ = kh.known_algorithms("example.com", 22);
});
