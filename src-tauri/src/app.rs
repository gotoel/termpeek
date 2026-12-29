//! Application state shared by every command: the stores, the registries
//! and the token tables. Commands are thin wrappers around plain async
//! functions that take `&Arc<AppCore>` plus the calling window's label
//! ("owner"), so the whole command layer is testable without a webview.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use termpeek_store::{Secrets, SessionStore, SettingsStore};

use crate::agent::AgentHub;
use crate::ipc::share::ShareImport;
use crate::ipc::{AppError, AppResult};
use crate::local_pty::LocalShellTable;
use crate::logs::LogControl;
use crate::prompts::PromptTable;
use crate::registry::Registry;
use crate::tokens::TokenTable;

/// How long a prompt waits for the user before the attempt is cancelled.
pub const PROMPT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Lifetime of pick and import tokens.
pub const TOKEN_TTL: Duration = Duration::from_secs(30 * 60);

pub struct AppConfig {
    /// sessions.json, settings.json and the app-owned known_hosts live here.
    pub config_dir: PathBuf,
    /// Read-only known_hosts files consulted in addition to the app's own
    /// (normally `~/.ssh/known_hosts`).
    pub user_known_hosts: Vec<PathBuf>,
    pub secrets: Secrets,
    pub prompt_timeout: Duration,
    pub token_ttl: Duration,
    /// MobaXterm's master-password check value (`SHA512(master)`, from the
    /// DPAPI-protected registry value `HKCU\Software\Mobatek\MobaXterm\M`).
    /// Without it decrypted passwords cannot be verified, so `import_commit`
    /// refuses decrypt mode. Not read from the registry yet, so it is
    /// `None` on every platform.
    pub mobaxterm_master_check: Option<Vec<u8>>,
    /// Demo mode (see [`DEMO_DIR_ENV`]).
    pub demo: bool,
}

/// Demo mode for scripted recordings (docs/development.md, "Demo recordings"): when
/// set to an absolute directory, that directory is the config dir (sessions,
/// settings and the app-owned known_hosts), `~/.ssh/known_hosts` is not read,
/// and the OS credential store is never touched (key and agent auth only;
/// saving a secret fails with `storeUnavailable`). Honoured by debug builds,
/// and by release builds only with the `demo` cargo feature.
pub const DEMO_DIR_ENV: &str = "TERMPEEK_DEMO_DIR";

/// Whether this build honours [`DEMO_DIR_ENV`].
pub const fn demo_allowed() -> bool {
    cfg!(debug_assertions) || cfg!(feature = "demo")
}

impl AppConfig {
    /// The real app: OS config dir, `~/.ssh/known_hosts`, OS credential store.
    pub fn for_os() -> AppResult<Self> {
        if let Some(dir) = std::env::var_os(DEMO_DIR_ENV).filter(|d| !d.is_empty()) {
            if demo_allowed() {
                let dir = PathBuf::from(dir);
                if !dir.is_absolute() {
                    return Err(AppError::invalid(format!(
                        "{DEMO_DIR_ENV} must be an absolute path"
                    )));
                }
                log::warn!("demo mode: config in {DEMO_DIR_ENV}, OS credential store disabled");
                return Ok(Self::demo(dir));
            }
            log::warn!("{DEMO_DIR_ENV} is ignored: this build has no demo mode");
        }
        let config_dir = termpeek_store::default_config_dir()?;
        let user_known_hosts = home_dir()
            .map(|h| h.join(".ssh").join("known_hosts"))
            .into_iter()
            .collect();
        Ok(Self {
            config_dir,
            user_known_hosts,
            secrets: Secrets::os(),
            prompt_timeout: PROMPT_TIMEOUT,
            token_ttl: TOKEN_TTL,
            mobaxterm_master_check: None,
            demo: false,
        })
    }

    /// Demo mode configuration rooted at `dir` (see [`DEMO_DIR_ENV`]).
    pub fn demo(dir: PathBuf) -> Self {
        Self {
            config_dir: dir,
            user_known_hosts: Vec::new(),
            secrets: Secrets::unavailable(),
            prompt_timeout: PROMPT_TIMEOUT,
            token_ttl: TOKEN_TTL,
            mobaxterm_master_check: None,
            demo: true,
        }
    }
}

/// A file picked for upload, or a folder picked for downloads.
#[derive(Debug, Clone)]
pub enum Pick {
    Upload(Vec<PathBuf>),
    DownloadDir(PathBuf),
}

/// A local file registered for import.
pub struct ImportFile {
    pub path: PathBuf,
    pub format: crate::ipc::import::Format,
    /// Parsed at `import_preview`, reused by `import_commit` so exactly what
    /// was previewed is imported.
    pub preview: Option<Arc<termpeek_import::ImportPreview>>,
}

pub struct AppCore {
    pub cfg: AppConfig,
    sessions: Result<Arc<SessionStore>, AppError>,
    settings: Result<Arc<SettingsStore>, AppError>,
    pub registry: Arc<Registry>,
    pub logs: Arc<LogControl>,
    pub agents: Arc<AgentHub>,
    pub shares: TokenTable<ShareImport>,
    pub prompts: Arc<PromptTable>,
    pub picks: TokenTable<Pick>,
    pub imports: TokenTable<ImportFile>,
    pub local_shells: LocalShellTable,
    /// `fonts_list` result, computed once per run.
    pub fonts: std::sync::OnceLock<Vec<crate::ipc::types::FontInfo>>,
}

impl AppCore {
    /// Opens the stores. A store that cannot be opened (corrupt file, file
    /// from a newer version, unreadable directory) is not fatal: its error is
    /// kept and returned by every command that needs that store, so the UI
    /// can show it. The file itself is left untouched (termpeek-store).
    pub fn open(cfg: AppConfig) -> Self {
        let sessions = SessionStore::open(&cfg.config_dir, cfg.secrets.clone())
            .map(Arc::new)
            .map_err(AppError::from);
        let settings = SettingsStore::open(&cfg.config_dir)
            .map(Arc::new)
            .map_err(AppError::from);
        if let Err(e) = &sessions {
            log::error!("sessions store unavailable: {}", e.message);
        }
        if let Err(e) = &settings {
            log::error!("settings store unavailable: {}", e.message);
        }
        let ttl = cfg.token_ttl;
        let logs = Arc::new(LogControl::new(&cfg.config_dir));
        let agents = Arc::new(AgentHub::new(&cfg.config_dir));
        let core = Self {
            logs,
            agents,
            shares: TokenTable::new("file with connections", ttl),
            cfg,
            sessions,
            settings,
            registry: Arc::new(Registry::default()),
            prompts: Arc::new(PromptTable::default()),
            picks: TokenTable::new("file selection", ttl),
            imports: TokenTable::new("import file", ttl),
            local_shells: LocalShellTable::default(),
            fonts: std::sync::OnceLock::new(),
        };
        if let Ok(s) = &core.settings {
            core.apply_settings(&s.get());
        }
        core
    }

    /// Listens for AI agents if the user switched that on. Separate from `open`
    /// because the listener holds the core.
    pub fn start_agents(self: &Arc<Self>) {
        if let Ok(s) = &self.settings {
            self.agents.sync(self, s.get().agent_control.enabled);
        }
    }

    /// Settings that act on the Rust side, at start and whenever they change.
    pub fn apply_settings(&self, s: &termpeek_store::Settings) {
        self.logs.set(&s.session_logs);
    }

    pub fn sessions(&self) -> AppResult<Arc<SessionStore>> {
        self.sessions.clone()
    }

    pub fn settings(&self) -> AppResult<Arc<SettingsStore>> {
        self.settings.clone()
    }

    pub fn known_hosts(&self) -> termpeek_core::KnownHosts {
        termpeek_core::KnownHosts::new(self.cfg.user_known_hosts.clone(), self.known_hosts_file())
    }

    /// The app-owned known_hosts file (in the config dir).
    pub fn known_hosts_file(&self) -> PathBuf {
        self.cfg.config_dir.join("known_hosts")
    }

    /// Window closed: cancel its prompts, forget its tokens, close its
    /// connections and panes.
    pub async fn close_owner(&self, owner: &str) {
        self.prompts.cancel_owner(owner);
        self.picks.forget_owner(owner);
        self.imports.forget_owner(owner);
        self.shares.forget_owner(owner);
        self.agents.forget_owner(owner);
        self.registry.close_owner(owner).await;
    }
}

/// Runs blocking work (keyring, file I/O, native dialogs) off the async
/// executor.
pub async fn blocking<T, F>(f: F) -> AppResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> AppResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| AppError::internal("a background task failed"))?
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_config_never_uses_the_os_store_or_user_known_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig::demo(dir.path().to_path_buf());
        assert!(cfg.demo);
        assert!(!cfg.secrets.is_available());
        assert!(cfg.user_known_hosts.is_empty());
        let core = AppCore::open(cfg);
        assert_eq!(core.known_hosts_file(), dir.path().join("known_hosts"));
        assert!(demo_allowed(), "tests are debug builds");
    }
}
