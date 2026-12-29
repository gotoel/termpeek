//! Command layer: validate, delegate, map errors. One module per group in
//! docs/ipc.md. No business logic lives here.

pub mod connections;
pub mod edit;
pub mod error;
pub mod files;
pub mod import;
pub mod misc;
pub mod panes;
pub mod sessions;
pub mod settings;
pub mod share;
pub mod stats;
pub mod tunnels;
pub mod types;
pub mod validate;

pub use crate::{agent, openreq};
pub use error::{AppError, AppResult, ErrorCode};
