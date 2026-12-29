//! Removes secrets from a line before it is written to a session log.
//!
//! It guesses on the safe side: a harmless commit id or container id that looks
//! like a token is hidden too. It cannot recognise every secret (a password that
//! looks like an ordinary word and stands alone is just a word), which is why the
//! logs are off by default, user-only and deleted after a while.

use std::sync::LazyLock;

use regex::{Captures, Regex};

pub const HIDDEN: &str = "[hidden]";
const LINE_HIDDEN: &str = "[line hidden: may contain a secret]";

fn re(p: &str) -> Regex {
    Regex::new(p).expect("fixed pattern")
}

/// Words that name a secret, also inside names such as DB_PASSWORD or apiKey.
const WORD: &str = r"(?:pass(?:word|wort|wd|phrase|code)?|pwd|secret|token|credentials?|api[_\- ]?key|access[_\- ]?key|private[_\- ]?key|signing[_\- ]?key|encryption[_\- ]?key|master[_\- ]?key|auth(?:orization)?|bearer|cookie|session[_\- ]?id|otp|pin|cvv|salt|contraseña|mot de passe|kennwort)";

/// The whole line goes: the secret can be anywhere in it.
static WHOLE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)sshpass|chpasswd|htpasswd|--password-stdin|--passphrase|passwd\s+--stdin|sudo\s+(?:-\S+\s+)*(?:-\w*S\b|--stdin)|identified\s+by|openssl\s+(?:passwd|enc)|\bmkpasswd|vault\s+(?:kv\s+)?(?:write|put|login)|docker\s+login|smbclient.*%|\$(?:1|2[abxy]?|5|6|7|y|gy|argon2\w*|scrypt)\$|otpauth://|docker_auth|\bnet\s+use[r]?\b|\buser(?:add|mod)\b.*\s(?:-\w*p|--password)|\|\s*(?:su|doas)\b|secret[_ -]?key[_ -]?base|recovery\s+codes?",
    )
});

/// `NAME=value`, `name: value`, `"name": "value"`, `name is value`: the rest of the line goes.
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i)([\w.\-]*{WORD}[\w.\-]*["'\]]*\s*(?::=|=>|=|:|\bis\b|\bwas\b|\bfor\b[^:=]*[:=])\s*)\S.*$"#
    ))
});

/// `DB_PW=value`, `&pw=value`: too short to look for inside other words.
static SHORT: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(?i)((?:^|[^A-Za-z0-9])pw\d*["'\]]*\s*[:=]\s*)\S.*$"#));
/// A `.pgpass` line: `host:5432:database:user:password`.
static PGPASS: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(\s*[^\s:/]+:(?:\d{4,5}|\*):[^\s:]+:[^\s:]+:)\S+"));
/// `value: c2VjcmV0MQ==`, as in a Kubernetes secret.
static BASE64_VALUE: LazyLock<Regex> =
    LazyLock::new(|| re(r#"([:=]\s*["']?)[A-Za-z0-9+/]{6,}={1,2}(["']?,?\s*)$"#));

/// `requirepass value`, `password value` (netrc, redis, routers).
static BARE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(\w*(?:requirepass|masterauth|password|passwd|passphrase|secret|pwd)\s+)([^\s=:]+)")
});
/// What follows the word in ordinary messages ("Failed password for root").
const NOT_A_SECRET: &[&str] = &[
    "for",
    "is",
    "was",
    "authentication",
    "auth",
    "changed",
    "expired",
    "expires",
    "required",
    "incorrect",
    "updated",
    "successfully",
    "prompt",
    "file",
    "manager",
    "and",
    "or",
    "in",
    "from",
    "to",
    "not",
    "login",
    "check",
    "hash",
    "policy",
    "management",
];

/// `--password value`, `-pass value`, `/password value`, `set password value`.
static OPTION: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?i)((?:--?|/|\b(?:set|add|config\s+set)\s+)[\w.\-]*{WORD}[\w.\-]*\s+)\S.*$"
    ))
});

static AUTH_SCHEME: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(bearer|basic|digest|negotiate|token)\s+[A-Za-z0-9+/=._~\-]{6,}"));
static URL_LOGIN: LazyLock<Regex> = LazyLock::new(|| re(r"(\w[\w+.\-]*://)[^/\s@]*:[^\s]*@"));
static USER_OPTION: LazyLock<Regex> =
    LazyLock::new(|| re(r#"((?:^|\s)(?:-u|--user|--proxy-user|-U)[\s=]*)["']?[^\s:]+:\S+"#));
/// `mysql -pSecret`, `-p 'Secret'`; `-p 8080:80`, `-p22` and `mkdir -p dir` stay.
static MYSQL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(\b(?:mysql\w*|mariadb\w*|mongo\w*|redis-cli|psql|sqlcmd|mssql\S*|ldap\w+|7z\w*|zip|unzip|rar|curl|wget|rclone|restic|borg|expect|plink|pscp|xfreerdp|rdesktop)\b.*?\s-(?:p|pw|w|P|a|e|s)\s?)\S.*$",
    )
});
/// Well-known token shapes.
static KNOWN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?x)
      eyJ[A-Za-z0-9_\-]{5,}(?:\.[A-Za-z0-9_\-]*)*
    | \b(?:AKIA|ASIA|AGPA|AIDA)[A-Z0-9]{12,}
    | \b(?:gh[pousr]|github_pat|glpat|gldt|xox[abeprs]|sk|pk|rk|hf|npm|pypi|dop_v1|shpat|SG|AIza|ya29|age-secret-key|AGE-SECRET-KEY|tskey|whsec|hvs|hvb|dckr_pat|figd|lin_api|sntrys)[_\-.]?[A-Za-z0-9_\-.]{10,}
    | \b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b
    | \b(?:[0-9a-fA-F]{2}:){15,}[0-9a-fA-F]{2}\b
    ")
});
/// Anything that could be a random key.
static LONG: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z0-9+/_=\-]{16,}"));

/// A prompt or label that ends in a secret's name: the value may be on the next line.
static ASKS: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r#"(?i){WORD}\w*(?:\s+(?:is|for|of|below|generated|created|\S+))?["'\])]*\s*[:=>?]*\s*[|>]?$"#
    ))
});
static KEY_BEGIN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)-----BEGIN |BEGIN (?:OPENSSH|RSA|PGP|SSH2)|PuTTY-User-Key-File"));
static KEY_END: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)-----END |END (?:OPENSSH|RSA|PGP|SSH2)|Private-MAC"));

fn random_looking(s: &str) -> bool {
    let digits = s.bytes().filter(u8::is_ascii_digit).count();
    let upper = s.bytes().any(|b| b.is_ascii_uppercase());
    let lower = s.bytes().any(|b| b.is_ascii_lowercase());
    let hex = s.bytes().all(|b| b.is_ascii_hexdigit());
    (hex && digits > 0 && (upper || lower))
        || (upper && lower && digits > 0)
        || (s.len() >= 20 && digits >= 2 && (upper || lower) && !s.contains(['-', '_', '/']))
}

/// Hides the pieces of a long run that look random. A path is judged by its
/// parts, unless the whole run mixes letters and digits like base64 does.
fn hide_long(c: &Captures<'_>) -> String {
    let run = &c[0];
    let base64 =
        run.contains('+') || run.ends_with('=') || (run.len() >= 40 && !run.starts_with('/'));
    if base64 && random_looking(run) {
        return HIDDEN.into();
    }
    run.split('/')
        .map(|p| {
            if p.len() >= 16 && random_looking(p) {
                HIDDEN
            } else {
                p
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// One per terminal: a private key or an announced secret spans lines.
#[derive(Default)]
pub struct Redactor {
    in_key: bool,
    /// Lines still to hide after one that announced a secret.
    expect_secret: bool,
}

impl Redactor {
    /// The line as it may be written, or `None` to leave it out.
    pub fn line(&mut self, line: &str) -> Option<String> {
        if self.in_key {
            self.in_key = !KEY_END.is_match(line);
            return None;
        }
        if KEY_BEGIN.is_match(line) {
            self.in_key = !KEY_END.is_match(line);
            self.expect_secret = false;
            return Some("[key hidden]".into());
        }
        if line.trim().is_empty() {
            return Some(String::new());
        }
        let announced = std::mem::take(&mut self.expect_secret);
        self.expect_secret = ASKS.is_match(line.trim_end());
        if announced {
            return Some(LINE_HIDDEN.into());
        }
        if WHOLE.is_match(line) {
            return Some(LINE_HIDDEN.into());
        }
        let keep = format!("${{1}}{HIDDEN}");
        let s = ASSIGN.replace(line, keep.as_str());
        let s = SHORT.replace(&s, keep.as_str());
        let s = PGPASS.replace(&s, keep.as_str());
        let s = BASE64_VALUE.replace(&s, format!("${{1}}{HIDDEN}${{2}}").as_str());
        let s = OPTION.replace(&s, keep.as_str());
        let s = BARE.replace_all(&s, |c: &Captures<'_>| {
            if NOT_A_SECRET.contains(&c[2].to_ascii_lowercase().as_str()) {
                c[0].to_string()
            } else {
                format!("{}{HIDDEN}", &c[1])
            }
        });
        let s = MYSQL.replace(&s, keep.as_str());
        let s = URL_LOGIN.replace_all(&s, format!("${{1}}{HIDDEN}@").as_str());
        let s = USER_OPTION.replace_all(&s, keep.as_str());
        let s = AUTH_SCHEME.replace_all(&s, format!("${{1}} {HIDDEN}").as_str());
        let s = KNOWN.replace_all(&s, HIDDEN);
        Some(LONG.replace_all(&s, hide_long).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(s: &str) -> String {
        Redactor::default().line(s).unwrap_or_default()
    }

    /// Every line carries the marker where a secret would be.
    #[test]
    fn secrets_do_not_survive() {
        const S: &str = "Hunter2x";
        for line in [
            "$ export DB_PASSWORD=Hunter2x",
            "$ PGPASSWORD='Hunter2x' psql -h db",
            "password: Hunter2x",
            "Password for admin: Hunter2x",
            r#"{"apiKey": "Hunter2x", "a": 1}"#,
            r#"  "client_secret" : "Hunter2x""#,
            "The admin password is Hunter2x",
            "$ tool --password Hunter2x --verbose",
            "$ tool --db-password=Hunter2x",
            "$ tool -token Hunter2x",
            "$ redis-cli -a Hunter2x ping",
            "$ mysql -u root -pHunter2x app",
            "$ mysql -u root -p Hunter2x",
            "$ sshpass -p Hunter2x ssh a@b",
            "$ echo Hunter2x | sudo -S reboot",
            "$ echo Hunter2x | sudo -k -S reboot",
            "$ echo Hunter2x | docker login --password-stdin",
            "$ echo root:Hunter2x | chpasswd",
            "$ curl -u admin:Hunter2x https://x",
            "$ curl -uadmin:Hunter2x https://x",
            "$ curl --user=admin:Hunter2x https://x",
            "$ git clone https://me:Hunter2x@git.example/x",
            "DATABASE_URL=postgres://u:Hunter2x@db/app",
            "postgres://u:Hunt@Hunter2x@db/app",
            "> Authorization: Basic Hunter2x",
            "Authorization: Bearer Hunter2x",
            "Set-Cookie: sid=Hunter2x; Path=/",
            "ALTER USER a IDENTIFIED BY 'Hunter2x';",
            "root:$6$abc$Hunter2x:19000:0:99999:7:::",
            "https://x/cb?access_token=Hunter2x&x=1",
            "aws_secret_access_key = Hunter2x",
            "requirepass Hunter2x is set: secret=Hunter2x",
            "passphrase=> Hunter2x",
            "machine x login me password Hunter2x",
            "enable secret Hunter2x",
            "CONFIG SET requirepass-secret Hunter2x",
            "DB_PW=Hunter2x",
            "https://x/login?user=me&pw=Hunter2x",
            "db.example:5432:app:me:Hunter2x",
            "$ net user bob Hunter2x /add",
            "$ useradd -p Hunter2x bob",
            "$ echo Hunter2x | su -c id",
        ] {
            assert!(!one(line).contains(S), "{line} -> {}", one(line));
        }
    }

    #[test]
    fn random_tokens_are_hidden_without_a_name() {
        for t in [
            "ghp_abcdefghij0123456789ABCDEFGHIJ012345",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY1",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc",
            "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "123e4567-e89b-42d3-a456-426614174000",
            "sk-proj-abcdefghijklmnop",
            "Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA==",
            "tZ8kQ2mN4pL7wX1v",
        ] {
            let out = one(&format!("new: {t} ok"));
            assert!(out.contains(HIDDEN) && !out.contains(t), "{t} -> {out}");
        }
    }

    #[test]
    fn keys_and_announced_secrets_span_lines() {
        let mut r = Redactor::default();
        let got: Vec<_> = [
            "$ cat id",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "b3BlbnNzaC1rZXk",
            "short",
            "-----END OPENSSH PRIVATE KEY-----",
            "Your new password:",
            "",
            "correct horse",
            "$ ls",
        ]
        .iter()
        .filter_map(|l| r.line(l))
        .collect();
        assert_eq!(
            got,
            [
                "$ cat id",
                "[key hidden]",
                "Your new password:",
                "",
                LINE_HIDDEN,
                "$ ls"
            ]
        );
    }

    #[test]
    fn ordinary_output_stays_readable() {
        assert!(!one("  value: SHVudGVyMng=").contains("SHVu"));
        for line in [
            "link/ether 0a:11:22:33:44:55 brd ff:ff:ff:ff:ff:ff",
            "listening on 0.0.0.0:8080",
            "$ ls -l /usr/lib/python3.11/site-packages",
            "-rw-r--r-- 1 root root 4096 Dec 20 10:00 app.log",
            "Dec 20 10:00:01 web-01 nginx[1234]: GET /index.html 200",
            "Active: active (running) since Sat 2026-12-20 10:00:00 UTC; 3 days ago",
            "$ docker run -p 8080:80 nginx",
            "$ mkdir -p /srv/app/releases",
            "tcp 0 0 192.168.1.10:22 10.0.0.5:51234 ESTABLISHED",
            "Compiling termpeek-store v0.1.0",
            "sshd[812]: Failed password for root from 10.0.0.5 port 51234 ssh2",
            "$ systemctl restart postgresql.service",
        ] {
            assert_eq!(one(line), line);
        }
    }
}
