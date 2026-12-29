//! `sessions.json`: load, migrate, validate, CRUD, folders and bulk import.
//!
//! The file never contains a secret (see [`crate::model`]); saved passwords and
//! passphrases are referenced by `credentialId` and live in the OS store.
//!
//! Format (current version 2): `{ "version": 2, "sessions": [Session, ...] }`.
//! Version 1 had the same shape, but `followCwd` was opt-in (see [`migrate_v1_to_v2`]).
//! Version 0 was a bare JSON array of sessions using an early record
//! format (`auth.kind = "cert"`, forwards as `bind`/`target`
//! "host:port" strings, explicit nulls).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Result, StoreError};
use crate::fsutil::{self, Migration, Parsed};
use crate::model::{new_id, normalize_folder, parse_id, validate_graph, Session, MAX_NAME_LEN};
use crate::secrets::Secrets;

pub const SESSIONS_FILE: &str = "sessions.json";
pub const MAX_SESSIONS_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Current on-disk format version (= number of migrations).
pub const SESSIONS_VERSION: u64 = MIGRATIONS.len() as u64;

/// `MIGRATIONS[n]` migrates version n to n+1.
const MIGRATIONS: &[Migration] = &[migrate_v0_to_v1, migrate_v1_to_v2];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionFile {
    version: u64,
    sessions: Vec<Session>,
}

#[derive(Serialize)]
struct SessionFileRef<'a> {
    version: u64,
    sessions: &'a [Session],
}

fn detect_version(v: &Value) -> Option<u64> {
    match v {
        Value::Array(_) => Some(0),
        Value::Object(m) => m.get("version")?.as_u64(),
        _ => None,
    }
}

/// Splits "host:port" (IPv6 may be bracketed) into its parts.
fn split_host_port(s: &str) -> Option<(String, u64)> {
    let (h, p) = s.rsplit_once(':')?;
    let h = h.trim_start_matches('[').trim_end_matches(']');
    Some((h.to_string(), p.parse().ok()?))
}

fn drop_nulls(m: &mut Map<String, Value>, keep: &[&str]) {
    m.retain(|k, v| !v.is_null() || keep.contains(&k.as_str()));
}

/// v0 (bare array) to v1.
fn migrate_v0_to_v1(v: Value) -> Option<Value> {
    let Value::Array(list) = v else { return None };
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let Value::Object(mut s) = item else {
            return None;
        };
        drop_nulls(&mut s, &["env"]);
        if let Some(Value::Object(auth)) = s.get_mut("auth") {
            drop_nulls(auth, &[]);
            let kind = auth.get("kind")?.as_str()?.to_string();
            let keep: &[&str] = match kind.as_str() {
                "cert" | "key" => {
                    auth.insert("kind".into(), Value::from("key"));
                    &["kind", "keyPath", "certPath", "credentialId"]
                }
                "password" => &["kind", "credentialId"],
                _ => &["kind"],
            };
            auth.retain(|k, _| keep.contains(&k.as_str()));
        }
        if let Some(Value::Array(fwds)) = s.get_mut("forwards") {
            for f in fwds.iter_mut() {
                let Value::Object(f) = f else { return None };
                drop_nulls(f, &[]);
                if let Some(bind) = f.remove("bind") {
                    let (h, p) = split_host_port(bind.as_str()?)?;
                    f.insert("bindHost".into(), Value::from(h));
                    f.insert("bindPort".into(), Value::from(p));
                }
                if let Some(target) = f.remove("target") {
                    let (h, p) = split_host_port(target.as_str()?)?;
                    f.insert("targetHost".into(), Value::from(h));
                    f.insert("targetPort".into(), Value::from(p));
                }
            }
        }
        out.push(Value::Object(s));
    }
    let mut file = Map::new();
    file.insert("version".into(), Value::from(1u64));
    file.insert("sessions".into(), Value::Array(out));
    Some(Value::Object(file))
}

/// v1 to v2: folder tracking became on by default. In v1 `followCwd: false` meant
/// "not asked yet" for nearly every session, so all of them are switched on once;
/// switching it off in the session editor afterwards sticks.
fn migrate_v1_to_v2(v: Value) -> Option<Value> {
    let Value::Object(mut file) = v else {
        return None;
    };
    for s in file.get_mut("sessions")?.as_array_mut()? {
        s.as_object_mut()?
            .insert("followCwd".into(), Value::from(true));
    }
    file.insert("version".into(), Value::from(2u64));
    Some(Value::Object(file))
}

/// Validates sessions read from disk. Ids must already be present.
fn normalize_loaded(mut sessions: Vec<Session>) -> Result<Vec<Session>> {
    for s in &mut sessions {
        s.id = parse_id("id", &s.id)?;
        s.normalize()?;
    }
    validate_graph(&sessions)?;
    Ok(sessions)
}

fn load(dir: &Path) -> Result<Vec<Session>> {
    let Some(bytes) = fsutil::read_bounded(dir, SESSIONS_FILE, MAX_SESSIONS_FILE_BYTES)? else {
        return Ok(Vec::new());
    };
    let (value, migrated_from) = match fsutil::parse_versioned(&bytes, detect_version, MIGRATIONS) {
        Parsed::Current {
            value,
            migrated_from,
        } => (value, migrated_from),
        Parsed::TooNew(found) => {
            return Err(StoreError::UnsupportedVersion {
                file: SESSIONS_FILE,
                found,
            })
        }
        Parsed::Invalid => return Err(fsutil::corrupt(dir, SESSIONS_FILE, &bytes)),
    };
    let sessions = serde_json::from_value::<SessionFile>(value)
        .ok()
        .and_then(|f| normalize_loaded(f.sessions).ok());
    let Some(sessions) = sessions else {
        return Err(fsutil::corrupt(dir, SESSIONS_FILE, &bytes));
    };
    if let Some(from) = migrated_from {
        // Keep the pre-migration file, then persist the migrated form.
        fsutil::write_backup(dir, SESSIONS_FILE, &format!("v{from}"), &bytes)?;
        persist(dir, &sessions)?;
    }
    Ok(sessions)
}

fn persist(dir: &Path, sessions: &[Session]) -> Result<()> {
    let file = SessionFileRef {
        version: SESSIONS_VERSION,
        sessions,
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|_| StoreError::Internal("could not serialise sessions"))?;
    fsutil::atomic_write(dir, SESSIONS_FILE, &bytes)
}

/// One session from the importer, optionally with a secret (password or key
/// passphrase) to place in the OS store. Not `Debug`.
pub struct ImportItem {
    pub session: Session,
    pub secret: Option<SecretString>,
}

/// The saved-session list. Create one per config directory and share it
/// (e.g. in an `Arc`); all methods take an internal lock, so concurrent callers
/// are serialised and every change is persisted before it becomes visible.
pub struct SessionStore {
    dir: PathBuf,
    secrets: Secrets,
    state: Mutex<Vec<Session>>,
}

impl SessionStore {
    /// Loads `dir/sessions.json` (a missing file means no sessions), migrating
    /// older formats. If the file cannot be parsed it is left untouched, a copy
    /// is saved as `sessions.json.corrupt-<unix time>` and `Corrupt` is returned.
    pub fn open(dir: impl Into<PathBuf>, secrets: Secrets) -> Result<Self> {
        let dir = dir.into();
        fsutil::ensure_private_dir(&dir)?;
        let sessions = load(&dir)?;
        Ok(SessionStore {
            dir,
            secrets,
            state: Mutex::new(sessions),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Session>> {
        // State is only replaced after a successful write, so a poisoned lock
        // still guards consistent data.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Validates `next`, writes it, then installs it as the current state.
    fn commit(&self, guard: &mut MutexGuard<'_, Vec<Session>>, next: Vec<Session>) -> Result<()> {
        validate_graph(&next)?;
        persist(&self.dir, &next)?;
        **guard = next;
        Ok(())
    }

    fn forget_credential(&self, id: Option<String>) {
        // Best effort: the file no longer references it either way.
        if let Some(id) = id {
            let _ = self.secrets.delete(&id);
        }
    }

    pub fn list(&self) -> Vec<Session> {
        self.lock().clone()
    }

    pub fn get(&self, id: &str) -> Result<Session> {
        let id = parse_id("id", id)?;
        self.lock()
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or(StoreError::NotFound { what: "session" })
    }

    /// Creates (empty id) or updates a session and returns the stored record.
    ///
    /// The incoming `auth.credentialId` is ignored: a new session has none, an
    /// update keeps the stored one if the auth kind and the host, port and user are
    /// unchanged and drops (and deletes) it otherwise. Credentials change only via
    /// [`set_credential`](Self::set_credential) / [`clear_credential`](Self::clear_credential),
    /// so a compromised frontend cannot point a session at another session's secret.
    pub fn save(&self, session: Session) -> Result<Session> {
        let mut s = session;
        s.normalize()?;
        let mut guard = self.lock();
        let mut next = guard.clone();
        let mut stale = None;
        if s.id.is_empty() {
            s.id = new_id();
            s.auth.set_credential_id(None);
            next.push(s.clone());
        } else {
            s.id = parse_id("id", &s.id)?;
            let pos = next
                .iter()
                .position(|x| x.id == s.id)
                .ok_or(StoreError::NotFound { what: "session" })?;
            let old = &next[pos];
            let old_cred = old.auth.credential_id().map(str::to_owned);
            // A saved secret belongs to one (host, port, user, kind): never let it follow
            // the session to a different server or account.
            let same_target =
                old.host.eq_ignore_ascii_case(&s.host) && old.port == s.port && old.user == s.user;
            if same_target && old.auth.same_kind(&s.auth) {
                s.auth.set_credential_id(old_cred);
            } else {
                s.auth.set_credential_id(None);
                stale = old_cred;
            }
            next[pos] = s.clone();
        }
        self.commit(&mut guard, next)?;
        drop(guard);
        self.forget_credential(stale);
        Ok(s)
    }

    /// Deletes a session, removes it from other sessions' jump lists and
    /// deletes its saved credential (best effort, after the file is written).
    pub fn delete(&self, id: &str) -> Result<()> {
        let id = parse_id("id", id)?;
        let mut guard = self.lock();
        let mut next = guard.clone();
        let pos = next
            .iter()
            .position(|x| x.id == id)
            .ok_or(StoreError::NotFound { what: "session" })?;
        let removed = next.remove(pos);
        for s in &mut next {
            s.jump.retain(|j| *j != id);
        }
        self.commit(&mut guard, next)?;
        drop(guard);
        self.forget_credential(removed.auth.credential_id().map(str::to_owned));
        Ok(())
    }

    /// Renames folder `from` (and its subfolders) to `to`. Merges into `to` if
    /// it already has sessions. Fails with `notFound` if `from` is empty of sessions.
    pub fn folder_rename(&self, from: &str, to: &str) -> Result<()> {
        let from = normalize_folder(from)?;
        let to = normalize_folder(to)?;
        if from.is_empty() || to.is_empty() {
            return Err(StoreError::invalid(
                "Folder names must not be empty; the root cannot be renamed.",
            ));
        }
        self.remap_folders(&from, |rest| join_folder(&to, rest))
    }

    /// Deletes a folder: its sessions and subfolders move up to its parent.
    pub fn folder_delete(&self, path: &str) -> Result<()> {
        let path = normalize_folder(path)?;
        if path.is_empty() {
            return Err(StoreError::invalid("The root folder cannot be deleted."));
        }
        let parent = path
            .rsplit_once('/')
            .map(|(p, _)| p)
            .unwrap_or("")
            .to_string();
        self.remap_folders(&path, |rest| join_folder(&parent, rest))
    }

    /// Applies `map(rest)` to every session in `prefix` or below, where `rest`
    /// is the part of the folder after `prefix` ("" for `prefix` itself).
    fn remap_folders(&self, prefix: &str, map: impl Fn(&str) -> String) -> Result<()> {
        let mut guard = self.lock();
        let mut next = guard.clone();
        let mut hit = false;
        let sub = format!("{prefix}/");
        for s in &mut next {
            let rest = if s.folder == prefix {
                ""
            } else if let Some(r) = s.folder.strip_prefix(&sub) {
                r
            } else {
                continue;
            };
            hit = true;
            s.folder = normalize_folder(&map(rest))?;
        }
        if !hit {
            return Err(StoreError::NotFound { what: "folder" });
        }
        self.commit(&mut guard, next)
    }

    /// Stores a secret (password or key passphrase) for a session in the OS
    /// store, links it and returns the new credential id. Any previous
    /// credential of the session is deleted afterwards.
    pub fn set_credential(&self, session_id: &str, secret: SecretString) -> Result<String> {
        let id = parse_id("sessionId", session_id)?;
        let mut guard = self.lock();
        let mut next = guard.clone();
        let s = next
            .iter_mut()
            .find(|x| x.id == id)
            .ok_or(StoreError::NotFound { what: "session" })?;
        if !s.auth.supports_credential() {
            return Err(StoreError::invalid(
                "This session's authentication method does not use a saved secret.",
            ));
        }
        let old = s.auth.credential_id().map(str::to_owned);
        let cred = self.secrets.set(&id, secret)?;
        s.auth.set_credential_id(Some(cred.clone()));
        if let Err(e) = self.commit(&mut guard, next) {
            self.forget_credential(Some(cred));
            return Err(e);
        }
        drop(guard);
        self.forget_credential(old);
        Ok(cred)
    }

    /// Deletes a session's saved secret from the OS store and unlinks it.
    /// The secret is deleted first, so a failure never leaves it behind silently.
    pub fn clear_credential(&self, session_id: &str) -> Result<()> {
        let id = parse_id("sessionId", session_id)?;
        let mut guard = self.lock();
        let mut next = guard.clone();
        let s = next
            .iter_mut()
            .find(|x| x.id == id)
            .ok_or(StoreError::NotFound { what: "session" })?;
        let Some(old) = s.auth.credential_id().map(str::to_owned) else {
            return Ok(());
        };
        self.secrets.delete(&old)?;
        s.auth.set_credential_id(None);
        self.commit(&mut guard, next)
    }

    /// Inserts imported sessions in one write. Empty ids are minted; supplied
    /// ids must be valid and unused (so jump lists can refer to other items in
    /// the batch). Names are de-duplicated per folder with " (2)", " (3)", ...
    /// Secrets go to the OS store; on any failure nothing is kept.
    pub fn bulk_insert(&self, items: Vec<ImportItem>) -> Result<Vec<Session>> {
        let mut guard = self.lock();
        let mut next = guard.clone();
        let mut ids: HashSet<String> = next.iter().map(|s| s.id.clone()).collect();
        let mut taken: HashSet<(String, String)> = next
            .iter()
            .map(|s| (s.folder.clone(), s.name.to_lowercase()))
            .collect();
        let mut pending = Vec::with_capacity(items.len());
        for item in items {
            let mut s = item.session;
            s.normalize()?;
            s.id = if s.id.is_empty() {
                new_id()
            } else {
                parse_id("id", &s.id)?
            };
            if !ids.insert(s.id.clone()) {
                return Err(StoreError::AlreadyExists(
                    "An imported session id is already in use.".into(),
                ));
            }
            s.auth.set_credential_id(None);
            if item.secret.is_some() && !s.auth.supports_credential() {
                return Err(StoreError::invalid(
                    "A secret was supplied for a session that does not use one.",
                ));
            }
            s.name = unique_name(&s.name, &s.folder, &mut taken);
            pending.push((next.len(), item.secret));
            next.push(s);
        }
        validate_graph(&next)?;

        let mut created = Vec::new();
        for (idx, secret) in pending.iter_mut() {
            let Some(secret) = secret.take() else {
                continue;
            };
            let s = &mut next[*idx];
            match self.secrets.set(&s.id, secret) {
                Ok(cred) => {
                    s.auth.set_credential_id(Some(cred.clone()));
                    created.push(cred);
                }
                Err(e) => {
                    created
                        .into_iter()
                        .for_each(|c| self.forget_credential(Some(c)));
                    return Err(e);
                }
            }
        }
        let inserted: Vec<Session> = pending.iter().map(|(i, _)| next[*i].clone()).collect();
        if let Err(e) = self.commit(&mut guard, next) {
            created
                .into_iter()
                .for_each(|c| self.forget_credential(Some(c)));
            return Err(e);
        }
        Ok(inserted)
    }
}

fn join_folder(base: &str, rest: &str) -> String {
    match (base.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (false, true) => base.to_string(),
        (false, false) => format!("{base}/{rest}"),
    }
}

/// Returns `name`, or `name (n)` with the smallest free n, within `folder`
/// (case-insensitive), and records it as taken.
fn unique_name(name: &str, folder: &str, taken: &mut HashSet<(String, String)>) -> String {
    let mut candidate = name.to_string();
    let mut n = 2u32;
    while taken.contains(&(folder.to_string(), candidate.to_lowercase())) {
        let suffix = format!(" ({n})");
        let mut base = name.to_string();
        while base.len() + suffix.len() > MAX_NAME_LEN {
            base.pop();
        }
        candidate = format!("{}{suffix}", base.trim_end());
        n += 1;
    }
    taken.insert((folder.to_string(), candidate.to_lowercase()));
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AuthConfig, Forward, ForwardKind};
    use crate::secrets::memory::MemoryBackend;
    use secrecy::ExposeSecret;
    use std::fs;
    use std::sync::Arc;

    struct Fixture {
        dir: tempfile::TempDir,
        backend: Arc<MemoryBackend>,
        store: SessionStore,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(MemoryBackend::new());
        let store = SessionStore::open(
            dir.path().join("cfg"),
            Secrets::with_backend(backend.clone()),
        )
        .unwrap();
        Fixture {
            dir,
            backend,
            store,
        }
    }

    impl Fixture {
        fn reopen(&self) -> Result<SessionStore> {
            SessionStore::open(
                self.dir.path().join("cfg"),
                Secrets::with_backend(self.backend.clone()),
            )
        }
        fn file(&self) -> PathBuf {
            self.dir.path().join("cfg").join(SESSIONS_FILE)
        }
    }

    fn pw_session(name: &str) -> Session {
        let mut s = Session::new(name, "host.example", "me");
        s.auth = AuthConfig::Password {
            credential_id: None,
        };
        s
    }

    #[test]
    fn missing_file_is_empty_and_save_creates_it() {
        let f = fixture();
        assert!(f.store.list().is_empty());
        assert!(!f.file().exists());
        let s = f.store.save(Session::new("a", "a.example", "u")).unwrap();
        assert!(uuid::Uuid::parse_str(&s.id).is_ok());
        let raw: Value = serde_json::from_slice(&fs::read(f.file()).unwrap()).unwrap();
        assert_eq!(raw["version"], SESSIONS_VERSION);
        assert_eq!(raw["sessions"][0]["id"], s.id.as_str());
        let again = f.reopen().unwrap();
        assert_eq!(again.list(), vec![s.clone()]);
        assert_eq!(again.get(&s.id).unwrap(), s);
    }

    #[cfg(unix)]
    #[test]
    fn file_and_dir_are_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        f.store.save(Session::new("a", "a", "")).unwrap();
        let fm = fs::metadata(f.file()).unwrap().permissions().mode();
        let dm = fs::metadata(f.dir.path().join("cfg"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(fm & 0o777, 0o600);
        assert_eq!(dm & 0o777, 0o700);
    }

    #[test]
    fn update_requires_existing_id() {
        let f = fixture();
        let mut s = Session::new("a", "a", "");
        s.id = new_id();
        assert_eq!(
            f.store.save(s).unwrap_err().code(),
            crate::ErrorCode::NotFound
        );
        let mut s = Session::new("a", "a", "");
        s.id = "garbage".into();
        assert_eq!(
            f.store.save(s).unwrap_err().code(),
            crate::ErrorCode::InvalidInput
        );
        assert_eq!(
            f.store.get(&new_id()).unwrap_err().code(),
            crate::ErrorCode::NotFound
        );
    }

    #[test]
    fn save_updates_and_validates() {
        let f = fixture();
        let mut s = f.store.save(Session::new("a", "a", "")).unwrap();
        s.port = 2222;
        s.folder = "/Prod\\eu/".into();
        let s2 = f.store.save(s.clone()).unwrap();
        assert_eq!(s2.port, 2222);
        assert_eq!(s2.folder, "Prod/eu");
        assert_eq!(f.store.list().len(), 1);
        let mut bad = s2.clone();
        bad.host = String::new();
        assert!(f.store.save(bad).is_err());
        assert_eq!(f.store.get(&s.id).unwrap(), s2);
    }

    #[test]
    fn frontend_cannot_set_credential_id() {
        let f = fixture();
        let a = f.store.save(pw_session("a")).unwrap();
        let cred_a = f
            .store
            .set_credential(&a.id, SecretString::from("pw-a"))
            .unwrap();
        // New session claiming a's credential.
        let mut b = pw_session("b");
        b.auth = AuthConfig::Password {
            credential_id: Some(cred_a.clone()),
        };
        let b = f.store.save(b).unwrap();
        assert_eq!(b.auth.credential_id(), None);
        // Update of b claiming a's credential.
        let mut b2 = b.clone();
        b2.auth = AuthConfig::Password {
            credential_id: Some(cred_a.clone()),
        };
        assert_eq!(f.store.save(b2).unwrap().auth.credential_id(), None);
        // Update of a without credentialId keeps it.
        let mut a2 = a.clone();
        a2.name = "renamed".into();
        assert_eq!(
            f.store.save(a2).unwrap().auth.credential_id(),
            Some(cred_a.as_str())
        );
    }

    #[test]
    fn changing_host_port_or_user_drops_and_deletes_credential() {
        type Edit = Box<dyn Fn(&mut Session)>;
        let edits: Vec<Edit> = vec![
            Box::new(|s| s.host = "other.example".into()),
            Box::new(|s| s.port = 2222),
            Box::new(|s| s.user = "root".into()),
        ];
        for edit in edits {
            let f = fixture();
            let a = f.store.save(pw_session("a")).unwrap();
            let cred = f
                .store
                .set_credential(&a.id, SecretString::from("pw"))
                .unwrap();
            let mut m = f.store.get(&a.id).unwrap();
            edit(&mut m);
            let m = f.store.save(m).unwrap();
            assert_eq!(m.auth.credential_id(), None);
            assert!(f.store.secrets().get(&cred).is_err());
            assert!(f.backend.is_empty());
        }
    }

    #[test]
    fn changing_auth_kind_drops_and_deletes_credential() {
        let f = fixture();
        let a = f.store.save(pw_session("a")).unwrap();
        let cred = f
            .store
            .set_credential(&a.id, SecretString::from("pw"))
            .unwrap();
        let mut k = f.store.get(&a.id).unwrap();
        k.auth = AuthConfig::Key {
            key_path: "~/.ssh/id".into(),
            cert_path: None,
            credential_id: None,
        };
        let k = f.store.save(k).unwrap();
        assert_eq!(k.auth.credential_id(), None);
        assert!(f.store.secrets().get(&cred).is_err());
        assert!(f.backend.is_empty());
    }

    #[test]
    fn credentials_set_replace_clear() {
        let f = fixture();
        let a = f.store.save(pw_session("a")).unwrap();
        let c1 = f
            .store
            .set_credential(&a.id, SecretString::from("one"))
            .unwrap();
        let c2 = f
            .store
            .set_credential(&a.id, SecretString::from("two"))
            .unwrap();
        assert_ne!(c1, c2);
        assert_eq!(f.backend.len(), 1);
        assert_eq!(f.store.secrets().get(&c2).unwrap().expose_secret(), "two");
        assert_eq!(
            f.reopen().unwrap().get(&a.id).unwrap().auth.credential_id(),
            Some(c2.as_str())
        );
        let raw = fs::read_to_string(f.file()).unwrap();
        assert!(!raw.contains("two") && !raw.contains("one"));

        f.store.clear_credential(&a.id).unwrap();
        assert!(f.backend.is_empty());
        assert_eq!(f.store.get(&a.id).unwrap().auth.credential_id(), None);
        f.store.clear_credential(&a.id).unwrap();

        let agent = f.store.save(Session::new("g", "g", "")).unwrap();
        assert_eq!(
            f.store
                .set_credential(&agent.id, SecretString::from("x"))
                .unwrap_err()
                .code(),
            crate::ErrorCode::InvalidInput
        );
        assert_eq!(
            f.store
                .set_credential(&new_id(), SecretString::from("x"))
                .unwrap_err()
                .code(),
            crate::ErrorCode::NotFound
        );
    }

    #[test]
    fn credential_store_unavailable_changes_nothing() {
        let f = fixture();
        let a = f.store.save(pw_session("a")).unwrap();
        f.backend.set_unavailable(true);
        let e = f
            .store
            .set_credential(&a.id, SecretString::from("pw"))
            .unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::StoreUnavailable);
        assert_eq!(f.store.get(&a.id).unwrap().auth.credential_id(), None);
    }

    #[test]
    fn delete_removes_credential_and_jump_refs() {
        let f = fixture();
        let bastion = f.store.save(pw_session("bastion")).unwrap();
        let cred = f
            .store
            .set_credential(&bastion.id, SecretString::from("pw"))
            .unwrap();
        let mut t = Session::new("target", "t", "");
        t.jump = vec![bastion.id.clone()];
        let t = f.store.save(t).unwrap();
        f.store.delete(&bastion.id).unwrap();
        assert!(f.store.get(&bastion.id).is_err());
        assert!(f.store.get(&t.id).unwrap().jump.is_empty());
        assert!(f.store.secrets().get(&cred).is_err());
        assert_eq!(
            f.store.delete(&bastion.id).unwrap_err().code(),
            crate::ErrorCode::NotFound
        );
        assert!(f.reopen().unwrap().get(&t.id).unwrap().jump.is_empty());
    }

    #[test]
    fn jump_validation_on_save() {
        let f = fixture();
        let a = f.store.save(Session::new("a", "a", "")).unwrap();
        let mut b = Session::new("b", "b", "");
        b.jump = vec![a.id.clone()];
        let b = f.store.save(b).unwrap();
        // a -> b would close the loop a -> b -> a.
        let mut a2 = a.clone();
        a2.jump = vec![b.id.clone()];
        assert_eq!(
            f.store.save(a2).unwrap_err().code(),
            crate::ErrorCode::InvalidInput
        );
        let mut a3 = a.clone();
        a3.jump = vec![a.id.clone()];
        assert!(f.store.save(a3).is_err());
        let mut c = Session::new("c", "c", "");
        c.jump = vec![new_id()];
        assert!(f.store.save(c).is_err());
        assert!(f.store.get(&a.id).unwrap().jump.is_empty());
    }

    #[test]
    fn folder_rename_and_delete() {
        let f = fixture();
        let mk = |name: &str, folder: &str| {
            let mut s = Session::new(name, "h", "");
            s.folder = folder.into();
            f.store.save(s).unwrap()
        };
        let a = mk("a", "Prod");
        let b = mk("b", "Prod/eu");
        let c = mk("c", "Production");
        let d = mk("d", "");

        f.store.folder_rename("Prod", "Live/").unwrap();
        assert_eq!(f.store.get(&a.id).unwrap().folder, "Live");
        assert_eq!(f.store.get(&b.id).unwrap().folder, "Live/eu");
        assert_eq!(f.store.get(&c.id).unwrap().folder, "Production");
        assert_eq!(f.store.get(&d.id).unwrap().folder, "");
        assert_eq!(
            f.store.folder_rename("Prod", "X").unwrap_err().code(),
            crate::ErrorCode::NotFound
        );
        assert!(f.store.folder_rename("Live", "").is_err());
        assert!(f.store.folder_rename("Live", "a/../b").is_err());
        let deep = vec!["x"; crate::model::MAX_FOLDER_DEPTH].join("/");
        assert!(f.store.folder_rename("Live", &deep).is_err());
        assert_eq!(f.store.get(&b.id).unwrap().folder, "Live/eu");

        // Delete "Live": a moves to root, b to "eu".
        f.store.folder_delete("Live").unwrap();
        assert_eq!(f.store.get(&a.id).unwrap().folder, "");
        assert_eq!(f.store.get(&b.id).unwrap().folder, "eu");
        mk("e", "Production/old/x");
        f.store.folder_delete("Production/old").unwrap();
        assert!(f
            .store
            .list()
            .iter()
            .any(|s| s.name == "e" && s.folder == "Production/x"));
        assert!(f.store.folder_delete("").is_err());
        assert_eq!(
            f.store.folder_delete("Nope").unwrap_err().code(),
            crate::ErrorCode::NotFound
        );
        let reopened = f.reopen().unwrap();
        assert_eq!(reopened.get(&b.id).unwrap().folder, "eu");
    }

    #[test]
    fn bulk_insert_dedupes_names_and_links_jumps() {
        let f = fixture();
        f.store.save(Session::new("web", "h", "")).unwrap();
        let bastion_id = new_id();
        let mut bastion = pw_session("bastion");
        bastion.id = bastion_id.clone();
        let mut t1 = Session::new("web", "t1", "");
        t1.jump = vec![bastion_id.clone()];
        let t2 = Session::new("WEB", "t2", "");
        let mut other = Session::new("web", "t3", "");
        other.folder = "Imported".into();
        let out = f
            .store
            .bulk_insert(vec![
                ImportItem {
                    session: t1,
                    secret: None,
                },
                ImportItem {
                    session: bastion,
                    secret: Some(SecretString::from("bastion-pw")),
                },
                ImportItem {
                    session: t2,
                    secret: None,
                },
                ImportItem {
                    session: other,
                    secret: None,
                },
            ])
            .unwrap();
        let names: Vec<_> = out.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["web (2)", "bastion", "WEB (3)", "web"]);
        assert_eq!(out[0].jump, vec![bastion_id.clone()]);
        let cred = out[1].auth.credential_id().unwrap();
        assert_eq!(
            f.store.secrets().get(cred).unwrap().expose_secret(),
            "bastion-pw"
        );
        assert_eq!(f.reopen().unwrap().list().len(), 5);
        assert!(!fs::read_to_string(f.file()).unwrap().contains("bastion-pw"));
    }

    #[test]
    fn bulk_insert_is_all_or_nothing() {
        let f = fixture();
        let existing = f.store.save(Session::new("x", "x", "")).unwrap();
        // Duplicate id.
        let mut dup = Session::new("d", "d", "");
        dup.id = existing.id.clone();
        let e = f
            .store
            .bulk_insert(vec![
                ImportItem {
                    session: pw_session("ok"),
                    secret: Some(SecretString::from("s")),
                },
                ImportItem {
                    session: dup,
                    secret: None,
                },
            ])
            .unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::AlreadyExists);
        assert_eq!(f.store.list().len(), 1);
        assert!(f.backend.is_empty());
        // Unknown jump id.
        let mut j = Session::new("j", "j", "");
        j.jump = vec![new_id()];
        assert!(f
            .store
            .bulk_insert(vec![ImportItem {
                session: j,
                secret: None
            }])
            .is_err());
        // Store unavailable: secrets already stored are rolled back.
        f.backend.set_unavailable(true);
        let e = f
            .store
            .bulk_insert(vec![ImportItem {
                session: pw_session("p"),
                secret: Some(SecretString::from("s")),
            }])
            .unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::StoreUnavailable);
        assert_eq!(f.store.list().len(), 1);
    }

    #[test]
    fn unique_name_truncates_to_limit() {
        let mut taken = HashSet::new();
        let long = "n".repeat(MAX_NAME_LEN);
        let a = unique_name(&long, "", &mut taken);
        let b = unique_name(&long, "", &mut taken);
        assert_eq!(a, long);
        assert!(b.ends_with(" (2)") && b.len() <= MAX_NAME_LEN);
    }

    #[test]
    fn corrupt_file_is_kept_and_backed_up() {
        let f = fixture();
        f.store.save(Session::new("a", "a", "")).unwrap();
        fs::write(f.file(), b"{ this is not json").unwrap();
        let e = f.reopen().err().unwrap();
        assert_eq!(e.code(), crate::ErrorCode::Internal);
        let msg = e.to_string();
        assert!(msg.contains("sessions.json.corrupt-"), "{msg}");
        // Original untouched; a backup with identical bytes exists.
        assert_eq!(fs::read(f.file()).unwrap(), b"{ this is not json");
        let StoreError::Corrupt {
            backup: Some(name), ..
        } = e
        else {
            panic!("expected Corrupt")
        };
        assert_eq!(
            fs::read(f.dir.path().join("cfg").join(name)).unwrap(),
            b"{ this is not json"
        );
    }

    #[test]
    fn semantically_invalid_file_is_corrupt() {
        let f = fixture();
        let a = new_id();
        let b = new_id();
        let looped = serde_json::json!({ "version": 1, "sessions": [
            { "id": a, "name": "a", "folder": "", "host": "a", "port": 22, "user": "",
              "auth": { "kind": "agent" }, "jump": [b] },
            { "id": b, "name": "b", "folder": "", "host": "b", "port": 22, "user": "",
              "auth": { "kind": "agent" }, "jump": [a] },
        ]});
        fs::write(f.file(), serde_json::to_vec(&looped).unwrap()).unwrap();
        assert!(matches!(f.reopen(), Err(StoreError::Corrupt { .. })));

        let with_secret = serde_json::json!({ "version": 1, "sessions": [
            { "id": a, "host": "a", "port": 22,
              "auth": { "kind": "password", "password": "hunter2" } },
        ]});
        fs::write(f.file(), serde_json::to_vec(&with_secret).unwrap()).unwrap();
        let e = f.reopen().err().unwrap();
        assert!(!e.to_string().contains("hunter2"));
    }

    #[test]
    fn newer_version_is_refused_untouched() {
        let f = fixture();
        let body = br#"{"version": 99, "sessions": []}"#;
        fs::write(f.file(), body).unwrap();
        let e = f.reopen().err().unwrap();
        assert_eq!(e.code(), crate::ErrorCode::Unsupported);
        assert_eq!(fs::read(f.file()).unwrap(), body);
    }

    #[test]
    fn oversized_file_is_refused() {
        let f = fixture();
        let file = fs::File::create(f.file()).unwrap();
        file.set_len(MAX_SESSIONS_FILE_BYTES + 1).unwrap();
        assert!(matches!(f.reopen(), Err(StoreError::TooLarge { .. })));
        assert_eq!(
            fs::metadata(f.file()).unwrap().len(),
            MAX_SESSIONS_FILE_BYTES + 1
        );
    }

    #[test]
    fn migrates_v1_to_v2_turning_folder_tracking_on_once() {
        let f = fixture();
        let id = f
            .store
            .save(Session::new("a", "a.example", "u"))
            .unwrap()
            .id;
        let mut raw: Value = serde_json::from_slice(&fs::read(f.file()).unwrap()).unwrap();
        raw["version"] = Value::from(1u64);
        raw["sessions"][0]["followCwd"] = Value::from(false);
        fs::write(f.file(), serde_json::to_vec(&raw).unwrap()).unwrap();

        let store = f.reopen().unwrap();
        let mut s = store.get(&id).unwrap();
        assert!(s.follow_cwd);
        // Switching it off afterwards is kept.
        s.follow_cwd = false;
        store.save(s).unwrap();
        assert!(!f.reopen().unwrap().get(&id).unwrap().follow_cwd);
    }

    #[test]
    fn migrates_v0_to_v1() {
        let f = fixture();
        let bastion = "11111111-1111-4111-8111-111111111111";
        let app = "22222222-2222-4222-8222-222222222222";
        let v0 = serde_json::json!([
            { "id": bastion, "name": "bastion", "folder": "Infra", "host": "bastion.example",
              "port": 22, "user": "ops",
              "auth": { "kind": "agent", "keyPath": null, "certPath": null, "credentialId": null },
              "jump": [], "forwards": [], "env": null, "followCwd": false,
              "x11": false, "agentForward": false, "legacyAlgos": false },
            { "id": app, "name": "app-prod-01", "folder": "Production",
              "host": "10.2.0.14", "port": 22, "user": "deploy",
              "auth": { "kind": "cert", "keyPath": "~/.ssh/id_ed25519",
                        "certPath": "~/.ssh/id_ed25519-cert.pub", "credentialId": null },
              "jump": [bastion],
              "forwards": [
                  { "kind": "local", "bind": "127.0.0.1:5432", "target": "app-db-01:5432", "autoStart": false },
                  { "kind": "dynamic", "bind": "[::1]:1080", "autoStart": true }
              ],
              "env": "production", "followCwd": true,
              "x11": false, "agentForward": false, "legacyAlgos": false, "startupCommand": null }
        ]);
        let original = serde_json::to_vec_pretty(&v0).unwrap();
        fs::write(f.file(), &original).unwrap();
        let store = f.reopen().unwrap();
        let s = store.get(app).unwrap();
        assert_eq!(
            s.auth,
            AuthConfig::Key {
                key_path: "~/.ssh/id_ed25519".into(),
                cert_path: Some("~/.ssh/id_ed25519-cert.pub".into()),
                credential_id: None
            }
        );
        assert_eq!(s.jump, vec![bastion.to_string()]);
        assert_eq!(s.env, Some(crate::model::Env::Production));
        assert_eq!(s.forwards.len(), 2);
        let Forward {
            kind,
            bind_host,
            bind_port,
            target_host,
            target_port,
            ..
        } = &s.forwards[0];
        assert_eq!(*kind, ForwardKind::Local);
        assert_eq!((bind_host.as_str(), *bind_port), ("127.0.0.1", 5432));
        assert_eq!(
            (target_host.as_deref(), *target_port),
            (Some("app-db-01"), Some(5432))
        );
        assert_eq!(s.forwards[1].bind_host, "::1");
        assert!(s.forwards[1].auto_start);
        assert_eq!(store.get(bastion).unwrap().auth, AuthConfig::Agent {});

        // Migrated file persisted at the current version, original backed up.
        let raw: Value = serde_json::from_slice(&fs::read(f.file()).unwrap()).unwrap();
        assert_eq!(raw["version"], SESSIONS_VERSION);
        let backups: Vec<_> = fs::read_dir(f.dir.path().join("cfg"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("sessions.json.v0-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read(f.dir.path().join("cfg").join(&backups[0])).unwrap(),
            original
        );
        // Forward ids minted during migration are stable across reloads.
        assert_eq!(f.reopen().unwrap().get(app).unwrap(), s);
    }

    #[test]
    fn concurrent_saves_are_all_persisted() {
        let f = fixture();
        let store = Arc::new(f.store);
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for i in 0..10 {
                        store
                            .save(Session::new(&format!("s{t}-{i}"), "h", ""))
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(store.list().len(), 80);
        let reopened = SessionStore::open(
            f.dir.path().join("cfg"),
            Secrets::with_backend(f.backend.clone()),
        )
        .unwrap();
        assert_eq!(reopened.list().len(), 80);
    }
}
