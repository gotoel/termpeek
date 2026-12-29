//! Input validation for every IPC command (docs/security-requirements.md S14: the frontend is assumed
//! compromisable). These checks are syntactic: shape, length, character set,
//! ranges. Semantic checks (the id exists, the path is inside an allowed root,
//! the local path came from a native dialog) are made by the caller.
//!
//! Error messages name the field, never echo the offending value (it could be a
//! secret pasted into the wrong box).

use super::error::{AppError, AppResult};
use super::types::{AuthConfig, Forward, ForwardKind, Session, Settings};
use std::path::{Component, Path};
use uuid::Uuid;

/// Bounds. Generous enough for real use, small enough to stop abuse.
pub const MAX_NAME: usize = 256;
pub const MAX_HOST: usize = 253;
pub const MAX_USER: usize = 256;
pub const MAX_PATH: usize = 4096;
pub const MAX_FOLDER_DEPTH: usize = 32;
pub const MAX_SECRET: usize = 8 * 1024;
pub const MAX_STARTUP_COMMAND: usize = 4096;
pub const MAX_THEME_ID: usize = 64;
pub const MAX_JUMP_HOPS: usize = 8;
pub const MAX_FORWARDS: usize = 64;
pub const MAX_BATCH_PATHS: usize = 10_000;
pub const MAX_IMPORT_SELECTION: usize = 100_000;
pub const MAX_INTERACTIVE_ANSWERS: usize = 32;
pub const MAX_PANE_WRITE: usize = 1024 * 1024;
pub const MAX_TERM_COLS: u16 = 1000;
pub const MAX_TERM_ROWS: u16 = 1000;
/// Longest URL `open_external` accepts (bytes).
pub const MAX_URL: usize = 2048;

fn err(field: &str, what: &str) -> AppError {
    AppError::invalid(format!("{field}: {what}"))
}

/// A Rust-minted UUID in canonical hyphenated form. Returns the parsed UUID.
/// Callers must still look the id up and return `notFound` if unknown.
pub fn id(field: &str, s: &str) -> AppResult<Uuid> {
    if s.len() != 36 {
        return Err(err(field, "must be a UUID"));
    }
    let u = Uuid::try_parse(s).map_err(|_| err(field, "must be a UUID"))?;
    if u.is_nil() {
        return Err(err(field, "must be a UUID"));
    }
    Ok(u)
}

/// Like [`id`] but accepts `""` (used by `session_save` to mean "create").
pub fn id_or_empty(field: &str, s: &str) -> AppResult<Option<Uuid>> {
    if s.is_empty() {
        Ok(None)
    } else {
        id(field, s).map(Some)
    }
}

pub fn ids(field: &str, v: &[String], max: usize) -> AppResult<Vec<Uuid>> {
    if v.len() > max {
        return Err(err(field, "too many items"));
    }
    v.iter().map(|s| id(field, s)).collect()
}

/// Text: length in chars within `min..=max`, no control characters.
pub fn text(field: &str, s: &str, min: usize, max: usize) -> AppResult<()> {
    let n = s.chars().count();
    if n < min || n > max {
        return Err(err(field, &format!("length must be {min} to {max}")));
    }
    if s.chars().any(char::is_control) {
        return Err(err(field, "must not contain control characters"));
    }
    Ok(())
}

/// Opaque short token from the frontend (theme ids, import candidate ids):
/// `[A-Za-z0-9._-]`, 1..=max.
pub fn token(field: &str, s: &str, max: usize) -> AppResult<()> {
    if s.is_empty() || s.len() > max {
        return Err(err(field, &format!("length must be 1 to {max}")));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(err(field, "contains invalid characters"));
    }
    Ok(())
}

/// TCP port, 1..=65535 (0 is never valid in a saved config).
pub fn port(field: &str, p: u16) -> AppResult<u16> {
    if p == 0 {
        return Err(err(field, "port must be 1 to 65535"));
    }
    Ok(p)
}

pub fn term_size(cols: u16, rows: u16) -> AppResult<()> {
    if cols == 0 || cols > MAX_TERM_COLS {
        return Err(err("cols", &format!("must be 1 to {MAX_TERM_COLS}")));
    }
    if rows == 0 || rows > MAX_TERM_ROWS {
        return Err(err("rows", &format!("must be 1 to {MAX_TERM_ROWS}")));
    }
    Ok(())
}

/// Host name or IP literal. Allows DNS names (letters, digits, `-`, `.`, `_`),
/// IPv4, and IPv6 with optional brackets and zone id. Rejects a leading `-` so a
/// host can never be read as an option if it ever reaches a child process.
pub fn host(field: &str, s: &str) -> AppResult<()> {
    if s.is_empty() || s.len() > MAX_HOST {
        return Err(err(field, &format!("length must be 1 to {MAX_HOST}")));
    }
    if s.starts_with('-') {
        return Err(err(field, "must not start with '-'"));
    }
    let inner = s
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(s);
    if inner.parse::<std::net::IpAddr>().is_ok() {
        return Ok(());
    }
    if inner.contains(':') {
        // IPv6 with zone id, e.g. fe80::1%eth0
        if let Some((addr, zone)) = inner.split_once('%') {
            if addr.parse::<std::net::Ipv6Addr>().is_ok()
                && !zone.is_empty()
                && zone
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Ok(());
            }
        }
        return Err(err(field, "is not a valid host name or address"));
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && l.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    let trimmed = inner.strip_suffix('.').unwrap_or(inner);
    if trimmed.split('.').all(label_ok) {
        Ok(())
    } else {
        Err(err(field, "is not a valid host name or address"))
    }
}

/// Login name. Permissive because Entra ID / AD names contain `@`, `\` and `.`,
/// but no whitespace or control characters and no leading `-`.
pub fn user(field: &str, s: &str) -> AppResult<()> {
    text(field, s, 1, MAX_USER)?;
    if s.starts_with('-') {
        return Err(err(field, "must not start with '-'"));
    }
    if s.chars().any(char::is_whitespace) {
        return Err(err(field, "must not contain whitespace"));
    }
    Ok(())
}

/// Remote (SFTP) path: non-empty, bounded, no NUL or other control characters.
/// Interpretation (relative, `~`) is the server's business; S11 checks happen on
/// the *local* side.
pub fn remote_path(field: &str, s: &str) -> AppResult<()> {
    if s.is_empty() || s.len() > MAX_PATH {
        return Err(err(field, &format!("length must be 1 to {MAX_PATH} bytes")));
    }
    if s.chars().any(char::is_control) {
        return Err(err(field, "must not contain control characters"));
    }
    Ok(())
}

/// Local filesystem path: absolute, bounded, no NUL/control characters, no `..`
/// components. Callers must additionally check that the path is one the
/// user picked in a native dialog (ipc.md "Files"), or is inside an allowed root.
pub fn local_path(field: &str, s: &str) -> AppResult<()> {
    if s.is_empty() || s.len() > MAX_PATH {
        return Err(err(field, &format!("length must be 1 to {MAX_PATH} bytes")));
    }
    if s.chars().any(char::is_control) {
        return Err(err(field, "must not contain control characters"));
    }
    if termpeek_store::is_network_or_device_path(s) {
        return Err(err(field, "must not be a network share or device path"));
    }
    let p = Path::new(s);
    if !p.is_absolute() {
        return Err(err(field, "must be an absolute path"));
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(err(field, "must not contain '..'"));
    }
    Ok(())
}

/// Key or certificate path as stored in a session. Like [`local_path`] but also
/// allows a leading `~/` (expanded by termpeek-core without a shell, S12).
pub fn key_path(field: &str, s: &str) -> AppResult<()> {
    if termpeek_store::is_network_or_device_path(s) {
        return Err(err(field, "must not be a network share or device path"));
    }
    match s.strip_prefix("~/") {
        Some(rest) => {
            text(field, rest, 1, MAX_PATH)?;
            if Path::new(rest)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err(err(field, "must be a plain path under ~"));
            }
            Ok(())
        }
        None => local_path(field, s),
    }
}

/// Session-tree folder: `"/"`-separated, `""` = root, no empty segments, no `.`
/// or `..` segments, no backslash, bounded depth and segment length.
pub fn folder(field: &str, s: &str) -> AppResult<()> {
    if s.is_empty() {
        return Ok(());
    }
    if s.len() > MAX_PATH {
        return Err(err(field, "too long"));
    }
    let segs: Vec<&str> = s.split('/').collect();
    if segs.len() > MAX_FOLDER_DEPTH {
        return Err(err(field, "too deep"));
    }
    for seg in segs {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\\') {
            return Err(err(field, "invalid folder segment"));
        }
        text(field, seg, 1, MAX_NAME)?;
        if seg.trim() != seg {
            return Err(err(field, "folder segment has leading or trailing spaces"));
        }
    }
    Ok(())
}

/// Inbound secret (password, passphrase, master password): non-empty, bounded.
/// Content is not inspected further and never echoed.
/// Text from outside, made safe to show: no control or direction characters, bounded.
pub fn display(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
        })
        .take(max)
        .collect()
}

pub fn secret(field: &str, s: &str) -> AppResult<()> {
    if s.is_empty() || s.len() > MAX_SECRET {
        return Err(err(
            field,
            &format!("length must be 1 to {MAX_SECRET} bytes"),
        ));
    }
    if s.contains('\0') {
        return Err(err(field, "must not contain NUL"));
    }
    Ok(())
}

/// Parsed `user@host[:port]` from `quick_connect`.
#[derive(Debug, PartialEq, Eq)]
pub struct QuickTarget {
    pub user: String,
    pub host: String,
    pub port: u16,
}

/// Parse `user@host[:port]`. The user part is split at the *last* `@` so UPN
/// style users (`alice@contoso.com@host`) work. IPv6 hosts need brackets when a
/// port is given: `user@[::1]:2222`.
pub fn quick_target(s: &str) -> AppResult<QuickTarget> {
    text("target", s, 3, MAX_USER + MAX_HOST + 8)?;
    let (u, rest) = s
        .rsplit_once('@')
        .ok_or_else(|| err("target", "must be user@host[:port]"))?;
    user("target user", u)?;
    let (h, p) = if let Some(after) = rest.strip_prefix('[') {
        let (h, tail) = after
            .split_once(']')
            .ok_or_else(|| err("target", "unclosed '['"))?;
        match tail {
            "" => (h, None),
            t => (
                h,
                Some(
                    t.strip_prefix(':')
                        .ok_or_else(|| err("target", "must be user@host[:port]"))?,
                ),
            ),
        }
    } else if rest.matches(':').count() == 1 {
        let (h, p) = rest.split_once(':').unwrap_or((rest, ""));
        (h, Some(p))
    } else {
        (rest, None) // bare host or bare IPv6 without port
    };
    host("target host", h)?;
    let port = match p {
        None => 22,
        Some(p) => port(
            "target port",
            p.parse::<u16>()
                .map_err(|_| err("target port", "port must be 1 to 65535"))?,
        )?,
    };
    Ok(QuickTarget {
        user: u.to_string(),
        host: h.to_string(),
        port,
    })
}

pub fn auth(a: &AuthConfig) -> AppResult<()> {
    match a {
        AuthConfig::Agent | AuthConfig::Interactive => Ok(()),
        AuthConfig::Key {
            key_path: kp,
            cert_path,
            credential_id,
        } => {
            key_path("auth.keyPath", kp)?;
            if let Some(c) = cert_path {
                key_path("auth.certPath", c)?;
            }
            if let Some(c) = credential_id {
                id("auth.credentialId", c)?;
            }
            Ok(())
        }
        AuthConfig::Password { credential_id } => {
            if let Some(c) = credential_id {
                id("auth.credentialId", c)?;
            }
            Ok(())
        }
    }
}

/// Loopback bind address: `localhost`, `127.0.0.0/8` or `::1`.
pub fn is_loopback(h: &str) -> bool {
    let inner = h
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .unwrap_or(h);
    inner.eq_ignore_ascii_case("localhost")
        || inner
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Forward definition. A `bind_host` other than loopback needs the explicit
/// per-tunnel `allowNonLoopback` (S8); termpeek-core checks it again on start.
pub fn forward(f: &Forward) -> AppResult<()> {
    id("forward.id", &f.id)?;
    host("forward.bindHost", &f.bind_host)?;
    if !f.allow_non_loopback && !is_loopback(&f.bind_host) {
        return Err(err(
            "forward.bindHost",
            "a non-loopback address needs allowNonLoopback",
        ));
    }
    port("forward.bindPort", f.bind_port)?;
    match f.kind {
        ForwardKind::Local | ForwardKind::Remote => {
            let th = f
                .target_host
                .as_deref()
                .ok_or_else(|| err("forward.targetHost", "required"))?;
            host("forward.targetHost", th)?;
            port(
                "forward.targetPort",
                f.target_port
                    .ok_or_else(|| err("forward.targetPort", "required"))?,
            )?;
        }
        ForwardKind::Dynamic => {
            if f.target_host.is_some() || f.target_port.is_some() {
                return Err(err("forward", "dynamic forwards take no target"));
            }
        }
    }
    Ok(())
}

pub fn session(s: &Session) -> AppResult<Option<Uuid>> {
    let own = id_or_empty("session.id", &s.id)?;
    text("session.name", &s.name, 1, MAX_NAME)?;
    folder("session.folder", &s.folder)?;
    host("session.host", &s.host)?;
    port("session.port", s.port)?;
    user("session.user", &s.user)?;
    auth(&s.auth)?;
    let hops = ids("session.jump", &s.jump, MAX_JUMP_HOPS)?;
    if let Some(own) = own {
        if hops.contains(&own) {
            return Err(err("session.jump", "a session cannot jump through itself"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    if !hops.iter().all(|h| seen.insert(*h)) {
        return Err(err("session.jump", "duplicate hop"));
    }
    if s.forwards.len() > MAX_FORWARDS {
        return Err(err("session.forwards", "too many items"));
    }
    s.forwards.iter().try_for_each(forward)?;
    if let Some(c) = &s.startup_command {
        text("session.startupCommand", c, 0, MAX_STARTUP_COMMAND)?;
    }
    for (field, n) in [("session.icon", &s.icon), ("session.color", &s.color)] {
        if n.as_deref()
            .is_some_and(|n| !termpeek_store::valid_style_name(n))
        {
            return Err(err(field, "invalid name"));
        }
    }
    Ok(own)
}

pub fn settings(s: &Settings) -> AppResult<()> {
    token("settings.theme", &s.theme, MAX_THEME_ID)?;
    token("settings.autoDark", &s.auto_dark, MAX_THEME_ID)?;
    token("settings.autoLight", &s.auto_light, MAX_THEME_ID)?;
    if let Some(t) = &s.terminal_theme {
        token("settings.terminalTheme", t, MAX_THEME_ID)?;
    }
    if s.scrollback > 1_000_000 {
        return Err(err("settings.scrollback", "must be at most 1000000"));
    }
    // Numbers are clamped to the documented ranges by termpeek-store; here
    // only non-numbers are refused.
    let f = &s.fonts;
    for (field, v) in [
        ("settings.fonts.uiSize", f.ui_size),
        ("settings.fonts.terminalSize", f.terminal_size),
        ("settings.fonts.terminalLineHeight", f.terminal_line_height),
        (
            "settings.fonts.terminalLetterSpacing",
            f.terminal_letter_spacing,
        ),
    ] {
        if !v.is_finite() {
            return Err(err(field, "must be a number"));
        }
    }
    for (field, v) in [
        ("settings.fonts.ui", &f.ui),
        ("settings.fonts.terminal", &f.terminal),
    ] {
        if let Some(name) = v {
            font_family(field, name)?;
        }
    }
    if s.keybindings.len() > termpeek_store::MAX_KEYBINDINGS {
        return Err(err("settings.keybindings", "too many items"));
    }
    for (cmd, chord) in &s.keybindings {
        if !termpeek_store::valid_command_id(cmd) {
            return Err(err("settings.keybindings", "invalid command id"));
        }
        if chord
            .as_deref()
            .is_some_and(|c| !termpeek_store::valid_chord(c))
        {
            return Err(err("settings.keybindings", "invalid key chord"));
        }
    }
    Ok(())
}

/// Font family name applied as a CSS `font-family` value: letters, digits,
/// single spaces and hyphens, bounded (see `termpeek_store::valid_font_family`).
pub fn font_family(field: &str, s: &str) -> AppResult<()> {
    if termpeek_store::valid_font_family(s) {
        Ok(())
    } else {
        Err(err(
            field,
            "must be 1 to 64 letters, digits, spaces or hyphens",
        ))
    }
}

/// `open_external`: only absolute `http:` / `https:` URLs with a host, no
/// credentials, bounded length. Returns the parsed URL; the caller opens its
/// serialised form (never the raw input).
pub fn external_url(s: &str) -> AppResult<url::Url> {
    if s.is_empty() || s.len() > MAX_URL {
        return Err(err("url", &format!("length must be 1 to {MAX_URL} bytes")));
    }
    if s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(err("url", "must not contain spaces or control characters"));
    }
    let u = url::Url::parse(s).map_err(|_| err("url", "is not a valid URL"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(err("url", "only http and https links can be opened"));
    }
    if u.host_str().is_none_or(str::is_empty) {
        return Err(err("url", "must have a host"));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err(err("url", "must not contain a user name or password"));
    }
    if u.as_str().len() > MAX_URL {
        return Err(err("url", "is too long"));
    }
    Ok(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::error::ErrorCode;
    use crate::ipc::types::*;

    const U1: &str = "6f1c2a8e-0d3b-4b8e-9a51-2f7c1d9e4a10";
    const U2: &str = "a3e1b2c4-5d6f-4a7b-8c9d-0e1f2a3b4c5d";

    fn invalid<T: std::fmt::Debug>(r: AppResult<T>) -> bool {
        matches!(
            r,
            Err(AppError {
                code: ErrorCode::InvalidInput,
                ..
            })
        )
    }

    #[test]
    fn ids() {
        assert!(id("x", U1).is_ok());
        assert!(id("x", &U1.to_uppercase()).is_ok());
        assert!(invalid(id("x", "")));
        assert!(invalid(id("x", "not-a-uuid")));
        assert!(invalid(id("x", "6f1c2a8e0d3b4b8e9a512f7c1d9e4a10"))); // simple form
        assert!(invalid(id("x", "00000000-0000-0000-0000-000000000000")));
        assert!(invalid(id("x", "{6f1c2a8e-0d3b-4b8e-9a51-2f7c1d9e4a1}")));
        assert_eq!(id_or_empty("x", "").unwrap(), None);
        assert!(id_or_empty("x", U1).unwrap().is_some());
        assert!(invalid(super::ids("x", &vec![U1.to_string(); 3], 2)));
    }

    #[test]
    fn error_does_not_echo_value() {
        let e = id("sessionId", "SECRET-ish value").unwrap_err();
        assert!(!e.message.contains("SECRET"));
        let e = host("host", "evil host;rm -rf").unwrap_err();
        assert!(!e.message.contains("rm"));
    }

    #[test]
    fn text_bounds() {
        assert!(text("n", "abc", 1, 3).is_ok());
        assert!(invalid(text("n", "", 1, 3)));
        assert!(invalid(text("n", "abcd", 1, 3)));
        assert!(text("n", "ééé", 1, 3).is_ok()); // chars, not bytes
        assert!(invalid(text("n", "a\nb", 1, 10)));
        assert!(invalid(text("n", "a\u{1b}[31m", 1, 10)));
    }

    #[test]
    fn ports_and_sizes() {
        assert!(invalid(port("p", 0)));
        assert_eq!(port("p", 1).unwrap(), 1);
        assert_eq!(port("p", 65535).unwrap(), 65535);
        assert!(term_size(80, 24).is_ok());
        assert!(invalid(term_size(0, 24)));
        assert!(invalid(term_size(80, 0)));
        assert!(invalid(term_size(1001, 24)));
    }

    #[test]
    fn hosts() {
        for ok in [
            "example.com",
            "app-prod-01",
            "10.2.0.14",
            "::1",
            "[::1]",
            "fe80::1%eth0",
            "my_host.local",
            "fqdn.example.",
        ] {
            assert!(host("h", ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-oProxyCommand=x",
            "a b",
            "a..b",
            "host;id",
            "host/x",
            "[::1",
            "::1%",
            "a:b",
            &"a".repeat(64),
            &format!("{}.com", "a.".repeat(130)),
        ] {
            assert!(invalid(host("h", bad)), "{bad}");
        }
    }

    #[test]
    fn users() {
        assert!(user("u", "deploy").is_ok());
        assert!(user("u", "alice@contoso.com").is_ok());
        assert!(user("u", "CORP\\alice").is_ok());
        assert!(invalid(user("u", "")));
        assert!(invalid(user("u", "-l")));
        assert!(invalid(user("u", "a b")));
        assert!(invalid(user("u", "a\tb")));
    }

    #[test]
    fn paths() {
        assert!(remote_path("p", "/srv/www").is_ok());
        assert!(remote_path("p", ".").is_ok());
        assert!(invalid(remote_path("p", "")));
        assert!(invalid(remote_path("p", "/a\0b")));
        assert!(invalid(remote_path("p", &"a".repeat(MAX_PATH + 1))));

        #[cfg(unix)]
        {
            assert!(local_path("p", "/home/me/file.txt").is_ok());
            assert!(invalid(local_path("p", "relative/file")));
            assert!(invalid(local_path("p", "/home/me/../../etc/passwd")));
            assert!(invalid(local_path("p", "/a\0b")));
            assert!(key_path("k", "/home/me/.ssh/id_ed25519").is_ok());
        }
        #[cfg(windows)]
        {
            assert!(local_path("p", r"C:\Users\me\file.txt").is_ok());
            assert!(invalid(local_path("p", r"C:\Users\..\Windows")));
            assert!(invalid(local_path("p", r"relative\file")));
        }
        assert!(key_path("k", "~/.ssh/id_ed25519").is_ok());
        assert!(invalid(key_path("k", "~/../etc/shadow")));
        assert!(invalid(key_path("k", "~/")));
        assert!(invalid(key_path("k", "~root/.ssh/id")));
    }

    #[test]
    fn unc_and_device_paths_rejected_on_every_os() {
        for bad in [
            r"\\attacker\s\id_rsa",
            r"\\?\UNC\attacker\s\id_rsa",
            r"\\.\pipe\x",
            "//attacker/s/id_rsa",
        ] {
            assert!(invalid(key_path("k", bad)), "{bad}");
            assert!(invalid(local_path("p", bad)), "{bad}");
        }
    }

    #[test]
    fn folders() {
        assert!(folder("f", "").is_ok());
        assert!(folder("f", "Production").is_ok());
        assert!(folder("f", "Production/EU West").is_ok());
        for bad in [
            "/", "/a", "a/", "a//b", "a/../b", "..", ".", "a\\b", " a", "a/b\n",
        ] {
            assert!(invalid(folder("f", bad)), "{bad:?}");
        }
        let deep = vec!["x"; MAX_FOLDER_DEPTH + 1].join("/");
        assert!(invalid(folder("f", &deep)));
    }

    #[test]
    fn secrets() {
        assert!(secret("s", "hunter2").is_ok());
        assert!(invalid(secret("s", "")));
        assert!(invalid(secret("s", "a\0")));
        assert!(invalid(secret("s", &"a".repeat(MAX_SECRET + 1))));
    }

    #[test]
    fn tokens() {
        assert!(token("t", "classic-dark", 64).is_ok());
        assert!(token("t", "auto", 64).is_ok());
        assert!(invalid(token("t", "", 64)));
        assert!(invalid(token("t", "../x", 64)));
        assert!(invalid(token("t", "a b", 64)));
    }

    #[test]
    fn quick_targets() {
        assert_eq!(
            quick_target("deploy@10.0.0.1").unwrap(),
            QuickTarget {
                user: "deploy".into(),
                host: "10.0.0.1".into(),
                port: 22
            }
        );
        assert_eq!(quick_target("me@host:2222").unwrap().port, 2222);
        let t = quick_target("alice@contoso.com@jump.example.com:2200").unwrap();
        assert_eq!(t.user, "alice@contoso.com");
        assert_eq!(t.host, "jump.example.com");
        assert_eq!(t.port, 2200);
        let t = quick_target("me@[::1]:2222").unwrap();
        assert_eq!((t.host.as_str(), t.port), ("::1", 2222));
        assert_eq!(quick_target("me@::1").unwrap().port, 22);
        for bad in [
            "host",
            "@host",
            "me@",
            "me@host:0",
            "me@host:99999",
            "me@host:",
            "me@[::1",
            "me@[::1]x",
            "-oProxyCommand=x@host",
            "me@-host",
            "me@host name",
        ] {
            assert!(invalid(quick_target(bad)), "{bad}");
        }
    }

    fn base_session() -> Session {
        Session {
            id: String::new(),
            name: "s".into(),
            folder: "".into(),
            host: "h".into(),
            port: 22,
            user: "u".into(),
            auth: AuthConfig::Agent,
            jump: vec![],
            forwards: vec![],
            env: None,
            follow_cwd: true,
            x11: false,
            agent_forward: false,
            legacy_algos: false,
            startup_command: None,
            icon: None,
            color: None,
        }
    }

    #[test]
    fn sessions() {
        assert_eq!(session(&base_session()).unwrap(), None);
        let mut s = base_session();
        s.id = U1.into();
        s.jump = vec![U1.into()];
        assert!(invalid(session(&s)));
        s.jump = vec![U2.into(), U2.into()];
        assert!(invalid(session(&s)));
        s.jump = vec![U2.into()];
        assert!(session(&s).unwrap().is_some());
        s.port = 0;
        assert!(invalid(session(&s)));
        let mut s = base_session();
        s.auth = AuthConfig::Key {
            key_path: "relative".into(),
            cert_path: None,
            credential_id: None,
        };
        assert!(invalid(session(&s)));
        let mut s = base_session();
        s.auth = AuthConfig::Password {
            credential_id: Some("nope".into()),
        };
        assert!(invalid(session(&s)));
    }

    #[test]
    fn forwards() {
        let mut f = Forward {
            id: U1.into(),
            kind: ForwardKind::Local,
            bind_host: "127.0.0.1".into(),
            bind_port: 8080,
            target_host: Some("db".into()),
            target_port: Some(5432),
            auto_start: false,
            allow_non_loopback: false,
        };
        assert!(forward(&f).is_ok());
        // S8: non-loopback binds need the explicit flag.
        for h in ["0.0.0.0", "192.168.1.5", "::", "example.com"] {
            f.bind_host = h.into();
            assert!(invalid(forward(&f)), "{h}");
            f.allow_non_loopback = true;
            assert!(forward(&f).is_ok(), "{h}");
            f.allow_non_loopback = false;
        }
        for h in [
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
            "localhost",
            "LOCALHOST",
        ] {
            f.bind_host = h.into();
            assert!(forward(&f).is_ok(), "{h}");
        }
        f.bind_host = "127.0.0.1".into();
        f.target_port = None;
        assert!(invalid(forward(&f)));
        f.kind = ForwardKind::Dynamic;
        assert!(invalid(forward(&f))); // still has target_host
        f.target_host = None;
        assert!(forward(&f).is_ok());
        f.bind_port = 0;
        assert!(invalid(forward(&f)));
    }

    fn base_settings() -> Settings {
        Settings {
            layout: Layout::Editor,
            theme: "auto".into(),
            auto_dark: "d".into(),
            auto_light: "l".into(),
            terminal_theme: None,
            fonts: FontSettings {
                ui: None,
                terminal: None,
                ui_size: 13.0,
                terminal_size: 14.0,
                terminal_line_height: 1.2,
                terminal_letter_spacing: 0.0,
                ligatures: false,
                bold_is_bright: false,
            },
            cursor: CursorSettings {
                style: CursorStyle::Bar,
                blink: true,
            },
            scrollback: 10_000,
            copy_on_select: false,
            right_click_paste: false,
            keybindings: Default::default(),
            ..Settings::from(termpeek_store::Settings::default())
        }
    }

    #[test]
    fn settings_bounds() {
        assert!(settings(&base_settings()).is_ok());
        let mut s = base_settings();
        s.terminal_theme = Some("../../x".into());
        assert!(invalid(settings(&s)));
        let mut s = base_settings();
        s.fonts.terminal = Some("Fira Code\"; } * { x".into());
        assert!(invalid(settings(&s)));
        let mut s = base_settings();
        s.fonts.ui = Some("Inter".into());
        s.fonts.terminal = Some("JetBrains Mono".into());
        s.fonts.terminal_size = 500.0; // clamped by the store, not refused
        assert!(settings(&s).is_ok());
        s.fonts.terminal_line_height = f64::NAN;
        assert!(invalid(settings(&s)));
        let mut s = base_settings();
        s.keybindings
            .insert("pane.splitRight".into(), Some("Ctrl+Shift+D".into()));
        s.keybindings.insert("tab.close".into(), None);
        assert!(settings(&s).is_ok());
        s.keybindings
            .insert("tab.next".into(), Some("Ctrl+ArrowLeft".into()));
        assert!(invalid(settings(&s)));
        let mut s = base_settings();
        s.keybindings.insert("<script>".into(), None);
        assert!(invalid(settings(&s)));
        let mut s = base_settings();
        for i in 0..=termpeek_store::MAX_KEYBINDINGS {
            s.keybindings.insert(format!("c.x{i}"), None);
        }
        assert!(invalid(settings(&s)));
    }

    #[test]
    fn external_urls() {
        for ok in [
            "https://example.com",
            "http://example.com/a?b=c#d",
            "https://例え.jp/パス",
            "https://[::1]:8443/x",
        ] {
            assert!(external_url(ok).is_ok(), "{ok}");
        }
        assert_eq!(
            external_url("HTTPS://Example.COM/a b".replace(' ', "%20").as_str())
                .unwrap()
                .as_str(),
            "https://example.com/a%20b"
        );
        for bad in [
            "",
            "file:///etc/passwd",
            "file://host/share",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:x",
            "ftp://example.com",
            "smb://server/share",
            "ssh://host",
            "mailto:a@b.c",
            "about:blank",
            "/relative/path",
            "example.com",
            "https://",
            "https://user:pw@example.com",
            "https://exa mple.com",
            "https://example.com/\n",
            " https://example.com",
            "\u{1}https://example.com",
        ] {
            assert!(invalid(external_url(bad)), "{bad:?}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL));
        assert!(invalid(external_url(&long)));
    }
}
