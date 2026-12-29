//! `settings.json`: appearance and terminal preferences.
//!
//! Format (current version 2): `{ "version": 2, "settings": Settings }`.
//! Version 0 was the bare settings object; version 1 had a top-level
//! `fontSize` (the terminal font size) instead of the `fonts` object.
//! Missing fields take defaults; numbers are clamped; invalid theme ids, font
//! names and key bindings are dropped on load and rejected on `set`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::{Result, StoreError};
use crate::fsutil::{self, Migration, Parsed};
use crate::model::normalize_folder;

pub const SETTINGS_FILE: &str = "settings.json";
pub const MAX_SETTINGS_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const SETTINGS_VERSION: u64 = MIGRATIONS.len() as u64;
const MIGRATIONS: &[Migration] = &[migrate_v0_to_v1, migrate_v1_to_v2];

pub const SCROLLBACK_MAX: u32 = 200_000;
pub const MAX_THEME_ID_LEN: usize = 64;

pub const UI_SIZE_RANGE: (f64, f64) = (11.0, 18.0);
pub const TERMINAL_SIZE_RANGE: (f64, f64) = (8.0, 32.0);
pub const LINE_HEIGHT_RANGE: (f64, f64) = (1.0, 2.0);
pub const LETTER_SPACING_RANGE: (f64, f64) = (-1.0, 4.0);
/// Longest font family name accepted (characters).
pub const MAX_FONT_FAMILY_LEN: usize = 64;
/// Most key-binding overrides stored.
pub const MAX_KEYBINDINGS: usize = 256;
/// Longest command id in `keybindings` (bytes).
pub const MAX_COMMAND_ID_LEN: usize = 64;
/// Longest chord string (bytes), e.g. "Ctrl+Alt+Shift+Meta+PageDown".
pub const MAX_CHORD_LEN: usize = 40;

/// Longest icon or colour name.
pub const MAX_STYLE_NAME_LEN: usize = 40;
pub const MAX_FOLDER_STYLES: usize = 1000;
pub const MAX_CUSTOM_ICONS: usize = 64;
/// Longest icon image, as a `data:` URL. A 64 x 64 PNG stays below it.
pub const MAX_CUSTOM_ICON_LEN: usize = 32 * 1024;
pub const MAX_HIGHLIGHT_RULES: usize = 16;
pub const MAX_HIGHLIGHT_WORDS: usize = 64;
pub const MAX_HIGHLIGHT_WORD_LEN: usize = 64;
pub const MAX_SNIPPETS: usize = 200;
pub const MAX_SNIPPET_TITLE_LEN: usize = 100;
pub const MAX_SNIPPET_LEN: usize = 4000;

pub const DEFAULT_THEME: &str = "auto";
pub const DEFAULT_AUTO_DARK: &str = "classic-dark";
pub const DEFAULT_AUTO_LIGHT: &str = "classic-light";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Layout {
    #[default]
    Classic,
    Editor,
    Native,
    Rail,
}

/// Interface and terminal fonts (docs/ipc.md `Settings.fonts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Fonts {
    /// Family name; `None` = the layout's default.
    pub ui: Option<String>,
    /// Family name; `None` = JetBrains Mono (bundled).
    pub terminal: Option<String>,
    /// px, 11 to 18.
    pub ui_size: f64,
    /// px, 8 to 32.
    pub terminal_size: f64,
    /// 1.0 to 2.0.
    pub terminal_line_height: f64,
    /// px, -1 to 4.
    pub terminal_letter_spacing: f64,
    pub ligatures: bool,
    pub bold_is_bright: bool,
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts {
            ui: None,
            terminal: None,
            ui_size: 13.0,
            terminal_size: 14.0,
            terminal_line_height: 1.2,
            terminal_letter_spacing: 0.0,
            ligatures: false,
            bold_is_bright: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorStyle {
    #[default]
    Bar,
    Block,
    Underline,
}

/// Terminal cursor (docs/ipc.md `Settings.cursor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cursor {
    pub style: CursorStyle,
    pub blink: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Cursor {
            style: CursorStyle::Bar,
            blink: true,
        }
    }
}

/// Icon and colour of a session folder. Names the frontend knows; an unknown
/// one shows as the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// An image the user added as an icon. The frontend redraws every picture as
/// a small PNG, so nothing else (SVG, a web address) is accepted here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomIcon {
    pub name: String,
    /// `data:image/png;base64,...`
    pub data: String,
}

impl CustomIcon {
    fn is_valid(&self) -> bool {
        // The base64 text of the eight bytes every PNG starts with.
        const PNG: &str = "data:image/png;base64,iVBORw0KGgo";
        plain(&self.name, MAX_STYLE_NAME_LEN)
            && self.data.len() <= MAX_CUSTOM_ICON_LEN
            && self.data.strip_prefix(PNG).is_some_and(|rest| {
                rest.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            })
    }
}

/// Words shown in a colour in terminals. Plain words, never patterns: a
/// server's output cannot make matching slow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HighlightRule {
    pub words: Vec<String>,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Highlights {
    pub enabled: bool,
    pub rules: Vec<HighlightRule>,
}

impl Default for Highlights {
    fn default() -> Self {
        let rule = |color: &str, words: &[&str]| HighlightRule {
            words: words.iter().map(|w| w.to_string()).collect(),
            color: color.into(),
        };
        Highlights {
            enabled: true,
            rules: vec![
                rule(
                    "red",
                    &["error", "errors", "failed", "failure", "fatal", "denied"],
                ),
                rule("yellow", &["warning", "warnings", "warn", "deprecated"]),
                rule("green", &["success", "succeeded", "passed"]),
            ],
        }
    }
}

/// A saved command the user can put into a terminal. Plain text on disk, so
/// it must not hold a secret (the editor says so).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub command: String,
    /// Press Enter too, instead of leaving the command at the prompt.
    pub run: bool,
}

/// Session logs: off unless switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionLogs {
    pub enabled: bool,
    /// Older logs are deleted when Termpeek starts.
    pub keep_days: u32,
}

impl Default for SessionLogs {
    fn default() -> Self {
        SessionLogs {
            enabled: false,
            keep_days: 14,
        }
    }
}

/// Control by AI agents over MCP: off unless switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentControl {
    pub enabled: bool,
    /// Ask before an agent opens a server for the first time.
    pub ask: bool,
}

impl Default for AgentControl {
    fn default() -> Self {
        AgentControl {
            enabled: false,
            ask: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub layout: Layout,
    /// Theme id, or "auto" to follow the OS with `auto_dark` / `auto_light`.
    pub theme: String,
    pub auto_dark: String,
    pub auto_light: String,
    /// `None` = terminal colours follow the theme.
    pub terminal_theme: Option<String>,
    pub fonts: Fonts,
    pub cursor: Cursor,
    pub scrollback: u32,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Command id -> chord, overrides of the frontend's defaults only;
    /// `None` = unbound. Sorted map so the file is stable.
    pub keybindings: BTreeMap<String, Option<String>>,
    /// Folder path -> icon and colour.
    pub folder_styles: BTreeMap<String, FolderStyle>,
    /// Icon name -> image. Folders and sessions refer to it by that name.
    pub custom_icons: BTreeMap<String, CustomIcon>,
    pub highlights: Highlights,
    pub snippets: Vec<Snippet>,
    /// Bring back the open tabs at the next start.
    pub restore_tabs: bool,
    /// Show load, memory and disk of the connected server.
    pub server_stats: bool,
    pub session_logs: SessionLogs,
    pub agent_control: AgentControl,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            layout: Layout::Classic,
            theme: DEFAULT_THEME.into(),
            auto_dark: DEFAULT_AUTO_DARK.into(),
            auto_light: DEFAULT_AUTO_LIGHT.into(),
            terminal_theme: None,
            fonts: Fonts::default(),
            cursor: Cursor::default(),
            scrollback: 10_000,
            copy_on_select: false,
            right_click_paste: false,
            keybindings: BTreeMap::new(),
            folder_styles: BTreeMap::new(),
            custom_icons: BTreeMap::new(),
            highlights: Highlights::default(),
            snippets: Vec::new(),
            restore_tabs: true,
            server_stats: true,
            session_logs: SessionLogs::default(),
            agent_control: AgentControl::default(),
        }
    }
}

/// Icon and colour names use the same alphabet as theme ids.
pub fn valid_style_name(s: &str) -> bool {
    valid_theme_id(s) && s.len() <= MAX_STYLE_NAME_LEN
}

impl FolderStyle {
    fn is_valid(&self) -> bool {
        [&self.icon, &self.color]
            .into_iter()
            .flatten()
            .all(|n| valid_style_name(n))
    }
}

fn plain(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

impl HighlightRule {
    fn is_valid(&self) -> bool {
        valid_style_name(&self.color)
            && self.words.len() <= MAX_HIGHLIGHT_WORDS
            && self.words.iter().all(|w| plain(w, MAX_HIGHLIGHT_WORD_LEN))
    }
}

impl Snippet {
    fn is_valid(&self) -> bool {
        valid_style_name(&self.id)
            && plain(&self.title, MAX_SNIPPET_TITLE_LEN)
            && !self.command.trim().is_empty()
            && self.command.chars().count() <= MAX_SNIPPET_LEN
            // Line breaks and tabs only: nothing else that a terminal acts on.
            && !self
                .command
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    }
}

/// Theme ids: 1 to 64 of `[a-z0-9-]`.
fn valid_theme_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_THEME_ID_LEN
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Font family names are applied as CSS `font-family` values, so only
/// letters, digits, single spaces and hyphens are allowed: 1 to
/// [`MAX_FONT_FAMILY_LEN`] characters, no leading or trailing space.
pub fn valid_font_family(s: &str) -> bool {
    let n = s.chars().count();
    (1..=MAX_FONT_FAMILY_LEN).contains(&n)
        && s.trim() == s
        && !s.contains("  ")
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '-')
}

/// Command ids: 1 to 64 of `[A-Za-z0-9._-]`, starting with a letter
/// (e.g. `pane.splitRight`).
pub fn valid_command_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_COMMAND_ID_LEN
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

const MODIFIERS: [&str; 4] = ["Ctrl", "Alt", "Shift", "Meta"];
const NAMED_KEYS: [&str; 15] = [
    "Tab",
    "Enter",
    "Escape",
    "Space",
    "Backspace",
    "Delete",
    "Insert",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Left",
    "Right",
    "Up",
    "Down",
];
const PUNCT_KEYS: [&str; 11] = ["`", "-", "=", "[", "]", "\\", ";", "'", ",", ".", "/"];

fn valid_key(k: &str) -> bool {
    if k.len() == 1 {
        let b = k.as_bytes()[0];
        return b.is_ascii_uppercase() || b.is_ascii_digit() || PUNCT_KEYS.contains(&k);
    }
    if let Some(n) = k.strip_prefix('F') {
        return !n.starts_with('0') && n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n));
    }
    NAMED_KEYS.contains(&k)
}

/// A chord in the canonical form the frontend stores (docs/ipc.md):
/// modifiers in the order Ctrl, Alt, Shift, Meta, each at most once, then
/// exactly one key, joined by `+`. Keys: A-Z, 0-9, F1-F24, the named keys
/// (Tab, Enter, Escape, Space, Backspace, Delete, Insert, Home, End, PageUp,
/// PageDown, Left, Right, Up, Down) and `` ` - = [ ] \ ; ' , . / ``.
pub fn valid_chord(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_CHORD_LEN {
        return false;
    }
    let parts: Vec<&str> = s.split('+').collect();
    let Some((key, mods)) = parts.split_last() else {
        return false;
    };
    let mut next = 0;
    for m in mods {
        match MODIFIERS.iter().skip(next).position(|x| x == m) {
            Some(i) => next += i + 1,
            None => return false,
        }
    }
    valid_key(key)
}

fn clamp_f(v: f64, (lo, hi): (f64, f64), default: f64) -> f64 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        default
    }
}

impl Fonts {
    fn clamp(&mut self) {
        let d = Fonts::default();
        // Sizes in whole pixels; spacing and line height to two decimals.
        self.ui_size = clamp_f(self.ui_size, UI_SIZE_RANGE, d.ui_size).round();
        self.terminal_size =
            clamp_f(self.terminal_size, TERMINAL_SIZE_RANGE, d.terminal_size).round();
        self.terminal_line_height = (clamp_f(
            self.terminal_line_height,
            LINE_HEIGHT_RANGE,
            d.terminal_line_height,
        ) * 100.0)
            .round()
            / 100.0;
        self.terminal_letter_spacing = (clamp_f(
            self.terminal_letter_spacing,
            LETTER_SPACING_RANGE,
            d.terminal_letter_spacing,
        ) * 100.0)
            .round()
            / 100.0;
    }
}

impl Settings {
    fn clamp(&mut self) {
        self.fonts.clamp();
        self.scrollback = self.scrollback.min(SCROLLBACK_MAX);
        self.session_logs.keep_days = self.session_logs.keep_days.clamp(1, 365);
    }

    /// Strict check used for values coming from the frontend. Clamps numbers.
    pub fn validate(&mut self) -> Result<()> {
        self.clamp();
        let bad = |f: &str| {
            StoreError::invalid(format!(
                "{f} must be 1 to {MAX_THEME_ID_LEN} characters of a-z, 0-9 and '-'."
            ))
        };
        if !valid_theme_id(&self.theme) {
            return Err(bad("theme"));
        }
        if !valid_theme_id(&self.auto_dark) || self.auto_dark == DEFAULT_THEME {
            return Err(bad("autoDark"));
        }
        if !valid_theme_id(&self.auto_light) || self.auto_light == DEFAULT_THEME {
            return Err(bad("autoLight"));
        }
        if let Some(t) = &self.terminal_theme {
            if !valid_theme_id(t) {
                return Err(bad("terminalTheme"));
            }
        }
        for (field, v) in [
            ("fonts.ui", &self.fonts.ui),
            ("fonts.terminal", &self.fonts.terminal),
        ] {
            if v.as_deref().is_some_and(|f| !valid_font_family(f)) {
                return Err(StoreError::invalid(format!(
                    "{field} must be 1 to {MAX_FONT_FAMILY_LEN} letters, digits, spaces or hyphens."
                )));
            }
        }
        if self.keybindings.len() > MAX_KEYBINDINGS {
            return Err(StoreError::invalid(format!(
                "keybindings: at most {MAX_KEYBINDINGS} entries."
            )));
        }
        for (id, chord) in &self.keybindings {
            if !valid_command_id(id) {
                return Err(StoreError::invalid(
                    "keybindings: a command id is not valid.",
                ));
            }
            if chord.as_deref().is_some_and(|c| !valid_chord(c)) {
                return Err(StoreError::invalid(
                    "keybindings: a key chord is not valid (expected e.g. \"Ctrl+Shift+D\").",
                ));
            }
        }
        if self.folder_styles.len() > MAX_FOLDER_STYLES
            || !self
                .folder_styles
                .iter()
                .all(|(p, s)| normalize_folder(p).is_ok_and(|n| n == *p) && s.is_valid())
        {
            return Err(StoreError::invalid("folderStyles: an entry is not valid."));
        }
        if self.custom_icons.len() > MAX_CUSTOM_ICONS {
            return Err(StoreError::invalid(format!(
                "At most {MAX_CUSTOM_ICONS} icon images can be kept; remove one first."
            )));
        }
        if !self
            .custom_icons
            .iter()
            .all(|(id, i)| valid_style_name(id) && i.is_valid())
        {
            return Err(StoreError::invalid("customIcons: an image is not valid."));
        }
        if self.highlights.rules.len() > MAX_HIGHLIGHT_RULES
            || !self.highlights.rules.iter().all(HighlightRule::is_valid)
        {
            return Err(StoreError::invalid(format!(
                "highlights: words must be 1 to {MAX_HIGHLIGHT_WORD_LEN} characters, at most {MAX_HIGHLIGHT_WORDS} per colour."
            )));
        }
        if self.snippets.len() > MAX_SNIPPETS || !self.snippets.iter().all(Snippet::is_valid) {
            return Err(StoreError::invalid(format!(
                "snippets: each needs a title and a command of at most {MAX_SNIPPET_LEN} characters; at most {MAX_SNIPPETS} snippets."
            )));
        }
        Ok(())
    }

    /// Lenient repair used for values read from disk.
    fn repair(&mut self) {
        self.clamp();
        let d = Settings::default();
        if !valid_theme_id(&self.theme) {
            self.theme = d.theme;
        }
        if !valid_theme_id(&self.auto_dark) || self.auto_dark == DEFAULT_THEME {
            self.auto_dark = d.auto_dark;
        }
        if !valid_theme_id(&self.auto_light) || self.auto_light == DEFAULT_THEME {
            self.auto_light = d.auto_light;
        }
        if self
            .terminal_theme
            .as_deref()
            .is_some_and(|t| !valid_theme_id(t))
        {
            self.terminal_theme = None;
        }
        for f in [&mut self.fonts.ui, &mut self.fonts.terminal] {
            if f.as_deref().is_some_and(|n| !valid_font_family(n)) {
                *f = None;
            }
        }
        self.keybindings
            .retain(|id, chord| valid_command_id(id) && chord.as_deref().is_none_or(valid_chord));
        while self.keybindings.len() > MAX_KEYBINDINGS {
            self.keybindings.pop_last();
        }
        self.folder_styles
            .retain(|p, s| normalize_folder(p).is_ok_and(|n| n == *p) && s.is_valid());
        while self.folder_styles.len() > MAX_FOLDER_STYLES {
            self.folder_styles.pop_last();
        }
        self.custom_icons
            .retain(|id, i| valid_style_name(id) && i.is_valid());
        while self.custom_icons.len() > MAX_CUSTOM_ICONS {
            self.custom_icons.pop_last();
        }
        self.highlights.rules.retain(HighlightRule::is_valid);
        self.highlights.rules.truncate(MAX_HIGHLIGHT_RULES);
        self.snippets.retain(Snippet::is_valid);
        self.snippets.truncate(MAX_SNIPPETS);
    }
}

#[derive(Serialize, Deserialize)]
struct SettingsFile {
    version: u64,
    settings: Settings,
}

fn detect_version(v: &Value) -> Option<u64> {
    match v {
        Value::Object(m) => match m.get("version") {
            Some(ver) => ver.as_u64(),
            None => Some(0),
        },
        _ => None,
    }
}

/// v0 (bare settings object) to v1 (wrapped with a version).
fn migrate_v0_to_v1(v: Value) -> Option<Value> {
    let Value::Object(_) = v else { return None };
    let mut m = Map::new();
    m.insert("version".into(), Value::from(1u64));
    m.insert("settings".into(), v);
    Some(Value::Object(m))
}

/// v1 to v2: the top-level `fontSize` (terminal font size) moves into the
/// new `fonts` object as `terminalSize`; `cursor` and `keybindings` start at
/// their defaults (filled in on deserialisation).
fn migrate_v1_to_v2(v: Value) -> Option<Value> {
    let Value::Object(mut file) = v else {
        return None;
    };
    let settings = file.get_mut("settings")?.as_object_mut()?;
    if let Some(size) = settings.remove("fontSize") {
        if size.is_number() {
            let fonts = settings
                .entry("fonts")
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(f) = fonts {
                f.entry("terminalSize").or_insert(size);
            }
        }
    }
    file.insert("version".into(), Value::from(2u64));
    Some(Value::Object(file))
}

fn load(dir: &Path) -> Result<Settings> {
    let Some(bytes) = fsutil::read_bounded(dir, SETTINGS_FILE, MAX_SETTINGS_FILE_BYTES)? else {
        return Ok(Settings::default());
    };
    let (value, migrated_from) = match fsutil::parse_versioned(&bytes, detect_version, MIGRATIONS) {
        Parsed::Current {
            value,
            migrated_from,
        } => (value, migrated_from),
        Parsed::TooNew(found) => {
            return Err(StoreError::UnsupportedVersion {
                file: SETTINGS_FILE,
                found,
            })
        }
        Parsed::Invalid => return Err(fsutil::corrupt(dir, SETTINGS_FILE, &bytes)),
    };
    let Ok(file) = serde_json::from_value::<SettingsFile>(value) else {
        return Err(fsutil::corrupt(dir, SETTINGS_FILE, &bytes));
    };
    let mut settings = file.settings;
    settings.repair();
    if let Some(from) = migrated_from {
        fsutil::write_backup(dir, SETTINGS_FILE, &format!("v{from}"), &bytes)?;
        persist(dir, &settings)?;
    }
    Ok(settings)
}

fn persist(dir: &Path, settings: &Settings) -> Result<()> {
    let file = SettingsFile {
        version: SETTINGS_VERSION,
        settings: settings.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&file)
        .map_err(|_| StoreError::Internal("could not serialise settings"))?;
    // A file over the read limit could not be opened again.
    if bytes.len() as u64 > MAX_SETTINGS_FILE_BYTES {
        return Err(StoreError::invalid(
            "The settings are too large to save; delete some snippets or icon images.",
        ));
    }
    fsutil::atomic_write(dir, SETTINGS_FILE, &bytes)
}

/// Settings persisted in `settings.json`. Same file guarantees as
/// [`SessionStore`](crate::SessionStore): atomic, user-only, bounded, corrupt
/// files kept and backed up, internal lock for concurrent callers.
pub struct SettingsStore {
    dir: PathBuf,
    state: Mutex<Settings>,
}

impl SettingsStore {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fsutil::ensure_private_dir(&dir)?;
        let settings = load(&dir)?;
        Ok(SettingsStore {
            dir,
            state: Mutex::new(settings),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Settings> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self) -> Settings {
        self.lock().clone()
    }

    /// Validates (clamping numbers), saves and returns the stored settings.
    pub fn set(&self, settings: Settings) -> Result<Settings> {
        let mut s = settings;
        s.validate()?;
        let mut guard = self.lock();
        persist(&self.dir, &s)?;
        *guard = s.clone();
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn defaults_and_json_shape() {
        let d = Settings::default();
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "layout": "classic", "theme": "auto",
                "autoDark": "classic-dark", "autoLight": "classic-light",
                "terminalTheme": null,
                "fonts": { "ui": null, "terminal": null, "uiSize": 13.0, "terminalSize": 14.0,
                           "terminalLineHeight": 1.2, "terminalLetterSpacing": 0.0,
                           "ligatures": false, "boldIsBright": false },
                "cursor": { "style": "bar", "blink": true },
                "scrollback": 10000,
                "copyOnSelect": false, "rightClickPaste": false,
                "keybindings": {},
                "folderStyles": {},
                "customIcons": {},
                "highlights": { "enabled": true, "rules": [
                    { "color": "red", "words": ["error", "errors", "failed", "failure", "fatal", "denied"] },
                    { "color": "yellow", "words": ["warning", "warnings", "warn", "deprecated"] },
                    { "color": "green", "words": ["success", "succeeded", "passed"] }
                ] },
                "snippets": [],
                "restoreTabs": true, "serverStats": true,
                // Both stay off until the user switches them on.
                "sessionLogs": { "enabled": false, "keepDays": 14 },
                "agentControl": { "enabled": false, "ask": true }
            })
        );
        let partial: Settings =
            serde_json::from_str(r#"{"layout":"native","fonts":{"terminalSize":16}}"#).unwrap();
        assert_eq!(partial.layout, Layout::Native);
        assert_eq!(partial.fonts.terminal_size, 16.0);
        assert_eq!(partial.fonts.ui_size, 13.0);
        assert_eq!(partial.cursor, Cursor::default());
    }

    #[test]
    fn missing_file_gives_defaults_then_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path()).unwrap();
        assert_eq!(store.get(), Settings::default());
        assert!(!dir.path().join(SETTINGS_FILE).exists());
        let mut kb = BTreeMap::new();
        kb.insert(
            "pane.splitRight".to_string(),
            Some("Ctrl+Shift+D".to_string()),
        );
        kb.insert("tab.close".to_string(), None);
        let s = Settings {
            layout: Layout::Editor,
            theme: "warm-dark".into(),
            terminal_theme: Some("solarized-dark".into()),
            copy_on_select: true,
            fonts: Fonts {
                ui: Some("Inter".into()),
                terminal: Some("Cascadia Code".into()),
                terminal_line_height: 1.35,
                terminal_letter_spacing: -0.5,
                ligatures: true,
                ..Fonts::default()
            },
            cursor: Cursor {
                style: CursorStyle::Underline,
                blink: false,
            },
            keybindings: kb,
            ..Settings::default()
        };
        store.set(s.clone()).unwrap();
        assert_eq!(SettingsStore::open(dir.path()).unwrap().get(), s);
        let raw: Value =
            serde_json::from_slice(&fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(raw["version"], SETTINGS_VERSION);
        assert_eq!(raw["settings"]["layout"], "editor");
        assert_eq!(raw["settings"]["keybindings"]["tab.close"], Value::Null);
        assert_eq!(raw["settings"]["cursor"]["style"], "underline");
    }

    #[cfg(unix)]
    #[test]
    fn file_is_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path().join("c")).unwrap();
        store.set(Settings::default()).unwrap();
        let m = fs::metadata(dir.path().join("c").join(SETTINGS_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o600);
    }

    #[test]
    fn set_clamps_and_validates() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path()).unwrap();
        let s = Settings {
            scrollback: u32::MAX,
            fonts: Fonts {
                ui_size: 500.0,
                terminal_size: 1.0,
                terminal_line_height: 9.0,
                terminal_letter_spacing: -7.0,
                ..Fonts::default()
            },
            ..Settings::default()
        };
        let out = store.set(s).unwrap();
        assert_eq!(out.scrollback, SCROLLBACK_MAX);
        assert_eq!(out.fonts.ui_size, UI_SIZE_RANGE.1);
        assert_eq!(out.fonts.terminal_size, TERMINAL_SIZE_RANGE.0);
        assert_eq!(out.fonts.terminal_line_height, LINE_HEIGHT_RANGE.1);
        assert_eq!(out.fonts.terminal_letter_spacing, LETTER_SPACING_RANGE.0);
        let s = Settings {
            fonts: Fonts {
                terminal_size: 13.6,
                ..Fonts::default()
            },
            ..Settings::default()
        };
        assert_eq!(store.set(s).unwrap().fonts.terminal_size, 14.0);

        let bad: Vec<fn(&mut Settings)> = vec![
            |s| s.theme = "../evil".into(),
            |s| s.theme = String::new(),
            |s| s.auto_dark = "auto".into(),
            |s| s.auto_light = "A".into(),
            |s| s.terminal_theme = Some("x".repeat(65)),
            |s| s.fonts.ui = Some("Inter; } body { x".into()),
            |s| s.fonts.terminal = Some("'Mono'".into()),
            |s| s.fonts.terminal = Some("x".repeat(MAX_FONT_FAMILY_LEN + 1)),
            |s| s.fonts.ui = Some(" Inter".into()),
            |s| s.fonts.ui = Some(String::new()),
            |s| {
                s.keybindings
                    .insert("bad id!".into(), Some("Ctrl+K".into()));
            },
            |s| {
                s.keybindings
                    .insert("pane.close".into(), Some("Shift+Ctrl+K".into()));
            },
            |s| {
                s.keybindings
                    .insert("pane.close".into(), Some("Ctrl+ArrowLeft".into()));
            },
            |s| {
                for i in 0..=MAX_KEYBINDINGS {
                    s.keybindings.insert(format!("cmd.c{i}"), None);
                }
            },
        ];
        for f in bad {
            let mut s = Settings::default();
            f(&mut s);
            assert_eq!(
                store.set(s).unwrap_err().code(),
                crate::ErrorCode::InvalidInput
            );
        }
        assert!(serde_json::from_str::<Settings>(r#"{"layout":"weird"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"cursor":{"style":"beam"}}"#).is_err());
    }

    #[test]
    fn chords_match_the_frontend_canonical_form() {
        for ok in [
            "Ctrl+Shift+D",
            "Ctrl+Alt+Left",
            "Ctrl+Shift+,",
            "Ctrl+Tab",
            "F5",
            "F24",
            "Meta+K",
            "Ctrl+Alt+Shift+Meta+PageDown",
            "Ctrl+\\",
            "Alt+`",
            "Shift+1",
            "Space",
        ] {
            assert!(valid_chord(ok), "{ok}");
        }
        for bad in [
            "",
            "Ctrl+",
            "+",
            "Ctrl++",
            "ctrl+d",
            "Ctrl+d",
            "Shift+Ctrl+D",
            "Ctrl+Ctrl+D",
            "Ctrl+ArrowLeft",
            "Mod+K",
            "Cmd+K",
            "F0",
            "F25",
            "F05",
            "Ctrl+Shift",
            "Ctrl + D",
            "Ctrl+!",
            "Ctrl+DD",
            &"Ctrl+".repeat(10),
        ] {
            assert!(!valid_chord(bad), "{bad}");
        }
        assert!(valid_command_id("pane.splitRight"));
        assert!(valid_command_id("layout.next"));
        for bad in ["", ".x", "a b", "a/b", "x\n", &"a".repeat(65)] {
            assert!(!valid_command_id(bad), "{bad:?}");
        }
        assert!(valid_font_family("JetBrains Mono"));
        assert!(valid_font_family("Atkinson Hyperlegible Mono"));
        assert!(valid_font_family("Noto Sans CJK-JP"));
        for bad in ["a  b", "a;b", "a\"b", "a,b", "url(x)", "a_b"] {
            assert!(!valid_font_family(bad), "{bad}");
        }
    }

    #[test]
    fn load_repairs_out_of_range_values() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"version":2,"settings":{"fonts":{"uiSize":0,"terminal":"x;y"},"theme":"BAD THEME",
               "terminalTheme":"!","extra":1,
               "keybindings":{"ok.id":"Ctrl+Shift+K","bad id":"Ctrl+K","x.y":"nonsense"}}}"#,
        )
        .unwrap();
        let s = SettingsStore::open(dir.path()).unwrap().get();
        assert_eq!(s.fonts.ui_size, UI_SIZE_RANGE.0);
        assert_eq!(s.fonts.terminal, None);
        assert_eq!(s.theme, DEFAULT_THEME);
        assert_eq!(s.terminal_theme, None);
        assert_eq!(s.keybindings.len(), 1);
        assert_eq!(s.keybindings["ok.id"].as_deref(), Some("Ctrl+Shift+K"));
    }

    #[test]
    fn styles_highlights_and_snippets_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path()).unwrap();
        let snippet = |command: &str| Snippet {
            id: "a1".into(),
            title: "Disk".into(),
            command: command.into(),
            run: false,
        };
        let mut s = Settings::default();
        assert!(!s.session_logs.enabled && !s.agent_control.enabled);
        s.folder_styles.insert(
            "Home/Lab".into(),
            FolderStyle {
                icon: Some("star".into()),
                color: Some("orange".into()),
            },
        );
        s.snippets = vec![snippet("df -h\nfree -m")];
        s.session_logs.keep_days = 0;
        store.set(s.clone()).unwrap();
        let back = SettingsStore::open(dir.path()).unwrap().get();
        assert_eq!(back.folder_styles, s.folder_styles);
        assert_eq!(back.snippets, s.snippets);
        assert_eq!(back.session_logs.keep_days, 1);

        for bad in ["", "ls\x1b[201~", "a\rb"] {
            let mut b = s.clone();
            b.snippets = vec![snippet(bad)];
            assert!(store.set(b).is_err(), "{bad:?}");
        }
        let mut b = s.clone();
        b.highlights.rules[0].words.push("a\nb".into());
        assert!(store.set(b).is_err());
        let mut b = s.clone();
        b.folder_styles
            .insert("../x".into(), FolderStyle::default());
        assert!(store.set(b).is_err());
        // Too big for the file that has to be read back: refused, old file kept.
        let mut b = s;
        b.snippets = vec![snippet(&"\u{1F600}".repeat(MAX_SNIPPET_LEN)); MAX_SNIPPETS];
        b.custom_icons = (0..MAX_CUSTOM_ICONS)
            .map(|i| (format!("img-{i}"), png(MAX_CUSTOM_ICON_LEN - 40)))
            .collect();
        assert!(store.set(b).is_err());
        assert_eq!(
            SettingsStore::open(dir.path())
                .unwrap()
                .get()
                .snippets
                .len(),
            1
        );
    }

    fn png(len: usize) -> CustomIcon {
        CustomIcon {
            name: "logo".into(),
            data: format!("data:image/png;base64,iVBORw0KGgo{}", "A".repeat(len)),
        }
    }

    #[test]
    fn only_small_png_images_are_icons() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::open(dir.path()).unwrap();
        let mut s = Settings {
            layout: Layout::Rail,
            ..Settings::default()
        };
        s.custom_icons.insert("img-1".into(), png(100));
        store.set(s.clone()).unwrap();
        assert_eq!(SettingsStore::open(dir.path()).unwrap().get(), s);

        let data = |d: &str| CustomIcon {
            name: "x".into(),
            data: d.into(),
        };
        for bad in [
            data("https://example.com/a.png"),
            data("data:image/svg+xml;base64,PHN2Zz4="),
            data("data:image/png;base64,PHN2Zz4="),
            data("data:image/png;base64,iVBORw0KGgo\") url(x"),
            png(MAX_CUSTOM_ICON_LEN),
            CustomIcon {
                name: "a\nb".into(),
                ..png(10)
            },
        ] {
            let mut b = s.clone();
            b.custom_icons.insert("img-2".into(), bad.clone());
            assert!(store.set(b.clone()).is_err(), "{:?}", bad.name);
            b.repair();
            assert_eq!(b, s);
        }
        let mut b = s.clone();
        b.custom_icons.insert("../x".into(), png(10));
        assert!(store.set(b).is_err());
        let mut b = s;
        b.custom_icons = (0..=MAX_CUSTOM_ICONS)
            .map(|i| (format!("img-{i}"), png(10)))
            .collect();
        assert!(store.set(b).is_err());
    }

    #[test]
    fn corrupt_and_newer_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(SETTINGS_FILE);
        fs::write(&p, b"[1,2").unwrap();
        let e = SettingsStore::open(dir.path()).err().unwrap();
        assert!(matches!(
            e,
            StoreError::Corrupt {
                backup: Some(_),
                ..
            }
        ));
        assert_eq!(fs::read(&p).unwrap(), b"[1,2");

        fs::write(&p, br#"{"version":2,"settings":{"layout":42}}"#).unwrap();
        assert!(matches!(
            SettingsStore::open(dir.path()),
            Err(StoreError::Corrupt { .. })
        ));

        fs::write(&p, br#"{"version":7,"settings":{}}"#).unwrap();
        assert_eq!(
            SettingsStore::open(dir.path()).err().unwrap().code(),
            crate::ErrorCode::Unsupported
        );
    }

    fn has_backup(dir: &Path, tag: &str) -> bool {
        fs::read_dir(dir).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("settings.json.{tag}-"))
        })
    }

    #[test]
    fn migrates_v0_bare_object() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"layout":"native","fontSize":15}"#,
        )
        .unwrap();
        let s = SettingsStore::open(dir.path()).unwrap().get();
        assert_eq!(s.layout, Layout::Native);
        assert_eq!(s.fonts.terminal_size, 15.0);
        let raw: Value =
            serde_json::from_slice(&fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(raw["version"], SETTINGS_VERSION);
        assert!(raw["settings"].get("fontSize").is_none());
        assert!(has_backup(dir.path(), "v0"));
    }

    #[test]
    fn migrates_v1_font_size_into_fonts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"version":1,"settings":{"layout":"editor","theme":"warm-dark","fontSize":40,
               "scrollback":5000,"copyOnSelect":true}}"#,
        )
        .unwrap();
        let s = SettingsStore::open(dir.path()).unwrap().get();
        assert_eq!(s.layout, Layout::Editor);
        assert_eq!(s.theme, "warm-dark");
        assert_eq!(s.scrollback, 5000);
        assert!(s.copy_on_select);
        // Old range was 6..=72; the new terminal range is 8..=32.
        assert_eq!(s.fonts.terminal_size, TERMINAL_SIZE_RANGE.1);
        assert_eq!(s.fonts.ui_size, 13.0);
        assert_eq!(s.cursor, Cursor::default());
        assert!(s.keybindings.is_empty());
        let raw: Value =
            serde_json::from_slice(&fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(raw["version"], 2);
        assert!(raw["settings"].get("fontSize").is_none());
        assert_eq!(raw["settings"]["fonts"]["terminalSize"], 32.0);
        assert!(has_backup(dir.path(), "v1"));
        // Reopening does not migrate again.
        assert_eq!(SettingsStore::open(dir.path()).unwrap().get(), s);

        // A v1 file with a non-numeric fontSize just drops it.
        fs::write(
            dir.path().join(SETTINGS_FILE),
            r#"{"version":1,"settings":{"fontSize":"big"}}"#,
        )
        .unwrap();
        let s = SettingsStore::open(dir.path()).unwrap().get();
        assert_eq!(s.fonts, Fonts::default());
    }
}
