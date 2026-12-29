//! `AppError`, the only error type that crosses IPC (docs/ipc.md).
//!
//! `message` is user-safe and must never contain secrets (docs/security-requirements.md S3). Build
//! messages from static text plus validated, non-secret identifiers only.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    NotFound,
    InvalidInput,
    AuthFailed,
    HostKeyRejected,
    HostKeyChanged,
    Network,
    Timeout,
    PermissionDenied,
    AlreadyExists,
    Cancelled,
    Unsupported,
    StoreUnavailable,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{code:?}: {message}")]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    /// Placeholder for commands whose implementation lives in a crate that is
    /// not wired in yet.
    pub fn unsupported(command: &str) -> Self {
        Self::new(
            ErrorCode::Unsupported,
            format!("{command} is not implemented yet"),
        )
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(ErrorCode::NotFound, format!("The {what} was not found."))
    }

    pub fn internal(what: &str) -> Self {
        Self::new(ErrorCode::Internal, format!("Internal error: {what}"))
    }
}

// Error mapping from the crates. Their `Display` texts are documented as
// user-safe (no secrets); only the code needs translating.

impl From<termpeek_store::StoreError> for AppError {
    fn from(e: termpeek_store::StoreError) -> Self {
        use termpeek_store::ErrorCode as S;
        let code = match e.code() {
            S::NotFound => ErrorCode::NotFound,
            S::InvalidInput => ErrorCode::InvalidInput,
            S::AlreadyExists => ErrorCode::AlreadyExists,
            S::StoreUnavailable => ErrorCode::StoreUnavailable,
            S::Unsupported => ErrorCode::Unsupported,
            S::Internal => ErrorCode::Internal,
        };
        AppError::new(code, e.to_string())
    }
}

impl From<termpeek_core::Error> for AppError {
    fn from(e: termpeek_core::Error) -> Self {
        use termpeek_core::ErrorCode as C;
        let code = match e.code() {
            C::NotFound => ErrorCode::NotFound,
            C::InvalidInput => ErrorCode::InvalidInput,
            C::AuthFailed => ErrorCode::AuthFailed,
            C::HostKeyRejected => ErrorCode::HostKeyRejected,
            C::HostKeyChanged => ErrorCode::HostKeyChanged,
            C::Network => ErrorCode::Network,
            C::Timeout => ErrorCode::Timeout,
            C::PermissionDenied => ErrorCode::PermissionDenied,
            C::AlreadyExists => ErrorCode::AlreadyExists,
            C::Cancelled => ErrorCode::Cancelled,
            C::Unsupported => ErrorCode::Unsupported,
            C::StoreUnavailable => ErrorCode::StoreUnavailable,
            C::Internal => ErrorCode::Internal,
        };
        AppError::new(code, e.to_string())
    }
}

impl From<termpeek_import::ImportError> for AppError {
    fn from(e: termpeek_import::ImportError) -> Self {
        use termpeek_import::ImportError as I;
        let code = match e {
            I::FileTooLarge
            | I::LineTooLong
            | I::TooManySessions
            | I::FieldTooLong
            | I::NotRecognized(_) => ErrorCode::InvalidInput,
            I::NotFound => ErrorCode::NotFound,
            I::Decrypt => ErrorCode::AuthFailed,
            I::DecryptUnavailable | I::Unverifiable => ErrorCode::Unsupported,
        };
        AppError::new(code, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serialises_to_ipc_shape() {
        let e = AppError::unsupported("connect");
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({"code": "unsupported", "message": "connect is not implemented yet"})
        );
    }

    #[test]
    fn store_errors_map_to_ipc_codes() {
        use termpeek_store::StoreError as S;
        let cases = [
            (S::NotFound { what: "session" }, ErrorCode::NotFound),
            (S::InvalidInput("x".into()), ErrorCode::InvalidInput),
            (S::AlreadyExists("x".into()), ErrorCode::AlreadyExists),
            (S::StoreUnavailable, ErrorCode::StoreUnavailable),
            (
                S::UnsupportedVersion {
                    file: "sessions.json",
                    found: 99,
                },
                ErrorCode::Unsupported,
            ),
            (
                S::Corrupt {
                    file: "sessions.json",
                    backup: Some("sessions.json.corrupt-1".into()),
                },
                ErrorCode::Internal,
            ),
            (S::Internal("x"), ErrorCode::Internal),
        ];
        for (e, code) in cases {
            let text = e.to_string();
            let a = AppError::from(e);
            assert_eq!(a.code, code);
            assert_eq!(a.message, text);
        }
    }

    #[test]
    fn core_errors_map_to_ipc_codes() {
        use termpeek_core::Error as C;
        let cases = [
            (
                C::AuthFailed {
                    methods: vec!["password"],
                },
                ErrorCode::AuthFailed,
            ),
            (
                C::WrongPassphrase { path: "/k".into() },
                ErrorCode::AuthFailed,
            ),
            (C::HostKeyRejected("x".into()), ErrorCode::HostKeyRejected),
            (
                C::HostKeyChanged {
                    host: "h".into(),
                    key_type: "ssh-ed25519".into(),
                    fingerprint: "SHA256:a".into(),
                    known_fingerprint: "SHA256:b".into(),
                },
                ErrorCode::HostKeyChanged,
            ),
            (C::Network("x".into()), ErrorCode::Network),
            (C::Timeout("x".into()), ErrorCode::Timeout),
            (C::Cancelled, ErrorCode::Cancelled),
            (C::Unsupported("x".into()), ErrorCode::Unsupported),
            (C::StoreUnavailable("x".into()), ErrorCode::StoreUnavailable),
            (C::PermissionDenied("x".into()), ErrorCode::PermissionDenied),
            (C::NotFound("x".into()), ErrorCode::NotFound),
            (C::AlreadyExists("x".into()), ErrorCode::AlreadyExists),
            (C::InvalidInput("x".into()), ErrorCode::InvalidInput),
            (C::Internal("x".into()), ErrorCode::Internal),
        ];
        for (e, code) in cases {
            assert_eq!(AppError::from(e).code, code);
        }
    }

    #[test]
    fn import_errors_map_to_ipc_codes() {
        use termpeek_import::ImportError as I;
        assert_eq!(
            AppError::from(I::FileTooLarge).code,
            ErrorCode::InvalidInput
        );
        assert_eq!(
            AppError::from(I::NotRecognized("ssh config")).code,
            ErrorCode::InvalidInput
        );
        assert_eq!(AppError::from(I::NotFound).code, ErrorCode::NotFound);
        assert_eq!(AppError::from(I::Decrypt).code, ErrorCode::AuthFailed);
        assert_eq!(
            AppError::from(I::DecryptUnavailable).code,
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn all_codes_camel_case() {
        use ErrorCode::*;
        let expected = [
            (NotFound, "notFound"),
            (InvalidInput, "invalidInput"),
            (AuthFailed, "authFailed"),
            (HostKeyRejected, "hostKeyRejected"),
            (HostKeyChanged, "hostKeyChanged"),
            (Network, "network"),
            (Timeout, "timeout"),
            (PermissionDenied, "permissionDenied"),
            (AlreadyExists, "alreadyExists"),
            (Cancelled, "cancelled"),
            (Unsupported, "unsupported"),
            (StoreUnavailable, "storeUnavailable"),
            (Internal, "internal"),
        ];
        for (code, s) in expected {
            assert_eq!(serde_json::to_value(code).unwrap(), json!(s));
        }
    }
}
