use super::{
    DbCellContextMenu, DbDataTabState, DbTablePanel, FILTER_OPS, PAGE_SIZE_OPTIONS,
    format_cell_value, serialize_grid_csv, serialize_grid_json, strip_leading_where,
};
use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, bg_active_pill, bg_hover, bg_panel, bg_primary, bg_secondary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, text_primary, text_secondary, warning,
};
use crate::ui::spx;
use crate::ui::{IconButton, badge_pill, empty_state, metrics, pill_btn};
use gpui::{ClipboardItem, Context, MouseButton, MouseDownEvent, div, prelude::*, px, svg};
use serde_json::Value;
use std::collections::BTreeMap;

impl LiteConnectGpuiApp {
    pub(super) fn render_db_table_workspace(
        &self,
        tab: &DbDataTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let conn_name = self.db_ui.connection_name_of(&tab.connection_id);
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .h(spx(34.0))
            .flex_shrink_0()
            .px(spx(12.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .min_w_0()
                    .child(
                        svg()
                            .path("icons/table.svg")
                            .size(spx(13.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .child(format!("{conn_name} / {} / ", tab.database)),
                    )
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .child(tab.table.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(4.0))
                    .child(panel_tab_btn(
                        "db-tp-data",
                        "数据",
                        "icons/table.svg",
                        tab.panel == DbTablePanel::Data,
                        DbTablePanel::Data,
                        cx,
                    ))
                    .child(panel_tab_btn(
                        "db-tp-struct",
                        "结构",
                        "icons/columns.svg",
                        tab.panel == DbTablePanel::Structure,
                        DbTablePanel::Structure,
                        cx,
                    )),
            );

        let body = match tab.panel {
            DbTablePanel::Data => self.render_db_data_tab(tab, cx).into_any_element(),
            DbTablePanel::Structure => self.render_db_structure_tab(tab, cx).into_any_element(),
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(head)
            .child(body)
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_data_tab(
        &self,
        tab: &DbDataTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let dirty_count = tab.dirty_rows.len();
        let selected_count = tab.selected_rows.len();
        let has_pk = !tab.pk_columns.is_empty();
        let cols: Vec<String> = tab
            .result
            .as_ref()
            .map(|r| r.columns.clone())
            .unwrap_or_else(|| tab.columns_meta.iter().map(|c| c.name.clone()).collect());
        let cur_col_label = cols
            .get(tab.filter_col_idx)
            .cloned()
            .unwrap_or_else(|| "列".to_owned());
        let (_, cur_op_label) = FILTER_OPS
            .get(tab.filter_op_idx)
            .copied()
            .unwrap_or(("eq", "="));
        let col_count_for_cycle = cols.len().max(1);
        let tid_refresh = tab.id.clone();

        let toolbar = div()
            .flex()
            .flex_col()
            .gap(spx(5.0))
            .px(spx(10.0))
            .py(spx(6.0))
            .flex_shrink_0()
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(
                        div()
                            .id("db-tf-col-cycle")
                            .px(spx(7.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(d) = this.db_ui.active_data_tab_mut() {
                                    d.filter_col_idx = (d.filter_col_idx + 1) % col_count_for_cycle;
                                }
                                cx.notify();
                            }))
                            .child(cur_col_label),
                    )
                    .child(
                        div()
                            .id("db-tf-op-cycle")
                            .px(spx(7.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.0))
                            .text_color(accent())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(d) = this.db_ui.active_data_tab_mut() {
                                    d.filter_op_idx = (d.filter_op_idx + 1) % FILTER_OPS.len();
                                }
                                cx.notify();
                            }))
                            .child(cur_op_label),
                    )
                    .child(
                        div()
                            .w(spx(140.0))
                            .child(self.input_view(InputId::DbFilterValue)),
                    )
                    .child(pill_btn("db-tf-add", "+ 条件", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.add_active_db_column_filter(cx);
                            cx.notify();
                        },
                    )))
                    .child(div().h(spx(14.0)).w(px(1.0)).bg(border_subtle()))
                    .child(
                        div()
                            .flex_1()
                            .child(self.input_view(InputId::DbTableFilter)),
                    )
                    .child(pill_btn("db-tf-apply", "筛选", true).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.apply_db_table_filter();
                            cx.notify();
                        },
                    )))
                    .when(
                        !tab.column_filters.is_empty() || !tab.where_filter.trim().is_empty(),
                        |d| {
                            d.child(pill_btn("db-tf-clear", "清空", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                                        d.column_filters.clear();
                                        d.where_filter.clear();
                                        d.page = 1;
                                        Some(d.id.clone())
                                    } else {
                                        None
                                    };
                                    this.set_input_value(InputId::DbTableFilter, "", cx);
                                    if let Some(tid) = tid {
                                        this.reload_db_data_tab(&tid);
                                    }
                                    cx.notify();
                                },
                            )))
                        },
                    ),
            )
            .when(!tab.column_filters.is_empty(), |d| {
                let mut chips = div().flex().flex_wrap().items_center().gap(spx(4.0));
                for (fi, f) in tab.column_filters.iter().enumerate() {
                    let op_txt = FILTER_OPS
                        .iter()
                        .find(|(k, _)| *k == f.op.as_str())
                        .map_or(f.op.as_str(), |(_, l)| *l);
                    let label = match &f.value {
                        Some(v) => format!("{} {op_txt} '{v}'", f.column),
                        None => format!("{} {op_txt}", f.column),
                    };
                    chips = chips.child(
                        div()
                            .id(("db-fchip", fi))
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .px(spx(6.0))
                            .py(px(1.0))
                            .rounded(spx(99.0))
                            .bg(gpui::Hsla::from(accent()).alpha(0.14))
                            .border_1()
                            .border_color(gpui::Hsla::from(accent()).alpha(0.3))
                            .cursor_pointer()
                            .font_family(metrics::mono_font())
                            .text_size(spx(10.5))
                            .text_color(accent())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                                    if fi < d.column_filters.len() {
                                        d.column_filters.remove(fi);
                                        d.page = 1;
                                    }
                                    Some(d.id.clone())
                                } else {
                                    None
                                };
                                if let Some(tid) = tid {
                                    this.reload_db_data_tab(&tid);
                                }
                                cx.notify();
                            }))
                            .child(label)
                            .child("×"),
                    );
                }
                d.child(chips)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .child(
                                IconButton::new("db-dt-refresh", "icons/refresh.svg")
                                    .dims(24.0, 12.0)
                                    .tooltip("刷新数据")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.reload_db_data_tab(&tid_refresh);
                                        cx.notify();
                                    })),
                            )
                            .child(div().h(spx(12.0)).w(px(1.0)).bg(border_subtle()))
                            .when(has_pk, |d| {
                                d.child(pill_btn("db-dt-insert", "+ 新增行", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(d) = this.db_ui.active_data_tab_mut()
                                            && let Some(res) = &d.result
                                        {
                                            let mut map = BTreeMap::new();
                                            for col in &res.columns {
                                                map.insert(col.clone(), Value::Null);
                                            }
                                            d.inserting_row = Some(map);
                                        }
                                        cx.notify();
                                    }),
                                ))
                                .when(dirty_count > 0, |b| {
                                    b.child(
                                        pill_btn(
                                            "db-dt-save",
                                            format!("保存 ({dirty_count})"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.save_active_db_dirty_rows();
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        pill_btn("db-dt-discard", "放弃", false).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(d) = this.db_ui.active_data_tab_mut() {
                                                    d.dirty_rows.clear();
                                                    d.editing_cell = None;
                                                }
                                                "已放弃未保存的修改"
                                                    .clone_into(&mut this.status_line);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .when(selected_count > 0, |b| {
                                    b.child(
                                        div()
                                            .id("db-dt-del-rows")
                                            .px(spx(8.0))
                                            .py(spx(3.0))
                                            .rounded(spx(5.0))
                                            .bg(gpui::Hsla::from(danger()).alpha(0.16))
                                            .border_1()
                                            .border_color(danger())
                                            .cursor_pointer()
                                            .text_size(spx(11.0))
                                            .text_color(danger())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.delete_active_db_selected_rows();
                                                cx.notify();
                                            }))
                                            .child(format!("删除 ({selected_count})")),
                                    )
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .child(pill_btn("db-dt-copy-csv", "复制 CSV", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(super::DbTab::Data(d)) = this.db_ui.active_tab()
                                        && let Some(res) = &d.result
                                    {
                                        let idxs: Vec<usize> = (0..res.rows.len()).collect();
                                        let csv =
                                            serialize_grid_csv(&res.columns, &res.rows, &idxs);
                                        cx.write_to_clipboard(ClipboardItem::new_string(csv));
                                        "已复制当前页 CSV".clone_into(&mut this.status_line);
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(pill_btn("db-dt-exp-json", "导出页 JSON", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let payload = match this.db_ui.active_tab() {
                                        Some(super::DbTab::Data(d)) => {
                                            d.result.as_ref().map(|res| {
                                                let idxs: Vec<usize> =
                                                    (0..res.rows.len()).collect();
                                                (
                                                    format!("{}.json", d.table),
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
                            ))
                            .child(pill_btn("db-dt-exp-all", "导出全表 CSV", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    let req = match this.db_ui.active_tab() {
                                        Some(super::DbTab::Data(d)) => Some((
                                            d.connection_id.clone(),
                                            d.database.clone(),
                                            d.table.clone(),
                                            lc_db::DbBrowseOptions {
                                                order_by: d.sort_col.clone(),
                                                order_dir: d.sort_col.as_ref().map(|_| {
                                                    if d.sort_asc { "asc" } else { "desc" }
                                                        .to_owned()
                                                }),
                                                where_clause: {
                                                    let w = strip_leading_where(&d.where_filter);
                                                    (!w.is_empty()).then(|| w.to_owned())
                                                },
                                                filters: d.column_filters.clone(),
                                            },
                                        )),
                                        _ => None,
                                    };
                                    if let Some((cid, db, tbl, opts)) = req {
                                        this.prompt_export_table_csv(cid, db, tbl, opts, cx);
                                    }
                                }),
                            )),
                    ),
            );

        let body = if tab.loading {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child("正在加载表数据…")
                .into_any_element()
        } else if let Some(err) = &tab.error {
            div()
                .flex_1()
                .p(spx(14.0))
                .font_family(metrics::mono_font())
                .text_size(spx(12.0))
                .text_color(danger())
                .child(err.clone())
                .into_any_element()
        } else if let Some(res) = &tab.result {
            self.render_db_editable_grid(tab, res, cx)
                .into_any_element()
        } else {
            empty_state("icons/table.svg", "暂无数据", "等待加载表数据…").into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(toolbar)
            .child(body)
            .child(self.render_db_data_footer(tab, cx))
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_editable_grid(
        &self,
        tab: &DbDataTabState,
        res: &lc_db::DbTableBrowseResult,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let has_pk = !tab.pk_columns.is_empty();
        let prefix_w = if has_pk { 76.0 } else { 44.0 };
        let total_w =
            prefix_w + f32::from(u16::try_from(res.columns.len()).unwrap_or(u16::MAX)) * 160.0;
        let scroll_handle = tab.grid_scroll.clone();
        let base_scroll = scroll_handle.0.borrow().base_handle.clone();
        let scroll_x = base_scroll.offset().x;

        let mut hdr = div()
            .flex()
            .w(spx(total_w))
            .ml(scroll_x)
            .when(has_pk, |d| {
                d.child(
                    div()
                        .w(spx(32.0))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .border_r_1()
                        .border_color(border_subtle())
                        .text_color(text_secondary())
                        .child("选"),
                )
            })
            .child(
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
            let is_pk = tab.pk_columns.contains(col);
            let is_sorted = tab.sort_col.as_deref() == Some(col.as_str());
            let label = if is_sorted {
                if tab.sort_asc {
                    format!("{col} ▲")
                } else {
                    format!("{col} ▼")
                }
            } else {
                col.clone()
            };
            let col_sort = col.clone();
            hdr = hdr.child(
                div()
                    .id(("db-dt-col", ci))
                    .w(spx(160.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(spx(4.0))
                    .px(spx(8.0))
                    .py(spx(6.0))
                    .border_r_1()
                    .border_color(border_subtle())
                    .bg(if is_sorted {
                        bg_active_pill()
                    } else {
                        bg_secondary()
                    })
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                            if d.sort_col.as_deref() == Some(col_sort.as_str()) {
                                if d.sort_asc {
                                    d.sort_asc = false;
                                } else {
                                    d.sort_col = None;
                                    d.sort_asc = true;
                                }
                            } else {
                                d.sort_col = Some(col_sort.clone());
                                d.sort_asc = true;
                            }
                            d.page = 1;
                            Some(d.id.clone())
                        } else {
                            None
                        };
                        if let Some(tid) = tid {
                            this.reload_db_data_tab(&tid);
                        }
                        cx.notify();
                    }))
                    .when(is_pk, |d| {
                        d.child(
                            svg()
                                .path("icons/key.svg")
                                .size(spx(10.0))
                                .text_color(warning()),
                        )
                    })
                    .child(div().truncate().text_color(accent()).child(label)),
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

        let mut grid = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .font_family(metrics::mono_font())
            .text_size(spx(metrics::CAPTION))
            .child(header_wrap);

        if let Some(ins) = &tab.inserting_row {
            let mut ins_row = div()
                .flex()
                .w(spx(total_w))
                .ml(scroll_x)
                .bg(gpui::Hsla::from(accent()).alpha(0.08))
                .border_b_1()
                .border_color(accent())
                .when(has_pk, |d| {
                    d.child(
                        div()
                            .w(spx(32.0))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(border_subtle()),
                    )
                })
                .child(
                    div()
                        .w(spx(44.0))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .py(spx(5.0))
                        .border_r_1()
                        .border_color(border_subtle())
                        .text_color(accent())
                        .child("+"),
                );
            for (ci, col) in res.columns.iter().enumerate() {
                let is_editing = tab.inserting_col.as_deref() == Some(col.as_str());
                let val_s = format_cell_value(ins.get(col));
                let col_edit = col.clone();
                let draft_init = if matches!(ins.get(col), None | Some(Value::Null)) {
                    String::new()
                } else {
                    val_s.clone()
                };
                ins_row = ins_row.child(
                    div()
                        .id(("db-ins-cell", ci))
                        .w(spx(160.0))
                        .flex_shrink_0()
                        .px(spx(6.0))
                        .py(spx(4.0))
                        .border_r_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(d) = this.db_ui.active_data_tab_mut() {
                                d.editing_cell = Some((usize::MAX, col_edit.clone()));
                                d.inserting_col = Some(col_edit.clone());
                                d.edit_draft.clone_from(&draft_init);
                            }
                            this.set_input_value(InputId::DbCellEdit, draft_init.clone(), cx);
                            this.focus_input(InputId::DbCellEdit, window, cx);
                            cx.notify();
                        }))
                        .child(if is_editing {
                            self.input_view(InputId::DbCellEdit)
                        } else {
                            div()
                                .truncate()
                                .text_color(text_primary())
                                .child(val_s)
                                .into_any_element()
                        }),
                );
            }
            grid = grid
                .child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(ins_row),
                )
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(spx(6.0))
                        .px(spx(10.0))
                        .py(spx(5.0))
                        .bg(bg_secondary())
                        .border_b_1()
                        .border_color(border_subtle())
                        .child(
                            pill_btn("db-ins-confirm", "确认插入", true).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.commit_active_db_insert();
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            pill_btn("db-ins-cancel", "取消", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(d) = this.db_ui.active_data_tab_mut() {
                                        d.inserting_row = None;
                                        d.inserting_col = None;
                                        d.editing_cell = None;
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                );
        }

        if res.rows.is_empty() {
            return grid.child(
                div()
                    .p(spx(18.0))
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child("当前条件下无数据"),
            );
        }

        let row_count = res.rows.len();
        let tab_id = tab.id.clone();
        let list_id = gpui::SharedString::from(format!("db-dt-grid-list-{}", tab.id));
        let rows_list = gpui::uniform_list(
            list_id,
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let Some(super::DbTab::Data(d)) = this.db_ui.tabs.iter().find(|t| t.id() == tab_id)
                else {
                    return Vec::new();
                };
                let Some(res) = &d.result else {
                    return Vec::new();
                };
                let has_pk = !d.pk_columns.is_empty();
                let col_count = res.columns.len().max(1);
                let offset = (d.page.saturating_sub(1)).saturating_mul(d.page_size);
                let mut out = Vec::with_capacity(range.len());

                for ri in range {
                    let Some(row) = res.rows.get(ri) else {
                        continue;
                    };
                    let is_sel = d.selected_rows.contains(&ri);
                    let dirty_map = d.dirty_rows.get(&ri);
                    let mut r_el = div()
                        .flex()
                        .items_center()
                        .h(spx(28.0))
                        .w(spx(total_w))
                        .bg(if is_sel {
                            gpui::Hsla::from(accent()).alpha(0.12)
                        } else if ri % 2 == 0 {
                            gpui::Hsla::from(bg_primary())
                        } else {
                            gpui::Hsla::from(bg_panel())
                        })
                        .border_b_1()
                        .border_color(border_subtle())
                        .when(has_pk, |row_div| {
                            row_div.child(
                                div()
                                    .id(("db-row-chk", ri))
                                    .w(spx(32.0))
                                    .h_full()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .border_r_1()
                                    .border_color(border_subtle())
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(d) = this.db_ui.active_data_tab_mut()
                                            && !d.selected_rows.remove(&ri)
                                        {
                                            d.selected_rows.insert(ri);
                                        }
                                        cx.notify();
                                    }))
                                    .child(if is_sel { "☑" } else { "☐" }),
                            )
                        })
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
                                .child((offset + ri as u64 + 1).to_string()),
                        );

                    for (ci, col) in res.columns.iter().enumerate() {
                        let effective = dirty_map.and_then(|m| m.get(col)).or_else(|| row.get(col));
                        let is_dirty = dirty_map.is_some_and(|m| m.contains_key(col));
                        let is_null = matches!(effective, None | Some(Value::Null));
                        let is_editing = d
                            .editing_cell
                            .as_ref()
                            .is_some_and(|(er, ec)| *er == ri && ec == col);
                        let val_str = format_cell_value(effective);
                        let val_copy = val_str.clone();
                        let val_json = effective.cloned().unwrap_or(Value::Null);
                        let col_edit = col.clone();
                        let col_ctx = col.clone();
                        let tab_id_ctx = d.id.clone();
                        let cid_id = ri.saturating_mul(col_count).saturating_add(ci);

                        let cell = div()
                            .id(("db-dt-cell", cid_id))
                            .w(spx(160.0))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .px(spx(8.0))
                            .border_r_1()
                            .border_color(border_subtle())
                            .when(is_dirty, |cell_div| {
                                cell_div.bg(gpui::Hsla::from(warning()).alpha(0.16))
                            })
                            .hover(|s| s.bg(bg_hover()))
                            .overflow_hidden()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.db_ui.cell_menu = Some(DbCellContextMenu {
                                        pos: ev.position,
                                        tab_id: tab_id_ctx.clone(),
                                        column: col_ctx.clone(),
                                        value: val_json.clone(),
                                    });
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    if ev.click_count >= 2 {
                                        if has_pk {
                                            let draft = if is_null {
                                                "NULL".to_owned()
                                            } else {
                                                val_copy.clone()
                                            };
                                            if let Some(d) = this.db_ui.active_data_tab_mut() {
                                                d.editing_cell = Some((ri, col_edit.clone()));
                                                d.inserting_col = None;
                                                d.edit_draft.clone_from(&draft);
                                            }
                                            this.set_input_value(InputId::DbCellEdit, draft, cx);
                                            this.focus_input(InputId::DbCellEdit, window, cx);
                                        } else {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                val_copy.clone(),
                                            ));
                                            "已复制单元格内容（无主键只读）"
                                                .clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }
                                }),
                            );

                        let cell = if is_editing {
                            cell.child(this.input_view(InputId::DbCellEdit))
                        } else if is_null {
                            cell.child(badge_pill("NULL", text_secondary()))
                        } else {
                            cell.child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_color(text_primary())
                                    .child(val_str),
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

        grid.child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(rows_list)
                .child(crate::ui::vertical_scrollbar(
                    "db-dt-grid-vsb",
                    base_scroll.clone(),
                ))
                .child(crate::ui::horizontal_scrollbar(
                    "db-dt-grid-hsb",
                    base_scroll,
                )),
        )
    }

    fn render_db_data_footer(
        &self,
        tab: &DbDataTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let total_txt = tab.result.as_ref().map_or_else(String::new, |r| {
            format!("共 {} 行 · {} ms", r.total, r.duration_ms)
        });
        let max_page = tab.result.as_ref().map_or(1, |r| {
            let t = u64::try_from(r.total.max(0)).unwrap_or(0);
            t.div_ceil(tab.page_size.max(1)).max(1)
        });
        let cur_page = tab.page;
        let has_prev = cur_page > 1;
        let has_next = tab.result.as_ref().is_some_and(|r| r.has_next);

        let mut size_row = div().flex().items_center().gap(spx(3.0));
        for &sz in PAGE_SIZE_OPTIONS {
            let active = tab.page_size == sz;
            size_row = size_row.child(
                div()
                    .id(("db-psz", sz as usize))
                    .px(spx(5.0))
                    .py(px(1.0))
                    .rounded(spx(3.0))
                    .bg(if active {
                        bg_active_pill()
                    } else {
                        bg_secondary()
                    })
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                            d.page_size = sz;
                            d.page = 1;
                            Some(d.id.clone())
                        } else {
                            None
                        };
                        if let Some(tid) = tid {
                            this.reload_db_data_tab(&tid);
                        }
                        cx.notify();
                    }))
                    .child(format!("{sz}/页")),
            );
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(spx(32.0))
            .flex_shrink_0()
            .px(spx(10.0))
            .bg(bg_secondary())
            .border_t_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .child(if tab.pk_columns.is_empty() {
                        badge_pill("无主键（只读）", warning())
                    } else {
                        badge_pill(format!("PK: {}", tab.pk_columns.join(", ")), accent())
                    })
                    .child(
                        div()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .child(total_txt),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(
                        div()
                            .id("db-dt-prev")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .when(has_prev, |d| d.cursor_pointer().hover(|s| s.bg(bg_hover())))
                            .when(!has_prev, |d| d.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !has_prev {
                                    return;
                                }
                                let next_p = cur_page.saturating_sub(1).max(1);
                                let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                                    d.page = next_p;
                                    Some(d.id.clone())
                                } else {
                                    None
                                };
                                this.set_input_value(InputId::DbPageJump, next_p.to_string(), cx);
                                if let Some(tid) = tid {
                                    this.reload_db_data_tab(&tid);
                                }
                                cx.notify();
                            }))
                            .child("‹"),
                    )
                    .child(
                        div()
                            .w(spx(46.0))
                            .child(self.input_view(InputId::DbPageJump)),
                    )
                    .child(
                        div()
                            .text_size(spx(11.0))
                            .text_color(text_secondary())
                            .child(format!("/ {max_page}")),
                    )
                    .child(
                        div()
                            .id("db-dt-next")
                            .px(spx(7.0))
                            .py(px(2.0))
                            .rounded(spx(4.0))
                            .bg(bg_tertiary())
                            .when(has_next, |d| d.cursor_pointer().hover(|s| s.bg(bg_hover())))
                            .when(!has_next, |d| d.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !has_next {
                                    return;
                                }
                                let next_p = cur_page.saturating_add(1);
                                let tid = if let Some(d) = this.db_ui.active_data_tab_mut() {
                                    d.page = next_p;
                                    Some(d.id.clone())
                                } else {
                                    None
                                };
                                this.set_input_value(InputId::DbPageJump, next_p.to_string(), cx);
                                if let Some(tid) = tid {
                                    this.reload_db_data_tab(&tid);
                                }
                                cx.notify();
                            }))
                            .child("›"),
                    )
                    .child(div().h(spx(12.0)).w(px(1.0)).bg(border_subtle()))
                    .child(size_row),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_db_structure_tab(
        &self,
        tab: &DbDataTabState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let _ = self;
        let tid_ref = tab.id.clone();
        let cid_ref = tab.connection_id.clone();
        let db_ref = tab.database.clone();
        let tbl_ref = tab.table.clone();
        let ddl_copy = tab.create_sql.clone();

        let mut col_table = div()
            .flex()
            .flex_col()
            .rounded(spx(6.0))
            .border_1()
            .border_color(border_subtle())
            .overflow_hidden()
            .font_family(metrics::mono_font())
            .text_size(spx(11.5))
            .child(
                div()
                    .flex()
                    .bg(bg_secondary())
                    .border_b_1()
                    .border_color(border_color())
                    .text_color(accent())
                    .child(div().w(spx(160.0)).px(spx(8.0)).py(spx(6.0)).child("列名"))
                    .child(div().w(spx(140.0)).px(spx(8.0)).py(spx(6.0)).child("类型"))
                    .child(div().w(spx(55.0)).px(spx(8.0)).py(spx(6.0)).child("可空"))
                    .child(div().w(spx(60.0)).px(spx(8.0)).py(spx(6.0)).child("键"))
                    .child(
                        div()
                            .w(spx(120.0))
                            .px(spx(8.0))
                            .py(spx(6.0))
                            .child("默认值"),
                    )
                    .child(div().w(spx(120.0)).px(spx(8.0)).py(spx(6.0)).child("Extra"))
                    .child(div().flex_1().px(spx(8.0)).py(spx(6.0)).child("注释")),
            );
        for (i, c) in tab.columns_meta.iter().enumerate() {
            col_table = col_table.child(
                div()
                    .flex()
                    .bg(if i % 2 == 0 { bg_primary() } else { bg_panel() })
                    .border_b_1()
                    .border_color(border_subtle())
                    .text_color(text_primary())
                    .child(
                        div()
                            .w(spx(160.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .truncate()
                            .child(c.name.clone()),
                    )
                    .child(
                        div()
                            .w(spx(140.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .truncate()
                            .text_color(text_secondary())
                            .child(c.data_type.clone()),
                    )
                    .child(
                        div()
                            .w(spx(55.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .child(if c.nullable { "YES" } else { "NO" }),
                    )
                    .child(
                        div()
                            .w(spx(60.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .text_color(warning())
                            .child(c.key.clone()),
                    )
                    .child(
                        div()
                            .w(spx(120.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .truncate()
                            .text_color(text_secondary())
                            .child(c.default_value.clone().unwrap_or_else(|| "NULL".to_owned())),
                    )
                    .child(
                        div()
                            .w(spx(120.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .truncate()
                            .text_color(text_secondary())
                            .child(c.extra.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .truncate()
                            .text_color(text_secondary())
                            .child(c.comment.clone()),
                    ),
            );
        }

        let mut idx_table = div()
            .flex()
            .flex_col()
            .rounded(spx(6.0))
            .border_1()
            .border_color(border_subtle())
            .overflow_hidden()
            .font_family(metrics::mono_font())
            .text_size(spx(11.5))
            .child(
                div()
                    .flex()
                    .bg(bg_secondary())
                    .border_b_1()
                    .border_color(border_color())
                    .text_color(accent())
                    .child(
                        div()
                            .w(spx(180.0))
                            .px(spx(8.0))
                            .py(spx(6.0))
                            .child("索引名"),
                    )
                    .child(div().w(spx(200.0)).px(spx(8.0)).py(spx(6.0)).child("列"))
                    .child(div().w(spx(80.0)).px(spx(8.0)).py(spx(6.0)).child("类型"))
                    .child(div().w(spx(60.0)).px(spx(8.0)).py(spx(6.0)).child("唯一"))
                    .child(div().w(spx(60.0)).px(spx(8.0)).py(spx(6.0)).child("主键"))
                    .child(
                        div()
                            .flex_1()
                            .px(spx(8.0))
                            .py(spx(6.0))
                            .child("注释 / 定义"),
                    ),
            );
        if tab.indexes.is_empty() {
            idx_table = idx_table.child(
                div()
                    .p(spx(10.0))
                    .text_color(text_secondary())
                    .child("暂无索引"),
            );
        } else {
            for (i, idx) in tab.indexes.iter().enumerate() {
                idx_table = idx_table.child(
                    div()
                        .flex()
                        .bg(if i % 2 == 0 { bg_primary() } else { bg_panel() })
                        .border_b_1()
                        .border_color(border_subtle())
                        .text_color(text_primary())
                        .child(
                            div()
                                .w(spx(180.0))
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .truncate()
                                .child(idx.name.clone()),
                        )
                        .child(
                            div()
                                .w(spx(200.0))
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .truncate()
                                .child(idx.columns.join(", ")),
                        )
                        .child(
                            div()
                                .w(spx(80.0))
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .text_color(text_secondary())
                                .child(idx.kind.clone()),
                        )
                        .child(
                            div()
                                .w(spx(60.0))
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .child(if idx.unique { "YES" } else { "" }),
                        )
                        .child(
                            div()
                                .w(spx(60.0))
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .child(if idx.primary { "YES" } else { "" }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .px(spx(8.0))
                                .py(spx(5.0))
                                .truncate()
                                .text_color(text_secondary())
                                .child(idx.comment.clone()),
                        ),
                );
            }
        }

        div()
            .id("db-struct-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(spx(12.0))
            .gap(spx(14.0))
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .child("列定义"),
                    )
                    .child(
                        pill_btn("db-st-refresh", "刷新结构", false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(live) = this.db_ui.live_sessions.get(&cid_ref) {
                                    this.backend.load_db_table_structure(
                                        tid_ref.clone(),
                                        live.session.session_id.clone(),
                                        db_ref.clone(),
                                        tbl_ref.clone(),
                                    );
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(col_table)
            .child(
                div()
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child("索引"),
            )
            .child(idx_table)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .child("建表 SQL (DDL)"),
                    )
                    .child(
                        pill_btn("db-st-copy-ddl", "复制 DDL", false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(ddl_copy.clone()));
                                "已复制建表 SQL".clone_into(&mut this.status_line);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .p(spx(12.0))
                    .rounded(spx(6.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(border_subtle())
                    .font_family(metrics::mono_font())
                    .text_size(spx(12.0))
                    .text_color(text_primary())
                    .child(if tab.create_sql.is_empty() {
                        "—".to_owned()
                    } else {
                        tab.create_sql.clone()
                    }),
            )
    }

    pub(super) fn save_active_db_dirty_rows(&mut self) {
        let req = self.db_ui.active_data_tab_mut().and_then(|d| {
            let res = d.result.as_ref()?;
            if d.pk_columns.is_empty() || d.dirty_rows.is_empty() {
                return None;
            }
            let mut changes = Vec::new();
            for (&ri, updates) in &d.dirty_rows {
                let Some(orig_row) = res.rows.get(ri) else {
                    continue;
                };
                let mut pk_map = BTreeMap::new();
                for pk in &d.pk_columns {
                    pk_map.insert(pk.clone(), orig_row.get(pk).cloned().unwrap_or(Value::Null));
                }
                if !updates.is_empty() {
                    changes.push((pk_map, updates.clone()));
                }
            }
            if changes.is_empty() {
                return None;
            }
            d.saving = true;
            Some((
                d.id.clone(),
                d.connection_id.clone(),
                d.database.clone(),
                d.table.clone(),
                changes,
            ))
        });
        let Some((tid, cid, db, tbl, changes)) = req else {
            return;
        };
        let Some(live) = self.db_ui.live_sessions.get(&cid) else {
            return;
        };
        self.backend
            .update_db_rows(tid, live.session.session_id.clone(), db, tbl, changes);
    }

    pub(super) fn delete_active_db_selected_rows(&mut self) {
        let req = self.db_ui.active_data_tab_mut().and_then(|d| {
            let res = d.result.as_ref()?;
            if d.pk_columns.is_empty() || d.selected_rows.is_empty() {
                return None;
            }
            let mut pk_rows = Vec::new();
            for &ri in &d.selected_rows {
                let Some(orig_row) = res.rows.get(ri) else {
                    continue;
                };
                let mut pk_map = BTreeMap::new();
                for pk in &d.pk_columns {
                    pk_map.insert(pk.clone(), orig_row.get(pk).cloned().unwrap_or(Value::Null));
                }
                pk_rows.push(pk_map);
            }
            if pk_rows.is_empty() {
                return None;
            }
            d.saving = true;
            Some((
                d.id.clone(),
                d.connection_id.clone(),
                d.database.clone(),
                d.table.clone(),
                pk_rows,
            ))
        });
        let Some((tid, cid, db, tbl, pk_rows)) = req else {
            return;
        };
        let Some(live) = self.db_ui.live_sessions.get(&cid) else {
            return;
        };
        self.backend
            .delete_db_rows(tid, live.session.session_id.clone(), db, tbl, pk_rows);
    }

    pub(super) fn commit_active_db_insert(&mut self) {
        let req = self.db_ui.active_data_tab_mut().and_then(|d| {
            let map = d.inserting_row.clone()?;
            let non_null: BTreeMap<String, Value> =
                map.into_iter().filter(|(_, v)| !v.is_null()).collect();
            if non_null.is_empty() {
                return None;
            }
            d.saving = true;
            Some((
                d.id.clone(),
                d.connection_id.clone(),
                d.database.clone(),
                d.table.clone(),
                non_null,
            ))
        });
        let Some((tid, cid, db, tbl, values)) = req else {
            "请至少填写一个非 NULL 字段".clone_into(&mut self.status_line);
            return;
        };
        let Some(live) = self.db_ui.live_sessions.get(&cid) else {
            return;
        };
        self.backend
            .insert_db_row(tid, live.session.session_id.clone(), db, tbl, values);
    }
}

fn panel_tab_btn(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    active: bool,
    target: DbTablePanel,
    cx: &mut Context<LiteConnectGpuiApp>,
) -> impl IntoElement + use<> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(spx(5.0))
        .h(spx(26.0))
        .px(spx(10.0))
        .rounded(spx(5.0))
        .bg(if active {
            bg_active_pill()
        } else {
            bg_secondary()
        })
        .hover(|s| s.bg(bg_hover()))
        .cursor_pointer()
        .text_size(spx(11.5))
        .text_color(if active {
            text_primary()
        } else {
            text_secondary()
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            if let Some(d) = this.db_ui.active_data_tab_mut() {
                d.panel = target;
            }
            cx.notify();
        }))
        .child(svg().path(icon).size(spx(11.5)).text_color(if active {
            accent()
        } else {
            icon_muted()
        }))
        .child(label)
}
