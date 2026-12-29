//! Connections and interactive prompts, over termpeek-core.
//!
//! `connect` reads the session (and its jump hosts) from termpeek-store, so
//! host, user, key paths and credential ids always come from the saved
//! record, never from the frontend. Prompts go out as `prompt` events on the
//! caller's channel and come back through `prompt_reply` (see
//! [`crate::prompts`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::{State, Window};
use uuid::Uuid;

use super::error::{AppError, AppResult};
use super::types::{ConnEvent, ConnState, ConnectResult, HopInfo, Id, PromptReply};
use super::validate as v;
use crate::app::{blocking, home_dir, AppCore};
use crate::prompts::{SavePolicy, StoreCredentials, UiPrompter};
use crate::registry::{ConnEntry, EventHub};

/// One hop of a route: what to connect to and what may be saved for it.
struct Hop {
    params: termpeek_core::ConnectParams,
    session_id: Option<String>,
    /// Session auth kind, for the `connInfo` auth method.
    auth: termpeek_core::AuthConfig,
}

/// Validates a stored key path and expands a leading `~/` without a shell
/// (S12). The store is lenient about paths, so this is where they are checked
/// before touching the filesystem.
pub(crate) fn expand_key_path(field: &str, s: &str) -> AppResult<PathBuf> {
    v::key_path(field, s)?;
    match s.strip_prefix("~/") {
        Some(rest) => home_dir()
            .map(|h| h.join(rest))
            .ok_or_else(|| AppError::invalid(format!("{field}: home directory is unknown"))),
        None => Ok(PathBuf::from(s)),
    }
}

fn core_auth(a: &termpeek_store::AuthConfig) -> AppResult<termpeek_core::AuthConfig> {
    use termpeek_store::AuthConfig as S;
    Ok(match a {
        S::Agent {} => termpeek_core::AuthConfig::Agent,
        S::Interactive {} => termpeek_core::AuthConfig::Interactive,
        S::Password { credential_id } => termpeek_core::AuthConfig::Password {
            credential_id: credential_id.clone(),
        },
        S::Key {
            key_path,
            cert_path,
            credential_id,
        } => termpeek_core::AuthConfig::Key {
            key_path: expand_key_path("auth.keyPath", key_path)?,
            cert_path: cert_path
                .as_deref()
                .map(|c| expand_key_path("auth.certPath", c))
                .transpose()?,
            credential_id: credential_id.clone(),
        },
    })
}

fn hop_for_session(s: &termpeek_store::Session) -> AppResult<Hop> {
    v::host("session.host", &s.host)?;
    v::port("session.port", s.port)?;
    v::user("session.user", &s.user)?;
    let auth = core_auth(&s.auth)?;
    let mut params =
        termpeek_core::ConnectParams::new(s.host.clone(), s.port, s.user.clone(), auth.clone());
    params.legacy_algos = s.legacy_algos;
    // Only shells request X11, so it never applies to a jump host.
    params.x11 = s
        .x11
        .then(|| Arc::new(termpeek_core::X11Display::from_env()));
    // Lets the credential source tell the hops of a chain apart.
    params.tag = Some(s.id.clone());
    Ok(Hop {
        params,
        session_id: Some(s.id.clone()),
        auth,
    })
}

fn save_policy(hop: &Hop, store_available: bool) -> SavePolicy {
    if !store_available || hop.session_id.is_none() {
        return SavePolicy::default();
    }
    match &hop.auth {
        termpeek_core::AuthConfig::Password { .. } => SavePolicy {
            password: true,
            passphrase_for: None,
        },
        termpeek_core::AuthConfig::Key { key_path, .. } => SavePolicy {
            password: false,
            passphrase_for: Some(key_path.clone()),
        },
        _ => SavePolicy::default(),
    }
}

/// Connects through `route` (jump hosts first, target last) with
/// termpeek-core's `connect_chain`. Every hop verifies its own host key and
/// authenticates with its own method and credentials; the target's
/// credentials only ever travel inside the `direct-tcpip` tunnel to the
/// target (S6). Each hop gets its own prompter, so every prompt and state
/// event names its hop.
async fn connect_route(
    core: &Arc<AppCore>,
    owner: &str,
    route: Vec<Hop>,
    events: Arc<EventHub>,
    store_available: bool,
) -> AppResult<ConnectResult> {
    core.registry.check_conn_capacity()?;
    let sessions = core.sessions().ok();
    let target_session = route.last().and_then(|h| h.session_id.clone());
    let saves: Vec<SavePolicy> = route
        .iter()
        .map(|h| save_policy(h, store_available))
        .collect();
    let policies: HashMap<String, SavePolicy> = route
        .iter()
        .zip(&saves)
        .filter_map(|(h, p)| h.session_id.clone().map(|sid| (sid, p.clone())))
        .collect();
    let creds = Arc::new(StoreCredentials::new(
        sessions,
        core.cfg.secrets.clone(),
        policies,
    ));
    let specs: Vec<termpeek_core::HopSpec> = route
        .into_iter()
        .map(|h| termpeek_core::HopSpec::Connect(h.params))
        .collect();

    // Called by connect_chain right before it connects each hop.
    let (table, owner_s, ev, timeout) = (
        core.prompts.clone(),
        owner.to_string(),
        events.clone(),
        core.cfg.prompt_timeout,
    );
    let prompters = move |label: &str, i: usize| -> Arc<dyn termpeek_core::Prompter> {
        ev.emit(&ConnEvent::State {
            state: ConnState::Connecting,
            hop: Some(label.to_string()),
            reason: None,
        });
        Arc::new(UiPrompter::new(
            table.clone(),
            &owner_s,
            label.to_string(),
            ev.clone(),
            timeout,
            saves.get(i).cloned().unwrap_or_default(),
        ))
    };
    let chain =
        match termpeek_core::connect_chain(specs, core.known_hosts(), &prompters, creds).await {
            Ok(c) => c,
            Err(e) => {
                let hop = (!e.hop.is_empty()).then(|| e.hop.clone());
                let err = AppError::from(termpeek_core::Error::from(e));
                events.emit(&ConnEvent::State {
                    state: ConnState::Disconnected,
                    hop,
                    reason: Some(err.message.clone()),
                });
                return Err(err);
            }
        };

    let hop_infos = chain
        .hops()
        .iter()
        .map(|c| {
            let i = c.info();
            HopInfo {
                host: i.host.clone(),
                port: i.port,
                key_type: i.host_key_type.clone(),
                fingerprint: i.host_key_fingerprint.clone(),
            }
        })
        .collect();
    let tinfo = chain.target().info().clone();
    let info_event = ConnEvent::ConnInfo {
        hops: hop_infos,
        // The method that actually succeeded on the target (termpeek-core).
        auth_method: tinfo.auth_method.clone(),
        cert_valid_until: tinfo
            .certificate
            .as_ref()
            .filter(|_| tinfo.auth_method == "certificate")
            .map(|c| c.valid_before),
        legacy_algos: tinfo.legacy_algos,
        kex: tinfo.kex.clone(),
        cipher: tinfo.cipher.clone(),
        post_quantum: tinfo.post_quantum(),
    };
    let entry = ConnEntry::new(
        owner,
        target_session.clone(),
        chain.clone(),
        events.clone(),
        info_event.clone(),
    );
    let entry = match core.registry.insert_conn(entry) {
        Ok(e) => e,
        Err(err) => {
            let _ = chain.disconnect().await;
            return Err(err);
        }
    };
    events.emit(&ConnEvent::State {
        state: ConnState::Connected,
        hop: None,
        reason: None,
    });
    events.emit(&info_event);
    if let Some(sid) = target_session {
        crate::ipc::tunnels::auto_start(core, &entry, &sid);
    }
    Ok(ConnectResult {
        connection_id: entry.id.to_string(),
    })
}

pub async fn connect_impl(
    core: &Arc<AppCore>,
    owner: &str,
    session_id: Id,
    events: Channel<ConnEvent>,
) -> AppResult<ConnectResult> {
    v::id("sessionId", &session_id)?;
    let store = core.sessions()?;
    let session = store.get(&session_id)?;

    if let Some(live) = core.registry.live_for_session(owner, &session.id) {
        live.events.subscribe(events.clone())?;
        let _ = events.send(ConnEvent::State {
            state: ConnState::Connected,
            hop: None,
            reason: None,
        });
        let _ = events.send(live.info.clone());
        if let Some(state) = live.x11_state() {
            let _ = events.send(ConnEvent::X11 { state });
        }
        return Ok(ConnectResult {
            connection_id: live.id.to_string(),
        });
    }

    let mut route = Vec::with_capacity(session.jump.len() + 1);
    for j in &session.jump {
        let hop_session = store.get(j)?;
        route.push(hop_for_session(&hop_session)?);
    }
    route.push(hop_for_session(&session)?);

    let secrets = core.cfg.secrets.clone();
    let store_available = blocking(move || Ok(secrets.is_available())).await?;
    connect_route(
        core,
        owner,
        route,
        Arc::new(EventHub::new(events)),
        store_available,
    )
    .await
}

/// Ad-hoc `user@host[:port]` with the default auth order (S4: agent, then
/// keyboard-interactive, then password). Nothing can be saved: there is no
/// session to attach a credential to.
pub async fn quick_connect_impl(
    core: &Arc<AppCore>,
    owner: &str,
    target: String,
    events: Channel<ConnEvent>,
) -> AppResult<ConnectResult> {
    let t = v::quick_target(&target)?;
    let auth = termpeek_core::AuthConfig::Agent;
    let params = termpeek_core::ConnectParams::new(t.host, t.port, t.user, auth.clone());
    let hop = Hop {
        params,
        session_id: None,
        auth,
    };
    connect_route(
        core,
        owner,
        vec![hop],
        Arc::new(EventHub::new(events)),
        false,
    )
    .await
}

pub async fn disconnect_impl(core: &Arc<AppCore>, owner: &str, connection_id: Id) -> AppResult<()> {
    let id = v::id("connectionId", &connection_id)?;
    core.registry.disconnect(owner, &id).await
}

pub fn validate_reply(reply: &PromptReply) -> AppResult<()> {
    use secrecy::ExposeSecret;
    match reply {
        PromptReply::Secret { value, .. } => v::secret("reply.value", value.expose_secret()),
        PromptReply::Answers { values } => {
            if values.len() > v::MAX_INTERACTIVE_ANSWERS {
                return Err(AppError::invalid("reply.values: too many items"));
            }
            for a in values {
                // Empty answers are legitimate for keyboard-interactive.
                if a.expose_secret().len() > v::MAX_SECRET || a.expose_secret().contains('\0') {
                    return Err(AppError::invalid(
                        "reply.values: answer too long or contains NUL",
                    ));
                }
            }
            Ok(())
        }
        PromptReply::Accept { .. } | PromptReply::Reject => Ok(()),
    }
}

pub async fn prompt_reply_impl(
    core: &Arc<AppCore>,
    owner: &str,
    prompt_id: Id,
    reply: PromptReply,
) -> AppResult<()> {
    let id: Uuid = v::id("promptId", &prompt_id)?;
    validate_reply(&reply)?;
    core.prompts.reply(owner, &id, reply)
}

#[tauri::command]
pub async fn connect(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    session_id: Id,
    events: Channel<ConnEvent>,
) -> AppResult<ConnectResult> {
    connect_impl(&core, window.label(), session_id, events).await
}

#[tauri::command]
pub async fn quick_connect(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    target: String,
    events: Channel<ConnEvent>,
) -> AppResult<ConnectResult> {
    quick_connect_impl(&core, window.label(), target, events).await
}

#[tauri::command]
pub async fn disconnect(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    connection_id: Id,
) -> AppResult<()> {
    disconnect_impl(&core, window.label(), connection_id).await
}

#[tauri::command]
pub async fn prompt_reply(
    core: State<'_, Arc<AppCore>>,
    window: Window,
    prompt_id: Id,
    reply: PromptReply,
) -> AppResult<()> {
    prompt_reply_impl(&core, window.label(), prompt_id, reply).await
}
