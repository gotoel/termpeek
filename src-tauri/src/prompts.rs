//! Interactive prompts during connect, and saved credentials.
//!
//! [`UiPrompter`] implements termpeek-core's `Prompter` by emitting a `prompt`
//! event on the connection's channel and waiting for `prompt_reply`. Pending
//! prompts live in [`PromptTable`]:
//!
//! - ids are Rust-minted UUIDs and single-use: a reply consumes the entry
//!   whether or not it is accepted, so a wrong-kind reply fails closed;
//! - a reply must come from the window that owns the connection attempt;
//! - each prompt times out ([`crate::app::AppConfig::prompt_timeout`]); window
//!   close and a dropped connect future cancel it (the entry is removed and the
//!   waiting side sees "cancelled");
//! - `hostKeyChanged` is informational and can never be accepted (docs/security-requirements.md S5).
//!
//! [`StoreCredentials`] implements `CredentialSource` over termpeek-store: saved
//! secrets are read from the OS store by the credential id recorded in the
//! session (never one the frontend chose), and a secret the user asked to keep
//! is stored and linked to that same session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::ipc::types::{
    ConnEvent, ConnState, HopPrompt, InteractiveField as IpcField, Prompt, PromptReply,
};
use crate::ipc::{AppError, AppResult, ErrorCode};
use crate::registry::EventHub;

/// Most prompts waiting at once (across all connection attempts).
pub const MAX_PENDING_PROMPTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    HostKeyUnknown,
    /// Informational: only `reject` (dismiss) is a valid reply.
    HostKeyChanged,
    Secret,
    Interactive {
        fields: usize,
    },
}

struct Pending {
    owner: String,
    kind: Kind,
    /// `None` for informational prompts nobody waits on.
    tx: Option<oneshot::Sender<PromptReply>>,
    expires: Instant,
}

#[derive(Default)]
pub struct PromptTable {
    inner: Mutex<HashMap<Uuid, Pending>>,
}

impl PromptTable {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Pending>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn register(
        &self,
        owner: &str,
        kind: Kind,
        tx: Option<oneshot::Sender<PromptReply>>,
        ttl: Duration,
    ) -> Option<Uuid> {
        let mut map = self.lock();
        let now = Instant::now();
        map.retain(|_, p| p.expires > now);
        if map.len() >= MAX_PENDING_PROMPTS {
            return None;
        }
        let id = Uuid::new_v4();
        map.insert(
            id,
            Pending {
                owner: owner.to_string(),
                kind,
                tx,
                expires: now + ttl,
            },
        );
        Some(id)
    }

    fn remove(&self, id: &Uuid) {
        self.lock().remove(id);
    }

    /// Cancels every prompt of a window (window closed).
    pub fn cancel_owner(&self, owner: &str) {
        self.lock().retain(|_, p| p.owner != owner);
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Routes a `prompt_reply`. The entry is consumed before the reply is
    /// checked, so every id works at most once.
    pub fn reply(&self, owner: &str, id: &Uuid, reply: PromptReply) -> AppResult<()> {
        let gone = || {
            AppError::new(
                ErrorCode::NotFound,
                "The prompt was not found or has expired.",
            )
        };
        let pending = {
            let mut map = self.lock();
            match map.get(id) {
                // A foreign window must not be able to burn someone else's prompt.
                Some(p) if p.owner == owner => {}
                _ => return Err(gone()),
            }
            map.remove(id).ok_or_else(gone)?
        };
        if pending.expires <= Instant::now() {
            return Err(gone());
        }
        let ok = match (pending.kind, &reply) {
            (_, PromptReply::Reject) => true,
            (Kind::HostKeyUnknown, PromptReply::Accept { .. }) => true,
            (Kind::HostKeyChanged, PromptReply::Accept { .. }) => {
                return Err(AppError::new(
                    ErrorCode::PermissionDenied,
                    "A changed host key cannot be accepted from this dialog. \
                     Remove the old entry from known_hosts only if you know why it changed.",
                ));
            }
            (Kind::Secret, PromptReply::Secret { .. }) => true,
            (Kind::Interactive { fields }, PromptReply::Answers { values }) => {
                if values.len() != fields {
                    return Err(AppError::invalid(
                        "reply.values: must have one answer per field",
                    ));
                }
                true
            }
            _ => false,
        };
        if !ok {
            return Err(AppError::invalid(
                "reply: kind does not match the prompt; the prompt was cancelled",
            ));
        }
        match pending.tx {
            None => Ok(()), // informational prompt dismissed
            Some(tx) => tx.send(reply).map_err(|_| {
                AppError::new(ErrorCode::Cancelled, "The connection attempt has ended.")
            }),
        }
    }
}

/// Removes a pending prompt when the waiting future ends for any reason
/// (answered, timed out, or the connect future was dropped).
struct Unregister<'a> {
    table: &'a PromptTable,
    id: Uuid,
}

impl Drop for Unregister<'_> {
    fn drop(&mut self) {
        self.table.remove(&self.id);
    }
}

/// What may be offered for saving during this connection attempt.
#[derive(Debug, Clone, Default)]
pub struct SavePolicy {
    /// The session uses password auth and the OS store is available.
    pub password: bool,
    /// The session uses this key file and the OS store is available.
    pub passphrase_for: Option<PathBuf>,
}

/// termpeek-core `Prompter` backed by `prompt` events and `prompt_reply`.
pub struct UiPrompter {
    table: Arc<PromptTable>,
    owner: String,
    /// `host:port` being authenticated (ipc.md: every prompt carries `hop`).
    hop: String,
    events: Arc<EventHub>,
    timeout: Duration,
    save: SavePolicy,
    announced_auth: AtomicBool,
}

impl UiPrompter {
    pub fn new(
        table: Arc<PromptTable>,
        owner: &str,
        hop: String,
        events: Arc<EventHub>,
        timeout: Duration,
        save: SavePolicy,
    ) -> Self {
        Self {
            table,
            owner: owner.to_string(),
            hop,
            events,
            timeout,
            save,
            announced_auth: AtomicBool::new(false),
        }
    }

    fn emit_prompt(&self, id: Uuid, prompt: Prompt) {
        self.events.emit(&ConnEvent::Prompt {
            prompt_id: id.to_string(),
            prompt: HopPrompt {
                prompt,
                hop: self.hop.clone(),
            },
        });
    }

    /// The host key is verified (termpeek-core reports `Authenticating`) or the
    /// first auth question came up: the UI moves to "authenticating", once.
    fn announce_auth(&self) {
        if !self.announced_auth.swap(true, Ordering::SeqCst) {
            self.events.emit(&ConnEvent::State {
                state: ConnState::Authenticating,
                hop: Some(self.hop.clone()),
                reason: None,
            });
        }
    }

    /// Emits `prompt` and waits for its reply. `None` = cancelled, timed out,
    /// or too many prompts pending.
    async fn ask(&self, kind: Kind, prompt: Prompt) -> Option<PromptReply> {
        let (tx, rx) = oneshot::channel();
        let id = self
            .table
            .register(&self.owner, kind, Some(tx), self.timeout)?;
        let _guard = Unregister {
            table: &self.table,
            id,
        };
        self.emit_prompt(id, prompt);
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(reply)) => Some(reply),
            Ok(Err(_)) | Err(_) => None,
        }
    }
}

#[async_trait]
impl termpeek_core::Prompter for UiPrompter {
    async fn host_key_unknown(
        &self,
        p: &termpeek_core::HostKeyPrompt,
    ) -> termpeek_core::HostKeyDecision {
        let prompt = Prompt::HostKeyUnknown {
            host: p.host.clone(),
            port: p.port,
            key_type: p.key_type.clone(),
            fingerprint: p.fingerprint.clone(),
        };
        match self.ask(Kind::HostKeyUnknown, prompt).await {
            Some(PromptReply::Accept { remember }) => {
                termpeek_core::HostKeyDecision::Accept { remember }
            }
            _ => termpeek_core::HostKeyDecision::Reject,
        }
    }

    async fn host_key_changed(&self, p: &termpeek_core::HostKeyChangedPrompt) {
        // Informational: shown, never waited on, never acceptable. termpeek-core
        // refuses the connection right after this returns.
        let prompt = Prompt::HostKeyChanged {
            host: p.host.clone(),
            port: p.port,
            key_type: p.key_type.clone(),
            fingerprint: p.fingerprint.clone(),
            known_fingerprint: p.known_fingerprint.clone(),
        };
        if let Some(id) = self
            .table
            .register(&self.owner, Kind::HostKeyChanged, None, self.timeout)
        {
            self.emit_prompt(id, prompt);
        }
    }

    async fn password(
        &self,
        host: &str,
        user: &str,
        core_can_save: bool,
    ) -> Option<termpeek_core::SecretReply> {
        self.announce_auth();
        let can_save = core_can_save && self.save.password;
        let prompt = Prompt::Password {
            host: host.to_string(),
            user: user.to_string(),
            can_save,
        };
        match self.ask(Kind::Secret, prompt).await {
            Some(PromptReply::Secret { value, save }) => Some(termpeek_core::SecretReply {
                value,
                save: save && can_save,
            }),
            _ => None,
        }
    }

    async fn passphrase(
        &self,
        key_path: &Path,
        core_can_save: bool,
    ) -> Option<termpeek_core::SecretReply> {
        self.announce_auth();
        let can_save = core_can_save && self.save.passphrase_for.as_deref() == Some(key_path);
        let prompt = Prompt::Passphrase {
            key_path: key_path.display().to_string(),
            can_save,
        };
        match self.ask(Kind::Secret, prompt).await {
            Some(PromptReply::Secret { value, save }) => Some(termpeek_core::SecretReply {
                value,
                save: save && can_save,
            }),
            _ => None,
        }
    }

    async fn progress(&self, stage: termpeek_core::ConnectStage) {
        if stage == termpeek_core::ConnectStage::Authenticating {
            self.announce_auth();
        }
    }

    async fn interactive(&self, p: &termpeek_core::InteractivePrompt) -> Option<Vec<SecretString>> {
        self.announce_auth();
        let prompt = Prompt::Interactive {
            name: p.name.clone(),
            instructions: p.instructions.clone(),
            fields: p
                .fields
                .iter()
                .map(|f| IpcField {
                    prompt: f.prompt.clone(),
                    echo: f.echo,
                })
                .collect(),
        };
        let kind = Kind::Interactive {
            fields: p.fields.len(),
        };
        match self.ask(kind, prompt).await {
            Some(PromptReply::Answers { values }) => Some(values),
            _ => None,
        }
    }
}

/// termpeek-core `CredentialSource` over termpeek-store for one connection
/// attempt, which may cover several hops (jump hosts). Each hop is
/// identified by the `tag` termpeek-core passes back in `CredentialContext`:
/// the hop's saved session id. Saving is allowed only for a hop whose session
/// is listed here, and only for the secret kind that session's auth uses.
pub struct StoreCredentials {
    sessions: Option<Arc<termpeek_store::SessionStore>>,
    secrets: termpeek_store::Secrets,
    /// Session id -> what may be saved for it.
    policies: HashMap<String, SavePolicy>,
}

impl StoreCredentials {
    pub fn new(
        sessions: Option<Arc<termpeek_store::SessionStore>>,
        secrets: termpeek_store::Secrets,
        policies: HashMap<String, SavePolicy>,
    ) -> Self {
        Self {
            sessions,
            secrets,
            policies,
        }
    }

    fn policy(&self, ctx: &termpeek_core::CredentialContext) -> Option<(&str, &SavePolicy)> {
        let sid = ctx.tag.as_deref()?;
        self.policies
            .get_key_value(sid)
            .map(|(k, v)| (k.as_str(), v))
    }
}

fn store_to_core(e: termpeek_store::StoreError) -> termpeek_core::Error {
    use termpeek_store::ErrorCode as S;
    match e.code() {
        S::StoreUnavailable => termpeek_core::Error::StoreUnavailable(e.to_string()),
        S::NotFound => termpeek_core::Error::NotFound(e.to_string()),
        S::InvalidInput => termpeek_core::Error::InvalidInput(e.to_string()),
        _ => termpeek_core::Error::Internal(e.to_string()),
    }
}

#[async_trait]
impl termpeek_core::CredentialSource for StoreCredentials {
    async fn get(&self, credential_id: &str) -> termpeek_core::Result<Option<SecretString>> {
        let secrets = self.secrets.clone();
        let id = credential_id.to_string();
        let r = tokio::task::spawn_blocking(move || secrets.get(&id))
            .await
            .map_err(|_| termpeek_core::Error::Internal("credential lookup failed".into()))?;
        match r {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.code() == termpeek_store::ErrorCode::NotFound => Ok(None),
            // No store (demo mode, Linux without Secret Service): nothing saved.
            Err(e) if e.code() == termpeek_store::ErrorCode::StoreUnavailable => Ok(None),
            Err(e) => Err(store_to_core(e)),
        }
    }

    async fn get_for(
        &self,
        ctx: &termpeek_core::CredentialContext,
        credential_id: &str,
    ) -> termpeek_core::Result<Option<SecretString>> {
        // The id comes from the hop's stored session (never the frontend);
        // a hop without a session (quick connect) has nothing saved.
        if self.policy(ctx).is_none() {
            return Ok(None);
        }
        self.get(credential_id).await
    }

    /// Without a context nothing can be saved: the hop is unknown.
    fn can_save(&self) -> bool {
        false
    }

    fn can_save_for(&self, ctx: &termpeek_core::CredentialContext) -> bool {
        self.sessions.is_some()
            && self
                .policy(ctx)
                .is_some_and(|(_, p)| p.password || p.passphrase_for.is_some())
    }

    async fn save_for(
        &self,
        ctx: &termpeek_core::CredentialContext,
        kind: &termpeek_core::CredentialKind,
        secret: &SecretString,
    ) -> termpeek_core::Result<()> {
        // Only the secret this hop's auth method uses may be saved, so a
        // password typed as a fallback for a key session never lands in the
        // key's passphrase slot, and one hop's secret never lands on another.
        let target = self.policy(ctx).filter(|(_, p)| match kind {
            termpeek_core::CredentialKind::Password => p.password,
            termpeek_core::CredentialKind::Passphrase { key_path } => {
                p.passphrase_for.as_deref() == Some(key_path.as_path())
            }
        });
        let (Some(store), Some((sid, _))) = (self.sessions.clone(), target) else {
            return Err(termpeek_core::Error::Unsupported(
                "saving this secret for this session".into(),
            ));
        };
        let sid = sid.to_string();
        let copy = SecretString::from(secret.expose_secret());
        tokio::task::spawn_blocking(move || store.set_credential(&sid, copy))
            .await
            .map_err(|_| termpeek_core::Error::Internal("credential save failed".into()))?
            .map_err(store_to_core)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use tauri::ipc::{Channel, InvokeResponseBody};
    use termpeek_core::Prompter;

    /// A channel that forwards JSON events into an mpsc for the test to read.
    pub(crate) fn event_channel() -> (
        Channel<ConnEvent>,
        tokio::sync::mpsc::UnboundedReceiver<Value>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let ch = Channel::new(move |body| {
            if let InvokeResponseBody::Json(s) = body {
                if let Ok(v) = serde_json::from_str::<Value>(&s) {
                    let _ = tx.send(v);
                }
            }
            Ok(())
        });
        (ch, rx)
    }

    fn prompter(
        table: &Arc<PromptTable>,
        timeout: Duration,
    ) -> (UiPrompter, tokio::sync::mpsc::UnboundedReceiver<Value>) {
        let (ch, rx) = event_channel();
        let hub = Arc::new(EventHub::new(ch));
        (
            UiPrompter::new(
                table.clone(),
                "main",
                "h:22".into(),
                hub,
                timeout,
                SavePolicy {
                    password: true,
                    passphrase_for: None,
                },
            ),
            rx,
        )
    }

    async fn next_prompt(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Value>) -> (Uuid, Value) {
        loop {
            let v = rx.recv().await.unwrap();
            if v["kind"] == "prompt" {
                let id = Uuid::parse_str(v["promptId"].as_str().unwrap()).unwrap();
                return (id, v["prompt"].clone());
            }
        }
    }

    fn hk() -> termpeek_core::HostKeyPrompt {
        termpeek_core::HostKeyPrompt {
            host: "h".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:abc".into(),
        }
    }

    #[tokio::test]
    async fn host_key_round_trip_and_single_use() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        let task = tokio::spawn(async move { p.host_key_unknown(&hk()).await });
        let (id, prompt) = next_prompt(&mut rx).await;
        assert_eq!(prompt["kind"], "hostKeyUnknown");
        assert_eq!(prompt["hop"], "h:22");
        assert_eq!(prompt["fingerprint"], "SHA256:abc");
        // Wrong window cannot answer, and does not burn the id.
        assert_eq!(
            table
                .reply("other", &id, PromptReply::Accept { remember: true })
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        table
            .reply("main", &id, PromptReply::Accept { remember: true })
            .unwrap();
        assert_eq!(
            task.await.unwrap(),
            termpeek_core::HostKeyDecision::Accept { remember: true }
        );
        // Single use.
        let e = table.reply("main", &id, PromptReply::Reject).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(table.is_empty());
    }

    #[tokio::test]
    async fn password_reply_and_save_policy() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        let task = tokio::spawn(async move { p.password("h", "u", true).await });
        // State "authenticating" comes first.
        let first = rx.recv().await.unwrap();
        assert_eq!(first["state"], "authenticating");
        let (id, prompt) = next_prompt(&mut rx).await;
        assert_eq!(prompt["kind"], "password");
        assert_eq!(prompt["canSave"], true);
        table
            .reply(
                "main",
                &id,
                PromptReply::Secret {
                    value: SecretString::from("pw"),
                    save: true,
                },
            )
            .unwrap();
        let r = task.await.unwrap().unwrap();
        assert_eq!(r.value.expose_secret(), "pw");
        assert!(r.save);

        // Passphrase for a key the session does not use: canSave false, save forced off.
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        let task = tokio::spawn(async move { p.passphrase(Path::new("/other/key"), true).await });
        let (id, prompt) = next_prompt(&mut rx).await;
        assert_eq!(prompt["canSave"], false);
        table
            .reply(
                "main",
                &id,
                PromptReply::Secret {
                    value: SecretString::from("pp"),
                    save: true,
                },
            )
            .unwrap();
        assert!(!task.await.unwrap().unwrap().save);
    }

    #[tokio::test]
    async fn wrong_kind_reply_fails_closed() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        let task = tokio::spawn(async move { p.host_key_unknown(&hk()).await });
        let (id, _) = next_prompt(&mut rx).await;
        let e = table
            .reply(
                "main",
                &id,
                PromptReply::Secret {
                    value: SecretString::from("x"),
                    save: false,
                },
            )
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidInput);
        assert_eq!(task.await.unwrap(), termpeek_core::HostKeyDecision::Reject);
    }

    #[tokio::test]
    async fn interactive_needs_one_answer_per_field() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        let ip = termpeek_core::InteractivePrompt {
            name: "".into(),
            instructions: "MFA".into(),
            fields: vec![
                termpeek_core::InteractiveField {
                    prompt: "Code:".into(),
                    echo: true,
                },
                termpeek_core::InteractiveField {
                    prompt: "PIN:".into(),
                    echo: false,
                },
            ],
        };
        let task = tokio::spawn(async move { p.interactive(&ip).await });
        let (id, prompt) = next_prompt(&mut rx).await;
        assert_eq!(prompt["fields"].as_array().unwrap().len(), 2);
        let e = table
            .reply(
                "main",
                &id,
                PromptReply::Answers {
                    values: vec![SecretString::from("1")],
                },
            )
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidInput);
        assert!(task.await.unwrap().is_none());
    }

    #[tokio::test]
    async fn changed_host_key_cannot_be_accepted() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_secs(5));
        p.host_key_changed(&termpeek_core::HostKeyChangedPrompt {
            host: "h".into(),
            port: 22,
            key_type: "ssh-ed25519".into(),
            fingerprint: "SHA256:new".into(),
            known_key_type: "ssh-ed25519".into(),
            known_fingerprint: "SHA256:old".into(),
        })
        .await;
        let (id, prompt) = next_prompt(&mut rx).await;
        assert_eq!(prompt["kind"], "hostKeyChanged");
        assert_eq!(prompt["knownFingerprint"], "SHA256:old");
        let e = table
            .reply("main", &id, PromptReply::Accept { remember: true })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::PermissionDenied);
        // Consumed even though refused.
        assert!(table.reply("main", &id, PromptReply::Reject).is_err());

        // Dismissing a fresh one with reject is fine.
        p.host_key_changed(&termpeek_core::HostKeyChangedPrompt {
            host: "h".into(),
            port: 22,
            key_type: "k".into(),
            fingerprint: "a".into(),
            known_key_type: "k".into(),
            known_fingerprint: "b".into(),
        })
        .await;
        let (id, _) = next_prompt(&mut rx).await;
        table.reply("main", &id, PromptReply::Reject).unwrap();
    }

    #[tokio::test]
    async fn timeout_and_window_close_cancel() {
        let table = Arc::new(PromptTable::default());
        let (p, mut rx) = prompter(&table, Duration::from_millis(50));
        let r = p.password("h", "u", false).await;
        assert!(r.is_none(), "timed out");
        let (id, _) = next_prompt(&mut rx).await;
        assert!(table.is_empty(), "entry removed on timeout");
        assert!(table.reply("main", &id, PromptReply::Reject).is_err());

        let (p, mut rx) = prompter(&table, Duration::from_secs(30));
        let task = tokio::spawn(async move { p.host_key_unknown(&hk()).await });
        let _ = next_prompt(&mut rx).await;
        table.cancel_owner("main");
        assert_eq!(task.await.unwrap(), termpeek_core::HostKeyDecision::Reject);

        // Dropping the waiting future removes the entry too.
        let (p, mut rx) = prompter(&table, Duration::from_secs(30));
        let task = tokio::spawn(async move { p.host_key_unknown(&hk()).await });
        let _ = next_prompt(&mut rx).await;
        assert_eq!(table.len(), 1);
        task.abort();
        let _ = task.await;
        assert!(table.is_empty());
    }

    #[tokio::test]
    async fn pending_prompts_are_bounded() {
        let table = Arc::new(PromptTable::default());
        for _ in 0..MAX_PENDING_PROMPTS {
            table
                .register("main", Kind::Secret, None, Duration::from_secs(30))
                .unwrap();
        }
        let (p, _rx) = prompter(&table, Duration::from_secs(30));
        assert!(p.password("h", "u", false).await.is_none());
    }

    #[tokio::test]
    async fn credentials_save_only_matching_kind() {
        use termpeek_core::CredentialSource;
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(termpeek_store::MemoryBackend::new());
        let secrets = termpeek_store::Secrets::with_backend(backend.clone());
        let store =
            Arc::new(termpeek_store::SessionStore::open(dir.path(), secrets.clone()).unwrap());
        let mut s = termpeek_store::Session::new("n", "h", "u");
        s.auth = termpeek_store::AuthConfig::Password {
            credential_id: None,
        };
        let s = store.save(s).unwrap();
        let mut policies = HashMap::new();
        policies.insert(
            s.id.clone(),
            SavePolicy {
                password: true,
                passphrase_for: None,
            },
        );
        let creds = StoreCredentials::new(Some(store.clone()), secrets.clone(), policies);
        let ctx = |tag: Option<&str>| termpeek_core::CredentialContext {
            host: "h".into(),
            port: 22,
            user: "u".into(),
            tag: tag.map(str::to_string),
        };
        let mine = ctx(Some(&s.id));
        assert!(creds.can_save_for(&mine));
        assert!(!creds.can_save(), "no context, no saving");
        assert!(!creds.can_save_for(&ctx(None)));
        let other = termpeek_store::new_id();
        assert!(!creds.can_save_for(&ctx(Some(&other))));
        let e = creds
            .save_for(
                &mine,
                &termpeek_core::CredentialKind::Passphrase {
                    key_path: "/k".into(),
                },
                &SecretString::from("x"),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code(), termpeek_core::ErrorCode::Unsupported);
        // Another hop's context cannot save into this session.
        let e = creds
            .save_for(
                &ctx(Some(&other)),
                &termpeek_core::CredentialKind::Password,
                &SecretString::from("x"),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code(), termpeek_core::ErrorCode::Unsupported);
        assert!(backend.is_empty());
        creds
            .save_for(
                &mine,
                &termpeek_core::CredentialKind::Password,
                &SecretString::from("pw"),
            )
            .await
            .unwrap();
        let cred = store
            .get(&s.id)
            .unwrap()
            .auth
            .credential_id()
            .unwrap()
            .to_string();
        assert_eq!(
            creds
                .get_for(&mine, &cred)
                .await
                .unwrap()
                .unwrap()
                .expose_secret(),
            "pw"
        );
        // A hop without a session never reads saved secrets.
        assert!(creds.get_for(&ctx(None), &cred).await.unwrap().is_none());
        // Unknown credential reads as "nothing saved".
        assert!(creds
            .get_for(&mine, &termpeek_store::new_id())
            .await
            .unwrap()
            .is_none());

        let quick = StoreCredentials::new(None, secrets, HashMap::new());
        assert!(!quick.can_save_for(&ctx(None)));
    }
}
