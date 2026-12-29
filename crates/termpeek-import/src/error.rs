//! One error enum with user-safe messages (docs/security-requirements.md S3).
//!
//! No variant carries a secret, a decrypted value, or raw untrusted bytes. The
//! `Display` text is safe to show in the UI.

/// Hard limits applied to every imported file before and during parsing (S12).
///
/// These bound memory and work on untrusted input. They are deliberately generous
/// for real MobaXterm installs (thousands of sessions) but reject pathological files.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Maximum whole-file size in bytes.
    pub max_file_size: usize,
    /// Maximum length of a single logical line in bytes (before decoding).
    pub max_line_len: usize,
    /// Maximum number of sessions parsed from one file.
    pub max_sessions: usize,
    /// Maximum length of a single parsed field value in bytes.
    pub max_field_len: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_size: 8 * 1024 * 1024, // 8 MiB
            max_line_len: 64 * 1024,        // 64 KiB
            max_sessions: 10_000,
            max_field_len: 8 * 1024, // 8 KiB
        }
    }
}

/// The single user-safe error type for this crate.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The file is larger than [`Limits::max_file_size`].
    #[error("the file is too large to import")]
    FileTooLarge,

    /// A line exceeded [`Limits::max_line_len`].
    #[error("the file contains a line that is too long to import")]
    LineTooLong,

    /// More sessions than [`Limits::max_sessions`].
    #[error("the file contains too many sessions to import")]
    TooManySessions,

    /// A field value exceeded [`Limits::max_field_len`].
    #[error("the file contains a value that is too long to import")]
    FieldTooLong,

    /// The file did not look like the expected format at all.
    #[error("this does not look like a {0} file")]
    NotRecognized(&'static str),

    /// The requested entity (session, token) was not found.
    #[error("not found")]
    NotFound,

    /// Password decryption failed. Constant message by design (S3): never reveals
    /// whether the master password, the ciphertext, or the padding was at fault.
    #[error("could not decrypt with this master password")]
    Decrypt,

    /// The password-decryption feature was not compiled in.
    #[error("password decryption is not available in this build")]
    DecryptUnavailable,

    /// The file holds too few saved passwords to tell a right master password from a
    /// wrong one without MobaXterm's own check value (see `mobaxterm_pw::unlock`).
    #[error("too few saved passwords in this file to confirm the master password")]
    Unverifiable,
}

/// Convenience alias.
pub type Result<T> = std::result::Result<T, ImportError>;
