//! The crate's single error type.
//!
//! Every `Display` string is safe to show to a user: it never contains a
//! password, passphrase, private key or interactive answer (S3). Lower-level
//! errors (russh, I/O) are mapped to fixed messages instead of being
//! forwarded verbatim, so nothing a library decides to print can leak.

use std::fmt;

/// Machine-readable error category. Mirrors `ErrorCode` in docs/ipc.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

impl ErrorCode {
    /// The camelCase wire name used in docs/ipc.md.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::NotFound => "notFound",
            ErrorCode::InvalidInput => "invalidInput",
            ErrorCode::AuthFailed => "authFailed",
            ErrorCode::HostKeyRejected => "hostKeyRejected",
            ErrorCode::HostKeyChanged => "hostKeyChanged",
            ErrorCode::Network => "network",
            ErrorCode::Timeout => "timeout",
            ErrorCode::PermissionDenied => "permissionDenied",
            ErrorCode::AlreadyExists => "alreadyExists",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::StoreUnavailable => "storeUnavailable",
            ErrorCode::Internal => "internal",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// All errors returned by termpeek-core.
///
/// String payloads are built only from non-secret data (host names, paths,
/// algorithm names, fixed text).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// Authentication failed. `methods` lists the methods that were tried.
    #[error("authentication failed{}", fmt_methods(.methods))]
    AuthFailed { methods: Vec<&'static str> },
    /// Authentication failed and the configured OpenSSH certificate was skipped
    /// because it is expired or not yet valid. `detail` reads "expired on ..." or
    /// "is not valid until ...". Maps to the same code as [`Error::AuthFailed`].
    #[error("The certificate {path} {detail}; authentication failed{}", fmt_methods(.methods))]
    CertificateInvalid {
        path: String,
        detail: String,
        methods: Vec<&'static str>,
    },
    /// The passphrase for a key file was wrong (or none was given for an
    /// encrypted key).
    #[error("could not decrypt key file {path}: wrong passphrase")]
    WrongPassphrase { path: String },
    #[error("host key rejected: {0}")]
    HostKeyRejected(String),
    /// The server presented a key that differs from the recorded one. There is
    /// deliberately no way to override this from the connection API (S5).
    #[error(
        "the host key for {host} has changed (now {key_type} {fingerprint}, recorded {known_fingerprint}); \
         connection refused. Remove the old entry from known_hosts only if you know why it changed"
    )]
    HostKeyChanged {
        host: String,
        key_type: String,
        fingerprint: String,
        known_fingerprint: String,
    },
    #[error("network error: {0}")]
    Network(String),
    #[error("timed out: {0}")]
    Timeout(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error("cancelled")]
    Cancelled,
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("credential store unavailable: {0}")]
    StoreUnavailable(String),
    #[error("internal error: {0}")]
    Internal(String),
}

fn fmt_methods(m: &[&'static str]) -> String {
    if m.is_empty() {
        String::new()
    } else {
        format!(" (tried: {})", m.join(", "))
    }
}

impl Error {
    pub fn code(&self) -> ErrorCode {
        match self {
            Error::NotFound(_) => ErrorCode::NotFound,
            Error::InvalidInput(_) => ErrorCode::InvalidInput,
            Error::AuthFailed { .. }
            | Error::CertificateInvalid { .. }
            | Error::WrongPassphrase { .. } => ErrorCode::AuthFailed,
            Error::HostKeyRejected(_) => ErrorCode::HostKeyRejected,
            Error::HostKeyChanged { .. } => ErrorCode::HostKeyChanged,
            Error::Network(_) => ErrorCode::Network,
            Error::Timeout(_) => ErrorCode::Timeout,
            Error::PermissionDenied(_) => ErrorCode::PermissionDenied,
            Error::AlreadyExists(_) => ErrorCode::AlreadyExists,
            Error::Cancelled => ErrorCode::Cancelled,
            Error::Unsupported(_) => ErrorCode::Unsupported,
            Error::StoreUnavailable(_) => ErrorCode::StoreUnavailable,
            Error::Internal(_) => ErrorCode::Internal,
        }
    }

    /// Map an I/O error with a context string (path or operation). The OS
    /// message is included; it never contains file contents.
    pub(crate) fn io(context: &str, e: &std::io::Error) -> Error {
        use std::io::ErrorKind as K;
        match e.kind() {
            K::NotFound => Error::NotFound(context.to_string()),
            K::PermissionDenied => Error::PermissionDenied(context.to_string()),
            K::AlreadyExists => Error::AlreadyExists(context.to_string()),
            K::TimedOut => Error::Timeout(context.to_string()),
            K::ConnectionRefused => Error::Network(format!("{context}: connection refused")),
            K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof => {
                Error::Network(format!("{context}: connection closed"))
            }
            K::InvalidData | K::InvalidInput => Error::InvalidInput(context.to_string()),
            _ => Error::Network(format!("{context}: {}", e.kind())),
        }
    }
}

/// Map russh errors to fixed, user-safe messages. russh errors do not carry
/// secrets, but we still avoid forwarding their Debug text.
impl From<russh::Error> for Error {
    fn from(e: russh::Error) -> Self {
        use russh::Error as R;
        match e {
            R::NoCommonAlgo { kind, theirs, .. } => Error::Unsupported(format!(
                "no common {kind:?} algorithm with the server (server offers: {}). \
                 If this is an old host, enable legacy algorithms for this session",
                theirs.join(", ")
            )),
            R::ConnectionTimeout => Error::Timeout("connection".into()),
            R::KeepaliveTimeout => Error::Network("server stopped responding to keepalives".into()),
            R::InactivityTimeout => Error::Timeout("inactivity".into()),
            R::Elapsed(_) => Error::Timeout("operation".into()),
            R::Disconnect | R::HUP | R::SendError | R::RecvError => {
                Error::Network("connection closed".into())
            }
            R::IO(io) => Error::io("connection", &io),
            R::UnknownKey => Error::HostKeyRejected("server key not accepted".into()),
            R::WrongServerSig => Error::HostKeyRejected("server signature invalid".into()),
            R::NotAuthenticated | R::NoAuthMethod | R::UnsupportedAuthMethod => {
                Error::AuthFailed { methods: vec![] }
            }
            R::ChannelOpenFailure(f) => Error::Network(format!("channel open refused: {f:?}")),
            R::RequestDenied => Error::PermissionDenied("request denied by server".into()),
            R::Version => Error::Network("server sent an invalid SSH version banner".into()),
            R::Kex | R::KexInit | R::StrictKeyExchangeViolation { .. } => {
                Error::Network("key exchange failed".into())
            }
            R::Keys(_) | R::SshKey(_) | R::CouldNotReadKey => {
                Error::InvalidInput("could not use key".into())
            }
            R::InvalidConfig(_) => Error::Internal("invalid SSH configuration".into()),
            _ => Error::Network("SSH protocol error".into()),
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_match_ipc_names() {
        assert_eq!(Error::Cancelled.code().as_str(), "cancelled");
        assert_eq!(
            Error::AuthFailed { methods: vec![] }.code().as_str(),
            "authFailed"
        );
        assert_eq!(
            Error::WrongPassphrase { path: "k".into() }.code(),
            ErrorCode::AuthFailed
        );
    }

    #[test]
    fn auth_failed_display_lists_methods_only() {
        let e = Error::AuthFailed {
            methods: vec!["password", "keyboard-interactive"],
        };
        assert_eq!(
            e.to_string(),
            "authentication failed (tried: password, keyboard-interactive)"
        );
    }
}
