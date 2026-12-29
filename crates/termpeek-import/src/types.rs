//! Output types produced by the importers.
//!
//! These are this crate's own types on purpose: `termpeek-import` does not depend on
//! the sibling crates (`termpeek-core`, `termpeek-store`). The command layer maps these
//! into IPC/session records. Nothing here carries a secret.

/// What kind of session an entry is, and whether we import it as a usable session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionKind {
    /// SSH session (MobaXterm type 0, or an OpenSSH `Host` block).
    Ssh,
    /// SFTP session (MobaXterm type 7).
    Sftp,
    /// A recognized MobaXterm type we do not turn into a session yet (RDP, VNC,
    /// telnet, serial, WSL, shell, browser, ...). Carries the human name so the UI
    /// can say "not imported: RDP". The entry is kept, never dropped silently.
    Unsupported(String),
}

impl SessionKind {
    /// True when this entry yields a connectable session.
    pub fn is_supported(&self) -> bool {
        matches!(self, SessionKind::Ssh | SessionKind::Sftp)
    }
}

/// A jump/gateway host parsed from a session (MobaXterm gateway fields, or one ssh_config
/// `ProxyJump` hop).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Gateway {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Private key path for the gateway, still containing any unresolved placeholders
    /// unless a resolver expanded them. `None` when not set.
    pub private_key_path: Option<String>,
}

/// One importable session, source-agnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSession {
    /// Stable id derived from the source location (folder + name for MobaXterm, or the
    /// host alias for ssh_config). Stable across runs so the UI can keep checkbox state.
    pub source_id: String,
    /// Display name.
    pub name: String,
    /// `/`-separated folder path, `""` for root.
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Private key path with placeholders expanded only if a resolver was supplied;
    /// `~` and environment variables are never expanded here (S12). `None` when unset.
    pub private_key_path: Option<String>,
    /// Certificate path (ssh_config `CertificateFile`; MobaXterm private-key certificate).
    pub certificate_path: Option<String>,
    /// First jump host, if any. Always equal to `gateway_chain.first()`; kept for callers
    /// that only handle a single hop.
    pub gateway: Option<Gateway>,
    /// Every jump host in connection order, first hop first (ssh_config `ProxyJump a,b,c`).
    /// Empty when the session connects directly.
    pub gateway_chain: Vec<Gateway>,
    /// X11 forwarding requested by the source.
    pub x11: bool,
    /// Agent forwarding requested by the source.
    pub agent_forward: bool,
    /// Startup / remote command, with MobaXterm placeholders decoded. `None` when unset.
    pub startup_command: Option<String>,
    pub kind: SessionKind,
    /// MobaXterm saved credential this session signs in with (the user field was
    /// `[name]`). `user` then holds that credential's user name. Its password, if any,
    /// is in the file's `[Credentials]` section, encrypted.
    pub credential: Option<String>,
    /// Per-session, human-readable notes (missing key, unverified field, unsupported
    /// option, truncated line, ...). Never contains secrets.
    pub warnings: Vec<String>,
}

impl ImportedSession {
    pub(crate) fn new(source_id: String, name: String, folder: String, kind: SessionKind) -> Self {
        ImportedSession {
            source_id,
            name,
            folder,
            host: String::new(),
            port: 22,
            user: String::new(),
            private_key_path: None,
            certificate_path: None,
            gateway: None,
            gateway_chain: Vec::new(),
            x11: false,
            agent_forward: false,
            startup_command: None,
            kind,
            credential: None,
            warnings: Vec::new(),
        }
    }
}

/// A node in the folder-tree preview. The UI renders this with a checkbox per session id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderNode {
    /// Folder display name (last path component). Empty for the root node.
    pub name: String,
    /// Full `/`-separated path of this folder.
    pub path: String,
    /// Child folders, in first-seen order.
    pub folders: Vec<FolderNode>,
    /// `source_id`s of sessions directly in this folder, in first-seen order.
    pub session_ids: Vec<String>,
}

/// The full result of previewing an import: flat session list plus a folder tree and
/// any file-level warnings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportPreview {
    pub sessions: Vec<ImportedSession>,
    pub tree: FolderNode,
    /// Warnings about the file as a whole (encoding fallback, dropped sections, ...).
    pub warnings: Vec<String>,
    /// Encrypted saved passwords in the file (MobaXterm `[Passwords]` plus non-empty
    /// `[Credentials]` entries). 0 for formats without saved passwords.
    pub saved_passwords: usize,
}

impl ImportPreview {
    /// Build the folder tree from the flat session list. Preserves first-seen order.
    pub(crate) fn build_tree(&mut self) {
        let mut root = FolderNode::default();
        for s in &self.sessions {
            let node = descend(&mut root, &s.folder);
            node.session_ids.push(s.source_id.clone());
        }
        self.tree = root;
    }
}

/// Walk/create the folder node for a `/`-separated path, returning a mutable ref to it.
fn descend<'a>(root: &'a mut FolderNode, path: &str) -> &'a mut FolderNode {
    let mut cur = root;
    if path.is_empty() {
        return cur;
    }
    let mut acc = String::new();
    for comp in path.split('/').filter(|c| !c.is_empty()) {
        if acc.is_empty() {
            acc.push_str(comp);
        } else {
            acc.push('/');
            acc.push_str(comp);
        }
        // Find or insert child. (Linear scan; folder counts are small.)
        let idx = cur.folders.iter().position(|f| f.name == comp);
        let idx = match idx {
            Some(i) => i,
            None => {
                cur.folders.push(FolderNode {
                    name: comp.to_string(),
                    path: acc.clone(),
                    folders: Vec::new(),
                    session_ids: Vec::new(),
                });
                cur.folders.len() - 1
            }
        };
        cur = &mut cur.folders[idx];
    }
    cur
}
