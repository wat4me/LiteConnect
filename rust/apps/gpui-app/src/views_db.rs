use crate::app::{ActiveInputField, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use crate::ui::{badge_pill, divider_h, icon_btn, modal_backdrop, pill_btn, text_input_display};
use gpui::{
    ClipboardItem, Context, MouseButton, MouseDownEvent, SharedString, div, prelude::*, px, rgb,
    svg,
};
use lc_db::sql_util::{quote_mysql_ident, quote_pg_ident, split_pg_table};
use lc_db::{
    DbColumnInfo, DbConnectionConfig, DbEngine, DbQueryResult, DbSessionInfo, DbTableInfo,
};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbTableViewMode {
    Data,
    Structure,
    Ddl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbOutputTab {
    #[default]
    Result,
    History,
}

#[derive(Debug, Clone)]
pub struct DbHistoryEntry {
    pub sql: String,
    pub database: Option<String>,
    pub ok: bool,
    pub duration_ms: u64,
    pub rows: usize,
}

#[derive(Debug, Default)]
pub struct DbConnectionModal {
    pub open: bool,
    pub editing_id: Option<String>,
    pub engine: DbEngine,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub database: String,
    pub ssh_connection_id: Option<String>,
}

#[derive(Debug)]
pub struct DbWorkbenchState {
    pub connections: Vec<DbConnectionConfig>,
    pub active_session: Option<DbSessionInfo>,
    pub databases: Vec<String>,
    pub selected_database: Option<String>,
    pub tables: Vec<DbTableInfo>,
    pub selected_table: Option<String>,
    pub table_view_mode: DbTableViewMode,
    pub table_columns: Vec<DbColumnInfo>,
    pub table_ddl: String,
    pub sql_input: String,
    pub grid_columns: Vec<String>,
    pub grid_rows: Vec<BTreeMap<String, Value>>,
    pub grid_meta: String,
    pub grid_error: Option<String>,
    pub browse_page: u64,
    pub browse_has_next: bool,
    pub modal: DbConnectionModal,
    pub nav_search: String,
    pub table_filter: String,
    pub result_filter: String,
    pub output_tab: DbOutputTab,
    pub sort_col: Option<usize>,
    pub sort_asc: bool,
    pub query_history: Vec<DbHistoryEntry>,
    preserve_table_on_next_result: bool,
}

impl DbWorkbenchState {
    pub fn new(connections: Vec<DbConnectionConfig>) -> Self {
        Self {
            connections,
            active_session: None,
            databases: Vec::new(),
            selected_database: None,
            tables: Vec::new(),
            selected_table: None,
            table_view_mode: DbTableViewMode::Data,
            table_columns: Vec::new(),
            table_ddl: String::new(),
            sql_input: "SELECT 1;".to_owned(),
            grid_columns: Vec::new(),
            grid_rows: Vec::new(),
            grid_meta: "在左侧选择一个连接，浏览库表或运行 SQL 查询".to_owned(),
            grid_error: None,
            browse_page: 1,
            browse_has_next: false,
            modal: DbConnectionModal {
                engine: DbEngine::Mysql,
                host: "127.0.0.1".to_owned(),
                port: "3306".to_owned(),
                username: "root".to_owned(),
                ..DbConnectionModal::default()
            },
            nav_search: String::new(),
            table_filter: String::new(),
            result_filter: String::new(),
            output_tab: DbOutputTab::Result,
            sort_col: None,
            sort_asc: true,
            query_history: Vec::new(),
            preserve_table_on_next_result: false,
        }
    }

    pub fn apply_query_result(&mut self, res: DbQueryResult) {
        self.grid_error = None;
        self.grid_columns = res.columns;
        self.grid_rows = res.rows;
        if self.preserve_table_on_next_result {
            self.preserve_table_on_next_result = false;
        } else {
            self.selected_table = None;
        }
        self.table_view_mode = DbTableViewMode::Data;
        self.output_tab = DbOutputTab::Result;
        self.browse_has_next = false;
        self.sort_col = None;
        self.sort_asc = true;
        self.grid_meta = if res.has_result_set {
            format!(
                "返回 {} 行{} · {} ms",
                res.row_count,
                if res.truncated { "（已截断）" } else { "" },
                res.duration_ms
            )
        } else {
            format!(
                "执行成功 · 影响 {} 行 · {} ms",
                res.affected_rows.unwrap_or(0),
                res.duration_ms
            )
        };
    }
}

impl LiteConnectGpuiApp {
    pub(crate) fn apply_db_table_filter(&mut self) {
        let (Some(sess), Some(db), Some(tbl)) = (
            &self.db_ui.active_session,
            &self.db_ui.selected_database,
            &self.db_ui.selected_table,
        ) else {
            return;
        };
        let where_expr = strip_leading_where(&self.db_ui.table_filter).to_owned();
        if where_expr.is_empty() {
            self.db_ui.browse_page = 1;
            self.db_ui.sort_col = None;
            self.db_ui.sort_asc = true;
            self.db_ui.preserve_table_on_next_result = false;
            self.browse_db_page(1);
            return;
        }

        let target = match sess.engine {
            DbEngine::Mysql => format!("{}.{}", quote_mysql_ident(db), quote_mysql_ident(tbl)),
            DbEngine::Postgres | DbEngine::Oracle => {
                let (schema, table_name) = split_pg_table(tbl);
                format!("{}.{}", quote_pg_ident(schema), quote_pg_ident(table_name))
            }
        };
        let sql = format!("SELECT * FROM {target} WHERE ({where_expr}) LIMIT 100");
        let sid = sess.session_id.clone();
        let db_name = db.clone();
        self.db_ui.grid_error = None;
        self.db_ui.output_tab = DbOutputTab::Result;
        self.db_ui.sort_col = None;
        self.db_ui.sort_asc = true;
        self.db_ui.preserve_table_on_next_result = true;
        "正在按条件筛选…".clone_into(&mut self.db_ui.grid_meta);
        self.backend.run_db_query(sid, sql, Some(db_name));
    }

    pub(crate) fn record_db_history(
        &mut self,
        sql: String,
        ok: bool,
        duration_ms: u64,
        rows: usize,
    ) {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return;
        }
        let sql_entry = if trimmed.len() == sql.len() {
            sql
        } else {
            trimmed.to_owned()
        };
        self.db_ui.query_history.insert(
            0,
            DbHistoryEntry {
                sql: sql_entry,
                database: self.db_ui.selected_database.clone(),
                ok,
                duration_ms,
                rows,
            },
        );
        self.db_ui.query_history.truncate(40);
    }

    pub(crate) fn execute_explain_sql(&mut self) {
        let Some(sess) = &self.db_ui.active_session else {
            "请先点击左侧数据库连接".clone_into(&mut self.status_line);
            return;
        };
        let raw = self.db_ui.sql_input.trim().trim_end_matches(';').trim();
        if raw.is_empty() {
            "请先输入 SQL 语句".clone_into(&mut self.status_line);
            return;
        }
        let explain_sql = if raw
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("explain"))
        {
            raw.to_owned()
        } else {
            format!("EXPLAIN {raw}")
        };
        let sid = sess.session_id.clone();
        let db_name = self.db_ui.selected_database.clone();
        self.db_ui.grid_error = None;
        self.db_ui.output_tab = DbOutputTab::Result;
        self.db_ui.sort_col = None;
        self.db_ui.sort_asc = true;
        self.db_ui.preserve_table_on_next_result = false;
        "正在生成执行计划…".clone_into(&mut self.db_ui.grid_meta);
        self.backend.run_db_query(sid, explain_sql, db_name);
    }

    fn disconnect_active_db(&mut self) {
        if let Some(sess) = self.db_ui.active_session.take() {
            let mgr = self.backend.db_manager.clone();
            let sid = sess.session_id;
            self.backend.rt.spawn(async move {
                mgr.disconnect(&sid).await;
            });
            self.status_line = format!("已断开数据库连接 {}", sess.connection_name);
        }
        self.db_ui.databases.clear();
        self.db_ui.selected_database = None;
        self.db_ui.tables.clear();
        self.db_ui.selected_table = None;
        self.db_ui.table_columns.clear();
        self.db_ui.table_ddl.clear();
        self.db_ui.table_filter.clear();
        self.db_ui.result_filter.clear();
        self.db_ui.grid_columns.clear();
        self.db_ui.grid_rows.clear();
        self.db_ui.grid_error = None;
        self.db_ui.sort_col = None;
        self.db_ui.sort_asc = true;
        self.db_ui.browse_page = 1;
        self.db_ui.browse_has_next = false;
        self.db_ui.preserve_table_on_next_result = false;
        "在左侧选择一个连接，浏览库表或运行 SQL 查询".clone_into(&mut self.db_ui.grid_meta);
    }

    pub(crate) fn render_database_workbench(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let show_where = db_state.output_tab == DbOutputTab::Result
            && db_state.selected_table.is_some()
            && db_state.table_view_mode == DbTableViewMode::Data;

        let body = match db_state.output_tab {
            DbOutputTab::History => self.render_db_history_panel(cx).into_any_element(),
            DbOutputTab::Result => match db_state.table_view_mode {
                DbTableViewMode::Data => self.render_db_data_section(cx).into_any_element(),
                DbTableViewMode::Structure => {
                    Self::render_db_structure_grid(db_state).into_any_element()
                }
                DbTableViewMode::Ddl => div()
                    .id("db-ddl-scroll")
                    .flex_1()
                    .p(px(14.0))
                    .overflow_y_scroll()
                    .font_family("Cascadia Mono")
                    .text_size(px(12.5))
                    .text_color(text_primary())
                    .child(if db_state.table_ddl.is_empty() {
                        "暂无建表语句".to_owned()
                    } else {
                        db_state.table_ddl.clone()
                    })
                    .into_any_element(),
            },
        };

        div()
            .flex()
            .size_full()
            .child(self.render_db_nav_panel(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_db_sql_bar(cx))
                    .child(self.render_db_meta_strip(cx))
                    .when(show_where, |d| d.child(self.render_db_where_bar(cx)))
                    .child(body),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_nav_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let search_focused = self.active_field == ActiveInputField::DbNavSearch;
        let (search_text, search_color) = text_input_display(
            &db_state.nav_search,
            "搜索连接、库或表…",
            search_focused,
            false,
        );
        let search_q = db_state.nav_search.trim().to_lowercase();

        let search_bar = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(26.0))
            .px(px(7.0))
            .rounded(px(5.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(if search_focused {
                accent()
            } else {
                border_subtle()
            })
            .child(
                svg()
                    .path("icons/search.svg")
                    .size(px(11.0))
                    .text_color(text_secondary()),
            )
            .child(
                div()
                    .id("db-nav-search-input")
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .cursor_text()
                    .text_size(px(11.0))
                    .text_color(search_color)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::DbNavSearch;
                        cx.notify();
                    }))
                    .child(search_text),
            )
            .when(!db_state.nav_search.is_empty(), |d| {
                d.child(
                    icon_btn(
                        "db-nav-search-clear",
                        "icons/close.svg",
                        16.0,
                        10.0,
                        false,
                        text_secondary(),
                    )
                    .tooltip(crate::ui::make_tooltip("清空搜索"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.db_ui.nav_search.clear();
                        cx.notify();
                    })),
                )
            });

        let mut tree = div()
            .id("db-left-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(4.0))
            .overflow_y_scroll();

        let mut visible_conn_count = 0_usize;
        for (i, conn) in db_state.connections.iter().enumerate() {
            let is_connected = db_state
                .active_session
                .as_ref()
                .is_some_and(|s| s.connection_id == conn.id);
            let eng_badge = engine_badge(conn.engine);
            let matches_conn = search_q.is_empty()
                || is_connected
                || conn.name.to_lowercase().contains(&search_q)
                || conn.host.to_lowercase().contains(&search_q)
                || eng_badge.to_lowercase().contains(&search_q);
            if matches_conn {
                visible_conn_count += 1;
                tree = tree.child(Self::render_db_conn_row(i, conn, is_connected, cx));
            }
        }

        if db_state.connections.is_empty() {
            tree = tree.child(
                div()
                    .px(px(6.0))
                    .py(px(10.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child("暂无保存的数据库连接"),
            );
        } else if visible_conn_count == 0 && db_state.active_session.is_none() {
            tree = tree.child(
                div()
                    .px(px(6.0))
                    .py(px(10.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child("未找到匹配项"),
            );
        }

        if let Some(sess) = &db_state.active_session {
            tree = tree.child(self.render_db_schema_tree(sess, &search_q, cx));
        }

        div()
            .flex()
            .flex_col()
            .w(px(260.0))
            .h_full()
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .child("数据库导航"),
                    )
                    .child(
                        pill_btn("db-new-conn-btn", "+ 新建连接", true).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.db_ui.modal = DbConnectionModal {
                                    open: true,
                                    editing_id: None,
                                    engine: DbEngine::Mysql,
                                    host: "127.0.0.1".to_owned(),
                                    port: "3306".to_owned(),
                                    username: "root".to_owned(),
                                    ..DbConnectionModal::default()
                                };
                                this.active_field = ActiveInputField::DbModalName;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(search_bar)
            .child(tree)
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_conn_row(
        i: usize,
        conn: &DbConnectionConfig,
        is_connected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let cid = conn.id.clone();
        let cid_del = conn.id.clone();
        let edit_cfg = conn.clone();
        let eng_badge = engine_badge(conn.engine);

        div()
            .id(("db-conn-item", i))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(if is_connected {
                bg_active_pill()
            } else {
                bg_primary()
            })
            .border_1()
            .border_color(if is_connected {
                accent()
            } else {
                border_subtle()
            })
            .hover(|s| s.bg(bg_hover()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                "正在连接数据库…".clone_into(&mut this.status_line);
                this.backend.connect_db(cid.clone());
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(badge_pill(eng_badge, accent()))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .child(conn.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.5))
                            .text_color(text_secondary())
                            .child(format!("{}:{}", conn.host, conn.resolved_port())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .when(is_connected, |d| {
                        d.child(
                            icon_btn(
                                ("db-disc-conn", i),
                                "icons/stop.svg",
                                20.0,
                                11.0,
                                false,
                                warning(),
                            )
                            .tooltip(crate::ui::make_tooltip("断开连接"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.disconnect_active_db();
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        icon_btn(
                            ("db-edit-conn", i),
                            "icons/edit.svg",
                            20.0,
                            11.0,
                            false,
                            icon_muted(),
                        )
                        .tooltip(crate::ui::make_tooltip("编辑连接"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.db_ui.modal = DbConnectionModal {
                                open: true,
                                editing_id: Some(edit_cfg.id.clone()),
                                engine: edit_cfg.engine,
                                name: edit_cfg.name.clone(),
                                host: edit_cfg.host.clone(),
                                port: edit_cfg.resolved_port().to_string(),
                                username: edit_cfg.username.clone(),
                                password: String::new(),
                                database: edit_cfg.database.clone().unwrap_or_default(),
                                ssh_connection_id: edit_cfg.ssh_connection_id.clone(),
                            };
                            this.active_field = ActiveInputField::DbModalName;
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .id(("db-del-conn", i))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0x0046_2929)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let was_active = this
                                    .db_ui
                                    .active_session
                                    .as_ref()
                                    .is_some_and(|s| s.connection_id == cid_del);
                                if this.backend.delete_db_connection(&cid_del).is_ok() {
                                    this.db_ui.connections = this.backend.list_db_connections();
                                    if was_active {
                                        this.disconnect_active_db();
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/trash.svg")
                                    .size(px(11.0))
                                    .text_color(danger()),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_schema_tree(
        &self,
        sess: &DbSessionInfo,
        search_q: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let mut section = div().flex().flex_col().gap(px(4.0));

        section = section.child(div().my(px(4.0)).child(divider_h()));
        section = section.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(2.0))
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(11.0))
                        .text_color(success())
                        .child(format!(
                            "● {} ({})",
                            sess.connection_name,
                            if sess.via_tunnel == Some(true) {
                                "SSH 隧道"
                            } else {
                                "直连"
                            }
                        )),
                ),
        );

        let mut shown_dbs = 0_usize;
        for (di, db_name) in db_state.databases.iter().enumerate() {
            let is_sel = db_state.selected_database.as_deref() == Some(db_name.as_str());
            let db_matches = search_q.is_empty() || db_name.to_lowercase().contains(search_q);
            let matching_tables: Vec<(usize, &DbTableInfo)> = if is_sel {
                db_state
                    .tables
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        db_matches
                            || t.name.to_lowercase().contains(search_q)
                            || t.comment.to_lowercase().contains(search_q)
                    })
                    .collect()
            } else {
                Vec::new()
            };

            if !db_matches && matching_tables.is_empty() {
                continue;
            }
            shown_dbs += 1;

            let sid = sess.session_id.clone();
            let sid_refresh = sess.session_id.clone();
            let name_click = db_name.clone();
            let name_refresh = db_name.clone();

            section = section.child(
                div()
                    .id(("db-schema-row", di))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(is_sel, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.db_ui.selected_database = Some(name_click.clone());
                        this.backend.load_db_tables(sid.clone(), name_click.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                svg()
                                    .path("icons/database.svg")
                                    .size(px(12.0))
                                    .text_color(if is_sel { accent() } else { icon_muted() }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .text_color(if is_sel {
                                        text_primary()
                                    } else {
                                        text_secondary()
                                    })
                                    .child(db_name.clone()),
                            ),
                    )
                    .when(is_sel, |d| {
                        d.child(
                            icon_btn(
                                ("db-refresh-tbls", di),
                                "icons/refresh.svg",
                                18.0,
                                11.0,
                                false,
                                icon_muted(),
                            )
                            .tooltip(crate::ui::make_tooltip("刷新表列表"))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.status_line =
                                        format!("正在刷新库 {name_refresh} 的表列表…");
                                    this.backend
                                        .load_db_tables(sid_refresh.clone(), name_refresh.clone());
                                    cx.notify();
                                },
                            )),
                        )
                    }),
            );

            if is_sel {
                for (ti, tbl) in matching_tables {
                    let sid_t = sess.session_id.clone();
                    let db_t = db_name.clone();
                    let tbl_name = tbl.name.clone();
                    let is_tbl = db_state.selected_table.as_deref() == Some(tbl.name.as_str());
                    let row_badge = tbl.rows.and_then(format_row_count);

                    section = section.child(
                        div()
                            .id(("db-tbl-row", ti))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(5.0))
                            .pl(px(22.0))
                            .pr(px(6.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(is_tbl, |d| d.bg(bg_tertiary()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.db_ui.browse_page = 1;
                                this.db_ui.table_filter.clear();
                                this.db_ui.sort_col = None;
                                this.db_ui.sort_asc = true;
                                this.db_ui.output_tab = DbOutputTab::Result;
                                this.db_ui.table_view_mode = DbTableViewMode::Data;
                                this.db_ui.preserve_table_on_next_result = false;
                                this.backend.browse_db_table(
                                    sid_t.clone(),
                                    db_t.clone(),
                                    tbl_name.clone(),
                                    1,
                                );
                                this.backend.load_db_table_structure(
                                    sid_t.clone(),
                                    db_t.clone(),
                                    tbl_name.clone(),
                                );
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .flex_1()
                                    .overflow_hidden()
                                    .child(svg().path("icons/table.svg").size(px(11.0)).text_color(
                                        if is_tbl { accent() } else { text_secondary() },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(11.5))
                                            .text_color(text_primary())
                                            .child(tbl.name.clone()),
                                    ),
                            )
                            .when_some(row_badge, |d, count_str| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family("Cascadia Mono")
                                        .text_size(px(10.0))
                                        .text_color(text_secondary())
                                        .child(count_str),
                                )
                            }),
                    );
                }
            }
        }

        if !search_q.is_empty() && shown_dbs == 0 {
            section = section.child(
                div()
                    .px(px(6.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child("未找到匹配的库或表"),
            );
        }

        section
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_sql_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let sql_focused = self.active_field == ActiveInputField::DbSql;
        let (sql_display, sql_color) = text_input_display(
            &db_state.sql_input,
            "输入 SQL 语句，按 Ctrl+Enter 或点击执行…",
            sql_focused,
            false,
        );

        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .p(px(10.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("db-sql-editor")
                    .flex_1()
                    .min_h(px(36.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if sql_focused {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .cursor_text()
                    .font_family("Cascadia Mono")
                    .text_size(px(12.5))
                    .text_color(sql_color)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::DbSql;
                        cx.notify();
                    }))
                    .child(sql_display),
            )
            .child(
                div()
                    .id("db-run-sql-btn")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(34.0))
                    .px(px(13.0))
                    .rounded(px(7.0))
                    .bg(accent())
                    .hover(|s| s.bg(accent_hover()))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(accent_text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.db_ui.output_tab = DbOutputTab::Result;
                        this.db_ui.preserve_table_on_next_result = false;
                        this.execute_current_sql();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/play.svg")
                            .size(px(12.0))
                            .text_color(accent_text()),
                    )
                    .child("执行 SQL"),
            )
            .child(
                div()
                    .id("db-explain-sql-btn")
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .h(px(34.0))
                    .px(px(11.0))
                    .rounded(px(7.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_active_pill()))
                    .border_1()
                    .border_color(border_subtle())
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.execute_explain_sql();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/activity.svg")
                            .size(px(12.0))
                            .text_color(accent()),
                    )
                    .child("执行计划 (EXPLAIN)"),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_meta_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let out_tab = db_state.output_tab;
        let history_count = db_state.query_history.len();
        let history_label = format!("历史 ({history_count})");

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(Self::db_output_tab_pill(
                                "db-out-result",
                                "结果".to_owned(),
                                DbOutputTab::Result,
                                out_tab,
                                cx,
                            ))
                            .child(Self::db_output_tab_pill(
                                "db-out-history",
                                history_label,
                                DbOutputTab::History,
                                out_tab,
                                cx,
                            )),
                    )
                    .when(
                        out_tab == DbOutputTab::Result && db_state.selected_table.is_some(),
                        |d| {
                            let mode = db_state.table_view_mode;
                            d.child(div().h(px(12.0)).w(px(1.0)).bg(border_subtle()))
                                .child(Self::db_mode_tab("数据", DbTableViewMode::Data, mode, cx))
                                .child(Self::db_mode_tab(
                                    "表结构",
                                    DbTableViewMode::Structure,
                                    mode,
                                    cx,
                                ))
                                .child(Self::db_mode_tab(
                                    "建表 SQL",
                                    DbTableViewMode::Ddl,
                                    mode,
                                    cx,
                                ))
                        },
                    )
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .text_color(
                                if out_tab == DbOutputTab::Result && db_state.grid_error.is_some() {
                                    danger()
                                } else {
                                    text_secondary()
                                },
                            )
                            .child(if out_tab == DbOutputTab::History {
                                format!("共 {history_count} 条查询历史")
                            } else {
                                db_state
                                    .grid_error
                                    .clone()
                                    .unwrap_or_else(|| db_state.grid_meta.clone())
                            }),
                    ),
            )
            .when(
                out_tab == DbOutputTab::Result
                    && db_state.selected_table.is_some()
                    && db_state.table_view_mode == DbTableViewMode::Data,
                |d| {
                    let page = db_state.browse_page;
                    let has_next = db_state.browse_has_next;
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .when(page > 1, |b| {
                                b.child(
                                    div()
                                        .id("db-prev-page")
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.browse_db_page(page.saturating_sub(1).max(1));
                                            cx.notify();
                                        }))
                                        .child("上一页"),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(text_secondary())
                                    .child(format!("第 {page} 页")),
                            )
                            .when(has_next, |b| {
                                b.child(
                                    div()
                                        .id("db-next-page")
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(bg_tertiary())
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.browse_db_page(page.saturating_add(1));
                                            cx.notify();
                                        }))
                                        .child("下一页"),
                                )
                            }),
                    )
                },
            )
            .when(
                out_tab == DbOutputTab::History && !db_state.query_history.is_empty(),
                |d| {
                    d.child(
                        pill_btn("db-history-clear", "清空历史", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.db_ui.query_history.clear();
                                "已清空查询历史".clone_into(&mut this.status_line);
                                cx.notify();
                            },
                        )),
                    )
                },
            )
    }

    fn render_db_where_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let focused = self.active_field == ActiveInputField::DbTableFilter;
        let (display, color) = text_input_display(
            &db_state.table_filter,
            "输入筛选条件，如 id > 10 AND status = 'active'",
            focused,
            false,
        );

        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(6.0))
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(bg_tertiary())
                    .font_family("Cascadia Mono")
                    .text_size(px(10.5))
                    .text_color(accent())
                    .child("WHERE"),
            )
            .child(
                div()
                    .id("db-table-filter-input")
                    .flex_1()
                    .h(px(26.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .rounded(px(5.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .cursor_text()
                    .font_family("Cascadia Mono")
                    .text_size(px(11.5))
                    .text_color(color)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::DbTableFilter;
                        cx.notify();
                    }))
                    .child(display),
            )
            .child(
                pill_btn("db-table-filter-apply", "筛选", true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.apply_db_table_filter();
                        cx.notify();
                    },
                )),
            )
            .child(
                pill_btn("db-table-filter-clear", "清除", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.db_ui.table_filter.clear();
                        this.db_ui.sort_col = None;
                        this.db_ui.sort_asc = true;
                        this.db_ui.preserve_table_on_next_result = false;
                        this.browse_db_page(1);
                        cx.notify();
                    },
                )),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_grid_toolbar(
        &self,
        shown: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        let focused = self.active_field == ActiveInputField::DbResultFilter;
        let (display, color) = text_input_display(
            &db_state.result_filter,
            "在当前结果中快速筛选…",
            focused,
            false,
        );
        let is_filtering = !db_state.result_filter.trim().is_empty();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(5.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .w(px(260.0))
                            .h(px(24.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .bg(bg_primary())
                            .border_1()
                            .border_color(if focused { accent() } else { border_subtle() })
                            .child(
                                svg()
                                    .path("icons/search.svg")
                                    .size(px(11.0))
                                    .text_color(text_secondary()),
                            )
                            .child(
                                div()
                                    .id("db-result-filter-input")
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .cursor_text()
                                    .text_size(px(11.0))
                                    .text_color(color)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_field = ActiveInputField::DbResultFilter;
                                        cx.notify();
                                    }))
                                    .child(display),
                            )
                            .when(!db_state.result_filter.is_empty(), |d| {
                                d.child(
                                    icon_btn(
                                        "db-result-filter-clear",
                                        "icons/close.svg",
                                        16.0,
                                        10.0,
                                        false,
                                        text_secondary(),
                                    )
                                    .tooltip(crate::ui::make_tooltip("清空筛选"))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.db_ui.result_filter.clear();
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    )
                    .when(is_filtering, |d| {
                        d.child(
                            div()
                                .text_size(px(10.5))
                                .text_color(text_secondary())
                                .child(format!("显示 {shown} / {total} 行")),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("db-copy-csv-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let indices = compute_visible_row_indices(&this.db_ui);
                                let csv = serialize_grid_csv(
                                    &this.db_ui.grid_columns,
                                    &this.db_ui.grid_rows,
                                    &indices,
                                );
                                cx.write_to_clipboard(ClipboardItem::new_string(csv));
                                "已复制 CSV".clone_into(&mut this.status_line);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/copy.svg")
                                    .size(px(11.0))
                                    .text_color(icon_muted()),
                            )
                            .child("复制 CSV"),
                    )
                    .child(
                        div()
                            .id("db-copy-json-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let indices = compute_visible_row_indices(&this.db_ui);
                                let json = serialize_grid_json(
                                    &this.db_ui.grid_columns,
                                    &this.db_ui.grid_rows,
                                    &indices,
                                );
                                cx.write_to_clipboard(ClipboardItem::new_string(json));
                                "已复制 JSON".clone_into(&mut this.status_line);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/copy.svg")
                                    .size(px(11.0))
                                    .text_color(icon_muted()),
                            )
                            .child("复制 JSON"),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_data_section(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_state = &self.db_ui;
        if db_state.grid_columns.is_empty() {
            return div().flex_1().bg(bg_primary());
        }

        let visible_indices = compute_visible_row_indices(db_state);
        let col_count = db_state.grid_columns.len().max(1);

        let mut hdr = div()
            .flex()
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_color())
            .child(
                div()
                    .w(px(44.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .px(px(8.0))
                    .py(px(6.0))
                    .border_r_1()
                    .border_color(border_subtle())
                    .text_color(text_secondary())
                    .child("#"),
            );

        for (ci, col) in db_state.grid_columns.iter().enumerate() {
            let label = if db_state.sort_col == Some(ci) {
                if db_state.sort_asc {
                    format!("{col} ▲")
                } else {
                    format!("{col} ▼")
                }
            } else {
                col.clone()
            };
            let is_sorted = db_state.sort_col == Some(ci);
            hdr = hdr.child(
                div()
                    .id(("db-col-hdr", ci))
                    .w(px(150.0))
                    .flex_shrink_0()
                    .px(px(8.0))
                    .py(px(6.0))
                    .border_r_1()
                    .border_color(border_subtle())
                    .when(is_sorted, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_color(accent())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.db_ui.sort_col == Some(ci) {
                            if this.db_ui.sort_asc {
                                this.db_ui.sort_asc = false;
                            } else {
                                this.db_ui.sort_col = None;
                                this.db_ui.sort_asc = true;
                            }
                        } else {
                            this.db_ui.sort_col = Some(ci);
                            this.db_ui.sort_asc = true;
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut grid = div()
            .id("db-grid-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .font_family("Cascadia Mono")
            .text_size(px(11.5))
            .child(hdr);

        if visible_indices.is_empty() {
            let msg = if db_state.result_filter.trim().is_empty() {
                "查询结果为空"
            } else {
                "当前筛选条件下无匹配数据"
            };
            grid = grid.child(
                div()
                    .px(px(14.0))
                    .py(px(16.0))
                    .text_size(px(11.5))
                    .text_color(text_secondary())
                    .child(msg),
            );
        } else {
            for (display_idx, &row_idx) in visible_indices.iter().enumerate() {
                let Some(row) = db_state.grid_rows.get(row_idx) else {
                    continue;
                };
                let mut r_el = div()
                    .flex()
                    .bg(if display_idx % 2 == 0 {
                        bg_primary()
                    } else {
                        bg_panel()
                    })
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .w(px(44.0))
                            .flex_shrink_0()
                            .flex()
                            .justify_end()
                            .px(px(8.0))
                            .py(px(5.0))
                            .border_r_1()
                            .border_color(border_subtle())
                            .text_color(text_secondary())
                            .child((display_idx + 1).to_string()),
                    );

                for (ci, col) in db_state.grid_columns.iter().enumerate() {
                    let raw_val = row.get(col);
                    let is_null = matches!(raw_val, None | Some(Value::Null));
                    let cell_str = format_cell_value(raw_val);
                    let cell_copy = cell_str.clone();
                    let cell_id = display_idx.saturating_mul(col_count).saturating_add(ci);

                    let cell_el = div()
                        .id(("db-cell", cell_id))
                        .w(px(150.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .px(px(8.0))
                        .py(px(5.0))
                        .border_r_1()
                        .border_color(border_subtle())
                        .hover(|s| s.bg(bg_hover()))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                if ev.click_count >= 2 {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        cell_copy.clone(),
                                    ));
                                    "已复制单元格内容".clone_into(&mut this.status_line);
                                    cx.notify();
                                }
                            }),
                        );

                    let cell_el = if is_null {
                        cell_el.child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(3.0))
                                .bg(bg_tertiary())
                                .text_size(px(10.0))
                                .text_color(text_secondary())
                                .child("NULL"),
                        )
                    } else {
                        cell_el.text_color(text_primary()).child(cell_str)
                    };
                    r_el = r_el.child(cell_el);
                }
                grid = grid.child(r_el);
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .child(self.render_db_grid_toolbar(visible_indices.len(), db_state.grid_rows.len(), cx))
            .child(grid)
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_history_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut list = div()
            .id("db-history-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .p(px(12.0))
            .gap(px(8.0))
            .overflow_y_scroll();

        if self.db_ui.query_history.is_empty() {
            return list.child(
                div()
                    .py(px(24.0))
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("暂无查询历史，执行 SQL 后将自动记录"),
            );
        }

        for (hi, entry) in self.db_ui.query_history.iter().enumerate() {
            let sql_fill = entry.sql.clone();
            let sql_rerun = entry.sql.clone();
            let db_rerun = entry.database.clone();

            list = list.child(
                div()
                    .id(("db-hist-item", hi))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().size(px(8.0)).rounded(px(99.0)).bg(if entry.ok {
                                        success()
                                    } else {
                                        danger()
                                    }))
                                    .when_some(entry.database.clone(), |d, db_name| {
                                        d.child(badge_pill(db_name, accent()))
                                    })
                                    .child(
                                        div()
                                            .font_family("Cascadia Mono")
                                            .text_size(px(11.0))
                                            .text_color(text_secondary())
                                            .child(format!(
                                                "{} ms · {} 行",
                                                entry.duration_ms, entry.rows
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(pill_btn(("db-hist-fill", hi), "填入", false).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.db_ui.sql_input.clone_from(&sql_fill);
                                            this.active_field = ActiveInputField::DbSql;
                                            "已填入历史 SQL".clone_into(&mut this.status_line);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(pill_btn(("db-hist-rerun", hi), "重跑", true).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.db_ui.sql_input.clone_from(&sql_rerun);
                                            if let Some(db_name) = &db_rerun {
                                                this.db_ui.selected_database =
                                                    Some(db_name.clone());
                                            }
                                            this.db_ui.output_tab = DbOutputTab::Result;
                                            this.db_ui.preserve_table_on_next_result = false;
                                            this.execute_current_sql();
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .overflow_hidden()
                            .child(entry.sql.clone()),
                    ),
            );
        }

        list
    }

    fn db_mode_tab(
        label: &'static str,
        target: DbTableViewMode,
        current: DbTableViewMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = target == current;
        div()
            .id(SharedString::from(format!("db-vmode-{label}")))
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .bg(if active {
                bg_active_pill()
            } else {
                bg_primary()
            })
            .border_1()
            .border_color(if active {
                border_color()
            } else {
                border_subtle()
            })
            .text_size(px(11.0))
            .text_color(if active {
                text_primary()
            } else {
                text_secondary()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.db_ui.table_view_mode = target;
                cx.notify();
            }))
            .child(label)
    }

    fn db_output_tab_pill(
        id: &'static str,
        label: String,
        target: DbOutputTab,
        current: DbOutputTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = target == current;
        div()
            .id(id)
            .px(px(9.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .bg(if active { accent() } else { bg_primary() })
            .border_1()
            .border_color(if active { accent() } else { border_subtle() })
            .text_size(px(11.0))
            .text_color(if active {
                accent_text()
            } else {
                text_secondary()
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.db_ui.output_tab = target;
                cx.notify();
            }))
            .child(label)
    }

    fn render_db_structure_grid(db_state: &DbWorkbenchState) -> impl IntoElement + use<> {
        let mut grid = div()
            .id("db-struct-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .font_family("Cascadia Mono")
            .text_size(px(11.5));

        let hdr = div()
            .flex()
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_color())
            .text_color(accent())
            .child(div().w(px(160.0)).px(px(8.0)).py(px(6.0)).child("列名"))
            .child(div().w(px(150.0)).px(px(8.0)).py(px(6.0)).child("类型"))
            .child(div().w(px(60.0)).px(px(8.0)).py(px(6.0)).child("可空"))
            .child(div().w(px(70.0)).px(px(8.0)).py(px(6.0)).child("键"))
            .child(div().w(px(140.0)).px(px(8.0)).py(px(6.0)).child("默认值"))
            .child(div().flex_1().px(px(8.0)).py(px(6.0)).child("注释"));
        grid = grid.child(hdr);

        for (i, col) in db_state.table_columns.iter().enumerate() {
            grid = grid.child(
                div()
                    .flex()
                    .bg(if i % 2 == 0 { bg_primary() } else { bg_panel() })
                    .border_b_1()
                    .border_color(border_subtle())
                    .text_color(text_primary())
                    .child(
                        div()
                            .w(px(160.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .child(col.name.clone()),
                    )
                    .child(
                        div()
                            .w(px(150.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_color(text_secondary())
                            .child(col.data_type.clone()),
                    )
                    .child(
                        div()
                            .w(px(60.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .child(if col.nullable { "YES" } else { "NO" }),
                    )
                    .child(
                        div()
                            .w(px(70.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_color(accent())
                            .child(col.key.clone()),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_color(text_secondary())
                            .child(
                                col.default_value
                                    .clone()
                                    .unwrap_or_else(|| "NULL".to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(px(8.0))
                            .py(px(5.0))
                            .text_color(text_secondary())
                            .child(col.comment.clone()),
                    ),
            );
        }
        grid
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_db_connection_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let m = &self.db_ui.modal;
        let is_editing = m.editing_id.is_some();
        let masked_pw = "•".repeat(m.password.chars().count());
        let modal_title = if is_editing {
            "编辑数据库连接"
        } else {
            "新建数据库连接"
        };
        let pw_placeholder = if is_editing {
            "留空保持原密码"
        } else {
            "本地加密保存"
        };

        let mut eng_row = div().flex().gap(px(6.0));
        for (eng, label, port_str) in [
            (DbEngine::Mysql, "MySQL", "3306"),
            (DbEngine::Postgres, "PostgreSQL", "5432"),
        ] {
            let active = m.engine == eng;
            eng_row = eng_row.child(
                div()
                    .id(SharedString::from(format!("db-eng-{label}")))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .bg(if active { accent() } else { bg_tertiary() })
                    .text_size(px(12.0))
                    .text_color(if active {
                        accent_text()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.db_ui.modal.engine = eng;
                        let cur_port = this.db_ui.modal.port.trim();
                        if cur_port.is_empty()
                            || cur_port == "3306"
                            || cur_port == "5432"
                            || cur_port == "1521"
                        {
                            port_str.clone_into(&mut this.db_ui.modal.port);
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let tunnel_label = match &m.ssh_connection_id {
            Some(cid) => self
                .connections
                .iter()
                .find(|c| c.profile.id == *cid)
                .map_or_else(
                    || "SSH 隧道".to_owned(),
                    |c| format!("SSH 隧道：{}", c.profile.name),
                ),
            None => "直连（点击切换 SSH 隧道）".to_owned(),
        };

        modal_backdrop("db-conn-modal-backdrop").child(
            div()
                .flex()
                .flex_col()
                .w(px(440.0))
                .p(px(20.0))
                .gap(px(9.0))
                .rounded(px(12.0))
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .shadow_lg()
                .child(
                    div()
                        .text_size(px(15.0))
                        .text_color(text_primary())
                        .child(modal_title),
                )
                .child(eng_row)
                .child(self.render_modal_field(
                    "名称",
                    &m.name,
                    "如 本地 MySQL",
                    ActiveInputField::DbModalName,
                    cx,
                ))
                .child(self.render_modal_field(
                    "主机",
                    &m.host,
                    "127.0.0.1",
                    ActiveInputField::DbModalHost,
                    cx,
                ))
                .child(self.render_modal_field(
                    "端口",
                    &m.port,
                    "3306",
                    ActiveInputField::DbModalPort,
                    cx,
                ))
                .child(self.render_modal_field(
                    "用户名",
                    &m.username,
                    "root",
                    ActiveInputField::DbModalUser,
                    cx,
                ))
                .child(self.render_modal_field(
                    "密码",
                    &masked_pw,
                    pw_placeholder,
                    ActiveInputField::DbModalPassword,
                    cx,
                ))
                .child(self.render_modal_field(
                    "默认库",
                    &m.database,
                    "可选，如 app_db",
                    ActiveInputField::DbModalDatabase,
                    cx,
                ))
                .child(
                    div()
                        .id("db-tunnel-cycle")
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(text_secondary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let ids: Vec<String> = this
                                .connections
                                .iter()
                                .map(|c| c.profile.id.clone())
                                .collect();
                            if ids.is_empty() {
                                this.db_ui.modal.ssh_connection_id = None;
                            } else {
                                let next = match &this.db_ui.modal.ssh_connection_id {
                                    None => Some(ids[0].clone()),
                                    Some(cur) => ids
                                        .iter()
                                        .position(|id| id == cur)
                                        .and_then(|pos| ids.get(pos + 1).cloned()),
                                };
                                this.db_ui.modal.ssh_connection_id = next;
                            }
                            cx.notify();
                        }))
                        .child(tunnel_label),
                )
                .child(Self::render_db_modal_footer(cx)),
        )
    }

    fn render_db_modal_footer(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(6.0))
            .child(
                div()
                    .id("db-modal-test")
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let m = &this.db_ui.modal;
                        let cfg = DbConnectionConfig {
                            id: m.editing_id.clone().unwrap_or_default(),
                            name: m.name.clone(),
                            engine: m.engine,
                            host: m.host.trim().to_owned(),
                            port: m.port.trim().parse().ok(),
                            username: m.username.trim().to_owned(),
                            password: m.password.clone(),
                            database: (!m.database.trim().is_empty())
                                .then(|| m.database.trim().to_owned()),
                            default_query_database: None,
                            ssl: Some(false),
                            ssh_connection_id: m.ssh_connection_id.clone(),
                            updated_at: None,
                        };
                        "正在测试数据库连接…".clone_into(&mut this.status_line);
                        this.backend.test_db_connection(cfg);
                        cx.notify();
                    }))
                    .child("测试连接"),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("db-modal-cancel")
                            .px(px(12.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.db_ui.modal.open = false;
                                this.db_ui.modal.editing_id = None;
                                this.active_field = ActiveInputField::None;
                                cx.notify();
                            }))
                            .child("取消"),
                    )
                    .child(
                        div()
                            .id("db-modal-save")
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.commit_db_connection_modal();
                                cx.notify();
                            }))
                            .child("保存"),
                    ),
            )
    }
}

const fn engine_badge(engine: DbEngine) -> &'static str {
    match engine {
        DbEngine::Mysql => "MySQL",
        DbEngine::Postgres => "PG",
        DbEngine::Oracle => "Oracle",
    }
}

fn format_row_count(rows: i64) -> Option<String> {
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

fn strip_leading_where(raw: &str) -> &str {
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

fn format_cell_value(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn compare_json_values(a: Option<&Value>, b: Option<&Value>) -> Ordering {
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

fn compute_visible_row_indices(db_state: &DbWorkbenchState) -> Vec<usize> {
    let needle = db_state.result_filter.trim().to_lowercase();
    let mut indices: Vec<usize> = db_state
        .grid_rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            needle.is_empty()
                || db_state.grid_columns.iter().any(|col| {
                    format_cell_value(row.get(col))
                        .to_lowercase()
                        .contains(&needle)
                })
        })
        .map(|(idx, _)| idx)
        .collect();

    if let Some(col_idx) = db_state.sort_col
        && let Some(col_name) = db_state.grid_columns.get(col_idx)
    {
        let asc = db_state.sort_asc;
        indices.sort_by(|&a, &b| {
            let ord = compare_json_values(
                db_state.grid_rows.get(a).and_then(|r| r.get(col_name)),
                db_state.grid_rows.get(b).and_then(|r| r.get(col_name)),
            );
            if asc { ord } else { ord.reverse() }
        });
    }

    indices
}

fn csv_escape(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_owned()
    }
}

fn serialize_grid_csv(
    columns: &[String],
    rows: &[BTreeMap<String, Value>],
    indices: &[usize],
) -> String {
    let mut lines = Vec::with_capacity(indices.len() + 1);
    let header = columns
        .iter()
        .map(|c| csv_escape(c))
        .collect::<Vec<_>>()
        .join(",");
    lines.push(header);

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

fn serialize_grid_json(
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
                let val = row.get(col).cloned().unwrap_or(Value::Null);
                obj.insert(col.clone(), val);
            }
            Value::Object(obj)
        })
        .collect();
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_owned())
}
