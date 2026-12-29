//! Byte decoding and the path-placeholder resolver.
//!
//! MobaXterm files are Windows-1252 with CRLF, sometimes exported as UTF-8/UTF-16 with a
//! BOM. We never execute anything and never expand `~` or environment variables (S12);
//! path placeholders are expanded only through a caller-supplied resolver.

/// A caller-supplied resolver for MobaXterm path placeholders such as `_ProfileDir_`,
/// `_MyDocuments_`, `_CurrentDrive_`.
///
/// It receives the bare placeholder name (without surrounding underscores, e.g.
/// `"ProfileDir"`) and returns the replacement, or `None` to leave it unresolved. The
/// resolver is the *only* way placeholders are turned into real paths: the parser itself
/// performs no filesystem or environment access.
pub type PlaceholderResolver<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Outcome of decoding raw file bytes to text.
pub(crate) struct Decoded {
    pub text: String,
    /// A note if we had to guess/fall back on the encoding (surfaced as a file warning).
    pub note: Option<String>,
}

/// Decode untrusted file bytes to a `String`.
///
/// - UTF-8 BOM (`EF BB BF`): decode UTF-8, replacing invalid sequences.
/// - UTF-16 BOM (`FF FE` / `FE FF`): decode UTF-16 LE/BE.
/// - Otherwise: decode as Windows-1252 (the MobaXterm default). This mapping is total, so
///   it never fails and never panics on arbitrary bytes.
pub(crate) fn decode_bytes(bytes: &[u8]) -> Decoded {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (cow, _, had_errors) = encoding_rs::UTF_8.decode(&bytes[3..]);
        return Decoded {
            text: cow.into_owned(),
            note: had_errors
                .then(|| "file had invalid UTF-8 sequences; they were replaced".to_string()),
        };
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return Decoded {
            text: cow.into_owned(),
            note: Some("file was UTF-16 LE".to_string()),
        };
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return Decoded {
            text: cow.into_owned(),
            note: Some("file was UTF-16 BE".to_string()),
        };
    }
    // Default: Windows-1252. Total mapping, cannot fail.
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    Decoded {
        text: cow.into_owned(),
        note: None,
    }
}

/// Expand MobaXterm path placeholders in `raw` using `resolver`.
///
/// Placeholders look like `_Name_`. Unresolved placeholders are left intact and reported
/// through `on_unresolved`. No `~` or env expansion happens here, ever.
pub(crate) fn expand_placeholders(
    raw: &str,
    resolver: Option<PlaceholderResolver<'_>>,
    mut on_unresolved: impl FnMut(&str),
) -> String {
    if !raw.contains('_') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'_' {
            // Find the matching closing underscore for a `_Name_` token where Name is
            // alphanumeric (MobaXterm placeholders are like _ProfileDir_, _CurrentDrive_).
            if let Some(rel) = bytes[i + 1..].iter().position(|&b| b == b'_') {
                let name = &raw[i + 1..i + 1 + rel];
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    match resolver.and_then(|r| r(name)) {
                        Some(rep) => out.push_str(&rep),
                        None => {
                            on_unresolved(name);
                            out.push('_');
                            out.push_str(name);
                            out.push('_');
                        }
                    }
                    i = i + 1 + rel + 1;
                    continue;
                }
            }
        }
        // Not a placeholder start: copy this char. `i` is always on a char boundary
        // (we only ever advance past ASCII underscores or whole chars), so this is Some;
        // the `None` arm is a defensive no-op rather than an unwrap on file-derived data.
        match raw[i..].chars().next() {
            Some(ch) => {
                out.push(ch);
                i += ch.len_utf8();
            }
            None => break,
        }
    }
    out
}

/// Decode MobaXterm's startup-command escaping: `__PTVIRG__` -> `;`, `__DBLQUO__` -> `"`,
/// `__PIPE__` -> `|`. (`__PERCENT__` -> `%` and `__DIEZE__` -> `#` also appear in other
/// fields; we decode the full set so no placeholder leaks into output.)
pub(crate) fn decode_escapes(raw: &str) -> String {
    if !raw.contains("__") {
        return raw.to_string();
    }
    raw.replace("__PTVIRG__", ";")
        .replace("__DBLQUO__", "\"")
        .replace("__PIPE__", "|")
        .replace("__PERCENT__", "%")
        .replace("__DIEZE__", "#")
}
