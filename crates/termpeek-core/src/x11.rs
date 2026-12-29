//! X11 forwarding (docs/design.md, "X11", S7).
//!
//! Off unless [`ConnectParams::x11`](crate::ConnectParams) is set. Then every
//! shell channel asks the server for X11 with a **fake** random
//! MIT-MAGIC-COOKIE-1. The real cookie of the local X server never leaves
//! this computer:
//!
//! 1. The server opens an `x11` channel for each remote X11 app. It is
//!    accepted only while a shell on this connection has forwarding
//!    requested; otherwise it is refused like any other unsolicited channel.
//! 2. The first bytes are the X11 connection setup, which must carry the fake
//!    cookie. If it does not, the channel is closed and the local X server is
//!    never contacted.
//! 3. The fake cookie is replaced with the real one (or with no
//!    authentication when there is none, so the X server applies its own
//!    access rules) and bytes are copied both ways.
//!
//! This is what OpenSSH calls *trusted* forwarding (`ssh -Y`): an accepted
//! app is a full client of the local X server and can read keystrokes and
//! screen content of other X11 apps. See docs/threat-model.md.

use std::fmt;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::forward::{self, Shared};

/// The only X11 authentication protocol offered and accepted.
pub const AUTH_PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";
const COOKIE_LEN: usize = 16;
/// A remote app must send its connection setup within this time.
const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Fixed part of the X11 connection setup request.
const SETUP_HEADER: usize = 12;
/// Longest authentication name or data accepted (the real ones are 18 and 16).
const MAX_AUTH_FIELD: usize = 256;
/// How long to look for a local X server when a shell opens. Windows takes
/// about two seconds to report a closed localhost port, hence the bound.
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Data from the server buffered for a busy X server before that one app is
/// disconnected. Larger than for port forwards: one full-screen image is
/// already several MiB.
const X11_BUFFER_CAP: usize = 64 * 1024 * 1024;
const MAX_XAUTHORITY: u64 = 1024 * 1024;

/// Whether a shell got X11 forwarding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum X11Status {
    /// The server accepted the request; remote X11 apps can connect.
    Active,
    /// No X server is running on this computer; nothing was requested.
    NoServer,
    /// The SSH server refused (`X11Forwarding no`, or no `xauth` there).
    Refused,
}

/// Where to find the local X server and its cookie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11Display {
    /// A `DISPLAY` value; `None` means there is no X server.
    pub display: Option<String>,
    /// The Xauthority file. A missing file is fine.
    pub xauthority: Option<PathBuf>,
}

impl X11Display {
    /// From `DISPLAY` and `XAUTHORITY` (default `~/.Xauthority`). Windows X
    /// servers (VcXsrv, Xming) do not set `DISPLAY`, so there it defaults to
    /// display 0 on localhost.
    pub fn from_env() -> Self {
        let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
        let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        Self {
            display: var("DISPLAY")
                .and_then(|v| v.into_string().ok())
                .or_else(|| cfg!(windows).then(|| ":0".to_string())),
            xauthority: var("XAUTHORITY")
                .map(PathBuf::from)
                .or_else(|| var(home).map(|h| Path::new(&h).join(".Xauthority"))),
        }
    }

    fn target(&self) -> Option<Target> {
        parse_display(self.display.as_deref()?)
    }

    /// The target, if something accepts connections there.
    async fn probe(&self) -> Option<Target> {
        let t = self.target()?;
        match tokio::time::timeout(PROBE_TIMEOUT, t.connect()).await {
            Ok(Ok(_)) => Some(t),
            _ => None,
        }
    }

    async fn real_cookie(&self, t: &Target, peer: Option<IpAddr>) -> Option<Cookie> {
        let f = tokio::fs::File::open(self.xauthority.as_ref()?)
            .await
            .ok()?;
        let mut data = Zeroizing::new(Vec::new());
        f.take(MAX_XAUTHORITY).read_to_end(&mut data).await.ok()?;
        let host = tokio::fs::read_to_string("/proc/sys/kernel/hostname")
            .await
            .unwrap_or_default();
        find_cookie(&data, t.number, peer, host.trim())
    }
}

// --------------------------------------------------------------- DISPLAY

#[derive(Debug, Clone, PartialEq, Eq)]
enum Addr {
    #[cfg(unix)]
    Unix(PathBuf),
    Tcp(String, u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    addr: Addr,
    number: u16,
    screen: u32,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

impl Target {
    /// Connect; also returns the peer address if it is another computer.
    async fn connect(&self) -> io::Result<(Box<dyn Stream>, Option<IpAddr>)> {
        match &self.addr {
            #[cfg(unix)]
            Addr::Unix(p) => Ok((Box::new(tokio::net::UnixStream::connect(p).await?), None)),
            Addr::Tcp(h, port) => {
                let s = TcpStream::connect((h.as_str(), *port)).await?;
                let _ = s.set_nodelay(true);
                let peer = s.peer_addr()?.ip().to_canonical();
                Ok((Box::new(s), (!peer.is_loopback()).then_some(peer)))
            }
        }
    }
}

/// `[host]:number[.screen]`, or a socket path ending in `:number` (XQuartz).
fn parse_display(s: &str) -> Option<Target> {
    let (host, rest) = s.rsplit_once(':')?;
    let (num, screen) = rest.split_once('.').unwrap_or((rest, "0"));
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    if !digits(num) || !digits(screen) {
        return None;
    }
    let number: u16 = num.parse().ok()?;
    let screen = screen.parse().ok()?;
    let tcp = |h: &str| Some(Addr::Tcp(h.to_string(), number.checked_add(6000)?));
    let local = host.is_empty() || host == "unix" || host.ends_with("/unix");
    let addr = if host.starts_with('/') && !local {
        #[cfg(unix)]
        {
            Addr::Unix(PathBuf::from(format!("{host}:{num}")))
        }
        #[cfg(not(unix))]
        return None;
    } else if local {
        #[cfg(unix)]
        {
            Addr::Unix(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
        }
        #[cfg(not(unix))]
        tcp("127.0.0.1")?
    } else {
        tcp(host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host))?
    };
    Some(Target {
        addr,
        number,
        screen,
    })
}

// --------------------------------------------------------------- cookies

/// A 16-byte cookie: zeroized on drop, never printed.
#[derive(Clone, PartialEq, Eq)]
struct Cookie(Zeroizing<[u8; COOKIE_LEN]>);

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cookie(..)")
    }
}

impl Cookie {
    fn random() -> Result<Self> {
        let mut c = Zeroizing::new([0u8; COOKIE_LEN]);
        getrandom::fill(c.as_mut_slice())
            .map_err(|_| Error::Internal("no random numbers available".into()))?;
        Ok(Self(c))
    }

    fn from_slice(d: &[u8]) -> Option<Self> {
        Some(Self(Zeroizing::new(d.try_into().ok()?)))
    }

    fn hex(&self) -> String {
        data_encoding::HEXLOWER.encode(self.0.as_slice())
    }

    /// Comparison without an early exit.
    fn matches(&self, other: &[u8]) -> bool {
        other.len() == COOKIE_LEN
            && self
                .0
                .iter()
                .zip(other)
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0
    }
}

/// Find the cookie for a display in an Xauthority file. `peer` is the address
/// of a non-local X server. A local entry for another host name is used only
/// if there is no exact one (the computer may have been renamed).
fn find_cookie(data: &[u8], number: u16, peer: Option<IpAddr>, hostname: &str) -> Option<Cookie> {
    const FAMILY_INET: u16 = 0;
    const FAMILY_INET6: u16 = 6;
    const FAMILY_LOCAL: u16 = 256;
    const FAMILY_WILD: u16 = 65535;

    fn u16be(d: &mut &[u8]) -> Option<u16> {
        let (v, rest) = d.split_first_chunk::<2>()?;
        *d = rest;
        Some(u16::from_be_bytes(*v))
    }
    fn field<'a>(d: &mut &'a [u8]) -> Option<&'a [u8]> {
        let n = usize::from(u16be(d)?);
        let (v, rest) = d.split_at_checked(n)?;
        *d = rest;
        Some(v)
    }

    let mut d = data;
    let mut fallback = None;
    let want = number.to_string();
    loop {
        let entry = (|| {
            Some((
                u16be(&mut d)?,
                field(&mut d)?,
                field(&mut d)?,
                field(&mut d)?,
                field(&mut d)?,
            ))
        })();
        let Some((family, addr, num, name, cookie)) = entry else {
            return fallback;
        };
        if !(num.is_empty() || num == want.as_bytes()) || name != AUTH_PROTOCOL.as_bytes() {
            continue;
        }
        let Some(cookie) = Cookie::from_slice(cookie) else {
            continue;
        };
        match (family, peer) {
            (FAMILY_WILD, _) => return Some(cookie),
            (FAMILY_LOCAL, None) if addr == hostname.as_bytes() => return Some(cookie),
            (FAMILY_LOCAL, None) => fallback = fallback.or(Some(cookie)),
            (FAMILY_INET, Some(IpAddr::V4(ip))) if addr == ip.octets() => return Some(cookie),
            (FAMILY_INET6, Some(IpAddr::V6(ip))) if addr == ip.octets() => return Some(cookie),
            _ => {}
        }
    }
}

// ----------------------------------------------------- connection setup

#[derive(Debug, PartialEq, Eq)]
enum Setup {
    /// More bytes are needed.
    Partial,
    /// Malformed, or not our fake cookie.
    Rejected,
    /// Cookie verified; send this to the X server instead of the input.
    Accepted(Zeroizing<Vec<u8>>),
}

/// Check the fake cookie in an X11 connection setup and swap in the real one.
/// Bytes after the setup are kept.
fn rewrite_setup(buf: &[u8], fake: &Cookie, real: Option<&Cookie>) -> Setup {
    let big_endian = match buf.first() {
        None => return Setup::Partial,
        Some(b'B') => true,
        Some(b'l') => false,
        Some(_) => return Setup::Rejected,
    };
    let Some((header, body)) = buf.split_at_checked(SETUP_HEADER) else {
        return Setup::Partial;
    };
    let read = |i: usize| {
        let b = [header[i], header[i + 1]];
        usize::from(if big_endian {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let (name_len, data_len) = (read(6), read(8));
    if name_len > MAX_AUTH_FIELD || data_len > MAX_AUTH_FIELD {
        return Setup::Rejected;
    }
    let data_at = name_len.next_multiple_of(4);
    let Some((auth, rest)) = body.split_at_checked(data_at + data_len.next_multiple_of(4)) else {
        return Setup::Partial;
    };
    if &auth[..name_len] != AUTH_PROTOCOL.as_bytes()
        || !fake.matches(&auth[data_at..data_at + data_len])
    {
        return Setup::Rejected;
    }
    let (name, cookie): (&[u8], &[u8]) = match real {
        Some(c) => (AUTH_PROTOCOL.as_bytes(), c.0.as_slice()),
        None => (&[], &[]),
    };
    let mut out = Zeroizing::new(Vec::with_capacity(buf.len()));
    out.extend_from_slice(&header[..6]);
    for f in [name, cookie] {
        let n = f.len() as u16; // 18 and 16, or 0
        out.extend_from_slice(&if big_endian {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        });
    }
    out.extend_from_slice(&header[10..]);
    for f in [name, cookie] {
        out.extend_from_slice(f);
        let padded = out.len().next_multiple_of(4);
        out.resize(padded, 0);
    }
    out.extend_from_slice(rest);
    Setup::Accepted(out)
}

// ------------------------------------------------------ per connection

#[derive(Default)]
struct Requests {
    /// Fake cookie; present while any shell has forwarding requested.
    fake: Option<Cookie>,
    pending_or_active: u32,
    active: u32,
}

/// X11 state of one connection, consulted for every server-opened `x11`
/// channel.
pub(crate) struct X11State {
    display: Option<Arc<X11Display>>,
    requests: Mutex<Requests>,
    channels: Arc<Shared>,
}

/// A shell's X11 request. Dropping it withdraws the permission to open new
/// X11 channels (apps already connected keep running, as with OpenSSH).
pub(crate) struct X11Request {
    state: Arc<X11State>,
    active: bool,
}

impl Drop for X11Request {
    fn drop(&mut self) {
        if let Ok(mut r) = self.state.requests.lock() {
            r.pending_or_active -= 1;
            r.active -= u32::from(self.active);
            if r.pending_or_active == 0 {
                r.fake = None;
            }
        }
    }
}

impl X11Request {
    pub(crate) fn activate(&mut self) {
        if let Ok(mut r) = self.state.requests.lock() {
            if !self.active {
                self.active = true;
                r.active += 1;
            }
        }
    }
}

impl X11State {
    pub(crate) fn new(display: Option<Arc<X11Display>>) -> Self {
        Self {
            display,
            requests: Mutex::default(),
            channels: Arc::new(Shared::new("x11", None)),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.display.is_some()
    }

    /// True while the server has accepted forwarding for an open shell.
    pub(crate) fn is_active(&self) -> bool {
        self.requests.lock().map(|r| r.active > 0).unwrap_or(false)
    }

    /// The screen number, if a local X server is running.
    pub(crate) async fn probe(&self) -> Option<u32> {
        Some(self.display.as_ref()?.probe().await?.screen)
    }

    /// Allow X11 channels from now on. Returns the fake cookie in hex.
    pub(crate) fn begin(self: &Arc<Self>) -> Result<(X11Request, String)> {
        let mut r = self
            .requests
            .lock()
            .map_err(|_| Error::Internal("X11 state lost".into()))?;
        let fake = match &r.fake {
            Some(c) => c.clone(),
            None => Cookie::random()?,
        };
        let hex = fake.hex();
        r.fake = Some(fake);
        r.pending_or_active += 1;
        let state = self.clone();
        Ok((
            X11Request {
                state,
                active: false,
            },
            hex,
        ))
    }

    /// The handler for an incoming `x11` channel, or `None` to refuse it.
    pub(crate) fn admit(&self) -> Option<Admitted> {
        let fake = self.requests.lock().ok()?.fake.clone()?;
        Some(Admitted {
            fake,
            display: self.display.clone()?,
            channels: self.channels.clone(),
        })
    }
}

pub(crate) struct Admitted {
    fake: Cookie,
    display: Arc<X11Display>,
    channels: Arc<Shared>,
}

impl Admitted {
    /// Serve one accepted X11 channel until either side closes.
    pub(crate) async fn serve(self, mut ch: Channel<Msg>) {
        if !self.channels.try_open() {
            let _ = ch.close().await;
            return;
        }
        match self.set_up(&mut ch).await {
            Ok(local) => {
                forward::pump(
                    ch,
                    local,
                    self.channels.clone(),
                    CancellationToken::new(),
                    X11_BUFFER_CAP,
                )
                .await;
            }
            Err(why) => {
                log::warn!("X11 channel closed: {why}");
                let _ = ch.close().await;
            }
        }
        self.channels.closed_one();
    }

    /// Verify the fake cookie, and only then connect to the X server.
    async fn set_up(
        &self,
        ch: &mut Channel<Msg>,
    ) -> std::result::Result<Box<dyn Stream>, &'static str> {
        let setup = tokio::time::timeout(SETUP_TIMEOUT, self.read_setup(ch))
            .await
            .map_err(|_| "no connection setup received")??;
        let target = self.display.target().ok_or("DISPLAY is not valid")?;
        let (mut local, peer) = tokio::time::timeout(CONNECT_TIMEOUT, target.connect())
            .await
            .ok()
            .and_then(|r| r.ok())
            .ok_or("the local X server does not answer")?;
        let real = self.display.real_cookie(&target, peer).await;
        let Setup::Accepted(out) = rewrite_setup(&setup, &self.fake, real.as_ref()) else {
            return Err("wrong authentication");
        };
        tokio::time::timeout(CONNECT_TIMEOUT, local.write_all(&out))
            .await
            .ok()
            .and_then(|r| r.ok())
            .ok_or("the local X server closed the connection")?;
        Ok(local)
    }

    /// Collect bytes until the setup is complete and its cookie verified.
    async fn read_setup(
        &self,
        ch: &mut Channel<Msg>,
    ) -> std::result::Result<Vec<u8>, &'static str> {
        let mut buf = Vec::new();
        loop {
            match ch.wait().await {
                Some(ChannelMsg::Data { data }) => buf.extend_from_slice(&data),
                Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                    return Err("closed before the connection setup")
                }
                Some(_) => continue,
            }
            match rewrite_setup(&buf, &self.fake, None) {
                Setup::Partial => {}
                Setup::Rejected => return Err("wrong authentication"),
                Setup::Accepted(_) => return Ok(buf),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(b: u8) -> Cookie {
        Cookie(Zeroizing::new([b; COOKIE_LEN]))
    }

    fn setup(big: bool, name: &[u8], data: &[u8]) -> Vec<u8> {
        let n = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let mut v = vec![if big { b'B' } else { b'l' }, 0];
        v.extend(n(11));
        v.extend(n(0));
        v.extend(n(name.len() as u16));
        v.extend(n(data.len() as u16));
        v.extend([0, 0]);
        for f in [name, data] {
            v.extend(f);
            v.resize(v.len().next_multiple_of(4), 0);
        }
        v
    }

    #[test]
    fn fake_cookie_is_replaced_in_both_byte_orders() {
        let (fake, real) = (cookie(1), cookie(2));
        for big in [false, true] {
            let mut input = setup(big, AUTH_PROTOCOL.as_bytes(), &[1; 16]);
            input.extend(b"next request");
            let mut want = setup(big, AUTH_PROTOCOL.as_bytes(), &[2; 16]);
            want.extend(b"next request");
            assert_eq!(
                rewrite_setup(&input, &fake, Some(&real)),
                Setup::Accepted(Zeroizing::new(want))
            );
            // Without a real cookie the fake one is removed, not passed on.
            let mut want = setup(big, b"", b"");
            want.extend(b"next request");
            assert_eq!(
                rewrite_setup(&input, &fake, None),
                Setup::Accepted(Zeroizing::new(want))
            );
        }
    }

    #[test]
    fn wrong_or_malformed_authentication_is_rejected() {
        let fake = cookie(1);
        let name = AUTH_PROTOCOL.as_bytes();
        let mut almost = [1u8; 16];
        almost[15] = 0;
        for bad in [
            setup(false, name, &almost),
            setup(false, name, &[1; 15]),
            setup(false, name, &[1; 17]),
            setup(false, name, b""),
            setup(false, b"", b""),
            setup(false, b"XDM-AUTHORIZATION-1", &[1; 16]),
            setup(true, name, &[0; 16]),
            setup(false, &[b'x'; MAX_AUTH_FIELD + 1], &[1; 16]),
            b"GET / HTTP/1.1\r\n".to_vec(),
        ] {
            assert_eq!(rewrite_setup(&bad, &fake, None), Setup::Rejected);
        }
    }

    #[test]
    fn every_split_of_the_setup_waits_for_more() {
        let full = setup(false, AUTH_PROTOCOL.as_bytes(), &[1; 16]);
        for n in 0..full.len() {
            assert_eq!(
                rewrite_setup(&full[..n], &cookie(1), None),
                Setup::Partial,
                "{n}"
            );
        }
    }

    fn entry(family: u16, addr: &[u8], num: &str, name: &str, data: &[u8]) -> Vec<u8> {
        let mut v = family.to_be_bytes().to_vec();
        for f in [addr, num.as_bytes(), name.as_bytes(), data] {
            v.extend((f.len() as u16).to_be_bytes());
            v.extend(f);
        }
        v
    }

    #[test]
    fn xauthority_lookup() {
        let ip4: IpAddr = "10.0.0.5".parse().unwrap();
        let ip6: IpAddr = "2001:db8::1".parse().unwrap();
        let IpAddr::V6(v6) = ip6 else { unreachable!() };
        let mut f = Vec::new();
        f.extend(entry(256, b"me", "0", "XDM-AUTHORIZATION-1", &[9; 16]));
        f.extend(entry(256, b"me", "0", AUTH_PROTOCOL, &[9; 8]));
        f.extend(entry(256, b"other", "0", AUTH_PROTOCOL, &[1; 16]));
        f.extend(entry(256, b"me", "1", AUTH_PROTOCOL, &[2; 16]));
        f.extend(entry(256, b"me", "0", AUTH_PROTOCOL, &[3; 16]));
        f.extend(entry(0, &[10, 0, 0, 5], "0", AUTH_PROTOCOL, &[4; 16]));
        f.extend(entry(6, &v6.octets(), "0", AUTH_PROTOCOL, &[5; 16]));
        assert_eq!(find_cookie(&f, 0, None, "me"), Some(cookie(3)));
        assert_eq!(find_cookie(&f, 1, None, "me"), Some(cookie(2)));
        assert_eq!(find_cookie(&f, 0, None, "renamed"), Some(cookie(1)));
        assert_eq!(find_cookie(&f, 7, None, "me"), None);
        assert_eq!(find_cookie(&f, 0, Some(ip4), "me"), Some(cookie(4)));
        assert_eq!(find_cookie(&f, 0, Some(ip6), "me"), Some(cookie(5)));
        // Xwayland writes a wildcard entry without a display number.
        let wild = entry(65535, b"", "", AUTH_PROTOCOL, &[6; 16]);
        assert_eq!(find_cookie(&wild, 3, None, "me"), Some(cookie(6)));
        // A truncated file ends the search without a panic.
        for n in 0..f.len() {
            let _ = find_cookie(&f[..n], 0, None, "me");
        }
    }

    #[test]
    fn display_values() {
        let tcp = |h: &str, p| Some(Addr::Tcp(h.into(), p));
        let addr = |s| parse_display(s).map(|t| t.addr);
        assert_eq!(addr("localhost:10.0"), tcp("localhost", 6010));
        assert_eq!(addr("192.168.1.5:0"), tcp("192.168.1.5", 6000));
        assert_eq!(addr("[::1]:1"), tcp("::1", 6001));
        assert_eq!(parse_display("localhost:0.2").map(|t| t.screen), Some(2));
        for bad in [
            "", ":", "host", ":x", ":0.", ":-1", ":+1", ":99999", "h:60000",
        ] {
            assert_eq!(parse_display(bad), None, "{bad:?}");
        }
        #[cfg(unix)]
        {
            let unix = |p: &str| Some(Addr::Unix(p.into()));
            assert_eq!(addr(":0"), unix("/tmp/.X11-unix/X0"));
            assert_eq!(addr("unix:3.1"), unix("/tmp/.X11-unix/X3"));
            assert_eq!(
                addr("/private/tmp/com.apple.launchd.abc/org.xquartz:0"),
                unix("/private/tmp/com.apple.launchd.abc/org.xquartz:0")
            );
        }
        #[cfg(windows)]
        assert_eq!(addr(":0"), tcp("127.0.0.1", 6000));
    }

    #[test]
    fn channels_are_admitted_only_while_requested() {
        let display = X11Display {
            display: Some(":0".into()),
            xauthority: None,
        };
        let st = Arc::new(X11State::new(Some(Arc::new(display))));
        assert!(st.admit().is_none());
        let (mut a, hex_a) = st.begin().unwrap();
        let (b, hex_b) = st.begin().unwrap();
        assert_eq!(hex_a.len(), 32);
        assert_eq!(hex_a, hex_b, "one cookie per connection");
        assert!(st.admit().is_some() && !st.is_active());
        a.activate();
        a.activate();
        assert!(st.is_active());
        drop(a);
        assert!(st.admit().is_some() && !st.is_active());
        drop(b);
        assert!(st.admit().is_none());
        let (_c, hex_c) = st.begin().unwrap();
        assert_ne!(hex_a, hex_c, "a later request gets a new cookie");
    }
}
