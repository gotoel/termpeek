//! `termpeek user@host`, `termpeek ssh://user@host:22` and ssh:// links.
//!
//! A link can come from any web page, so it only ever leads to a question in
//! the window: it never connects by itself, can carry nothing but user, host
//! and port, and is refused if it contains a password.

use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{State, Window};

use crate::app::AppCore;
use crate::ipc::validate as v;
use crate::ipc::{AppError, AppResult};
use crate::registry::lock;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum OpenRequest {
    /// `target` is `user@host:port`, ready for `quick_connect`.
    Connect {
        target: String,
        /// Saved sessions with the same address.
        session_ids: Vec<String>,
    },
    Refused {
        reason: String,
    },
}

#[derive(Default)]
struct Inner {
    /// Asked for before the window was listening.
    waiting: Vec<OpenRequest>,
    to: Option<(String, Channel<OpenRequest>)>,
}

#[derive(Default)]
pub struct OpenRequests(Mutex<Inner>);

const MAX_WAITING: usize = 8;

impl OpenRequests {
    pub fn push(&self, r: OpenRequest) {
        let mut s = lock(&self.0);
        let sent =
            s.to.as_ref()
                .is_some_and(|(_, ch)| ch.send(r.clone()).is_ok());
        if !sent && s.waiting.len() < MAX_WAITING {
            s.waiting.push(r);
        }
    }

    fn subscribe(&self, owner: &str, ch: Channel<OpenRequest>) {
        let mut s = lock(&self.0);
        for r in s.waiting.drain(..) {
            let _ = ch.send(r);
        }
        s.to = Some((owner.to_string(), ch));
    }

    pub fn forget_owner(&self, owner: &str) {
        let mut s = lock(&self.0);
        if s.to.as_ref().is_some_and(|(o, _)| o == owner) {
            s.to = None;
        }
    }

    /// The program's arguments, without its own name. No argument is no request.
    pub fn from_args(&self, core: &AppCore, args: &[String]) {
        let Some(arg) = args.first() else { return };
        self.push(if args.len() > 1 {
            refused("Termpeek opens one address at a time, such as user@host.")
        } else {
            request(core, arg)
        });
    }
}

fn refused(reason: &str) -> OpenRequest {
    OpenRequest::Refused {
        reason: reason.into(),
    }
}

fn request(core: &AppCore, arg: &str) -> OpenRequest {
    let t = match parse(arg) {
        Ok(t) => t,
        Err(e) => return refused(&e.message),
    };
    let sessions = core.sessions().map(|s| s.list()).unwrap_or_default();
    let session_ids = sessions
        .iter()
        .filter(|s| {
            s.host.eq_ignore_ascii_case(&t.host)
                && s.port == t.port
                && t.user.as_ref().is_none_or(|u| *u == s.user)
        })
        .map(|s| s.id.clone())
        .collect();
    let user = t.user.unwrap_or_else(|| {
        // As ssh does: your own name.
        std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" })
            .ok()
            .filter(|u| v::user("user", u).is_ok())
            .unwrap_or_else(|| "root".into())
    });
    let host = if t.host.contains(':') {
        format!("[{}]", t.host)
    } else {
        t.host
    };
    OpenRequest::Connect {
        target: format!("{user}@{host}:{}", t.port),
        session_ids,
    }
}

#[derive(Debug, PartialEq)]
struct Target {
    user: Option<String>,
    host: String,
    port: u16,
}

fn parse(arg: &str) -> AppResult<Target> {
    let bad = || {
        AppError::invalid("Not an address Termpeek can open. Use user@host or ssh://user@host:22.")
    };
    if arg.len() > 600 || arg.chars().any(char::is_control) {
        return Err(bad());
    }
    let is_url = arg
        .get(..6)
        .is_some_and(|p| p.eq_ignore_ascii_case("ssh://"));
    let rest = if is_url {
        let r = arg.get(6..).unwrap_or_default();
        r.strip_suffix('/').unwrap_or(r)
    } else {
        arg
    };
    if rest.starts_with('-') || rest.contains(['/', '?', '#', '\\', '%', ' ']) {
        return Err(bad());
    }
    let (user, address) = match rest.rsplit_once('@') {
        Some((u, a)) => (Some(u), a),
        None => (None, rest),
    };
    if user.is_some_and(|u| u.contains([':', ';'])) {
        return Err(AppError::invalid(
            "This address contains a password or extra options, so Termpeek did not open it.",
        ));
    }
    let q = v::quick_target(&format!("{}@{address}", user.unwrap_or("x"))).map_err(|_| bad())?;
    Ok(Target {
        user: user.map(|_| q.user),
        host: q.host,
        port: q.port,
    })
}

#[tauri::command]
pub async fn open_requests_subscribe(
    requests: State<'_, Arc<OpenRequests>>,
    window: Window,
    events: Channel<OpenRequest>,
) -> AppResult<()> {
    requests.subscribe(window.label(), events);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let ok = |a: &str| {
            let t = parse(a).unwrap_or_else(|e| panic!("{a}: {}", e.message));
            (t.user.unwrap_or_default(), t.host, t.port)
        };
        let is = |u: &str, h: &str, p| (u.to_string(), h.to_string(), p);
        assert_eq!(ok("me@web"), is("me", "web", 22));
        assert_eq!(ok("web:2222"), is("", "web", 2222));
        assert_eq!(ok("ssh://me@web:2222/"), is("me", "web", 2222));
        assert_eq!(ok("SSH://web"), is("", "web", 22));
        assert_eq!(ok("ssh://me@[::1]:22"), is("me", "::1", 22));
    }

    #[test]
    fn everything_else_is_refused() {
        for a in [
            "",
            "ssh://",
            "--help",
            "-oProxyCommand=x",
            "ssh://-oProxyCommand=x",
            "ssh://me@-oProxyCommand=x",
            "ssh://me:secret@web",
            "me:secret@web",
            "ssh://me;x=1@web",
            "ssh://web/path",
            "ssh://web?x",
            "ssh://web:99999",
            "ssh://web:0",
            "ssh://we%20b",
            "me@web; rm",
            "me@web\nx",
            "https://web",
            "file:///etc/passwd",
        ] {
            let e = parse(a).expect_err(a);
            assert!(!e.message.contains("secret"), "the address is not repeated");
        }
    }

    #[test]
    fn requests_wait_for_the_window() {
        let q = OpenRequests::default();
        q.push(refused("a"));
        let seen = Arc::new(Mutex::new(0));
        let n = seen.clone();
        q.subscribe(
            "main",
            Channel::new(move |_| {
                *lock(&n) += 1;
                Ok(())
            }),
        );
        q.push(refused("b"));
        assert_eq!(*lock(&seen), 2);
        q.forget_owner("main");
        q.push(refused("c"));
        assert_eq!(*lock(&seen), 2);
    }
}
