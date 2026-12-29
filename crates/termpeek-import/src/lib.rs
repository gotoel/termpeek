//! `termpeek-import`: pure parsing and (optional) decryption of saved session files.
//!
//! This crate turns MobaXterm `MobaXterm.ini` / `.mxtsessions` files and OpenSSH
//! `~/.ssh/config` files into [`ImportedSession`] records and a [`FolderNode`] tree the UI
//! can preview with checkboxes. It has no Tauri dependency, does no network I/O at runtime,
//! and does not depend on the sibling crates.
//!
//! # Security (docs/security-requirements.md)
//! - **S12**: imported files are untrusted. Every parser bounds file size, line length,
//!   field length and session count ([`Limits`]), never executes anything, never shells
//!   out, and never expands `~` or environment variables. Path placeholders are expanded
//!   only through a caller-supplied [`PlaceholderResolver`].
//! - **S1/S3**: the optional [`mobaxterm_pw`] module takes the master password as a
//!   `secrecy::SecretString`, returns secrets wrapped in `secrecy` types, zeroizes
//!   intermediates, never derives `Debug`/`Display` on plaintext, and fails with a single
//!   constant message.
//!
//! The crate itself reads no files: callers pass bytes. This keeps it pure and testable on
//! any OS, and keeps all filesystem/path validation in the command layer where it belongs.

#![forbid(unsafe_code)]

pub mod error;
pub mod locations;
pub mod mobaxterm;
pub mod ssh_config;
mod text;
pub mod types;

#[cfg(feature = "mobaxterm_pw")]
pub mod mobaxterm_pw;

pub use error::{ImportError, Limits, Result};
pub use text::PlaceholderResolver;
pub use types::{FolderNode, Gateway, ImportPreview, ImportedSession, SessionKind};

/// Parse MobaXterm file bytes into a preview. Convenience wrapper over
/// [`mobaxterm::parse_bytes`] with default [`Limits`].
pub fn parse_mobaxterm(
    bytes: &[u8],
    resolver: Option<PlaceholderResolver<'_>>,
) -> Result<ImportPreview> {
    mobaxterm::parse_bytes(bytes, &Limits::default(), resolver)
}

/// Parse an OpenSSH config file into a preview. Convenience wrapper over
/// [`ssh_config::parse_bytes`] with default [`Limits`].
pub fn parse_ssh_config(bytes: &[u8]) -> Result<ImportPreview> {
    ssh_config::parse_bytes(bytes, &Limits::default())
}
