//! Single source of truth for application settings.
//!
//! All settings live in the `singletons['settings']` JSON document, shared with the
//! Electron version. This module is the only code that reads or writes that document
//! (`scripts/check-architecture.ps1` enforces it). Each setting has one canonical key,
//! optional legacy aliases, one default and one valid range, all defined here.
//!
//! Defaults and ranges follow the Electron `SettingsStore` unless a row in
//! `docs/parity/ipc.md` records a deliberate difference.
use lc_protocol::appearance::{MONO_FONT, UI_FONT, clamp_ui_scale, normalize_font_family};
use lc_protocol::terminal_highlight::{self, TerminalHighlightRule};
use lc_protocol::workspace_layout::WorkspaceDockLayout;
use lc_protocol::{LcError, LcResult};
use lc_store::AppDatabase;
use serde_json::{Map, Value, json};
use std::sync::Mutex;

/// What to do when a download target already exists locally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConflictStrategy {
    /// Prompt the user (Rust addition; Electron falls back to `Rename` when it reads this).
    #[default]
    Ask,
    Overwrite,
    Skip,
    Rename,
}

impl ConflictStrategy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Overwrite => "overwrite",
            Self::Skip => "skip",
            Self::Rename => "rename",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ask" => Some(Self::Ask),
            "overwrite" => Some(Self::Overwrite),
            "skip" => Some(Self::Skip),
            "rename" => Some(Self::Rename),
            _ => None,
        }
    }
}

pub const TERMINAL_FONT_SIZE_RANGE: (f32, f32) = (10.0, 24.0);
pub const LINE_SPACING_OPTIONS: [u16; 3] = [140, 160, 180];
/// Electron accepts exactly these page sizes and falls back to 100.
pub const DB_PAGE_SIZE_OPTIONS: [u32; 4] = [50, 100, 200, 500];
pub const DB_MAX_ROWS_RANGE: (u32, u32) = (1, 100_000);
pub const DB_QUERY_TIMEOUT_SECS_RANGE: (u32, u32) = (1, 600);
pub const DIR_TRANSFER_CONCURRENCY_RANGE: (u8, u8) = (1, 8);
pub const MONITOR_INTERVAL_MS_RANGE: (u32, u32) = (2_000, 30_000);
pub const AUTO_RECONNECT_MAX_RETRIES_RANGE: (u8, u8) = (0, 20);
/// Electron `PASTE_CONFIRM_MAX_CHARS_OPTIONS`; other values fall back to 400.
pub const PASTE_CONFIRM_MAX_CHARS_OPTIONS: [u32; 5] = [100, 200, 400, 800, 1600];

/// Canonical JSON keys. Aliases listed next to a key are read as fallbacks and also
/// written, so builds that only know the alias keep working.
mod keys {
    pub const THEME: &str = "theme";
    pub const TERMINAL_FONT_SIZE: &str = "terminalFontSize";
    pub const TERMINAL_FONT_FAMILY: &str = "terminalFontFamily";
    pub const UI_FONT_FAMILY: &str = "uiFontFamily";
    pub const UI_SCALE: &str = "uiScale";
    pub const LINE_SPACING: &str = "gpuiLineSpacing";
    pub const COMPACT_CONNECTIONS: &str = "gpuiCompactConnections";
    pub const KEEPALIVE_SECS: &str = "keepaliveInterval";
    pub const DOWNLOAD_PATH: &str = "downloadPath";
    pub const WORKSPACE_LAYOUT: &str = "gpuiWorkspaceLayout";
    pub const TITLEBAR_RESOURCES: &str = "titlebarResourcesVisible";
    pub const TITLEBAR_SHORTCUTS: &str = "titlebarShortcutsVisible";
    pub const DB_PAGE_SIZE: &str = "dbPageSize";
    pub const DB_MAX_ROWS: &str = "dbDefaultMaxRows";
    pub const DB_QUERY_TIMEOUT: &str = "dbDefaultQueryTimeoutSec";
    pub const DB_QUERY_TIMEOUT_ALIASES: &[&str] = &["dbDefaultTimeoutSec"];
    pub const DB_CONFIRM_DANGEROUS: &str = "dbConfirmDangerousSql";
    pub const CONFLICT_STRATEGY: &str = "downloadConflictStrategy";
    pub const CONFLICT_STRATEGY_ALIASES: &[&str] = &["sftpConflictStrategy"];
    pub const DIR_CONCURRENCY: &str = "dirTransferConcurrency";
    pub const DIR_CONCURRENCY_ALIASES: &[&str] = &["sftpDirConcurrency"];
    pub const AUTO_RECONNECT: &str = "autoReconnectEnabled";
    pub const AUTO_RECONNECT_ALIASES: &[&str] = &["autoReconnect"];
    pub const AUTO_RECONNECT_MAX_RETRIES: &str = "autoReconnectMaxRetries";
    pub const MONITOR_ENABLED: &str = "monitorEnabled";
    pub const MONITOR_INTERVAL_MS: &str = "monitorIntervalMs";
    pub const X11_AUTO_START: &str = "x11AutoStartEnabled";
    pub const X11_AUTO_START_ALIASES: &[&str] = &["x11AutoStart"];
    pub const X11_SERVER_PATH: &str = "x11ServerPath";
    pub const X11_SERVER_PATH_ALIASES: &[&str] = &["x11ExecutablePath"];
    pub const COMMAND_SNIPPETS: &str = "commandSnippets";
    pub const PASTE_CONFIRM: &str = "terminalPasteConfirmEnabled";
    pub const AUTO_UPDATE_CHECK: &str = "autoUpdateEnabled";
    pub const SKIPPED_UPDATE_VERSION: &str = "skippedUpdateVersion";
    pub const PASTE_CONFIRM_MAX_CHARS: &str = "terminalPasteConfirmMaxChars";
    pub const HIGHLIGHT_ENABLED: &str = "terminalHighlightEnabled";
    pub const HIGHLIGHT_RULES: &str = "terminalHighlightRules";
    pub const COMMAND_SUGGEST: &str = "terminalCommandSuggestEnabled";
    pub const HISTORY_EXCLUDE: &str = "terminalCommandHistoryExcludePatterns";
}

/// Standalone snippet singleton written by earlier Rust builds; read as a fallback.
const LEGACY_SNIPPETS_SINGLETON: &str = "command-snippets";

/// A flat bag of independent user preferences; the toggles are not a state machine.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct AppPreferences {
    pub theme: String,
    pub terminal_font_size: f32,
    pub terminal_font_family: String,
    pub ui_font_family: String,
    pub ui_scale: f32,
    pub line_spacing: u16,
    pub compact_connections: bool,
    pub keepalive_secs: u32,
    pub download_dir: String,
    pub workspace_layout: WorkspaceDockLayout,
    pub titlebar_resources_visible: bool,
    pub titlebar_shortcuts_visible: bool,
    pub db_page_size: u32,
    pub db_max_rows: u32,
    pub db_timeout_secs: u32,
    pub db_confirm_dangerous_sql: bool,
    pub sftp_conflict_strategy: ConflictStrategy,
    pub sftp_concurrency: u8,
    pub auto_reconnect: bool,
    pub auto_reconnect_max_retries: u8,
    pub monitor_enabled: bool,
    pub monitor_interval_ms: u32,
    pub x11_auto_start: bool,
    pub x11_executable_path: String,
    /// Confirm multi-line or long pastes into a terminal.
    pub terminal_paste_confirm: bool,
    /// Single-line pastes longer than this are confirmed too.
    pub terminal_paste_confirm_max_chars: u32,
    /// Check GitHub for a newer release at startup (Electron default off).
    pub auto_update_check: bool,
    /// Release the user chose to skip; startup checks stay quiet about it.
    pub skipped_update_version: String,
    /// Keyword highlighting of terminal output (Electron default on).
    pub terminal_highlight_enabled: bool,
    pub terminal_highlight_rules: Vec<TerminalHighlightRule>,
    /// Suggest commands from shell history and flags while typing (Electron default off).
    pub terminal_command_suggest: bool,
    /// Globs of commands never stored in shell history.
    pub history_exclude_patterns: Vec<String>,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
            terminal_font_size: 13.5,
            terminal_font_family: MONO_FONT.to_owned(),
            ui_font_family: UI_FONT.to_owned(),
            ui_scale: 1.0,
            line_spacing: 160,
            compact_connections: false,
            keepalive_secs: 30,
            download_dir: String::new(),
            workspace_layout: WorkspaceDockLayout::default(),
            titlebar_resources_visible: true,
            titlebar_shortcuts_visible: true,
            db_page_size: 100,
            db_max_rows: 1000,
            db_timeout_secs: 120,
            db_confirm_dangerous_sql: true,
            sftp_conflict_strategy: ConflictStrategy::Ask,
            sftp_concurrency: 3,
            auto_reconnect: true,
            auto_reconnect_max_retries: 5,
            monitor_enabled: true,
            monitor_interval_ms: 5_000,
            x11_auto_start: true,
            x11_executable_path: String::new(),
            terminal_paste_confirm: true,
            terminal_paste_confirm_max_chars: 400,
            auto_update_check: false,
            skipped_update_version: String::new(),
            terminal_highlight_enabled: true,
            terminal_highlight_rules: terminal_highlight::default_rules(),
            terminal_command_suggest: false,
            history_exclude_patterns: Vec::new(),
        }
    }
}

fn get<'a>(v: &'a Value, key: &str, aliases: &[&str]) -> Option<&'a Value> {
    v.get(key)
        .or_else(|| aliases.iter().find_map(|alias| v.get(*alias)))
}

/// Reads a finite number and rounds it, like Electron's `Math.round`.
#[allow(clippy::cast_possible_truncation)]
fn get_rounded(v: &Value, key: &str, aliases: &[&str]) -> Option<i64> {
    get(v, key, aliases)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|n| n.round() as i64)
}

fn clamp_to<T: TryFrom<i64> + Copy>(n: i64, (min, max): (T, T)) -> T
where
    i64: From<T>,
{
    let clamped = n.clamp(i64::from(min), i64::from(max));
    T::try_from(clamped).unwrap_or(min)
}

impl AppPreferences {
    /// Parses the settings document. Missing or invalid values fall back to their
    /// default; out-of-range numbers are clamped into range.
    // One flat block per setting reads better than splitting the table across helpers.
    #[allow(clippy::too_many_lines)]
    pub fn from_json(v: &Value) -> Self {
        let mut p = Self::default();
        if let Some(s) = v.get(keys::THEME).and_then(Value::as_str) {
            s.clone_into(&mut p.theme);
        }
        if let Some(n) = v
            .get(keys::TERMINAL_FONT_SIZE)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
        {
            #[allow(clippy::cast_possible_truncation)]
            let size = n as f32;
            p.terminal_font_size =
                size.clamp(TERMINAL_FONT_SIZE_RANGE.0, TERMINAL_FONT_SIZE_RANGE.1);
        }
        if let Some(f) = v
            .get(keys::TERMINAL_FONT_FAMILY)
            .and_then(Value::as_str)
            .and_then(normalize_font_family)
        {
            p.terminal_font_family = f;
        }
        if let Some(f) = v
            .get(keys::UI_FONT_FAMILY)
            .and_then(Value::as_str)
            .and_then(normalize_font_family)
        {
            p.ui_font_family = f;
        }
        if let Some(n) = v.get(keys::UI_SCALE).and_then(Value::as_f64) {
            #[allow(clippy::cast_possible_truncation)]
            let scale = n as f32;
            p.ui_scale = clamp_ui_scale(scale);
        }
        if let Some(n) = get_rounded(v, keys::LINE_SPACING, &[])
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| LINE_SPACING_OPTIONS.contains(n))
        {
            p.line_spacing = n;
        }
        if let Some(b) = v.get(keys::COMPACT_CONNECTIONS).and_then(Value::as_bool) {
            p.compact_connections = b;
        }
        if let Some(n) =
            get_rounded(v, keys::KEEPALIVE_SECS, &[]).and_then(|n| u32::try_from(n).ok())
        {
            p.keepalive_secs = n;
        }
        if let Some(s) = v.get(keys::DOWNLOAD_PATH).and_then(Value::as_str) {
            s.clone_into(&mut p.download_dir);
        }
        if let Some(layout) = v.get(keys::WORKSPACE_LAYOUT) {
            p.workspace_layout = WorkspaceDockLayout::from_json(layout);
        }
        if let Some(b) = v.get(keys::TITLEBAR_RESOURCES).and_then(Value::as_bool) {
            p.titlebar_resources_visible = b;
        }
        if let Some(b) = v.get(keys::TITLEBAR_SHORTCUTS).and_then(Value::as_bool) {
            p.titlebar_shortcuts_visible = b;
        }
        if let Some(n) = get_rounded(v, keys::DB_PAGE_SIZE, &[])
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| DB_PAGE_SIZE_OPTIONS.contains(n))
        {
            p.db_page_size = n;
        }
        if let Some(n) = get_rounded(v, keys::DB_MAX_ROWS, &[]) {
            p.db_max_rows = clamp_to(n, DB_MAX_ROWS_RANGE);
        }
        if let Some(n) = get_rounded(v, keys::DB_QUERY_TIMEOUT, keys::DB_QUERY_TIMEOUT_ALIASES) {
            p.db_timeout_secs = clamp_to(n, DB_QUERY_TIMEOUT_SECS_RANGE);
        }
        if let Some(b) = v.get(keys::DB_CONFIRM_DANGEROUS).and_then(Value::as_bool) {
            p.db_confirm_dangerous_sql = b;
        }
        if let Some(s) = get(v, keys::CONFLICT_STRATEGY, keys::CONFLICT_STRATEGY_ALIASES)
            .and_then(Value::as_str)
            .and_then(ConflictStrategy::parse)
        {
            p.sftp_conflict_strategy = s;
        }
        if let Some(n) = get_rounded(v, keys::DIR_CONCURRENCY, keys::DIR_CONCURRENCY_ALIASES) {
            p.sftp_concurrency = clamp_to(n, DIR_TRANSFER_CONCURRENCY_RANGE);
        }
        if let Some(b) =
            get(v, keys::AUTO_RECONNECT, keys::AUTO_RECONNECT_ALIASES).and_then(Value::as_bool)
        {
            p.auto_reconnect = b;
        }
        // Electron: negative or non-numeric -> default; otherwise capped at the maximum.
        if let Some(n) = get_rounded(v, keys::AUTO_RECONNECT_MAX_RETRIES, &[]).filter(|n| *n >= 0) {
            p.auto_reconnect_max_retries = clamp_to(n, AUTO_RECONNECT_MAX_RETRIES_RANGE);
        }
        if let Some(b) = v.get(keys::MONITOR_ENABLED).and_then(Value::as_bool) {
            p.monitor_enabled = b;
        }
        // Electron: below the minimum -> default; above the maximum -> maximum.
        if let Some(n) = get_rounded(v, keys::MONITOR_INTERVAL_MS, &[])
            .filter(|n| *n >= i64::from(MONITOR_INTERVAL_MS_RANGE.0))
        {
            p.monitor_interval_ms = clamp_to(n, MONITOR_INTERVAL_MS_RANGE);
        }
        if let Some(b) =
            get(v, keys::X11_AUTO_START, keys::X11_AUTO_START_ALIASES).and_then(Value::as_bool)
        {
            p.x11_auto_start = b;
        }
        if let Some(s) =
            get(v, keys::X11_SERVER_PATH, keys::X11_SERVER_PATH_ALIASES).and_then(Value::as_str)
        {
            s.trim().clone_into(&mut p.x11_executable_path);
        }
        if let Some(b) = v.get(keys::PASTE_CONFIRM).and_then(Value::as_bool) {
            p.terminal_paste_confirm = b;
        }
        if let Some(n) = get_rounded(v, keys::PASTE_CONFIRM_MAX_CHARS, &[])
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| PASTE_CONFIRM_MAX_CHARS_OPTIONS.contains(n))
        {
            p.terminal_paste_confirm_max_chars = n;
        }
        if let Some(b) = v.get(keys::AUTO_UPDATE_CHECK).and_then(Value::as_bool) {
            p.auto_update_check = b;
        }
        if let Some(s) = v.get(keys::SKIPPED_UPDATE_VERSION).and_then(Value::as_str) {
            s.trim()
                .trim_start_matches('v')
                .clone_into(&mut p.skipped_update_version);
        }
        if let Some(b) = v.get(keys::HIGHLIGHT_ENABLED).and_then(Value::as_bool) {
            p.terminal_highlight_enabled = b;
        }
        if let Some(raw) = v.get(keys::HIGHLIGHT_RULES) {
            p.terminal_highlight_rules = terminal_highlight::sanitize_rules(raw);
        }
        if let Some(b) = v.get(keys::COMMAND_SUGGEST).and_then(Value::as_bool) {
            p.terminal_command_suggest = b;
        }
        if let Some(raw) = v.get(keys::HISTORY_EXCLUDE) {
            p.history_exclude_patterns = crate::shell_history::normalize_exclude_patterns(raw);
        }
        p
    }

    /// Writes these settings into the document, leaving unrelated keys (AI config,
    /// Electron-only settings, snippets) untouched.
    #[allow(clippy::too_many_lines)]
    pub fn write_json(&self, obj: &mut Map<String, Value>) {
        let mut put = |key: &str, aliases: &[&str], value: Value| {
            for alias in aliases {
                obj.insert((*alias).to_owned(), value.clone());
            }
            obj.insert(key.to_owned(), value);
        };
        put(keys::THEME, &[], json!(self.theme));
        put(
            keys::TERMINAL_FONT_SIZE,
            &[],
            json!(f64::from(self.terminal_font_size)),
        );
        put(
            keys::TERMINAL_FONT_FAMILY,
            &[],
            json!(self.terminal_font_family),
        );
        put(keys::UI_FONT_FAMILY, &[], json!(self.ui_font_family));
        put(
            keys::UI_SCALE,
            &[],
            json!(f64::from(clamp_ui_scale(self.ui_scale))),
        );
        put(keys::LINE_SPACING, &[], json!(self.line_spacing));
        put(
            keys::COMPACT_CONNECTIONS,
            &[],
            json!(self.compact_connections),
        );
        put(keys::KEEPALIVE_SECS, &[], json!(self.keepalive_secs));
        put(keys::DOWNLOAD_PATH, &[], json!(self.download_dir));
        put(keys::WORKSPACE_LAYOUT, &[], self.workspace_layout.to_json());
        put(
            keys::TITLEBAR_RESOURCES,
            &[],
            json!(self.titlebar_resources_visible),
        );
        put(
            keys::TITLEBAR_SHORTCUTS,
            &[],
            json!(self.titlebar_shortcuts_visible),
        );
        put(keys::DB_PAGE_SIZE, &[], json!(self.db_page_size));
        put(keys::DB_MAX_ROWS, &[], json!(self.db_max_rows));
        put(
            keys::DB_QUERY_TIMEOUT,
            keys::DB_QUERY_TIMEOUT_ALIASES,
            json!(self.db_timeout_secs),
        );
        put(
            keys::DB_CONFIRM_DANGEROUS,
            &[],
            json!(self.db_confirm_dangerous_sql),
        );
        put(
            keys::CONFLICT_STRATEGY,
            keys::CONFLICT_STRATEGY_ALIASES,
            json!(self.sftp_conflict_strategy.as_str()),
        );
        put(
            keys::DIR_CONCURRENCY,
            keys::DIR_CONCURRENCY_ALIASES,
            json!(self.sftp_concurrency),
        );
        put(
            keys::AUTO_RECONNECT,
            keys::AUTO_RECONNECT_ALIASES,
            json!(self.auto_reconnect),
        );
        put(
            keys::AUTO_RECONNECT_MAX_RETRIES,
            &[],
            json!(self.auto_reconnect_max_retries),
        );
        put(keys::MONITOR_ENABLED, &[], json!(self.monitor_enabled));
        put(
            keys::MONITOR_INTERVAL_MS,
            &[],
            json!(self.monitor_interval_ms),
        );
        put(
            keys::X11_AUTO_START,
            keys::X11_AUTO_START_ALIASES,
            json!(self.x11_auto_start),
        );
        put(
            keys::X11_SERVER_PATH,
            keys::X11_SERVER_PATH_ALIASES,
            json!(self.x11_executable_path.trim()),
        );
        put(keys::PASTE_CONFIRM, &[], json!(self.terminal_paste_confirm));
        put(
            keys::PASTE_CONFIRM_MAX_CHARS,
            &[],
            json!(self.terminal_paste_confirm_max_chars),
        );
        put(keys::AUTO_UPDATE_CHECK, &[], json!(self.auto_update_check));
        put(
            keys::SKIPPED_UPDATE_VERSION,
            &[],
            json!(self.skipped_update_version),
        );
        put(
            keys::HIGHLIGHT_ENABLED,
            &[],
            json!(self.terminal_highlight_enabled),
        );
        put(
            keys::HIGHLIGHT_RULES,
            &[],
            serde_json::to_value(&self.terminal_highlight_rules).unwrap_or_else(|_| json!([])),
        );
        put(
            keys::COMMAND_SUGGEST,
            &[],
            json!(self.terminal_command_suggest),
        );
        put(
            keys::HISTORY_EXCLUDE,
            &[],
            json!(self.history_exclude_patterns),
        );
    }
}

// --- Raw document access. Only this module touches `Singletons::SETTINGS`. ---

/// Returns the settings document, or an empty object when it is missing or not an object.
pub(crate) fn read_doc(db: &AppDatabase) -> Value {
    db.get_singleton::<Value>(lc_store::Singletons::SETTINGS)
        .ok()
        .flatten()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub(crate) fn write_doc(db: &AppDatabase, doc: &Value) -> LcResult<()> {
    db.set_singleton(lc_store::Singletons::SETTINGS, doc)
}

/// Read-modify-write of the settings document under one database lock.
pub(crate) fn update_doc<R>(
    db: &Mutex<AppDatabase>,
    f: impl FnOnce(&AppDatabase, &mut Map<String, Value>) -> R,
) -> LcResult<R> {
    let db = db
        .lock()
        .map_err(|_| LcError::Internal("db lock poisoned".to_owned()))?;
    let mut doc = read_doc(&db);
    let Some(obj) = doc.as_object_mut() else {
        return Err(LcError::Internal(
            "settings document is not an object".to_owned(),
        ));
    };
    let out = f(&db, obj);
    write_doc(&db, &doc)?;
    Ok(out)
}

pub(crate) fn load(db: &Mutex<AppDatabase>) -> AppPreferences {
    if let Ok(db) = db.lock() {
        AppPreferences::from_json(&read_doc(&db))
    } else {
        tracing::error!("settings: db lock poisoned, using defaults");
        AppPreferences::default()
    }
}

pub(crate) fn save(db: &Mutex<AppDatabase>, prefs: &AppPreferences) -> LcResult<()> {
    update_doc(db, |_, obj| prefs.write_json(obj))
}

// --- Command snippets (stored in `settings.commandSnippets`, like Electron) ---

/// A command snippet as edited in the UI. Fields the Rust UI does not edit yet
/// (group, pinned, sortOrder, sendMode, hotkey, usage stats) are preserved on save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSnippet {
    pub id: String,
    pub name: String,
    pub command: String,
}

fn default_snippets() -> Vec<CommandSnippet> {
    [
        ("preset-1", "查看磁盘空间", "df -h"),
        ("preset-2", "查看内存使用", "free -h"),
        ("preset-3", "查看监听端口", "ss -tulpn"),
    ]
    .into_iter()
    .map(|(id, name, command)| CommandSnippet {
        id: id.to_owned(),
        name: name.to_owned(),
        command: command.to_owned(),
    })
    .collect()
}

fn parse_snippets(arr: &[Value]) -> Vec<CommandSnippet> {
    arr.iter()
        .filter_map(|v| {
            Some(CommandSnippet {
                id: v.get("id").and_then(Value::as_str)?.to_owned(),
                name: v
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                command: v.get("command").and_then(Value::as_str)?.to_owned(),
            })
        })
        .collect()
}

pub(crate) fn load_snippets(db: &Mutex<AppDatabase>) -> Vec<CommandSnippet> {
    let Ok(db) = db.lock() else {
        tracing::error!("snippets: db lock poisoned");
        return default_snippets();
    };
    if let Some(arr) = read_doc(&db)
        .get(keys::COMMAND_SNIPPETS)
        .and_then(Value::as_array)
    {
        return parse_snippets(arr);
    }
    if let Some(arr) = db
        .get_singleton::<Value>(LEGACY_SNIPPETS_SINGLETON)
        .ok()
        .flatten()
        .as_ref()
        .and_then(Value::as_array)
    {
        return parse_snippets(arr);
    }
    default_snippets()
}

/// Merges edited snippets into the stored records by id: keeps fields the UI does
/// not know about, stamps `createdAt` on new records and `updatedAt` on changed ones.
fn merge_snippets(existing: &[Value], items: &[CommandSnippet], now_ms: i64) -> Vec<Value> {
    items
        .iter()
        .map(|item| {
            let previous = existing
                .iter()
                .find(|v| v.get("id").and_then(Value::as_str) == Some(item.id.as_str()))
                .and_then(Value::as_object);
            let mut record = previous.cloned().unwrap_or_default();
            let changed = previous.is_none_or(|p| {
                p.get("name").and_then(Value::as_str) != Some(item.name.as_str())
                    || p.get("command").and_then(Value::as_str) != Some(item.command.as_str())
            });
            record.insert("id".to_owned(), json!(item.id));
            record.insert("name".to_owned(), json!(item.name));
            record.insert("command".to_owned(), json!(item.command));
            if !record.get("createdAt").is_some_and(Value::is_number) {
                record.insert("createdAt".to_owned(), json!(now_ms));
            }
            if changed || !record.get("updatedAt").is_some_and(Value::is_number) {
                record.insert("updatedAt".to_owned(), json!(now_ms));
            }
            Value::Object(record)
        })
        .collect()
}

pub(crate) fn save_snippets(db: &Mutex<AppDatabase>, items: &[CommandSnippet]) -> LcResult<()> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or_default();
    update_doc(db, |db, obj| {
        let existing = obj
            .get(keys::COMMAND_SNIPPETS)
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| {
                db.get_singleton::<Value>(LEGACY_SNIPPETS_SINGLETON)
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_array().cloned())
            })
            .unwrap_or_default();
        let merged = merge_snippets(&existing, items, now_ms);
        obj.insert(keys::COMMAND_SNIPPETS.to_owned(), Value::Array(merged));
    })
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn highlight_settings_default_on_and_round_trip() {
        let p = AppPreferences::from_json(&json!({}));
        assert!(p.terminal_highlight_enabled);
        assert_eq!(p.terminal_highlight_rules.len(), 5);
        let mut q = p.clone();
        q.terminal_highlight_enabled = false;
        q.terminal_highlight_rules[0].enabled = false;
        let mut obj = Map::new();
        q.write_json(&mut obj);
        assert_eq!(obj["terminalHighlightRules"][0]["isRegex"], true);
        let back = AppPreferences::from_json(&Value::Object(obj));
        assert!(!back.terminal_highlight_enabled);
        assert!(!back.terminal_highlight_rules[0].enabled);
        // An empty array from Electron means "no rules", not "defaults".
        let none = AppPreferences::from_json(&json!({ "terminalHighlightRules": [] }));
        assert_eq!(none.terminal_highlight_rules.len(), 0);
    }
    #[test]
    fn empty_document_yields_defaults_matching_electron() {
        let p = AppPreferences::from_json(&json!({}));
        assert_eq!(p.db_timeout_secs, 120);
        assert_eq!(p.db_max_rows, 1000);
        assert_eq!(p.db_page_size, 100);
        assert_eq!(p.monitor_interval_ms, 5_000);
        assert_eq!(p.auto_reconnect_max_retries, 5);
        assert_eq!(p.sftp_concurrency, 3);
        assert_eq!(p.sftp_conflict_strategy, ConflictStrategy::Ask);
        assert!(p.auto_reconnect && p.monitor_enabled && p.x11_auto_start);
        assert!(p.terminal_paste_confirm);
        assert_eq!(p.terminal_paste_confirm_max_chars, 400);
        let custom = AppPreferences::from_json(&json!({
            "terminalPasteConfirmEnabled": false,
            "terminalPasteConfirmMaxChars": 1600,
        }));
        assert!(!custom.terminal_paste_confirm);
        assert_eq!(custom.terminal_paste_confirm_max_chars, 1600);
        let bad = AppPreferences::from_json(&json!({ "terminalPasteConfirmMaxChars": 123 }));
        assert_eq!(bad.terminal_paste_confirm_max_chars, 400);
    }

    #[test]
    fn electron_values_inside_electron_ranges_are_kept() {
        let p = AppPreferences::from_json(&json!({
            "dbDefaultQueryTimeoutSec": 600,
            "dbDefaultMaxRows": 100_000,
            "dbPageSize": 500,
            "monitorIntervalMs": 30_000,
            "autoReconnectMaxRetries": 0,
            "dirTransferConcurrency": 8,
            "downloadConflictStrategy": "skip",
        }));
        assert_eq!(p.db_timeout_secs, 600);
        assert_eq!(p.db_max_rows, 100_000);
        assert_eq!(p.db_page_size, 500);
        assert_eq!(p.monitor_interval_ms, 30_000);
        assert_eq!(p.auto_reconnect_max_retries, 0);
        assert_eq!(p.sftp_concurrency, 8);
        assert_eq!(p.sftp_conflict_strategy, ConflictStrategy::Skip);
    }

    #[test]
    fn out_of_range_and_invalid_values_follow_electron_rules() {
        let p = AppPreferences::from_json(&json!({
            "dbDefaultQueryTimeoutSec": 9999,
            "dbDefaultMaxRows": 0,
            "dbPageSize": 37,
            "monitorIntervalMs": 500,
            "autoReconnectMaxRetries": -1,
            "dirTransferConcurrency": 64,
            "downloadConflictStrategy": "bogus",
            "terminalFontSize": 99,
        }));
        assert_eq!(p.db_timeout_secs, 600);
        assert_eq!(p.db_max_rows, 1);
        assert_eq!(p.db_page_size, 100, "unknown page size falls back to 100");
        assert_eq!(
            p.monitor_interval_ms, 5_000,
            "below minimum falls back to default"
        );
        assert_eq!(
            p.auto_reconnect_max_retries, 5,
            "negative falls back to default"
        );
        assert_eq!(p.sftp_concurrency, 8);
        assert_eq!(p.sftp_conflict_strategy, ConflictStrategy::Ask);
        assert!((p.terminal_font_size - 24.0).abs() < f32::EPSILON);

        let capped = AppPreferences::from_json(&json!({
            "monitorIntervalMs": 90_000,
            "autoReconnectMaxRetries": 50,
        }));
        assert_eq!(capped.monitor_interval_ms, 30_000);
        assert_eq!(capped.auto_reconnect_max_retries, 20);
    }

    #[test]
    fn legacy_aliases_are_read_when_canonical_key_is_missing() {
        let p = AppPreferences::from_json(&json!({
            "dbDefaultTimeoutSec": 45,
            "sftpConflictStrategy": "rename",
            "sftpDirConcurrency": 2,
            "autoReconnect": false,
            "x11AutoStart": false,
            "x11ExecutablePath": "  C:\\vcxsrv.exe ",
        }));
        assert_eq!(p.db_timeout_secs, 45);
        assert_eq!(p.sftp_conflict_strategy, ConflictStrategy::Rename);
        assert_eq!(p.sftp_concurrency, 2);
        assert!(!p.auto_reconnect);
        assert!(!p.x11_auto_start);
        assert_eq!(p.x11_executable_path, "C:\\vcxsrv.exe");
    }

    #[test]
    fn write_then_read_round_trips_and_keeps_unrelated_keys() {
        let p = AppPreferences {
            db_timeout_secs: 300,
            monitor_interval_ms: 10_000,
            auto_reconnect_max_retries: 7,
            sftp_conflict_strategy: ConflictStrategy::Overwrite,
            ..AppPreferences::default()
        };
        let mut doc = json!({ "ai": { "activeModel": "m" }, "locale": "zh-CN" });
        let obj = doc.as_object_mut().expect("object");
        p.write_json(obj);
        assert_eq!(doc["ai"]["activeModel"], "m");
        assert_eq!(doc["locale"], "zh-CN");
        assert_eq!(doc["sftpConflictStrategy"], "overwrite");
        let back = AppPreferences::from_json(&doc);
        assert_eq!(back.db_timeout_secs, 300);
        assert_eq!(back.monitor_interval_ms, 10_000);
        assert_eq!(back.auto_reconnect_max_retries, 7);
        assert_eq!(back.sftp_conflict_strategy, ConflictStrategy::Overwrite);
    }

    #[test]
    fn snippet_merge_preserves_electron_fields_and_stamps_times() {
        let existing = vec![json!({
            "id": "a", "name": "old", "command": "ls", "group": "ops",
            "pinned": true, "hotkey": "Ctrl+1", "createdAt": 1, "updatedAt": 2
        })];
        let items = vec![
            CommandSnippet {
                id: "a".into(),
                name: "old".into(),
                command: "ls".into(),
            },
            CommandSnippet {
                id: "b".into(),
                name: "new".into(),
                command: "pwd".into(),
            },
        ];
        let merged = merge_snippets(&existing, &items, 99);
        assert_eq!(merged[0]["group"], "ops");
        assert_eq!(merged[0]["pinned"], true);
        assert_eq!(merged[0]["hotkey"], "Ctrl+1");
        assert_eq!(
            merged[0]["updatedAt"], 2,
            "unchanged snippet keeps updatedAt"
        );
        assert_eq!(merged[1]["createdAt"], 99);
        assert_eq!(merged[1]["updatedAt"], 99);

        let renamed = vec![CommandSnippet {
            id: "a".into(),
            name: "new name".into(),
            command: "ls".into(),
        }];
        let merged = merge_snippets(&existing, &renamed, 100);
        assert_eq!(merged[0]["updatedAt"], 100);
        assert_eq!(merged[0]["createdAt"], 1);
        assert_eq!(merged[0]["group"], "ops");
    }
}
