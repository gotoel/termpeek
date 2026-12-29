//! Fuzz-style robustness tests: feed random and mutated input and assert the parsers
//! never panic (they must return Ok or a typed error). No external fuzzing crate; a small
//! deterministic xorshift PRNG keeps this reproducible in CI.

use termpeek_import::{mobaxterm, ssh_config, Limits};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn byte(&mut self) -> u8 {
        (self.next() & 0xff) as u8
    }
}

const BASIC: &[u8] = include_bytes!("fixtures/mobaxterm_basic.ini");
const CFG: &[u8] = include_bytes!("fixtures/ssh_config");

fn parse_both(bytes: &[u8]) {
    // Neither call may panic; result is ignored.
    let _ = mobaxterm::parse_bytes(bytes, &Limits::default(), None);
    let _ = ssh_config::parse_bytes(bytes, &Limits::default());
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = Rng(0x1234_5678_9abc_def0);
    for _ in 0..2000 {
        let len = (rng.next() % 512) as usize;
        let buf: Vec<u8> = (0..len).map(|_| rng.byte()).collect();
        parse_both(&buf);
    }
}

#[test]
fn mutated_fixtures_never_panic() {
    let mut rng = Rng(0xdead_beef_cafe_0001);
    for seed in [BASIC, CFG] {
        for _ in 0..2000 {
            let mut buf = seed.to_vec();
            if buf.is_empty() {
                continue;
            }
            // Apply a handful of random byte flips / truncations.
            let ops = 1 + (rng.next() % 8);
            for _ in 0..ops {
                match rng.next() % 3 {
                    0 => {
                        let i = (rng.next() as usize) % buf.len();
                        buf[i] = rng.byte();
                    }
                    1 => {
                        let i = (rng.next() as usize) % buf.len();
                        buf.truncate(i);
                        if buf.is_empty() {
                            break;
                        }
                    }
                    _ => {
                        let i = (rng.next() as usize) % buf.len();
                        buf.insert(i, rng.byte());
                    }
                }
            }
            parse_both(&buf);
        }
    }
}

#[test]
fn structured_mutations_of_session_lines() {
    // Feed many broken session lines (missing groups, stray separators, huge counts).
    let mut rng = Rng(0x0bad_f00d_0bad_f00d);
    let pieces = [
        "#",
        "%",
        "=",
        "[Bookmarks]",
        "SubRep=",
        "109",
        "0",
        "\r\n",
        "\\",
        "__PIPE__",
    ];
    for _ in 0..3000 {
        let mut s = String::from("[Bookmarks]\r\nSubRep=\r\nImgNum=1\r\nX= ");
        let n = rng.next() % 40;
        for _ in 0..n {
            s.push_str(pieces[(rng.next() as usize) % pieces.len()]);
        }
        parse_both(s.as_bytes());
    }
}
