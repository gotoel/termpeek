//! Port forwards against the shared Docker `target` host. Skipped unless
//! TERMPEEK_TEST_TARGET_PORT is set.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use termpeek_core::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

macro_rules! env_or_skip {
    () => {
        match Env::get() {
            Some(e) => e,
            None => return,
        }
    };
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

async fn read_banner(s: &mut TcpStream) -> String {
    let mut buf = vec![0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf))
        .await
        .expect("no banner")
        .unwrap();
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

fn sink() -> (ForwardSink, Arc<Mutex<Vec<ForwardStatus>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    (
        Arc::new(move |st: &ForwardStatus| s.lock().unwrap().push(st.clone())),
        seen,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn local_forward_reaches_remote_service() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let (sink, seen) = sink();
    let fw = Forwards::new(conn.clone(), Some(sink));
    let st = fw
        .start(ForwardSpec::local("l1", 0, "127.0.0.1", 22))
        .await
        .unwrap();
    assert_eq!(st.state, ForwardState::Active);
    let port = st.bound_port.unwrap();
    // Listener is on loopback only.
    assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_err());

    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let banner = read_banner(&mut s).await;
    assert!(banner.starts_with("SSH-2.0-OpenSSH"), "{banner:?}");
    s.write_all(b"SSH-2.0-termpeek-test\r\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let live = fw.status_of("l1").unwrap();
    assert_eq!(live.connections, 1);
    assert!(live.bytes_in >= banner.len() as u64);
    assert!(live.bytes_out >= 21);
    drop(s);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(fw.status_of("l1").unwrap().connections, 0);

    // Starting the same id twice is refused; stop works.
    assert_eq!(
        fw.start(ForwardSpec::local("l1", 0, "127.0.0.1", 22))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::AlreadyExists
    );
    fw.stop("l1").await.unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.state == ForwardState::Stopped));
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_forward_and_local_forward_echo_round_trip() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let echo = echo_server().await;
    let fw = Forwards::new(conn.clone(), None);
    let r = fw
        .start(ForwardSpec::remote("r1", 0, "127.0.0.1", echo))
        .await
        .unwrap();
    let rport = r.bound_port.unwrap();
    assert!(rport > 0);

    // From the server: connect to the remote port, reach our echo server.
    let (out, status) = conn
        .exec_capture(
            &format!(
                "bash -c 'exec 3<>/dev/tcp/127.0.0.1/{rport}; printf remote-ping >&3; head -c 11 <&3'"
            ),
            64,
        )
        .await
        .unwrap();
    assert_eq!(status, Some(0));
    assert_eq!(String::from_utf8_lossy(&out), "remote-ping");

    // From here: local forward -> server's remote-forward port -> back to
    // our echo server, i.e. both directions of both forward kinds.
    let l = fw
        .start(ForwardSpec::local("l1", 0, "127.0.0.1", rport))
        .await
        .unwrap();
    let mut s = TcpStream::connect(("127.0.0.1", l.bound_port.unwrap()))
        .await
        .unwrap();
    let payload = pseudo_random(300_000, 5);
    let (mut rd, mut wr) = s.split();
    let send = async {
        wr.write_all(&payload).await.unwrap();
    };
    let mut got = vec![0u8; payload.len()];
    let recv = async {
        tokio::time::timeout(Duration::from_secs(20), rd.read_exact(&mut got))
            .await
            .expect("echo timed out")
            .unwrap();
    };
    tokio::join!(send, recv);
    assert_eq!(sha256_hex(&got), sha256_hex(&payload));
    let rs = fw.status_of("r1").unwrap();
    assert!(rs.bytes_in >= payload.len() as u64 && rs.bytes_out >= payload.len() as u64);
    drop(s);

    fw.stop("r1").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_, status) = conn
        .exec_capture(
            &format!("bash -c 'exec 3<>/dev/tcp/127.0.0.1/{rport}' 2>/dev/null"),
            64,
        )
        .await
        .unwrap();
    assert_ne!(status, Some(0), "remote port still open after stop");
    conn.disconnect().await.unwrap();
}

async fn socks_connect(port: u16, req: &[u8]) -> (TcpStream, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut m = [0u8; 2];
    s.read_exact(&mut m).await.unwrap();
    assert_eq!(m, [5, 0]);
    s.write_all(req).await.unwrap();
    let mut rep = vec![0u8; 10];
    tokio::time::timeout(Duration::from_secs(10), s.read_exact(&mut rep))
        .await
        .expect("no SOCKS reply")
        .unwrap();
    (s, rep)
}

#[tokio::test(flavor = "multi_thread")]
async fn socks5_dynamic_forward_including_malformed_handshakes() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let fw = Forwards::new(conn.clone(), None);
    let st = fw.start(ForwardSpec::dynamic("d1", 0)).await.unwrap();
    let port = st.bound_port.unwrap();

    // IPv4 CONNECT to the server's own sshd.
    let (mut s, rep) = socks_connect(port, &[5, 1, 0, 1, 127, 0, 0, 1, 0, 22]).await;
    assert_eq!(&rep[..2], &[5, 0]);
    assert!(read_banner(&mut s).await.starts_with("SSH-2.0-"));
    drop(s);
    // Domain name.
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend_from_slice(b"localhost");
    req.extend_from_slice(&[0, 22]);
    let (mut s, rep) = socks_connect(port, &req).await;
    assert_eq!(&rep[..2], &[5, 0]);
    assert!(read_banner(&mut s).await.starts_with("SSH-2.0-"));
    drop(s);
    // Closed port on the server: refused, reported as such.
    let (_, rep) = socks_connect(port, &[5, 1, 0, 1, 127, 0, 0, 1, 0, 1]).await;
    assert_eq!(rep[0], 5);
    assert_ne!(rep[1], 0);
    // BIND is not supported.
    let (_, rep) = socks_connect(port, &[5, 2, 0, 1, 127, 0, 0, 1, 0, 22]).await;
    assert_eq!(&rep[..2], &[5, 7]);

    // Malformed greetings get the connection closed.
    for bad in [
        &[4u8, 1, 0, 22, 127, 0, 0, 1, 0][..],
        &[5, 0][..],
        &[0x16, 3, 1][..],
    ] {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(bad).await.unwrap();
        let mut buf = [0u8; 16];
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
            .await
            .expect("malformed handshake left open")
            .unwrap_or(0);
        assert_eq!(n, 0, "{bad:?} got {:?}", &buf[..n]);
    }
    // No acceptable method: refusal then close.
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(&[5, 1, 2]).await.unwrap();
    let mut buf = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut buf)).await;
    assert_eq!(buf, vec![5, 0xff]);
    // The forward survived all of that.
    assert_eq!(fw.status_of("d1").unwrap().state, ForwardState::Active);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(fw.status_of("d1").unwrap().connections, 0);
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bind_policy_and_port_in_use() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let fw = Forwards::new(conn.clone(), None);
    let mut spec = ForwardSpec::local("wide", 0, "127.0.0.1", 22);
    spec.bind_host = "0.0.0.0".into();
    let e = fw.start(spec).await.unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidInput, "{e}");

    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy = held.local_addr().unwrap().port();
    let e = fw
        .start(ForwardSpec::local("busy", busy, "127.0.0.1", 22))
        .await
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::AlreadyExists, "{e}");
    assert!(e.to_string().contains("already in use"));
    let st = fw.status_of("busy").unwrap();
    assert_eq!(st.state, ForwardState::Error);
    assert!(st.error.unwrap().contains("already in use"));
    conn.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn forwards_stop_when_connection_drops() {
    let env = env_or_skip!();
    let dir = tempfile::tempdir().unwrap();
    let Some(conn) = target_conn(&env, dir.path()).await else {
        return;
    };
    let echo = echo_server().await;
    let (sink, seen) = sink();
    let fw = Forwards::new(conn.clone(), Some(sink));
    let l = fw
        .start(ForwardSpec::local("l", 0, "127.0.0.1", 22))
        .await
        .unwrap();
    let d = fw.start(ForwardSpec::dynamic("d", 0)).await.unwrap();
    fw.start(ForwardSpec::remote("r", 0, "127.0.0.1", echo))
        .await
        .unwrap();
    // A live forwarded connection too.
    let mut s = TcpStream::connect(("127.0.0.1", l.bound_port.unwrap()))
        .await
        .unwrap();
    assert!(read_banner(&mut s).await.starts_with("SSH-2.0-"));

    // Kill the session from the server side.
    let (sh, _out) = conn.open_shell(80, 24).await.unwrap();
    sh.write(b"kill -9 $PPID\n").await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), conn.closed())
        .await
        .expect("drop not detected");
    tokio::time::sleep(Duration::from_millis(500)).await;
    for id in ["l", "d", "r"] {
        let st = fw.status_of(id).unwrap();
        assert_eq!(st.state, ForwardState::Stopped, "{id}: {st:?}");
        assert!(
            st.error.as_deref().unwrap_or("").contains("closed"),
            "{st:?}"
        );
    }
    assert!(TcpStream::connect(("127.0.0.1", l.bound_port.unwrap()))
        .await
        .is_err());
    assert!(TcpStream::connect(("127.0.0.1", d.bound_port.unwrap()))
        .await
        .is_err());
    // The live forwarded connection was closed as well.
    let mut buf = [0u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
        .await
        .expect("forwarded connection left open")
        .unwrap_or(0);
    assert_eq!(n, 0);
    assert!(seen
        .lock()
        .unwrap()
        .iter()
        .any(|s| s.forward_id == "r" && s.state == ForwardState::Stopped));
    // Starting on a dead connection fails cleanly.
    assert!(fw.start(ForwardSpec::dynamic("late", 0)).await.is_err());
}
