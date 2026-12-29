//! Host key verification against OpenSSH `known_hosts` files (S5).
//!
//! Two sources are consulted: the user's own files (for example
//! `~/.ssh/known_hosts`), which are only ever read, and one app-owned file
//! that new entries are appended to, created with user-only permissions (S16).
//!
//! Supported syntax: comma-separated host patterns with `*`, `?` and `!`
//! negation, `[host]:port` for non-default ports, hashed entries
//! (`|1|salt|hmac`), any key type ssh-key can parse, `@revoked` markers
//! (always reject) and `@cert-authority` lines (ignored: we never ask servers
//! for host certificates, so a CA line can never vouch for a plain key).
//!
//! Policy decisions:
//! - A `@revoked` key is rejected for every host, not only the hosts on its
//!   line. Stricter than OpenSSH, never less safe.
//! - If the host has recorded keys but none equals the presented key, the
//!   result is [`HostKeyStatus::Changed`], even when the recorded keys are of
//!   a different type. To keep that from blocking servers that merely prefer
//!   another type, [`KnownHosts::known_algorithms`] lets the connection put
//!   the recorded types first in its host-key preference (as OpenSSH does).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use russh::keys::{HashAlg, PublicKey};
use sha1::Sha1;

use crate::error::{Error, Result};

/// Refuse to parse known_hosts files larger than this (S12-style bound).
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Lines longer than this are skipped (largest real RSA-16384 lines are ~3 KiB).
const MAX_LINE_BYTES: usize = 16 * 1024;

/// Result of looking a presented host key up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// The exact key is recorded for this host.
    Known,
    /// Nothing is recorded for this host.
    Unknown,
    /// Keys are recorded for this host but none matches. Always rejected.
    Changed {
        known_key_type: String,
        known_fingerprint: String,
    },
    /// The key is marked `@revoked`. Always rejected.
    Revoked,
}

/// SHA256 fingerprint in OpenSSH format, e.g. `SHA256:+TcKnvWQ...`.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// OpenSSH key type name, e.g. `ssh-ed25519`.
pub fn key_type(key: &PublicKey) -> String {
    key.algorithm().as_str().to_string()
}

/// The name a host is recorded under: `host` for port 22, else `[host]:port`.
pub fn lookup_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    None,
    Revoked,
    CertAuthority,
}

struct Entry {
    marker: Marker,
    hosts: String,
    key: PublicKey,
}

/// Parse one known_hosts line. Returns None for blanks, comments, unknown
/// markers, unparseable keys and anything malformed.
fn parse_line(line: &str) -> Option<Entry> {
    if line.len() > MAX_LINE_BYTES {
        return None;
    }
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut fields = line.split_ascii_whitespace();
    let mut first = fields.next()?;
    let marker = if let Some(m) = first.strip_prefix('@') {
        let marker = match m {
            "revoked" => Marker::Revoked,
            "cert-authority" => Marker::CertAuthority,
            _ => return None,
        };
        first = fields.next()?;
        marker
    } else {
        Marker::None
    };
    let key_type = fields.next()?;
    let key_b64 = fields.next()?;
    let key = PublicKey::from_openssh(&format!("{key_type} {key_b64}")).ok()?;
    Some(Entry {
        marker,
        hosts: first.to_string(),
        key,
    })
}

/// OpenSSH-style wildcard match (`*` any run, `?` any one char), ASCII
/// case-insensitive. Iterative with backtracking on the last `*`, so hostile
/// patterns cannot cause exponential time.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().map(|c| c.to_ascii_lowercase()).collect();
    let t: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        match p.get(pi) {
            Some('*') => {
                star = Some((pi, ti));
                pi += 1;
            }
            Some(&c) if c == '?' || Some(&c) == t.get(ti) => {
                pi += 1;
                ti += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    pi = sp + 1;
                    ti = st + 1;
                    star = Some((sp, st + 1));
                }
                None => return false,
            },
        }
    }
    p.get(pi..)
        .is_some_and(|rest| rest.iter().all(|&c| c == '*'))
}

fn hashed_match(entry: &str, name: &str) -> bool {
    // |1|base64(salt)|base64(hmac-sha1(salt, name))
    let Some(rest) = entry.strip_prefix("|1|") else {
        return false;
    };
    let Some((salt_b64, hash_b64)) = rest.split_once('|') else {
        return false;
    };
    let b64 = data_encoding::BASE64;
    let (Ok(salt), Ok(expected)) = (
        b64.decode(salt_b64.as_bytes()),
        b64.decode(hash_b64.as_bytes()),
    ) else {
        return false;
    };
    let Ok(mut mac) = <Hmac<Sha1> as KeyInit>::new_from_slice(&salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(&expected).is_ok()
}

/// Does the host field of a line match `name` (already a lookup name)?
fn hosts_match(hosts: &str, name: &str) -> bool {
    if hosts.starts_with('|') {
        return hashed_match(hosts, name);
    }
    let mut matched = false;
    for pat in hosts.split(',') {
        if let Some(neg) = pat.strip_prefix('!') {
            if wildcard_match(neg, name) {
                return false;
            }
        } else if wildcard_match(pat, name) {
            matched = true;
        }
    }
    matched
}

fn same_key(a: &PublicKey, b: &PublicKey) -> bool {
    a.key_data() == b.key_data()
}

/// The set of known_hosts files to consult.
#[derive(Debug, Clone)]
pub struct KnownHosts {
    user_files: Vec<PathBuf>,
    app_file: PathBuf,
}

impl KnownHosts {
    /// `user_files` are read-only (missing files are fine); `app_file` is read
    /// and is where [`KnownHosts::add`] appends.
    pub fn new(user_files: Vec<PathBuf>, app_file: PathBuf) -> Self {
        Self {
            user_files,
            app_file,
        }
    }

    /// `~/.ssh/known_hosts` if a home directory is known, plus `app_file`.
    pub fn with_default_user_file(app_file: PathBuf) -> Self {
        let user = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(|h| PathBuf::from(h).join(".ssh").join("known_hosts"));
        Self::new(user.into_iter().collect(), app_file)
    }

    pub fn app_file(&self) -> &Path {
        &self.app_file
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        let mut out = Vec::new();
        for path in self
            .user_files
            .iter()
            .chain(std::iter::once(&self.app_file))
        {
            let meta = match fs::metadata(path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::io(&path.display().to_string(), &e)),
            };
            if meta.len() > MAX_FILE_BYTES {
                return Err(Error::InvalidInput(format!(
                    "{} is too large to be a known_hosts file",
                    path.display()
                )));
            }
            let bytes = fs::read(path).map_err(|e| Error::io(&path.display().to_string(), &e))?;
            // Non-UTF-8 lines are skipped rather than failing the whole file.
            for line in bytes.split(|&b| b == b'\n') {
                if let Ok(s) = std::str::from_utf8(line) {
                    if let Some(e) = parse_line(s) {
                        out.push(e);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Check a presented key for `host:port`.
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<HostKeyStatus> {
        let name = lookup_name(host, port);
        let entries = self.entries()?;
        if entries
            .iter()
            .any(|e| e.marker == Marker::Revoked && same_key(&e.key, key))
        {
            return Ok(HostKeyStatus::Revoked);
        }
        let matching: Vec<&Entry> = entries
            .iter()
            .filter(|e| e.marker == Marker::None && hosts_match(&e.hosts, &name))
            .collect();
        if matching.iter().any(|e| same_key(&e.key, key)) {
            return Ok(HostKeyStatus::Known);
        }
        let algo = key.algorithm();
        let shown = matching
            .iter()
            .find(|e| e.key.algorithm() == algo)
            .or(matching.first());
        Ok(match shown {
            Some(e) => HostKeyStatus::Changed {
                known_key_type: key_type(&e.key),
                known_fingerprint: fingerprint(&e.key),
            },
            None => HostKeyStatus::Unknown,
        })
    }

    /// Key algorithms recorded for this host, in file order, deduplicated.
    pub fn known_algorithms(&self, host: &str, port: u16) -> Result<Vec<russh::keys::Algorithm>> {
        let name = lookup_name(host, port);
        let mut out: Vec<russh::keys::Algorithm> = Vec::new();
        for e in self.entries()? {
            if e.marker == Marker::None && hosts_match(&e.hosts, &name) {
                let a = e.key.algorithm();
                if !out.contains(&a) {
                    out.push(a);
                }
            }
        }
        Ok(out)
    }

    /// Append `host:port key` to the app-owned file, creating it (and its
    /// directory) with user-only permissions.
    pub fn add(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        validate_host_for_entry(host)?;
        let name = lookup_name(host, port);
        let plain = PublicKey::new(key.key_data().clone(), "");
        let encoded = plain
            .to_openssh()
            .map_err(|_| Error::Internal("could not encode host key".into()))?;
        let line = format!("{name} {encoded}\n");

        if let Some(dir) = self.app_file.parent() {
            if !dir.as_os_str().is_empty() && !dir.exists() {
                create_private_dir(dir)?;
            }
        }
        let path_s = self.app_file.display().to_string();
        let mut f = open_private_append(&self.app_file).map_err(|e| Error::io(&path_s, &e))?;
        f.write_all(line.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| Error::io(&path_s, &e))
    }
}

/// Only plain host names / IP literals may be recorded: no whitespace,
/// pattern characters, commas or markers that would change the line's meaning.
fn validate_host_for_entry(host: &str) -> Result<()> {
    let ok = !host.is_empty()
        && host.len() <= 253
        && !host.starts_with(['|', '@', '!', '#', '['])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidInput(
            "host name not valid for known_hosts".into(),
        ))
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| Error::io(&dir.display().to_string(), &e))
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> Result<()> {
    // Under %APPDATA% the inherited per-user ACL is already user-only (S16).
    fs::create_dir_all(dir).map_err(|e| Error::io(&dir.display().to_string(), &e))
}

#[cfg(unix)]
fn open_private_append(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    // Tighten a pre-existing file that was created with looser permissions.
    let mode = f.metadata()?.permissions().mode();
    if mode & 0o077 != 0 {
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(f)
}

#[cfg(not(unix))]
fn open_private_append(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().append(true).create(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGRBPVS2az7zTp+d5G1ScpclmBl+zOLyXdc68/h/lIjV";
    const ED_FP: &str = "SHA256:+TcKnvWQ2zJ809uFUCXTvWV7YmWYVGeZXG9BbCblq/E";
    const OTHER: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILpvaU4dNx3m4H6X949UiucDEreyEKQak3pPXPAQ9+TX";
    const OTHER_FP: &str = "SHA256:rF/w03E0EHc3uyhUmRqPXaKUFjmWNLjDXD3K/kkuwXg";
    const EC: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBGBRUwPcAxhO50rsb9spJIvi3ZDrO9ovYgVcv3RNElBCUGXW1l0P/OqYfjp+d7f8Wnj1ahn4HTA9EGsgLTCSzHA=";
    const EC_FP: &str = "SHA256:+nTLdyoelit7ZEFJR9OrRqFYKXM+ipLTbd2HIAJ1P94";
    const RSA: &str = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAAAgQDLFFeV0ietETnVaZt+SvYZgBKBUH+fmlnKsYZFEmcbW4/IcV+fYNqWmP1kv+Sb8WWEy/wiWO91Lj9YePs5r80XFEJl5D5Ggx1Ee3maa4gA1KxgiSNU77GE6CnsPeKw3SHiVsJ8qT9siivky7JKNVd08QdiyFS2bjeC+r06lBBD0Q==";
    const RSA_FP: &str = "SHA256:oJQejIH7HhXZnox0WPtVSrY38M+IzVykXPhHwb9JmW4";
    // Produced by `ssh-keygen -H` for "example.com" (ED) and "[example.com]:2200" (EC).
    const HASHED: &str = "|1|ZHO3xCVJZGQiNmi1opgYkiQwo+Y=|9e/FfoL7uuduGlWClf/GrilY69E= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGRBPVS2az7zTp+d5G1ScpclmBl+zOLyXdc68/h/lIjV\n\
|1|h22LKx19n98JOHc5mG7ssOKhBbk=|7Qxu4o3L2vUxUWnnrGqcjP5UT9A= ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBGBRUwPcAxhO50rsb9spJIvi3ZDrO9ovYgVcv3RNElBCUGXW1l0P/OqYfjp+d7f8Wnj1ahn4HTA9EGsgLTCSzHA=\n";

    fn key(s: &str) -> PublicKey {
        PublicKey::from_openssh(s).unwrap()
    }

    fn setup(user: &str, app: &str) -> (tempfile::TempDir, KnownHosts) {
        let dir = tempfile::tempdir().unwrap();
        let u = dir.path().join("known_hosts");
        let a = dir.path().join("app").join("known_hosts");
        fs::write(&u, user).unwrap();
        if !app.is_empty() {
            fs::create_dir_all(a.parent().unwrap()).unwrap();
            fs::write(&a, app).unwrap();
        }
        (dir, KnownHosts::new(vec![u], a))
    }

    #[test]
    fn fingerprints_match_ssh_keygen() {
        assert_eq!(fingerprint(&key(ED)), ED_FP);
        assert_eq!(fingerprint(&key(EC)), EC_FP);
        assert_eq!(fingerprint(&key(RSA)), RSA_FP);
        assert_eq!(fingerprint(&key(OTHER)), OTHER_FP);
        assert_eq!(key_type(&key(RSA)), "ssh-rsa");
        assert_eq!(key_type(&key(EC)), "ecdsa-sha2-nistp256");
    }

    #[test]
    fn plain_entry_known_unknown_changed() {
        let (_d, kh) = setup(&format!("# comment\n\nexample.com {ED} some comment\n"), "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("EXAMPLE.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("other.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            kh.check("example.com", 22, &key(OTHER)).unwrap(),
            HostKeyStatus::Changed {
                known_key_type: "ssh-ed25519".into(),
                known_fingerprint: ED_FP.into()
            }
        );
    }

    #[test]
    fn port_forms() {
        let (_d, kh) = setup(&format!("[example.com]:2200 {ED}\n"), "");
        assert_eq!(
            kh.check("example.com", 2200, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        // Port-specific entry must not match port 22 or another port.
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            kh.check("example.com", 2201, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        // A port-22 entry does not match a non-default port either.
        let (_d2, kh2) = setup(&format!("example.com {ED}\n"), "");
        assert_eq!(
            kh2.check("example.com", 2200, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        // Explicit [host]:22 form is not used by OpenSSH for port 22.
        assert_eq!(lookup_name("h", 22), "h");
        assert_eq!(lookup_name("H", 2222), "[h]:2222");
    }

    #[test]
    fn hashed_entries_from_ssh_keygen() {
        let (_d, kh) = setup(HASHED, "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("example.com", 2200, &key(EC)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("example.org", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert!(matches!(
            kh.check("example.com", 22, &key(OTHER)).unwrap(),
            HostKeyStatus::Changed { .. }
        ));
    }

    #[test]
    fn malformed_hashed_entries_are_ignored() {
        let bad = format!(
            "|1|!!!|abc {ED}\n|1|onlysalt {ED}\n|2|ZHO3xCVJZGQiNmi1opgYkiQwo+Y=|9e/FfoL7uuduGlWClf/GrilY69E= {ED}\n|1||| {ED}\n"
        );
        let (_d, kh) = setup(&bad, "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn multiple_key_types_for_one_host() {
        let (_d, kh) = setup(
            &format!("example.com {ED}\nexample.com {EC}\nexample.com {RSA}\n"),
            "",
        );
        for k in [ED, EC, RSA] {
            assert_eq!(
                kh.check("example.com", 22, &key(k)).unwrap(),
                HostKeyStatus::Known
            );
        }
        // Changed reports the recorded key of the same type when there is one.
        assert_eq!(
            kh.check("example.com", 22, &key(OTHER)).unwrap(),
            HostKeyStatus::Changed {
                known_key_type: "ssh-ed25519".into(),
                known_fingerprint: ED_FP.into()
            }
        );
        let algos = kh.known_algorithms("example.com", 22).unwrap();
        assert_eq!(algos.len(), 3);
        assert_eq!(algos[0], key(ED).algorithm());
    }

    #[test]
    fn different_type_only_is_changed() {
        let (_d, kh) = setup(&format!("example.com {RSA}\n"), "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Changed {
                known_key_type: "ssh-rsa".into(),
                known_fingerprint: RSA_FP.into()
            }
        );
    }

    #[test]
    fn revoked_rejects_everywhere() {
        let (_d, kh) = setup(&format!("example.com {ED}\n@revoked * {ED}\n"), "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Revoked
        );
        // Revoked even for a host the revoked line does not name.
        let (_d2, kh2) = setup(
            &format!("other.com {ED}\n@revoked nothere.invalid {ED}\n"),
            "",
        );
        assert_eq!(
            kh2.check("other.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Revoked
        );
    }

    #[test]
    fn cert_authority_and_unknown_markers_ignored() {
        let (_d, kh) = setup(
            &format!("@cert-authority *.example.com {ED}\n@bogus example.com {ED}\n"),
            "",
        );
        assert_eq!(
            kh.check("a.example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn patterns_and_negation() {
        let (_d, kh) = setup(
            &format!("*.example.com,!bad.example.com,10.0.0.? {ED}\n"),
            "",
        );
        assert_eq!(
            kh.check("a.example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("bad.example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            kh.check("10.0.0.5", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("10.0.0.55", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
    }

    #[test]
    fn wildcard_edge_cases() {
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("a*b*c", "aXXbYYc"));
        assert!(!wildcard_match("a*b*c", "aXXbYY"));
        assert!(wildcard_match("[h]:2*", "[h]:2222"));
        assert!(!wildcard_match("?", ""));
        // Pathological pattern finishes quickly.
        let pat = "*a".repeat(50) + "b";
        assert!(!wildcard_match(&pat, &"a".repeat(5000)));
    }

    #[test]
    fn garbage_lines_are_skipped() {
        let junk = format!(
            "example.com\nexample.com ssh-ed25519\nexample.com ssh-ed25519 !!notbase64!!\n\
             example.com ssh-dss AAAA\n@revoked\n\u{0}\u{1} x y\n{}\nexample.com {ED}\n",
            "x".repeat(MAX_LINE_BYTES + 10)
        );
        let (_d, kh) = setup(&junk, "");
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
    }

    #[test]
    fn non_utf8_lines_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let u = dir.path().join("kh");
        let mut bytes = b"\xff\xfe garbage\n".to_vec();
        bytes.extend_from_slice(format!("example.com {ED}\n").as_bytes());
        fs::write(&u, bytes).unwrap();
        let kh = KnownHosts::new(vec![u], dir.path().join("app"));
        assert_eq!(
            kh.check("example.com", 22, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
    }

    #[test]
    fn app_file_is_consulted_and_written() {
        let (d, kh) = setup("", "");
        assert_eq!(
            kh.check("h.test", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Unknown
        );
        kh.add("h.test", 2222, &key(ED)).unwrap();
        kh.add("h.test", 22, &key(EC)).unwrap();
        assert_eq!(
            kh.check("h.test", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        assert_eq!(
            kh.check("h.test", 22, &key(EC)).unwrap(),
            HostKeyStatus::Known
        );
        let content = fs::read_to_string(kh.app_file()).unwrap();
        assert_eq!(content, format!("[h.test]:2222 {ED}\nh.test {EC}\n"));
        // User file untouched.
        assert_eq!(
            fs::read_to_string(d.path().join("known_hosts")).unwrap(),
            ""
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(kh.app_file()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let dmode = fs::metadata(kh.app_file().parent().unwrap())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(dmode & 0o777, 0o700);
        }
    }

    #[cfg(unix)]
    #[test]
    fn loose_app_file_is_tightened() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, kh) = setup("", "# existing\n");
        fs::set_permissions(kh.app_file(), fs::Permissions::from_mode(0o644)).unwrap();
        kh.add("h.test", 22, &key(ED)).unwrap();
        let mode = fs::metadata(kh.app_file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn add_rejects_hostile_host_names() {
        let (_d, kh) = setup("", "");
        for h in [
            "", "*", "a b", "a,b", "a\nb", "!x", "|1|x", "@revoked", "h?", "#x",
        ] {
            assert!(kh.add(h, 22, &key(ED)).is_err(), "{h:?} accepted");
        }
        assert!(!kh.app_file().exists());
        kh.add("fe80::1%eth0", 22, &key(ED)).unwrap();
        kh.add("2001:db8::1", 2222, &key(ED)).unwrap();
        assert_eq!(
            kh.check("2001:db8::1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
    }

    #[test]
    fn missing_files_mean_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(vec![dir.path().join("nope")], dir.path().join("nope2"));
        assert_eq!(kh.check("x", 22, &key(ED)).unwrap(), HostKeyStatus::Unknown);
    }
}
