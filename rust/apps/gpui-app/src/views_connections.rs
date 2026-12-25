use crate::app::{ActiveInputField, ConnTestBadge, GroupFilter, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use gpui::{
    ClickEvent, Context, Hsla, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Window,
    div, prelude::*, px, rgb, svg,
};
use lc_protocol::Connection;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnSortMode {
    #[default]
    Default,
    Recent,
    Frequent,
    NameAsc,
}

#[derive(Debug, Clone)]
pub struct ConnContextMenu {
    pub conn: Connection,
    pub pos: Point<Pixels>,
}

const COLOR_TAG_FILTERS: &[(&str, &str, u32)] = &[
    ("blue", "蓝", 0x0058_a6ff),
    ("green", "绿", 0x003f_b950),
    ("yellow", "黄", 0x00d2_9922),
    ("orange", "橙", 0x00db_6d28),
    ("red", "红", 0x00f8_5149),
    ("purple", "紫", 0x00bc_8cff),
];

const SORT_OPTIONS: &[(ConnSortMode, &str)] = &[
    (ConnSortMode::Default, "默认"),
    (ConnSortMode::Recent, "最近"),
    (ConnSortMode::Frequent, "常用"),
    (ConnSortMode::NameAsc, "名称"),
];

fn conn_tag_rgb(tag: Option<&str>) -> u32 {
    let key = tag.unwrap_or("");
    COLOR_TAG_FILTERS
        .iter()
        .find(|(id, _, _)| *id == key)
        .map_or(0x008b_949e, |(_, _, c)| *c)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

impl LiteConnectGpuiApp {
    fn filtered_and_sorted_connections(&self) -> (usize, Vec<Connection>) {
        let group_matches: Vec<&Connection> = self
            .connections
            .iter()
            .filter(|c| match self.group_filter {
                GroupFilter::All => true,
                GroupFilter::Pinned => c.pinned.unwrap_or(false),
                GroupFilter::Group(i) => self
                    .groups
                    .get(i)
                    .is_some_and(|g| c.group.as_deref() == Some(g.id.as_str())),
            })
            .collect();

        let group_total = group_matches.len();
        let query = self.search_query.trim().to_ascii_lowercase();
        let color_filter = self.conn_color_filter.as_deref();

        let mut filtered: Vec<Connection> = group_matches
            .into_iter()
            .filter(|c| {
                if let Some(tag) = color_filter
                    && c.color_tag.as_deref() != Some(tag)
                {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                c.profile.name.to_ascii_lowercase().contains(&query)
                    || c.profile.host.to_ascii_lowercase().contains(&query)
                    || c.profile.username.to_ascii_lowercase().contains(&query)
                    || c.note
                        .as_deref()
                        .is_some_and(|n| n.to_ascii_lowercase().contains(&query))
            })
            .cloned()
            .collect();

        let sort_mode = self.conn_sort_mode;
        filtered.sort_by(|a, b| {
            let pin_ord = b.pinned.unwrap_or(false).cmp(&a.pinned.unwrap_or(false));
            if pin_ord != Ordering::Equal {
                return pin_ord;
            }
            match sort_mode {
                ConnSortMode::Default => a
                    .order
                    .unwrap_or(i64::MAX)
                    .cmp(&b.order.unwrap_or(i64::MAX))
                    .then_with(|| a.created_at.cmp(&b.created_at)),
                ConnSortMode::Recent => b
                    .last_connected_at
                    .unwrap_or(0)
                    .cmp(&a.last_connected_at.unwrap_or(0))
                    .then_with(|| b.updated_at.cmp(&a.updated_at)),
                ConnSortMode::Frequent => b
                    .use_count
                    .unwrap_or(0)
                    .cmp(&a.use_count.unwrap_or(0))
                    .then_with(|| {
                        b.last_connected_at
                            .unwrap_or(0)
                            .cmp(&a.last_connected_at.unwrap_or(0))
                    }),
                ConnSortMode::NameAsc => a
                    .profile
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.profile.name.to_ascii_lowercase())
                    .then_with(|| a.profile.id.cmp(&b.profile.id)),
            }
        });

        (group_total, filtered)
    }

    pub(crate) fn render_connections_home_v2(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let group_panel = self.render_connections_group_panel(cx);
        let (group_total, filtered) = self.filtered_and_sorted_connections();
        let visible_ids: Vec<String> = filtered.iter().map(|c| c.profile.id.clone()).collect();
        let filters_active =
            !self.search_query.trim().is_empty() || self.conn_color_filter.is_some();

        let toolbar = self.render_connections_toolbar(
            group_total,
            filtered.len(),
            filters_active,
            &visible_ids,
            cx,
        );

        let multi_bar = if self.conn_selected_ids.is_empty() {
            None
        } else {
            Some(self.render_multi_select_bar(cx))
        };

        let mut list_col = div()
            .id("conn-list-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(if self.conn_compact { 3.0 } else { 6.0 }))
            .overflow_y_scroll();

        if filtered.is_empty() {
            list_col = list_col.child(Self::render_connections_empty_state(filters_active, cx));
        } else {
            for (idx, conn) in filtered.iter().enumerate() {
                list_col = list_col.child(self.render_connection_row(idx, conn, &visible_ids, cx));
            }
        }

        div().flex().size_full().child(group_panel).child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .h_full()
                .overflow_hidden()
                .px(px(20.0))
                .py(px(16.0))
                .child(toolbar)
                .when_some(multi_bar, gpui::ParentElement::child)
                .child(list_col),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn render_connections_group_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let total = self.connections.len();
        let pinned = self
            .connections
            .iter()
            .filter(|c| c.pinned.unwrap_or(false))
            .count();

        let mut group_col = div()
            .flex()
            .flex_col()
            .w(px(210.0))
            .h_full()
            .p(px(12.0))
            .gap(px(4.0))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .pb(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_secondary())
                            .child("连接分组"),
                    )
                    .child(
                        div()
                            .id("new-group-toggle")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_group_open = !this.new_group_open;
                                this.active_field = if this.new_group_open {
                                    ActiveInputField::NewGroup
                                } else {
                                    ActiveInputField::None
                                };
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/plus.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            ),
                    ),
            )
            .when(self.new_group_open, |d| {
                let focused = self.active_field == ActiveInputField::NewGroup;
                let txt = if self.new_group_name.is_empty() {
                    if focused {
                        "|".to_owned()
                    } else {
                        "分组名称，回车确认…".to_owned()
                    }
                } else if focused {
                    format!("{}|", self.new_group_name)
                } else {
                    self.new_group_name.clone()
                };
                d.child(
                    div()
                        .id("new-group-input")
                        .mb(px(4.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(bg_secondary())
                        .border_1()
                        .border_color(if focused { accent() } else { border_subtle() })
                        .cursor_text()
                        .text_size(px(11.5))
                        .text_color(if self.new_group_name.is_empty() && !focused {
                            text_secondary()
                        } else {
                            text_primary()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_field = ActiveInputField::NewGroup;
                            cx.notify();
                        }))
                        .child(txt),
                )
            })
            .child(self.render_group_row("全部连接", total, GroupFilter::All, cx))
            .child(self.render_group_row("已置顶", pinned, GroupFilter::Pinned, cx));

        if !self.groups.is_empty() {
            group_col = group_col.child(div().my(px(6.0)).h(px(1.0)).w_full().bg(border_subtle()));
            let mut custom_list = div()
                .id("conn-custom-groups-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .gap(px(2.0))
                .overflow_y_scroll();

            for (idx, g) in self.groups.iter().enumerate() {
                let count = self
                    .connections
                    .iter()
                    .filter(|c| c.group.as_deref() == Some(g.id.as_str()))
                    .count();
                let gid_del = g.id.clone();
                let is_default_grp = g.is_default;
                custom_list = custom_list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .child(self.render_group_row(
                                    &g.name,
                                    count,
                                    GroupFilter::Group(idx),
                                    cx,
                                )),
                        )
                        .when(!is_default_grp, |d| {
                            d.child(
                                div()
                                    .id(("grp-del", idx))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Hsla::from(danger()).alpha(0.18)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.backend.delete_group(&gid_del).is_ok() {
                                            this.groups = this.backend.list_groups();
                                            this.connections = this.backend.list_connections();
                                            this.group_filter = GroupFilter::All;
                                            "已删除分组".clone_into(&mut this.status_line);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/close.svg")
                                            .size(px(10.0))
                                            .text_color(text_secondary()),
                                    ),
                            )
                        }),
                );
            }
            group_col = group_col.child(custom_list);
        }

        group_col
    }

    #[allow(clippy::too_many_lines)]
    fn render_connections_toolbar(
        &self,
        group_total: usize,
        shown_count: usize,
        filters_active: bool,
        visible_ids: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (heading_icon, active_group_heading) = match self.group_filter {
            GroupFilter::All => ("icons/home.svg", "全部连接".to_owned()),
            GroupFilter::Pinned => ("icons/pin.svg", "已置顶".to_owned()),
            GroupFilter::Group(i) => (
                "icons/folder.svg",
                self.groups
                    .get(i)
                    .map_or_else(|| "分组".to_owned(), |g| g.name.clone()),
            ),
        };

        let summary_txt = if filters_active || shown_count != group_total {
            format!("显示 {shown_count} / {group_total} 个")
        } else {
            format!("共 {group_total} 个连接")
        };

        let filtered_ids_for_batch = visible_ids.to_vec();

        // Row 1: Heading, summary, clear filters + primary toolbar actions.
        let header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .child(
                        svg()
                            .path(heading_icon)
                            .size(px(15.0))
                            .text_color(text_secondary()),
                    )
                    .child(
                        div()
                            .text_size(px(16.0))
                            .text_color(text_primary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(active_group_heading),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(text_secondary())
                            .whitespace_nowrap()
                            .child(summary_txt),
                    )
                    .when(filters_active, |d| {
                        d.child(
                            div()
                                .id("conn-clear-filters-btn")
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(bg_tertiary())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()))
                                .text_size(px(11.0))
                                .text_color(accent())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_query.clear();
                                    this.conn_color_filter = None;
                                    cx.notify();
                                }))
                                .child("清除筛选"),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .id("batch-test-conns-btn")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if filtered_ids_for_batch.is_empty() {
                                    "当前列表没有可测试的连接".clone_into(&mut this.status_line);
                                } else {
                                    for cid in &filtered_ids_for_batch {
                                        this.conn_test_badges
                                            .insert(cid.clone(), ConnTestBadge::Testing);
                                        this.backend.test_saved_connection(cid.clone());
                                    }
                                    this.status_line = format!(
                                        "正在批量测试 {} 台主机的连通性…",
                                        filtered_ids_for_batch.len()
                                    );
                                }
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/connection-test.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            )
                            .child("批量测试"),
                    )
                    .child(
                        div()
                            .id("refresh-conns-btn")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connections = this.backend.list_connections();
                                this.groups = this.backend.list_groups();
                                "连接列表已刷新".clone_into(&mut this.status_line);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/refresh.svg")
                                    .size(px(13.0))
                                    .text_color(icon_muted()),
                            )
                            .child("刷新"),
                    )
                    .child(
                        div()
                            .id("add-conn-primary-btn")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(30.0))
                            .px(px(12.0))
                            .rounded(px(7.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(px(12.5))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_new_conn_modal();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/plus.svg")
                                    .size(px(13.0))
                                    .text_color(accent_text()),
                            )
                            .child("新建连接"),
                    ),
            );

        // Row 2: Search box + Sort pills + Color tag dots + Density toggle.
        let search_focused = self.active_field == ActiveInputField::Search;
        let search_has_text = !self.search_query.is_empty();
        let search_display = if self.search_query.is_empty() {
            if search_focused {
                "|".to_owned()
            } else {
                "搜索名称、主机、用户名、备注…".to_owned()
            }
        } else if search_focused {
            format!("{}|", self.search_query)
        } else {
            self.search_query.clone()
        };

        let search_box = div()
            .id("conn-search-box")
            .flex()
            .items_center()
            .gap(px(7.0))
            .flex_1()
            .min_w(px(190.0))
            .max_w(px(340.0))
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(if search_focused {
                accent()
            } else {
                border_subtle()
            })
            .cursor_text()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_field = ActiveInputField::Search;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/search.svg")
                    .size(px(13.5))
                    .text_color(text_secondary()),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .text_color(if search_has_text || search_focused {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .child(search_display),
            )
            .when(search_has_text, |d| {
                d.child(
                    div()
                        .id("conn-search-clear-btn")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search_query.clear();
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(10.5))
                                .text_color(text_secondary()),
                        ),
                )
            });

        let mut sort_pills = div()
            .flex()
            .items_center()
            .h(px(30.0))
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(7.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle());

        for (idx, (mode, label)) in SORT_OPTIONS.iter().enumerate() {
            let mode_val = *mode;
            let active = self.conn_sort_mode == mode_val;
            sort_pills = sort_pills.child(
                div()
                    .id(("conn-sort-pill", idx))
                    .flex()
                    .items_center()
                    .h_full()
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .when(active, |d| d.bg(bg_active_pill()))
                    .when(!active, |d| d.hover(|s| s.bg(bg_hover())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn_sort_mode = mode_val;
                        cx.notify();
                    }))
                    .child(*label),
            );
        }

        let all_colors_active = self.conn_color_filter.is_none();
        let mut color_dots = div()
            .flex()
            .items_center()
            .h(px(30.0))
            .px(px(4.0))
            .gap(px(3.0))
            .rounded(px(7.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("conn-color-all")
                    .flex()
                    .items_center()
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if all_colors_active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .when(all_colors_active, |d| d.bg(bg_active_pill()))
                    .when(!all_colors_active, |d| d.hover(|s| s.bg(bg_hover())))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn_color_filter = None;
                        cx.notify();
                    }))
                    .child("全部"),
            );

        for (idx, (tag_id, _tag_label, tag_hex)) in COLOR_TAG_FILTERS.iter().enumerate() {
            let active = self.conn_color_filter.as_deref() == Some(*tag_id);
            let tag_str = (*tag_id).to_owned();
            color_dots = color_dots.child(
                div()
                    .id(("conn-color-dot", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(bg_active_pill())
                            .border_1()
                            .border_color(border_color())
                    })
                    .when(!active, |d| d.hover(|s| s.bg(bg_hover())))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.conn_color_filter.as_deref() == Some(tag_str.as_str()) {
                            this.conn_color_filter = None;
                        } else {
                            this.conn_color_filter = Some(tag_str.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().size(px(9.5)).rounded_full().bg(rgb(*tag_hex))),
            );
        }

        let density_toggle = div()
            .flex()
            .items_center()
            .h(px(30.0))
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(7.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("conn-density-standard")
                    .flex()
                    .items_center()
                    .h_full()
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if self.conn_compact {
                        text_secondary()
                    } else {
                        text_primary()
                    })
                    .when(!self.conn_compact, |d| d.bg(bg_active_pill()))
                    .when(self.conn_compact, |d| d.hover(|s| s.bg(bg_hover())))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn_compact = false;
                        cx.notify();
                    }))
                    .child("标准"),
            )
            .child(
                div()
                    .id("conn-density-compact")
                    .flex()
                    .items_center()
                    .h_full()
                    .px(px(8.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if self.conn_compact {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .when(self.conn_compact, |d| d.bg(bg_active_pill()))
                    .when(!self.conn_compact, |d| d.hover(|s| s.bg(bg_hover())))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn_compact = true;
                        cx.notify();
                    }))
                    .child("紧凑"),
            );

        let filter_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(search_box)
            .child(sort_pills)
            .child(color_dots)
            .child(density_toggle);

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .pb(px(12.0))
            .mb(px(10.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(header_row)
            .child(filter_row)
    }

    #[allow(clippy::too_many_lines)]
    fn render_multi_select_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected_count = self.conn_selected_ids.len();
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(12.0))
            .py(px(7.0))
            .mb(px(8.0))
            .rounded(px(8.0))
            .bg(Hsla::from(accent()).alpha(0.12))
            .border_1()
            .border_color(Hsla::from(accent()).alpha(0.35))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg()
                            .path("icons/check.svg")
                            .size(px(13.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .child(format!("已选 {selected_count} 台主机")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("conn-multi-connect-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connect_selected_connections();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/plug.svg")
                                    .size(px(12.0))
                                    .text_color(accent_text()),
                            )
                            .child("批量连接"),
                    )
                    .child(
                        div()
                            .id("conn-multi-test-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(bg_tertiary())
                            .border_1()
                            .border_color(border_subtle())
                            .hover(|s| s.bg(bg_active_pill()))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.test_selected_connections();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/connection-test.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
                            )
                            .child("批量测试"),
                    )
                    .child(
                        div()
                            .id("conn-multi-clear-btn")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(12.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn_selected_ids.clear();
                                this.conn_last_selected_id = None;
                                cx.notify();
                            }))
                            .child("取消选择"),
                    ),
            )
    }

    fn render_connections_empty_state(
        filters_active: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = if filters_active {
            "未找到匹配的连接"
        } else {
            "当前分组暂无 SSH 连接"
        };
        let subtitle = if filters_active {
            "尝试调整搜索关键词或颜色筛选条件。"
        } else {
            "点击右上角「新建连接」添加服务器配置，密码与私钥将在本地加密保存。"
        };

        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .pt(px(84.0))
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(16.5))
                    .text_color(text_primary())
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(text_secondary())
                    .child(subtitle),
            )
            .when(filters_active, |d| {
                d.child(
                    div()
                        .id("conn-empty-clear-filters")
                        .mt(px(6.0))
                        .px(px(12.0))
                        .py(px(5.0))
                        .rounded(px(6.0))
                        .bg(bg_tertiary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_active_pill()))
                        .text_size(px(12.0))
                        .text_color(text_primary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search_query.clear();
                            this.conn_color_filter = None;
                            cx.notify();
                        }))
                        .child("清除筛选"),
                )
            })
            .when(!filters_active, |d| {
                d.child(
                    div()
                        .id("conn-empty-new-btn")
                        .mt(px(6.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(7.0))
                        .bg(accent())
                        .hover(|s| s.bg(accent_hover()))
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(accent_text())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_new_conn_modal();
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path("icons/plus.svg")
                                .size(px(13.0))
                                .text_color(accent_text()),
                        )
                        .child("新建连接"),
                )
            })
    }

    #[allow(clippy::too_many_lines)]
    fn render_connection_row(
        &self,
        idx: usize,
        conn: &Connection,
        visible_ids: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let compact = self.conn_compact;
        let is_live = self
            .sessions
            .iter()
            .any(|s| s.connection_id == conn.profile.id && !s.disconnected);
        let is_selected = self
            .conn_selected_ids
            .iter()
            .any(|id| id == &conn.profile.id);
        let pinned_flag = conn.pinned.unwrap_or(false);
        let use_count = conn.use_count.unwrap_or(0);
        let tag_dot = if is_live {
            success()
        } else {
            rgb(conn_tag_rgb(conn.color_tag.as_deref()))
        };
        let group_badge = conn.group.as_deref().and_then(|gid| {
            self.groups
                .iter()
                .find(|g| g.id == gid)
                .map(|g| g.name.clone())
        });
        let note_snippet = conn
            .note
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| truncate_chars(n, 48));
        let test_badge = self.conn_test_badges.get(&conn.profile.id).cloned();

        let conn_id_row = conn.profile.id.clone();
        let conn_id_check = conn.profile.id.clone();
        let conn_id_connect = conn.profile.id.clone();
        let conn_id_test = conn.profile.id.clone();
        let conn_for_ctx_right = conn.clone();
        let conn_for_ctx_more = conn.clone();
        let conn_for_pin = conn.clone();
        let visible_ids_row = visible_ids.to_vec();
        let visible_ids_check = visible_ids.to_vec();

        let checkbox = div()
            .id(("conn-check", idx))
            .flex()
            .items_center()
            .justify_center()
            .size(px(15.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if is_selected {
                accent()
            } else {
                border_color()
            })
            .bg(if is_selected {
                accent()
            } else {
                bg_secondary()
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.conn_context_menu = None;
                    this.toggle_conn_selection(
                        conn_id_check.clone(),
                        true,
                        ev.modifiers.shift,
                        &visible_ids_check,
                    );
                    cx.notify();
                }),
            )
            .when(is_selected, |d| {
                d.child(
                    svg()
                        .path("icons/check.svg")
                        .size(px(10.0))
                        .text_color(accent_text()),
                )
            });

        let heading_line = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .overflow_hidden()
            .child(
                div()
                    .text_size(px(if compact { 12.5 } else { 13.5 }))
                    .text_color(text_primary())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(conn.profile.name.clone()),
            )
            .when_some(group_badge, |d, gname| {
                d.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(bg_tertiary())
                        .text_size(px(10.0))
                        .text_color(text_secondary())
                        .whitespace_nowrap()
                        .child(gname),
                )
            })
            .when(pinned_flag, |d| {
                d.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(bg_tertiary())
                        .text_size(px(10.0))
                        .text_color(accent())
                        .whitespace_nowrap()
                        .child("置顶"),
                )
            })
            .when(is_live, |d| {
                d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(success())
                        .whitespace_nowrap()
                        .child("已连接"),
                )
            })
            .when_some(test_badge, |d, badge| match badge {
                ConnTestBadge::Testing => d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(warning())
                        .whitespace_nowrap()
                        .child("测试中…"),
                ),
                ConnTestBadge::Ok(ms) => d.child(
                    div()
                        .font_family("Cascadia Mono")
                        .text_size(px(10.5))
                        .text_color(success())
                        .whitespace_nowrap()
                        .child(format!("{ms} ms")),
                ),
                ConnTestBadge::Fail => d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(danger())
                        .whitespace_nowrap()
                        .child("连接失败"),
                ),
            });

        let meta_line = div()
            .flex()
            .items_center()
            .gap(px(if compact { 6.0 } else { 8.0 }))
            .overflow_hidden()
            .child(
                div()
                    .font_family("Cascadia Mono")
                    .text_size(px(if compact { 11.0 } else { 11.5 }))
                    .text_color(text_secondary())
                    .whitespace_nowrap()
                    .child(format!(
                        "{}@{}:{}",
                        conn.profile.username, conn.profile.host, conn.profile.port
                    )),
            )
            .when_some(note_snippet.filter(|_| !compact), |d, note| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(text_secondary())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(format!("· {note}")),
                )
            })
            .when(use_count > 0, |d| {
                d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(text_secondary())
                        .whitespace_nowrap()
                        .child(format!("· 使用 {use_count} 次")),
                )
            });

        let icon_btn_size = if compact { px(24.0) } else { px(26.0) };
        let pill_py = if compact { px(3.0) } else { px(5.0) };

        let actions = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .id(("btn-connect", idx))
                    .px(px(10.0))
                    .py(pill_py)
                    .rounded(px(6.0))
                    .bg(accent())
                    .hover(|s| s.bg(accent_hover()))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(accent_text())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn_context_menu = None;
                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                        this.backend.connect_saved(conn_id_connect.clone(), 120, 36);
                        cx.notify();
                    }))
                    .child("连接"),
            )
            .child(
                div()
                    .id(("btn-test", idx))
                    .px(px(9.0))
                    .py(pill_py)
                    .rounded(px(6.0))
                    .bg(bg_tertiary())
                    .border_1()
                    .border_color(border_subtle())
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(text_primary())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn_context_menu = None;
                        this.conn_test_badges
                            .insert(conn_id_test.clone(), ConnTestBadge::Testing);
                        "正在测试 SSH 连通性…".clone_into(&mut this.status_line);
                        this.backend.test_saved_connection(conn_id_test.clone());
                        cx.notify();
                    }))
                    .child("测试"),
            )
            .child(
                div()
                    .id(("btn-pin", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(icon_btn_size)
                    .rounded(px(6.0))
                    .bg(if pinned_flag {
                        bg_active_pill()
                    } else {
                        bg_tertiary()
                    })
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn_context_menu = None;
                        if this.backend.toggle_pin(&conn_for_pin).is_ok() {
                            this.connections = this.backend.list_connections();
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if pinned_flag {
                                "icons/pin-fill.svg"
                            } else {
                                "icons/pin.svg"
                            })
                            .size(px(13.0))
                            .text_color(if pinned_flag { accent() } else { icon_muted() }),
                    ),
            )
            .child(
                div()
                    .id(("btn-more", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(icon_btn_size)
                    .rounded(px(6.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(icon_muted())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.conn_context_menu = Some(ConnContextMenu {
                                conn: conn_for_ctx_more.clone(),
                                pos: ev.position,
                            });
                            cx.notify();
                        }),
                    )
                    .child("⋯"),
            );

        div()
            .id(("conn-card", idx))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .px(px(if compact { 10.0 } else { 14.0 }))
            .py(px(if compact { 5.0 } else { 9.0 }))
            .rounded(px(8.0))
            .bg(if is_selected {
                Hsla::from(accent()).alpha(0.11)
            } else {
                Hsla::from(bg_panel())
            })
            .border_1()
            .border_color(if is_selected {
                accent()
            } else {
                border_subtle()
            })
            .cursor_pointer()
            .hover(move |s| {
                if is_selected {
                    s.bg(Hsla::from(accent()).alpha(0.16))
                        .border_color(accent())
                } else {
                    s.bg(bg_hover()).border_color(border_color())
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.conn_context_menu = None;
                    if ev.click_count >= 2 {
                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                        this.backend.connect_saved(conn_id_row.clone(), 120, 36);
                    } else {
                        let multi_active = this.conn_selected_ids.len() > 1;
                        let ctrl = ev.modifiers.control || ev.modifiers.platform || multi_active;
                        let shift = ev.modifiers.shift;
                        this.toggle_conn_selection(
                            conn_id_row.clone(),
                            ctrl,
                            shift,
                            &visible_ids_row,
                        );
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.conn_context_menu = Some(ConnContextMenu {
                        conn: conn_for_ctx_right.clone(),
                        pos: ev.position,
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .overflow_hidden()
                    .gap(px(9.0))
                    .child(checkbox)
                    .child(div().size(px(8.0)).rounded_full().bg(tag_dot))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .overflow_hidden()
                            .gap(px(if compact { 1.0 } else { 2.0 }))
                            .child(heading_line)
                            .child(meta_line),
                    ),
            )
            .child(actions)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_conn_context_menu(
        &self,
        menu: &ConnContextMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let conn = &menu.conn;
        let pinned_flag = conn.pinned.unwrap_or(false);
        let current_group_id = conn.group.clone();
        let conn_name = conn.profile.name.clone();

        let id_connect = conn.profile.id.clone();
        let id_test = conn.profile.id.clone();
        let id_ungrouped = conn.profile.id.clone();
        let id_delete = conn.profile.id.clone();
        let conn_for_edit = conn.clone();
        let conn_for_dup = conn.clone();
        let conn_for_pin = conn.clone();

        let menu_left = f32::from(menu.pos.x).max(8.0);
        let menu_top = f32::from(menu.pos.y).max(40.0);

        let mut move_list = div()
            .id("conn-ctx-move-groups-scroll")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(px(150.0))
            .overflow_y_scroll()
            .child(Self::conn_ctx_group_item(
                SharedString::from("conn-ctx-move-none"),
                "未分组".to_owned(),
                current_group_id.is_none(),
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    this.move_connection_to_group(&id_ungrouped, None);
                    cx.notify();
                }),
            ));

        for (idx, grp) in self.groups.iter().enumerate() {
            let is_current = current_group_id.as_deref() == Some(grp.id.as_str());
            let cid = conn.profile.id.clone();
            let gid = grp.id.clone();
            move_list = move_list.child(Self::conn_ctx_group_item(
                SharedString::from(format!("conn-ctx-move-grp-{idx}")),
                grp.name.clone(),
                is_current,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    this.move_connection_to_group(&cid, Some(gid.clone()));
                    cx.notify();
                }),
            ));
        }

        let card = div()
            .id("conn-ctx-menu-card")
            .absolute()
            .left(px(menu_left))
            .top(px(menu_top))
            .flex()
            .flex_col()
            .w(px(216.0))
            .p(px(5.0))
            .gap(px(2.0))
            .rounded(px(9.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(4.0))
                    .mb(px(2.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_secondary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(conn_name),
                    )
                    .child(
                        div()
                            .id("conn-ctx-close")
                            .px(px(4.0))
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn_context_menu = None;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-connect",
                "icons/plug.svg",
                "连接",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                    this.backend.connect_saved(id_connect.clone(), 120, 36);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-test",
                "icons/connection-test.svg",
                "测试连通性",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    this.conn_test_badges
                        .insert(id_test.clone(), ConnTestBadge::Testing);
                    "正在测试 SSH 连通性…".clone_into(&mut this.status_line);
                    this.backend.test_saved_connection(id_test.clone());
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-edit",
                "icons/edit.svg",
                "编辑",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    this.open_edit_conn_modal(&conn_for_edit);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-dup",
                "icons/copy.svg",
                "复制连接",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    this.duplicate_connection(&conn_for_dup);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-pin",
                if pinned_flag {
                    "icons/pin-fill.svg"
                } else {
                    "icons/pin.svg"
                },
                if pinned_flag {
                    "取消置顶"
                } else {
                    "置顶"
                },
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    if this.backend.toggle_pin(&conn_for_pin).is_ok() {
                        this.connections = this.backend.list_connections();
                    }
                    cx.notify();
                }),
            ))
            .child(div().my(px(3.0)).h(px(1.0)).w_full().bg(border_subtle()))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .text_size(px(10.5))
                    .text_color(text_secondary())
                    .child("移动到分组"),
            )
            .child(move_list)
            .child(div().my(px(3.0)).h(px(1.0)).w_full().bg(border_subtle()))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-delete",
                "icons/trash.svg",
                "删除",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.conn_context_menu = None;
                    if this.backend.delete_connection(&id_delete).is_ok() {
                        this.conn_selected_ids.retain(|id| id != &id_delete);
                        if this.conn_last_selected_id.as_deref() == Some(id_delete.as_str()) {
                            this.conn_last_selected_id = None;
                        }
                        this.connections = this.backend.list_connections();
                        "已删除连接".clone_into(&mut this.status_line);
                    }
                    cx.notify();
                }),
            ));

        div()
            .id("conn-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.conn_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.conn_context_menu = None;
                    cx.notify();
                }),
            )
            .child(card)
    }

    fn conn_ctx_menu_btn(
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        is_danger: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(move |s| {
                if is_danger {
                    s.bg(Hsla::from(danger()).alpha(0.16))
                } else {
                    s.bg(bg_hover())
                }
            })
            .on_click(on_click)
            .child(svg().path(icon).size(px(13.0)).text_color(if is_danger {
                danger()
            } else {
                icon_muted()
            }))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(if is_danger { danger() } else { text_primary() })
                    .child(label),
            )
    }

    fn conn_ctx_group_item(
        id: SharedString,
        label: String,
        is_current: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .when(is_current, |d| d.bg(bg_active_pill()))
            .hover(|s| s.bg(bg_hover()))
            .on_click(on_click)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .overflow_hidden()
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .size(px(12.0))
                            .text_color(if is_current { accent() } else { icon_muted() }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if is_current {
                                text_primary()
                            } else {
                                text_secondary()
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(label),
                    ),
            )
            .when(is_current, |d| {
                d.child(
                    svg()
                        .path("icons/check.svg")
                        .size(px(11.5))
                        .text_color(accent()),
                )
            })
    }
}
