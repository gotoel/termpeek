//! Standard MobaXterm.ini locations.
//!
//! This returns *candidate* paths only; it never touches the filesystem, so it is testable
//! on any OS. The command layer checks which candidates exist. Values come from the caller
//! (env vars), not from the process environment, to keep the function pure and testable.

use std::path::PathBuf;

/// Windows environment values the detector needs. All optional; missing ones drop their
/// candidates.
#[derive(Debug, Default, Clone)]
pub struct WindowsEnv {
    /// `%APPDATA%`, e.g. `C:\Users\alice\AppData\Roaming`.
    pub appdata: Option<String>,
    /// `%USERPROFILE%`, e.g. `C:\Users\alice`.
    pub userprofile: Option<String>,
    /// Directory of a portable MobaXterm executable, if known (the ini sits beside it).
    pub portable_dir: Option<String>,
}

/// Candidate `MobaXterm.ini` paths on Windows, in priority order. Pure: no I/O.
///
/// Order: `%APPDATA%\MobaXterm`, `%USERPROFILE%\Documents\MobaXterm`, then next to a
/// portable executable (docs/design.md, "MobaXterm import").
pub fn windows_candidates(env: &WindowsEnv) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(appdata) = &env.appdata {
        out.push(join_win(&[appdata, "MobaXterm", "MobaXterm.ini"]));
    }
    if let Some(profile) = &env.userprofile {
        out.push(join_win(&[
            profile,
            "Documents",
            "MobaXterm",
            "MobaXterm.ini",
        ]));
    }
    if let Some(dir) = &env.portable_dir {
        out.push(join_win(&[dir, "MobaXterm.ini"]));
    }
    out
}

/// Join components with a backslash into a `PathBuf` (Windows-style), trimming stray
/// separators. We build the string explicitly so results are identical on any host OS,
/// which keeps the unit tests deterministic.
fn join_win(parts: &[&str]) -> PathBuf {
    let mut s = String::new();
    for (i, p) in parts.iter().enumerate() {
        let p = p.trim_end_matches(['\\', '/']);
        if i == 0 {
            s.push_str(p);
        } else {
            s.push('\\');
            s.push_str(p.trim_start_matches(['\\', '/']));
        }
    }
    PathBuf::from(s)
}

/// On macOS/Linux there is no standard MobaXterm install; only a user-picked file applies
/// (docs/design.md, "MobaXterm import"). Returns an empty list.
pub fn unix_candidates() -> Vec<PathBuf> {
    Vec::new()
}
