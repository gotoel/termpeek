//! Sharing saved connections with another Termpeek user.
//!
//! The file is encrypted with age (its passphrase format, so `age -d` opens it
//! too) under a code made here, shown once and never stored. It holds addresses
//! only: no password, key, key path, credential id or startup command. What
//! comes back in is untrusted: nothing that weakens security is switched on.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, Window};
use tauri_plugin_dialog::DialogExt;
use termpeek_store::{AuthConfig, Env, Forward, ForwardKind, ImportItem, Session};

use super::error::{AppError, AppResult, ErrorCode};
use super::types::{Id, ImportCandidate, ImportPreview, ImportResult, ImportToken};
use super::validate as v;
use crate::app::{blocking, AppCore};

const FORMAT: &str = "termpeek-connections";
const VERSION: u32 = 1;
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_SHARED: usize = 2000;
/// Highest scrypt cost accepted from a file (2^20: about a second, 1 GB).
const MAX_WORK: u8 = 20;
/// Crockford's base 32: no I, L, O or U, so it can be read out loud.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LEN: usize = 20;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareFile {
    format: String,
    version: u32,
    sessions: Vec<Shared>,
}

/// Field by field on purpose: a new `Session` field is not shared until it is
/// added here.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shared {
    name: String,
    #[serde(default)]
    folder: String,
    host: String,
    port: u16,
    #[serde(default)]
    user: String,
    /// agent, key, password or interactive.
    #[serde(default)]
    auth: String,
    /// Positions in the list, first hop first.
    #[serde(default)]
    jump: Vec<usize>,
    /// Here only because the receiver needs it to connect.
    #[serde(default)]
    jump_only: bool,
    #[serde(default)]
    forwards: Vec<SharedForward>,
    #[serde(default)]
    env: Option<Env>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    color: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedForward {
    kind: ForwardKind,
    bind_port: u16,
    #[serde(default)]
    target_host: Option<String>,
    #[serde(default)]
    target_port: Option<u16>,
}

/// A file picked for import; the sessions once the code was right.
pub struct ShareImport {
    path: PathBuf,
    sessions: Option<Arc<Vec<Shared>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareExported {
    /// Shown once. The only secret that is meant to reach the window: it is
    /// made for this file and the user has to pass it on.
    pub code: String,
    pub count: u32,
}

/// 100 random bits, as XXXX-XXXX-XXXX-XXXX-XXXX.
fn new_code() -> String {
    let mut out = String::new();
    // A v4 uuid is 122 bits from the system's generator; bytes 6 and 8 have fixed bits.
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let random = a.as_bytes().iter().chain(b.as_bytes()).enumerate();
    for (_, byte) in random
        .filter(|(i, _)| !matches!(i % 16, 6 | 8))
        .take(CODE_LEN)
    {
        if out.len() % 5 == 4 {
            out.push('-');
        }
        out.push(char::from(ALPHABET[usize::from(byte % 32)]));
    }
    out
}

/// Typed by hand: case, spaces, dashes and look-alikes do not matter.
fn read_code(typed: &str) -> SecretString {
    typed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect::<String>()
        .into()
}

fn encrypt(file: &ShareFile, code: &str) -> AppResult<Vec<u8>> {
    let failed = || AppError::internal("The connections could not be encrypted.");
    let json = serde_json::to_vec(file).map_err(|_| failed())?;
    let mut out = Vec::new();
    let mut w = age::Encryptor::with_user_passphrase(read_code(code))
        .wrap_output(&mut out)
        .map_err(|_| failed())?;
    w.write_all(&json).map_err(|_| failed())?;
    w.finish().map_err(|_| failed())?;
    Ok(out)
}

fn decrypt(bytes: &[u8], code: &SecretString) -> AppResult<Vec<Shared>> {
    let not_ours = || AppError::invalid("This is not a file with shared Termpeek connections.");
    let d = age::Decryptor::new(bytes).map_err(|_| not_ours())?;
    if !d.is_scrypt() {
        return Err(not_ours());
    }
    let mut id = age::scrypt::Identity::new(read_code(code.expose_secret()));
    id.set_max_work_factor(MAX_WORK);
    let r = d
        .decrypt(std::iter::once(&id as &dyn age::Identity))
        .map_err(|e| match e {
            age::DecryptError::ExcessiveWork { .. } => not_ours(),
            _ => AppError::new(ErrorCode::AuthFailed, "The code does not fit this file."),
        })?;
    let mut json = Vec::new();
    r.take(MAX_FILE)
        .read_to_end(&mut json)
        .map_err(|_| AppError::invalid("The file is damaged."))?;
    let f: ShareFile = serde_json::from_slice(&json).map_err(|_| not_ours())?;
    if f.format != FORMAT || f.sessions.len() > MAX_SHARED {
        return Err(not_ours());
    }
    if f.version > VERSION {
        return Err(AppError::invalid(
            "This file is from a newer Termpeek. Update Termpeek to open it.",
        ));
    }
    Ok(f.sessions)
}

/// The chosen sessions and the jump hosts they need.
fn collect(all: &[Session], ids: &[String], with_users: bool) -> AppResult<Vec<Shared>> {
    let by_id: HashMap<&str, &Session> = all.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut order: Vec<&Session> = Vec::new();
    let mut seen = HashSet::new();
    for id in ids {
        let s = by_id
            .get(id.as_str())
            .ok_or_else(|| AppError::not_found("session"))?;
        if seen.insert(s.id.as_str()) {
            order.push(s);
        }
    }
    let chosen = order.len();
    let mut i = 0;
    while i < order.len() {
        for j in &order[i].jump {
            if let Some(s) = by_id.get(j.as_str()).filter(|s| seen.insert(s.id.as_str())) {
                order.push(s);
            }
        }
        i += 1;
    }
    let place: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    Ok(order
        .iter()
        .enumerate()
        .map(|(i, s)| Shared {
            name: s.name.clone(),
            folder: s.folder.clone(),
            host: s.host.clone(),
            port: s.port,
            user: if with_users {
                s.user.clone()
            } else {
                String::new()
            },
            auth: match s.auth {
                AuthConfig::Agent {} => "agent",
                AuthConfig::Key { .. } => "key",
                AuthConfig::Password { .. } => "password",
                AuthConfig::Interactive {} => "interactive",
            }
            .into(),
            jump: s
                .jump
                .iter()
                .filter_map(|j| place.get(j.as_str()).copied())
                .collect(),
            jump_only: i >= chosen,
            forwards: s
                .forwards
                .iter()
                .map(|f| SharedForward {
                    kind: f.kind,
                    bind_port: f.bind_port,
                    target_host: f.target_host.clone(),
                    target_port: f.target_port,
                })
                .collect(),
            env: s.env,
            icon: s.icon.clone(),
            color: s.color.clone(),
        })
        .collect())
}

/// Every host this session connects through, also those reached by its jump hosts.
fn route(shared: &[Shared], at: usize) -> Vec<String> {
    let mut seen = HashSet::from([at]);
    let mut queue: Vec<usize> = shared[at].jump.clone();
    let mut out = Vec::new();
    let mut i = 0;
    while i < queue.len() {
        let j = queue[i];
        i += 1;
        if let Some(s) = shared.get(j).filter(|_| seen.insert(j)) {
            out.push(format!("{}:{}", v::display(&s.host, 255), s.port));
            queue.extend(&s.jump);
        }
    }
    out
}

/// `None` if the user is missing: then `my_user` is needed.
fn to_session(s: &Shared, my_user: &str) -> Result<(Session, Vec<String>), String> {
    let mut notes = Vec::new();
    let user = if s.user.is_empty() { my_user } else { &s.user };
    let mut out = Session::new(&s.name, &s.host, user);
    out.port = s.port;
    out.folder = s.folder.clone();
    out.env = s.env;
    out.icon = s.icon.clone();
    out.color = s.color.clone();
    out.auth = match s.auth.as_str() {
        "password" => AuthConfig::Password {
            credential_id: None,
        },
        "interactive" => AuthConfig::Interactive {},
        "key" => {
            notes.push("uses a key file; choose yours in the session settings if your key is not in the SSH agent".into());
            AuthConfig::Agent {}
        }
        _ => AuthConfig::Agent {},
    };
    out.forwards = s
        .forwards
        .iter()
        .map(|f| Forward {
            id: String::new(),
            kind: f.kind,
            bind_host: termpeek_store::DEFAULT_BIND_HOST.into(),
            bind_port: f.bind_port,
            target_host: f.target_host.clone(),
            target_port: f.target_port,
            // Started by hand: a file must not open ports by itself.
            auto_start: false,
            allow_non_loopback: false,
        })
        .collect();
    if !out.forwards.is_empty() {
        notes.push("its tunnels start only when you start them".into());
    }
    out.normalize().map_err(|e| e.to_string())?;
    v::host("host", &out.host).map_err(|e| e.message)?;
    v::user("user", &out.user).map_err(|e| e.message)?;
    Ok((out, notes))
}

fn build(
    shared: &[Shared],
    selected: &HashSet<usize>,
    my_user: &str,
    existing: &[Session],
) -> (Vec<ImportItem>, ImportResult) {
    let mut result = ImportResult {
        imported: 0,
        skipped: 0,
        warnings: Vec::new(),
    };
    let mut ids: HashMap<usize, String> = HashMap::new();
    let mut items = Vec::new();
    // Selected ones, then the jump hosts those need.
    let mut queue: Vec<usize> = (0..shared.len()).filter(|i| selected.contains(i)).collect();
    let mut at = 0;
    while at < queue.len() {
        let i = queue[at];
        at += 1;
        let Some(s) = shared.get(i) else { continue };
        let label = v::display(&s.name, 80);
        if !selected.contains(&i) {
            // You may have this jump host already.
            if let Some(e) = existing.iter().find(|e| {
                e.host.eq_ignore_ascii_case(&s.host)
                    && e.port == s.port
                    && (s.user.is_empty() || e.user == s.user)
            }) {
                ids.insert(i, e.id.clone());
                continue;
            }
        }
        match to_session(s, my_user) {
            Ok((mut session, notes)) => {
                session.id = termpeek_store::new_id();
                ids.insert(i, session.id.clone());
                result.imported += 1;
                result
                    .warnings
                    .extend(notes.iter().map(|n| format!("{label}: {n}")));
                items.push((i, session));
                for &j in &s.jump {
                    if j < shared.len() && !queue.contains(&j) {
                        queue.push(j);
                    }
                }
            }
            Err(e) => {
                result.skipped += 1;
                result.warnings.push(format!("{label}: {e}"));
            }
        }
    }
    let items = items
        .into_iter()
        .map(|(i, mut session)| {
            let jump = &shared[i].jump;
            session.jump = jump.iter().filter_map(|j| ids.get(j).cloned()).collect();
            if session.jump.len() != jump.len() {
                result.warnings.push(format!(
                    "{}: a jump host is missing; check the session settings before connecting",
                    v::display(&session.name, 80)
                ));
            }
            ImportItem {
                session,
                secret: None,
            }
        })
        .collect();
    (items, result)
}

/// Writes the encrypted file and returns the code for it.
pub async fn share_export_to(
    core: &Arc<AppCore>,
    ids: Vec<Id>,
    with_users: bool,
    path: PathBuf,
) -> AppResult<ShareExported> {
    let sessions = collect(&core.sessions()?.list(), &ids, with_users)?;
    let count = u32::try_from(sessions.len()).unwrap_or(u32::MAX);
    let file = ShareFile {
        format: FORMAT.into(),
        version: VERSION,
        sessions,
    };
    blocking(move || {
        let code = new_code();
        let bytes = encrypt(&file, &code)?;
        std::fs::write(&path, bytes).map_err(|_| {
            AppError::new(
                ErrorCode::PermissionDenied,
                "The file could not be saved there.",
            )
        })?;
        Ok(ShareExported { code, count })
    })
    .await
}

fn check_ids(ids: &[Id]) -> AppResult<()> {
    if ids.is_empty() || ids.len() > MAX_SHARED {
        return Err(AppError::invalid(
            "sessionIds: choose at least one connection",
        ));
    }
    ids.iter()
        .try_for_each(|i| v::id("sessionIds", i).map(|_| ()))
}

pub fn register_share(core: &AppCore, owner: &str, path: PathBuf) -> ImportToken {
    ImportToken {
        token: core
            .shares
            .insert(
                owner,
                ShareImport {
                    path,
                    sessions: None,
                },
            )
            .to_string(),
    }
}

fn read_file(path: &Path) -> AppResult<Vec<u8>> {
    let unreadable = || AppError::new(ErrorCode::NotFound, "The file could not be read.");
    let f = std::fs::File::open(path).map_err(|_| unreadable())?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(unreadable());
    }
    let mut out = Vec::new();
    f.take(MAX_FILE + 1)
        .read_to_end(&mut out)
        .map_err(|_| unreadable())?;
    if out.len() as u64 > MAX_FILE {
        return Err(AppError::invalid("The file is too large."));
    }
    Ok(out)
}

pub async fn share_preview_impl(
    core: &Arc<AppCore>,
    owner: &str,
    token: Id,
    code: SecretString,
) -> AppResult<ImportPreview> {
    let id = v::id("token", &token)?;
    v::secret("code", code.expose_secret())?;
    let path = core.shares.with(owner, &id, |f| f.path.clone())?;
    let shared = Arc::new(blocking(move || decrypt(&read_file(&path)?, &code)).await?);
    let keep = shared.clone();
    core.shares
        .with(owner, &id, move |f| f.sessions = Some(keep))?;
    Ok(ImportPreview {
        candidates: shared
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.jump_only)
            .map(|(i, s)| {
                let problem = to_session(s, "user").err();
                // The file decides this, so it is shown before anything is added.
                let route = route(&shared, i);
                let through = (!route.is_empty()).then(|| {
                    format!(
                        "connects through {}, which is added too if you do not have it",
                        route.join(" and ")
                    )
                });
                ImportCandidate {
                    id: i.to_string(),
                    name: v::display(&s.name, 200),
                    folder: v::display(&s.folder, 400),
                    host: v::display(&s.host, 255),
                    port: s.port,
                    user: v::display(&s.user, 100),
                    supported: problem.is_none(),
                    warnings: problem.into_iter().chain(through).collect(),
                }
            })
            .collect(),
        warnings: Vec::new(),
        saved_passwords: 0,
        can_decrypt: false,
    })
}

pub async fn share_commit_impl(
    core: &Arc<AppCore>,
    owner: &str,
    token: Id,
    selected_ids: Vec<String>,
    user: String,
) -> AppResult<ImportResult> {
    let id = v::id("token", &token)?;
    if selected_ids.len() > MAX_SHARED {
        return Err(AppError::invalid("selectedIds: too many items"));
    }
    let selected: HashSet<usize> = selected_ids.iter().filter_map(|s| s.parse().ok()).collect();
    let shared = core
        .shares
        .with(owner, &id, |f| f.sessions.clone())?
        .ok_or_else(|| AppError::invalid("Enter the code first."))?;
    if selected
        .iter()
        .any(|i| shared.get(*i).is_some_and(|s| s.user.is_empty()))
    {
        v::user("user", &user)?;
    }
    let store = core.sessions()?;
    let (items, result) = build(&shared, &selected, &user, &store.list());
    blocking(move || store.bulk_insert(items).map_err(AppError::from)).await?;
    let _ = core.shares.take(owner, &id);
    Ok(result)
}

/// Asks where to save. `None` if the user cancelled.
#[tauri::command]
pub async fn share_export(
    core: State<'_, Arc<AppCore>>,
    app: AppHandle,
    window: Window,
    session_ids: Vec<Id>,
    with_users: bool,
) -> AppResult<Option<ShareExported>> {
    check_ids(&session_ids)?;
    let picked = blocking(move || {
        Ok(app
            .dialog()
            .file()
            .set_parent(&window)
            .set_title("Save shared connections")
            .set_file_name("connections.termpeek")
            .add_filter("Termpeek connections", &["termpeek"])
            .blocking_save_file())
    })
    .await?;
    match picked.and_then(|f| f.into_path().ok()) {
        Some(p) => share_export_to(&core, session_ids, with_users, p)
            .await
            .map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
pub async fn share_pick_file(
    core: State<'_, Arc<AppCore>>,
    app: AppHandle,
    window: Window,
) -> AppResult<Option<ImportToken>> {
    let parent = window.clone();
    let picked = blocking(move || {
        Ok(app
            .dialog()
            .file()
            .set_parent(&parent)
            .set_title("Open shared connections")
            .add_filter("Termpeek connections", &["termpeek"])
            .add_filter("All files", &["*"])
            .blocking_pick_file())
    })
    .await?;
    Ok(picked
        .and_then(|f| f.into_path().ok())
        .map(|p| register_share(&core, window.label(), p)))
}

#[tauri::command]
pub async fn share_preview(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    token: Id,
    code: SecretString,
) -> AppResult<ImportPreview> {
    share_preview_impl(&core, window.label(), token, code).await
}

#[tauri::command]
pub async fn share_commit(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    token: Id,
    selected_ids: Vec<String>,
    user: String,
) -> AppResult<ImportResult> {
    share_commit_impl(&core, window.label(), token, selected_ids, user).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: u8, name: &str) -> Session {
        let mut s = Session::new(name, &format!("{name}.example"), "me");
        s.id = format!("00000000-0000-4000-8000-0000000000{id:02}");
        s.folder = "Work/Web".into();
        s
    }

    fn sample() -> Vec<Session> {
        let mut web = session(1, "web");
        let jump = session(2, "jump");
        web.jump = vec![jump.id.clone()];
        web.auth = AuthConfig::Key {
            key_path: "/home/me/.ssh/very_private_name".into(),
            cert_path: None,
            credential_id: Some("00000000-0000-4000-8000-000000000099".into()),
        };
        web.startup_command = Some("export TOKEN=hunter2".into());
        web.agent_forward = true;
        web.x11 = true;
        web.forwards = vec![Forward {
            id: termpeek_store::new_id(),
            kind: ForwardKind::Local,
            bind_host: "0.0.0.0".into(),
            bind_port: 8080,
            target_host: Some("db".into()),
            target_port: Some(5432),
            auto_start: true,
            allow_non_loopback: true,
        }];
        vec![web, jump, session(3, "other")]
    }

    fn file(sessions: Vec<Shared>) -> ShareFile {
        ShareFile {
            format: FORMAT.into(),
            version: VERSION,
            sessions,
        }
    }

    #[test]
    fn every_host_on_the_way_is_named() {
        let mut all = sample();
        all[1].jump = vec![all[2].id.clone(), all[0].id.clone()];
        let shared = collect(&all, &[all[0].id.clone()], true).unwrap();
        assert_eq!(route(&shared, 0), ["jump.example:22", "other.example:22"]);
        assert!(route(&collect(&sample(), &[all[2].id.clone()], true).unwrap(), 0).is_empty());
    }

    #[test]
    fn only_addresses_are_shared() {
        let all = sample();
        let shared = collect(&all, &[all[0].id.clone()], true).unwrap();
        assert_eq!(shared.len(), 2, "the jump host comes along, others do not");
        assert!(shared[1].jump_only);
        let json = serde_json::to_string(&file(shared)).unwrap();
        for private in [
            "very_private_name",
            "hunter2",
            "000000000099",
            "other",
            "startup",
            "0.0.0.0",
            &all[0].id,
        ] {
            assert!(!json.contains(private), "{private} in {json}");
        }
        let json =
            serde_json::to_string(&collect(&all, &[all[0].id.clone()], false).unwrap()).unwrap();
        assert!(!json.contains("\"me\""));
        assert!(collect(&all, &["nope".into()], true).is_err());
    }

    #[test]
    fn round_trip_needs_the_code() {
        let all = sample();
        let code = new_code();
        assert_eq!(code.len(), 24);
        assert_ne!(code, new_code());
        let bytes = encrypt(
            &file(collect(&all, &[all[0].id.clone()], true).unwrap()),
            &code,
        )
        .unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("example"));
        let typed = code
            .to_lowercase()
            .replace('-', " ")
            .replace('0', "o")
            .replace('1', "l");
        let back = decrypt(&bytes, &typed.into()).unwrap();
        let wrong = decrypt(&bytes, &new_code().into()).err().unwrap();
        assert_eq!(wrong.code, ErrorCode::AuthFailed);
        assert!(decrypt(b"hello", &code.clone().into()).is_err());
        let mut cut = bytes.clone();
        cut.truncate(bytes.len() - 5);
        assert!(decrypt(&cut, &code.into()).is_err());

        let (items, r) = build(&back, &HashSet::from([0]), "", &[]);
        assert_eq!((items.len(), r.imported, r.skipped), (2, 2, 0));
        let web = &items[0].session;
        assert_eq!(web.jump, [items[1].session.id.clone()]);
        assert!(!web.agent_forward && !web.x11 && web.startup_command.is_none());
        assert_eq!(web.auth, AuthConfig::Agent {});
        let f = &web.forwards[0];
        assert!(!f.auto_start && !f.allow_non_loopback);
        assert_eq!(f.bind_host, "127.0.0.1");
        assert!(items.iter().all(|i| i.secret.is_none()));
        // A jump host you already have is used, not copied.
        let (items, _) = build(&back, &HashSet::from([0]), "", &all[1..2]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].session.jump, [all[1].id.clone()]);
    }

    #[test]
    fn hostile_entries_are_skipped() {
        let bad = |json: serde_json::Value| serde_json::from_value::<Shared>(json).unwrap();
        let list = vec![
            bad(
                serde_json::json!({"name": "a", "host": "-oProxyCommand=x", "port": 22, "user": "u"}),
            ),
            bad(serde_json::json!({"name": "b", "host": "ok", "port": 0, "user": "u"})),
            bad(
                serde_json::json!({"name": "c", "host": "ok", "port": 22, "user": "u", "jump": [2, 99, 3], "keyPath": "/etc/x"}),
            ),
            bad(
                serde_json::json!({"name": "d", "host": "ok2", "port": 22, "user": "u", "jump": [2]}),
            ),
        ];
        let (items, r) = build(&list, &HashSet::from([0, 1, 2]), "", &[]);
        assert_eq!((r.imported, r.skipped), (2, 2));
        assert_eq!(items.len(), 2);
    }
}
