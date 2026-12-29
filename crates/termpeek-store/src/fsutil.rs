//! Filesystem helpers shared by the session and settings stores: config dir
//! resolution, user-only permissions (S16), bounded reads, atomic writes,
//! corrupt-file backups and the versioned-file migration driver.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::error::{Result, StoreError};

/// Placeholder application name used for the config directory.
pub const APP_NAME: &str = "termpeek";

/// Resolves the per-OS application config directory:
/// Linux `$XDG_CONFIG_HOME/termpeek` (usually `~/.config/termpeek`),
/// macOS `~/Library/Application Support/termpeek`,
/// Windows `%APPDATA%\termpeek\config`.
/// The directory is not created here; the stores create it with user-only permissions.
pub fn default_config_dir() -> Result<PathBuf> {
    directories::ProjectDirs::from("", "", APP_NAME)
        .map(|d| d.config_dir().to_path_buf())
        .ok_or(StoreError::Internal(
            "could not determine the user's config directory",
        ))
}

/// Creates `dir` (and parents) if needed and restricts it to the current user (0700 on Unix).
/// On Windows the per-user profile ACL already applies.
pub(crate) fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).map_err(StoreError::io("create the config directory"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(StoreError::io("restrict the config directory permissions"))?;
    }
    Ok(())
}

/// Tightens an existing file to 0600 on Unix (no-op elsewhere).
pub(crate) fn restrict_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(StoreError::io("restrict the config file permissions"))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Reads `dir/name`, returning `None` if it does not exist.
/// Refuses files larger than `limit` bytes without reading them fully.
pub(crate) fn read_bounded(dir: &Path, name: &'static str, limit: u64) -> Result<Option<Vec<u8>>> {
    let path = dir.join(name);
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(StoreError::Io {
                op: "open the config file",
                source: e,
            })
        }
    };
    let meta = file
        .metadata()
        .map_err(StoreError::io("read the config file"))?;
    if !meta.is_file() {
        return Err(StoreError::Corrupt {
            file: name,
            backup: None,
        });
    }
    if meta.len() > limit {
        return Err(StoreError::TooLarge { file: name, limit });
    }
    let mut buf = Vec::new();
    // `take` guards against the file growing between metadata() and read.
    file.take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(StoreError::io("read the config file"))?;
    if buf.len() as u64 > limit {
        return Err(StoreError::TooLarge { file: name, limit });
    }
    restrict_file(&path)?;
    Ok(Some(buf))
}

/// Opens a new file that does not yet exist, user-only on Unix.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Atomically replaces `dir/name` with `bytes`: write a temp file in the same
/// directory, fsync it, rename over the target, then fsync the directory (Unix).
pub(crate) fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    ensure_private_dir(dir)?;
    let tmp = dir.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| -> std::io::Result<()> {
        let mut f = create_private(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dir.join(name))?;
        #[cfg(unix)]
        {
            // Persist the rename itself.
            File::open(dir)?.sync_all()?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(StoreError::Io {
            op: "save the config file",
            source: e,
        });
    }
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Writes `bytes` to a new, uniquely named sibling `name.<tag>-<unix time>[-n]` (user-only).
/// Returns the backup's file name.
pub(crate) fn write_backup(dir: &Path, name: &str, tag: &str, bytes: &[u8]) -> Result<String> {
    let ts = unix_now();
    for n in 0..100u32 {
        let candidate = if n == 0 {
            format!("{name}.{tag}-{ts}")
        } else {
            format!("{name}.{tag}-{ts}-{n}")
        };
        let path = dir.join(&candidate);
        match create_private(&path) {
            Ok(mut f) => {
                let res = f.write_all(bytes).and_then(|_| f.sync_all());
                if let Err(e) = res {
                    drop(f);
                    let _ = fs::remove_file(&path);
                    return Err(StoreError::Io {
                        op: "write a backup of the config file",
                        source: e,
                    });
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(StoreError::Io {
                    op: "write a backup of the config file",
                    source: e,
                })
            }
        }
    }
    Err(StoreError::Internal(
        "too many backup files with the same timestamp",
    ))
}

/// Backs up an unreadable file and returns the `Corrupt` error to report.
/// The original file is left in place; callers must not overwrite it.
pub(crate) fn corrupt(dir: &Path, name: &'static str, bytes: &[u8]) -> StoreError {
    let backup = write_backup(dir, name, "corrupt", bytes).ok();
    StoreError::Corrupt { file: name, backup }
}

/// A migration from format version N to N+1, operating on raw JSON.
/// Returns `None` if the input does not have the expected shape.
pub(crate) type Migration = fn(Value) -> Option<Value>;

/// Outcome of parsing a versioned file.
pub(crate) enum Parsed {
    /// Value at the current version; `migrated_from` is set if migrations ran.
    Current {
        value: Value,
        migrated_from: Option<u64>,
    },
    Invalid,
    TooNew(u64),
}

/// Parses `bytes`, determines the format version with `detect` and applies
/// `migrations[v..]` in order. The current version is `migrations.len()`.
pub(crate) fn parse_versioned(
    bytes: &[u8],
    detect: fn(&Value) -> Option<u64>,
    migrations: &[Migration],
) -> Parsed {
    let Ok(mut value) = serde_json::from_slice::<Value>(bytes) else {
        return Parsed::Invalid;
    };
    let Some(from) = detect(&value) else {
        return Parsed::Invalid;
    };
    let current = migrations.len() as u64;
    if from > current {
        return Parsed::TooNew(from);
    }
    for step in migrations.iter().skip(from as usize) {
        match step(value) {
            Some(v) => value = v,
            None => return Parsed::Invalid,
        }
    }
    Parsed::Current {
        value,
        migrated_from: (from < current).then_some(from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp() {
        let d = tempfile::tempdir().unwrap();
        atomic_write(d.path(), "f.json", b"one").unwrap();
        atomic_write(d.path(), "f.json", b"two").unwrap();
        assert_eq!(fs::read(d.path().join("f.json")).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec!["f.json".to_string()]);
    }

    #[cfg(unix)]
    #[test]
    fn permissions_are_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("a").join("cfg");
        atomic_write(&sub, "f.json", b"x").unwrap();
        let fm = fs::metadata(sub.join("f.json"))
            .unwrap()
            .permissions()
            .mode();
        let dm = fs::metadata(&sub).unwrap().permissions().mode();
        assert_eq!(fm & 0o777, 0o600);
        assert_eq!(dm & 0o777, 0o700);
        let b = write_backup(&sub, "f.json", "corrupt", b"y").unwrap();
        let bm = fs::metadata(sub.join(b)).unwrap().permissions().mode();
        assert_eq!(bm & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn read_tightens_loose_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f.json");
        fs::write(&p, b"{}").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        read_bounded(d.path(), "f.json", 100).unwrap().unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn read_bounded_limits() {
        let d = tempfile::tempdir().unwrap();
        assert!(read_bounded(d.path(), "missing.json", 10)
            .unwrap()
            .is_none());
        fs::write(d.path().join("big.json"), vec![b' '; 11]).unwrap();
        assert!(matches!(
            read_bounded(d.path(), "big.json", 10),
            Err(StoreError::TooLarge { .. })
        ));
        fs::write(d.path().join("ok.json"), vec![b' '; 10]).unwrap();
        assert_eq!(
            read_bounded(d.path(), "ok.json", 10)
                .unwrap()
                .unwrap()
                .len(),
            10
        );
    }

    #[test]
    fn backups_get_unique_names() {
        let d = tempfile::tempdir().unwrap();
        let a = write_backup(d.path(), "f.json", "corrupt", b"1").unwrap();
        let b = write_backup(d.path(), "f.json", "corrupt", b"2").unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with("f.json.corrupt-"));
    }

    #[test]
    fn default_config_dir_resolves() {
        // Not guaranteed in every sandbox, but when it resolves it ends in the app name.
        if let Ok(p) = default_config_dir() {
            assert!(p.to_string_lossy().to_lowercase().contains(APP_NAME));
        }
    }
}
