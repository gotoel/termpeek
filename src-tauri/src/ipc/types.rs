//! Shared IPC types, mirroring docs/ipc.md "Shared types" and "Events".
//!
//! Serialisation rules: fields are camelCase, unions are internally tagged with
//! `kind`. Optional fields marked `?` in ipc.md are skipped when absent; fields
//! typed `T | null` are always present.
//!
//! Secret-bearing inbound types (`PromptReply`, `PasswordMode`) deliberately do not
//! implement `Serialize` or derive `Debug` (docs/security-requirements.md S1, S3).
//!
//! These are the IPC DTOs; `From` conversions to and from termpeek-store's model
//! live at the bottom of this file. The TypeScript side is
//! `frontend/src/ipc/types.ts`; change both together.

use secrecy::SecretString;
use serde::{Deserialize, Serialize};

/// UUID string minted by Rust. Validated with [`super::validate::id`].
pub type Id = String;

// ---------------------------------------------------------------- sessions

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AuthConfig {
    Agent,
    Key {
        key_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cert_path: Option<String>,
        /// Saved passphrase in the OS store.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_id: Option<Id>,
    },
    Password {
        /// Absent = prompt every time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_id: Option<Id>,
    },
    Interactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForwardKind {
    Local,
    Remote,
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub id: Id,
    pub kind: ForwardKind,
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_port: Option<u16>,
    pub auto_start: bool,
    /// Must be true for a `bind_host` other than loopback (docs/security-requirements.md S8).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_non_loopback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvTag {
    Production,
    Staging,
    Dev,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Empty string in `session_save` means "create".
    pub id: Id,
    pub name: String,
    /// "/"-separated folder path, "" = root.
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthConfig,
    /// Session ids, first hop first.
    pub jump: Vec<Id>,
    pub forwards: Vec<Forward>,
    pub env: Option<EnvTag>,
    pub follow_cwd: bool,
    pub x11: bool,
    pub agent_forward: bool,
    pub legacy_algos: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_command: Option<String>,
    /// Icon and colour names; absent = the folder's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

// ---------------------------------------------------------------- settings

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Layout {
    Classic,
    Editor,
    Native,
    Rail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontSettings {
    /// Family name; null = the layout's default.
    pub ui: Option<String>,
    /// Family name; null = JetBrains Mono (bundled).
    pub terminal: Option<String>,
    pub ui_size: f64,
    pub terminal_size: f64,
    pub terminal_line_height: f64,
    pub terminal_letter_spacing: f64,
    pub ligatures: bool,
    pub bold_is_bright: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorStyle {
    Bar,
    Block,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorSettings {
    pub style: CursorStyle,
    pub blink: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub layout: Layout,
    /// Theme id, or "auto".
    pub theme: String,
    pub auto_dark: String,
    pub auto_light: String,
    /// null = follow theme.
    pub terminal_theme: Option<String>,
    pub fonts: FontSettings,
    pub cursor: CursorSettings,
    pub scrollback: u32,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Command id -> chord (overrides only); null = unbound.
    pub keybindings: std::collections::BTreeMap<String, Option<String>>,
    // The rest has the same shape on disk and here.
    #[serde(default)]
    pub folder_styles: std::collections::BTreeMap<String, termpeek_store::FolderStyle>,
    #[serde(default)]
    pub custom_icons: std::collections::BTreeMap<String, termpeek_store::CustomIcon>,
    #[serde(default)]
    pub highlights: termpeek_store::Highlights,
    #[serde(default)]
    pub snippets: Vec<termpeek_store::Snippet>,
    #[serde(default = "on")]
    pub restore_tabs: bool,
    #[serde(default = "on")]
    pub server_stats: bool,
    #[serde(default)]
    pub session_logs: termpeek_store::SessionLogs,
    #[serde(default)]
    pub agent_control: termpeek_store::AgentControl,
}

fn on() -> bool {
    true
}

/// One `fonts_list` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FontInfo {
    pub family: String,
    pub monospace: bool,
    pub bundled: bool,
}

// ---------------------------------------------------------------- files

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<i64>,
    pub mode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SftpListing {
    /// Canonical path.
    pub path: String,
    pub entries: Vec<FileEntry>,
    /// The folder had more entries than are listed.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConflictChoice {
    Overwrite,
    Skip,
    Rename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferState {
    Queued,
    Running,
    Conflict,
    Done,
    Skipped,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStatus {
    pub transfer_id: Id,
    pub direction: TransferDirection,
    pub name: String,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub state: TransferState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Folder transfers: files finished so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_done: Option<u64>,
    /// Folder transfers: entries skipped (symlinks, unsafe names).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_count: Option<u64>,
    /// While in `conflict`: the existing destination name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_name: Option<String>,
}

// ---------------------------------------------------------------- tunnels

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForwardState {
    Stopped,
    Starting,
    Active,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardStatus {
    pub forward_id: Id,
    pub state: ForwardState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_port: Option<u16>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub connections: u32,
}

// ---------------------------------------------------------------- connections

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectResult {
    pub connection_id: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneOpened {
    pub pane_id: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalShell {
    pub id: Id,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnState {
    Connecting,
    Authenticating,
    Connected,
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveField {
    pub prompt: String,
    pub echo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Prompt {
    HostKeyUnknown {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
    },
    /// Informational; cannot be accepted from this dialog.
    HostKeyChanged {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
        known_fingerprint: String,
    },
    Password {
        host: String,
        user: String,
        can_save: bool,
    },
    Passphrase {
        key_path: String,
        can_save: bool,
    },
    Interactive {
        name: String,
        instructions: String,
        fields: Vec<InteractiveField>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnEvent {
    State {
        state: ConnState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hop: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Prompt {
        prompt_id: Id,
        prompt: HopPrompt,
    },
    Cwd {
        pane_id: Id,
        path: String,
        reachable: bool,
    },
    /// Terminal title (OSC 0/2), control characters stripped, bounded.
    Title {
        pane_id: Id,
        title: String,
    },
    Forward {
        status: ForwardStatus,
    },
    Transfer {
        transfer: TransferStatus,
    },
    /// Whether remote X11 apps can reach the local X server. Sent when a
    /// shell of a session with X11 on opens or ends.
    X11 {
        state: X11State,
    },
    ConnInfo {
        /// First hop first, target last.
        hops: Vec<HopInfo>,
        auth_method: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cert_valid_until: Option<u64>,
        legacy_algos: bool,
        /// Negotiated key exchange on the target, e.g. `mlkem768x25519-sha256`.
        #[serde(default)]
        kex: String,
        /// Negotiated cipher on the target.
        #[serde(default)]
        cipher: String,
        /// Whether `kex` is a post-quantum hybrid.
        #[serde(default)]
        post_quantum: bool,
    },
}

/// X11 forwarding on a connection (docs/ipc.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum X11State {
    /// The server accepted it for an open shell.
    Active,
    /// It was active, and the last shell that had it has ended.
    Off,
    /// No X server is running on this computer.
    NoServer,
    /// The SSH server refused.
    Refused,
}

/// A prompt plus the `host:port` being authenticated (ipc.md: "every prompt
/// also carries `hop`").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HopPrompt {
    #[serde(flatten)]
    pub prompt: Prompt,
    pub hop: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HopInfo {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
}

/// `shell_integration_enable` shell override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationShell {
    Bash,
    Zsh,
    Fish,
}

// ---------------------------------------------------------------- pick tokens

/// `pick_upload_files` result: a single-use token for the chosen files and
/// their bare names for display. Paths stay in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedFiles {
    pub token: Id,
    pub names: Vec<String>,
}

/// `pick_download_dir` result. `label` is the folder's own name, not its path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedDir {
    pub token: Id,
    pub label: String,
}

/// Reply to a `prompt` event. Inbound only; carries secrets, so no `Serialize`
/// and a redacting `Debug`.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PromptReply {
    Accept { remember: bool },
    Reject,
    Secret { value: SecretString, save: bool },
    Answers { values: Vec<SecretString> },
}

impl std::fmt::Debug for PromptReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accept { remember } => write!(f, "Accept {{ remember: {remember} }}"),
            Self::Reject => write!(f, "Reject"),
            Self::Secret { save, .. } => write!(f, "Secret {{ value: [redacted], save: {save} }}"),
            Self::Answers { values } => write!(f, "Answers {{ {} values redacted }}", values.len()),
        }
    }
}

// ---------------------------------------------------------------- import

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportToken {
    pub token: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSource {
    pub token: Id,
    pub path: String,
}

/// `import_preview` result (ipc.md "Import").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    pub candidates: Vec<ImportCandidate>,
    pub warnings: Vec<String>,
    /// Encrypted saved passwords found in the file (0 if none or not MobaXterm).
    pub saved_passwords: u32,
    /// Whether this build can decrypt them (`mobaxterm_pw` feature).
    pub can_decrypt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCandidate {
    /// Candidate id, stable within one token; not a stored session id.
    pub id: String,
    pub name: String,
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// False for types not imported yet (RDP, VNC, telnet ...).
    pub supported: bool,
    pub warnings: Vec<String>,
}

/// `import_commit` password handling. Inbound only; carries the master password.
#[derive(Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PasswordMode {
    Skip,
    Decrypt { master_password: SecretString },
}

impl std::fmt::Debug for PasswordMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Skip => write!(f, "Skip"),
            Self::Decrypt { .. } => write!(f, "Decrypt {{ master_password: [redacted] }}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported: u32,
    pub skipped: u32,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------- store mapping

impl From<AuthConfig> for termpeek_store::AuthConfig {
    fn from(a: AuthConfig) -> Self {
        match a {
            AuthConfig::Agent => Self::Agent {},
            AuthConfig::Key {
                key_path,
                cert_path,
                credential_id,
            } => Self::Key {
                key_path,
                cert_path,
                credential_id,
            },
            AuthConfig::Password { credential_id } => Self::Password { credential_id },
            AuthConfig::Interactive => Self::Interactive {},
        }
    }
}

impl From<termpeek_store::AuthConfig> for AuthConfig {
    fn from(a: termpeek_store::AuthConfig) -> Self {
        use termpeek_store::AuthConfig as S;
        match a {
            S::Agent {} => Self::Agent,
            S::Key {
                key_path,
                cert_path,
                credential_id,
            } => Self::Key {
                key_path,
                cert_path,
                credential_id,
            },
            S::Password { credential_id } => Self::Password { credential_id },
            S::Interactive {} => Self::Interactive,
        }
    }
}

impl From<ForwardKind> for termpeek_store::ForwardKind {
    fn from(k: ForwardKind) -> Self {
        match k {
            ForwardKind::Local => Self::Local,
            ForwardKind::Remote => Self::Remote,
            ForwardKind::Dynamic => Self::Dynamic,
        }
    }
}

impl From<termpeek_store::ForwardKind> for ForwardKind {
    fn from(k: termpeek_store::ForwardKind) -> Self {
        use termpeek_store::ForwardKind as S;
        match k {
            S::Local => Self::Local,
            S::Remote => Self::Remote,
            S::Dynamic => Self::Dynamic,
        }
    }
}

impl From<Forward> for termpeek_store::Forward {
    fn from(f: Forward) -> Self {
        Self {
            id: f.id,
            kind: f.kind.into(),
            bind_host: f.bind_host,
            bind_port: f.bind_port,
            target_host: f.target_host,
            target_port: f.target_port,
            auto_start: f.auto_start,
            allow_non_loopback: f.allow_non_loopback,
        }
    }
}

impl From<termpeek_store::Forward> for Forward {
    fn from(f: termpeek_store::Forward) -> Self {
        Self {
            id: f.id,
            kind: f.kind.into(),
            bind_host: f.bind_host,
            bind_port: f.bind_port,
            target_host: f.target_host,
            target_port: f.target_port,
            auto_start: f.auto_start,
            allow_non_loopback: f.allow_non_loopback,
        }
    }
}

impl From<EnvTag> for termpeek_store::Env {
    fn from(e: EnvTag) -> Self {
        match e {
            EnvTag::Production => Self::Production,
            EnvTag::Staging => Self::Staging,
            EnvTag::Dev => Self::Dev,
        }
    }
}

impl From<termpeek_store::Env> for EnvTag {
    fn from(e: termpeek_store::Env) -> Self {
        use termpeek_store::Env as S;
        match e {
            S::Production => Self::Production,
            S::Staging => Self::Staging,
            S::Dev => Self::Dev,
        }
    }
}

impl From<Session> for termpeek_store::Session {
    fn from(s: Session) -> Self {
        Self {
            id: s.id,
            name: s.name,
            folder: s.folder,
            host: s.host,
            port: s.port,
            user: s.user,
            auth: s.auth.into(),
            jump: s.jump,
            forwards: s.forwards.into_iter().map(Into::into).collect(),
            env: s.env.map(Into::into),
            follow_cwd: s.follow_cwd,
            x11: s.x11,
            agent_forward: s.agent_forward,
            legacy_algos: s.legacy_algos,
            startup_command: s.startup_command,
            icon: s.icon,
            color: s.color,
        }
    }
}

impl From<termpeek_store::Session> for Session {
    fn from(s: termpeek_store::Session) -> Self {
        Self {
            id: s.id,
            name: s.name,
            folder: s.folder,
            host: s.host,
            port: s.port,
            user: s.user,
            auth: s.auth.into(),
            jump: s.jump,
            forwards: s.forwards.into_iter().map(Into::into).collect(),
            env: s.env.map(Into::into),
            follow_cwd: s.follow_cwd,
            x11: s.x11,
            agent_forward: s.agent_forward,
            legacy_algos: s.legacy_algos,
            startup_command: s.startup_command,
            icon: s.icon,
            color: s.color,
        }
    }
}

impl From<Settings> for termpeek_store::Settings {
    fn from(s: Settings) -> Self {
        Self {
            layout: match s.layout {
                Layout::Classic => termpeek_store::Layout::Classic,
                Layout::Editor => termpeek_store::Layout::Editor,
                Layout::Native => termpeek_store::Layout::Native,
                Layout::Rail => termpeek_store::Layout::Rail,
            },
            theme: s.theme,
            auto_dark: s.auto_dark,
            auto_light: s.auto_light,
            terminal_theme: s.terminal_theme,
            fonts: termpeek_store::Fonts {
                ui: s.fonts.ui,
                terminal: s.fonts.terminal,
                ui_size: s.fonts.ui_size,
                terminal_size: s.fonts.terminal_size,
                terminal_line_height: s.fonts.terminal_line_height,
                terminal_letter_spacing: s.fonts.terminal_letter_spacing,
                ligatures: s.fonts.ligatures,
                bold_is_bright: s.fonts.bold_is_bright,
            },
            cursor: termpeek_store::Cursor {
                style: match s.cursor.style {
                    CursorStyle::Bar => termpeek_store::CursorStyle::Bar,
                    CursorStyle::Block => termpeek_store::CursorStyle::Block,
                    CursorStyle::Underline => termpeek_store::CursorStyle::Underline,
                },
                blink: s.cursor.blink,
            },
            scrollback: s.scrollback,
            copy_on_select: s.copy_on_select,
            right_click_paste: s.right_click_paste,
            keybindings: s.keybindings,
            folder_styles: s.folder_styles,
            custom_icons: s.custom_icons,
            highlights: s.highlights,
            snippets: s.snippets,
            restore_tabs: s.restore_tabs,
            server_stats: s.server_stats,
            session_logs: s.session_logs,
            agent_control: s.agent_control,
        }
    }
}

impl From<termpeek_store::Settings> for Settings {
    fn from(s: termpeek_store::Settings) -> Self {
        Self {
            layout: match s.layout {
                termpeek_store::Layout::Classic => Layout::Classic,
                termpeek_store::Layout::Editor => Layout::Editor,
                termpeek_store::Layout::Native => Layout::Native,
                termpeek_store::Layout::Rail => Layout::Rail,
            },
            theme: s.theme,
            auto_dark: s.auto_dark,
            auto_light: s.auto_light,
            terminal_theme: s.terminal_theme,
            fonts: FontSettings {
                ui: s.fonts.ui,
                terminal: s.fonts.terminal,
                ui_size: s.fonts.ui_size,
                terminal_size: s.fonts.terminal_size,
                terminal_line_height: s.fonts.terminal_line_height,
                terminal_letter_spacing: s.fonts.terminal_letter_spacing,
                ligatures: s.fonts.ligatures,
                bold_is_bright: s.fonts.bold_is_bright,
            },
            cursor: CursorSettings {
                style: match s.cursor.style {
                    termpeek_store::CursorStyle::Bar => CursorStyle::Bar,
                    termpeek_store::CursorStyle::Block => CursorStyle::Block,
                    termpeek_store::CursorStyle::Underline => CursorStyle::Underline,
                },
                blink: s.cursor.blink,
            },
            scrollback: s.scrollback,
            copy_on_select: s.copy_on_select,
            right_click_paste: s.right_click_paste,
            keybindings: s.keybindings,
            folder_styles: s.folder_styles,
            custom_icons: s.custom_icons,
            highlights: s.highlights,
            snippets: s.snippets,
            restore_tabs: s.restore_tabs,
            server_stats: s.server_stats,
            session_logs: s.session_logs,
            agent_control: s.agent_control,
        }
    }
}

// ---------------------------------------------------------------- core mapping

impl From<&termpeek_core::TransferStatus> for TransferStatus {
    fn from(t: &termpeek_core::TransferStatus) -> Self {
        use termpeek_core::TransferState as C;
        Self {
            transfer_id: t.transfer_id.clone(),
            direction: match t.direction {
                termpeek_core::TransferDirection::Upload => TransferDirection::Upload,
                termpeek_core::TransferDirection::Download => TransferDirection::Download,
            },
            name: t.name.clone(),
            bytes_done: t.bytes_done,
            bytes_total: t.bytes_total,
            state: match t.state {
                C::Queued => TransferState::Queued,
                C::Running => TransferState::Running,
                C::Conflict => TransferState::Conflict,
                C::Done => TransferState::Done,
                C::Skipped => TransferState::Skipped,
                C::Error => TransferState::Error,
                C::Cancelled => TransferState::Cancelled,
            },
            error: t.error.clone(),
            files_done: Some(t.files_done),
            skipped_count: Some(t.skipped_count),
            conflict_name: t.conflict_name.clone(),
        }
    }
}

impl From<&termpeek_core::ForwardStatus> for ForwardStatus {
    fn from(f: &termpeek_core::ForwardStatus) -> Self {
        use termpeek_core::ForwardState as C;
        Self {
            forward_id: f.forward_id.clone(),
            state: match f.state {
                C::Stopped => ForwardState::Stopped,
                C::Starting => ForwardState::Starting,
                C::Active => ForwardState::Active,
                C::Error => ForwardState::Error,
            },
            error: f.error.clone(),
            bound_port: f.bound_port,
            bytes_in: f.bytes_in,
            bytes_out: f.bytes_out,
            connections: f.connections,
        }
    }
}

impl From<termpeek_core::FileEntry> for FileEntry {
    fn from(e: termpeek_core::FileEntry) -> Self {
        Self {
            name: e.name,
            kind: match e.kind {
                termpeek_core::FileKind::File => FileKind::File,
                termpeek_core::FileKind::Dir => FileKind::Dir,
                termpeek_core::FileKind::Symlink => FileKind::Symlink,
                _ => FileKind::Other,
            },
            size: e.size,
            modified: e.modified.and_then(|m| i64::try_from(m).ok()),
            mode: e.mode,
            link_target: e.link_target,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;
    use serde_json::{json, to_value};

    const U1: &str = "6f1c2a8e-0d3b-4b8e-9a51-2f7c1d9e4a10";
    const U2: &str = "a3e1b2c4-5d6f-4a7b-8c9d-0e1f2a3b4c5d";

    fn sample_session() -> Session {
        Session {
            id: U1.into(),
            name: "app-prod-01".into(),
            folder: "Production/EU".into(),
            host: "10.2.0.14".into(),
            port: 22,
            user: "deploy".into(),
            auth: AuthConfig::Key {
                key_path: "/home/me/.ssh/id_ed25519".into(),
                cert_path: None,
                credential_id: None,
            },
            jump: vec![U2.into()],
            forwards: vec![Forward {
                id: U2.into(),
                kind: ForwardKind::Local,
                bind_host: "127.0.0.1".into(),
                bind_port: 5432,
                target_host: Some("app-db-01".into()),
                target_port: Some(5432),
                auto_start: false,
                allow_non_loopback: false,
            }],
            env: Some(EnvTag::Production),
            follow_cwd: true,
            x11: false,
            agent_forward: false,
            legacy_algos: false,
            startup_command: None,
            icon: None,
            color: None,
        }
    }

    #[test]
    fn session_json_shape() {
        let v = to_value(sample_session()).unwrap();
        assert_eq!(
            v,
            json!({
                "id": U1, "name": "app-prod-01", "folder": "Production/EU",
                "host": "10.2.0.14", "port": 22, "user": "deploy",
                "auth": { "kind": "key", "keyPath": "/home/me/.ssh/id_ed25519" },
                "jump": [U2],
                "forwards": [{ "id": U2, "kind": "local", "bindHost": "127.0.0.1", "bindPort": 5432,
                               "targetHost": "app-db-01", "targetPort": 5432, "autoStart": false }],
                "env": "production",
                "followCwd": true, "x11": false, "agentForward": false, "legacyAlgos": false
            })
        );
        // round trip
        let back: Session = serde_json::from_value(v).unwrap();
        assert_eq!(back, sample_session());
    }

    #[test]
    fn store_session_round_trip_keeps_ipc_json() {
        let s = sample_session();
        let stored: termpeek_store::Session = s.clone().into();
        assert_eq!(
            serde_json::to_value(&stored).unwrap(),
            serde_json::to_value(&s).unwrap()
        );
        assert_eq!(Session::from(stored), s);
    }

    #[test]
    fn env_null_is_present() {
        let mut s = sample_session();
        s.env = None;
        let v = to_value(s).unwrap();
        assert_eq!(v["env"], serde_json::Value::Null);
    }

    #[test]
    fn auth_variants() {
        assert_eq!(
            to_value(AuthConfig::Agent).unwrap(),
            json!({"kind": "agent"})
        );
        assert_eq!(
            to_value(AuthConfig::Interactive).unwrap(),
            json!({"kind": "interactive"})
        );
        assert_eq!(
            to_value(AuthConfig::Password {
                credential_id: None
            })
            .unwrap(),
            json!({"kind": "password"})
        );
        assert_eq!(
            to_value(AuthConfig::Key {
                key_path: "/k".into(),
                cert_path: Some("/k-cert.pub".into()),
                credential_id: Some(U1.into())
            })
            .unwrap(),
            json!({"kind": "key", "keyPath": "/k", "certPath": "/k-cert.pub", "credentialId": U1})
        );
        let a: AuthConfig =
            serde_json::from_value(json!({"kind": "password", "credentialId": U1})).unwrap();
        assert_eq!(
            a,
            AuthConfig::Password {
                credential_id: Some(U1.into())
            }
        );
        assert!(serde_json::from_value::<AuthConfig>(json!({"kind": "cert"})).is_err());
    }

    #[test]
    fn settings_json_shape() {
        let s = Settings {
            layout: Layout::Classic,
            theme: "auto".into(),
            auto_dark: "classic-dark".into(),
            auto_light: "classic-light".into(),
            terminal_theme: None,
            fonts: FontSettings {
                ui: None,
                terminal: Some("JetBrains Mono".into()),
                ui_size: 13.0,
                terminal_size: 14.0,
                terminal_line_height: 1.2,
                terminal_letter_spacing: 0.0,
                ligatures: false,
                bold_is_bright: true,
            },
            cursor: CursorSettings {
                style: CursorStyle::Block,
                blink: false,
            },
            scrollback: 10_000,
            copy_on_select: false,
            right_click_paste: true,
            keybindings: [
                (
                    "pane.splitRight".to_string(),
                    Some("Ctrl+Shift+D".to_string()),
                ),
                ("tab.close".to_string(), None),
            ]
            .into_iter()
            .collect(),
            ..Settings::from(termpeek_store::Settings::default())
        };
        let mut v = to_value(&s).unwrap();
        // Off unless the user switches them on.
        assert_eq!(v["sessionLogs"]["enabled"], false);
        assert_eq!(v["agentControl"], json!({ "enabled": false, "ask": true }));
        for k in [
            "folderStyles",
            "customIcons",
            "highlights",
            "snippets",
            "restoreTabs",
            "serverStats",
            "sessionLogs",
            "agentControl",
        ] {
            assert!(v.as_object_mut().unwrap().remove(k).is_some(), "{k}");
        }
        assert_eq!(
            v,
            json!({ "layout": "classic", "theme": "auto", "autoDark": "classic-dark",
                    "autoLight": "classic-light", "terminalTheme": null,
                    "fonts": { "ui": null, "terminal": "JetBrains Mono", "uiSize": 13.0,
                               "terminalSize": 14.0, "terminalLineHeight": 1.2,
                               "terminalLetterSpacing": 0.0, "ligatures": false,
                               "boldIsBright": true },
                    "cursor": { "style": "block", "blink": false },
                    "scrollback": 10000, "copyOnSelect": false, "rightClickPaste": true,
                    "keybindings": { "pane.splitRight": "Ctrl+Shift+D", "tab.close": null } })
        );
        let back: Settings = serde_json::from_value(v).unwrap();
        assert_eq!(back, s);
        let stored: termpeek_store::Settings = s.clone().into();
        assert_eq!(Settings::from(stored), s);
        // The old top-level fontSize is gone; a frontend sending only it is refused.
        assert!(serde_json::from_value::<Settings>(json!({"fontSize": 13})).is_err());
    }

    #[test]
    fn file_entry_shape() {
        let e = FileEntry {
            name: "a".into(),
            kind: FileKind::Symlink,
            size: 3,
            modified: None,
            mode: Some(0o777),
            link_target: Some("b".into()),
        };
        assert_eq!(
            to_value(e).unwrap(),
            json!({"name": "a", "kind": "symlink", "size": 3, "modified": null, "mode": 511, "linkTarget": "b"})
        );
    }

    #[test]
    fn conn_event_shapes() {
        assert_eq!(
            to_value(ConnEvent::State {
                state: ConnState::Connected,
                hop: None,
                reason: None
            })
            .unwrap(),
            json!({"kind": "state", "state": "connected"})
        );
        assert_eq!(
            to_value(ConnEvent::Prompt {
                prompt_id: U1.into(),
                prompt: HopPrompt {
                    prompt: Prompt::HostKeyChanged {
                        host: "h".into(),
                        port: 22,
                        key_type: "ssh-ed25519".into(),
                        fingerprint: "SHA256:new".into(),
                        known_fingerprint: "SHA256:old".into()
                    },
                    hop: "h:22".into()
                }
            })
            .unwrap(),
            json!({"kind": "prompt", "promptId": U1, "prompt": {
                "kind": "hostKeyChanged", "host": "h", "port": 22, "keyType": "ssh-ed25519",
                "fingerprint": "SHA256:new", "knownFingerprint": "SHA256:old", "hop": "h:22"}})
        );
        assert_eq!(
            to_value(ConnEvent::ConnInfo {
                hops: vec![HopInfo {
                    host: "h".into(),
                    port: 22,
                    key_type: "ssh-ed25519".into(),
                    fingerprint: "SHA256:x".into()
                }],
                auth_method: "publickey".into(),
                cert_valid_until: None,
                legacy_algos: false,
                kex: "mlkem768x25519-sha256".into(),
                cipher: "chacha20-poly1305@openssh.com".into(),
                post_quantum: true,
            })
            .unwrap(),
            json!({"kind": "connInfo", "hops": [{"host": "h", "port": 22, "keyType": "ssh-ed25519",
                   "fingerprint": "SHA256:x"}], "authMethod": "publickey", "legacyAlgos": false,
                   "kex": "mlkem768x25519-sha256", "cipher": "chacha20-poly1305@openssh.com",
                   "postQuantum": true})
        );
        assert_eq!(
            to_value(ConnEvent::Cwd {
                pane_id: U1.into(),
                path: "/srv".into(),
                reachable: true
            })
            .unwrap(),
            json!({"kind": "cwd", "paneId": U1, "path": "/srv", "reachable": true})
        );
        assert_eq!(
            to_value(ConnEvent::Title {
                pane_id: U1.into(),
                title: "vim".into()
            })
            .unwrap(),
            json!({"kind": "title", "paneId": U1, "title": "vim"})
        );
        for (state, wire) in [
            (X11State::Active, "active"),
            (X11State::Off, "off"),
            (X11State::NoServer, "noServer"),
            (X11State::Refused, "refused"),
        ] {
            assert_eq!(
                to_value(ConnEvent::X11 { state }).unwrap(),
                json!({"kind": "x11", "state": wire})
            );
        }
        assert_eq!(
            to_value(ConnEvent::Forward {
                status: ForwardStatus {
                    forward_id: U1.into(),
                    state: ForwardState::Active,
                    error: None,
                    bound_port: Some(8080),
                    bytes_in: 1,
                    bytes_out: 2,
                    connections: 3
                }
            })
            .unwrap(),
            json!({"kind": "forward", "status": {"forwardId": U1, "state": "active",
                   "boundPort": 8080, "bytesIn": 1, "bytesOut": 2, "connections": 3}})
        );
        assert_eq!(
            to_value(ConnEvent::Transfer {
                transfer: TransferStatus {
                    transfer_id: U1.into(),
                    direction: TransferDirection::Download,
                    name: "f".into(),
                    bytes_done: 0,
                    bytes_total: None,
                    state: TransferState::Conflict,
                    error: None,
                    files_done: None,
                    skipped_count: None,
                    conflict_name: Some("f".into()),
                }
            })
            .unwrap(),
            json!({"kind": "transfer", "transfer": {"transferId": U1, "direction": "download",
                   "name": "f", "bytesDone": 0, "bytesTotal": null, "state": "conflict",
                   "conflictName": "f"}})
        );
        let p = Prompt::Interactive {
            name: "".into(),
            instructions: "MFA".into(),
            fields: vec![InteractiveField {
                prompt: "Code:".into(),
                echo: true,
            }],
        };
        assert_eq!(
            to_value(p).unwrap(),
            json!({"kind": "interactive", "name": "", "instructions": "MFA",
                   "fields": [{"prompt": "Code:", "echo": true}]})
        );
    }

    #[test]
    fn prompt_reply_deserialises_and_redacts() {
        let r: PromptReply =
            serde_json::from_value(json!({"kind": "secret", "value": "hunter2", "save": true}))
                .unwrap();
        match &r {
            PromptReply::Secret { value, save } => {
                assert_eq!(value.expose_secret(), "hunter2");
                assert!(*save);
            }
            _ => panic!("wrong variant"),
        }
        assert!(!format!("{r:?}").contains("hunter2"));
        let r: PromptReply =
            serde_json::from_value(json!({"kind": "accept", "remember": false})).unwrap();
        assert!(matches!(r, PromptReply::Accept { remember: false }));
        let r: PromptReply = serde_json::from_value(json!({"kind": "reject"})).unwrap();
        assert!(matches!(r, PromptReply::Reject));
        let r: PromptReply =
            serde_json::from_value(json!({"kind": "answers", "values": ["123456"]})).unwrap();
        assert!(!format!("{r:?}").contains("123456"));
    }

    #[test]
    fn password_mode_deserialises_and_redacts() {
        let m: PasswordMode = serde_json::from_value(json!({"mode": "skip"})).unwrap();
        assert!(matches!(m, PasswordMode::Skip));
        let m: PasswordMode =
            serde_json::from_value(json!({"mode": "decrypt", "masterPassword": "pw"})).unwrap();
        assert!(!format!("{m:?}").contains("pw"));
        assert!(matches!(m, PasswordMode::Decrypt { .. }));
    }

    #[test]
    fn small_result_shapes() {
        assert_eq!(
            to_value(ConnectResult {
                connection_id: U1.into()
            })
            .unwrap(),
            json!({"connectionId": U1})
        );
        assert_eq!(
            to_value(PaneOpened { pane_id: U1.into() }).unwrap(),
            json!({"paneId": U1})
        );
        assert_eq!(
            to_value(ImportResult {
                imported: 1,
                skipped: 2,
                warnings: vec![]
            })
            .unwrap(),
            json!({"imported": 1, "skipped": 2, "warnings": []})
        );
        assert_eq!(
            to_value(ConflictChoice::Overwrite).unwrap(),
            json!("overwrite")
        );
    }
}
