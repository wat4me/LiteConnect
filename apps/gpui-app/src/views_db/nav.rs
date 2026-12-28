use crate::ui::spx;
use super::{
    DbNavContextMenu, DbNavScope, DbTablePanel, engine_badge, format_row_count, is_system_database,
};
use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_subtle, danger, icon_muted, success, text_primary, text_secondary, warning,
};
use crate::ui::{IconButton, badge_pill, empty_state, metrics};
use gpui::{Context, MouseButton, MouseDownEvent, div, prelude::*, px, svg};
use lc_db::DbConnectionConfig;
use std::collections::BTreeMap;

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_db_nav_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let db_ui = &self.db_ui;
        let search_q = db_ui.nav_search.trim().to_ascii_lowercase();
        let has_filter = !search_q.is_empty();
        let online_count = db_ui.live_sessions.len();
        let has_focused = db_ui.focused_connection_id.is_some();
        let scope = if db_ui.nav_scope == DbNavScope::Current && !has_focused {
            DbNavScope::All
        } else {
            db_ui.nav_scope
        };

        let visible_conns: Vec<&DbConnectionConfig> = db_ui
            .connections
            .iter()
            .filter(|c| match scope {
                DbNavScope::All => true,
                DbNavScope::Online => {
                    db_ui.live_sessions.contains_key(&c.id)
                        || db_ui.connecting_ids.contains(&c.id)
                }
                DbNavScope::Current => db_ui.focused_connection_id.as_deref() == Some(c.id.as_str()),
            })
            .filter(|c| {
                if !has_filter {
                    return true;
                }
                let base_match = c.name.to_ascii_lowercase().contains(&search_q)
                    || c.host.to_ascii_lowercase().contains(&search_q)
                    || c.username.to_ascii_lowercase().contains(&search_q)
                    || c.group
                        .as_deref()
                        .is_some_and(|g| g.to_ascii_lowercase().contains(&search_q))
                    || engine_badge(c.engine).to_ascii_lowercase().contains(&search_q);
                if base_match {
                    return true;
                }
                if let Some(live) = db_ui.live_sessions.get(&c.id) {
                    return live.databases.iter().any(|db| {
                        db.to_ascii_lowercase().contains(&search_q)
                            || live.tables.get(db).is_some_and(|ts| {
                                ts.iter()
                                    .any(|t| t.name.to_ascii_lowercase().contains(&search_q))
                            })
                    });
                }
                false
            })
            .collect();

        // Group connections (empty group last).
        let mut grouped: BTreeMap<String, Vec<&DbConnectionConfig>> = BTreeMap::new();
        for conn in &visible_conns {
            let g = conn.group.as_deref().unwrap_or_default().trim().to_owned();
            grouped.entry(g).or_default().push(conn);
        }
        let mut group_order: Vec<String> = grouped.keys().cloned().collect();
        group_order.sort_by(|a, b| match (a.is_empty(), b.is_empty()) {
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => a.to_lowercase().cmp(&b.to_lowercase()),
        });
        let show_groups =
            scope != DbNavScope::Current && group_order.iter().any(|g| !g.is_empty());

        let mut tree = div()
            .id("db-nav-tree-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(2.0))
            .overflow_y_scroll();

        if db_ui.connections.is_empty() {
            tree = tree.child(empty_state(
                "icons/database.svg",
                "暂无数据库连接",
                "点击右上角 + 添加 MySQL 或 PostgreSQL 连接。",
            ));
        } else if visible_conns.is_empty() {
            tree = tree.child(
                div()
                    .px(spx(10.0))
                    .py(spx(16.0))
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child(if scope == DbNavScope::Online {
                        "当前没有在线数据库连接"
                    } else {
                        "未找到匹配的连接、库或表"
                    }),
            );
        } else {
            let mut key_seq = 0usize;
            for gname in group_order {
                let Some(items) = grouped.get(&gname) else {
                    continue;
                };
                let is_expanded = !show_groups
                    || has_filter
                    || !db_ui.collapsed_groups.contains(&gname);
                if show_groups {
                    let gkey = gname.clone();
                    let label = if gname.is_empty() {
                        "未分组".to_owned()
                    } else {
                        gname.clone()
                    };
                    let count = items.len();
                    tree = tree.child(
                        div()
                            .id(("db-nav-grp", key_seq))
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .px(spx(6.0))
                            .py(spx(4.0))
                            .mt(px(2.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.db_ui.collapsed_groups.remove(&gkey) {
                                    this.db_ui.collapsed_groups.insert(gkey.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path(if is_expanded {
                                        "icons/chevron-down.svg"
                                    } else {
                                        "icons/chevron-right.svg"
                                    })
                                    .size(spx(11.0))
                                    .text_color(icon_muted()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(spx(10.0))
                                    .text_color(text_secondary())
                                    .child(count.to_string()),
                            ),
                    );
                    key_seq += 1;
                }

                if is_expanded {
                    for conn in items {
                        tree = tree.child(self.render_db_nav_conn_block(
                            key_seq,
                            conn,
                            &search_q,
                            has_filter,
                            cx,
                        ));
                        key_seq += 1;
                    }
                }
            }
        }

        div()
            .flex()
            .flex_col()
            .w(px(self.db_nav_width))
            .flex_shrink_0()
            .h_full()
            .bg(bg_panel())
            .child(self.render_db_nav_header(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .px(spx(8.0))
                    .pt(spx(7.0))
                    .pb(spx(4.0))
                    .child(div().flex_1().child(self.input_view(InputId::DbNavSearch)))
                    .child(
                        IconButton::new(
                            "db-nav-sys-toggle",
                            if db_ui.show_system_dbs {
                                "icons/eye.svg"
                            } else {
                                "icons/eye-off.svg"
                            },
                        )
                        .dims(26.0, 13.0)
                        .active(db_ui.show_system_dbs)
                        .tooltip(if db_ui.show_system_dbs {
                            "隐藏系统数据库"
                        } else {
                            "显示系统数据库"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.db_ui.show_system_dbs = !this.db_ui.show_system_dbs;
                            cx.notify();
                        })),
                    ),
            )
            .when(!db_ui.connections.is_empty(), |d| {
                d.child(self.render_db_nav_scopes(scope, online_count, has_focused, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(spx(6.0))
                    .py(spx(4.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .child(tree),
            )
    }

    fn render_db_nav_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let can_collapse =
            self.db_ui.has_expanded_databases() && self.db_ui.nav_search.trim().is_empty();
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(spx(10.0))
            .py(spx(7.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .text_size(spx(12.0))
                    .text_color(text_primary())
                    .child("连接导航"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        IconButton::new("db-nav-collapse-all", "icons/list-collapse.svg")
                            .dims(22.0, 12.0)
                            .tooltip("折叠全部库")
                            .on_click(cx.listener(|this, _, _, cx| {
                                for live in this.db_ui.live_sessions.values_mut() {
                                    live.expanded_dbs.clear();
                                }
                                cx.notify();
                            })),
                    )
                    .when(!can_collapse, |d| d)
                    .child(
                        IconButton::new("db-nav-import", "icons/download.svg")
                            .dims(22.0, 12.0)
                            .tooltip("导入连接配置 (JSON)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prompt_import_db_connections(cx);
                            })),
                    )
                    .child(
                        IconButton::new("db-nav-export", "icons/upload.svg")
                            .dims(22.0, 12.0)
                            .tooltip("导出连接配置 (JSON)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prompt_export_db_connections(cx);
                            })),
                    )
                    .child(
                        IconButton::new("db-nav-new-conn", "icons/plus.svg")
                            .dims(22.0, 13.0)
                            .tooltip("新建数据库连接")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_db_connection_modal(window, cx);
                            })),
                    ),
            )
    }

    fn render_db_nav_scopes(
        &self,
        scope: DbNavScope,
        online_count: usize,
        has_focused: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let items = [
            (DbNavScope::All, "全部".to_owned(), true),
            (DbNavScope::Online, format!("在线 {online_count}"), true),
            (DbNavScope::Current, "当前".to_owned(), has_focused),
        ];
        let mut row = div()
            .flex()
            .gap(px(2.0))
            .mx(spx(8.0))
            .mb(spx(6.0))
            .p(px(2.0))
            .rounded(spx(6.0))
            .bg(bg_tertiary());
        for (idx, (val, label, enabled)) in items.into_iter().enumerate() {
            let active = scope == val;
            row = row.child(
                div()
                    .id(("db-nav-scope", idx))
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(spx(22.0))
                    .rounded(spx(4.0))
                    .bg(if active {
                        gpui::Hsla::from(bg_active_pill())
                    } else {
                        gpui::transparent_black()
                    })
                    .when(enabled, |d| d.cursor_pointer().hover(|s| s.text_color(text_primary())))
                    .when(!enabled, |d| d.opacity(0.45))
                    .text_size(spx(11.0))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.db_ui.nav_scope = val;
                            cx.notify();
                        }))
                    })
                    .child(label),
            );
        }
        row
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_nav_conn_block(
        &self,
        key_seq: usize,
        conn: &DbConnectionConfig,
        search_q: &str,
        has_filter: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let db_ui = &self.db_ui;
        let is_online = db_ui.live_sessions.contains_key(&conn.id);
        let is_connecting = db_ui.connecting_ids.contains(&conn.id);
        let is_focused = db_ui.focused_connection_id.as_deref() == Some(conn.id.as_str());
        let is_expanded = db_ui.expanded_conn_ids.contains(&conn.id)
            || (has_filter && is_online);

        let cid_click = conn.id.clone();
        let cid_disc = conn.id.clone();
        let cid_del = conn.id.clone();
        let cfg_edit = conn.clone();
        let cfg_ctx = conn.clone();
        let has_tunnel = conn
            .ssh_connection_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

        let mut block = div().flex().flex_col().gap(px(1.0));
        block = block.child(
            div()
                .id(("db-conn-row", key_seq))
                .flex()
                .items_center()
                .gap(spx(4.0))
                .h(spx(30.0))
                .px(spx(6.0))
                .rounded(spx(6.0))
                .bg(if is_focused {
                    gpui::Hsla::from(bg_active_pill())
                } else {
                    gpui::transparent_black()
                })
                .when(is_focused, |d| d.border_l_2().border_color(accent()))
                .hover(|s| s.bg(bg_hover()))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.db_ui.nav_menu = Some(DbNavContextMenu::Connection {
                            pos: ev.position,
                            conn: cfg_ctx.clone(),
                        });
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.db_ui.live_sessions.contains_key(&cid_click) {
                        this.db_ui.focused_connection_id = Some(cid_click.clone());
                        if !this.db_ui.expanded_conn_ids.remove(&cid_click) {
                            this.db_ui.expanded_conn_ids.insert(cid_click.clone());
                        }
                    } else {
                        this.connect_db_by_id(cid_click.clone());
                    }
                    cx.notify();
                }))
                .child(
                    svg()
                        .path(if is_expanded && is_online {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        })
                        .size(spx(11.0))
                        .flex_shrink_0()
                        .text_color(icon_muted()),
                )
                .child(
                    svg()
                        .path("icons/server.svg")
                        .size(spx(13.0))
                        .flex_shrink_0()
                        .text_color(if is_online { accent() } else { icon_muted() }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(spx(12.0))
                        .text_color(text_primary())
                        .child(conn.name.clone()),
                )
                .when(is_online, |d| {
                    d.child(div().size(spx(6.0)).rounded(spx(99.0)).flex_shrink_0().bg(success()))
                })
                .when(!is_online && is_connecting, |d| {
                    d.child(
                        div()
                            .text_size(spx(10.0))
                            .text_color(accent())
                            .child("…"),
                    )
                })
                .when(has_tunnel, |d| d.child(badge_pill("SSH", accent())))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(1.0))
                        .flex_shrink_0()
                        .child(
                            IconButton::new(("db-conn-edit", key_seq), "icons/edit.svg")
                                .dims(20.0, 11.0)
                                .tooltip("编辑连接")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_edit_db_connection_modal(&cfg_edit, window, cx);
                                })),
                        )
                        .when(is_online, |d| {
                            d.child(
                                IconButton::new(("db-conn-disc", key_seq), "icons/unplug.svg")
                                    .dims(20.0, 11.0)
                                    .tooltip("断开连接")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.disconnect_db_connection(&cid_disc);
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(!is_online, |d| {
                            d.child(
                                div()
                                    .id(("db-conn-del", key_seq))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(20.0))
                                    .rounded(spx(4.0))
                                    .hover(|s| s.bg(gpui::Hsla::from(danger()).alpha(0.18)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.backend.delete_db_connection(&cid_del).is_ok() {
                                            this.db_ui.connections =
                                                this.backend.list_db_connections();
                                            this.disconnect_db_connection(&cid_del);
                                            "已删除数据库连接".clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/trash.svg")
                                            .size(spx(11.0))
                                            .text_color(icon_muted())
                                            .opacity(0.65),
                                    ),
                            )
                        }),
                ),
        );

        if is_expanded && let Some(live) = db_ui.live_sessions.get(&conn.id) {
            let mut db_children = div().flex().flex_col().pl(spx(12.0)).gap(px(1.0));
            let default_qdb = db_ui.default_query_db_of(&conn.id);
            let engine = live.session.engine;
            let mut tbl_row_seq: usize = 0;

            for (di, db_name) in live.databases.iter().enumerate() {
                if !db_ui.show_system_dbs && is_system_database(engine, db_name) {
                    continue;
                }
                let tables_vec = live.tables.get(db_name);
                let db_hit = !has_filter || db_name.to_ascii_lowercase().contains(search_q);
                let matching_tables: Vec<&lc_db::DbTableInfo> = tables_vec
                    .map(|ts| {
                        ts.iter()
                            .filter(|t| {
                                db_hit || t.name.to_ascii_lowercase().contains(search_q)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if has_filter && !db_hit && matching_tables.is_empty() {
                    continue;
                }

                let db_expanded = live.expanded_dbs.contains(db_name) || has_filter;
                let db_loading = live.loading_dbs.contains(db_name);
                let is_default = default_qdb.as_deref() == Some(db_name.as_str());
                let cid_db = conn.id.clone();
                let cid_db_ctx = conn.id.clone();
                let cid_db_reload = conn.id.clone();
                let db_click = db_name.clone();
                let db_ctx = db_name.clone();
                let db_reload = db_name.clone();
                let sid_db = live.session.session_id.clone();
                let sid_reload = sid_db.clone();
                let db_row_id = key_seq.saturating_mul(10_000).saturating_add(di);

                db_children = db_children.child(
                    div()
                        .id(("db-tree-db", db_row_id))
                        .flex()
                        .items_center()
                        .gap(spx(5.0))
                        .h(spx(26.0))
                        .px(spx(6.0))
                        .rounded(spx(5.0))
                        .hover(|s| s.bg(bg_hover()))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.db_ui.nav_menu = Some(DbNavContextMenu::Database {
                                    pos: ev.position,
                                    connection_id: cid_db_ctx.clone(),
                                    database: db_ctx.clone(),
                                });
                                cx.notify();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(live) = this.db_ui.live_sessions.get_mut(&cid_db) {
                                if live.expanded_dbs.remove(&db_click) {
                                    // collapsed
                                } else {
                                    live.expanded_dbs.insert(db_click.clone());
                                    if !live.tables.contains_key(&db_click) {
                                        live.loading_dbs.insert(db_click.clone());
                                        this.backend.load_db_tables(
                                            cid_db.clone(),
                                            sid_db.clone(),
                                            db_click.clone(),
                                        );
                                    }
                                }
                            }
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path(if db_expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(spx(10.0))
                                .flex_shrink_0()
                                .text_color(icon_muted()),
                        )
                        .child(
                            svg()
                                .path("icons/database.svg")
                                .size(spx(12.0))
                                .flex_shrink_0()
                                .text_color(if db_expanded { accent() } else { icon_muted() }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .child(db_name.clone()),
                        )
                        .when(is_default, |d| {
                            d.child(
                                div()
                                    .text_size(spx(9.5))
                                    .text_color(text_secondary())
                                    .child("默认"),
                            )
                        })
                        .when(db_loading, |d| {
                            d.child(div().text_size(spx(10.0)).text_color(accent()).child("…"))
                        }),
                );

                if db_expanded {
                    let mut tbl_list = div().flex().flex_col().pl(spx(18.0)).gap(px(1.0));
                    for (_ti, tbl) in matching_tables.into_iter().enumerate() {
                        let is_view = tbl.kind.eq_ignore_ascii_case("view");
                        let cid_t = conn.id.clone();
                        let cid_t_ctx = conn.id.clone();
                        let db_t = db_name.clone();
                        let db_t_ctx = db_name.clone();
                        let tbl_name = tbl.name.clone();
                        let tbl_ctx = tbl.clone();
                        let is_selected = matches!(
                            db_ui.active_tab(),
                            Some(super::DbTab::Data(d))
                                if d.connection_id == conn.id
                                    && d.database == *db_name
                                    && d.table == tbl.name
                        );
                        let row_badge = tbl.rows.and_then(format_row_count);
                        let tbl_row_id = key_seq.saturating_mul(100_000).saturating_add(tbl_row_seq);
                        tbl_row_seq = tbl_row_seq.saturating_add(1);

                        tbl_list = tbl_list.child(
                            div()
                                .id(("db-tree-tbl", tbl_row_id))
                                .flex()
                                .items_center()
                                .gap(spx(5.0))
                                .h(spx(24.0))
                                .px(spx(6.0))
                                .rounded(spx(4.0))
                                .bg(if is_selected {
                                    gpui::Hsla::from(bg_active_pill())
                                } else {
                                    gpui::transparent_black()
                                })
                                .hover(|s| s.bg(bg_hover()))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        this.db_ui.nav_menu = Some(DbNavContextMenu::Table {
                                            pos: ev.position,
                                            connection_id: cid_t_ctx.clone(),
                                            database: db_t_ctx.clone(),
                                            table: tbl_ctx.clone(),
                                        });
                                        cx.notify();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_db_table_tab(
                                        cid_t.clone(),
                                        db_t.clone(),
                                        tbl_name.clone(),
                                        DbTablePanel::Data,
                                        cx,
                                    );
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(if is_view {
                                            "icons/eye.svg"
                                        } else {
                                            "icons/table.svg"
                                        })
                                        .size(spx(11.5))
                                        .flex_shrink_0()
                                        .text_color(if is_view {
                                            warning()
                                        } else {
                                            accent()
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(spx(11.5))
                                        .text_color(text_primary())
                                        .child(tbl.name.clone()),
                                )
                                .when_some(row_badge, |d, cnt| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(metrics::mono_font())
                                            .text_size(spx(9.5))
                                            .text_color(text_secondary())
                                            .child(cnt),
                                    )
                                }),
                        );
                    }
                    tbl_list = tbl_list.child(
                        div()
                            .id(("db-tree-reload", db_row_id))
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .px(spx(6.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(live) =
                                    this.db_ui.live_sessions.get_mut(&cid_db_reload)
                                {
                                    live.loading_dbs.insert(db_reload.clone());
                                }
                                this.backend.load_db_tables(
                                    cid_db_reload.clone(),
                                    sid_reload.clone(),
                                    db_reload.clone(),
                                );
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/refresh.svg")
                                    .size(spx(10.0))
                                    .text_color(icon_muted()),
                            )
                            .child("刷新表"),
                    );
                    db_children = db_children.child(tbl_list);
                }
            }
            if live.databases.is_empty() {
                db_children = db_children.child(
                    div()
                        .px(spx(10.0))
                        .py(spx(4.0))
                        .text_size(spx(11.0))
                        .text_color(text_secondary())
                        .child("暂无数据库"),
                );
            }
            block = block.child(db_children);
        } else if is_expanded && is_connecting {
            block = block.child(
                div()
                    .pl(spx(26.0))
                    .py(spx(4.0))
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child("正在连接…"),
            );
        }
        let _ = bg_primary;
        let _ = bg_secondary;
        block
    }

    pub(super) fn prompt_export_db_connections(&mut self, cx: &mut Context<Self>) {
        let base_dir = dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        let json = serde_json::to_string_pretty(&self.db_ui.connections)
            .unwrap_or_else(|_| "[]".to_owned());
        let rx = cx.prompt_for_new_path(&base_dir, Some("liteconnect-db-connections.json"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let res = std::fs::write(&path, json);
            let _ = this.update(cx, |app, cx| {
                app.status_line = match res {
                    Ok(()) => format!("已导出数据库连接到 {}", path.display()),
                    Err(e) => format!("导出失败: {e}"),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prompt_import_db_connections(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("导入数据库连接 JSON".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let raw = match std::fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) => {
                    let _ = this.update(cx, |app, cx| {
                        app.status_line = format!("读取文件失败: {e}");
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(items) = serde_json::from_str::<Vec<DbConnectionConfig>>(&raw) else {
                let _ = this.update(cx, |app, cx| {
                    app.status_line = "无效的数据库连接 JSON 格式".to_owned();
                    cx.notify();
                });
                return;
            };
            let _ = this.update(cx, |app, cx| {
                let mut imported = 0usize;
                for mut cfg in items {
                    if cfg.id.trim().is_empty() {
                        cfg.id = uuid::Uuid::new_v4().to_string();
                    }
                    if app.backend.save_db_connection(&cfg).is_ok() {
                        imported += 1;
                    }
                }
                app.db_ui.connections = app.backend.list_db_connections();
                app.status_line = format!("已导入 {imported} 个数据库连接");
                cx.notify();
            });
        })
        .detach();
    }
}
