//! Follow-terminal-folder: OSC 7 parsing and shell integration (docs/design.md, "Files and folder tracking").
//!
//! [`Osc7Parser`] watches terminal output for `ESC ] 7 ; file://host/path`
//! terminated by BEL or ST (`ESC \`). It only observes: the byte stream is
//! passed on unchanged by the caller. Sequences may be split across any
//! number of chunks. Server output is hostile (S10), so payloads are bounded,
//! must be valid `file://` URLs, and decode to an absolute UTF-8 path without
//! control characters; anything else is dropped silently.

/// Maximum OSC 7 payload accepted (bytes after `7;`).
pub const MAX_OSC7_PAYLOAD: usize = 4096;

/// A working-directory change reported by the remote shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CwdChange {
    /// Host part of the URL as sent by the shell (may be empty). Untrusted;
    /// informational only.
    pub host: String,
    /// Absolute, percent-decoded path.
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    /// Saw ESC.
    Esc,
    /// Saw ESC ]; collecting the numeric OSC code.
    OscCode,
    /// Inside an OSC we do not care about; wait for its terminator.
    OtherOsc,
    /// Inside an ignored OSC, saw ESC.
    OtherOscEsc,
    /// Inside OSC 7 payload.
    Payload,
    /// Inside OSC 7 payload, saw ESC (expecting `\`).
    PayloadEsc,
    /// Payload exceeded the limit; wait for the terminator, then drop.
    Overflow,
    OverflowEsc,
}

/// Streaming OSC 7 detector. Feed every output chunk to [`Osc7Parser::feed`].
#[derive(Debug)]
pub struct Osc7Parser {
    state: State,
    code: Vec<u8>,
    payload: Vec<u8>,
}

impl Default for Osc7Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Osc7Parser {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            code: Vec::with_capacity(4),
            payload: Vec::new(),
        }
    }

    /// Scan `chunk`, returning any completed, valid cwd changes in order.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<CwdChange> {
        let mut out = Vec::new();
        for &b in chunk {
            self.step(b, &mut out);
        }
        out
    }

    fn step(&mut self, b: u8, out: &mut Vec<CwdChange>) {
        const ESC: u8 = 0x1b;
        const BEL: u8 = 0x07;
        const CAN: u8 = 0x18;
        const SUB: u8 = 0x1a;
        self.state = match self.state {
            State::Ground => {
                if b == ESC {
                    State::Esc
                } else {
                    State::Ground
                }
            }
            State::Esc => match b {
                b']' => {
                    self.code.clear();
                    State::OscCode
                }
                ESC => State::Esc,
                _ => State::Ground,
            },
            State::OscCode => match b {
                b'0'..=b'9' if self.code.len() < 8 => {
                    self.code.push(b);
                    State::OscCode
                }
                b';' if self.code == b"7" => {
                    self.payload.clear();
                    State::Payload
                }
                BEL | CAN | SUB => State::Ground,
                ESC => State::OtherOscEsc,
                _ => State::OtherOsc,
            },
            State::OtherOsc => match b {
                BEL | CAN | SUB => State::Ground,
                ESC => State::OtherOscEsc,
                _ => State::OtherOsc,
            },
            State::OtherOscEsc => match b {
                b']' => {
                    // ESC terminated the old sequence and starts a new OSC.
                    self.code.clear();
                    State::OscCode
                }
                ESC => State::Esc,
                _ => State::Ground,
            },
            State::Payload => match b {
                BEL => {
                    self.finish(out);
                    State::Ground
                }
                ESC => State::PayloadEsc,
                CAN | SUB => {
                    self.payload.clear();
                    State::Ground
                }
                _ if self.payload.len() >= MAX_OSC7_PAYLOAD => {
                    self.payload.clear();
                    State::Overflow
                }
                _ => {
                    self.payload.push(b);
                    State::Payload
                }
            },
            State::PayloadEsc => match b {
                b'\\' => {
                    self.finish(out);
                    State::Ground
                }
                b']' => {
                    // Unterminated OSC 7 interrupted by a new OSC: drop it.
                    self.payload.clear();
                    self.code.clear();
                    State::OscCode
                }
                ESC => {
                    self.payload.clear();
                    State::Esc
                }
                _ => {
                    self.payload.clear();
                    State::Ground
                }
            },
            State::Overflow => match b {
                BEL | CAN | SUB => State::Ground,
                ESC => State::OverflowEsc,
                _ => State::Overflow,
            },
            State::OverflowEsc => match b {
                b']' => {
                    self.code.clear();
                    State::OscCode
                }
                ESC => State::Esc,
                _ => State::Ground,
            },
        };
    }

    fn finish(&mut self, out: &mut Vec<CwdChange>) {
        let payload = std::mem::take(&mut self.payload);
        if let Some(c) = parse_osc7_payload(&payload) {
            out.push(c);
        }
    }
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Strict percent-decoding: a `%` must be followed by two hex digits.
pub fn percent_decode(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while let Some(&b) = input.get(i) {
        if b == b'%' {
            let hi = hex(*input.get(i + 1)?)?;
            let lo = hex(*input.get(i + 2)?)?;
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    Some(out)
}

/// Parse the text between `7;` and the terminator.
pub fn parse_osc7_payload(payload: &[u8]) -> Option<CwdChange> {
    if payload.len() > MAX_OSC7_PAYLOAD {
        return None;
    }
    // The raw payload must be printable ASCII (shells percent-encode the rest).
    if payload.iter().any(|&b| !(0x21..=0x7e).contains(&b)) {
        return None;
    }
    let rest = payload.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let (host, path) = rest.split_at(slash);
    let host = std::str::from_utf8(host).ok()?;
    if host.contains(['%', '@', '?', '#']) {
        return None;
    }
    // Strip a query/fragment if a shell ever sends one (not part of the path).
    let path = match path.iter().position(|&b| b == b'?' || b == b'#') {
        Some(i) => path.get(..i)?,
        None => path,
    };
    let decoded = percent_decode(path)?;
    let path = String::from_utf8(decoded).ok()?;
    if !path.starts_with('/') || path.chars().any(char::is_control) {
        return None;
    }
    Some(CwdChange {
        host: host.to_string(),
        path,
    })
}

/// Remote login shell family, for choosing the integration snippet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
}

impl ShellKind {
    /// Map a login shell path such as `/usr/bin/zsh` to a kind.
    pub fn from_shell_path(path: &str) -> Option<Self> {
        let base = path.trim().rsplit('/').next()?;
        match base {
            // Not "sh": that is dash or ash on many systems, which cannot run the hook.
            "bash" => Some(ShellKind::Bash),
            "zsh" => Some(ShellKind::Zsh),
            "fish" => Some(ShellKind::Fish),
            _ => None,
        }
    }
}

// The hook percent-encodes every byte outside [A-Za-z0-9/._~-] in the C
// locale, then prints the OSC 7 sequence terminated by BEL.
const BASH_HOOK: &str = r#"__termpeek_osc7(){ local LC_ALL=C s="$PWD" o= c i; for ((i=0;i<${#s};i++)); do c=${s:i:1}; case "$c" in [-/._~[:alnum:]]) o+="$c";; *) printf -v c '%%%02X' "'$c"; o+="$c";; esac; done; printf '\033]7;file://%s%s\a' "${HOSTNAME}" "$o"; }; case ";${PROMPT_COMMAND};" in *";__termpeek_osc7;"*) ;; *) PROMPT_COMMAND="__termpeek_osc7;${PROMPT_COMMAND}";; esac"#;

const ZSH_HOOK: &str = r#"__termpeek_osc7(){ emulate -L zsh; local LC_ALL=C s="$PWD" o= c i; for ((i=1;i<=${#s};i++)); do c="${s[i]}"; case "$c" in ([-/._~[:alnum:]]) o+="$c";; (*) printf -v c '%%%02X' "'$c"; o+="$c";; esac; done; printf '\033]7;file://%s%s\a' "${HOST}" "$o"; }; autoload -Uz add-zsh-hook; add-zsh-hook precmd __termpeek_osc7"#;

const FISH_HOOK: &str = r#"function __termpeek_osc7 --on-event fish_prompt; printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD); end"#;

/// The prompt-hook definition for `kind`, without the surrounding leading
/// space / screen cleanup. Idempotent: running it twice installs one hook.
pub fn shell_integration_snippet(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::Bash => BASH_HOOK,
        ShellKind::Zsh => ZSH_HOOK,
        ShellKind::Fish => FISH_HOOK,
    }
}

/// Printed by the setup line once it has run. A private OSC number that
/// terminals ignore; the typed line only contains it in escaped form, so its
/// echo never matches.
const SETUP_DONE: &[u8] = b"\x1b]7770;termpeek\x07";
/// Output held back at most while waiting for [`SETUP_DONE`].
const MAX_HELD: usize = 64 * 1024;

/// The exact bytes to write to the shell to enable integration: a leading
/// space (so bash `HISTCONTROL=ignorespace`/`ignoreboth`, zsh
/// `HIST_IGNORE_SPACE` and fish keep it out of history), the hook, and the
/// [`SETUP_DONE`] mark. Bash also drops the line from its history when it was
/// recorded anyway. [`SetupEcho`] keeps the echo of the line off the screen.
pub fn shell_integration_line(kind: ShellKind) -> String {
    let snippet = shell_integration_snippet(kind);
    let end = match kind {
        ShellKind::Bash => {
            r#"; case "$(history 1)" in *__termpeek_osc7*) history -d "$(history 1 | { read -r n _; echo "$n"; })";; esac; printf '\033]7770;termpeek\a'"#
        }
        ShellKind::Zsh => r#"; printf '\033]7770;termpeek\a'"#,
        ShellKind::Fish => r#"; printf '\e]7770;termpeek\a'"#,
    };
    format!(" {snippet}{end}\n")
}

/// Removes the echo of the setup line from the terminal output.
///
/// Erasing it on screen afterwards cannot be made reliable: how many rows it
/// takes depends on the prompt, the width and resizes. So output is held from
/// the moment the line is sent until the shell reports it has run, and passed
/// on without the echo. If the report does not come (not really a shell, or it
/// is busy) everything held is passed on unchanged.
#[derive(Debug, Default)]
pub struct SetupEcho {
    held: Option<Vec<u8>>,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `held` without the echoed setup line. It is there twice when it was sent
/// before the prompt: echoed by the tty, then again by the shell's line editor.
fn without_echo(mut held: &[u8]) -> Vec<u8> {
    let start = |h: &[u8]| {
        [&b"__termpeek_osc7(){"[..], b"function __termpeek_osc7"]
            .iter()
            .filter_map(|n| find(h, n))
            .min()
    };
    let mut out = Vec::new();
    let mut found = false;
    while let Some(i) = start(held) {
        found = true;
        let (before, echo) = held.split_at(i);
        out.extend_from_slice(before);
        let line_end = echo.iter().position(|&b| b == b'\n').map(|n| n + 1);
        held = line_end.and_then(|n| echo.get(n..)).unwrap_or_default();
        if start(held).is_none() {
            // The line editor's echo: the rest is wrapping and redraws of it.
            return out;
        }
    }
    if !found {
        // Echoed with syntax colouring in between: nothing else is expected here.
        return Vec::new();
    }
    out
}

impl SetupEcho {
    /// The setup line is about to be sent: hold output from now on.
    pub fn begin(&mut self) {
        self.held.get_or_insert_with(Vec::new);
    }

    pub fn active(&self) -> bool {
        self.held.is_some()
    }

    /// Give up waiting: returns what was held, unchanged.
    pub fn abandon(&mut self) -> Vec<u8> {
        self.held.take().unwrap_or_default()
    }

    /// Output to show for this chunk.
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        let Some(held) = self.held.as_mut() else {
            return data.to_vec();
        };
        held.extend_from_slice(data);
        let Some(i) = find(held, SETUP_DONE) else {
            return if held.len() > MAX_HELD {
                self.abandon()
            } else {
                Vec::new()
            };
        };
        let mut out = without_echo(held.get(..i).unwrap_or_default());
        // The shell prints a new prompt next: put it over the one already shown.
        out.extend_from_slice(b"\r\x1b[K");
        out.extend_from_slice(held.get(i + SETUP_DONE.len()..).unwrap_or_default());
        self.held = None;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(p: &mut Osc7Parser, chunks: &[&[u8]]) -> Vec<CwdChange> {
        chunks.iter().flat_map(|c| p.feed(c)).collect()
    }

    fn path(s: &str) -> CwdChange {
        CwdChange {
            host: "h".into(),
            path: s.into(),
        }
    }

    #[test]
    fn bel_and_st_terminators() {
        let mut p = Osc7Parser::new();
        assert_eq!(p.feed(b"\x1b]7;file://h/tmp\x07"), vec![path("/tmp")]);
        assert_eq!(
            p.feed(b"\x1b]7;file://h/var/log\x1b\\"),
            vec![path("/var/log")]
        );
    }

    #[test]
    fn embedded_in_output() {
        let mut p = Osc7Parser::new();
        let out = p.feed(b"user@h:~$ ls\r\nfoo bar\r\n\x1b]0;title\x07\x1b]7;file://h/home/u\x07\x1b[32muser@h\x1b[0m$ ");
        assert_eq!(out, vec![path("/home/u")]);
    }

    #[test]
    fn split_at_every_byte() {
        let seq = b"xx\x1b]7;file://h/a%20b/c\x1b\\yy\x1b]7;file://h/d\x07";
        let mut p = Osc7Parser::new();
        let mut out = Vec::new();
        for b in seq.iter() {
            out.extend(p.feed(std::slice::from_ref(b)));
        }
        assert_eq!(out, vec![path("/a b/c"), path("/d")]);
    }

    #[test]
    fn split_at_every_position() {
        let seq: &[u8] = b"\x1b]7;file://h/srv/%E6%97%A5\x1b\\";
        for i in 0..=seq.len() {
            let mut p = Osc7Parser::new();
            let (a, b) = seq.split_at(i);
            assert_eq!(
                feed_all(&mut p, &[a, b]),
                vec![path("/srv/日")],
                "split {i}"
            );
        }
    }

    #[test]
    fn empty_host_and_percent_decoding() {
        let mut p = Osc7Parser::new();
        let out = p.feed(b"\x1b]7;file:///x%2Fy%25z\x07");
        assert_eq!(
            out,
            vec![CwdChange {
                host: String::new(),
                path: "/x/y%z".into()
            }]
        );
    }

    #[test]
    fn other_osc_ignored() {
        let mut p = Osc7Parser::new();
        assert!(p.feed(b"\x1b]0;file://h/tmp\x07").is_empty());
        assert!(p.feed(b"\x1b]77;file://h/tmp\x07").is_empty());
        assert!(p.feed(b"\x1b]777;file://h/tmp\x1b\\").is_empty());
        assert!(p.feed(b"\x1b]52;c;ZXZpbA==\x07").is_empty());
        // Ordinary text containing "]7;" without ESC.
        assert!(p.feed(b"]7;file://h/tmp\x07").is_empty());
        // Parser still works afterwards.
        assert_eq!(p.feed(b"\x1b]7;file://h/ok\x07"), vec![path("/ok")]);
    }

    #[test]
    fn hostile_payloads_rejected() {
        let cases: &[&[u8]] = &[
            b"\x1b]7;http://h/tmp\x07",
            b"\x1b]7;file://h\x07",
            b"\x1b]7;file://h/bad%zz\x07",
            b"\x1b]7;file://h/trunc%4\x07",
            b"\x1b]7;file://h/nul%00x\x07",
            b"\x1b]7;file://h/nl%0Ax\x07",
            b"\x1b]7;file://h/esc%1B[31m\x07",
            b"\x1b]7;file://h/bad%FFutf8\x07",
            b"\x1b]7;file://h/sp ace\x07",
            b"\x1b]7;file://u@h/x\x07",
            b"\x1b]7;file://h%2F/x\x07",
            b"\x1b]7;file://h/c1\xc2\x9b\x07",
            b"\x1b]7;\x07",
            b"\x1b]7;file://h/a\x1bX/b\x07",
        ];
        for c in cases {
            let mut p = Osc7Parser::new();
            assert!(p.feed(c).is_empty(), "{:?}", String::from_utf8_lossy(c));
            // And recovers.
            assert_eq!(p.feed(b"\x1b]7;file://h/ok\x07"), vec![path("/ok")]);
        }
    }

    #[test]
    fn oversized_payload_dropped_until_terminator() {
        let mut p = Osc7Parser::new();
        let mut big = b"\x1b]7;file://h/".to_vec();
        big.extend(std::iter::repeat_n(b'a', MAX_OSC7_PAYLOAD * 4));
        assert!(p.feed(&big).is_empty());
        // Bytes after the overflow but before the terminator are not parsed as a new payload.
        assert!(p.feed(b"/tmp\x07").is_empty());
        assert_eq!(p.feed(b"\x1b]7;file://h/ok\x07"), vec![path("/ok")]);
        // Exactly at the limit is accepted.
        let mut p = Osc7Parser::new();
        let mut at = b"\x1b]7;file://h/".to_vec();
        let fill = MAX_OSC7_PAYLOAD - b"file://h/".len();
        at.extend(std::iter::repeat_n(b'b', fill));
        at.push(0x07);
        let out = p.feed(&at);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].path.len(), fill + 1);
    }

    #[test]
    fn interrupted_sequences() {
        let mut p = Osc7Parser::new();
        // CAN aborts.
        assert!(p.feed(b"\x1b]7;file://h/x\x18\x07").is_empty());
        // A new OSC 7 inside an unterminated one: only the second counts.
        assert_eq!(
            p.feed(b"\x1b]7;file://h/first\x1b]7;file://h/second\x07"),
            vec![path("/second")]
        );
        // ESC ESC ] still starts an OSC.
        assert_eq!(p.feed(b"\x1b\x1b]7;file://h/z\x07"), vec![path("/z")]);
        // Overlong numeric code is ignored.
        assert!(p.feed(b"\x1b]000000000007;file://h/x\x07").is_empty());
    }

    #[test]
    fn random_garbage_never_panics() {
        // Deterministic pseudo-random bytes biased towards ESC, ], 7, ;, BEL.
        let alphabet = b"\x1b]7;\x07\\file:/%0aA\x18";
        let mut x: u32 = 0x1234_5678;
        let mut p = Osc7Parser::new();
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let b = alphabet[(x as usize) % alphabet.len()];
            for c in p.feed(&[b]) {
                assert!(c.path.starts_with('/'));
                assert!(!c.path.chars().any(char::is_control));
            }
        }
    }

    #[test]
    fn shell_kind_detection() {
        assert_eq!(
            ShellKind::from_shell_path("/bin/bash\n"),
            Some(ShellKind::Bash)
        );
        assert_eq!(
            ShellKind::from_shell_path("/usr/bin/zsh"),
            Some(ShellKind::Zsh)
        );
        assert_eq!(
            ShellKind::from_shell_path("/usr/local/bin/fish"),
            Some(ShellKind::Fish)
        );
        assert_eq!(ShellKind::from_shell_path("/bin/tcsh"), None);
        assert_eq!(ShellKind::from_shell_path("/bin/sh"), None);
    }

    #[test]
    fn integration_line_shape() {
        for k in [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish] {
            let l = shell_integration_line(k);
            assert!(l.starts_with(' '));
            assert!(l.ends_with('\n'));
            assert_eq!(l.matches('\n').count(), 1, "must be one line");
            assert!(l.contains("__termpeek_osc7"));
            assert!(find(l.as_bytes(), SETUP_DONE).is_none());
        }
    }

    fn setup(chunks: &[&[u8]]) -> String {
        let mut e = SetupEcho::default();
        let mut out = e.feed(b"$ ");
        e.begin();
        for c in chunks {
            out.extend(e.feed(c));
        }
        assert!(!e.active());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn setup_echo_is_removed_however_it_is_split() {
        let line = shell_integration_line(ShellKind::Bash);
        let mut stream = line.trim_end().replace("; ", ";  \r").into_bytes();
        stream.extend(b"\r\n\x1b[?2004l\r");
        stream.extend(SETUP_DONE);
        stream.extend(b"$ ls");
        let want = "$  \r\x1b[K$ ls";
        assert_eq!(setup(&[&stream]), want);
        let bytes: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(setup(&bytes), want);
    }

    #[test]
    fn output_before_a_late_prompt_survives() {
        let line = shell_integration_line(ShellKind::Bash);
        let line = line.trim_end();
        let mut stream = format!("{line}\r\nWelcome\r\nme@h$ {line}\r\n").into_bytes();
        stream.extend(SETUP_DONE);
        stream.extend(b"me@h$ ");
        let out = setup(&[&stream]);
        assert!(out.contains("Welcome\r\n"), "{out:?}");
        assert!(!out.contains("osc7"), "{out:?}");
        assert!(out.ends_with("\r\x1b[Kme@h$ "), "{out:?}");
    }

    #[test]
    fn held_output_is_never_lost_without_the_mark() {
        let mut e = SetupEcho::default();
        e.begin();
        assert!(e.feed(b"1) start menu\r\n").is_empty());
        assert_eq!(e.abandon(), b"1) start menu\r\n");
        assert_eq!(e.feed(b"x"), b"x");
        e.begin();
        assert_eq!(e.feed(&vec![b'y'; MAX_HELD + 1]).len(), MAX_HELD + 1);
        assert!(!e.active());
    }
}
