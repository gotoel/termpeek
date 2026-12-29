//! MobaXterm `MobaXterm.ini` / `.mxtsessions` parser.
//!
//! Table-driven and tolerant: unknown trailing fields are ignored, unknown session types
//! are reported ("not imported: <type>") instead of dropped, and hard limits bound the
//! work on untrusted input (S12). Nothing is executed and no path is expanded except
//! through the caller-supplied resolver.
//!
//! Format references and the confirmed-vs-unverified field map live in `FORMAT.md`.

use crate::error::{ImportError, Limits, Result};
use crate::text::{decode_bytes, decode_escapes, expand_placeholders, PlaceholderResolver};
use crate::types::{Gateway, ImportPreview, ImportedSession, SessionKind};

/// Group-1 field indices for an SSH session (MobaXterm type 0).
///
/// Confirmed against the `sessionator` parser/exporter source and a community gist (see
/// FORMAT.md). Indices beyond those we read are intentionally ignored.
mod ssh {
    pub const TYPE: usize = 0;
    pub const HOST: usize = 1;
    pub const PORT: usize = 2;
    pub const USER: usize = 3;
    pub const X11: usize = 5;
    pub const COMMAND: usize = 7;
    pub const GW_HOSTS: usize = 8;
    pub const GW_PORTS: usize = 9;
    pub const GW_USERS: usize = 10;
    pub const PRIVATE_KEY: usize = 14;
    pub const GW_KEYS: usize = 15;
    pub const AGENT_FORWARD: usize = 34;
    pub const PRIVATE_KEY_CERT: usize = 35;
}

/// Group-1 field indices for an SFTP session (MobaXterm type 7). Confirmed against
/// `sessionator`. SFTP has no gateway or X11 fields in this layout.
mod sftp {
    pub const HOST: usize = 1;
    pub const PORT: usize = 2;
    pub const USER: usize = 3;
    pub const PRIVATE_KEY: usize = 9;
}

/// MobaXterm "ENABLED" sentinel for boolean fields.
const ENABLED: &str = "-1";

/// Map a MobaXterm session-type number (group-1 field 0) to a kind.
fn kind_for_type(type_num: &str) -> SessionKind {
    match type_num {
        "0" => SessionKind::Ssh,
        "7" => SessionKind::Sftp,
        "4" => SessionKind::Unsupported("RDP".into()),
        "5" => SessionKind::Unsupported("VNC".into()),
        "11" => SessionKind::Unsupported("Browser".into()),
        other => SessionKind::Unsupported(format!("type {other}")),
    }
}

/// Parse MobaXterm file bytes into a preview.
///
/// `resolver` expands path placeholders (`_ProfileDir_`, ...); pass `None` to leave them.
pub fn parse_bytes(
    bytes: &[u8],
    limits: &Limits,
    resolver: Option<PlaceholderResolver<'_>>,
) -> Result<ImportPreview> {
    if bytes.len() > limits.max_file_size {
        return Err(ImportError::FileTooLarge);
    }
    let decoded = decode_bytes(bytes);
    let mut preview = ImportPreview::default();
    if let Some(note) = decoded.note {
        preview.warnings.push(note);
    }

    let mut saw_bookmarks = false;
    let mut cur_folder: Option<String> = None; // Some(path) while inside a Bookmarks section
                                               // Which non-Bookmarks section we are in, for [Credentials] and [Passwords].
    let mut cur_other = Other::None;
    // Saved credentials: name -> user name (the password part stays encrypted, unread).
    let mut credentials: std::collections::HashMap<String, String> = Default::default();
    let mut ids = IdMaker::default();

    for raw_line in decoded.text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.len() > limits.max_line_len {
            return Err(ImportError::LineTooLong);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }

        // Section header?
        if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            cur_folder = if is_bookmarks_section(name) {
                saw_bookmarks = true;
                // SubRep (the folder path) arrives on a later line; start at "".
                Some(String::new())
            } else {
                None
            };
            cur_other = match name {
                "Credentials" => Other::Credentials,
                "Passwords" => Other::Passwords,
                _ => Other::None,
            };
            continue;
        }

        let Some(folder) = cur_folder.as_mut() else {
            // `[Credentials]`: `name=user:encrypted`. `[Passwords]`: `key=encrypted`.
            if let Some((k, v)) = line.split_once('=') {
                match cur_other {
                    Other::Credentials if credentials.len() < limits.max_sessions => {
                        let (user, enc) = v.split_once(':').unwrap_or((v, ""));
                        if user.len() > limits.max_field_len {
                            return Err(ImportError::FieldTooLong);
                        }
                        credentials.insert(k.trim().to_string(), user.trim().to_string());
                        if !enc.trim().is_empty() {
                            preview.saved_passwords += 1;
                        }
                    }
                    Other::Passwords if !v.trim().is_empty() => preview.saved_passwords += 1,
                    _ => {}
                }
            }
            continue; // other key/value outside a Bookmarks section: ignore.
        };

        // key=value
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim();
        let value = &line[eq + 1..];

        match key {
            "SubRep" => {
                // Folder path, backslash-separated; normalise to '/'. Empty = root.
                *folder = value
                    .trim()
                    .replace('\\', "/")
                    .trim_matches('/')
                    .to_string();
            }
            "ImgNum" => { /* folder icon; not needed */ }
            _ => {
                if preview.sessions.len() >= limits.max_sessions {
                    return Err(ImportError::TooManySessions);
                }
                let folder_path = folder.clone();
                let session =
                    parse_session_line(key, value, &folder_path, limits, resolver, &mut ids)?;
                preview.sessions.push(session);
            }
        }
    }

    if !saw_bookmarks {
        return Err(ImportError::NotRecognized("MobaXterm"));
    }
    for s in &mut preview.sessions {
        resolve_credential(s, &credentials);
    }

    preview.build_tree();
    Ok(preview)
}

#[derive(Clone, Copy)]
enum Other {
    None,
    Credentials,
    Passwords,
}

/// A user field of `[name]` names a saved credential: take its user name. Credentials
/// can appear after the bookmarks in the file, so this runs once everything is read.
fn resolve_credential(
    s: &mut ImportedSession,
    credentials: &std::collections::HashMap<String, String>,
) {
    let reference = |u: &str| {
        u.strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .map(str::to_string)
    };
    if let Some(name) = reference(&s.user) {
        match credentials.get(&name) {
            Some(user) => s.user = user.clone(),
            None => {
                s.user.clear();
                s.warnings.push(format!(
                    "saved credential \"{name}\" is not in this file; no user name"
                ));
            }
        }
        s.credential = Some(name);
    }
    for gw in s.gateway_chain.iter_mut().chain(s.gateway.iter_mut()) {
        if let Some(name) = reference(&gw.user) {
            gw.user = credentials.get(&name).cloned().unwrap_or_default();
        }
    }
}

/// True for `[Bookmarks]` and `[Bookmarks_N]`.
fn is_bookmarks_section(name: &str) -> bool {
    name == "Bookmarks"
        || name
            .strip_prefix("Bookmarks_")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Parse one `name=value` session line.
fn parse_session_line(
    name: &str,
    value: &str,
    folder: &str,
    limits: &Limits,
    resolver: Option<PlaceholderResolver<'_>>,
    ids: &mut IdMaker,
) -> Result<ImportedSession> {
    let source_id = ids.make(folder, name);

    // The value is '#'-separated: <reconnect> # <icon> # <group1> # <terminal> # ...
    // We need group1 (index 2). Be tolerant of short/truncated lines.
    let groups: Vec<&str> = value.split('#').collect();
    let group1 = groups.get(2).copied();

    let Some(group1) = group1 else {
        let mut s = ImportedSession::new(
            source_id,
            name.to_string(),
            folder.to_string(),
            SessionKind::Unsupported("unparsable".into()),
        );
        s.warnings
            .push("line is truncated; no session fields found".into());
        return Ok(s);
    };

    let fields: Vec<&str> = group1.split('%').collect();
    let type_num = fields.first().copied().unwrap_or("");
    let kind = kind_for_type(type_num);

    let mut s = ImportedSession::new(
        source_id,
        name.to_string(),
        folder.to_string(),
        kind.clone(),
    );

    // Enforce field-length limit on the fields we actually read.
    for f in &fields {
        if f.len() > limits.max_field_len {
            return Err(ImportError::FieldTooLong);
        }
    }

    match kind {
        SessionKind::Ssh => fill_ssh(&mut s, &fields, resolver),
        SessionKind::Sftp => fill_sftp(&mut s, &fields, resolver),
        SessionKind::Unsupported(ref name) => {
            // Keep host if it is where SSH-family types put it, but do not trust deeper
            // fields for an unverified layout.
            if let Some(h) = get(&fields, 1) {
                s.host = h.to_string();
            }
            s.warnings.push(format!("not imported: {name}"));
        }
    }
    Ok(s)
}

/// Same limit as ProxyJump in ssh_config import and `MAX_JUMP_HOPS` in the IPC layer.
const MAX_GATEWAY_HOPS: usize = crate::ssh_config::MAX_PROXY_JUMP_HOPS;

fn fill_ssh(s: &mut ImportedSession, fields: &[&str], resolver: Option<PlaceholderResolver<'_>>) {
    debug_assert_eq!(get(fields, ssh::TYPE), Some("0"));
    s.host = get(fields, ssh::HOST).unwrap_or("").to_string();
    s.port = parse_port(get(fields, ssh::PORT), s);
    s.user = get(fields, ssh::USER).unwrap_or("").to_string();
    s.x11 = get(fields, ssh::X11) == Some(ENABLED);
    s.agent_forward = get(fields, ssh::AGENT_FORWARD) == Some(ENABLED);

    if let Some(cmd) = get(fields, ssh::COMMAND).filter(|c| !c.is_empty()) {
        s.startup_command = Some(decode_escapes(cmd));
    }
    if let Some(key) = get(fields, ssh::PRIVATE_KEY).filter(|k| !k.is_empty()) {
        s.private_key_path = Some(resolve_path(key, resolver, s));
    }
    if let Some(cert) = get(fields, ssh::PRIVATE_KEY_CERT).filter(|c| !c.is_empty()) {
        s.certificate_path = Some(resolve_path(cert, resolver, s));
    }

    // Gateway lists are '__PIPE__'-separated, one entry per hop, first hop first.
    let gw_hosts = split_pipe(get(fields, ssh::GW_HOSTS));
    if gw_hosts.is_empty() {
        return;
    }
    if gw_hosts.len() > MAX_GATEWAY_HOPS {
        // A truncated chain would reach a different network than the user intended.
        s.warnings.push(format!(
            "session has more than {MAX_GATEWAY_HOPS} gateways; they were not imported"
        ));
        return;
    }
    if gw_hosts.iter().any(|h| h.is_empty()) {
        s.warnings
            .push("a gateway has an empty host; gateways were not imported".into());
        return;
    }
    let gw_ports = split_pipe(get(fields, ssh::GW_PORTS));
    let gw_users = split_pipe(get(fields, ssh::GW_USERS));
    let gw_keys = split_pipe(get(fields, ssh::GW_KEYS));
    let mut chain = Vec::with_capacity(gw_hosts.len());
    for (i, host) in gw_hosts.iter().enumerate() {
        let port = gw_ports
            .get(i)
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|&p| p != 0)
            .unwrap_or(22);
        let private_key_path = gw_keys
            .get(i)
            .filter(|k| !k.is_empty())
            .map(|k| resolve_path(k, resolver, s));
        chain.push(Gateway {
            host: (*host).to_string(),
            port,
            user: gw_users.get(i).map(|u| u.to_string()).unwrap_or_default(),
            private_key_path,
        });
    }
    s.gateway = chain.first().cloned();
    s.gateway_chain = chain;
}

fn fill_sftp(s: &mut ImportedSession, fields: &[&str], resolver: Option<PlaceholderResolver<'_>>) {
    s.host = get(fields, sftp::HOST).unwrap_or("").to_string();
    s.port = parse_port(get(fields, sftp::PORT), s);
    s.user = get(fields, sftp::USER).unwrap_or("").to_string();
    if let Some(key) = get(fields, sftp::PRIVATE_KEY).filter(|k| !k.is_empty()) {
        s.private_key_path = Some(resolve_path(key, resolver, s));
    }
}

fn get<'a>(fields: &[&'a str], idx: usize) -> Option<&'a str> {
    fields.get(idx).copied()
}

fn parse_port(raw: Option<&str>, s: &mut ImportedSession) -> u16 {
    match raw {
        Some(p) if !p.is_empty() => match p.parse::<u16>() {
            Ok(0) | Err(_) => {
                s.warnings
                    .push(format!("invalid port {p:?}; defaulted to 22"));
                22
            }
            Ok(v) => v,
        },
        _ => 22,
    }
}

/// Expand placeholders in a path; `~`/env are never touched. Emits a per-session warning
/// for any unresolved placeholder.
fn resolve_path(
    raw: &str,
    resolver: Option<PlaceholderResolver<'_>>,
    s: &mut ImportedSession,
) -> String {
    let mut unresolved: Vec<String> = Vec::new();
    let out = expand_placeholders(raw, resolver, |name| unresolved.push(name.to_string()));
    for name in unresolved {
        s.warnings
            .push(format!("path placeholder _{name}_ was left unexpanded"));
    }
    out
}

/// Split a MobaXterm multi-value field on `__PIPE__`. Empty input yields an empty vec.
fn split_pipe(raw: Option<&str>) -> Vec<&str> {
    match raw.filter(|r| !r.is_empty()) {
        Some(r) => r.split("__PIPE__").collect(),
        None => Vec::new(),
    }
}

/// Deterministic, collision-stable id generator for sessions.
#[derive(Default)]
struct IdMaker {
    seen: std::collections::HashSet<String>,
}

impl IdMaker {
    fn make(&mut self, folder: &str, name: &str) -> String {
        let h = fnv1a(folder, name);
        let base = format!("moba-{h:016x}");
        if self.seen.insert(base.clone()) {
            return base;
        }
        // Extremely unlikely (identical folder+name): disambiguate deterministically.
        // Bounded by max_sessions upstream, so this loop always terminates with a return.
        for n in 2u64.. {
            let cand = format!("{base}-{n}");
            if self.seen.insert(cand.clone()) {
                return cand;
            }
        }
        // Range `2u64..` is effectively unbounded for our session counts; fall back to a
        // length-based suffix instead of panicking if it were ever exhausted.
        format!("{base}-{}", self.seen.len())
    }
}

/// FNV-1a 64-bit over `folder \x1f name`. Stable across runs and platforms.
fn fnv1a(folder: &str, name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let feed = |hash: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *hash ^= b as u64;
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(&mut hash, folder.as_bytes());
    feed(&mut hash, &[0x1f]);
    feed(&mut hash, name.as_bytes());
    hash
}
