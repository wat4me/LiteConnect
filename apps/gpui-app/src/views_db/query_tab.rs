use super::{
    DbHistoryStatusFilter, DbOutputTab, DbQueryTabState, DbSavedQuery, engine_label,
    format_cell_value, now_ms, serialize_grid_csv, serialize_grid_json,
};
use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use crate::ui::spx;
use crate::ui::{IconButton, badge_pill, empty_state, metrics, pill_btn};
use gpui::{ClipboardItem, Context, MouseButton, MouseDownEvent, div, prelude::*, px, svg};
use serde_json::Value;
use uuid::Uuid;

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_db_query_tab(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dialect = self.db_ui.dialect_of(&tab.connection_id);
        let line_count = tab.sql.lines().count().max(1);
        let char_count = tab.sql.chars().count();

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.render_db_query_context_bar(tab, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h(px(tab.editor_height))
                    .flex_shrink_0()
                    .bg(bg_primary())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .p(spx(8.0))
                            .child(self.input_view(InputId::DbSql)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(spx(24.0))
                            .flex_shrink_0()
                            .px(spx(10.0))
                            .bg(bg_secondary())
                            .border_t_1()
                            .border_color(border_subtle())
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(10.0))
                                    .child(format!("{line_count} 行 · {char_count} 字符"))
                                    .child(engine_label(dialect))
                                    .when(tab.loading, |d| {
                                        d.child(div().text_color(accent()).child("正在执行查询…"))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(4.0))
                                    .child(editor_size_btn("紧凑", 110.0, tab.editor_height, cx))
                                    .child(editor_size_btn("标准", 170.0, tab.editor_height, cx))
                                    .child(editor_size_btn("宽敞", 280.0, tab.editor_height, cx)),
                            ),
                    ),
            )
            .child({
                let cur_h = tab.editor_height;
                let resizing = matches!(
                    self.resize_drag,
                    Some(crate::ui::ResizeDrag::DbQueryEditor { .. })
                );
                div()
                    .id("db-query-editor-resizer")
                    .group("db-query-editor-resizer")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(spx(6.0))
                    .w_full()
                    .flex_shrink_0()
                    .cursor_row_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if ev.click_count >= 2 {
                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                    q.editor_height = 170.0;
                                }
                                this.resize_drag = None;
                            } else {
                                this.resize_drag = Some(crate::ui::ResizeDrag::DbQueryEditor {
                                    start_y: f32::from(ev.position.y),
                                    start_height: cur_h,
                                });
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .h(px(if resizing { 2.0 } else { 1.0 }))
                            .w_full()
                            .bg(if resizing { accent() } else { border_color() })
                            .group_hover("db-query-editor-resizer", |s| s.h(px(2.0)).bg(accent())),
                    )
            })
            .child(self.render_db_query_output(tab, cx))
            .when(tab.show_db_picker, |d| {
                d.child(self.render_db_picker_popover(tab, cx))
            })
            .when(tab.show_saved_picker, |d| {
                d.child(self.render_db_saved_picker_popover(tab, cx))
            })
            .when(tab.show_settings_popover, |d| {
                d.child(self.render_db_settings_popover(tab, cx))
            })
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_query_context_bar(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let alive = self.db_ui.live_sessions.contains_key(&tab.connection_id);
        let conn_name = self.db_ui.connection_name_of(&tab.connection_id);
        let db_label = tab
            .database
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("未选库")
            .to_owned();
        let tab_id_tx = tab.id.clone();
        let tab_id_commit = tab.id.clone();
        let tab_id_rb = tab.id.clone();
        let tx_db = tab.database.clone();
        let tx_cid = tab.connection_id.clone();
        let qid_cancel = tab.query_id.clone();
        let is_saved = tab.saved_query_id.is_some();

        let is_loading = tab.loading;
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(8.0))
            .px(spx(10.0))
            .py(spx(6.0))
            .flex_shrink_0()
            .bg(if tab.in_transaction {
                gpui::Hsla::from(warning()).alpha(0.10)
            } else {
                gpui::Hsla::from(bg_secondary())
            })
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .min_w_0()
                    .child(if tab.loading {
                        div()
                            .id("db-q-cancel-btn")
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .h(spx(26.0))
                            .px(spx(10.0))
                            .rounded(spx(6.0))
                            .bg(danger())
                            .cursor_pointer()
                            .text_size(spx(11.5))
                            .text_color(accent_text())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(qid) = &qid_cancel {
                                    this.backend.cancel_db_query(qid);
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/stop.svg")
                                    .size(spx(11.0))
                                    .text_color(accent_text()),
                            )
                            .child("取消")
                            .into_any_element()
                    } else {
                        div()
                            .id("db-q-run-btn")
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .h(spx(26.0))
                            .px(spx(11.0))
                            .rounded(spx(6.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(spx(11.5))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.execute_current_sql();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/play.svg")
                                    .size(spx(11.0))
                                    .text_color(accent_text()),
                            )
                            .child("执行")
                            .into_any_element()
                    })
                    .child(
                        pill_btn("db-q-explain-btn", "EXPLAIN", false)
                            .when(is_loading, |d| d.opacity(0.45))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !is_loading {
                                    this.execute_explain_sql();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().h(spx(14.0)).w(px(1.0)).bg(border_subtle()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .child(div().size(spx(6.0)).rounded(spx(99.0)).bg(if alive {
                                success()
                            } else {
                                text_secondary()
                            }))
                            .child(
                                div()
                                    .text_size(spx(11.5))
                                    .text_color(text_primary())
                                    .child(conn_name),
                            ),
                    )
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .text_color(text_secondary())
                            .child("/"),
                    )
                    .child(
                        div()
                            .id("db-q-db-picker-btn")
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .h(spx(24.0))
                            .px(spx(8.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .when(!tab.in_transaction && alive && !tab.loading, |d| {
                                d.cursor_pointer().hover(|s| s.bg(bg_hover()))
                            })
                            .when(tab.in_transaction || !alive, |d| d.opacity(0.6))
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                let open = if let Some(q) = this.db_ui.active_query_tab_mut() {
                                    if q.in_transaction || q.loading {
                                        return;
                                    }
                                    q.show_db_picker = !q.show_db_picker;
                                    q.show_saved_picker = false;
                                    q.show_settings_popover = false;
                                    q.db_picker_filter.clear();
                                    q.show_db_picker
                                } else {
                                    false
                                };
                                if open {
                                    this.set_input_value(InputId::DbPickerSearch, "", cx);
                                    this.focus_input(InputId::DbPickerSearch, window, cx);
                                }
                                cx.notify();
                            }))
                            .child(db_label)
                            .child(
                                svg()
                                    .path("icons/chevron-down.svg")
                                    .size(spx(10.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .flex_shrink_0()
                    .child(if tab.in_transaction {
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .child(badge_pill("事务中", warning()))
                            .child(
                                pill_btn("db-q-tx-commit", "提交", false).on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.backend.commit_db_tx(tab_id_commit.clone());
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .id("db-q-tx-rollback")
                                    .px(spx(8.0))
                                    .py(spx(3.0))
                                    .rounded(spx(5.0))
                                    .bg(gpui::Hsla::from(danger()).alpha(0.16))
                                    .border_1()
                                    .border_color(danger())
                                    .cursor_pointer()
                                    .text_size(spx(11.0))
                                    .text_color(danger())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.backend.rollback_db_tx(tab_id_rb.clone());
                                        cx.notify();
                                    }))
                                    .child("回滚"),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .child(
                                div()
                                    .text_size(spx(11.0))
                                    .text_color(text_secondary())
                                    .child("自动提交"),
                            )
                            .child(pill_btn("db-q-tx-begin", "开启事务", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(q) = this.db_ui.active_query_tab_mut()
                                        && q.read_only
                                    {
                                        "只读模式下不可开启事务".clone_into(&mut this.status_line);
                                        cx.notify();
                                        return;
                                    }
                                    if let Some(live) = this.db_ui.live_sessions.get(&tx_cid) {
                                        this.backend.begin_db_tx(
                                            tab_id_tx.clone(),
                                            live.session.session_id.clone(),
                                            tx_db.clone(),
                                        );
                                    }
                                    cx.notify();
                                }),
                            ))
                            .into_any_element()
                    })
                    .child(
                        div()
                            .id("db-q-ro-toggle")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(5.0))
                            .bg(if tab.read_only {
                                gpui::Hsla::from(warning()).alpha(0.2)
                            } else {
                                gpui::Hsla::from(bg_tertiary())
                            })
                            .border_1()
                            .border_color(if tab.read_only {
                                warning()
                            } else {
                                border_subtle()
                            })
                            .cursor_pointer()
                            .text_size(spx(11.0))
                            .text_color(if tab.read_only {
                                warning()
                            } else {
                                text_secondary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                    if !q.in_transaction {
                                        q.read_only = !q.read_only;
                                    }
                                }
                                cx.notify();
                            }))
                            .child(if tab.read_only { "只读" } else { "读写" }),
                    )
                    .child(div().h(spx(14.0)).w(px(1.0)).bg(border_subtle()))
                    .child(
                        IconButton::new(
                            "db-q-save-btn",
                            if is_saved {
                                "icons/star-fill.svg"
                            } else {
                                "icons/star.svg"
                            },
                        )
                        .dims(24.0, 13.0)
                        .tooltip("保存当前 SQL 到收藏")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_active_query_to_favorites();
                            cx.notify();
                        })),
                    )
                    .child(
                        IconButton::new("db-q-saved-list-btn", "icons/folder.svg")
                            .dims(24.0, 13.0)
                            .active(tab.show_saved_picker)
                            .tooltip("已保存的 SQL 脚本")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                    q.show_saved_picker = !q.show_saved_picker;
                                    q.show_db_picker = false;
                                    q.show_settings_popover = false;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        IconButton::new("db-q-settings-btn", "icons/settings.svg")
                            .dims(24.0, 13.0)
                            .active(tab.show_settings_popover)
                            .tooltip("查询执行设置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                    q.show_settings_popover = !q.show_settings_popover;
                                    q.show_db_picker = false;
                                    q.show_saved_picker = false;
                                }
                                cx.notify();
                            })),
                    ),
            )
    }

    pub(super) fn save_active_query_to_favorites(&mut self) {
        let Some((sql, cid, db, title, existing_id)) =
            self.db_ui.active_tab().and_then(|t| match t {
                super::DbTab::Query(q) => Some((
                    q.sql.trim().to_owned(),
                    q.connection_id.clone(),
                    q.database.clone().unwrap_or_default(),
                    q.title.clone(),
                    q.saved_query_id.clone(),
                )),
                super::DbTab::Data(_) => None,
            })
        else {
            return;
        };
        if sql.is_empty() {
            "SQL 为空，无法保存".clone_into(&mut self.status_line);
            return;
        }
        if let Some(sid) = existing_id
            && let Some(existing) = self.db_ui.saved_queries.iter_mut().find(|s| s.id == sid)
        {
            existing.sql = sql;
            existing.database = db;
            existing.updated_at = now_ms();
        } else {
            let new_id = Uuid::new_v4().to_string();
            if let Some(q) = self.db_ui.active_query_tab_mut() {
                q.saved_query_id = Some(new_id.clone());
            }
            self.db_ui.saved_queries.insert(
                0,
                DbSavedQuery {
                    id: new_id,
                    title,
                    sql,
                    connection_id: cid,
                    database: db,
                    updated_at: now_ms(),
                },
            );
        }
        self.backend
            .save_db_saved_queries(&self.db_ui.serialized_saved_queries());
        "已保存到 SQL 收藏夹".clone_into(&mut self.status_line);
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_query_output(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let history_count = self.db_ui.query_history.len();
        let meta = if let Some(err) = &tab.error {
            err.clone()
        } else if let Some(res) = &tab.result {
            if res.has_result_set {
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
            }
        } else {
            "就绪 · Ctrl+Enter 执行查询".to_owned()
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(8.0))
            .px(spx(10.0))
            .py(spx(5.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .flex_1()
                    .min_w_0()
                    .child(output_tab_pill(
                        "db-out-res",
                        "结果".to_owned(),
                        tab.output_tab == DbOutputTab::Result,
                        DbOutputTab::Result,
                        cx,
                    ))
                    .child(output_tab_pill(
                        "db-out-hist",
                        format!("历史 ({history_count})"),
                        tab.output_tab == DbOutputTab::History,
                        DbOutputTab::History,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(spx(11.0))
                            .text_color(
                                if tab.output_tab == DbOutputTab::Result && tab.error.is_some() {
                                    danger()
                                } else {
                                    text_secondary()
                                },
                            )
                            .child(if tab.output_tab == DbOutputTab::History {
                                format!("共 {history_count} 条执行记录")
                            } else {
                                meta
                            }),
                    ),
            )
            .when(
                tab.output_tab == DbOutputTab::Result
                    && tab.result.as_ref().is_some_and(|r| !r.columns.is_empty()),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .w(spx(180.0))
                                    .child(self.input_view(InputId::DbResultFilter)),
                            )
                            .child(pill_btn("db-q-copy-csv", "复制 CSV", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(super::DbTab::Query(q)) = this.db_ui.active_tab()
                                        && let Some(res) = &q.result
                                    {
                                        let idxs = q.visible_indices(res);
                                        let csv =
                                            serialize_grid_csv(&res.columns, &res.rows, &idxs);
                                        cx.write_to_clipboard(ClipboardItem::new_string(csv));
                                        "已复制 CSV".clone_into(&mut this.status_line);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(pill_btn("db-q-exp-csv", "导出 CSV", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let payload = match this.db_ui.active_tab() {
                                        Some(super::DbTab::Query(q)) => {
                                            q.result.as_ref().map(|res| {
                                                let idxs = q.visible_indices(res);
                                                (
                                                    "query-result.csv".to_owned(),
                                                    serialize_grid_csv(
                                                        &res.columns,
                                                        &res.rows,
                                                        &idxs,
                                                    ),
                                                )
                                            })
                                        }
                                        _ => None,
                                    };
                                    if let Some((name, content)) = payload {
                                        this.prompt_save_text_file(name, content, cx);
                                    }
                                }),
                            ))
                            .child(pill_btn("db-q-exp-json", "导出 JSON", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let payload = match this.db_ui.active_tab() {
                                        Some(super::DbTab::Query(q)) => {
                                            q.result.as_ref().map(|res| {
                                                let idxs = q.visible_indices(res);
                                                (
                                                    "query-result.json".to_owned(),
                                                    serialize_grid_json(
                                                        &res.columns,
                                                        &res.rows,
                                                        &idxs,
                                                    ),
                                                )
                                            })
                                        }
                                        _ => None,
                                    };
                                    if let Some((name, content)) = payload {
                                        this.prompt_save_text_file(name, content, cx);
                                    }
                                }),
                            )),
                    )
                },
            );

        let body = match tab.output_tab {
            DbOutputTab::History => self.render_db_history_panel(tab, cx).into_any_element(),
            DbOutputTab::Result => {
                if let Some(err) = &tab.error {
                    div()
                        .id("db-q-err-scroll")
                        .flex_1()
                        .p(spx(14.0))
                        .overflow_y_scroll()
                        .font_family(metrics::mono_font())
                        .text_size(spx(12.0))
                        .text_color(danger())
                        .child(err.clone())
                        .into_any_element()
                } else if let Some(res) = &tab.result {
                    if res.columns.is_empty() {
                        empty_state("icons/check.svg", "执行成功", "该语句未返回结果集。")
                            .into_any_element()
                    } else {
                        self.render_db_query_grid(tab, res, cx).into_any_element()
                    }
                } else {
                    empty_state(
                        "icons/play.svg",
                        "尚未执行查询",
                        "输入 SQL 后点击「执行」或按 Ctrl+Enter 查看结果。",
                    )
                    .into_any_element()
                }
            }
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .child(body)
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_query_grid(
        &self,
        tab: &DbQueryTabState,
        res: &lc_db::DbQueryResult,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let visible = tab.visible_indices(res);
        let visible_len = visible.len();
        let total_w =
            44.0 + f32::from(u16::try_from(res.columns.len()).unwrap_or(u16::MAX)) * 160.0;
        let scroll_handle = tab.grid_scroll.clone();
        let base_scroll = scroll_handle.0.borrow().base_handle.clone();
        let scroll_x = base_scroll.offset().x;

        let mut hdr = div().flex().w(spx(total_w)).ml(scroll_x).child(
            div()
                .w(spx(44.0))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .px(spx(8.0))
                .py(spx(6.0))
                .border_r_1()
                .border_color(border_subtle())
                .text_color(text_secondary())
                .child("#"),
        );
        for (ci, col) in res.columns.iter().enumerate() {
            let sorted = tab.sort_col == Some(ci);
            let label = if sorted {
                if tab.sort_asc {
                    format!("{col} ▲")
                } else {
                    format!("{col} ▼")
                }
            } else {
                col.clone()
            };
            hdr = hdr.child(
                div()
                    .id(("db-q-col", ci))
                    .w(spx(160.0))
                    .flex_shrink_0()
                    .px(spx(8.0))
                    .py(spx(6.0))
                    .border_r_1()
                    .border_color(border_subtle())
                    .bg(if sorted {
                        bg_active_pill()
                    } else {
                        bg_secondary()
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .truncate()
                    .text_color(accent())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(q) = this.db_ui.active_query_tab_mut() {
                            if q.sort_col == Some(ci) {
                                if q.sort_asc {
                                    q.sort_asc = false;
                                } else {
                                    q.sort_col = None;
                                    q.sort_asc = true;
                                }
                            } else {
                                q.sort_col = Some(ci);
                                q.sort_asc = true;
                            }
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let header_wrap = div()
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_color())
            .child(hdr);

        let body = if visible_len == 0 {
            div()
                .flex_1()
                .p(spx(18.0))
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(if tab.result_filter.trim().is_empty() {
                    "结果集为空"
                } else {
                    "当前过滤条件下无匹配行"
                })
                .into_any_element()
        } else {
            let tab_id = tab.id.clone();
            let list_id = gpui::SharedString::from(format!("db-q-grid-list-{}", tab.id));
            let rows_list = gpui::uniform_list(
                list_id,
                visible_len,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let Some(super::DbTab::Query(q)) =
                        this.db_ui.tabs.iter().find(|t| t.id() == tab_id)
                    else {
                        return Vec::new();
                    };
                    let Some(res) = &q.result else {
                        return Vec::new();
                    };
                    let col_count = res.columns.len().max(1);
                    let mut out = Vec::with_capacity(range.len());
                    for di in range {
                        let Some(&row_idx) = visible.get(di) else {
                            continue;
                        };
                        let Some(row) = res.rows.get(row_idx) else {
                            continue;
                        };
                        let mut r_el = div()
                            .flex()
                            .items_center()
                            .h(spx(28.0))
                            .w(spx(total_w))
                            .bg(if di % 2 == 0 {
                                bg_primary()
                            } else {
                                bg_panel()
                            })
                            .border_b_1()
                            .border_color(border_subtle())
                            .child(
                                div()
                                    .w(spx(44.0))
                                    .h_full()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .px(spx(8.0))
                                    .border_r_1()
                                    .border_color(border_subtle())
                                    .text_color(text_secondary())
                                    .child((di + 1).to_string()),
                            );
                        for (ci, col) in res.columns.iter().enumerate() {
                            let raw = row.get(col);
                            let is_null = matches!(raw, None | Some(Value::Null));
                            let s = format_cell_value(raw);
                            let s_copy = s.clone();
                            let cell_id = di.saturating_mul(col_count).saturating_add(ci);
                            let cell = div()
                                .id(("db-q-cell", cell_id))
                                .w(spx(160.0))
                                .h_full()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .px(spx(8.0))
                                .border_r_1()
                                .border_color(border_subtle())
                                .hover(|st| st.bg(bg_hover()))
                                .overflow_hidden()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        if ev.click_count >= 2 {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                s_copy.clone(),
                                            ));
                                            "已复制单元格内容".clone_into(&mut this.status_line);
                                            cx.notify();
                                        }
                                    }),
                                );
                            let cell = if is_null {
                                cell.child(badge_pill("NULL", text_secondary()))
                            } else {
                                cell.child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .text_color(text_primary())
                                        .child(s),
                                )
                            };
                            r_el = r_el.child(cell);
                        }
                        out.push(r_el.into_any_element());
                    }
                    out
                }),
            )
            .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
            .track_scroll(&scroll_handle)
            .flex_1()
            .w_full()
            .h_full();

            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(rows_list)
                .child(crate::ui::vertical_scrollbar(
                    "db-q-grid-vsb",
                    base_scroll.clone(),
                ))
                .child(crate::ui::horizontal_scrollbar(
                    "db-q-grid-hsb",
                    base_scroll,
                ))
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .font_family(metrics::mono_font())
            .text_size(spx(metrics::CAPTION))
            .child(header_wrap)
            .child(body)
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_history_panel(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let only_cur = self.db_ui.history_only_current;
        let sf = self.db_ui.history_status_filter;
        let filtered: Vec<(usize, &super::DbHistoryEntry)> = self
            .db_ui
            .query_history
            .iter()
            .enumerate()
            .filter(|(_, h)| !only_cur || h.connection_id == tab.connection_id)
            .filter(|(_, h)| match sf {
                DbHistoryStatusFilter::All => true,
                DbHistoryStatusFilter::Success => h.status == "success",
                DbHistoryStatusFilter::Failed => h.status == "failed",
                DbHistoryStatusFilter::Cancelled => h.status == "cancelled",
                DbHistoryStatusFilter::Slow => h.duration_ms >= 500,
            })
            .collect();

        let mut toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .px(spx(10.0))
            .py(spx(6.0))
            .gap(spx(6.0))
            .bg(bg_panel())
            .border_b_1()
            .border_color(border_subtle());
        let mut filters = div().flex().items_center().gap(spx(4.0));
        for (idx, (val, label)) in [
            (DbHistoryStatusFilter::All, "全部"),
            (DbHistoryStatusFilter::Success, "成功"),
            (DbHistoryStatusFilter::Failed, "失败"),
            (DbHistoryStatusFilter::Cancelled, "已取消"),
            (DbHistoryStatusFilter::Slow, "慢查询(≥500ms)"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = sf == val;
            filters = filters.child(
                div()
                    .id(("db-hist-sf", idx))
                    .px(spx(7.0))
                    .py(px(2.0))
                    .rounded(spx(4.0))
                    .bg(if active {
                        bg_active_pill()
                    } else {
                        bg_primary()
                    })
                    .border_1()
                    .border_color(if active { accent() } else { border_subtle() })
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.db_ui.history_status_filter = val;
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        toolbar = toolbar.child(filters).child(
            div()
                .flex()
                .items_center()
                .gap(spx(6.0))
                .child(
                    pill_btn(
                        "db-hist-only-cur",
                        if only_cur {
                            "仅当前连接 ✓"
                        } else {
                            "全部连接"
                        },
                        only_cur,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.db_ui.history_only_current = !this.db_ui.history_only_current;
                        cx.notify();
                    })),
                )
                .child(
                    pill_btn("db-hist-clear", "清空", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.db_ui.query_history.clear();
                            this.backend.save_db_query_history(&[]);
                            "已清空查询历史".clone_into(&mut this.status_line);
                            cx.notify();
                        },
                    )),
                ),
        );

        let mut list = div()
            .id("db-hist-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(spx(10.0))
            .gap(spx(6.0))
            .overflow_y_scroll();

        if filtered.is_empty() {
            list = list.child(empty_state(
                "icons/history.svg",
                "暂无匹配历史",
                "执行 SQL 后会记录在此并自动持久化。",
            ));
        } else {
            for (hi, entry) in filtered {
                let sql_fill = entry.sql.clone();
                let sql_run = entry.sql.clone();
                let db_run = entry.database.clone();
                let hist_cid = entry.connection_id.clone();
                let dot_color = match entry.status {
                    "success" => success(),
                    "cancelled" => warning(),
                    _ => danger(),
                };
                list = list.child(
                    div()
                        .id(("db-hist-row", hi))
                        .flex()
                        .flex_col()
                        .gap(spx(5.0))
                        .p(spx(9.0))
                        .rounded(spx(7.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spx(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spx(6.0))
                                        .child(div().size(spx(7.0)).rounded(spx(99.0)).bg(dot_color))
                                        .child(badge_pill(entry.connection_name.clone(), text_secondary()))
                                        .when_some(entry.database.clone(), |d, db| {
                                            d.child(badge_pill(db, accent()))
                                        })
                                        .child(
                                            div()
                                                .font_family(metrics::mono_font())
                                                .text_size(spx(10.5))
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
                                        .gap(spx(4.0))
                                        .child(pill_btn(("db-hf", hi), "填入", false).on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                                    q.sql.clone_from(&sql_fill);
                                                    q.dirty = true;
                                                }
                                                this.set_input_value(
                                                    InputId::DbSql,
                                                    sql_fill.clone(),
                                                    cx,
                                                );
                                                this.focus_input(InputId::DbSql, window, cx);
                                                "已填入历史 SQL".clone_into(&mut this.status_line);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(pill_btn(("db-hr", hi), "重跑", true).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let same_conn = this
                                                    .db_ui
                                                    .active_query_tab_mut()
                                                    .is_none_or(|q| {
                                                        hist_cid.is_empty()
                                                            || q.connection_id == hist_cid
                                                    });
                                                if !same_conn {
                                                    "历史 SQL 来自其他连接，已阻止跨连接直接重跑（请先切换到对应连接或点「填入」）"
                                                        .clone_into(&mut this.status_line);
                                                    cx.notify();
                                                    return;
                                                }
                                                if let Some(q) = this.db_ui.active_query_tab_mut() {
                                                    q.sql.clone_from(&sql_run);
                                                    if db_run.is_some() && !q.in_transaction {
                                                        q.database.clone_from(&db_run);
                                                    }
                                                }
                                                this.set_input_value(
                                                    InputId::DbSql,
                                                    sql_run.clone(),
                                                    cx,
                                                );
                                                this.execute_current_sql();
                                                cx.notify();
                                            }),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .truncate()
                                .child(entry.sql.clone()),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(list)
    }

    fn render_db_picker_popover(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let needle = tab.db_picker_filter.trim().to_ascii_lowercase();
        let dbs: Vec<String> = self
            .db_ui
            .live_sessions
            .get(&tab.connection_id)
            .map(|live| {
                live.databases
                    .iter()
                    .filter(|d| needle.is_empty() || d.to_ascii_lowercase().contains(&needle))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();

        let mut list = div()
            .id("db-picker-list-scroll")
            .flex()
            .flex_col()
            .max_h(spx(220.0))
            .overflow_y_scroll()
            .gap(px(1.0));
        for (i, db) in dbs.into_iter().enumerate() {
            let active = tab.database.as_deref() == Some(db.as_str());
            let db_sel = db.clone();
            list = list.child(
                div()
                    .id(("db-picker-opt", i))
                    .px(spx(8.0))
                    .py(spx(5.0))
                    .rounded(spx(4.0))
                    .bg(if active {
                        bg_active_pill()
                    } else {
                        bg_primary()
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.5))
                    .text_color(text_primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(q) = this.db_ui.active_query_tab_mut() {
                            q.database = Some(db_sel.clone());
                            q.show_db_picker = false;
                            q.db_picker_filter.clear();
                        }
                        cx.notify();
                    }))
                    .child(db),
            );
        }

        div()
            .absolute()
            .top(px(40.0))
            .left(px(180.0))
            .w(spx(260.0))
            .p(spx(8.0))
            .gap(spx(6.0))
            .flex()
            .flex_col()
            .rounded(spx(8.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .child(self.input_view(InputId::DbPickerSearch))
            .child(list)
    }

    fn render_db_saved_picker_popover(
        &self,
        _tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut list = div()
            .id("db-saved-list-scroll")
            .flex()
            .flex_col()
            .max_h(spx(260.0))
            .overflow_y_scroll()
            .gap(spx(4.0));
        if self.db_ui.saved_queries.is_empty() {
            list = list.child(
                div()
                    .p(spx(12.0))
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("暂无收藏的 SQL，点击工具栏星标保存当前脚本"),
            );
        } else {
            for (i, item) in self.db_ui.saved_queries.iter().enumerate() {
                let sid_del = item.id.clone();
                let item_apply = item.clone();
                list = list.child(
                    div()
                        .id(("db-saved-item", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(6.0))
                        .p(spx(7.0))
                        .rounded(spx(5.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_subtle())
                        .hover(|s| s.bg(bg_hover()))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(q) = this.db_ui.active_query_tab_mut() {
                                q.sql.clone_from(&item_apply.sql);
                                q.saved_query_id = Some(item_apply.id.clone());
                                q.title.clone_from(&item_apply.title);
                                q.dirty = false;
                                if !item_apply.database.is_empty() && !q.in_transaction {
                                    q.database = Some(item_apply.database.clone());
                                }
                                q.show_saved_picker = false;
                            }
                            this.set_input_value(InputId::DbSql, item_apply.sql.clone(), cx);
                            "已载入收藏的 SQL".clone_into(&mut this.status_line);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(spx(11.5))
                                        .text_color(text_primary())
                                        .child(item.title.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(10.0))
                                        .text_color(text_secondary())
                                        .child(item.sql.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("db-saved-del", i))
                                .p(spx(4.0))
                                .rounded(spx(4.0))
                                .hover(|s| s.bg(gpui::Hsla::from(danger()).alpha(0.18)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.db_ui.saved_queries.retain(|q| q.id != sid_del);
                                    this.backend.save_db_saved_queries(
                                        &this.db_ui.serialized_saved_queries(),
                                    );
                                    "已删除收藏的 SQL".clone_into(&mut this.status_line);
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/trash.svg")
                                        .size(spx(11.0))
                                        .text_color(danger()),
                                ),
                        ),
                );
            }
        }

        div()
            .absolute()
            .top(px(40.0))
            .right(px(34.0))
            .w(spx(320.0))
            .p(spx(8.0))
            .gap(spx(6.0))
            .flex()
            .flex_col()
            .rounded(spx(8.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .child(
                div()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("已保存的 SQL 脚本"),
            )
            .child(list)
    }

    fn render_db_settings_popover(
        &self,
        tab: &DbQueryTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let mut rows_row = div().flex().gap(spx(4.0));
        for n in [200usize, 500, 1000, 5000] {
            let active = tab.max_rows == n;
            rows_row = rows_row.child(pill_btn(("db-set-mr", n), format!("{n}"), active).on_click(
                cx.listener(move |this, _, _, cx| {
                    if let Some(q) = this.db_ui.active_query_tab_mut() {
                        q.max_rows = n;
                    }
                    cx.notify();
                }),
            ));
        }
        let mut to_row = div().flex().gap(spx(4.0));
        for secs in [15u64, 30, 60, 120] {
            let ms = secs * 1000;
            let active = tab.timeout_ms == ms;
            to_row = to_row.child(
                pill_btn(("db-set-to", secs as usize), format!("{secs}s"), active).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if let Some(q) = this.db_ui.active_query_tab_mut() {
                            q.timeout_ms = ms;
                        }
                        cx.notify();
                    }),
                ),
            );
        }

        div()
            .absolute()
            .top(px(40.0))
            .right(px(8.0))
            .w(spx(260.0))
            .p(spx(10.0))
            .gap(spx(8.0))
            .flex()
            .flex_col()
            .rounded(spx(8.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .child(
                div()
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child("最大返回行数"),
            )
            .child(rows_row)
            .child(
                div()
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child("查询超时"),
            )
            .child(to_row)
    }
}

fn editor_size_btn(
    label: &'static str,
    target_h: f32,
    current_h: f32,
    cx: &mut Context<LiteConnectGpuiApp>,
) -> impl IntoElement + use<> {
    let active = (current_h - target_h).abs() < 4.0;
    div()
        .id(gpui::SharedString::from(format!("db-ed-h-{label}")))
        .px(spx(6.0))
        .py(px(1.0))
        .rounded(spx(3.0))
        .bg(if active {
            bg_active_pill()
        } else {
            bg_secondary()
        })
        .cursor_pointer()
        .text_size(spx(10.0))
        .text_color(if active {
            text_primary()
        } else {
            text_secondary()
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(q) = this.db_ui.active_query_tab_mut() {
                q.editor_height = target_h;
            }
            cx.notify();
        }))
        .child(label)
}

fn output_tab_pill(
    id: &'static str,
    label: String,
    active: bool,
    target: DbOutputTab,
    cx: &mut Context<LiteConnectGpuiApp>,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .px(spx(8.0))
        .py(px(2.0))
        .rounded(spx(5.0))
        .bg(if active { accent() } else { bg_primary() })
        .border_1()
        .border_color(if active { accent() } else { border_subtle() })
        .cursor_pointer()
        .text_size(spx(11.0))
        .text_color(if active {
            accent_text()
        } else {
            text_secondary()
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(q) = this.db_ui.active_query_tab_mut() {
                q.output_tab = target;
            }
            cx.notify();
        }))
        .child(label)
}
