//! X11 forwarding against an in-process SSH server and a fake X server (no
//! Docker). `tests/docker/x11.sh` runs `xeyes` over a real OpenSSH server.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId, ChannelMsg};
use termpeek_core::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

const HOST_KEY: &str = include_str!("fixtures/plain_ed25519");
const REAL: [u8; 16] = [0xAB; 16];
const WAIT: Duration = Duration::from_secs(5);

// ------------------------------------------------------------ SSH server

#[derive(Default)]
struct Seen {
    /// (protocol, cookie in hex, screen) of every x11-req.
    x11: Vec<(String, String, u32)>,
    shells: Vec<ChannelId>,
}

struct FakeSsh {
    handle_tx: Option<oneshot::Sender<server::Handle>>,
    seen: Arc<Mutex<Seen>>,
    accept_x11: bool,
    channels: Vec<Channel<Msg>>,
}

impl server::Handler for FakeSsh {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }
    async fn auth_succeeded(&mut self, session: &mut Session) -> Result<(), Self::Error> {
        if let Some(tx) = self.handle_tx.take() {
            let _ = tx.send(session.handle());
        }
        Ok(())
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.push(channel);
        reply.accept().await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(russh::Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(id)
    }
    async fn x11_request(
        &mut self,
        id: ChannelId,
        _: bool,
        protocol: &str,
        cookie: &str,
        screen: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen
            .lock()
            .unwrap()
            .x11
            .push((protocol.into(), cookie.into(), screen));
        if self.accept_x11 {
            session.channel_success(id)
        } else {
            session.channel_failure(id)
        }
    }
    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.seen.lock().unwrap().shells.push(id);
        session.channel_success(id)?;
        session.data(id, "welcome\r\n")
    }
}

struct Fixture {
    conn: Connection,
    server: server::Handle,
    seen: Arc<Mutex<Seen>>,
    _dir: tempfile::TempDir,
}

async fn connect(x11: Option<X11Display>, accept_x11: bool) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = oneshot::channel();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let handler = FakeSsh {
        handle_tx: Some(tx),
        seen: seen.clone(),
        accept_x11,
        channels: vec![],
    };
    tokio::spawn(async move {
        let config = Arc::new(server::Config {
            keys: vec![russh::keys::PrivateKey::from_openssh(HOST_KEY).unwrap()],
            ..Default::default()
        });
        let (sock, _) = listener.accept().await.unwrap();
        if let Ok(s) = server::run_stream(config, sock, handler).await {
            let _ = s.await;
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let auth = AuthConfig::Password {
        credential_id: None,
    };
    let mut params = ConnectParams::new("127.0.0.1", port, "user", auth);
    params.x11 = x11.map(Arc::new);
    let conn = Connection::connect(
        params,
        known_hosts(dir.path()),
        TestPrompter::new().password("x").arc(),
        no_creds(),
    )
    .await
    .unwrap();
    Fixture {
        conn,
        server: rx.await.unwrap(),
        seen,
        _dir: dir,
    }
}

// -------------------------------------------------------------- X server

/// A display on localhost with an Xauthority file holding [`REAL`].
async fn x_server(dir: &Path) -> (TcpListener, X11Display) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let number = l.local_addr().unwrap().port() - 6000;
    let mut auth = 256u16.to_be_bytes().to_vec();
    for f in [
        b"thishost",
        number.to_string().as_bytes(),
        b"MIT-MAGIC-COOKIE-1",
        &REAL,
    ] as [&[u8]; 4]
    {
        auth.extend((f.len() as u16).to_be_bytes());
        auth.extend(f);
    }
    let file = dir.join("Xauthority");
    std::fs::write(&file, auth).unwrap();
    let display = X11Display {
        display: Some(format!("127.0.0.1:{number}.1")),
        xauthority: Some(file),
    };
    (l, display)
}

fn x_setup(cookie: &[u8]) -> Vec<u8> {
    let mut v = vec![b'l', 0, 11, 0, 0, 0, 18, 0, cookie.len() as u8, 0, 0, 0];
    v.extend(b"MIT-MAGIC-COOKIE-1\0\0");
    v.extend(cookie);
    v
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

async fn wait_data(ch: &mut Channel<Msg>) -> Option<Vec<u8>> {
    loop {
        match tokio::time::timeout(WAIT, ch.wait()).await.expect("reply") {
            Some(ChannelMsg::Data { data }) => return Some(data.to_vec()),
            Some(ChannelMsg::Close) | None => return None,
            Some(_) => {}
        }
    }
}

async fn assert_shell_works(out: &mut ShellOutput) {
    match tokio::time::timeout(WAIT, out.recv()).await.unwrap() {
        Some(ShellEvent::Data(d)) => assert_eq!(d, b"welcome\r\n"),
        other => panic!("{other:?}"),
    }
}

// ----------------------------------------------------------------- tests

#[tokio::test(flavor = "multi_thread")]
async fn real_cookie_replaces_the_fake_one_and_never_reaches_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let (x, display) = x_server(dir.path()).await;
    let f = connect(Some(display), true).await;
    assert!(
        f.server.channel_open_x11("127.0.0.1", 1).await.is_err(),
        "refused before a shell asked for it"
    );

    let (shell, mut out) = f.conn.open_shell(80, 24).await.unwrap();
    assert_eq!(shell.x11_status(), Some(X11Status::Active));
    assert!(f.conn.x11_active());
    assert_shell_works(&mut out).await;
    let _probe = x.accept().await.unwrap();
    let (protocol, fake, screen) = f.seen.lock().unwrap().x11[0].clone();
    assert_eq!((protocol.as_str(), screen), ("MIT-MAGIC-COOKIE-1", 1));
    let fake = unhex(&fake);
    assert_eq!(fake.len(), 16);
    assert_ne!(fake, REAL);

    // Right cookie, sent in two pieces: the X server sees the real one.
    let mut ch = f.server.channel_open_x11("127.0.0.1", 1).await.unwrap();
    let mut setup = x_setup(&fake);
    setup.extend(b"request");
    ch.data(&setup[..20]).await.unwrap();
    ch.data(&setup[20..]).await.unwrap();
    let (mut app, _) = tokio::time::timeout(WAIT, x.accept())
        .await
        .unwrap()
        .unwrap();
    let mut want = x_setup(&REAL);
    want.extend(b"request");
    let mut got = vec![0; want.len()];
    app.read_exact(&mut got).await.unwrap();
    assert_eq!(got, want);
    app.write_all(b"reply").await.unwrap();
    assert_eq!(wait_data(&mut ch).await.unwrap(), b"reply");

    // Wrong cookies (also the real one): closed, X server never contacted.
    for bad in [&[0u8; 16][..], &REAL, b""] {
        let mut ch = f.server.channel_open_x11("127.0.0.1", 1).await.unwrap();
        ch.data(&x_setup(bad)[..]).await.unwrap();
        assert_eq!(wait_data(&mut ch).await, None);
    }
    let extra = tokio::time::timeout(Duration::from_millis(200), x.accept()).await;
    assert!(extra.is_err(), "the X server was contacted");

    // The shell ends: new channels are refused again, the open app stays.
    let id = f.seen.lock().unwrap().shells[0];
    f.server.close(id).await.unwrap();
    while tokio::time::timeout(WAIT, out.recv())
        .await
        .unwrap()
        .is_some()
    {}
    assert!(!f.conn.x11_active());
    assert!(f.server.channel_open_x11("127.0.0.1", 1).await.is_err());
    app.write_all(b"still").await.unwrap();
    assert_eq!(wait_data(&mut ch).await.unwrap(), b"still");
}

#[tokio::test(flavor = "multi_thread")]
async fn x11_off_requests_nothing_and_refuses_channels() {
    let f = connect(None, true).await;
    let (shell, mut out) = f.conn.open_shell(80, 24).await.unwrap();
    assert_shell_works(&mut out).await;
    assert_eq!(shell.x11_status(), None);
    assert!(f.seen.lock().unwrap().x11.is_empty());
    assert!(f.server.channel_open_x11("127.0.0.1", 1).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_opens_without_a_local_x_server() {
    let dir = tempfile::tempdir().unwrap();
    let (x, dead) = x_server(dir.path()).await;
    drop(x); // nothing listens there now
    let unset = X11Display {
        display: None,
        xauthority: None,
    };
    let invalid = X11Display {
        display: Some("nonsense".into()),
        xauthority: None,
    };
    for display in [dead, unset, invalid] {
        let f = connect(Some(display), true).await;
        let (shell, mut out) = f.conn.open_shell(80, 24).await.unwrap();
        assert_shell_works(&mut out).await;
        assert_eq!(shell.x11_status(), Some(X11Status::NoServer));
        assert!(!f.conn.x11_active());
        assert!(f.seen.lock().unwrap().x11.is_empty(), "nothing requested");
        assert!(f.server.channel_open_x11("127.0.0.1", 1).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_opens_when_the_server_refuses_x11() {
    let dir = tempfile::tempdir().unwrap();
    let (_x, display) = x_server(dir.path()).await;
    let f = connect(Some(display), false).await;
    let (shell, mut out) = f.conn.open_shell(80, 24).await.unwrap();
    assert_shell_works(&mut out).await;
    assert_eq!(shell.x11_status(), Some(X11Status::Refused));
    assert!(!f.conn.x11_active());
    assert!(f.server.channel_open_x11("127.0.0.1", 1).await.is_err());
}
