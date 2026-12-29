//! Optional MobaXterm password / credential decryption (docs/design.md, "MobaXterm import").
//!
//! Feature-gated (`mobaxterm_pw`). Implemented strictly from the public reference,
//! HyperSine's "how-does-MobaXterm-encrypt-password", and validated against its published
//! test vectors (see the `tests` module and FORMAT.md). Primitives come from RustCrypto
//! (`aes`, `sha2`); there is no home-made crypto (S3).
//!
//! Two schemes exist:
//!
//! 1. **Master password set** ([`decrypt_with_master`]): AES-256-CFB8. The key is
//!    `SHA512(master)[..32]`; the IV is `AES-256-ECB(key, 0x00^16)`; the ciphertext is
//!    Base64. Used for both `[Passwords]`/`P` and `[Credentials]`/`C` entries.
//!
//! 2. **No master password** ([`decrypt_password_no_master`],
//!    [`decrypt_credential_no_master`]): MobaXterm's custom nibble-substitution scheme
//!    keyed by machine/connection identity (passwords) or the registry `SessionP` value
//!    (credentials).
//!
//! Registry and DPAPI access are out of scope here: on newer versions the master-password
//! hash is wrapped with DPAPI in the registry `M` value. The command layer reads those
//! bytes on Windows, unwraps DPAPI, and passes the result in. See FORMAT.md.
//!
//! # Wrong master passwords
//!
//! AES-CFB8 has no integrity check, so [`decrypt_with_master`] turns a wrong master
//! password into garbage, not an error. MobaXterm itself keeps a check value: the
//! SHA-512 of the master password, stored DPAPI-protected in the registry value
//! `HKCU\Software\Mobatek\MobaXterm\M` (XM Cyber's research; see FORMAT.md). Callers
//! must use [`decrypt_with_master_checked`]: with that check value
//! ([`master_matches`]) a wrong master password is an error and the result is
//! *verified*; without it only plausibility checks ([`is_plausible_password`]) apply,
//! which catch most but not all wrong passwords, and the result is marked *unverified*.
//! Unverified results must not be saved (the command layer refuses them).
//!
//! Secrets: inputs and outputs use `secrecy` types; intermediates are zeroized; the error
//! message is constant so nothing about the plaintext leaks (S1, S3).

use crate::error::{ImportError, Result};
use aes::cipher::{Array, BlockCipherEncrypt, KeyInit, KeyIvInit};
use aes::Aes256;
use base64::Engine as _;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha512};
use zeroize::{Zeroize, Zeroizing};

pub use secrecy::SecretString as SecretStringOut;

/// The Base64-ish alphabet MobaXterm treats as "real" key characters.
const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+/";

/// Encode a string to Windows-1252 bytes, matching MobaXterm's `.encode('ansi')`.
fn ansi(s: &str) -> Zeroizing<Vec<u8>> {
    let (cow, _, _) = encoding_rs::WINDOWS_1252.encode(s);
    Zeroizing::new(cow.into_owned())
}

/// Decode decrypted bytes as Windows-1252 (total mapping) into a secret string.
fn bytes_to_secret(bytes: &[u8]) -> SecretString {
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
    SecretString::from(cow.into_owned())
}

// ---------------------------------------------------------------------------------------
// Scheme 1: master password set (AES-256-CFB8)
// ---------------------------------------------------------------------------------------

/// Decrypt an entry stored when a master password is set.
///
/// `ciphertext` is the Base64 value from the registry/ini. `master` is the user-typed
/// master password (or, on newer versions, the DPAPI-unwrapped value the command layer
/// supplies). Works for both passwords and credentials.
pub fn decrypt_with_master(ciphertext: &str, master: &SecretString) -> Result<SecretString> {
    // key = SHA512(master)[..32]
    let mut hash = Sha512::digest(ansi(master.expose_secret()).as_slice());
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&hash[..32]);
    hash[..].zeroize(); // drop the full digest; we only keep the first 32 bytes.

    // iv = AES-256-ECB encrypt of one zero block.
    let iv = aes_ecb_zero_iv(&key);

    let mut data = Zeroizing::new(
        base64::engine::general_purpose::STANDARD
            .decode(ciphertext.trim())
            .map_err(|_| ImportError::Decrypt)?,
    );

    // AES-256-CFB8 decrypt in place.
    let mut dec = cfb8::Decryptor::<Aes256>::new(&Array::from(*key), &Array::from(*iv));
    dec.decrypt(&mut data);

    Ok(bytes_to_secret(&data))
}

/// Longest password accepted as plausible (characters).
pub const MAX_PLAUSIBLE_LEN: usize = 256;

/// A decrypted secret and whether it was checked against MobaXterm's stored
/// master-password check value. No `Debug`/`Display` on the secret (S3).
pub struct Decrypted {
    secret: SecretString,
    verified: bool,
}

impl Decrypted {
    pub fn secret(&self) -> &SecretString {
        &self.secret
    }
    pub fn into_secret(self) -> SecretString {
        self.secret
    }
    /// True only when the master password matched the stored check value.
    pub fn is_verified(&self) -> bool {
        self.verified
    }
}

impl std::fmt::Debug for Decrypted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decrypted")
            .field("secret", &"[redacted]")
            .field("verified", &self.verified)
            .finish()
    }
}

/// Whether `master` matches MobaXterm's check value: `SHA512(master)` as
/// stored (after the DPAPI unwrap) in the registry `M` value. Constant-time
/// comparison. A check value of the wrong length never matches.
pub fn master_matches(master: &SecretString, check_value: &[u8]) -> bool {
    let mut hash = Sha512::digest(ansi(master.expose_secret()).as_slice());
    let ok = check_value.len() == hash.len()
        && hash
            .iter()
            .zip(check_value)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    hash[..].zeroize();
    ok
}

/// Plausibility check for a decrypted password: 1 to [`MAX_PLAUSIBLE_LEN`]
/// characters, no control characters (the Windows-1252 bytes MobaXterm cannot
/// produce from typed text decode to C1 controls), no replacement character.
/// A wrong master password passes this by chance only rarely for long
/// passwords, and fairly often for very short ones, so a pass is not proof.
pub fn is_plausible_password(s: &SecretString) -> bool {
    let p = s.expose_secret();
    let n = p.chars().count();
    (1..=MAX_PLAUSIBLE_LEN).contains(&n) && !p.chars().any(|c| c.is_control() || c == '\u{fffd}')
}

/// Decrypt with the master password, then check the result.
///
/// - `check_value` = MobaXterm's stored master-password hash (see the module
///   docs). If given and the master password does not match it, fails with
///   [`ImportError::Decrypt`] before decrypting anything; if it matches, the
///   result is verified.
/// - Without it, the result is unverified.
/// - Either way an implausible result (see [`is_plausible_password`]) is
///   [`ImportError::Decrypt`].
pub fn decrypt_with_master_checked(
    ciphertext: &str,
    master: &SecretString,
    check_value: Option<&[u8]>,
) -> Result<Decrypted> {
    let verified = match check_value {
        Some(v) if master_matches(master, v) => true,
        Some(_) => return Err(ImportError::Decrypt),
        None => false,
    };
    let secret = decrypt_with_master(ciphertext, master)?;
    if !is_plausible_password(&secret) {
        return Err(ImportError::Decrypt);
    }
    Ok(Decrypted { secret, verified })
}

/// `AES-256-ECB(key, 0x00 * 16)` — a single-block encryption, used as the CFB8 IV.
fn aes_ecb_zero_iv(key: &[u8; 32]) -> Zeroizing<[u8; 16]> {
    let cipher = Aes256::new(&Array::from(*key));
    let mut block = Array::from([0u8; 16]);
    cipher.encrypt_block(&mut block);
    Zeroizing::new(block.into())
}

// ---------------------------------------------------------------------------------------
// Scheme 2: no master password (custom nibble substitution)
// ---------------------------------------------------------------------------------------

/// Build the 16-byte substitution key. `key_space` is the four derived strings
/// `[s1.upper, s2.upper, s1.lower, s2.lower]`, each already padded to >= 20 bytes.
fn craft_key(key_space: &[Zeroizing<Vec<u8>>; 4]) -> Zeroizing<[u8; 16]> {
    let mut key = Zeroizing::new(*b"0d5e9n1348/U2+67");
    for i in 0..16 {
        let b = key_space[(i + 1) % 4][i];
        if !key.contains(&b) && ALPHABET.contains(&b) {
            key[i] = b;
        }
    }
    key
}

/// Concatenate two byte buffers into a zeroizing buffer.
fn concat2(a: &[u8], b: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(a.len() + b.len()));
    out.extend_from_slice(a);
    out.extend_from_slice(b);
    out
}

/// Pad `s` by self-concatenation until it is at least 20 bytes, matching the reference.
fn pad20(s: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(s.to_vec());
    if out.is_empty() {
        // Reference assumes non-empty identity; an empty one cannot produce a key.
        return out;
    }
    while out.len() < 20 {
        let copy = out.clone();
        out.extend_from_slice(&copy);
    }
    out
}

fn ascii_upper(b: &[u8]) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(b.iter().map(|c| c.to_ascii_uppercase()).collect())
}
fn ascii_lower(b: &[u8]) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(b.iter().map(|c| c.to_ascii_lowercase()).collect())
}

/// Core decryption shared by password/credential no-master paths.
fn decrypt_nibbles(ciphertext: &str, mut key: Zeroizing<[u8; 16]>) -> Result<SecretString> {
    // Keep only characters that are part of the key (drop obfuscation chars).
    let mut ct: Zeroizing<Vec<u8>> =
        Zeroizing::new(ciphertext.bytes().filter(|c| key.contains(c)).collect());
    if ct.is_empty() || !ct.len().is_multiple_of(2) {
        return Err(ImportError::Decrypt);
    }
    let mut pt = Zeroizing::new(Vec::with_capacity(ct.len() / 2));
    let mut i = 0;
    while i < ct.len() {
        let l = key
            .iter()
            .position(|&b| b == ct[i])
            .ok_or(ImportError::Decrypt)?;
        rotate_right(&mut key);
        let h = key
            .iter()
            .position(|&b| b == ct[i + 1])
            .ok_or(ImportError::Decrypt)?;
        rotate_right(&mut key);
        pt.push((16 * h + l) as u8);
        i += 2;
    }
    let out = bytes_to_secret(&pt);
    ct.clear();
    Ok(out)
}

/// `key = key[-1:] + key[:-1]` (rotate right by one).
fn rotate_right(key: &mut [u8; 16]) {
    key.rotate_right(1);
}

/// Decrypt a `[Passwords]` / registry `P` entry stored with no master password.
///
/// Identity values are supplied by the caller (read from the registry on Windows); this
/// crate performs no registry access.
pub fn decrypt_password_no_master(
    ciphertext: &str,
    sys_hostname: &str,
    sys_username: &str,
    conn_hostname: &str,
    conn_username: &str,
) -> Result<SecretString> {
    let s1 = pad20(&concat2(&ansi(sys_username), &ansi(sys_hostname)));
    let s2 = pad20(&concat2(&ansi(conn_username), &ansi(conn_hostname)));
    if s1.is_empty() || s2.is_empty() {
        return Err(ImportError::Decrypt);
    }
    let key_space = [
        ascii_upper(&s1),
        ascii_upper(&s2),
        ascii_lower(&s1),
        ascii_lower(&s2),
    ];
    let key = craft_key(&key_space);
    decrypt_nibbles(ciphertext, key)
}

/// Decrypt a `[Credentials]` / registry `C` entry stored with no master password.
///
/// `session_p` is the registry `SessionP` value, supplied by the caller.
pub fn decrypt_credential_no_master(ciphertext: &str, session_p: &str) -> Result<SecretString> {
    let s = pad20(ansi(session_p).as_slice());
    if s.is_empty() {
        return Err(ImportError::Decrypt);
    }
    // For credentials the reference uses [s.upper, s.upper, s.lower, s.lower].
    let key_space = [
        ascii_upper(&s),
        ascii_upper(&s),
        ascii_lower(&s),
        ascii_lower(&s),
    ];
    let key = craft_key(&key_space);
    decrypt_nibbles(ciphertext, key)
}

// ---------------------------------------------------------------------------------------
// Whole-file unlock: every saved password at once, verified together
// ---------------------------------------------------------------------------------------

/// Largest chance that a wrong master password is accepted (1 in 10 billion).
pub const MAX_FALSE_ACCEPT: f64 = 1e-10;

/// The saved passwords of one MobaXterm file, decrypted and verified. No `Debug` on
/// the secrets (S3).
pub struct Unlocked {
    /// `user@host`, lower-case, from `[Passwords]` (any `proto:` prefix dropped).
    passwords: Vec<(String, SecretString)>,
    /// Credential name from `[Credentials]`.
    credentials: Vec<(String, SecretString)>,
}

impl Unlocked {
    /// The saved password for a session: its credential's if it uses one, otherwise
    /// the `[Passwords]` entry for `user@host`.
    pub fn for_session(&self, s: &crate::ImportedSession) -> Option<&SecretString> {
        if let Some(name) = &s.credential {
            return self
                .credentials
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, p)| p);
        }
        let key = format!("{}@{}", s.user, s.host).to_ascii_lowercase();
        self.passwords
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, p)| p)
    }
    /// How many saved passwords were decrypted.
    pub fn len(&self) -> usize {
        self.passwords.len() + self.credentials.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Unlocked({} secrets, redacted)", self.len())
    }
}

/// Where an encrypted entry came from.
enum Slot {
    Password(String),
    Credential(String),
}

/// Encrypted entries of `[Passwords]` and `[Credentials]` (non-empty only).
fn saved_entries(bytes: &[u8]) -> Vec<(Slot, String)> {
    let text = crate::text::decode_bytes(bytes).text;
    let mut out = Vec::new();
    let mut section = "";
    for line in text.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            section = match name {
                "Passwords" => "p",
                "Credentials" => "c",
                _ => "",
            };
            continue;
        }
        let Some((k, v)) = t.split_once('=') else {
            continue;
        };
        if out.len() >= 100_000 {
            break;
        }
        match section {
            "p" => {
                let k = k.trim();
                let k = k.rsplit_once(':').map_or(k, |(_, r)| r);
                if !k.is_empty() && !v.trim().is_empty() {
                    out.push((Slot::Password(k.to_ascii_lowercase()), v.trim().to_string()));
                }
            }
            "c" => {
                let enc = v.split_once(':').map_or("", |(_, e)| e).trim();
                if !enc.is_empty() {
                    out.push((Slot::Credential(k.trim().to_string()), enc.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// MobaXterm's Base64: standard alphabet, or `@`/`_` for `+`/`/` (newer versions),
/// padding optional.
fn moba_b64(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let mapped: Zeroizing<String> = Zeroizing::new(
        s.trim()
            .chars()
            .map(|c| match c {
                '@' => '+',
                '_' => '/',
                c => c,
            })
            .collect(),
    );
    ENGINE.decode(mapped.as_bytes()).ok().map(Zeroizing::new)
}

/// Decrypt one stored value to raw bytes with an AES key.
///
/// - `_@` + 16 IV characters + 2 more + Base64 (MobaXterm 25 and later): the IV is the
///   16 characters as ASCII bytes; the ciphertext is the Base64 from character 20.
/// - Anything else (older versions): all Base64; the IV is `AES-ECB(key, zeros)`.
///
/// Both use AES-256-CFB8. Format as described by the public v25 decryptor (FORMAT.md).
fn decrypt_raw(stored: &str, key: &[u8; 32]) -> Option<Zeroizing<Vec<u8>>> {
    let (iv, mut data) = match stored.strip_prefix("_@") {
        Some(rest) => {
            if !rest.is_ascii() || rest.len() < 19 {
                return None;
            }
            let mut iv = Zeroizing::new([0u8; 16]);
            iv.copy_from_slice(&rest.as_bytes()[..16]);
            (iv, moba_b64(&rest[18..])?)
        }
        None => (aes_ecb_zero_iv(key), moba_b64(stored)?),
    };
    if data.is_empty() {
        return None;
    }
    let mut dec = cfb8::Decryptor::<Aes256>::new(&Array::from(*key), &Array::from(*iv));
    dec.decrypt(&mut data);
    Some(data)
}

/// Text for decrypted bytes: UTF-8 if valid, else Windows-1252. `None` if empty, too
/// long, or containing control characters (typed passwords have none).
fn to_text(bytes: &[u8]) -> Option<SecretString> {
    if bytes.is_empty() || bytes.len() > MAX_PLAUSIBLE_LEN * 4 {
        return None;
    }
    let s = match std::str::from_utf8(bytes) {
        Ok(s) => SecretString::from(s.to_string()),
        Err(_) => bytes_to_secret(bytes),
    };
    is_plausible_password(&s).then_some(s)
}

/// Natural log of the chance that `len` random bytes all fall in the accepted set
/// (printable ASCII, or any byte from 0x80) with at least `ascii` printable ASCII:
/// what a wrong key would have to produce by luck. Wrong-key CFB8 output is uniform.
pub fn ln_false_accept(len: usize, ascii: usize) -> f64 {
    let (lp, lq) = ((95.0f64 / 256.0).ln(), (128.0f64 / 256.0).ln());
    // ln C(len, j) built up incrementally; sum the binomial tail j >= ascii in log space.
    let mut ln_c = 0.0f64;
    let mut terms = Vec::with_capacity(len + 1);
    for j in 0..=len {
        if j > 0 {
            ln_c += ((len - j + 1) as f64).ln() - (j as f64).ln();
        }
        if j >= ascii {
            terms.push(ln_c + j as f64 * lp + (len - j) as f64 * lq);
        }
    }
    let max = terms.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    max + terms.iter().map(|t| (t - max).exp()).sum::<f64>().ln()
}

/// Candidate AES keys for a typed master password: SHA-512 of its UTF-8 bytes (what
/// newer versions use) and of its Windows-1252 bytes, if different.
fn master_keys(master: &SecretString) -> Vec<Zeroizing<[u8; 32]>> {
    let utf8 = Zeroizing::new(master.expose_secret().as_bytes().to_vec());
    let ansi = ansi(master.expose_secret());
    let mut out = Vec::new();
    for bytes in [utf8, ansi] {
        let mut hash = Sha512::digest(bytes.as_slice());
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&hash[..32]);
        hash[..].zeroize();
        if !out.iter().any(|k: &Zeroizing<[u8; 32]>| **k == *key) {
            out.push(key);
        }
    }
    out
}

/// Decrypt every saved password in a MobaXterm file and verify the master password.
///
/// AES-CFB8 has no integrity check, so one decryption proves nothing. Instead every
/// entry must decrypt to plausible text, and together they must be more than a wrong
/// key could produce by luck ([`MAX_FALSE_ACCEPT`], see [`ln_false_accept`]). With
/// MobaXterm's check value (Windows registry), a match verifies on its own.
///
/// Errors: [`ImportError::Decrypt`] for a wrong master password;
/// [`ImportError::Unverifiable`] when the file has too little to judge.
pub fn unlock(bytes: &[u8], master: &SecretString, check_value: Option<&[u8]>) -> Result<Unlocked> {
    let entries = saved_entries(bytes);
    let checked = match check_value {
        Some(v) => {
            if !master_matches(master, v) && !master_matches_utf8(master, v) {
                return Err(ImportError::Decrypt);
            }
            true
        }
        None => false,
    };
    let mut plausible_somewhere = false;
    for key in master_keys(master) {
        let mut out = Unlocked {
            passwords: Vec::new(),
            credentials: Vec::new(),
        };
        let (mut len, mut ascii, mut all_ok) = (0usize, 0usize, true);
        for (slot, stored) in &entries {
            let text = decrypt_raw(stored, &key).and_then(|raw| {
                let t = to_text(&raw)?;
                len += raw.len();
                ascii += raw.iter().filter(|b| (0x20..0x7f).contains(*b)).count();
                Some(t)
            });
            match (text, slot) {
                (Some(t), Slot::Password(k)) => out.passwords.push((k.clone(), t)),
                (Some(t), Slot::Credential(n)) => out.credentials.push((n.clone(), t)),
                (None, _) => all_ok = false,
            }
        }
        if checked {
            // The key is known right; drop only entries that did not decrypt.
            if !out.is_empty() || entries.is_empty() {
                return Ok(out);
            }
            continue;
        }
        if !all_ok || entries.is_empty() {
            continue;
        }
        plausible_somewhere = true;
        if ln_false_accept(len, ascii) <= MAX_FALSE_ACCEPT.ln() {
            return Ok(out);
        }
    }
    if checked {
        return Ok(Unlocked {
            passwords: Vec::new(),
            credentials: Vec::new(),
        });
    }
    Err(if plausible_somewhere || entries.is_empty() {
        ImportError::Unverifiable
    } else {
        ImportError::Decrypt
    })
}

/// [`master_matches`] for the UTF-8 encoding of the master password.
fn master_matches_utf8(master: &SecretString, check_value: &[u8]) -> bool {
    let mut hash = Sha512::digest(master.expose_secret().as_bytes());
    let ok = check_value.len() == hash.len()
        && hash
            .iter()
            .zip(check_value)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    hash[..].zeroize();
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test vectors published in HyperSine's reference README.

    #[test]
    fn master_credential_vector() {
        let out = decrypt_with_master("0XROpGmLAYVx", &SecretString::from("12345678".to_string()))
            .unwrap();
        assert_eq!(out.expose_secret(), "HyperSine");
    }

    #[test]
    fn master_password_vector() {
        let out = decrypt_with_master(
            "1du11XKQBOxud/FWh4ouWA==",
            &SecretString::from("12345678".to_string()),
        )
        .unwrap();
        assert_eq!(out.expose_secret(), "Lw3+cZ2s.w@U@f]U");
    }

    #[test]
    fn no_master_credential_vector() {
        let out = decrypt_credential_no_master(
            "bSj4VWbHezNH3tTY9Nil2RzJX57p7/S6KqMw8VsiT/WH+I8p03pqnInAu",
            "165821882556840",
        )
        .unwrap();
        assert_eq!(out.expose_secret(), "HyperSine");
    }

    #[test]
    fn no_master_password_vector() {
        let out = decrypt_password_no_master(
            "F0+wuBvbe9qPW6ypiOeYHTHhKdShRc/nXaM1Ky1jeTfw46TzQoSesX9buGm0WW36yP4lhH70ZCHZpEo4wLJhIl1",
            "ShadowSurface",
            "DoubleSine",
            "45.32.110.171",
            "root",
        )
        .unwrap();
        assert_eq!(out.expose_secret(), "Lw3+cZ2s.w@U@f]U");
    }

    fn sha512(s: &str) -> Vec<u8> {
        Sha512::digest(s.as_bytes()).to_vec()
    }

    #[test]
    fn checked_decrypt_with_check_value() {
        let right = SecretString::from("12345678".to_string());
        let wrong = SecretString::from("1234567".to_string());
        let check = sha512("12345678");
        let d =
            decrypt_with_master_checked("1du11XKQBOxud/FWh4ouWA==", &right, Some(&check)).unwrap();
        assert!(d.is_verified());
        assert_eq!(d.secret().expose_secret(), "Lw3+cZ2s.w@U@f]U");
        assert!(!format!("{d:?}").contains("Lw3"));
        // Wrong master with a check value: always an error, nothing decrypted.
        for w in ["1234567", "", "123456789", "12345678 "] {
            let w = SecretString::from(w.to_string());
            assert!(matches!(
                decrypt_with_master_checked("1du11XKQBOxud/FWh4ouWA==", &w, Some(&check)),
                Err(ImportError::Decrypt)
            ));
        }
        assert!(master_matches(&right, &check));
        assert!(!master_matches(&wrong, &check));
        assert!(!master_matches(&right, &check[..32]));
        assert!(!master_matches(&right, &[]));
    }

    #[test]
    fn checked_decrypt_without_check_value_is_unverified() {
        let right = SecretString::from("12345678".to_string());
        let d = decrypt_with_master_checked("1du11XKQBOxud/FWh4ouWA==", &right, None).unwrap();
        assert!(!d.is_verified());
        assert_eq!(d.into_secret().expose_secret(), "Lw3+cZ2s.w@U@f]U");
    }

    #[test]
    fn wrong_master_without_check_value_is_mostly_rejected() {
        // Plausibility filtering: count how many of many wrong master passwords
        // still produce a "plausible" 16-character password. None may be verified.
        let mut accepted = 0;
        for i in 0..500 {
            let w = SecretString::from(format!("wrong-{i}"));
            match decrypt_with_master_checked("1du11XKQBOxud/FWh4ouWA==", &w, None) {
                Ok(d) => {
                    assert!(!d.is_verified());
                    accepted += 1;
                }
                Err(e) => assert!(matches!(e, ImportError::Decrypt)),
            }
        }
        // Random 16-byte plaintexts are printable Windows-1252 roughly 5% of the
        // time; the point is that this is never treated as verified.
        assert!(
            accepted < 100,
            "{accepted} of 500 wrong passwords looked plausible"
        );
    }

    #[test]
    fn plausibility_rules() {
        let ok = |s: &str| is_plausible_password(&SecretString::from(s.to_string()));
        assert!(ok("Lw3+cZ2s.w@U@f]U"));
        assert!(ok("pässwörd €"));
        assert!(!ok(""));
        assert!(!ok("a\u{1}b"));
        assert!(!ok("a\nb"));
        assert!(!ok("a\u{81}b"));
        assert!(!ok("a\u{fffd}"));
        assert!(!ok(&"a".repeat(MAX_PLAUSIBLE_LEN + 1)));
    }

    #[test]
    fn wrong_master_is_constant_error() {
        let err = decrypt_with_master(
            "1du11XKQBOxud/FWh4ouWA==",
            &SecretString::from("wrong".to_string()),
        );
        // Still decrypts to *something* (stream cipher), but malformed base64 / odd input
        // must yield the constant error. Here we assert the error path for bad base64:
        let err2 = decrypt_with_master("not+base64+==", &SecretString::from("x".to_string()));
        assert!(matches!(err2, Err(ImportError::Decrypt)));
        let _ = err; // a wrong password yields garbage plaintext, not an error, by design.
    }

    // --- whole-file unlock ------------------------------------------------------------

    fn key_for(master: &str) -> [u8; 32] {
        let h = Sha512::digest(master.as_bytes());
        let mut k = [0u8; 32];
        k.copy_from_slice(&h[..32]);
        k
    }

    fn cfb8_encrypt(key: &[u8; 32], iv: &[u8; 16], pt: &[u8]) -> Vec<u8> {
        let mut data = pt.to_vec();
        let mut enc = cfb8::Encryptor::<Aes256>::new(&Array::from(*key), &Array::from(*iv));
        enc.encrypt(&mut data);
        data
    }

    /// Older format: Base64, IV = AES-ECB(key, zeros).
    fn enc_old(master: &str, pt: &str) -> String {
        let key = key_for(master);
        let iv = aes_ecb_zero_iv(&key);
        base64::engine::general_purpose::STANDARD.encode(cfb8_encrypt(&key, &iv, pt.as_bytes()))
    }

    /// Newer format: `_@` + 16 IV chars + 2 filler chars + Base64 with `@`/`_`.
    fn enc_new(master: &str, pt: &str, iv: &str) -> String {
        let key = key_for(master);
        let mut ivb = [0u8; 16];
        ivb.copy_from_slice(iv.as_bytes());
        let b64 = base64::engine::general_purpose::STANDARD_NO_PAD
            .encode(cfb8_encrypt(&key, &ivb, pt.as_bytes()))
            .replace('+', "@")
            .replace('/', "_");
        format!("_@{iv}xx{b64}")
    }

    fn ini(passwords: &[(&str, String)], credentials: &[(&str, &str, String)]) -> Vec<u8> {
        let mut s = String::from("[Bookmarks]\r\nSubRep=\r\n\r\n[Passwords]\r\n");
        for (k, v) in passwords {
            s += &format!("{k}={v}\r\n");
        }
        s += "\r\n[Credentials]\r\n";
        for (n, u, v) in credentials {
            s += &format!("{n}={u}:{v}\r\n");
        }
        s.into_bytes()
    }

    fn sample(master: &str) -> Vec<u8> {
        ini(
            &[
                (
                    "ssh22:deploy@app-prod-01",
                    enc_old(master, "Lw3+cZ2s.w@U@f]U"),
                ),
                (
                    "root@10.0.0.5",
                    enc_new(master, "Tr0ub4dor&3", "AbCdEfGhIjKlMnOp"),
                ),
            ],
            &[
                (
                    "Work prod",
                    "deploy",
                    enc_new(master, "correct-horse-9", "QrStUvWxYz012345"),
                ),
                ("Lab", "admin", enc_old(master, "pässwörd €42")),
                ("Empty", "nobody", String::new()),
            ],
        )
    }

    fn pw(s: &str) -> SecretString {
        SecretString::from(s.to_string())
    }

    fn session(user: &str, host: &str, credential: Option<&str>) -> crate::ImportedSession {
        let mut s = crate::ImportedSession::new(
            "id".into(),
            "n".into(),
            String::new(),
            crate::SessionKind::Ssh,
        );
        s.user = user.into();
        s.host = host.into();
        s.credential = credential.map(str::to_string);
        s
    }

    #[test]
    fn new_format_round_trip() {
        let stored = enc_new("m", "secret", "0123456789abcdef");
        let raw = decrypt_raw(&stored, &key_for("m")).unwrap();
        assert_eq!(&raw[..], b"secret");
    }

    #[test]
    fn unlock_mixed_formats_and_lookup() {
        let u = unlock(&sample("master pw"), &pw("master pw"), None).unwrap();
        assert_eq!(u.len(), 4); // the empty credential is not an entry
        let got =
            |s: &crate::ImportedSession| u.for_session(s).map(|p| p.expose_secret().to_string());
        assert_eq!(
            got(&session("deploy", "APP-PROD-01", None)).as_deref(),
            Some("Lw3+cZ2s.w@U@f]U")
        );
        assert_eq!(
            got(&session("root", "10.0.0.5", None)).as_deref(),
            Some("Tr0ub4dor&3")
        );
        assert_eq!(
            got(&session("deploy", "x", Some("Work prod"))).as_deref(),
            Some("correct-horse-9")
        );
        assert_eq!(
            got(&session("admin", "x", Some("Lab"))).as_deref(),
            Some("pässwörd €42")
        );
        assert_eq!(got(&session("nobody", "x", Some("Empty"))), None);
        assert_eq!(got(&session("other", "host", None)), None);
        assert!(!format!("{u:?}").contains("horse"));
    }

    #[test]
    fn unlock_never_accepts_a_wrong_master_password() {
        let file = sample("right one");
        for i in 0..2000 {
            match unlock(&file, &pw(&format!("wrong {i}")), None) {
                Err(ImportError::Decrypt) | Err(ImportError::Unverifiable) => {}
                Err(e) => panic!("unexpected error {e}"),
                Ok(_) => panic!("wrong master password {i} accepted"),
            }
        }
    }

    #[test]
    fn unlock_refuses_files_too_small_to_judge() {
        // One short password: even the right master password cannot be confirmed.
        let file = ini(&[("a@b", enc_new("m", "abc", "0123456789abcdef"))], &[]);
        assert!(matches!(
            unlock(&file, &pw("m"), None),
            Err(ImportError::Unverifiable)
        ));
        let none = ini(&[], &[]);
        assert!(matches!(
            unlock(&none, &pw("m"), None),
            Err(ImportError::Unverifiable)
        ));
    }

    #[test]
    fn unlock_with_check_value() {
        let check = Sha512::digest(b"m").to_vec();
        let file = ini(&[("a@b", enc_new("m", "abc", "0123456789abcdef"))], &[]);
        // Small file, but the check value verifies the master password by itself.
        let u = unlock(&file, &pw("m"), Some(&check)).unwrap();
        assert_eq!(u.len(), 1);
        assert!(matches!(
            unlock(&file, &pw("n"), Some(&check)),
            Err(ImportError::Decrypt)
        ));
    }

    #[test]
    fn false_accept_bound() {
        // 24 printable ASCII bytes: about 4e-11, under the 1e-10 limit.
        assert!(ln_false_accept(24, 24) < MAX_FALSE_ACCEPT.ln());
        assert!(ln_false_accept(16, 16) > MAX_FALSE_ACCEPT.ln());
        // Bytes outside ASCII count for less.
        assert!(ln_false_accept(40, 0) > ln_false_accept(40, 40));
        assert!(ln_false_accept(0, 0).abs() < 1e-12);
    }
}
