//! The tabs of the last run (`tabs.json`): names, session ids and pane layout,
//! as JSON the frontend writes and checks. No secrets, no terminal content.

use std::path::Path;

use crate::error::{Result, StoreError};
use crate::fsutil;

pub const TABS_FILE: &str = "tabs.json";
pub const MAX_TABS_BYTES: usize = 256 * 1024;

/// `None` if there is no file, or it is damaged: tabs are not worth an error.
pub fn load_tabs(dir: &Path) -> Result<Option<String>> {
    let Some(bytes) = fsutil::read_bounded(dir, TABS_FILE, MAX_TABS_BYTES as u64)? else {
        return Ok(None);
    };
    Ok(String::from_utf8(bytes)
        .ok()
        .filter(|s| serde_json::from_str::<serde_json::Value>(s).is_ok()))
}

pub fn save_tabs(dir: &Path, json: &str) -> Result<()> {
    if json.len() > MAX_TABS_BYTES || serde_json::from_str::<serde_json::Value>(json).is_err() {
        return Err(StoreError::invalid("The open tabs could not be saved."));
    }
    fsutil::atomic_write(dir, TABS_FILE, json.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_tabs(dir.path()).unwrap(), None);
        save_tabs(dir.path(), r#"{"tabs":[]}"#).unwrap();
        assert_eq!(
            load_tabs(dir.path()).unwrap().as_deref(),
            Some(r#"{"tabs":[]}"#)
        );
        assert!(save_tabs(dir.path(), "{").is_err());
        assert!(save_tabs(dir.path(), &format!("\"{}\"", "x".repeat(MAX_TABS_BYTES))).is_err());
        std::fs::write(dir.path().join(TABS_FILE), "{").unwrap();
        assert_eq!(load_tabs(dir.path()).unwrap(), None);
    }
}
