//! Candidate-path detection is pure and testable on any OS.

use std::path::PathBuf;
use termpeek_import::locations::{unix_candidates, windows_candidates, WindowsEnv};

#[test]
fn windows_candidate_order() {
    let env = WindowsEnv {
        appdata: Some(r"C:\Users\alice\AppData\Roaming".into()),
        userprofile: Some(r"C:\Users\alice".into()),
        portable_dir: Some(r"D:\PortableApps\MobaXterm".into()),
    };
    let got = windows_candidates(&env);
    assert_eq!(
        got,
        vec![
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\MobaXterm\MobaXterm.ini"),
            PathBuf::from(r"C:\Users\alice\Documents\MobaXterm\MobaXterm.ini"),
            PathBuf::from(r"D:\PortableApps\MobaXterm\MobaXterm.ini"),
        ]
    );
}

#[test]
fn windows_missing_env_drops_candidates() {
    let env = WindowsEnv {
        appdata: Some(r"C:\AppData".into()),
        ..Default::default()
    };
    let got = windows_candidates(&env);
    assert_eq!(
        got,
        vec![PathBuf::from(r"C:\AppData\MobaXterm\MobaXterm.ini")]
    );
}

#[test]
fn empty_env_yields_nothing() {
    assert!(windows_candidates(&WindowsEnv::default()).is_empty());
    assert!(unix_candidates().is_empty());
}
