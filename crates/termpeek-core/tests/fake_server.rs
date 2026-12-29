//! Tests against an in-process, deliberately hostile SSH server built from
//! russh's server side plus russh-sftp's server handler. They need no
//! Docker and always run.
//!
//! - The server tries to open forwarded-tcpip (unrequested), agent, X11,
//!   session and direct-tcpip channels to the client: all must be refused;
//!   only the remote forward the client asked for is accepted.
//! - The SFTP server returns hostile names (`../../x`, absolute paths, NUL,
//!   backslashes, Windows reserved names, bidi overrides) and symlinks
//!   pointing outside; nothing may be written outside the target folder.

mod common;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use russh::server::{self, Auth, Msg, Session};
use russh::{Channel, ChannelId, ChannelMsg};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, Status, StatusCode,
    Version,
};
use termpeek_core::*;
use tokio::sync::oneshot;

const HOST_KEY: &str = include_str!("fixtures/plain_ed25519");
const FAKE_FORWARD_PORT: u32 = 40000;

// ------------------------------------------------------------ SSH server

struct FakeSsh {
    handle_tx: Option<oneshot::Sender<server::Handle>>,
    channels: HashMap<ChannelId, Channel<Msg>>,
    forwards: Arc<Mutex<Vec<(String, u32)>>>,
}

impl server::Handler for FakeSsh {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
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
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp" {
            if let Some(ch) = self.channels.remove(&id) {
                session.channel_success(id)?;
                tokio::spawn(russh_sftp::server::run(
                    ch.into_stream(),
                    HostileSftp::default(),
                ));
                return Ok(());
            }
        }
        session.channel_failure(id)?;
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        if *port == 0 {
            *port = FAKE_FORWARD_PORT;
        }
        self.forwards
            .lock()
            .unwrap()
            .push((address.to_string(), *port));
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        _address: &str,
        _port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

struct Fake {
    port: u16,
    handle_rx: oneshot::Receiver<server::Handle>,
    forwards: Arc<Mutex<Vec<(String, u32)>>>,
}

async fn start_fake() -> Fake {
    let key = russh::keys::PrivateKey::from_openssh(HOST_KEY).unwrap();
    let config = Arc::new(server::Config {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (handle_tx, handle_rx) = oneshot::channel();
    let forwards = Arc::new(Mutex::new(Vec::new()));
    let fw = forwards.clone();
    tokio::spawn(async move {
        // One client per test.
        let (sock, _) = listener.accept().await.unwrap();
        let h = FakeSsh {
            handle_tx: Some(handle_tx),
            channels: HashMap::new(),
            forwards: fw,
        };
        if let Ok(s) = server::run_stream(config, sock, h).await {
            let _ = s.await;
        }
    });
    Fake {
        port,
        handle_rx,
        forwards,
    }
}

async fn connect_fake(fake: &Fake, dir: &Path) -> Arc<Connection> {
    let mut params = ConnectParams::new(
        "127.0.0.1",
        fake.port,
        "user",
        AuthConfig::Password {
            credential_id: None,
        },
    );
    params.connect_timeout = Duration::from_secs(10);
    Arc::new(
        Connection::connect(
            params,
            known_hosts(dir),
            TestPrompter::new().password("anything").arc(),
            no_creds(),
        )
        .await
        .expect("connect to fake server"),
    )
}

async fn echo_server() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn server_initiated_channels_are_refused_except_requested_forward() {
    let dir = tempfile::tempdir().unwrap();
    let mut fake = start_fake().await;
    let conn = connect_fake(&fake, dir.path()).await;
    let h = tokio::time::timeout(Duration::from_secs(5), &mut fake.handle_rx)
        .await
        .unwrap()
        .unwrap();

    // Nothing was requested yet: every server-initiated open is refused.
    assert!(h.channel_open_session().await.is_err(), "session");
    assert!(h.channel_open_agent().await.is_err(), "agent");
    assert!(h.channel_open_x11("10.0.0.1", 6000).await.is_err(), "x11");
    assert!(h
        .channel_open_direct_tcpip("127.0.0.1", 22, "10.0.0.1", 1)
        .await
        .is_err());
    assert!(h
        .channel_open_forwarded_tcpip("127.0.0.1", FAKE_FORWARD_PORT, "10.0.0.1", 1)
        .await
        .is_err());
    assert!(h
        .channel_open_forwarded_streamlocal("/tmp/sock")
        .await
        .is_err());

    // Request one remote forward; only that exact address/port is accepted
    // and it reaches only the configured local target (an echo server).
    let echo = echo_server().await;
    let fw = Forwards::new(conn.clone(), None);
    let st = fw
        .start(ForwardSpec::remote("r1", 0, "127.0.0.1", echo))
        .await
        .unwrap();
    assert_eq!(st.state, ForwardState::Active);
    assert_eq!(st.bound_port, Some(FAKE_FORWARD_PORT as u16));
    assert_eq!(
        fake.forwards.lock().unwrap().as_slice(),
        &[("127.0.0.1".to_string(), FAKE_FORWARD_PORT)]
    );

    let mut ch = h
        .channel_open_forwarded_tcpip("127.0.0.1", FAKE_FORWARD_PORT, "10.0.0.1", 1)
        .await
        .expect("requested forward accepted");
    ch.data(&b"ping-through-remote"[..]).await.unwrap();
    let mut got = Vec::new();
    while got.len() < 19 {
        match tokio::time::timeout(Duration::from_secs(5), ch.wait()).await {
            Ok(Some(ChannelMsg::Data { data })) => got.extend_from_slice(&data),
            Ok(Some(_)) => {}
            other => panic!("no echo: {other:?}"),
        }
    }
    assert_eq!(got, b"ping-through-remote");
    let _ = ch.close().await;

    // Other port, other address string, still refused.
    assert!(h
        .channel_open_forwarded_tcpip("127.0.0.1", FAKE_FORWARD_PORT + 1, "10.0.0.1", 1)
        .await
        .is_err());
    assert!(h
        .channel_open_forwarded_tcpip("0.0.0.0", FAKE_FORWARD_PORT, "10.0.0.1", 1)
        .await
        .is_err());
    assert!(h.channel_open_agent().await.is_err());

    // After stop, the forward is refused too.
    fw.stop("r1").await.unwrap();
    assert!(h
        .channel_open_forwarded_tcpip("127.0.0.1", FAKE_FORWARD_PORT, "10.0.0.1", 1)
        .await
        .is_err());
    conn.disconnect().await.unwrap();
}

// ------------------------------------------------------- hostile SFTP

/// Serves a synthetic tree under /evil full of hostile names.
#[derive(Default)]
struct HostileSftp {
    listed: HashMap<String, bool>,
}

fn attrs(perm: u32, size: u64) -> FileAttributes {
    let mut a = FileAttributes::empty();
    a.permissions = Some(perm);
    a.size = Some(size);
    a.mtime = Some(1_700_000_000);
    a
}

const FILE: u32 = 0o104755; // setuid + executable, must not survive locally
const DIR: u32 = 0o040755;
const LINK: u32 = 0o120777;

fn listing(path: &str) -> Vec<(String, FileAttributes)> {
    let f = |n: &str| (n.to_string(), attrs(FILE, 8));
    match path {
        "/evil" => vec![
            (".".into(), attrs(DIR, 0)),
            ("..".into(), attrs(DIR, 0)),
            f("../../x"),
            f("../escape.txt"),
            f("/abs/path"),
            f("/etc/cron.d/evil"),
            f("nul\0byte"),
            f("back\\slash"),
            f("..\\..\\win"),
            f("C:\\Windows\\evil"),
            f("CON"),
            f("aux.txt"),
            f("com1"),
            f("trailing."),
            f("evil\u{202e}txt.exe"),
            f("esc\u{1b}]0;title\u{7}"),
            ("link-out".into(), attrs(LINK, 11)),
            ("link-dir".into(), attrs(LINK, 4)),
            ("sub".into(), attrs(DIR, 0)),
            f("good.txt"),
        ],
        "/evil/sub" => vec![
            f("../../../escape2"),
            f("ok.txt"),
            ("..".into(), attrs(DIR, 0)),
        ],
        _ => vec![],
    }
}

fn kind_of(path: &str) -> Option<FileAttributes> {
    match path {
        "/evil" | "/evil/sub" => Some(attrs(DIR, 0)),
        p if p.starts_with("/evil/") => Some(attrs(FILE, 8)),
        _ => None,
    }
}

fn ok_status(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "ok".into(),
        language_tag: "en".into(),
    }
}

impl russh_sftp::server::Handler for HostileSftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let p = if path == "." {
            "/evil".to_string()
        } else {
            path
        };
        Ok(Name {
            id,
            files: vec![File::dummy(p)],
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        kind_of(&path)
            .map(|attrs| Attrs { id, attrs })
            .ok_or(StatusCode::NoSuchFile)
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let attrs = if path.ends_with("/link-out") || path.ends_with("/link-dir") {
            attrs(LINK, 11)
        } else {
            kind_of(&path).ok_or(StatusCode::NoSuchFile)?
        };
        Ok(Attrs { id, attrs })
    }

    async fn readlink(&mut self, id: u32, _path: String) -> Result<Name, Self::Error> {
        Ok(Name {
            id,
            files: vec![File::dummy("/etc/passwd")],
        })
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        self.listed.insert(path.clone(), false);
        Ok(Handle {
            id,
            handle: SftpHandle::from(path.as_bytes()),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let path = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        if self.listed.get(&path).copied().unwrap_or(true) {
            return Err(StatusCode::Eof);
        }
        self.listed.insert(path.clone(), true);
        Ok(Name {
            id,
            files: listing(&path)
                .into_iter()
                .map(|(n, a)| File::new(n, a))
                .collect(),
        })
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        _pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: SftpHandle::from(filename.as_bytes()),
        })
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        _len: u32,
    ) -> Result<Data, Self::Error> {
        if offset > 0 {
            return Err(StatusCode::Eof);
        }
        let name = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        Ok(Data {
            id,
            data: format!("data for {name}").into_bytes(),
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(ok_status(id))
    }
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                stack.push(p.clone());
            }
            out.push(p);
        }
    }
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_sftp_server_cannot_write_outside_target() {
    let dir = tempfile::tempdir().unwrap();
    let fake = start_fake().await;
    let conn = connect_fake(&fake, dir.path()).await;
    let sftp = conn.sftp().await.unwrap();

    // Listing returns names as data; symlink target is data only.
    let l = sftp.list(".").await.unwrap();
    assert_eq!(l.path, "/evil");
    assert!(l.entries.iter().any(|e| e.name == "../../x"));
    assert!(!l.entries.iter().any(|e| e.name == "." || e.name == ".."));
    let link = l.entries.iter().find(|e| e.name == "link-out").unwrap();
    assert_eq!(link.kind, FileKind::Symlink);
    assert_eq!(link.link_target.as_deref(), Some("/etc/passwd"));

    // The target sits deep inside a sandbox so escapes would be visible.
    let sandbox = tempfile::tempdir().unwrap();
    let target = sandbox.path().join("a").join("b").join("target");
    std::fs::create_dir_all(&target).unwrap();

    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    let mgr = TransferManager::new(Arc::new(move |s: &TransferStatus| {
        ev.lock().unwrap().push(s.clone())
    }));
    let ids = mgr
        .download(sftp.clone(), vec!["/evil".into()], target.clone())
        .unwrap();
    let st = tokio::time::timeout(Duration::from_secs(20), mgr.wait(&ids[0]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(st.state, TransferState::Done, "{st:?}");

    let base = target.canonicalize().unwrap();
    let mut expected = vec![
        base.join("evil"),
        base.join("evil").join("good.txt"),
        base.join("evil").join("sub"),
        base.join("evil").join("sub").join("ok.txt"),
    ];
    expected.sort();
    let sandbox_canon = sandbox.path().canonicalize().unwrap();
    let mut all = walk(&sandbox_canon);
    all.retain(|p| p.starts_with(&base) && p != &base);
    assert_eq!(all, expected, "skipped: {:?}", st.skipped);
    // Nothing outside the target directory either.
    let outside: Vec<_> = walk(&sandbox_canon)
        .into_iter()
        .filter(|p| !p.starts_with(&base) && !base.starts_with(p))
        .collect();
    assert!(outside.is_empty(), "{outside:?}");

    assert_eq!(
        std::fs::read(base.join("evil/good.txt")).unwrap(),
        b"data for /evil/good.txt"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(base.join("evil/good.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o7111, 0, "mode {m:o} keeps exec/setuid bits");
    }

    // Every hostile entry is recorded as skipped, with escaped text.
    let skipped: Vec<&str> = st.skipped.iter().map(|s| s.path.as_str()).collect();
    for needle in [
        "../../x",
        "/abs/path",
        "CON",
        "aux.txt",
        "com1",
        "trailing.",
        "link-out",
        "link-dir",
        "sub/../../../escape2",
    ] {
        assert!(
            skipped.iter().any(|s| s.contains(needle)),
            "{needle} not skipped: {skipped:?}"
        );
    }
    assert!(st
        .skipped
        .iter()
        .any(|s| s.path == "link-out" && s.reason.contains("symbolic link")));
    for s in &st.skipped {
        assert!(
            !s.path.contains('\0') && !s.path.contains('\u{1b}'),
            "{s:?}"
        );
    }
    assert!(st.skipped_count >= 14, "{}", st.skipped_count);

    // A top-level path whose last component is unusable is refused.
    let ids = mgr
        .download(sftp.clone(), vec!["/evil/..".into()], target.clone())
        .unwrap();
    let st = mgr.wait(&ids[0]).await.unwrap();
    assert_eq!(st.state, TransferState::Error);
    // Progress events were emitted, ending in a final state.
    assert!(events.lock().unwrap().iter().any(|s| s.state.is_final()));

    // Recursive delete refuses a tree whose listing contains unsafe names.
    let e = sftp.remove("/evil", true).await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidInput, "{e}");

    // A download of a file whose top-level name is fine works directly.
    let single = tempfile::tempdir().unwrap();
    let ids = mgr
        .download(
            sftp.clone(),
            vec!["/evil/good.txt".into()],
            single.path().into(),
        )
        .unwrap();
    assert_eq!(mgr.wait(&ids[0]).await.unwrap().state, TransferState::Done);
    conn.disconnect().await.unwrap();
}
