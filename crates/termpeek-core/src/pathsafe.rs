//! Local path safety for server-supplied file names (S11).
//!
//! A name coming from an SFTP listing is data. Before writing it locally it
//! must be a single, ordinary path component that stays inside the chosen
//! target folder on every platform we ship on.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// Longest accepted name in bytes (NAME_MAX on Linux/macOS; Windows allows
/// 255 UTF-16 units, which is never fewer than 255 UTF-8 bytes of text).
pub const MAX_NAME_BYTES: usize = 255;

/// Which platform rules to apply. Windows rules are a superset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Unix
        }
    }
}

fn reject(name: &str, why: &str) -> Error {
    // escape_debug keeps control characters and bidi overrides from reaching
    // the UI raw.
    let shown: String = name
        .chars()
        .take(80)
        .collect::<String>()
        .escape_debug()
        .to_string();
    Error::InvalidInput(format!("unsafe file name \"{shown}\": {why}"))
}

/// Device names Windows treats specially in any directory, with or without an
/// extension (`CON`, `con.txt`, `COM1.tar.gz`, ...). Superscript digits count.
fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(rest) = stem.strip_prefix(prefix) {
            let mut chars = rest.chars();
            if let (Some(c), None) = (chars.next(), chars.next()) {
                if matches!(c, '0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}') {
                    return true;
                }
            }
        }
    }
    false
}

/// Validate a single server-supplied file name against `platform`'s rules.
///
/// Rules applied everywhere: non-empty, not `.` or `..`, no `/` or `\`, no
/// NUL or other control characters, no Unicode bidi overrides, at most
/// [`MAX_NAME_BYTES`], no Windows reserved device names, no trailing dot or
/// space (these are rejected on Unix too so a download stays portable to
/// Windows shares). Windows additionally forbids `< > : " | ? *`.
pub fn check_file_name(name: &str, platform: Platform) -> Result<()> {
    if name.is_empty() {
        return Err(reject(name, "empty"));
    }
    if name == "." || name == ".." {
        return Err(reject(name, "relative path component"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(reject(name, "too long"));
    }
    for c in name.chars() {
        if c == '/' || c == '\\' {
            return Err(reject(name, "contains a path separator"));
        }
        if c == '\0' {
            return Err(reject(name, "contains NUL"));
        }
        if c.is_control() {
            return Err(reject(name, "contains a control character"));
        }
        if matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
        {
            return Err(reject(name, "contains a text-direction override"));
        }
        if platform == Platform::Windows && matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            return Err(reject(name, "contains a character Windows does not allow"));
        }
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(reject(name, "ends with a dot or space"));
    }
    if is_windows_reserved(name) {
        return Err(reject(name, "reserved device name on Windows"));
    }
    Ok(())
}

/// Return the local path for `name` inside `target_dir`, or an error.
///
/// `target_dir` must exist. The result is guaranteed to be a direct child of
/// the canonicalised target directory, and is refused if it already exists
/// as a symlink (we never write through a link). The caller still decides
/// what to do when a regular file already exists (conflict prompt).
pub fn safe_local_path(target_dir: &Path, name: &str) -> Result<PathBuf> {
    safe_local_path_for(target_dir, name, Platform::current())
}

/// [`safe_local_path`] with explicit platform rules (for tests).
pub fn safe_local_path_for(target_dir: &Path, name: &str, platform: Platform) -> Result<PathBuf> {
    check_file_name(name, platform)?;
    let base = target_dir
        .canonicalize()
        .map_err(|e| Error::io(&target_dir.display().to_string(), &e))?;
    if !base.is_dir() {
        return Err(Error::InvalidInput(format!(
            "{} is not a folder",
            target_dir.display()
        )));
    }
    let candidate = base.join(name);
    // Belt and braces: the joined path must have exactly one more component
    // and its parent must be the base.
    if candidate.parent() != Some(base.as_path())
        || candidate.components().count() != base.components().count() + 1
    {
        return Err(reject(name, "escapes the target folder"));
    }
    match std::fs::symlink_metadata(&candidate) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(reject(
                name,
                "a symbolic link with this name already exists",
            ));
        }
        Ok(_) | Err(_) => {}
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTILE: &[&str] = &[
        "",
        ".",
        "..",
        "../etc/passwd",
        "..\\..\\windows",
        "/etc/passwd",
        "a/b",
        "a\\b",
        "C:\\x",
        "nul\0byte",
        "line\nbreak",
        "tab\there",
        "esc\u{1b}[31m",
        "del\u{7f}",
        "c1\u{9b}",
        "evil\u{202e}txt.exe",
        "iso\u{2066}late",
        "CON",
        "con",
        "Con.txt",
        "nul.tar.gz",
        "AUX",
        "prn.",
        "COM1",
        "com9.log",
        "LPT1",
        "lpt\u{b9}",
        "CONIN$",
        "conout$.x",
        "trailing.",
        "trailing ",
        "...",
        " ",
    ];

    #[test]
    fn hostile_names_rejected_on_both_platforms() {
        for p in [Platform::Unix, Platform::Windows] {
            for n in HOSTILE {
                assert!(check_file_name(n, p).is_err(), "{n:?} accepted on {p:?}");
            }
        }
    }

    #[test]
    fn overlong_rejected() {
        let long = "a".repeat(MAX_NAME_BYTES + 1);
        assert!(check_file_name(&long, Platform::Unix).is_err());
        assert!(check_file_name(&"a".repeat(MAX_NAME_BYTES), Platform::Unix).is_ok());
        // Multi-byte: 128 * 2 bytes = 256 bytes.
        assert!(check_file_name(&"é".repeat(128), Platform::Unix).is_err());
    }

    #[test]
    fn windows_only_characters() {
        for n in ["a:b", "a<b", "a>b", "a\"b", "a|b", "a?b", "a*b"] {
            assert!(check_file_name(n, Platform::Unix).is_ok(), "{n:?}");
            assert!(check_file_name(n, Platform::Windows).is_err(), "{n:?}");
        }
    }

    #[test]
    fn ordinary_names_accepted() {
        for n in [
            "report.pdf",
            ".bashrc",
            "..hidden",
            "a..b",
            "CONSOLE.txt",
            "COM10",
            "com",
            "lpt",
            "nullable",
            "日本語.txt",
            "with space.txt",
            "-rf",
        ] {
            for p in [Platform::Unix, Platform::Windows] {
                assert!(check_file_name(n, p).is_ok(), "{n:?} rejected on {p:?}");
            }
        }
    }

    #[test]
    fn safe_path_stays_inside() {
        let d = tempfile::tempdir().unwrap();
        let p = safe_local_path_for(d.path(), "file.txt", Platform::Unix).unwrap();
        assert_eq!(p, d.path().canonicalize().unwrap().join("file.txt"));
        for n in HOSTILE {
            assert!(
                safe_local_path_for(d.path(), n, Platform::Unix).is_err(),
                "{n:?}"
            );
        }
    }

    #[test]
    fn missing_target_dir_errors() {
        let d = tempfile::tempdir().unwrap();
        let e = safe_local_path(&d.path().join("missing"), "x").unwrap_err();
        assert_eq!(e.code(), crate::error::ErrorCode::NotFound);
    }

    #[test]
    fn target_that_is_a_file_errors() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        std::fs::write(&f, b"x").unwrap();
        assert!(safe_local_path(&f, "x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlink_refused() {
        let d = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("link")).unwrap();
        assert!(safe_local_path(d.path(), "link").is_err());
        // Dangling symlink too.
        std::os::unix::fs::symlink("/nonexistent/x", d.path().join("dangling")).unwrap();
        assert!(safe_local_path(d.path(), "dangling").is_err());
    }

    #[test]
    fn error_message_escapes_controls() {
        let e = check_file_name("a\u{1b}]0;pwn\u{7}", Platform::Unix).unwrap_err();
        let s = e.to_string();
        assert!(!s.contains('\u{1b}') && !s.contains('\u{7}'), "{s:?}");
    }
}
