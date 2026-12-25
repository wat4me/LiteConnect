use crate::app::{ActiveInputField, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary,
};
use gpui::{Context, SharedString, div, prelude::*, px, rgb, svg};
use lc_db::{
    DbColumnInfo, DbConnectionConfig, DbEngine, DbQueryResult, DbSessionInfo, DbTableInfo,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbTableViewMode {
    Data,
    Structure,
    Ddl,
}

#[derive(Default)]
pub struct DbModalDraft {
    pub open: bool,
    pub engine: DbEngine,
    pub name: String,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub database: String,
    pub ssh_connection_id: Option<String>,
}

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
    pub modal: DbModalDraft,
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
            modal: DbModalDraft {
                engine: DbEngine::Mysql,
                host: "127.0.0.1".to_owned(),
                port: "3306".to_owned(),
                username: "root".to_owned(),
                ..DbModalDraft::default()
            },
        }
    }

    pub fn apply_query_result(&mut self, res: DbQueryResult) {
        self.grid_error = None;
        self.grid_columns = res.columns;
        self.grid_rows = res.rows;
        self.selected_table = None;
        self.table_view_mode = DbTableViewMode::Data;
        self.browse_has_next = false;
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
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_database_workbench(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let db_state = &self.db_ui;

        let mut left = div()
            .flex()
            .flex_col()
            .w(px(250.0))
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
                        div()
                            .id("db-new-conn-btn")
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.db_ui.modal = DbModalDraft {
                                    open: true,
                                    engine: DbEngine::Mysql,
                                    host: "127.0.0.1".to_owned(),
                                    port: "3306".to_owned(),
                                    username: "root".to_owned(),
                                    ..DbModalDraft::default()
                                };
                                this.active_field = ActiveInputField::DbModalName;
                                cx.notify();
                            }))
                            .child("+ 新建连接"),
                    ),
            );

        let mut tree = div()
            .id("db-left-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(4.0))
            .overflow_y_scroll();

        for (i, conn) in db_state.connections.iter().enumerate() {
            let cid = conn.id.clone();
            let cid_del = conn.id.clone();
            let is_connected = db_state
                .active_session
                .as_ref()
                .is_some_and(|s| s.connection_id == conn.id);
            let eng_badge = match conn.engine {
                DbEngine::Mysql => "MySQL",
                DbEngine::Postgres => "PG",
                DbEngine::Oracle => "Oracle",
            };
            tree = tree.child(
                div()
                    .id(("db-conn-item", i))
                    .flex()
                    .items_center()
                    .justify_between()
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
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .px(px(4.0))
                                            .rounded(px(3.0))
                                            .bg(bg_tertiary())
                                            .text_size(px(9.5))
                                            .text_color(accent())
                                            .child(eng_badge),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(text_primary())
                                            .child(conn.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.5))
                                    .text_color(text_secondary())
                                    .child(format!("{}:{}", conn.host, conn.resolved_port())),
                            ),
                    )
                    .child(
                        div()
                            .id(("db-del-conn", i))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(rgb(0x0046_2929)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.backend.delete_db_connection(&cid_del).is_ok() {
                                    this.db_ui.connections = this.backend.list_db_connections();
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
            );
        }

        if let Some(sess) = &db_state.active_session {
            tree = tree.child(div().my(px(6.0)).h(px(1.0)).w_full().bg(border_subtle()));
            tree = tree.child(
                div()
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
            );

            for (di, db_name) in db_state.databases.iter().enumerate() {
                let is_sel = db_state.selected_database.as_deref() == Some(db_name.as_str());
                let sid = sess.session_id.clone();
                let name_click = db_name.clone();
                tree = tree.child(
                    div()
                        .id(("db-schema-row", di))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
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
                            svg()
                                .path("icons/database.svg")
                                .size(px(12.0))
                                .text_color(if is_sel { accent() } else { icon_muted() }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(if is_sel {
                                    text_primary()
                                } else {
                                    text_secondary()
                                })
                                .child(db_name.clone()),
                        ),
                );

                if is_sel {
                    for (ti, tbl) in db_state.tables.iter().enumerate() {
                        let sid_t = sess.session_id.clone();
                        let db_t = db_name.clone();
                        let tbl_name = tbl.name.clone();
                        let is_tbl = db_state.selected_table.as_deref() == Some(tbl.name.as_str());
                        tree =
                            tree.child(
                                div()
                                    .id(("db-tbl-row", ti))
                                    .flex()
                                    .items_center()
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
                                        this.db_ui.table_view_mode = DbTableViewMode::Data;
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
                                    .child(svg().path("icons/table.svg").size(px(11.0)).text_color(
                                        if is_tbl { accent() } else { text_secondary() },
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(text_primary())
                                            .child(tbl.name.clone()),
                                    ),
                            );
                    }
                }
            }
        }
        left = left.child(tree);

        let sql_focused = self.active_field == ActiveInputField::DbSql;
        let sql_display = if db_state.sql_input.is_empty() {
            if sql_focused {
                "|".to_owned()
            } else {
                "输入 SQL 语句，按 Ctrl+Enter 或点击执行…".to_owned()
            }
        } else if sql_focused {
            format!("{}|", db_state.sql_input)
        } else {
            db_state.sql_input.clone()
        };

        let run_bar = div()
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
                    .text_color(text_primary())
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
                    .px(px(14.0))
                    .rounded(px(7.0))
                    .bg(accent())
                    .hover(|s| s.bg(accent_hover()))
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(accent_text())
                    .on_click(cx.listener(|this, _, _, cx| {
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
            );

        let meta_strip = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(db_state.selected_table.is_some(), |d| {
                        let mode = db_state.table_view_mode;
                        d.child(Self::db_mode_tab("数据", DbTableViewMode::Data, mode, cx))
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
                    })
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if db_state.grid_error.is_some() {
                                danger()
                            } else {
                                text_secondary()
                            })
                            .child(
                                db_state
                                    .grid_error
                                    .clone()
                                    .unwrap_or_else(|| db_state.grid_meta.clone()),
                            ),
                    ),
            )
            .when(
                db_state.selected_table.is_some()
                    && db_state.table_view_mode == DbTableViewMode::Data,
                |d| {
                    let page = db_state.browse_page;
                    let has_next = db_state.browse_has_next;
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(page > 1, |b| {
                                b.child(
                                    div()
                                        .id("db-prev-page")
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(bg_tertiary())
                                        .cursor_pointer()
                                        .text_size(px(11.0))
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
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.browse_db_page(page.saturating_add(1));
                                            cx.notify();
                                        }))
                                        .child("下一页"),
                                )
                            }),
                    )
                },
            );

        let body = match db_state.table_view_mode {
            DbTableViewMode::Data => Self::render_db_data_grid(db_state).into_any_element(),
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
        };

        div().flex().size_full().child(left).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .child(run_bar)
                .child(meta_strip)
                .child(body),
        )
    }

    fn db_mode_tab(
        label: &'static str,
        target: DbTableViewMode,
        current: DbTableViewMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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

    fn render_db_data_grid(db_state: &DbWorkbenchState) -> impl IntoElement {
        let mut grid = div()
            .id("db-grid-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .overflow_scroll()
            .font_family("Cascadia Mono")
            .text_size(px(11.5));

        if !db_state.grid_columns.is_empty() {
            let mut hdr = div()
                .flex()
                .bg(bg_secondary())
                .border_b_1()
                .border_color(border_color());
            for col in &db_state.grid_columns {
                hdr = hdr.child(
                    div()
                        .w(px(150.0))
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(6.0))
                        .border_r_1()
                        .border_color(border_subtle())
                        .text_color(accent())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(col.clone()),
                );
            }
            grid = grid.child(hdr);

            for (ri, row) in db_state.grid_rows.iter().enumerate() {
                let mut r_el = div()
                    .flex()
                    .bg(if ri % 2 == 0 {
                        bg_primary()
                    } else {
                        bg_panel()
                    })
                    .border_b_1()
                    .border_color(border_subtle());
                for col in &db_state.grid_columns {
                    let cell_str = format_cell_value(row.get(col));
                    let is_null = matches!(row.get(col), None | Some(Value::Null));
                    r_el = r_el.child(
                        div()
                            .w(px(150.0))
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(5.0))
                            .border_r_1()
                            .border_color(border_subtle())
                            .text_color(if is_null {
                                text_secondary()
                            } else {
                                text_primary()
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(cell_str),
                    );
                }
                grid = grid.child(r_el);
            }
        }
        grid
    }

    fn render_db_structure_grid(db_state: &DbWorkbenchState) -> impl IntoElement {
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
    pub(crate) fn render_db_connection_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &self.db_ui.modal;
        let masked_pw = "•".repeat(m.password.chars().count());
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
                        port_str.clone_into(&mut this.db_ui.modal.port);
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

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0c0a_08a8))
            .child(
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
                            .child("新建数据库连接"),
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
                        "本地加密保存",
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
                    .child(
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
                                            id: String::new(),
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
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.db_ui.modal.open = false;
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
                            ),
                    ),
            )
    }
}

fn format_cell_value(val: Option<&Value>) -> String {
    match val {
        None | Some(Value::Null) => "NULL".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}
