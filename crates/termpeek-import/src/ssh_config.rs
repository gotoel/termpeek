//! OpenSSH `~/.ssh/config` importer.
//!
//! Turns `Host` blocks into sessions. It never evaluates `Match exec` or any command, and
//! never follows `Include` directives (S12): includes are only noted. Wildcard `Host`
//! patterns are skipped with a warning.

use crate::error::{ImportError, Limits, Result};
use crate::text::decode_bytes;
use crate::types::{Gateway, ImportPreview, ImportedSession, SessionKind};

/// Most ProxyJump hops imported for one host (matches the app's jump-list limit).
pub const MAX_PROXY_JUMP_HOPS: usize = 8;

/// Accumulated options for the current `Host` block(s).
#[derive(Default, Clone)]
struct Block {
    patterns: Vec<String>,
    hostname: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    identity_file: Option<String>,
    certificate_file: Option<String>,
    proxy_jump: Option<String>,
    forward_agent: bool,
    forward_x11: bool,
    /// Non-session options we recognise but do not model; listed as warnings.
    extra_notes: Vec<String>,
    port_warning: Option<String>,
}

/// Parse an OpenSSH config file into a preview. Each non-wildcard `Host` alias becomes one
/// session. `~` and environment variables in paths are left verbatim (S12).
pub fn parse_bytes(bytes: &[u8], limits: &Limits) -> Result<ImportPreview> {
    if bytes.len() > limits.max_file_size {
        return Err(ImportError::FileTooLarge);
    }
    let decoded = decode_bytes(bytes);
    let mut preview = ImportPreview::default();

    let mut blocks: Vec<Block> = Vec::new();
    let mut cur: Option<Block> = None;
    let mut in_match = false; // inside a Match block: ignore its options, never evaluate

    for raw_line in decoded.text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.len() > limits.max_line_len {
            return Err(ImportError::LineTooLong);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (keyword, rest) = split_keyword(trimmed);
        let kw = keyword.to_ascii_lowercase();

        match kw.as_str() {
            "host" => {
                in_match = false;
                if let Some(b) = cur.take() {
                    blocks.push(b);
                }
                let patterns: Vec<String> = tokenize(rest);
                cur = Some(Block {
                    patterns,
                    ..Default::default()
                });
            }
            "match" => {
                // Never evaluate Match (especially `Match exec`). End the current block.
                in_match = true;
                if let Some(b) = cur.take() {
                    blocks.push(b);
                }
                if rest
                    .split_whitespace()
                    .next()
                    .map(|t| t.eq_ignore_ascii_case("exec"))
                    == Some(true)
                {
                    preview
                        .warnings
                        .push("a `Match exec` block was ignored and not executed".into());
                } else {
                    preview.warnings.push("a `Match` block was ignored".into());
                }
            }
            "include" => {
                preview
                    .warnings
                    .push("an `Include` directive was not followed".into());
            }
            _ => {
                if in_match {
                    continue;
                }
                let Some(b) = cur.as_mut() else { continue }; // global options before any Host
                apply_option(b, &kw, rest);
            }
        }
    }
    if let Some(b) = cur.take() {
        blocks.push(b);
    }

    let mut count = 0usize;
    for b in &blocks {
        for pat in &b.patterns {
            if pat == "*" || pat.contains(['*', '?']) || pat.starts_with('!') {
                preview
                    .warnings
                    .push(format!("skipped wildcard Host pattern {pat:?}"));
                continue;
            }
            if count >= limits.max_sessions {
                return Err(ImportError::TooManySessions);
            }
            count += 1;
            preview.sessions.push(block_to_session(b, pat));
        }
    }

    if blocks.is_empty() {
        return Err(ImportError::NotRecognized("ssh config"));
    }

    preview.build_tree();
    Ok(preview)
}

fn apply_option(b: &mut Block, kw: &str, rest: &str) {
    let val = rest.trim();
    match kw {
        "hostname" => b.hostname = Some(val.to_string()),
        "port" => match val.parse::<u16>() {
            Ok(p) if p != 0 => b.port = Some(p),
            _ => b.port_warning = Some(format!("invalid Port {val:?}; defaulted to 22")),
        },
        "user" => b.user = Some(val.to_string()),
        "identityfile" => {
            // First IdentityFile wins (OpenSSH tries them in order; we import one).
            if b.identity_file.is_none() {
                b.identity_file = tokenize(val).into_iter().next();
            }
        }
        "certificatefile" => b.certificate_file = tokenize(val).into_iter().next(),
        "proxyjump" => b.proxy_jump = Some(val.to_string()),
        "forwardagent" => b.forward_agent = is_yes(val),
        "forwardx11" | "forwardx11trusted" => {
            if is_yes(val) {
                b.forward_x11 = true;
            }
        }
        "localforward" => b
            .extra_notes
            .push(format!("LocalForward not imported: {val}")),
        "remoteforward" => b
            .extra_notes
            .push(format!("RemoteForward not imported: {val}")),
        "dynamicforward" => b
            .extra_notes
            .push(format!("DynamicForward not imported: {val}")),
        _ => {} // other options ignored
    }
}

fn block_to_session(b: &Block, pattern: &str) -> ImportedSession {
    let source_id = format!("sshcfg-{pattern}");
    let mut s = ImportedSession::new(
        source_id,
        pattern.to_string(),
        String::new(),
        SessionKind::Ssh,
    );
    s.host = b.hostname.clone().unwrap_or_else(|| pattern.to_string());
    s.port = b.port.unwrap_or(22);
    s.user = b.user.clone().unwrap_or_default();
    s.private_key_path = b.identity_file.clone();
    s.certificate_path = b.certificate_file.clone();
    s.x11 = b.forward_x11;
    s.agent_forward = b.forward_agent;

    if let Some(pw) = &b.port_warning {
        s.warnings.push(pw.clone());
    }
    for note in &b.extra_notes {
        s.warnings.push(note.clone());
    }

    if let Some(pj) = &b.proxy_jump {
        if pj.eq_ignore_ascii_case("none") {
            // explicit "no proxy"
        } else {
            let hops: Vec<Gateway> = pj
                .split(',')
                .map(|h| h.trim())
                .filter(|h| !h.is_empty())
                .take(MAX_PROXY_JUMP_HOPS + 1)
                .map(parse_hop)
                .collect();
            if hops.len() > MAX_PROXY_JUMP_HOPS {
                s.warnings.push(format!(
                    "ProxyJump has more than {MAX_PROXY_JUMP_HOPS} hops; it was not imported"
                ));
            } else if hops.iter().any(|g| g.host.is_empty()) {
                s.warnings
                    .push("ProxyJump has an empty host; it was not imported".into());
            } else {
                s.gateway = hops.first().cloned();
                s.gateway_chain = hops;
            }
        }
    }
    s
}

/// Parse a `[user@]host[:port]` ProxyJump hop (IPv6 hosts in brackets: `[::1]:22`).
fn parse_hop(hop: &str) -> Gateway {
    let (user, hostport) = match hop.rsplit_once('@') {
        Some((u, hp)) => (u.to_string(), hp),
        None => (String::new(), hop),
    };
    let port_of = |p: &str| p.parse::<u16>().ok().filter(|&p| p != 0).unwrap_or(22);
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        match rest.split_once(']') {
            Some((h, tail)) => (h.to_string(), tail.strip_prefix(':').map_or(22, port_of)),
            None => (rest.to_string(), 22),
        }
    } else if hostport.matches(':').count() > 1 {
        // Bare IPv6 literal without a port.
        (hostport.to_string(), 22)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), port_of(p)),
            None => (hostport.to_string(), 22),
        }
    };
    Gateway {
        host,
        port,
        user,
        private_key_path: None,
    }
}

fn is_yes(val: &str) -> bool {
    matches!(val.to_ascii_lowercase().as_str(), "yes" | "true" | "on")
}

/// Split a config line into (keyword, rest). OpenSSH allows `Key value` or `Key=value`.
fn split_keyword(line: &str) -> (&str, &str) {
    let line = line.trim();
    if let Some(eq) = line.find('=') {
        // Only treat '=' as separator if it comes before any whitespace.
        let ws = line.find(char::is_whitespace).unwrap_or(line.len());
        if eq < ws {
            return (line[..eq].trim(), line[eq + 1..].trim());
        }
    }
    match line.find(char::is_whitespace) {
        Some(i) => (&line[..i], line[i..].trim()),
        None => (line, ""),
    }
}

/// Tokenize a value, honouring double quotes (paths with spaces).
fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    for ch in s.chars() {
        match ch {
            '"' => in_quote = !in_quote,
            c if c.is_whitespace() && !in_quote => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}
