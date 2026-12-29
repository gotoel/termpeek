//! termpeek-core: SSH connections, authentication, host keys, shells, cwd
//! tracking, SFTP, jump hosts and port forwards for Termpeek. No Tauri dependency; async on tokio, SSH via
//! russh. See docs/security-requirements.md for the security invariants this crate
//! upholds and docs/ipc.md for the command layer that maps these types.

pub mod auth;
pub mod connection;
pub mod cwd;
pub mod error;
pub mod forward;
pub mod hostkeys;
pub mod jump;
pub mod pathsafe;
pub mod sftp;
pub mod shell;
pub mod transfer;
pub mod x11;

pub use auth::{
    AuthConfig, CertInfo, ConnectStage, CredentialContext, CredentialKind, CredentialSource,
    HostKeyChangedPrompt, HostKeyDecision, HostKeyPrompt, InteractiveField, InteractivePrompt,
    NoCredentials, Prompter, SecretReply,
};
pub use connection::{ConnectParams, Connection, ConnectionInfo, DisconnectReason, TcpipStream};
pub use cwd::{CwdChange, Osc7Parser, ShellKind};
pub use error::{Error, ErrorCode, Result};
pub use forward::{ForwardKind, ForwardSink, ForwardSpec, ForwardState, ForwardStatus, Forwards};
pub use hostkeys::{HostKeyStatus, KnownHosts};
pub use jump::{connect_chain, Chain, ChainDisconnect, ChainError, HopSpec};
pub use sftp::{FileEntry, FileKind, Listing, Sftp};
pub use shell::{ExitStatus, Shell, ShellEvent, ShellOutput};
pub use transfer::{
    ConflictChoice, SkippedItem, TransferDirection, TransferManager, TransferSink, TransferState,
    TransferStatus,
};
pub use x11::{X11Display, X11Status};

/// Re-exported so callers can build `SecretString`s without a direct dependency.
pub use secrecy;
