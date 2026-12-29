//! The crate's single error type.
//!
//! Every message is safe to show to the user: it never contains a secret, and
//! validation messages name the offending field but do not echo its value.

use serde::Serialize;

/// Error codes from `docs/ipc.md` that this crate can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    NotFound,
    InvalidInput,
    AlreadyExists,
    StoreUnavailable,
    Unsupported,
    Internal,
}

impl ErrorCode {
    /// The wire string, as in `docs/ipc.md`.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::NotFound => "notFound",
            ErrorCode::InvalidInput => "invalidInput",
            ErrorCode::AlreadyExists => "alreadyExists",
            ErrorCode::StoreUnavailable => "storeUnavailable",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Internal => "internal",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// `what` is a fixed noun such as "session" or "credential".
    #[error("The {what} was not found.")]
    NotFound { what: &'static str },

    /// The message is built from field names and limits only, never from values.
    #[error("{0}")]
    InvalidInput(String),

    #[error("{0}")]
    AlreadyExists(String),

    #[error(
        "No system credential store is available, so the secret was not saved. \
         On Linux, install and unlock a Secret Service provider such as GNOME Keyring or KWallet."
    )]
    StoreUnavailable,

    /// A config file exists but could not be parsed or failed validation.
    /// The file is left untouched and is never overwritten by this process.
    #[error(
        "{file} could not be read; it may be damaged. It was left unchanged{}. \
         Fix or move the file, then restart the app.",
        match backup { Some(b) => format!(" and a copy was saved as {b}"), None => String::new() }
    )]
    Corrupt {
        file: &'static str,
        backup: Option<String>,
    },

    #[error(
        "{file} was written by a newer version of the app (format {found}). \
         It was left unchanged; update the app to use it."
    )]
    UnsupportedVersion { file: &'static str, found: u64 },

    #[error("{file} is larger than {limit} bytes and was not loaded. It was left unchanged.")]
    TooLarge { file: &'static str, limit: u64 },

    /// Filesystem failure. `op` is a fixed description of what was attempted.
    #[error("Could not {op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: std::io::Error,
    },

    #[error("Internal error: {0}")]
    Internal(&'static str),
}

impl StoreError {
    pub fn code(&self) -> ErrorCode {
        match self {
            StoreError::NotFound { .. } => ErrorCode::NotFound,
            StoreError::InvalidInput(_) => ErrorCode::InvalidInput,
            StoreError::AlreadyExists(_) => ErrorCode::AlreadyExists,
            StoreError::StoreUnavailable => ErrorCode::StoreUnavailable,
            StoreError::UnsupportedVersion { .. } => ErrorCode::Unsupported,
            StoreError::Corrupt { .. }
            | StoreError::TooLarge { .. }
            | StoreError::Io { .. }
            | StoreError::Internal(_) => ErrorCode::Internal,
        }
    }

    pub(crate) fn invalid(msg: impl Into<String>) -> Self {
        StoreError::InvalidInput(msg.into())
    }

    pub(crate) fn io(op: &'static str) -> impl FnOnce(std::io::Error) -> Self {
        move |source| StoreError::Io { op, source }
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_map_to_ipc_strings() {
        assert_eq!(
            StoreError::NotFound { what: "session" }.code().as_str(),
            "notFound"
        );
        assert_eq!(StoreError::invalid("x").code().as_str(), "invalidInput");
        assert_eq!(
            StoreError::AlreadyExists("x".into()).code().as_str(),
            "alreadyExists"
        );
        assert_eq!(
            StoreError::StoreUnavailable.code().as_str(),
            "storeUnavailable"
        );
        assert_eq!(StoreError::Internal("x").code().as_str(), "internal");
        assert_eq!(
            serde_json::to_string(&ErrorCode::StoreUnavailable).unwrap(),
            "\"storeUnavailable\""
        );
        for c in [
            ErrorCode::NotFound,
            ErrorCode::InvalidInput,
            ErrorCode::AlreadyExists,
            ErrorCode::StoreUnavailable,
            ErrorCode::Unsupported,
            ErrorCode::Internal,
        ] {
            assert_eq!(
                serde_json::to_string(&c).unwrap(),
                format!("\"{}\"", c.as_str())
            );
        }
    }

    #[test]
    fn corrupt_message_names_backup() {
        let e = StoreError::Corrupt {
            file: "sessions.json",
            backup: Some("sessions.json.corrupt-1".into()),
        };
        let m = e.to_string();
        assert!(m.contains("sessions.json.corrupt-1"));
        assert!(m.contains("left unchanged"));
    }
}
