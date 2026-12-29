//! Turns a terminal's byte stream into the lines a person would read.
//!
//! Used for session logs and for what an AI agent may read of its own
//! terminals. It follows the edits a shell makes to its input line (carriage
//! return, backspace, cursor moves, erase, insert and delete), so a line comes
//! out once, as it looked when it was finished. Full-screen programs (the
//! alternate screen) are skipped.
//!
//! Input is untrusted server output: everything here is bounded.

/// Longest line kept; the rest of a longer one is dropped, never split, so
/// that a filter always sees the whole beginning of a line.
pub const MAX_LINE: usize = 16 * 1024;
const MAX_CSI: usize = 64;

#[derive(Debug, Default, PartialEq)]
enum Esc {
    #[default]
    None,
    Start,
    /// `ESC (` and friends: one more byte follows.
    Charset,
    Csi(Vec<u8>),
    /// OSC, DCS, APC, PM, SOS: skipped up to BEL or ST. True after an ESC.
    Text(bool),
}

pub struct TermText {
    cols: usize,
    /// The current logical line; it can span several screen rows. A wide
    /// character is followed by `\0`.
    line: Vec<char>,
    col: usize,
    /// The last column was just filled: the cursor still counts as in that row.
    wrap_pending: bool,
    esc: Esc,
    alt: bool,
    utf8: Vec<u8>,
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

impl TermText {
    pub fn new(cols: u16) -> Self {
        Self {
            cols: usize::from(cols.max(1)),
            line: Vec::new(),
            col: 0,
            wrap_pending: false,
            esc: Esc::None,
            alt: false,
            utf8: Vec::new(),
        }
    }

    pub fn resize(&mut self, cols: u16) {
        self.cols = usize::from(cols.max(1));
    }

    /// A full-screen program is running.
    pub fn full_screen(&self) -> bool {
        self.alt
    }

    /// The unfinished line, such as a prompt.
    pub fn current(&self) -> String {
        let s: String = self.line.iter().filter(|c| **c != '\0').collect();
        s.trim_end().to_string()
    }

    pub fn feed(&mut self, bytes: &[u8], done: &mut dyn FnMut(String)) {
        for &b in bytes {
            self.byte(b, done);
        }
    }

    /// Ends the unfinished line, if there is one.
    pub fn finish(&mut self, done: &mut dyn FnMut(String)) {
        if !self.current().is_empty() {
            self.flush(done);
        }
    }

    fn flush(&mut self, done: &mut dyn FnMut(String)) {
        done(self.current());
        self.line.clear();
        self.go(0);
    }

    fn go(&mut self, col: usize) {
        self.col = col.min(MAX_LINE);
        self.wrap_pending = false;
    }

    /// Start of the screen row the cursor is in.
    fn row(&self) -> usize {
        let c = if self.wrap_pending {
            self.col.saturating_sub(1)
        } else {
            self.col
        };
        c / self.cols * self.cols
    }

    fn put(&mut self, c: char) {
        if self.alt {
            return;
        }
        for ch in std::iter::once(c).chain(is_wide(c).then_some('\0')) {
            if self.col >= MAX_LINE {
                return;
            }
            if self.line.len() <= self.col {
                self.line.resize(self.col + 1, ' ');
            }
            self.line[self.col] = ch;
            self.col += 1;
        }
        self.wrap_pending = self.col.is_multiple_of(self.cols);
    }

    fn byte(&mut self, b: u8, done: &mut dyn FnMut(String)) {
        match std::mem::take(&mut self.esc) {
            Esc::None => {}
            Esc::Start => {
                self.esc = match b {
                    b'[' => Esc::Csi(Vec::new()),
                    b']' | b'P' | b'X' | b'^' | b'_' => Esc::Text(false),
                    b'(' | b')' | b'*' | b'+' | b'#' | b'%' | b' ' => Esc::Charset,
                    0x1b => Esc::Start,
                    _ => Esc::None,
                };
                return;
            }
            Esc::Charset => return,
            Esc::Csi(mut p) => {
                match b {
                    0x40..=0x7e => self.csi(&p, b, done),
                    0x1b => self.esc = Esc::Start,
                    0x18 | 0x1a => {}
                    _ => {
                        if p.len() < MAX_CSI {
                            p.push(b);
                        }
                        self.esc = Esc::Csi(p);
                    }
                }
                return;
            }
            Esc::Text(after_esc) => {
                match b {
                    0x07 | 0x18 | 0x1a => {}
                    b'\\' if after_esc => {}
                    0x1b => self.esc = Esc::Text(true),
                    // A new sequence instead of the terminator ends the text.
                    b'[' if after_esc => self.esc = Esc::Csi(Vec::new()),
                    _ => self.esc = Esc::Text(false),
                }
                return;
            }
        }
        if b >= 0x80 {
            self.utf8.push(b);
            match std::str::from_utf8(&self.utf8) {
                Ok(s) => {
                    let c = s.chars().next();
                    self.utf8.clear();
                    if let Some(c) = c.filter(|c| !c.is_control()) {
                        self.put(c);
                    }
                }
                Err(e) if e.error_len().is_some() || self.utf8.len() >= 4 => {
                    self.utf8.clear();
                    self.put('\u{fffd}');
                }
                Err(_) => {}
            }
            return;
        }
        self.utf8.clear();
        match b {
            0x1b => self.esc = Esc::Start,
            b'\n' | 0x0b | 0x0c if !self.alt => self.flush(done),
            b'\r' => self.go(self.row()),
            0x08 => self.go(self.col.saturating_sub(1)),
            b'\t' if !self.alt => {
                let row = self.row();
                let to = ((self.col - row) / 8 + 1) * 8 + row;
                while self.col < to.min(MAX_LINE) {
                    self.put(' ');
                }
            }
            0x20..=0x7e => self.put(char::from(b)),
            _ => {}
        }
    }

    fn csi(&mut self, params: &[u8], last: u8, done: &mut dyn FnMut(String)) {
        let private = params.first() == Some(&b'?');
        let text = String::from_utf8_lossy(params.get(usize::from(private)..).unwrap_or_default());
        let mut nums = text.split(';').map(|n| n.parse::<usize>().ok());
        let first = nums.next().flatten();
        if private {
            if matches!(last, b'h' | b'l')
                && text.split(';').any(|n| matches!(n, "47" | "1047" | "1049"))
            {
                self.alt = last == b'h';
            }
            return;
        }
        if self.alt {
            return;
        }
        let n = first.unwrap_or(1).clamp(1, MAX_LINE);
        let len = self.line.len();
        let at = self.col.min(len);
        match last {
            b'C' => self.go(self.col + n),
            b'D' => self.go(self.col.saturating_sub(n)),
            b'G' | b'`' => self.go(self.row() + n - 1),
            // Rows of this line only; further up is output that is already done.
            b'A' => self.go(self
                .col
                .saturating_sub(n.min(self.col / self.cols) * self.cols)),
            b'B' if self.col + self.cols <= len => self.go(self.col + self.cols),
            b'H' | b'f' => {
                // The cursor jumps elsewhere (`clear`): what was there is complete.
                self.finish(done);
                self.line.clear();
                self.go(0);
            }
            b'K' => {
                let row = self.row();
                let end = (row + self.cols).min(len);
                match first.unwrap_or(0) {
                    0 if end == len => self.line.truncate(at),
                    0 => self.line[at..end].fill(' '),
                    1 => self.line[row.min(at)..at].fill(' '),
                    _ => self.line[row.min(end)..end].fill(' '),
                }
            }
            b'J' => match first.unwrap_or(0) {
                0 => self.line.truncate(at),
                1 => self.line[..at].fill(' '),
                _ => self.line.clear(),
            },
            b'P' => {
                self.line.drain(at..(at + n).min(len));
            }
            b'X' => self.line[at..(at + n).min(len)].fill(' '),
            b'@' if at < len => {
                self.line.splice(at..at, std::iter::repeat_n(' ', n));
                self.line.truncate(MAX_LINE);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(cols: u16, input: &str) -> (Vec<String>, String) {
        let mut t = TermText::new(cols);
        let mut out = Vec::new();
        // One byte at a time: sequences and characters may be split anywhere.
        for b in input.as_bytes() {
            t.feed(&[*b], &mut |l| out.push(l));
        }
        (out, t.current())
    }

    #[test]
    fn plain_lines_colors_and_titles() {
        let (l, cur) = lines(
            80,
            "\x1b]0;title\x07\x1b[1;32mhi\x1b[0m there\r\n日本\r\n\x1b(B$ ",
        );
        assert_eq!(l, ["hi there", "日本"]);
        assert_eq!(cur, "$");
    }

    #[test]
    fn line_edits_come_out_as_they_looked() {
        assert_eq!(lines(80, "$ lz\x08s\x1b[K -l\r\n").0, ["$ ls -l"]);
        assert_eq!(lines(80, "10%\r20%\r100%\r\n").0, ["100%"]);
        // Insert and delete in the middle, as readline does it.
        assert_eq!(lines(80, "abcd\x1b[2D\x1b[1@X\r\n").0, ["abXcd"]);
        assert_eq!(lines(80, "abcd\x1b[3D\x1b[2P\r\n").0, ["ad"]);
        assert_eq!(lines(80, "a\tb\r\n").0, ["a       b"]);
    }

    #[test]
    fn a_wrapped_command_stays_one_line() {
        // readline fills the row, then forces the wrap with " \r".
        assert_eq!(
            lines(10, "$ export P \rASS=abc\r\n").0,
            ["$ export PASS=abc"]
        );
        // Going back up a row and changing a letter.
        assert_eq!(lines(4, "abcdef\x1b[A\rX\r\n").0, ["Xbcdef"]);
    }

    #[test]
    fn full_screen_programs_are_skipped() {
        let (l, _) = lines(80, "$ vim\r\n\x1b[?1049hsecret\r\nfile\x1b[?1049l$ ls\r\n");
        assert_eq!(l, ["$ vim", "$ ls"]);
    }

    #[test]
    fn hostile_input_is_bounded() {
        let mut t = TermText::new(80);
        let mut out = Vec::new();
        t.feed(&vec![b'a'; MAX_LINE * 3], &mut |l| out.push(l));
        t.feed(
            b"\x1b[999999999C\x1b[99999@\x1b[99999Px\x1b[99999X\x1b[K",
            &mut |l| out.push(l),
        );
        t.feed(format!("\x1b[{}", "1;".repeat(9999)).as_bytes(), &mut |l| {
            out.push(l)
        });
        t.feed(b"m\n", &mut |l| out.push(l));
        assert_eq!(out.len(), 1);
        assert!(out[0].len() <= MAX_LINE);
        t.feed(&[0xff, 0xc3, 0x28, 0xf0, 0x9f, b'x', b'\n'], &mut |l| {
            out.push(l)
        });
        assert!(out[1].ends_with('x'));
    }
}
