use crate::app::{ActiveInputField, ConnTestBadge, GroupFilter, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use crate::ui::make_tooltip;
use gpui::{
    ClickEvent, Context, Hsla, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Point,
    SharedString, Window, div, prelude::*, px, rgb, svg,
};
use lc_protocol::{Connection, Group};
use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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

#[derive(Debug, Clone)]
pub struct GroupContextMenu {
    pub group: Group,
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

fn conn_tag_label(tag: &str) -> &'static str {
    COLOR_TAG_FILTERS
        .iter()
        .find(|(id, _, _)| *id == tag)
        .map_or("标签", |(_, label, _)| *label)
}

fn format_relative_ts(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let now_ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(ts_ms);
    let diff_secs = (now_ms.saturating_sub(ts_ms) / 1000).max(0);
    if diff_secs < 60 {
        "刚刚".to_owned()
    } else if diff_secs < 3600 {
        format!("{} 分钟前", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{} 小时前", diff_secs / 3600)
    } else {
        format!("{} 天前", diff_secs / 86_400)
    }
}

fn conn_matches_query(c: &Connection, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    c.profile.name.to_ascii_lowercase().contains(query)
        || c.profile.host.to_ascii_lowercase().contains(query)
        || c.profile.username.to_ascii_lowercase().contains(query)
        || c.note
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains(query))
}

fn collect_group_tree<'a>(
    groups: &'a [Group],
    parent_id: Option<&str>,
    depth: usize,
    out: &mut Vec<(&'a Group, usize, usize)>,
) {
    if depth > 8 {
        return;
    }
    let mut children: Vec<(usize, &'a Group)> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.parent_id.as_deref() == parent_id)
        .collect();
    children.sort_by_key(|(_, g)| (g.order, g.name.to_lowercase()));
    for (idx, g) in children {
        out.push((g, idx, depth));
        collect_group_tree(groups, Some(g.id.as_str()), depth + 1, out);
    }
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
    fn filtered_and_sorted_connections(&self) -> (usize, Vec<Connection>, usize) {
        let group_matches: Vec<&Connection> = self
            .connections
            .iter()
            .filter(|c| match &self.group_filter {
                GroupFilter::All => true,
                GroupFilter::Pinned => c.pinned.unwrap_or(false),
                GroupFilter::Recent => c.last_connected_at.is_some_and(|t| t > 0),
                GroupFilter::Tag(tag) => c.color_tag.as_deref() == Some(tag.as_str()),
                GroupFilter::Group(i) => self
                    .groups
                    .get(*i)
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
                conn_matches_query(c, &query)
            })
            .cloned()
            .collect();

        let cross_group_hits = if !query.is_empty() && matches!(self.group_filter, GroupFilter::Group(_)) {
            let active_gid = match &self.group_filter {
                GroupFilter::Group(i) => self.groups.get(*i).map(|g| g.id.as_str()),
                _ => None,
            };
            self.connections
                .iter()
                .filter(|c| c.group.as_deref() != active_gid && conn_matches_query(c, &query))
                .count()
        } else {
            0
        };

        let sort_mode = if self.group_filter == GroupFilter::Recent && self.conn_sort_mode == ConnSortMode::Default {
            ConnSortMode::Recent
        } else {
            self.conn_sort_mode
        };
        filtered.sort_by(|a, b| {
            let pin_ord = b.pinned.unwrap_or(false).cmp(&a.pinned.unwrap_or(false));
            if pin_ord != Ordering::Equal && self.group_filter != GroupFilter::Recent {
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

        (group_total, filtered, cross_group_hits)
    }

    pub(crate) fn render_connections_home_v2(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let group_panel = self.render_connections_group_panel(cx);
        let (group_total, filtered, cross_group_hits) = self.filtered_and_sorted_connections();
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

        let cross_hint = if cross_group_hits > 0 {
            Some(
                div()
                    .id("conn-cross-group-hint")
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.0))
                    .py(px(6.0))
                    .mb(px(8.0))
                    .rounded(px(7.0))
                    .bg(Hsla::from(accent()).alpha(0.10))
                    .border_1()
                    .border_color(Hsla::from(accent()).alpha(0.32))
                    .cursor_pointer()
                    .hover(|s| s.bg(Hsla::from(accent()).alpha(0.16)))
                    .text_size(px(12.0))
                    .text_color(accent())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.group_filter = GroupFilter::All;
                        cx.notify();
                    }))
                    .child(format!(
                        "在其他分组中找到 {cross_group_hits} 个匹配连接，点击搜索全部分组"
                    )),
            )
        } else {
            None
        };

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
                .when_some(cross_hint, gpui::ParentElement::child)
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
        let recent_count = self
            .connections
            .iter()
            .filter(|c| c.last_connected_at.is_some_and(|t| t > 0))
            .count();
        let gq = self.group_search_query.trim().to_ascii_lowercase();

        // Top AI workspace entry card matching GroupPanel.vue.
        let ai_entry = div()
            .id("group-panel-ai-entry")
            .flex()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(8.0))
            .mb(px(6.0))
            .rounded(px(8.0))
            .bg(Hsla::from(accent()).alpha(0.11))
            .border_1()
            .border_color(Hsla::from(accent()).alpha(0.28))
            .cursor_pointer()
            .hover(|s| s.bg(Hsla::from(accent()).alpha(0.19)))
            .tooltip(make_tooltip("打开 AI 会话工作台"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_ai_workspace_from_connections();
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        svg()
                            .path("icons/ai-chat.svg")
                            .size(px(15.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .child("AI 会话"),
                    ),
            )
            .child(
                svg()
                    .path("icons/chevron-right.svg")
                    .size(px(12.0))
                    .text_color(text_secondary()),
            );

        // Group search box.
        let gq_focused = self.active_field == ActiveInputField::GroupSearch;
        let gq_has = !self.group_search_query.is_empty();
        let gq_display = if self.group_search_query.is_empty() {
            if gq_focused {
                "|".to_owned()
            } else {
                "搜索分组或连接…".to_owned()
            }
        } else if gq_focused {
            format!("{}|", self.group_search_query)
        } else {
            self.group_search_query.clone()
        };
        let group_search_box = div()
            .id("group-search-box")
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(27.0))
            .px(px(8.0))
            .mb(px(6.0))
            .rounded(px(6.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(if gq_focused {
                accent()
            } else {
                border_subtle()
            })
            .cursor_text()
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_field = ActiveInputField::GroupSearch;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/search.svg")
                    .size(px(11.5))
                    .text_color(text_secondary()),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.5))
                    .text_color(if gq_has || gq_focused {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .child(gq_display),
            )
            .when(gq_has, |d| {
                d.child(
                    div()
                        .id("group-search-clear")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(16.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_active_pill()))
                        .tooltip(make_tooltip("清空搜索"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.group_search_query.clear();
                            cx.notify();
                        }))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(9.5))
                                .text_color(text_secondary()),
                        ),
                )
            });

        let mut scroll_col = div()
            .id("conn-group-panel-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .gap(px(2.0))
            .overflow_y_scroll();

        if gq.is_empty() {
            scroll_col = scroll_col
                .child(
                    div()
                        .px(px(8.0))
                        .pt(px(2.0))
                        .pb(px(3.0))
                        .text_size(px(10.5))
                        .text_color(text_secondary())
                        .child("智能视图"),
                )
                .child(self.render_group_row("全部连接", total, GroupFilter::All, cx))
                .child(self.render_group_row("已置顶", pinned, GroupFilter::Pinned, cx))
                .child(self.render_group_row("最近使用", recent_count, GroupFilter::Recent, cx));

            // Dynamic tags section.
            let used_tags: Vec<(&str, &str, u32, usize)> = COLOR_TAG_FILTERS
                .iter()
                .filter_map(|&(id, label, hex)| {
                    let count = self
                        .connections
                        .iter()
                        .filter(|c| c.color_tag.as_deref() == Some(id))
                        .count();
                    (count > 0).then_some((id, label, hex, count))
                })
                .collect();
            if !used_tags.is_empty() {
                scroll_col = scroll_col
                    .child(div().my(px(5.0)).h(px(1.0)).w_full().bg(border_subtle()))
                    .child(
                        div()
                            .px(px(8.0))
                            .pb(px(3.0))
                            .text_size(px(10.5))
                            .text_color(text_secondary())
                            .child("标签"),
                    );
                for (ti, (tag_id, tag_label, hex, count)) in used_tags.into_iter().enumerate() {
                    let filter = GroupFilter::Tag(tag_id.to_owned());
                    let active = self.group_filter == filter;
                    scroll_col = scroll_col.child(
                        div()
                            .id(("grp-tag", ti))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(active, |d| {
                                d.bg(bg_active_pill()).child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(5.0))
                                        .bottom(px(5.0))
                                        .w(px(3.0))
                                        .rounded(px(2.0))
                                        .bg(accent()),
                                )
                            })
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group_filter = filter.clone();
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(div().size(px(8.0)).rounded_full().bg(rgb(hex)))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(if active {
                                                text_primary()
                                            } else {
                                                text_secondary()
                                            })
                                            .child(tag_label),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.5))
                                    .text_color(text_secondary())
                                    .child(count.to_string()),
                            ),
                    );
                }
            }

            scroll_col = scroll_col.child(div().my(px(5.0)).h(px(1.0)).w_full().bg(border_subtle()));
        }

        // Groups header with "+" button.
        scroll_col = scroll_col.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(8.0))
                .pb(px(3.0))
                .child(
                    div()
                        .text_size(px(10.5))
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
                        .hover(|s| s.bg(bg_active_pill()))
                        .tooltip(make_tooltip("新建分组"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.new_group_parent_id = None;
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
        );

        if self.new_group_open {
            let focused = self.active_field == ActiveInputField::NewGroup;
            let parent_hint = self
                .new_group_parent_id
                .as_deref()
                .and_then(|pid| self.groups.iter().find(|g| g.id == pid))
                .map(|g| format!("子分组 ({})：", g.name));
            let txt = if self.new_group_name.is_empty() {
                if focused {
                    "|".to_owned()
                } else {
                    parent_hint
                        .unwrap_or_else(|| "分组名称，回车确认…".to_owned())
                }
            } else if focused {
                format!("{}|", self.new_group_name)
            } else {
                self.new_group_name.clone()
            };
            scroll_col = scroll_col.child(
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
            );
        }

        // Hierarchical groups tree with inline connections.
        let mut flat_groups = Vec::new();
        collect_group_tree(&self.groups, None, 0, &mut flat_groups);

        for (g, idx, depth) in flat_groups {
            let group_conns: Vec<&Connection> = self
                .connections
                .iter()
                .filter(|c| c.group.as_deref() == Some(g.id.as_str()))
                .collect();
            let matching_conns: Vec<&Connection> = group_conns
                .iter()
                .copied()
                .filter(|c| conn_matches_query(c, &gq))
                .collect();
            let g_matches = gq.is_empty() || g.name.to_ascii_lowercase().contains(&gq);
            if !g_matches && matching_conns.is_empty() {
                continue;
            }
            let collapsed = gq.is_empty() && self.collapsed_group_ids.contains(&g.id);
            let active = self.group_filter == GroupFilter::Group(idx);
            let is_renaming = self.group_rename_id.as_deref() == Some(g.id.as_str());
            let indent_px = px(f32::from(u16::try_from(depth).unwrap_or(8)) * 12.0 + 4.0);
            let gid_toggle = g.id.clone();
            let gid_sub = g.id.clone();
            let g_ctx_more = g.clone();
            let g_ctx_right = g.clone();

            let row = div()
                .id(("grp-tree-row", idx))
                .relative()
                .flex()
                .items_center()
                .justify_between()
                .h(px(28.0))
                .pl(indent_px)
                .pr(px(4.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(bg_active_pill()).child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(5.0))
                            .bottom(px(5.0))
                            .w(px(3.0))
                            .rounded(px(2.0))
                            .bg(accent()),
                    )
                })
                .hover(|s| s.bg(bg_hover()))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.group_context_menu = Some(GroupContextMenu {
                            group: g_ctx_right.clone(),
                            pos: ev.position,
                        });
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.group_filter = GroupFilter::Group(idx);
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .flex_1()
                        .overflow_hidden()
                        .child(
                            div()
                                .id(("grp-fold", idx))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(bg_tertiary()))
                                .tooltip(make_tooltip(if collapsed {
                                    "展开分组"
                                } else {
                                    "折叠分组"
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.collapsed_group_ids.remove(&gid_toggle) {
                                        this.collapsed_group_ids.insert(gid_toggle.clone());
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(if collapsed {
                                            "icons/chevron-right.svg"
                                        } else {
                                            "icons/chevron-down.svg"
                                        })
                                        .size(px(10.5))
                                        .text_color(text_secondary()),
                                ),
                        )
                        .when(g.is_default, |d| {
                            d.child(
                                svg()
                                    .path("icons/star-fill.svg")
                                    .size(px(10.0))
                                    .text_color(warning()),
                            )
                        })
                        .child(if is_renaming {
                            div()
                                .flex_1()
                                .px(px(4.0))
                                .rounded(px(4.0))
                                .bg(bg_primary())
                                .border_1()
                                .border_color(accent())
                                .text_size(px(11.5))
                                .text_color(text_primary())
                                .child(format!("{}|", self.group_rename_draft))
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .text_size(px(12.0))
                                .text_color(if active {
                                    text_primary()
                                } else {
                                    text_secondary()
                                })
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(g.name.clone())
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(10.5))
                                .text_color(text_secondary())
                                .mr(px(2.0))
                                .child(group_conns.len().to_string()),
                        )
                        .child(
                            div()
                                .id(("grp-sub-add", idx))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(bg_active_pill()))
                                .tooltip(make_tooltip("新建子分组"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.new_group_parent_id = Some(gid_sub.clone());
                                    this.new_group_open = true;
                                    this.new_group_name.clear();
                                    this.active_field = ActiveInputField::NewGroup;
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/plus.svg")
                                        .size(px(10.0))
                                        .text_color(text_secondary()),
                                ),
                        )
                        .child(
                            div()
                                .id(("grp-more", idx))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(bg_active_pill()))
                                .tooltip(make_tooltip("分组操作"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.group_context_menu = Some(GroupContextMenu {
                                            group: g_ctx_more.clone(),
                                            pos: ev.position,
                                        });
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    svg()
                                        .path("icons/more.svg")
                                        .size(px(10.5))
                                        .text_color(text_secondary()),
                                ),
                        ),
                );
            scroll_col = scroll_col.child(row);

            // Inline connections preview under expanded group.
            if !collapsed {
                let conn_list = if gq.is_empty() {
                    group_conns
                } else {
                    matching_conns
                };
                for (ci, c) in conn_list.into_iter().take(12).enumerate() {
                    let cid_open = c.profile.id.clone();
                    let dot_col = rgb(conn_tag_rgb(c.color_tag.as_deref()));
                    scroll_col = scroll_col.child(
                        div()
                            .id(SharedString::from(format!("grp-{idx}-c-{ci}")))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .pl(indent_px + px(18.0))
                            .pr(px(6.0))
                            .h(px(23.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .tooltip(make_tooltip(format!(
                                "双击连接 {}@{}:{}",
                                c.profile.username, c.profile.host, c.profile.port
                            )))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    if ev.click_count >= 2 {
                                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                                        this.backend.connect_saved(cid_open.clone(), 120, 36);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(div().size(px(6.0)).rounded_full().bg(dot_col))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(11.5))
                                    .text_color(text_secondary())
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(c.profile.name.clone()),
                            ),
                    );
                }
            }
        }

        div()
            .flex()
            .flex_col()
            .w(px(225.0))
            .h_full()
            .p(px(10.0))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(ai_entry)
            .child(group_search_box)
            .child(scroll_col)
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
        let (heading_icon, active_group_heading) = match &self.group_filter {
            GroupFilter::All => ("icons/home.svg", "全部连接".to_owned()),
            GroupFilter::Pinned => ("icons/pin.svg", "已置顶".to_owned()),
            GroupFilter::Recent => ("icons/history.svg", "最近使用".to_owned()),
            GroupFilter::Tag(tag) => ("icons/tag.svg", format!("标签：{}", conn_tag_label(tag))),
            GroupFilter::Group(i) => (
                "icons/folder.svg",
                self.groups
                    .get(*i)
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
                            .id("conn-tools-more-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(30.0))
                            .rounded(px(6.0))
                            .bg(if self.conn_tools_menu_open {
                                bg_active_pill()
                            } else {
                                bg_tertiary()
                            })
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_active_pill()))
                            .tooltip(make_tooltip("工具菜单"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn_tools_menu_open = !this.conn_tools_menu_open;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/more.svg")
                                    .size(px(14.0))
                                    .text_color(icon_muted()),
                            ),
                    )
                    .when(self.conn_tools_menu_open, |d| {
                        let ids_batch = filtered_ids_for_batch.clone();
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("batch-test-conns-btn")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(30.0))
                                        .px(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .tooltip(make_tooltip("批量测试当前列表"))
                                        .text_size(px(11.5))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.conn_tools_menu_open = false;
                                            if ids_batch.is_empty() {
                                                "当前列表没有可测试的连接"
                                                    .clone_into(&mut this.status_line);
                                            } else {
                                                for cid in &ids_batch {
                                                    this.conn_test_badges
                                                        .insert(cid.clone(), ConnTestBadge::Testing);
                                                    this.backend.test_saved_connection(cid.clone());
                                                }
                                                this.status_line = format!(
                                                    "正在批量测试 {} 台主机的连通性…",
                                                    ids_batch.len()
                                                );
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/connection-test.svg")
                                                .size(px(12.5))
                                                .text_color(icon_muted()),
                                        )
                                        .child("测试"),
                                )
                                .child(
                                    div()
                                        .id("import-conns-btn")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(30.0))
                                        .px(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .tooltip(make_tooltip("从 JSON 导入连接与分组"))
                                        .text_size(px(11.5))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.conn_tools_menu_open = false;
                                            this.import_connections_json(cx);
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/download.svg")
                                                .size(px(12.5))
                                                .text_color(icon_muted()),
                                        )
                                        .child("导入"),
                                )
                                .child(
                                    div()
                                        .id("export-conns-btn")
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .h(px(30.0))
                                        .px(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .tooltip(make_tooltip("导出连接与分组为 JSON"))
                                        .text_size(px(11.5))
                                        .text_color(text_primary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.conn_tools_menu_open = false;
                                            this.export_connections_json(cx);
                                            cx.notify();
                                        }))
                                        .child(
                                            svg()
                                                .path("icons/upload.svg")
                                                .size(px(12.5))
                                                .text_color(icon_muted()),
                                        )
                                        .child("导出"),
                                )
                                .child(
                                    div()
                                        .id("refresh-conns-btn")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(30.0))
                                        .rounded(px(6.0))
                                        .bg(bg_secondary())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_active_pill()))
                                        .tooltip(make_tooltip("刷新连接列表"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.conn_tools_menu_open = false;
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
                                        ),
                                ),
                        )
                    })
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
        let mut chips = div().flex().flex_wrap().items_center().gap(px(5.0)).flex_1();
        for (ci, cid) in self.conn_selected_ids.iter().enumerate() {
            if let Some(c) = self.connections.iter().find(|c| &c.profile.id == cid) {
                let cid_rm = cid.clone();
                let dot_hex = conn_tag_rgb(c.color_tag.as_deref());
                chips = chips.child(
                    div()
                        .id(("conn-sel-chip", ci))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .hover(|s| s.border_color(accent()))
                        .tooltip(make_tooltip("点击移除此主机"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conn_selected_ids.retain(|id| id != &cid_rm);
                            cx.notify();
                        }))
                        .child(div().size(px(6.5)).rounded_full().bg(rgb(dot_hex)))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(text_primary())
                                .child(c.profile.name.clone()),
                        )
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(px(9.5))
                                .text_color(text_secondary()),
                        ),
                );
            }
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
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
                    .gap(px(8.0))
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_shrink_0()
                            .child(
                                svg()
                                    .path("icons/check.svg")
                                    .size(px(13.0))
                                    .text_color(accent()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .child(format!("已选 {selected_count} 台主机")),
                            ),
                    )
                    .child(chips),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("conn-multi-ai-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .tooltip(make_tooltip("使用 AI 会话管理选中主机"))
                            .text_size(px(12.0))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_ai_workspace_from_connections();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/ai-chat.svg")
                                    .size(px(12.0))
                                    .text_color(accent_text()),
                            )
                            .child("AI 会话"),
                    )
                    .child(
                        div()
                            .id("conn-multi-connect-btn")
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
                                this.connect_selected_connections();
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/plug.svg")
                                    .size(px(12.0))
                                    .text_color(icon_muted()),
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
        let conn_for_edit = conn.clone();
        let conn_for_pin = conn.clone();
        let last_rel = conn
            .last_connected_at
            .map(format_relative_ts)
            .filter(|s| !s.is_empty());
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
            })
            .when_some(last_rel, |d, rel| {
                d.child(
                    div()
                        .text_size(px(10.5))
                        .text_color(text_secondary())
                        .whitespace_nowrap()
                        .child(format!("· {rel}")),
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
                    .id(("btn-ai", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(icon_btn_size)
                    .rounded(px(6.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .tooltip(make_tooltip("AI 会话"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_ai_workspace_from_connections();
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/ai-chat.svg")
                            .size(px(13.0))
                            .text_color(icon_muted()),
                    ),
            )
            .child(
                div()
                    .id(("btn-edit", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(icon_btn_size)
                    .rounded(px(6.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_active_pill()))
                    .cursor_pointer()
                    .tooltip(make_tooltip("编辑连接"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn_context_menu = None;
                        this.open_edit_conn_modal(&conn_for_edit);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/edit.svg")
                            .size(px(12.5))
                            .text_color(icon_muted()),
                    ),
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
                    .tooltip(make_tooltip(if pinned_flag {
                        "取消置顶"
                    } else {
                        "置顶连接"
                    }))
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

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_group_context_menu(
        menu: &GroupContextMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let g = &menu.group;
        let gid_sub = g.id.clone();
        let gid_ren = g.id.clone();
        let gname_ren = g.name.clone();
        let gid_def = g.id.clone();
        let gid_remove = g.id.clone();
        let is_default = g.is_default;
        let left = f32::from(menu.pos.x).max(8.0);
        let top = f32::from(menu.pos.y).max(40.0);

        let card = div()
            .id("grp-ctx-menu-card")
            .absolute()
            .left(px(left))
            .top(px(top))
            .flex()
            .flex_col()
            .w(px(180.0))
            .p(px(5.0))
            .gap(px(2.0))
            .rounded(px(9.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(g.name.clone()),
            )
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-sub",
                "icons/plus.svg",
                "新建子分组",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_context_menu = None;
                    this.new_group_parent_id = Some(gid_sub.clone());
                    this.new_group_open = true;
                    this.new_group_name.clear();
                    this.active_field = ActiveInputField::NewGroup;
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-rename",
                "icons/edit.svg",
                "重命名分组",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_context_menu = None;
                    this.group_rename_id = Some(gid_ren.clone());
                    this.group_rename_draft.clone_from(&gname_ren);
                    this.active_field = ActiveInputField::GroupRename;
                    cx.notify();
                }),
            ))
            .when(!is_default, |d| {
                d.child(Self::conn_ctx_menu_btn(
                    "grp-ctx-default",
                    "icons/star.svg",
                    "设为默认分组",
                    false,
                    cx.listener(move |this, _, _, cx| {
                        this.group_context_menu = None;
                        this.set_default_group(&gid_def);
                        cx.notify();
                    }),
                ))
            })
            .when(!is_default, |d| {
                d.child(div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle()))
                    .child(Self::conn_ctx_menu_btn(
                        "grp-ctx-del",
                        "icons/trash.svg",
                        "删除分组",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.group_context_menu = None;
                            if this.backend.delete_group(&gid_remove).is_ok() {
                                this.groups = this.backend.list_groups();
                                this.connections = this.backend.list_connections();
                                this.group_filter = GroupFilter::All;
                                "已删除分组".clone_into(&mut this.status_line);
                            }
                            cx.notify();
                        }),
                    ))
            });

        div()
            .id("grp-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.group_context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.group_context_menu = None;
                    cx.notify();
                }),
            )
            .child(card)
    }

    pub(crate) fn export_connections_json(&mut self, cx: &mut Context<Self>) {
        let base_dir = dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&base_dir, Some("liteconnect-connections.json"));
        let payload = serde_json::json!({
            "version": 1,
            "groups": self.groups,
            "connections": self.connections.iter().map(Connection::redacted_for_list).collect::<Vec<_>>(),
        });
        let Ok(json_text) = serde_json::to_string_pretty(&payload) else {
            "导出序列化失败".clone_into(&mut self.status_line);
            return;
        };
        cx.spawn(async move |entity, cx| {
            if let Ok(Ok(Some(dest))) = rx.await {
                let msg = match std::fs::write(&dest, json_text) {
                    Ok(()) => format!("已导出连接配置到 {}", dest.display()),
                    Err(e) => format!("导出失败: {e}"),
                };
                let _ = entity.update(cx, |app, cx| {
                    app.status_line = msg;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(crate) fn import_connections_json(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择 LiteConnect 连接导出 JSON 文件".into()),
        });
        let backend = Arc::clone(&self.backend);
        cx.spawn(async move |entity, cx| {
            if let Ok(Ok(Some(mut files))) = rx.await
                && let Some(path) = files.pop()
            {
                let msg = match std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                {
                    Some(val) => {
                        let mut g_cnt = 0usize;
                        let mut c_cnt = 0usize;
                        if let Some(arr) = val.get("groups").and_then(serde_json::Value::as_array) {
                            for item in arr {
                                if let Ok(g) = serde_json::from_value::<Group>(item.clone())
                                    && backend.save_group(&g).is_ok()
                                {
                                    g_cnt += 1;
                                }
                            }
                        }
                        if let Some(arr) =
                            val.get("connections").and_then(serde_json::Value::as_array)
                        {
                            for item in arr {
                                if let Ok(c) = serde_json::from_value::<Connection>(item.clone())
                                    && backend.save_connection(&c).is_ok()
                                {
                                    c_cnt += 1;
                                }
                            }
                        }
                        format!("已导入 {g_cnt} 个分组、{c_cnt} 个连接")
                    }
                    None => "导入失败：JSON 文件格式无效".to_owned(),
                };
                let _ = entity.update(cx, |app, cx| {
                    app.groups = app.backend.list_groups();
                    app.connections = app.backend.list_connections();
                    app.status_line = msg;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
