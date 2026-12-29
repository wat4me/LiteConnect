mod modals;
mod nav;
mod query_tab;
mod table_tab;

use crate::app::LiteConnectGpuiApp;
use crate::backend::UiEvent;
use crate::inputs::InputId;
use crate::theme::{
    accent, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, success, text_primary, text_secondary,
    warning,
};
use crate::ui::spx;
use crate::ui::{IconButton, make_tooltip, metrics, pill_btn};
use gpui::{Context, Window, div, prelude::*, px, svg};
use lc_db::{
    DbColumnFilter, DbColumnInfo, DbConnectionConfig, DbEngine, DbIndexInfo, DbQueryReply,
    DbQueryResult, DbSessionInfo, DbTableBrowseResult, DbTableInfo,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const MYSQL_SYSTEM_DBS: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];
pub const PG_SYSTEM_DBS: &[&str] = &["postgres", "template0", "template1"];

pub const FILTER_OPS: &[(&str, &str)] = &[
    ("eq", "="),
    ("ne", "!="),
    ("like", "LIKE"),
    ("gt", ">"),
    ("lt", "<"),
    ("gte", ">="),
    ("lte", "<="),
    ("is_null", "IS NULL"),
    ("is_not_null", "IS NOT NULL"),
];

pub const PAGE_SIZE_OPTIONS: &[u64] = &[50, 100, 200, 500];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbNavScope {
    #[default]
    All,
    Online,
    Current,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbTablePanel {
    #[default]
    Data,
    Structure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbOutputTab {
    #[default]
    Result,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbHistoryStatusFilter {
    #[default]
    All,
    Success,
    Failed,
    Cancelled,
    Slow,
}

#[derive(Debug, Clone)]
pub struct DbHistoryEntry {
    pub connection_id: String,
    pub connection_name: String,
    pub sql: String,
    pub database: Option<String>,
    pub status: &'static str, // "success" | "failed" | "cancelled"
    pub duration_ms: u64,
    pub rows: usize,
    pub timestamp_ms: u64,
    /// Stored record this entry was read from. Saving starts from it, so fields the
    /// UI does not model (Electron's `id`, `errorSummary`, `affectedRows`, ...) survive.
    pub raw: Value,
}

#[derive(Debug, Clone)]
pub struct DbSavedQuery {
    pub id: String,
    pub title: String,
    pub sql: String,
    pub connection_id: String,
    pub database: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone)]
pub struct DbLiveSession {
    pub session: DbSessionInfo,
    pub databases: Vec<String>,
    pub tables: BTreeMap<String, Vec<DbTableInfo>>,
    pub expanded_dbs: HashSet<String>,
    pub loading_dbs: HashSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DbQueryVisibleCache {
    pub valid: bool,
    pub revision: u64,
    pub sort_col: Option<usize>,
    pub sort_asc: bool,
    pub filter: String,
    pub indices: Arc<Vec<usize>>,
}

#[derive(Debug, Clone)]
pub struct DbQueryTabState {
    pub id: String,
    pub connection_id: String,
    pub title: String,
    pub database: Option<String>,
    pub sql: String,
    pub dirty: bool,
    pub saved_query_id: Option<String>,
    pub loading: bool,
    pub query_id: Option<String>,
    pub in_transaction: bool,
    pub tx_started_at_ms: Option<u64>,
    pub read_only: bool,
    pub max_rows: usize,
    pub timeout_ms: u64,
    pub output_tab: DbOutputTab,
    pub result: Option<DbQueryResult>,
    pub result_revision: u64,
    pub error: Option<String>,
    pub sort_col: Option<usize>,
    pub sort_asc: bool,
    pub result_filter: String,
    pub show_db_picker: bool,
    pub db_picker_filter: String,
    pub show_saved_picker: bool,
    pub show_settings_popover: bool,
    pub editor_height: f32,
    pub grid_scroll: gpui::UniformListScrollHandle,
    pub visible_cache: RefCell<DbQueryVisibleCache>,
}

impl DbQueryTabState {
    /// Returns cached filtered & sorted row indices into `res.rows`, recomputing only when
    /// the query result revision, sort column/direction, or filter string changes.
    pub fn visible_indices(&self, res: &DbQueryResult) -> Arc<Vec<usize>> {
        {
            let cache = self.visible_cache.borrow();
            if cache.valid
                && cache.revision == self.result_revision
                && cache.sort_col == self.sort_col
                && cache.sort_asc == self.sort_asc
                && cache.filter == self.result_filter
            {
                return Arc::clone(&cache.indices);
            }
        }
        let needle = self.result_filter.trim().to_ascii_lowercase();
        let mut indices: Vec<usize> = res
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                needle.is_empty()
                    || res.columns.iter().any(|col| {
                        format_cell_value(row.get(col))
                            .to_ascii_lowercase()
                            .contains(&needle)
                    })
            })
            .map(|(i, _)| i)
            .collect();
        if let Some(ci) = self.sort_col
            && let Some(cname) = res.columns.get(ci)
        {
            let asc = self.sort_asc;
            indices.sort_by(|&a, &b| {
                let ord = compare_json_values(
                    res.rows.get(a).and_then(|r| r.get(cname)),
                    res.rows.get(b).and_then(|r| r.get(cname)),
                );
                if asc { ord } else { ord.reverse() }
            });
        }
        let indices = Arc::new(indices);
        let mut cache = self.visible_cache.borrow_mut();
        cache.valid = true;
        cache.revision = self.result_revision;
        cache.sort_col = self.sort_col;
        cache.sort_asc = self.sort_asc;
        cache.filter.clone_from(&self.result_filter);
        cache.indices = Arc::clone(&indices);
        indices
    }
}

#[derive(Debug, Clone)]
pub struct DbDataTabState {
    pub id: String,
    pub connection_id: String,
    pub title: String,
    pub database: String,
    pub table: String,
    pub panel: DbTablePanel,
    pub page: u64,
    pub page_size: u64,
    pub sort_col: Option<String>,
    pub sort_asc: bool,
    pub where_filter: String,
    pub column_filters: Vec<DbColumnFilter>,
    pub filter_col_idx: usize,
    pub filter_op_idx: usize,
    pub filter_value_draft: String,
    pub loading: bool,
    pub saving: bool,
    pub error: Option<String>,
    pub result: Option<DbTableBrowseResult>,
    pub columns_meta: Vec<DbColumnInfo>,
    pub indexes: Vec<DbIndexInfo>,
    pub create_sql: String,
    pub pk_columns: Vec<String>,
    pub selected_rows: HashSet<usize>,
    pub dirty_rows: BTreeMap<usize, BTreeMap<String, Value>>,
    pub editing_cell: Option<(usize, String)>,
    pub edit_draft: String,
    pub inserting_row: Option<BTreeMap<String, Value>>,
    pub inserting_col: Option<String>,
    pub show_more_menu: bool,
    pub grid_scroll: gpui::UniformListScrollHandle,
}

#[derive(Debug, Clone)]
pub enum DbTab {
    Query(DbQueryTabState),
    Data(DbDataTabState),
}

impl DbTab {
    pub fn id(&self) -> &str {
        match self {
            Self::Query(q) => &q.id,
            Self::Data(d) => &d.id,
        }
    }

    pub fn connection_id(&self) -> &str {
        match self {
            Self::Query(q) => &q.connection_id,
            Self::Data(d) => &d.connection_id,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Query(q) => &q.title,
            Self::Data(d) => &d.title,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbModalTab {
    #[default]
    Main,
    Ssh,
    Ssl,
    Advanced,
}

#[derive(Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct DbConnectionModal {
    pub open: bool,
    pub editing_id: Option<String>,
    pub active_tab: DbModalTab,
    pub engine: DbEngine,
    pub name: String,
    pub group: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub database: String,
    pub ssl: bool,
    pub ssh_connection_id: Option<String>,
    pub testing: bool,
    pub test_hint: Option<(String, bool)>,
    pub url_import: String,
    pub url_import_hint: Option<(String, bool)>,
}

#[derive(Debug, Clone)]
pub struct DbCreateDbModal {
    pub connection_id: String,
    pub connection_name: String,
    pub engine: DbEngine,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct DbConfirmDropModal {
    pub connection_id: String,
    pub label: String,
    pub detail: String,
    pub target: DropTargetKind,
}

#[derive(Debug, Clone)]
pub enum DropTargetKind {
    Database { database: String },
    Table { database: String, table: String },
}

#[derive(Debug, Clone)]
pub enum DbNavContextMenu {
    Connection {
        pos: gpui::Point<gpui::Pixels>,
        conn: DbConnectionConfig,
    },
    Database {
        pos: gpui::Point<gpui::Pixels>,
        connection_id: String,
        database: String,
    },
    Table {
        pos: gpui::Point<gpui::Pixels>,
        connection_id: String,
        database: String,
        table: DbTableInfo,
    },
}

#[derive(Debug, Clone)]
pub struct DbCellContextMenu {
    pub pos: gpui::Point<gpui::Pixels>,
    pub tab_id: String,
    pub column: String,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub struct DbDangerousSqlModal {
    pub sql: String,
    pub is_explain: bool,
}

#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct DbWorkbenchState {
    pub connections: Vec<DbConnectionConfig>,
    pub live_sessions: BTreeMap<String, DbLiveSession>,
    pub focused_connection_id: Option<String>,
    pub connecting_ids: HashSet<String>,
    pub expanded_conn_ids: HashSet<String>,
    pub collapsed_groups: HashSet<String>,
    pub nav_visible: bool,
    pub nav_scope: DbNavScope,
    pub nav_search: String,
    pub show_system_dbs: bool,
    pub show_conn_switcher: bool,
    pub tabs: Vec<DbTab>,
    pub active_tab_id: Option<String>,
    pub query_counter: usize,
    pub renaming_tab_id: Option<String>,
    pub rename_draft: String,
    pub page_jump_draft: String,
    pub saved_queries: Vec<DbSavedQuery>,
    pub query_history: Vec<DbHistoryEntry>,
    pub history_only_current: bool,
    pub history_status_filter: DbHistoryStatusFilter,
    pub modal: DbConnectionModal,
    pub create_db_modal: Option<DbCreateDbModal>,
    pub drop_confirm_modal: Option<DbConfirmDropModal>,
    pub dangerous_sql_modal: Option<DbDangerousSqlModal>,
    pub nav_menu: Option<DbNavContextMenu>,
    pub cell_menu: Option<DbCellContextMenu>,
    pub tab_menu: Option<(String, gpui::Point<gpui::Pixels>)>,
    pub script_job_id: Option<String>,
    pub script_banner: Option<(String, bool)>,
}

impl DbWorkbenchState {
    pub fn new(
        connections: Vec<DbConnectionConfig>,
        raw_saved: Vec<Value>,
        raw_history: Vec<Value>,
    ) -> Self {
        let saved_queries = raw_saved
            .into_iter()
            .filter_map(|v| {
                Some(DbSavedQuery {
                    id: v.get("id")?.as_str()?.to_owned(),
                    title: v.get("title")?.as_str()?.to_owned(),
                    sql: v.get("sql")?.as_str()?.to_owned(),
                    connection_id: v
                        .get("connectionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    database: v
                        .get("database")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    updated_at: v.get("updatedAt").and_then(Value::as_u64).unwrap_or(0),
                })
            })
            .collect();

        let query_history = raw_history
            .into_iter()
            .filter_map(|v| {
                let status = match v.get("status").and_then(Value::as_str) {
                    Some("cancelled") => "cancelled",
                    Some("failed") => "failed",
                    _ => "success",
                };
                Some(DbHistoryEntry {
                    connection_id: v
                        .get("connectionId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    connection_name: v
                        .get("connectionName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    sql: v.get("sql")?.as_str()?.to_owned(),
                    database: v.get("database").and_then(Value::as_str).map(str::to_owned),
                    status,
                    duration_ms: v.get("durationMs").and_then(Value::as_u64).unwrap_or(0),
                    rows: usize::try_from(v.get("rows").and_then(Value::as_u64).unwrap_or(0))
                        .unwrap_or(0),
                    timestamp_ms: v.get("timestampMs").and_then(Value::as_u64).unwrap_or(0),
                    raw: v.clone(),
                })
            })
            .collect();

        Self {
            connections,
            live_sessions: BTreeMap::new(),
            focused_connection_id: None,
            connecting_ids: HashSet::new(),
            expanded_conn_ids: HashSet::new(),
            collapsed_groups: HashSet::new(),
            nav_visible: true,
            nav_scope: DbNavScope::All,
            nav_search: String::new(),
            show_system_dbs: false,
            show_conn_switcher: false,
            tabs: Vec::new(),
            active_tab_id: None,
            query_counter: 0,
            renaming_tab_id: None,
            rename_draft: String::new(),
            page_jump_draft: String::new(),
            saved_queries,
            query_history,
            history_only_current: false,
            history_status_filter: DbHistoryStatusFilter::All,
            modal: DbConnectionModal {
                engine: DbEngine::Mysql,
                host: "127.0.0.1".to_owned(),
                port: "3306".to_owned(),
                username: "root".to_owned(),
                ..DbConnectionModal::default()
            },
            create_db_modal: None,
            drop_confirm_modal: None,
            dangerous_sql_modal: None,
            nav_menu: None,
            cell_menu: None,
            tab_menu: None,
            script_job_id: None,
            script_banner: None,
        }
    }

    pub fn focused_live(&self) -> Option<&DbLiveSession> {
        self.focused_connection_id
            .as_deref()
            .and_then(|id| self.live_sessions.get(id))
            .or_else(|| self.live_sessions.values().next())
    }

    pub fn active_tab(&self) -> Option<&DbTab> {
        let id = self.active_tab_id.as_deref()?;
        self.tabs.iter().find(|t| t.id() == id)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut DbTab> {
        let id = self.active_tab_id.clone()?;
        self.tabs.iter_mut().find(|t| t.id() == id)
    }

    pub fn active_query_tab_mut(&mut self) -> Option<&mut DbQueryTabState> {
        match self.active_tab_mut()? {
            DbTab::Query(q) => Some(q),
            DbTab::Data(_) => None,
        }
    }

    pub fn active_data_tab_mut(&mut self) -> Option<&mut DbDataTabState> {
        match self.active_tab_mut()? {
            DbTab::Data(d) => Some(d),
            DbTab::Query(_) => None,
        }
    }

    pub fn connection_name_of(&self, connection_id: &str) -> String {
        if let Some(live) = self.live_sessions.get(connection_id) {
            return live.session.connection_name.clone();
        }
        self.connections
            .iter()
            .find(|c| c.id == connection_id)
            .map_or_else(|| connection_id.to_owned(), |c| c.name.clone())
    }

    pub fn dialect_of(&self, connection_id: &str) -> DbEngine {
        if let Some(live) = self.live_sessions.get(connection_id) {
            return live.session.engine;
        }
        self.connections
            .iter()
            .find(|c| c.id == connection_id)
            .map_or(DbEngine::Mysql, |c| c.engine)
    }

    pub fn default_query_db_of(&self, connection_id: &str) -> Option<String> {
        self.connections
            .iter()
            .find(|c| c.id == connection_id)
            .and_then(|c| {
                c.default_query_database
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| c.database.clone().filter(|s| !s.trim().is_empty()))
            })
    }

    pub fn has_expanded_databases(&self) -> bool {
        self.live_sessions
            .values()
            .any(|s| !s.expanded_dbs.is_empty())
    }

    pub fn serialized_saved_queries(&self) -> Vec<Value> {
        self.saved_queries
            .iter()
            .map(|q| {
                json!({
                    "id": q.id,
                    "title": q.title,
                    "sql": q.sql,
                    "connectionId": q.connection_id,
                    "database": q.database,
                    "updatedAt": q.updated_at,
                })
            })
            .collect()
    }

    pub fn serialized_history(&self) -> Vec<Value> {
        self.query_history
            .iter()
            .take(crate::backend::user_data::QUERY_HISTORY_LIMIT)
            .map(|h| {
                let mut obj = h.raw.as_object().cloned().unwrap_or_default();
                for (key, value) in [
                    ("connectionId", json!(h.connection_id)),
                    ("connectionName", json!(h.connection_name)),
                    ("sql", json!(h.sql)),
                    ("database", json!(h.database)),
                    ("status", json!(h.status)),
                    ("durationMs", json!(h.duration_ms)),
                    ("rows", json!(h.rows)),
                    ("timestampMs", json!(h.timestamp_ms)),
                ] {
                    obj.insert(key.to_owned(), value);
                }
                Value::Object(obj)
            })
            .collect()
    }
}

pub(crate) fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(0)
}

pub(crate) fn is_system_database(engine: DbEngine, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match engine {
        DbEngine::Mysql => MYSQL_SYSTEM_DBS.contains(&lower.as_str()),
        DbEngine::Postgres => PG_SYSTEM_DBS.contains(&lower.as_str()),
        DbEngine::Oracle => false,
    }
}

pub(crate) const fn engine_label(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Mysql => "MySQL",
        DbEngine::Postgres => "PostgreSQL",
        DbEngine::Oracle => "Oracle",
    }
}

pub(crate) const fn engine_badge(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Mysql => "MySQL",
        DbEngine::Postgres => "PG",
        DbEngine::Oracle => "Oracle",
    }
}

pub(crate) fn format_row_count(rows: i64) -> Option<String> {
    if rows < 0 {
        return None;
    }
    if rows < 1_000 {
        Some(rows.to_string())
    } else if rows < 1_000_000 {
        Some(format!("{}.{}k", rows / 1_000, (rows % 1_000) / 100))
    } else {
        Some(format!(
            "{}.{}M",
            rows / 1_000_000,
            (rows % 1_000_000) / 100_000
        ))
    }
}

pub(crate) fn format_cell_value(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

pub(crate) fn strip_leading_where(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace)
        && first.eq_ignore_ascii_case("where")
    {
        return rest.trim();
    }
    if trimmed.eq_ignore_ascii_case("where") {
        return "";
    }
    trimmed
}

pub(crate) fn compare_json_values(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    match (a, b) {
        (None | Some(Value::Null), None | Some(Value::Null)) => Ordering::Equal,
        (None | Some(Value::Null), Some(_)) => Ordering::Less,
        (Some(_), None | Some(Value::Null)) => Ordering::Greater,
        (Some(Value::Number(na)), Some(Value::Number(nb))) => {
            if let (Some(fa), Some(fb)) = (na.as_f64(), nb.as_f64()) {
                fa.total_cmp(&fb)
            } else {
                na.to_string().cmp(&nb.to_string())
            }
        }
        (Some(Value::Bool(ba)), Some(Value::Bool(bb))) => ba.cmp(bb),
        (Some(va), Some(vb)) => format_cell_value(Some(va)).cmp(&format_cell_value(Some(vb))),
    }
}

pub(crate) fn csv_escape(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

pub(crate) fn serialize_grid_csv(
    columns: &[String],
    rows: &[BTreeMap<String, Value>],
    indices: &[usize],
) -> String {
    let mut lines = Vec::with_capacity(indices.len() + 1);
    lines.push(
        columns
            .iter()
            .map(|c| csv_escape(c))
            .collect::<Vec<_>>()
            .join(","),
    );
    for &idx in indices {
        let Some(row) = rows.get(idx) else {
            continue;
        };
        let line = columns
            .iter()
            .map(|col| match row.get(col) {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => csv_escape(s),
                Some(other) => csv_escape(&other.to_string()),
            })
            .collect::<Vec<_>>()
            .join(",");
        lines.push(line);
    }
    lines.join("\n")
}

pub(crate) fn serialize_grid_json(
    columns: &[String],
    rows: &[BTreeMap<String, Value>],
    indices: &[usize],
) -> String {
    let arr: Vec<Value> = indices
        .iter()
        .filter_map(|&idx| rows.get(idx))
        .map(|row| {
            let mut obj = serde_json::Map::with_capacity(columns.len());
            for col in columns {
                obj.insert(col.clone(), row.get(col).cloned().unwrap_or(Value::Null));
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_owned())
}

impl LiteConnectGpuiApp {
    pub(crate) fn handle_db_ui_event(&mut self, ev: UiEvent, cx: &mut Context<Self>) {
        match ev {
            UiEvent::DbConnected { session, databases } => {
                let cid = session.connection_id.clone();
                let name = session.connection_name.clone();
                self.db_ui.connecting_ids.remove(&cid);
                let mut live = DbLiveSession {
                    session,
                    databases,
                    tables: BTreeMap::new(),
                    expanded_dbs: HashSet::new(),
                    loading_dbs: HashSet::new(),
                };
                if let Some(default_db) = self
                    .db_ui
                    .default_query_db_of(&cid)
                    .or_else(|| live.session.database.clone().filter(|s| !s.is_empty()))
                    && live.databases.contains(&default_db)
                {
                    live.expanded_dbs.insert(default_db.clone());
                    live.loading_dbs.insert(default_db.clone());
                    self.backend.load_db_tables(
                        cid.clone(),
                        live.session.session_id.clone(),
                        default_db,
                    );
                }
                self.db_ui.live_sessions.insert(cid.clone(), live);
                self.db_ui.focused_connection_id = Some(cid.clone());
                self.db_ui.expanded_conn_ids.insert(cid);
                self.status_line = format!("已连接数据库 {name}");
                if self.db_ui.tabs.is_empty() {
                    self.open_db_query_tab(None, None, None, cx);
                }
            }
            UiEvent::DbConnectFailed {
                connection_id,
                message,
            } => {
                self.db_ui.connecting_ids.remove(&connection_id);
                self.status_line = message;
            }
            UiEvent::DbDatabasesLoaded {
                connection_id,
                databases,
            } => {
                if let Some(live) = self.db_ui.live_sessions.get_mut(&connection_id) {
                    live.databases = databases;
                }
                "数据库列表已刷新".clone_into(&mut self.status_line);
            }
            UiEvent::DbTablesLoaded {
                connection_id,
                database,
                tables,
            } => {
                if let Some(live) = self.db_ui.live_sessions.get_mut(&connection_id) {
                    live.loading_dbs.remove(&database);
                    live.tables.insert(database, tables);
                }
            }
            UiEvent::DbBrowseLoaded { tab_id, result } => {
                if let Some(DbTab::Data(tab)) =
                    self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id)
                {
                    tab.loading = false;
                    tab.error = None;
                    tab.page = result.page;
                    tab.page_size = result.page_size;
                    tab.result = Some(result);
                    tab.grid_scroll
                        .0
                        .borrow()
                        .base_handle
                        .set_offset(gpui::Point::default());
                    tab.selected_rows.clear();
                    tab.dirty_rows.clear();
                    tab.editing_cell = None;
                    tab.inserting_row = None;
                    tab.inserting_col = None;
                }
            }
            UiEvent::DbBrowseFailed { tab_id, error } => {
                if let Some(DbTab::Data(tab)) =
                    self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id)
                {
                    tab.loading = false;
                    tab.error = Some(error);
                }
            }
            UiEvent::DbStructureLoaded {
                tab_id,
                columns,
                indexes,
                ddl,
            } => {
                if let Some(DbTab::Data(tab)) =
                    self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id)
                {
                    tab.pk_columns = columns
                        .iter()
                        .filter(|c| c.key.eq_ignore_ascii_case("PRI"))
                        .map(|c| c.name.clone())
                        .collect();
                    tab.columns_meta = columns;
                    tab.indexes = indexes;
                    tab.create_sql = ddl;
                }
            }
            UiEvent::DbQueryFinished {
                tab_id,
                query_id,
                sql,
                database,
                reply,
            } => {
                self.handle_db_query_finished(&tab_id, query_id.as_deref(), sql, database, reply);
            }
            UiEvent::DbTxChanged {
                tab_id,
                in_transaction,
                error,
            } => {
                if let Some(DbTab::Query(tab)) =
                    self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id)
                {
                    tab.in_transaction = in_transaction;
                    tab.tx_started_at_ms = in_transaction.then(now_ms);
                }
                if let Some(err) = error {
                    self.status_line = format!("事务操作失败: {err}");
                } else if in_transaction {
                    "已开启事务（连接已固定）".clone_into(&mut self.status_line);
                } else {
                    "事务已结束".clone_into(&mut self.status_line);
                }
            }
            UiEvent::DbRowMutated {
                tab_id,
                summary,
                error,
                reload,
            } => {
                if let Some(DbTab::Data(tab)) =
                    self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id)
                {
                    tab.saving = false;
                    if let Some(err) = &error {
                        self.status_line = format!("行变更失败: {err}");
                    } else {
                        tab.dirty_rows.clear();
                        tab.selected_rows.clear();
                        tab.inserting_row = None;
                        tab.inserting_col = None;
                        self.status_line = summary;
                    }
                }
                if reload {
                    self.reload_db_data_tab(&tab_id);
                }
            }
            UiEvent::DbObjectMutated {
                connection_id,
                reload_databases,
                reload_tables_db,
                message,
                is_error,
            } => {
                self.db_ui.script_banner = Some((message.clone(), is_error));
                self.status_line = message;
                if let Some(live) = self.db_ui.live_sessions.get(&connection_id) {
                    let sid = live.session.session_id.clone();
                    if reload_databases {
                        self.backend
                            .refresh_db_databases(connection_id.clone(), sid.clone());
                    }
                    if let Some(db) = reload_tables_db {
                        self.backend.load_db_tables(connection_id, sid, db);
                    }
                }
            }
            UiEvent::DbScriptStatus {
                job_id,
                state,
                text,
            } => {
                if state != "running"
                    && self.db_ui.script_job_id.as_deref() == Some(job_id.as_str())
                {
                    self.db_ui.script_job_id = None;
                } else if state == "running" {
                    self.db_ui.script_job_id = Some(job_id);
                }
                self.db_ui.script_banner = Some((text.clone(), state == "failed"));
                self.status_line = text;
            }
            UiEvent::DbExportFinished { message, is_error } => {
                self.db_ui.script_banner = Some((message.clone(), is_error));
                self.status_line = message;
            }
            UiEvent::DbTestResult { ok, message } => {
                self.db_ui.modal.testing = false;
                self.db_ui.modal.test_hint = Some((message.clone(), ok));
                self.status_line = message;
            }
            _ => {}
        }
    }

    fn handle_db_query_finished(
        &mut self,
        tab_id: &str,
        query_id: Option<&str>,
        sql: String,
        database: Option<String>,
        reply: DbQueryReply,
    ) {
        let mut conn_id = String::new();
        let mut matched_active = false;
        if let Some(DbTab::Query(tab)) = self.db_ui.tabs.iter_mut().find(|t| t.id() == tab_id) {
            if let Some(qid) = query_id
                && tab.query_id.as_deref().is_some_and(|cur| cur != qid)
            {
                return;
            }
            matched_active = true;
            tab.loading = false;
            tab.query_id = None;
            conn_id.clone_from(&tab.connection_id);
            match &reply {
                DbQueryReply::Ok { result, .. } => {
                    tab.error = None;
                    tab.result = Some(result.clone());
                    tab.result_revision = tab.result_revision.wrapping_add(1);
                    tab.grid_scroll
                        .0
                        .borrow()
                        .base_handle
                        .set_offset(gpui::Point::default());
                    tab.output_tab = DbOutputTab::Result;
                    tab.sort_col = None;
                    tab.sort_asc = true;
                }
                DbQueryReply::Err { error, .. } => {
                    tab.error = Some(error.message.clone());
                    tab.output_tab = DbOutputTab::Result;
                }
            }
        }
        if !matched_active {
            return;
        }
        let conn_name = self.db_ui.connection_name_of(&conn_id);
        match reply {
            DbQueryReply::Ok { result, .. } => {
                let rows = if result.has_result_set {
                    result.row_count
                } else {
                    let affected = result.affected_rows.unwrap_or(0);
                    self.status_line =
                        format!("执行成功 · 影响 {affected} 行 · {} ms", result.duration_ms);
                    usize::try_from(affected).unwrap_or(0)
                };
                self.record_db_history(
                    conn_id,
                    conn_name,
                    sql,
                    database,
                    "success",
                    result.duration_ms,
                    rows,
                );
            }
            DbQueryReply::Err { error, .. } => {
                let status = if error.category == "cancelled" {
                    "已取消查询".clone_into(&mut self.status_line);
                    "cancelled"
                } else {
                    self.status_line = format!("SQL 执行失败: {}", error.message);
                    "failed"
                };
                self.record_db_history(conn_id, conn_name, sql, database, status, 0, 0);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_db_history(
        &mut self,
        connection_id: String,
        connection_name: String,
        sql: String,
        database: Option<String>,
        status: &'static str,
        duration_ms: u64,
        rows: usize,
    ) {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return;
        }
        self.db_ui.query_history.insert(
            0,
            DbHistoryEntry {
                connection_id,
                connection_name,
                sql: trimmed.to_owned(),
                database,
                status,
                duration_ms,
                rows,
                timestamp_ms: now_ms(),
                raw: Value::Null,
            },
        );
        self.db_ui
            .query_history
            .truncate(crate::backend::user_data::QUERY_HISTORY_LIMIT);
        self.backend
            .save_db_query_history(&self.db_ui.serialized_history());
    }

    pub(crate) fn connect_db_by_id(&mut self, connection_id: String) {
        if self.db_ui.live_sessions.contains_key(&connection_id) {
            self.db_ui.focused_connection_id = Some(connection_id.clone());
            self.db_ui.expanded_conn_ids.insert(connection_id);
            return;
        }
        if self.db_ui.connecting_ids.contains(&connection_id) {
            return;
        }
        self.db_ui.connecting_ids.insert(connection_id.clone());
        self.db_ui.expanded_conn_ids.insert(connection_id.clone());
        "正在连接数据库…".clone_into(&mut self.status_line);
        self.backend.connect_db(connection_id);
    }

    pub(crate) fn disconnect_db_connection(&mut self, connection_id: &str) {
        if let Some(live) = self.db_ui.live_sessions.remove(connection_id) {
            let name = live.session.connection_name;
            self.backend.disconnect_db(live.session.session_id);
            self.status_line = format!("已断开数据库连接 {name}");
        }
        self.db_ui.connecting_ids.remove(connection_id);
        self.db_ui.expanded_conn_ids.remove(connection_id);
        self.db_ui
            .tabs
            .retain(|t| t.connection_id() != connection_id);
        if self.db_ui.focused_connection_id.as_deref() == Some(connection_id) {
            self.db_ui.focused_connection_id = self.db_ui.live_sessions.keys().next().cloned();
        }
        if !self
            .db_ui
            .active_tab_id
            .as_deref()
            .is_some_and(|id| self.db_ui.tabs.iter().any(|t| t.id() == id))
        {
            self.db_ui.active_tab_id = self.db_ui.tabs.last().map(|t| t.id().to_owned());
        }
    }

    pub(crate) fn open_db_query_tab(
        &mut self,
        connection_id: Option<String>,
        database: Option<String>,
        initial_sql: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(cid) = connection_id
            .or_else(|| self.db_ui.focused_connection_id.clone())
            .or_else(|| self.db_ui.live_sessions.keys().next().cloned())
        else {
            "请先连接一个数据库".clone_into(&mut self.status_line);
            return;
        };
        let db = database.or_else(|| self.db_ui.default_query_db_of(&cid));
        self.db_ui.query_counter += 1;
        let id = Uuid::new_v4().to_string();
        let sql = initial_sql.unwrap_or_else(|| "SELECT 1;".to_owned());
        let title = format!("查询 {}", self.db_ui.query_counter);
        self.db_ui.tabs.push(DbTab::Query(DbQueryTabState {
            id: id.clone(),
            connection_id: cid.clone(),
            title,
            database: db,
            sql: sql.clone(),
            dirty: false,
            saved_query_id: None,
            loading: false,
            query_id: None,
            in_transaction: false,
            tx_started_at_ms: None,
            read_only: false,
            max_rows: self.prefs.db_max_rows as usize,
            timeout_ms: u64::from(self.prefs.db_timeout_secs) * 1000,
            output_tab: DbOutputTab::Result,
            result: None,
            result_revision: 0,
            error: None,
            sort_col: None,
            sort_asc: true,
            result_filter: String::new(),
            show_db_picker: false,
            db_picker_filter: String::new(),
            show_saved_picker: false,
            show_settings_popover: false,
            editor_height: 170.0,
            grid_scroll: gpui::UniformListScrollHandle::new(),
            visible_cache: RefCell::new(DbQueryVisibleCache::default()),
        }));
        self.db_ui.focused_connection_id = Some(cid);
        self.db_ui.active_tab_id = Some(id);
        self.set_input_value(InputId::DbSql, sql, cx);
        self.set_input_value(InputId::DbResultFilter, "", cx);
    }

    pub(crate) fn open_db_table_tab(
        &mut self,
        connection_id: String,
        database: String,
        table: String,
        panel: DbTablePanel,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self.db_ui.tabs.iter_mut().find_map(|t| match t {
            DbTab::Data(d)
                if d.connection_id == connection_id
                    && d.database == database
                    && d.table == table =>
            {
                Some(d)
            }
            _ => None,
        }) {
            let tid = existing.id.clone();
            existing.panel = panel;
            let where_val = existing.where_filter.clone();
            self.db_ui.active_tab_id = Some(tid);
            self.db_ui.focused_connection_id = Some(connection_id);
            self.set_input_value(InputId::DbTableFilter, where_val, cx);
            return;
        }

        let Some(live) = self.db_ui.live_sessions.get(&connection_id) else {
            return;
        };
        let sid = live.session.session_id.clone();
        let tab_id = Uuid::new_v4().to_string();
        self.db_ui.tabs.push(DbTab::Data(DbDataTabState {
            id: tab_id.clone(),
            connection_id: connection_id.clone(),
            title: table.clone(),
            database: database.clone(),
            table: table.clone(),
            panel,
            page: 1,
            page_size: u64::from(self.prefs.db_page_size),
            sort_col: None,
            sort_asc: true,
            where_filter: String::new(),
            column_filters: Vec::new(),
            filter_col_idx: 0,
            filter_op_idx: 0,
            filter_value_draft: String::new(),
            loading: true,
            saving: false,
            error: None,
            result: None,
            columns_meta: Vec::new(),
            indexes: Vec::new(),
            create_sql: String::new(),
            pk_columns: Vec::new(),
            selected_rows: HashSet::new(),
            dirty_rows: BTreeMap::new(),
            editing_cell: None,
            edit_draft: String::new(),
            inserting_row: None,
            inserting_col: None,
            show_more_menu: false,
            grid_scroll: gpui::UniformListScrollHandle::new(),
        }));
        self.db_ui.focused_connection_id = Some(connection_id);
        self.db_ui.active_tab_id = Some(tab_id.clone());
        self.set_input_value(InputId::DbTableFilter, "", cx);
        self.set_input_value(InputId::DbFilterValue, "", cx);
        self.set_input_value(InputId::DbPageJump, "1", cx);

        self.backend.browse_db_table(
            tab_id.clone(),
            sid.clone(),
            database.clone(),
            table.clone(),
            1,
            u64::from(self.prefs.db_page_size),
            lc_db::DbBrowseOptions::default(),
        );
        self.backend
            .load_db_table_structure(tab_id, sid, database, table);
    }

    pub(crate) fn activate_db_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.db_ui.active_tab_id = Some(tab_id.clone());
        self.db_ui.cell_menu = None;
        let sync_info = self
            .db_ui
            .tabs
            .iter()
            .find(|t| t.id() == tab_id)
            .map(|t| match t {
                DbTab::Query(q) => (
                    q.connection_id.clone(),
                    Some((q.sql.clone(), q.result_filter.clone())),
                    None,
                ),
                DbTab::Data(d) => (
                    d.connection_id.clone(),
                    None,
                    Some((d.where_filter.clone(), d.filter_value_draft.clone(), d.page)),
                ),
            });
        if let Some((cid, query_sync, data_sync)) = sync_info {
            self.db_ui.focused_connection_id = Some(cid);
            if let Some((sql, rf)) = query_sync {
                self.set_input_value(InputId::DbSql, sql, cx);
                self.set_input_value(InputId::DbResultFilter, rf, cx);
            }
            if let Some((wf, fv, page)) = data_sync {
                self.set_input_value(InputId::DbTableFilter, wf, cx);
                self.set_input_value(InputId::DbFilterValue, fv, cx);
                self.set_input_value(InputId::DbPageJump, page.to_string(), cx);
            }
        }
    }

    pub(crate) fn close_db_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        let pos = self.db_ui.tabs.iter().position(|t| t.id() == tab_id);
        let Some(idx) = pos else {
            return;
        };
        let removed = self.db_ui.tabs.remove(idx);
        if let DbTab::Query(q) = removed {
            if q.in_transaction {
                self.backend.rollback_db_tx(q.id);
            }
            if let Some(qid) = q.query_id {
                self.backend.cancel_db_query(&qid);
            }
        }
        if self.db_ui.active_tab_id.as_deref() == Some(tab_id) {
            let next_id = self
                .db_ui
                .tabs
                .get(idx)
                .or_else(|| self.db_ui.tabs.last())
                .map(|t| t.id().to_owned());
            if let Some(nid) = next_id {
                self.activate_db_tab(nid, cx);
            } else {
                self.db_ui.active_tab_id = None;
            }
        }
    }

    pub(crate) fn execute_current_sql(&mut self) {
        let Some(DbTab::Query(tab)) = self.db_ui.active_tab() else {
            return;
        };
        if tab.loading {
            return;
        }
        let sql = tab.sql.trim().to_owned();
        if sql.is_empty() {
            return;
        }
        if tab.read_only && !lc_db::sql_util::is_read_only_sql(&sql) {
            "只读模式下禁止执行写操作 SQL".clone_into(&mut self.status_line);
            return;
        }
        if self.prefs.db_confirm_dangerous_sql && lc_db::sql_util::is_dangerous_sql(&sql) {
            self.db_ui.dangerous_sql_modal = Some(DbDangerousSqlModal {
                sql,
                is_explain: false,
            });
            return;
        }
        self.execute_sql_dispatch(sql, false);
    }

    pub(crate) fn execute_explain_sql(&mut self) {
        let Some(DbTab::Query(tab)) = self.db_ui.active_tab() else {
            return;
        };
        if tab.loading {
            return;
        }
        let raw = tab.sql.trim().trim_end_matches(';').trim().to_owned();
        if raw.is_empty() {
            "请先输入 SQL 语句".clone_into(&mut self.status_line);
            return;
        }
        let explain_sql = if raw
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("explain"))
        {
            raw
        } else {
            format!("EXPLAIN {raw}")
        };
        if tab.read_only && !lc_db::sql_util::is_read_only_sql(&explain_sql) {
            "只读模式下禁止执行该 EXPLAIN 语句".clone_into(&mut self.status_line);
            return;
        }
        self.execute_sql_dispatch(explain_sql, true);
    }

    pub(crate) fn execute_sql_dispatch(&mut self, sql: String, is_explain: bool) {
        let Some(DbTab::Query(tab)) = self.db_ui.active_tab() else {
            return;
        };
        let cid = tab.connection_id.clone();
        let tab_id = tab.id.clone();
        let db = tab.database.clone();
        let max_rows = if is_explain { 500 } else { tab.max_rows };
        let timeout_ms = tab.timeout_ms;
        let tx_id = tab.in_transaction.then(|| tab.id.clone());
        let Some(live) = self.db_ui.live_sessions.get(&cid) else {
            "当前连接已断开，请重新连接".clone_into(&mut self.status_line);
            return;
        };
        let sid = live.session.session_id.clone();
        let query_id = Uuid::new_v4().to_string();

        if let Some(q) = self.db_ui.active_query_tab_mut() {
            q.loading = true;
            q.error = None;
            q.query_id = Some(query_id.clone());
            if !is_explain {
                q.dirty = false;
            }
        }
        self.backend.run_db_query(
            tab_id,
            sid,
            sql,
            lc_db::DbQueryOptions {
                max_rows: Some(max_rows),
                timeout_ms: Some(timeout_ms),
                query_id: Some(query_id),
                database: db,
                tx_id,
            },
        );
    }

    pub(crate) fn reload_db_data_tab(&mut self, tab_id: &str) {
        let req = self.db_ui.tabs.iter_mut().find_map(|t| match t {
            DbTab::Data(d) if d.id == tab_id => {
                d.loading = true;
                d.error = None;
                let opts = lc_db::DbBrowseOptions {
                    order_by: d.sort_col.clone(),
                    order_dir: d
                        .sort_col
                        .as_ref()
                        .map(|_| if d.sort_asc { "asc" } else { "desc" }.to_owned()),
                    where_clause: {
                        let w = strip_leading_where(&d.where_filter);
                        (!w.is_empty()).then(|| w.to_owned())
                    },
                    filters: d.column_filters.clone(),
                };
                Some((
                    d.connection_id.clone(),
                    d.database.clone(),
                    d.table.clone(),
                    d.page,
                    d.page_size,
                    opts,
                ))
            }
            _ => None,
        });
        let Some((cid, db, tbl, page, size, opts)) = req else {
            return;
        };
        let Some(live) = self.db_ui.live_sessions.get(&cid) else {
            return;
        };
        self.backend.browse_db_table(
            tab_id.to_owned(),
            live.session.session_id.clone(),
            db,
            tbl,
            page,
            size,
            opts,
        );
    }

    pub(crate) fn apply_db_table_filter(&mut self) {
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.page = 1;
            let tid = d.id.clone();
            self.reload_db_data_tab(&tid);
        }
    }

    pub(crate) fn set_active_db_sql(&mut self, val: String) {
        if let Some(q) = self.db_ui.active_query_tab_mut() {
            q.sql = val;
            q.dirty = true;
        }
    }

    pub(crate) fn set_active_db_table_where(&mut self, val: String) {
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.where_filter = val;
        }
    }

    pub(crate) fn set_active_db_result_filter(&mut self, val: String) {
        if let Some(q) = self.db_ui.active_query_tab_mut() {
            q.result_filter = val;
        }
    }

    pub(crate) fn set_active_db_filter_value(&mut self, val: String) {
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.filter_value_draft = val;
        }
    }

    pub(crate) fn set_active_db_cell_edit_draft(&mut self, val: String) {
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.edit_draft = val;
        }
    }

    pub(crate) fn set_active_db_picker_filter(&mut self, val: String) {
        if let Some(q) = self.db_ui.active_query_tab_mut() {
            q.db_picker_filter = val;
        }
    }

    pub(crate) fn pick_single_matching_db(&mut self, cx: &mut Context<Self>) {
        let pick = match self.db_ui.active_tab() {
            Some(DbTab::Query(q)) => {
                let needle = q.db_picker_filter.trim().to_ascii_lowercase();
                self.db_ui
                    .live_sessions
                    .get(&q.connection_id)
                    .and_then(|live| {
                        let matches: Vec<String> = live
                            .databases
                            .iter()
                            .filter(|d| {
                                needle.is_empty() || d.to_ascii_lowercase().contains(&needle)
                            })
                            .cloned()
                            .collect();
                        if matches.len() == 1 {
                            Some(matches[0].clone())
                        } else {
                            None
                        }
                    })
            }
            _ => None,
        };
        if let Some(db) = pick
            && let Some(q) = self.db_ui.active_query_tab_mut()
            && !q.in_transaction
        {
            q.database = Some(db);
            q.show_db_picker = false;
            q.db_picker_filter.clear();
            self.set_input_value(InputId::DbPickerSearch, "", cx);
        }
    }

    pub(crate) fn close_active_db_popovers(&mut self) {
        if let Some(q) = self.db_ui.active_query_tab_mut() {
            q.show_db_picker = false;
            q.show_saved_picker = false;
            q.show_settings_popover = false;
        }
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.show_more_menu = false;
        }
        self.db_ui.show_conn_switcher = false;
    }

    pub(crate) fn commit_rename_db_tab(&mut self) {
        let Some(id) = self.db_ui.renaming_tab_id.take() else {
            return;
        };
        let next = self.db_ui.rename_draft.trim().to_owned();
        self.db_ui.rename_draft.clear();
        if !next.is_empty()
            && let Some(DbTab::Query(q)) = self.db_ui.tabs.iter_mut().find(|t| t.id() == id)
        {
            q.title = next;
        }
    }

    pub(crate) fn cancel_rename_db_tab(&mut self) {
        self.db_ui.renaming_tab_id = None;
        self.db_ui.rename_draft.clear();
    }

    pub(crate) fn add_active_db_column_filter(&mut self, cx: &mut Context<Self>) {
        let tid = {
            let Some(d) = self.db_ui.active_data_tab_mut() else {
                return;
            };
            let cols: Vec<String> = d
                .result
                .as_ref()
                .map(|r| r.columns.clone())
                .unwrap_or_else(|| d.columns_meta.iter().map(|c| c.name.clone()).collect());
            let Some(col) = cols.get(d.filter_col_idx).cloned() else {
                return;
            };
            let (op_key, _) = FILTER_OPS
                .get(d.filter_op_idx)
                .copied()
                .unwrap_or(("eq", "="));
            let needs_val = !matches!(op_key, "is_null" | "is_not_null");
            let val = d.filter_value_draft.trim().to_owned();
            if needs_val && val.is_empty() {
                return;
            }
            d.column_filters.push(DbColumnFilter {
                column: col,
                op: op_key.to_owned(),
                value: needs_val.then_some(val),
            });
            d.filter_value_draft.clear();
            d.page = 1;
            d.id.clone()
        };
        self.set_input_value(InputId::DbFilterValue, "", cx);
        self.reload_db_data_tab(&tid);
    }

    pub(crate) fn commit_db_cell_edit(&mut self) {
        let Some(d) = self.db_ui.active_data_tab_mut() else {
            return;
        };
        if let Some((row_idx, col)) = d.editing_cell.take() {
            let draft = d.edit_draft.clone();
            let parsed = if draft.eq_ignore_ascii_case("NULL") {
                Value::Null
            } else {
                Value::String(draft)
            };
            if let Some(ins_col) = d.inserting_col.take() {
                if let Some(row_map) = &mut d.inserting_row {
                    row_map.insert(ins_col, parsed);
                }
            } else {
                let entry = d.dirty_rows.entry(row_idx).or_default();
                entry.insert(col, parsed);
            }
        }
    }

    pub(crate) fn cancel_db_cell_edit(&mut self) {
        if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.editing_cell = None;
            d.inserting_col = None;
            d.edit_draft.clear();
        }
    }

    pub(crate) fn jump_active_db_page(&mut self, cx: &mut Context<Self>) {
        let raw = self.db_ui.page_jump_draft.trim().to_owned();
        let Ok(page) = raw.parse::<u64>() else {
            return;
        };
        let target = page.max(1);
        let tid = if let Some(d) = self.db_ui.active_data_tab_mut() {
            d.page = target;
            Some(d.id.clone())
        } else {
            None
        };
        self.set_input_value(InputId::DbPageJump, target.to_string(), cx);
        if let Some(tid) = tid {
            self.reload_db_data_tab(&tid);
        }
    }

    pub(crate) fn prompt_import_sql_script(
        &mut self,
        connection_id: String,
        database: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.db_ui.script_job_id.is_some() {
            "已有 SQL 脚本正在执行，请等待完成或先取消".clone_into(&mut self.status_line);
            return;
        }
        let Some(live) = self.db_ui.live_sessions.get(&connection_id) else {
            "请先连接数据库".clone_into(&mut self.status_line);
            return;
        };
        let sid = live.session.session_id.clone();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择要导入执行的 SQL 脚本".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                let jid = app.backend.run_sql_script_file(sid, database, path);
                app.db_ui.script_job_id = Some(jid);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn prompt_export_table_csv(
        &mut self,
        connection_id: String,
        database: String,
        table: String,
        options: lc_db::DbBrowseOptions,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.db_ui.live_sessions.get(&connection_id) else {
            return;
        };
        let sid = live.session.session_id.clone();
        let base_dir = dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        let default_name = format!("{table}.csv");
        let rx = cx.prompt_for_new_path(&base_dir, Some(&default_name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                app.backend
                    .export_table_all_csv(sid, database, table, options, path);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn prompt_save_text_file(
        &mut self,
        default_name: String,
        content: String,
        cx: &mut Context<Self>,
    ) {
        let base_dir = dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&base_dir, Some(&default_name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let res = std::fs::write(&path, content);
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_line = format!("已导出到 {}", path.display());
                    }
                    Err(err) => {
                        app.status_line = format!("导出失败: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_database_workbench(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.db_ui.focused_live();
        let has_live = !self.db_ui.live_sessions.is_empty();
        let banner = self.db_ui.script_banner.clone();

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .overflow_hidden()
            .child(self.render_db_topbar(cx))
            .when_some(banner, |d, (text, is_err)| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(8.0))
                        .px(spx(12.0))
                        .py(spx(5.0))
                        .bg(if is_err {
                            gpui::Hsla::from(danger()).alpha(0.14)
                        } else {
                            gpui::Hsla::from(accent()).alpha(0.12)
                        })
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(spx(11.5))
                                .text_color(if is_err { danger() } else { text_primary() })
                                .child(text),
                        )
                        .child(
                            IconButton::new("db-banner-close", "icons/close.svg")
                                .dims(20.0, 11.0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.db_ui.script_banner = None;
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(self.db_ui.nav_visible, |d| {
                        let nav_w = self.db_nav_width;
                        let resizing =
                            matches!(self.resize_drag, Some(crate::ui::ResizeDrag::DbNav { .. }));
                        d.child(self.render_db_nav_panel(cx)).child(
                            div()
                                .id("db-nav-resizer")
                                .group("db-nav-resizer")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(spx(6.0))
                                .h_full()
                                .flex_shrink_0()
                                .cursor_col_resize()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if ev.click_count >= 2 {
                                            this.db_nav_width = 268.0;
                                            this.resize_drag = None;
                                        } else {
                                            this.resize_drag = Some(crate::ui::ResizeDrag::DbNav {
                                                start_x: f32::from(ev.position.x),
                                                start_width: nav_w,
                                            });
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .w_full()
                                        .h_full()
                                        .child(div().w(spx(3.0)).h_full().bg(bg_panel()))
                                        .child(
                                            div()
                                                .w(px(if resizing { 2.0 } else { 1.0 }))
                                                .h_full()
                                                .bg(if resizing {
                                                    accent()
                                                } else {
                                                    border_subtle()
                                                })
                                                .group_hover("db-nav-resizer", |s| {
                                                    s.w(px(2.0)).bg(accent())
                                                }),
                                        )
                                        .child(div().flex_1().h_full()),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .child(if !has_live {
                                self.render_db_welcome(cx).into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .size_full()
                                    .overflow_hidden()
                                    .child(self.render_db_tab_bar(cx))
                                    .child(match self.db_ui.active_tab() {
                                        Some(DbTab::Query(q)) => {
                                            self.render_db_query_tab(q, cx).into_any_element()
                                        }
                                        Some(DbTab::Data(d)) => {
                                            self.render_db_table_workspace(d, cx).into_any_element()
                                        }
                                        None => div()
                                            .flex()
                                            .flex_1()
                                            .items_center()
                                            .justify_center()
                                            .text_size(spx(12.0))
                                            .text_color(text_secondary())
                                            .child("点击左侧表或顶部「+ 新建查询」开始工作")
                                            .into_any_element(),
                                    })
                                    .into_any_element()
                            }),
                    ),
            )
            .when_some(focused, |d, live| {
                let s = &live.session;
                let tunnel_txt = if s.via_tunnel == Some(true) {
                    "SSH 隧道"
                } else {
                    "直连"
                };
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(spx(22.0))
                        .px(spx(12.0))
                        .bg(bg_secondary())
                        .border_t_1()
                        .border_color(border_subtle())
                        .text_size(spx(10.5))
                        .text_color(text_secondary())
                        .child(format!(
                            "{} · {}:{} · {} · {}",
                            s.connection_name, s.host, s.port, tunnel_txt, s.server_version
                        ))
                        .child(format!(
                            "在线连接 {} · 打开标签 {}",
                            self.db_ui.live_sessions.len(),
                            self.db_ui.tabs.len()
                        )),
                )
            })
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_topbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focused = self.db_ui.focused_live();
        let live_count = self.db_ui.live_sessions.len();
        let script_running = self.db_ui.script_job_id.is_some();

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(spx(40.0))
            .flex_shrink_0()
            .px(spx(10.0))
            .gap(spx(8.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .min_w_0()
                    .child(
                        IconButton::new("db-nav-toggle", "icons/split-left.svg")
                            .active(self.db_ui.nav_visible)
                            .tooltip("展开/收起数据库导航")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.db_ui.nav_visible = !this.db_ui.nav_visible;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .text_color(text_primary())
                            .child("数据库"),
                    )
                    .when(live_count > 1, |d| {
                        let current_label = focused
                            .map(|l| l.session.connection_name.clone())
                            .unwrap_or_default();
                        d.child(
                            div()
                                .id("db-conn-switcher-btn")
                                .flex()
                                .items_center()
                                .gap(spx(5.0))
                                .px(spx(8.0))
                                .py(spx(3.0))
                                .rounded(spx(metrics::RADIUS))
                                .bg(bg_tertiary())
                                .border_1()
                                .border_color(border_subtle())
                                .hover(|s| s.bg(bg_hover()))
                                .cursor_pointer()
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.db_ui.show_conn_switcher = !this.db_ui.show_conn_switcher;
                                    cx.notify();
                                }))
                                .child(current_label)
                                .child(
                                    svg()
                                        .path("icons/chevron-down.svg")
                                        .size(spx(11.0))
                                        .text_color(icon_muted()),
                                ),
                        )
                    })
                    .when_some(focused, |d, live| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(6.0))
                                .pl(spx(8.0))
                                .border_l_1()
                                .border_color(border_subtle())
                                .child(div().size(spx(6.0)).rounded(spx(99.0)).bg(success()))
                                .child(
                                    div()
                                        .text_size(spx(11.5))
                                        .text_color(text_secondary())
                                        .child(format!(
                                            "{} · {}",
                                            live.session.connection_name,
                                            engine_label(live.session.engine)
                                        )),
                                ),
                        )
                    }),
            )
            .when_some(focused.cloned(), |d, live| {
                let cid_q = live.session.connection_id.clone();
                let cid_imp = live.session.connection_id.clone();
                let cid_disc = live.session.connection_id.clone();
                let imp_db = self
                    .db_ui
                    .active_tab()
                    .and_then(|t| match t {
                        DbTab::Query(q) if q.connection_id == cid_imp => q.database.clone(),
                        DbTab::Data(dt) if dt.connection_id == cid_imp => Some(dt.database.clone()),
                        _ => None,
                    })
                    .or_else(|| live.session.database.clone());

                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(6.0))
                        .flex_shrink_0()
                        .child(pill_btn("db-top-new-query", "+ 新建查询", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_db_query_tab(Some(cid_q.clone()), None, None, cx);
                                cx.notify();
                            }),
                        ))
                        .when(!script_running, |b| {
                            b.child(pill_btn("db-top-import-sql", "导入 SQL", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.prompt_import_sql_script(
                                        cid_imp.clone(),
                                        imp_db.clone(),
                                        cx,
                                    );
                                }),
                            ))
                        })
                        .when(script_running, |b| {
                            b.child(
                                div()
                                    .id("db-top-cancel-script")
                                    .px(spx(9.0))
                                    .py(spx(3.0))
                                    .rounded(spx(6.0))
                                    .bg(gpui::Hsla::from(danger()).alpha(0.18))
                                    .border_1()
                                    .border_color(danger())
                                    .cursor_pointer()
                                    .text_size(spx(11.5))
                                    .text_color(danger())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(jid) = this.db_ui.script_job_id.take() {
                                            this.backend.cancel_sql_script(&jid);
                                        }
                                        cx.notify();
                                    }))
                                    .child("取消导入"),
                            )
                        })
                        .child(
                            IconButton::new("db-top-disconnect", "icons/unplug.svg")
                                .tooltip("断开当前连接")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.disconnect_db_connection(&cid_disc);
                                    cx.notify();
                                })),
                        ),
                )
            })
    }

    fn render_db_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let has_conns = !self.db_ui.connections.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(spx(12.0))
            .p(spx(24.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(54.0))
                    .rounded(spx(14.0))
                    .bg(gpui::Hsla::from(accent()).alpha(0.14))
                    .border_1()
                    .border_color(gpui::Hsla::from(accent()).alpha(0.28))
                    .child(
                        svg()
                            .path("icons/database.svg")
                            .size(spx(26.0))
                            .text_color(accent()),
                    ),
            )
            .child(
                div()
                    .text_size(spx(18.0))
                    .text_color(text_primary())
                    .child(if has_conns {
                        "选择一个数据库连接"
                    } else {
                        "暂无数据库连接"
                    }),
            )
            .child(
                div()
                    .text_size(spx(12.5))
                    .text_color(text_secondary())
                    .child(if has_conns {
                        "在左侧点击任意连接即可同时维护多个在线会话、多标签 SQL 与表数据"
                    } else {
                        "新建 MySQL 或 PostgreSQL 连接（支持 SSH 隧道）后即可浏览库表与执行查询"
                    }),
            )
            .child(if has_conns && !self.db_ui.nav_visible {
                pill_btn("db-welcome-open-nav", "展开数据库导航", true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.db_ui.nav_visible = true;
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                pill_btn("db-welcome-new-conn", "+ 新建连接", true)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_new_db_connection_modal(window, cx);
                    }))
                    .into_any_element()
            })
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let distinct_conns: HashSet<&str> =
            self.db_ui.tabs.iter().map(DbTab::connection_id).collect();
        let show_conn_chip = distinct_conns.len() > 1;
        let active_id = self.db_ui.active_tab_id.as_deref();
        let renaming_id = self.db_ui.renaming_tab_id.as_deref();

        let mut bar = div()
            .id("db-tab-bar")
            .flex()
            .items_center()
            .gap(px(2.0))
            .h(spx(34.0))
            .flex_shrink_0()
            .px(spx(6.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .overflow_x_scroll();

        for (idx, tab) in self.db_ui.tabs.iter().enumerate() {
            let tid = tab.id().to_owned();
            let tid_close = tid.clone();
            let tid_ren = tid.clone();
            let tid_ctx = tid.clone();
            let is_active = active_id == Some(tab.id());
            let is_query = matches!(tab, DbTab::Query(_));
            let is_renaming = is_query && renaming_id == Some(tab.id());
            let (is_tx, is_dirty) = match tab {
                DbTab::Query(q) => (q.in_transaction, q.dirty),
                DbTab::Data(d) => (false, !d.dirty_rows.is_empty()),
            };
            let icon = if is_query {
                "icons/file-code.svg"
            } else {
                "icons/table.svg"
            };
            let title_str = tab.title().to_owned();
            let title_for_rename = title_str.clone();
            let conn_chip =
                show_conn_chip.then(|| self.db_ui.connection_name_of(tab.connection_id()));

            bar = bar.child(
                div()
                    .id(("db-tab-item", idx))
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .h(spx(27.0))
                    .px(spx(9.0))
                    .rounded(spx(6.0))
                    .flex_shrink_0()
                    .max_w(spx(220.0))
                    .bg(if is_active {
                        bg_active_pill()
                    } else {
                        bg_secondary()
                    })
                    .border_1()
                    .border_color(if is_active {
                        gpui::Hsla::from(border_color())
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| if is_active { s } else { s.bg(bg_hover()) })
                    .cursor_pointer()
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.db_ui.tab_menu = Some((tid_ctx.clone(), ev.position));
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                            if is_query && ev.click_count >= 2 {
                                this.db_ui.renaming_tab_id = Some(tid_ren.clone());
                                this.db_ui.rename_draft.clone_from(&title_for_rename);
                                this.set_input_value(
                                    InputId::DbTabRename,
                                    title_for_rename.clone(),
                                    cx,
                                );
                                this.focus_input(InputId::DbTabRename, window, cx);
                            } else {
                                this.activate_db_tab(tid.clone(), cx);
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        svg()
                            .path(icon)
                            .size(spx(12.0))
                            .flex_shrink_0()
                            .text_color(if is_active { accent() } else { icon_muted() }),
                    )
                    .child(if is_renaming {
                        div()
                            .w(spx(110.0))
                            .child(self.input_view(InputId::DbTabRename))
                            .into_any_element()
                    } else {
                        div()
                            .truncate()
                            .text_size(spx(11.5))
                            .text_color(if is_active {
                                text_primary()
                            } else {
                                text_secondary()
                            })
                            .child(title_str)
                            .into_any_element()
                    })
                    .when_some(conn_chip, |d, cname| {
                        d.child(
                            div()
                                .px(spx(4.0))
                                .rounded(spx(3.0))
                                .bg(bg_tertiary())
                                .text_size(spx(9.5))
                                .text_color(text_secondary())
                                .child(cname),
                        )
                    })
                    .when(is_tx, |d| {
                        d.child(
                            div()
                                .px(spx(4.0))
                                .rounded(spx(3.0))
                                .bg(gpui::Hsla::from(warning()).alpha(0.2))
                                .text_size(spx(9.0))
                                .text_color(warning())
                                .child("TX"),
                        )
                    })
                    .when(!is_tx && is_dirty, |d| {
                        d.child(div().size(spx(6.0)).rounded(spx(99.0)).bg(warning()))
                    })
                    .child(
                        div()
                            .id(("db-tab-close", idx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(16.0))
                            .rounded(spx(3.0))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_db_tab(&tid_close, cx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(10.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            );
        }

        bar.child(
            div()
                .id("db-tab-add-btn")
                .flex()
                .items_center()
                .justify_center()
                .size(spx(26.0))
                .rounded(spx(6.0))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(|s| s.bg(bg_hover()))
                .tooltip(make_tooltip("新建 SQL 查询"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_db_query_tab(None, None, None, cx);
                    cx.notify();
                }))
                .child(
                    svg()
                        .path("icons/plus.svg")
                        .size(spx(13.0))
                        .text_color(icon_muted()),
                ),
        )
    }

    pub(crate) fn open_new_db_connection_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_active_db_popovers();
        self.db_ui.modal = DbConnectionModal {
            open: true,
            editing_id: None,
            active_tab: DbModalTab::Main,
            engine: DbEngine::Mysql,
            host: "127.0.0.1".to_owned(),
            port: "3306".to_owned(),
            username: "root".to_owned(),
            show_password: false,
            ssl: false,
            testing: false,
            test_hint: None,
            url_import: String::new(),
            url_import_hint: None,
            ..DbConnectionModal::default()
        };
        self.sync_db_modal_inputs(cx);
        self.focus_input(InputId::DbModalName, window, cx);
        cx.notify();
    }

    pub(crate) fn open_edit_db_connection_modal(
        &mut self,
        cfg: &DbConnectionConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_active_db_popovers();
        self.db_ui.modal = DbConnectionModal {
            open: true,
            editing_id: Some(cfg.id.clone()),
            active_tab: DbModalTab::Main,
            engine: cfg.engine,
            name: cfg.name.clone(),
            group: cfg.group.clone().unwrap_or_default(),
            host: cfg.host.clone(),
            port: cfg.resolved_port().to_string(),
            username: cfg.username.clone(),
            password: String::new(),
            show_password: false,
            database: cfg.database.clone().unwrap_or_default(),
            ssl: cfg.ssl.unwrap_or(false),
            ssh_connection_id: cfg.ssh_connection_id.clone(),
            testing: false,
            test_hint: None,
            url_import: String::new(),
            url_import_hint: None,
        };
        self.sync_db_modal_inputs(cx);
        self.focus_input(InputId::DbModalName, window, cx);
        cx.notify();
    }

    pub(crate) fn submit_create_database(&mut self) {
        let Some(m) = self.db_ui.create_db_modal.take() else {
            return;
        };
        let name = m.name.trim().to_owned();
        if name.is_empty() {
            "请输入数据库名称".clone_into(&mut self.status_line);
            self.db_ui.create_db_modal = Some(m);
            return;
        }
        let Some(live) = self.db_ui.live_sessions.get(&m.connection_id) else {
            "数据库连接已断开".clone_into(&mut self.status_line);
            return;
        };
        self.backend
            .create_db_database(m.connection_id, live.session.session_id.clone(), name);
    }

    pub(crate) fn render_db_overlays(
        &self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if self.db_ui.show_conn_switcher {
            return Some(
                self.render_db_conn_switcher_menu(viewport, cx)
                    .into_any_element(),
            );
        }
        if let Some(menu) = &self.db_ui.nav_menu {
            return Some(
                self.render_db_nav_context_menu(menu, viewport, cx)
                    .into_any_element(),
            );
        }
        if let Some(menu) = &self.db_ui.cell_menu {
            return Some(
                self.render_db_cell_context_menu(menu, viewport, cx)
                    .into_any_element(),
            );
        }
        if let Some((tid, pos)) = &self.db_ui.tab_menu {
            return Some(
                self.render_db_tab_context_menu(tid, *pos, viewport, cx)
                    .into_any_element(),
            );
        }
        None
    }

    fn render_db_tab_context_menu(
        &self,
        tab_id: &str,
        pos: gpui::Point<gpui::Pixels>,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tid_cur = tab_id.to_owned();
        let other_ids: Vec<String> = self
            .db_ui
            .tabs
            .iter()
            .filter(|t| t.id() != tab_id)
            .map(|t| t.id().to_owned())
            .collect();
        let right_ids: Vec<String> = self
            .db_ui
            .tabs
            .iter()
            .position(|t| t.id() == tab_id)
            .map(|idx| {
                self.db_ui
                    .tabs
                    .iter()
                    .skip(idx + 1)
                    .map(|t| t.id().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        let all_ids: Vec<String> = self.db_ui.tabs.iter().map(|t| t.id().to_owned()).collect();
        let has_others = !other_ids.is_empty();
        let has_right = !right_ids.is_empty();

        let mut card = crate::ui::menu_container("db-tab-ctx-menu", 172.0, viewport).child(
            crate::ui::menu_item(
                "db-tab-ctx-close",
                "icons/close.svg",
                "关闭当前标签",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.tab_menu = None;
                    this.close_db_tab(&tid_cur, cx);
                    cx.notify();
                }),
            ),
        );
        if has_others {
            card = card.child(crate::ui::menu_item(
                "db-tab-ctx-others",
                "icons/close.svg",
                "关闭其他标签",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.tab_menu = None;
                    for id in &other_ids {
                        this.close_db_tab(id, cx);
                    }
                    cx.notify();
                }),
            ));
        }
        if has_right {
            card = card.child(crate::ui::menu_item(
                "db-tab-ctx-right",
                "icons/chevron-right.svg",
                "关闭右侧标签",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.tab_menu = None;
                    for id in &right_ids {
                        this.close_db_tab(id, cx);
                    }
                    cx.notify();
                }),
            ));
        }
        card = card
            .child(crate::ui::menu_divider())
            .child(crate::ui::menu_item(
                "db-tab-ctx-all",
                "icons/trash.svg",
                "关闭全部标签",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.db_ui.tab_menu = None;
                    for id in &all_ids {
                        this.close_db_tab(id, cx);
                    }
                    cx.notify();
                }),
            ));

        crate::ui::context_menu(
            "db-tab-ctx-backdrop",
            pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.db_ui.tab_menu = None;
                cx.notify();
            }),
        )
    }

    pub(crate) fn render_db_modals(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        if self.db_ui.modal.open {
            out.push(self.render_db_connection_modal(cx).into_any_element());
        }
        if let Some(m) = &self.db_ui.create_db_modal {
            out.push(
                self.render_db_create_database_modal(m, cx)
                    .into_any_element(),
            );
        }
        if let Some(m) = &self.db_ui.drop_confirm_modal {
            out.push(self.render_db_drop_confirm_modal(m, cx).into_any_element());
        }
        if let Some(m) = &self.db_ui.dangerous_sql_modal {
            out.push(self.render_db_dangerous_sql_modal(m, cx).into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{DbOutputTab, DbQueryTabState, DbQueryVisibleCache};
    use lc_db::DbQueryResult;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn sample_query_tab() -> DbQueryTabState {
        DbQueryTabState {
            id: "q1".to_owned(),
            connection_id: "c1".to_owned(),
            title: "查询 1".to_owned(),
            database: None,
            sql: "SELECT id, name FROM users".to_owned(),
            dirty: false,
            saved_query_id: None,
            loading: false,
            query_id: None,
            in_transaction: false,
            tx_started_at_ms: None,
            read_only: false,
            max_rows: 1000,
            timeout_ms: 30_000,
            output_tab: DbOutputTab::Result,
            result: None,
            result_revision: 1,
            error: None,
            sort_col: None,
            sort_asc: true,
            result_filter: String::new(),
            show_db_picker: false,
            db_picker_filter: String::new(),
            show_saved_picker: false,
            show_settings_popover: false,
            editor_height: 170.0,
            grid_scroll: gpui::UniformListScrollHandle::new(),
            visible_cache: RefCell::new(DbQueryVisibleCache::default()),
        }
    }

    fn make_row(id: i64, name: &str) -> BTreeMap<String, serde_json::Value> {
        let mut m = BTreeMap::new();
        m.insert("id".to_owned(), json!(id));
        m.insert("name".to_owned(), json!(name));
        m
    }

    #[test]
    fn query_visible_indices_cache_hits_and_invalidates() {
        let mut tab = sample_query_tab();
        let res = DbQueryResult {
            columns: vec!["id".to_owned(), "name".to_owned()],
            rows: vec![
                make_row(3, "Charlie"),
                make_row(1, "Alice"),
                make_row(2, "Bob"),
            ],
            row_count: 3,
            affected_rows: None,
            duration_ms: 5,
            truncated: false,
            has_result_set: true,
        };

        let first = tab.visible_indices(&res);
        let second = tab.visible_indices(&res);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(*first, vec![0, 1, 2]);

        // Sorting invalidates cache and sorts ascending by id
        tab.sort_col = Some(0);
        tab.sort_asc = true;
        let sorted_asc = tab.visible_indices(&res);
        assert!(!Arc::ptr_eq(&first, &sorted_asc));
        assert_eq!(*sorted_asc, vec![1, 2, 0]);
        assert!(Arc::ptr_eq(&sorted_asc, &tab.visible_indices(&res)));

        // Descending sort invalidates cache
        tab.sort_asc = false;
        let sorted_desc = tab.visible_indices(&res);
        assert_eq!(*sorted_desc, vec![0, 2, 1]);

        // Filter invalidates cache
        tab.result_filter = "ali".to_owned();
        let filtered = tab.visible_indices(&res);
        assert_eq!(*filtered, vec![1]);

        // Result revision bump invalidates cache
        tab.result_revision += 1;
        let refreshed = tab.visible_indices(&res);
        assert!(!Arc::ptr_eq(&filtered, &refreshed));
        assert_eq!(*refreshed, vec![1]);
    }
}
