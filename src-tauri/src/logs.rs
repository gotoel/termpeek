//! Session logs (off by default): what an SSH terminal showed, as text.
//!
//! Only output is logged, never keystrokes, so a password typed at a prompt
//! that does not echo is never seen. Lines pass [`crate::redact`] first. Files
//! are user-only, capped in size and deleted after the chosen number of days.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::redact::Redactor;
use crate::termtext::TermText;

const MAX_FILE: u64 = 10 * 1024 * 1024;
const MAX_TOTAL: u64 = 500 * 1024 * 1024;

/// The current choice, read by every open terminal, so switching logs off
/// stops them at once.
pub struct LogControl {
    dir: PathBuf,
    enabled: AtomicBool,
    keep_days: AtomicU32,
}

impl LogControl {
    pub fn new(config_dir: &Path) -> Self {
        Self {
            dir: config_dir.join("logs"),
            enabled: AtomicBool::new(false),
            keep_days: AtomicU32::new(14),
        }
    }

    pub fn set(&self, s: &termpeek_store::SessionLogs) {
        self.keep_days.store(s.keep_days, Ordering::SeqCst);
        self.enabled.store(s.enabled, Ordering::SeqCst);
        self.clean_up(SystemTime::now());
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn on(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Creates the folder, readable by this user only.
    pub fn make_dir(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }

    /// Deletes logs past their time, then the oldest while there are too many.
    /// Runs with logs switched off too, so old ones still go away.
    fn clean_up(&self, now: SystemTime) {
        let keep = Duration::from_secs(u64::from(self.keep_days.load(Ordering::SeqCst)) * 86_400);
        let Ok(dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(SystemTime, u64, PathBuf)> = dir
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
            .filter_map(|e| {
                let m = e.metadata().ok().filter(fs::Metadata::is_file)?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        files.sort();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        for (modified, len, path) in files {
            let old = now.duration_since(modified).is_ok_and(|age| age > keep);
            if (old || total > MAX_TOTAL) && fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
    }
}

/// `2026-12-20 14:03:07` in UTC.
fn utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, s) = (secs / 86_400, secs % 86_400);
    // Days to a date (Howard Hinnant's civil_from_days, for dates after 1970).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    let day = doy - (153 * mp + 2) / 5 + 1;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// Session names are free text; a file name is not.
fn file_label(label: &str) -> String {
    let s: String = label
        .chars()
        .take(60)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim_matches('.').to_string();
    if s.is_empty() {
        "terminal".into()
    } else {
        s
    }
}

fn create(control: &LogControl, label: &str) -> std::io::Result<File> {
    control.make_dir()?;
    // Also while Termpeek stays open for weeks.
    control.clean_up(SystemTime::now());
    let now = utc(SystemTime::now());
    let name = format!(
        "{}_{}",
        now.replace(':', "").replace(' ', "_"),
        file_label(label)
    );
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    for n in 1..1000 {
        let file = if n == 1 {
            format!("{name}.log")
        } else {
            format!("{name}_{n}.log")
        };
        match opts.open(control.dir.join(file)) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(mut f) => {
                writeln!(
                    f,
                    "# {label}, started {now} UTC. Text that looked like a secret was left out."
                )?;
                return Ok(f);
            }
        }
    }
    Err(std::io::Error::other("too many logs with the same name"))
}

/// The log of one terminal. Nothing is created until there is a line to write.
pub struct PaneLog {
    control: Arc<LogControl>,
    label: String,
    text: TermText,
    redactor: Redactor,
    file: Option<File>,
    written: u64,
    /// Full, or could not be written: not tried again for this terminal.
    stopped: bool,
}

impl PaneLog {
    pub fn new(control: Arc<LogControl>, label: &str, cols: u16) -> Self {
        Self {
            control,
            label: label
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect(),
            text: TermText::new(cols),
            redactor: Redactor::default(),
            file: None,
            written: 0,
            stopped: false,
        }
    }

    pub fn resize(&mut self, cols: u16) {
        self.text.resize(cols);
    }

    /// The unfinished line, normally the prompt.
    pub fn prompt(&self) -> String {
        self.text.current()
    }

    /// The text model always follows along, so that switching logs on in the
    /// middle of a key or a wrapped line does not write half of it.
    pub fn output(&mut self, bytes: &[u8]) {
        let mut lines = Vec::new();
        self.text.feed(bytes, &mut |l| lines.push(l));
        self.write(lines);
    }

    pub fn end(&mut self) {
        let mut lines = Vec::new();
        self.text.finish(&mut |l| lines.push(l));
        self.write(lines);
    }

    fn write(&mut self, lines: Vec<String>) {
        let safe: Vec<String> = lines.iter().filter_map(|l| self.redactor.line(l)).collect();
        if !self.control.on() {
            self.file = None;
            return;
        }
        if self.stopped || safe.is_empty() {
            return;
        }
        let mut data = safe.join("\n");
        data.push('\n');
        if let Err(e) = self.append(&data) {
            log::warn!("session log stopped: {}", e.kind());
            self.stopped = true;
            self.file = None;
        }
    }

    fn append(&mut self, data: &str) -> std::io::Result<()> {
        if self.file.is_none() {
            self.file = Some(create(&self.control, &self.label)?);
        }
        let Some(f) = self.file.as_mut() else {
            return Ok(());
        };
        if self.written + data.len() as u64 > MAX_FILE {
            writeln!(f, "# Log full, the rest was not written.")?;
            self.stopped = true;
            return Ok(());
        }
        self.written += data.len() as u64;
        f.write_all(data.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logs(dir: &Path) -> Vec<String> {
        fs::read_dir(dir.join("logs"))
            .map(|d| {
                d.flatten()
                    .map(|e| fs::read_to_string(e.path()).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn dates() {
        let at = |s| utc(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01 00:00:00");
        assert_eq!(at(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(at(1_798_761_599), "2026-12-31 23:59:59");
    }

    #[test]
    fn off_writes_nothing_and_switching_off_stops() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(LogControl::new(dir.path()));
        let mut p = PaneLog::new(c.clone(), "../we b/01", 80);
        p.output(b"before\r\n");
        assert!(!dir.path().join("logs").exists());
        c.set(&termpeek_store::SessionLogs {
            enabled: true,
            keep_days: 14,
        });
        p.output(b"shown\r\n$ export TOKEN=Hunter2x\r\npart");
        c.set(&termpeek_store::SessionLogs {
            enabled: false,
            keep_days: 14,
        });
        p.output(b"ial\r\nafter\r\n");
        p.end();
        let all = logs(dir.path());
        assert_eq!(all.len(), 1);
        assert!(
            all[0].contains("shown\n$ export TOKEN=[hidden]\n"),
            "{}",
            all[0]
        );
        for gone in ["before", "Hunter2x", "partial", "after"] {
            assert!(!all[0].contains(gone), "{gone}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            let folder = dir.path().join("logs");
            assert_eq!(mode(&folder), 0o700);
            for f in fs::read_dir(&folder).unwrap().flatten() {
                assert_eq!(mode(&f.path()), 0o600);
                assert!(f.file_name().to_string_lossy().ends_with("_we_b_01.log"));
            }
        }
    }

    #[test]
    fn logs_are_capped_and_old_ones_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let c = Arc::new(LogControl::new(dir.path()));
        c.set(&termpeek_store::SessionLogs {
            enabled: true,
            keep_days: 7,
        });
        let mut p = PaneLog::new(c.clone(), "x", 80);
        let chunk = "word word word\r\n".repeat(20_000);
        for _ in 0..60 {
            p.output(chunk.as_bytes());
        }
        let all = logs(dir.path());
        assert!(all[0].len() as u64 <= MAX_FILE + 200);
        assert!(all[0].ends_with("was not written.\n"));
        fs::write(c.dir().join("mine.txt"), "x").unwrap();
        c.clean_up(SystemTime::now() + Duration::from_secs(6 * 86_400));
        assert_eq!(logs(dir.path()).len(), 2);
        c.clean_up(SystemTime::now() + Duration::from_secs(8 * 86_400));
        assert_eq!(logs(dir.path()), ["x"], "only log files are deleted");
    }
}
