//! Terminal title from the server's output (docs/ipc.md `title` event).
//!
//! Recognises `ESC ] 0 ; text` and `ESC ] 2 ; text`, terminated by BEL or
//! `ESC \` (ST), across chunk boundaries. Server output is untrusted (S10):
//! the payload is bounded while collecting, decoded lossily, stripped of
//! control and bidi-override characters and cut to [`MAX_TITLE_CHARS`]. The
//! bytes still reach xterm.js unchanged; xterm's own title handling is not
//! used by the frontend, and nothing is ever echoed back to the server.

/// Longest title emitted (characters).
pub const MAX_TITLE_CHARS: usize = 256;
/// Longest OSC payload collected (bytes); longer sequences are ignored.
const MAX_OSC_BYTES: usize = 4096;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    /// Inside `ESC ]`, reading the numeric parameter.
    Param,
    /// Inside a title OSC, collecting the payload.
    Body,
    /// Inside an OSC we do not care about (or one that grew too long).
    Ignore,
    /// Saw ESC inside an OSC; `\` ends it.
    BodyEsc,
    IgnoreEsc,
}

#[derive(Debug)]
pub struct TitleParser {
    state: State,
    param: u32,
    param_len: u8,
    buf: Vec<u8>,
    last: Option<String>,
}

impl Default for TitleParser {
    fn default() -> Self {
        Self::new()
    }
}

/// Removes control and bidi-override characters, trims, bounds the length.
pub fn sanitize_title(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .chars()
        .filter(|c| !c.is_control())
        .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
        .take(MAX_TITLE_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

impl TitleParser {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            param: 0,
            param_len: 0,
            buf: Vec::new(),
            last: None,
        }
    }

    /// Feeds output bytes; returns the new title if one completed in this
    /// chunk and differs from the last one emitted (only the latest).
    pub fn feed(&mut self, data: &[u8]) -> Option<String> {
        let mut out = None;
        for &b in data {
            if let Some(t) = self.step(b) {
                out = Some(t);
            }
        }
        match out {
            Some(t) if self.last.as_deref() != Some(t.as_str()) => {
                self.last = Some(t.clone());
                Some(t)
            }
            _ => None,
        }
    }

    fn finish(&mut self) -> Option<String> {
        let t = sanitize_title(&self.buf);
        self.buf.clear();
        self.state = State::Ground;
        Some(t)
    }

    fn step(&mut self, b: u8) -> Option<String> {
        // CAN and SUB abort any sequence.
        if matches!(b, 0x18 | 0x1a) {
            self.buf.clear();
            self.state = State::Ground;
            return None;
        }
        match self.state {
            State::Ground => {
                if b == ESC {
                    self.state = State::Esc;
                }
            }
            State::Esc => {
                self.state = match b {
                    b']' => {
                        self.param = 0;
                        self.param_len = 0;
                        State::Param
                    }
                    ESC => State::Esc,
                    _ => State::Ground,
                };
            }
            State::Param => match b {
                b'0'..=b'9' if self.param_len < 5 => {
                    self.param = self.param * 10 + u32::from(b - b'0');
                    self.param_len += 1;
                }
                b';' if self.param_len > 0 && matches!(self.param, 0 | 2) => {
                    self.buf.clear();
                    self.state = State::Body;
                }
                BEL => self.state = State::Ground,
                ESC => self.state = State::IgnoreEsc,
                _ => self.state = State::Ignore,
            },
            State::Body => match b {
                BEL => return self.finish(),
                ESC => self.state = State::BodyEsc,
                _ => {
                    if self.buf.len() >= MAX_OSC_BYTES {
                        self.buf.clear();
                        self.state = State::Ignore;
                    } else {
                        self.buf.push(b);
                    }
                }
            },
            State::BodyEsc => {
                if b == b'\\' {
                    return self.finish();
                }
                // ESC followed by anything else ends the OSC unterminated.
                self.buf.clear();
                self.state = if b == ESC { State::Esc } else { State::Ground };
                if b == b']' {
                    self.param = 0;
                    self.param_len = 0;
                    self.state = State::Param;
                }
            }
            State::Ignore => match b {
                BEL => self.state = State::Ground,
                ESC => self.state = State::IgnoreEsc,
                _ => {}
            },
            State::IgnoreEsc => {
                self.state = if b == b'\\' {
                    State::Ground
                } else {
                    State::Ignore
                };
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_0_and_2_with_bel_and_st() {
        let mut p = TitleParser::new();
        assert_eq!(
            p.feed(b"hello\x1b]0;user@host: ~\x07$ ").as_deref(),
            Some("user@host: ~")
        );
        assert_eq!(
            p.feed(b"\x1b]2;vim notes.txt\x1b\\").as_deref(),
            Some("vim notes.txt")
        );
        // Same title again: not re-emitted.
        assert_eq!(p.feed(b"\x1b]2;vim notes.txt\x07"), None);
        // OSC 1 (icon name), 7 (cwd), 52 (clipboard) are not titles.
        assert_eq!(
            p.feed(b"\x1b]1;icon\x07\x1b]7;file://h/tmp\x07\x1b]52;c;aGk=\x07"),
            None
        );
        assert_eq!(p.feed(b"\x1b]20;x\x07\x1b]02x;y\x07"), None);
    }

    #[test]
    fn split_across_chunks() {
        let mut p = TitleParser::new();
        assert_eq!(p.feed(b"\x1b"), None);
        assert_eq!(p.feed(b"]"), None);
        assert_eq!(p.feed(b"2;to"), None);
        assert_eq!(p.feed(b"p - 3 users"), None);
        assert_eq!(p.feed(b"\x1b"), None);
        assert_eq!(p.feed(b"\\").as_deref(), Some("top - 3 users"));
    }

    #[test]
    fn hostile_payloads_are_sanitised_and_bounded() {
        let mut p = TitleParser::new();
        let t = p
            .feed("\x1b]0;a\u{202e}b\u{9b}c\u{85}d\x7f e\x07".as_bytes())
            .unwrap();
        assert_eq!(t, "abcd e");
        let long = format!("\x1b]0;{}\x07", "x".repeat(1000));
        assert_eq!(
            p.feed(long.as_bytes()).unwrap().chars().count(),
            MAX_TITLE_CHARS
        );
        // Too long to collect: ignored entirely, parser recovers.
        let huge = format!("\x1b]0;{}\x07", "y".repeat(MAX_OSC_BYTES + 10));
        assert_eq!(p.feed(huge.as_bytes()), None);
        assert_eq!(p.feed(b"\x1b]0;ok\x07").as_deref(), Some("ok"));
        // Invalid UTF-8 becomes U+FFFD, never an error.
        assert_eq!(
            p.feed(b"\x1b]0;\xff\xfeok2\x07").as_deref(),
            Some("\u{fffd}\u{fffd}ok2")
        );
        // CAN aborts; an unterminated title never completes.
        assert_eq!(p.feed(b"\x1b]0;nope\x18more\x07"), None);
        assert_eq!(p.feed(b"\x1b]0;half\x1b[31m"), None);
        assert_eq!(p.feed(b"\x07"), None);
        // Empty title is allowed (clears it).
        assert_eq!(p.feed(b"\x1b]0;\x07").as_deref(), Some(""));
    }
}
