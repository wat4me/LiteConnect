use crate::app::{ConnTestBadge, GroupFilter, LiteConnectGpuiApp};
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary, warning,
};
use crate::ui::make_tooltip;
use crate::ui::metrics;
use crate::ui::spx;
use gpui::{
    ClickEvent, Context, FontWeight, Hsla, MouseButton, MouseDownEvent, PathPromptOptions, Pixels,
    Point, SharedString, Window, div, prelude::*, px, rgb, svg,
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
    pub choosing_parent: bool,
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
    (ConnSortMode::Default, "手动排序"),
    (ConnSortMode::Recent, "最近连接"),
    (ConnSortMode::Frequent, "最常使用"),
    (ConnSortMode::NameAsc, "按名称"),
];

fn render_count_pill(count: usize, active: bool) -> gpui::Div {
    gpui::div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(spx(22.0))
        .px(spx(7.0))
        .py(px(1.5))
        .rounded_full()
        .bg(if active {
            bg_secondary()
        } else {
            Hsla::from(bg_tertiary()).alpha(0.85).into()
        })
        .text_size(spx(11.0))
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            text_primary()
        } else {
            text_secondary()
        })
        .child(count.to_string())
}

fn render_smart_nav_row(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    count: usize,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .flex_shrink_0()
        .h(spx(35.0))
        .px(spx(10.0))
        .rounded(spx(5.0))
        .border_1()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(bg_active_pill())
                .border_color(gpui::transparent_black())
        })
        .when(!active, |d| {
            d.border_color(gpui::transparent_black())
                .hover(|s| s.bg(Hsla::from(bg_hover()).alpha(0.55)))
        })
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .gap(spx(metrics::GAP))
                .child(svg().path(icon).size(spx(14.5)).text_color(if active {
                    text_primary()
                } else {
                    icon_muted()
                }))
                .child(
                    div()
                        .text_size(spx(13.0))
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active {
                            text_primary()
                        } else {
                            text_secondary()
                        })
                        .child(label),
                ),
        )
        .child(render_count_pill(count, active))
}

fn conn_tag_rgb(tag: Option<&str>) -> u32 {
    let key = tag.unwrap_or("");
    COLOR_TAG_FILTERS
        .iter()
        .find(|(id, _, _)| *id == key)
        .map_or(0x008b_949e, |(_, _, c)| *c)
}

pub(crate) fn conn_tag_label(tag: &str) -> &'static str {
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

pub(crate) fn conn_matches_query(c: &Connection, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    c.profile.name.to_ascii_lowercase().contains(query)
        || c.profile.host.to_ascii_lowercase().contains(query)
        || c.profile.username.to_ascii_lowercase().contains(query)
        || c.color_tag.as_deref().is_some_and(|tag| {
            tag.to_ascii_lowercase().contains(query) || conn_tag_label(tag).contains(query)
        })
        || c.note
            .as_deref()
            .is_some_and(|n| n.to_ascii_lowercase().contains(query))
}

fn group_subtree_ids(groups: &[Group], root_id: &str) -> std::collections::HashSet<String> {
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![root_id.to_owned()];
    while let Some(cur) = stack.pop() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        for g in groups {
            if g.parent_id.as_deref() == Some(cur.as_str()) && !visited.contains(&g.id) {
                stack.push(g.id.clone());
            }
        }
    }
    visited
}

fn group_path_label(groups: &[Group], group_id: &str) -> String {
    let mut parts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cur = Some(group_id);
    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let Some(g) = groups.iter().find(|g| g.id == id) else {
            break;
        };
        parts.push(g.name.as_str());
        cur = g.parent_id.as_deref();
    }
    parts.reverse();
    parts.join(" / ")
}

fn collect_group_tree<'a>(
    groups: &'a [Group],
    parent_id: Option<&str>,
    depth: usize,
    collapsed: Option<&std::collections::HashSet<String>>,
    out: &mut Vec<(&'a Group, usize, usize)>,
) {
    if depth > 8 {
        return;
    }
    let mut children: Vec<(usize, &'a Group)> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            if parent_id.is_none() {
                g.parent_id
                    .as_deref()
                    .is_none_or(|pid| !groups.iter().any(|p| p.id == pid))
            } else {
                g.parent_id.as_deref() == parent_id
            }
        })
        .collect();
    children.sort_by_key(|(_, g)| (g.order, g.name.to_lowercase()));
    for (idx, g) in children {
        out.push((g, idx, depth));
        let is_collapsed = collapsed.is_some_and(|set| set.contains(&g.id));
        if !is_collapsed {
            collect_group_tree(groups, Some(g.id.as_str()), depth + 1, collapsed, out);
        }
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
    pub(crate) fn navigate_connections(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, rows, _) = self.filtered_and_sorted_connections();
        if rows.is_empty() {
            return;
        }
        let current = rows
            .iter()
            .position(|c| Some(&c.profile.id) == self.conn.cursor.as_ref());
        let index = match key {
            "down" => current.map_or(0, |i| (i + 1).min(rows.len() - 1)),
            "up" => current.map_or(rows.len() - 1, |i| i.saturating_sub(1)),
            "enter" if current.is_none() && !self.search_query.trim().is_empty() => 0,
            _ => {
                let Some(i) = current else { return };
                i
            }
        };
        let id = rows[index].profile.id.clone();
        self.conn.cursor = Some(id.clone());
        self.conn.scroll.scroll_to_item(index);
        if key == "enter" {
            self.blur_inputs(window, cx);
            self.status_line = format!("正在连接 {}…", rows[index].profile.name);
            self.backend.connect_saved(id, 120, 36);
        } else if key == "space" {
            self.toggle_conn_selection(id, true, false, &[]);
        }
        cx.notify();
    }

    pub(crate) fn filtered_and_sorted_connections(&self) -> (usize, Vec<Connection>, usize) {
        let group_matches: Vec<&Connection> = self
            .connections
            .iter()
            .filter(|c| match &self.group_panel.filter {
                GroupFilter::All => true,
                GroupFilter::Pinned => c.pinned.unwrap_or(false),
                GroupFilter::Recent => c.last_connected_at.is_some_and(|t| t > 0),
                GroupFilter::Tag(tag) => c.color_tag.as_deref() == Some(tag.as_str()),
                GroupFilter::Group(i) => self.groups.get(*i).is_some_and(|g| {
                    let subtree = group_subtree_ids(&self.groups, &g.id);
                    c.group.as_deref().is_some_and(|gid| subtree.contains(gid))
                }),
            })
            .collect();

        let group_total = group_matches.len();
        let query = self.search_query.trim().to_ascii_lowercase();
        let color_filter = self.conn.color_filter.as_deref();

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

        let cross_group_hits =
            if !query.is_empty() && matches!(self.group_panel.filter, GroupFilter::Group(_)) {
                let subtree = match &self.group_panel.filter {
                    GroupFilter::Group(i) => self
                        .groups
                        .get(*i)
                        .map(|g| group_subtree_ids(&self.groups, &g.id)),
                    _ => None,
                };
                self.connections
                    .iter()
                    .filter(|c| {
                        let in_active = subtree.as_ref().is_some_and(|set| {
                            c.group.as_deref().is_some_and(|gid| set.contains(gid))
                        });
                        !in_active && conn_matches_query(c, &query)
                    })
                    .count()
            } else {
                0
            };

        let sort_mode = if self.group_panel.filter == GroupFilter::Recent
            && self.conn.sort_mode == ConnSortMode::Default
        {
            ConnSortMode::Recent
        } else {
            self.conn.sort_mode
        };
        filtered.sort_by(|a, b| {
            let pin_ord = b.pinned.unwrap_or(false).cmp(&a.pinned.unwrap_or(false));
            if pin_ord != Ordering::Equal && self.group_panel.filter != GroupFilter::Recent {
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
            !self.search_query.trim().is_empty() || self.conn.color_filter.is_some();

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
                    .px(spx(12.0))
                    .py(spx(6.0))
                    .mb(spx(8.0))
                    .rounded(spx(5.0))
                    .bg(Hsla::from(accent()).alpha(0.10))
                    .border_1()
                    .border_color(Hsla::from(accent()).alpha(0.32))
                    .cursor_pointer()
                    .hover(|s| s.bg(Hsla::from(accent()).alpha(0.16)))
                    .text_size(spx(12.0))
                    .text_color(accent())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.group_panel.filter = GroupFilter::All;
                        cx.notify();
                    }))
                    .child(format!(
                        "在其他分组中找到 {cross_group_hits} 个匹配连接，点击搜索全部分组"
                    )),
            )
        } else {
            None
        };

        let multi_bar = if self.conn.selected_ids.is_empty() {
            None
        } else {
            Some(self.render_multi_select_bar(cx))
        };

        let mut list_col = div()
            .id("conn-list-scroll")
            .track_scroll(&self.conn.scroll)
            .min_h_0()
            .pt(spx(6.0))
            .pr(spx(14.0))
            .gap(spx(metrics::Density::from(self.conn.compact).gap()))
            .flex()
            .flex_col()
            .flex_1()
            .overflow_y_scroll();

        if filtered.is_empty() {
            list_col = list_col.child(Self::render_connections_empty_state(filters_active, cx));
        } else {
            for (idx, conn) in filtered.iter().enumerate() {
                list_col = list_col.child(self.render_connection_row(idx, conn, &visible_ids, cx));
            }
        }

        div()
            .relative()
            .flex()
            .size_full()
            .child(group_panel)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .overflow_hidden()
                    .px(spx(20.0))
                    .pt(spx(16.0))
                    .pb(spx(12.0))
                    .child(toolbar)
                    .when_some(cross_hint, gpui::ParentElement::child)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .child(list_col)
                            .child(crate::ui::vertical_scrollbar(
                                "conn-list-scrollbar",
                                self.conn.scroll.clone(),
                            )),
                    )
                    .when_some(multi_bar, gpui::ParentElement::child),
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
        let gq = self.group_panel.search_query.trim().to_ascii_lowercase();

        // Top AI workspace entry card (neutral surface matching main branch).
        let ai_count = self.ai.threads.iter().filter(|t| !t.archived).count();
        let ai_entry = div()
            .id("group-panel-ai-entry")
            .flex()
            .items_center()
            .justify_between()
            .h(spx(36.0))
            .px(spx(11.0))
            .rounded(spx(8.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_subtle())
            .cursor_pointer()
            .hover(|s| {
                s.bg(Hsla::from(bg_hover()).alpha(0.40))
                    .border_color(border_color())
            })
            .tooltip(make_tooltip("打开 AI 会话工作台"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_ai_workspace(None);
                this.focus_input(InputId::AiPrompt, window, cx);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(metrics::GAP))
                    .child(
                        svg()
                            .path("icons/ai-chat.svg")
                            .size(spx(15.0))
                            .text_color(icon_muted()),
                    )
                    .child(
                        div()
                            .text_size(spx(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child("AI 会话"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .when(ai_count > 0, |d| {
                        d.child(render_count_pill(ai_count, false))
                    })
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(spx(12.0))
                            .text_color(text_secondary()),
                    ),
            );

        let ai_divider = div()
            .my(spx(10.0))
            .h(px(1.0))
            .w_full()
            .bg(Hsla::from(border_subtle()).alpha(0.80));

        // Navigation label + native IME search box.
        let nav_label = div()
            .px(spx(4.0))
            .pb(spx(4.0))
            .text_size(spx(metrics::CAPTION))
            .text_color(Hsla::from(text_secondary()).alpha(0.85))
            .child("导航");
        let group_search_box = div()
            .mb(spx(10.0))
            .child(self.input_view(InputId::GroupSearch));

        let mut scroll_col = div()
            .id("conn-group-panel-scroll")
            .track_scroll(&self.group_panel.panel_scroll)
            .min_h_0()
            .flex()
            .flex_col()
            .flex_1()
            .gap(spx(3.0))
            .pr(spx(12.0))
            .pb(spx(8.0))
            .overflow_y_scroll();

        if gq.is_empty() {
            let all_active = self.group_panel.filter == GroupFilter::All;
            let pin_active = self.group_panel.filter == GroupFilter::Pinned;
            let rec_active = self.group_panel.filter == GroupFilter::Recent;
            scroll_col = scroll_col
                .child(
                    div()
                        .px(spx(10.0))
                        .pb(spx(4.0))
                        .text_size(spx(metrics::CAPTION))
                        .text_color(Hsla::from(text_secondary()).alpha(0.85))
                        .child("智能视图"),
                )
                .child(render_smart_nav_row(
                    "smart-all",
                    "icons/home.svg",
                    "全部连接",
                    total,
                    all_active,
                    cx.listener(|this, _, _, cx| {
                        this.group_panel.filter = GroupFilter::All;
                        cx.notify();
                    }),
                ))
                .child(render_smart_nav_row(
                    "smart-pinned",
                    "icons/pin.svg",
                    "置顶",
                    pinned,
                    pin_active,
                    cx.listener(|this, _, _, cx| {
                        this.group_panel.filter = GroupFilter::Pinned;
                        cx.notify();
                    }),
                ))
                .child(render_smart_nav_row(
                    "smart-recent",
                    "icons/history.svg",
                    "最近连接",
                    recent_count,
                    rec_active,
                    cx.listener(|this, _, _, cx| {
                        this.group_panel.filter = GroupFilter::Recent;
                        cx.notify();
                    }),
                ));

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
                    .child(
                        div()
                            .my(spx(8.0))
                            .h(px(1.0))
                            .w_full()
                            .bg(Hsla::from(border_subtle()).alpha(0.70)),
                    )
                    .child(
                        div()
                            .px(spx(10.0))
                            .pb(spx(4.0))
                            .text_size(spx(metrics::CAPTION))
                            .text_color(Hsla::from(text_secondary()).alpha(0.85))
                            .child("标签"),
                    );
                for (ti, (tag_id, tag_label, hex, count)) in used_tags.into_iter().enumerate() {
                    let filter = GroupFilter::Tag(tag_id.to_owned());
                    let active = self.group_panel.filter == filter;
                    scroll_col = scroll_col.child(
                        div()
                            .id(("grp-tag", ti))
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_shrink_0()
                            .h(spx(33.0))
                            .px(spx(10.0))
                            .rounded(spx(5.0))
                            .border_1()
                            .cursor_pointer()
                            .when(active, |d| {
                                d.bg(bg_active_pill())
                                    .border_color(gpui::transparent_black())
                            })
                            .when(!active, |d| {
                                d.border_color(gpui::transparent_black())
                                    .hover(|s| s.bg(Hsla::from(bg_hover()).alpha(0.55)))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group_panel.filter = filter.clone();
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(metrics::GAP))
                                    .child(div().size(spx(8.0)).rounded_full().bg(rgb(hex)))
                                    .child(
                                        div()
                                            .text_size(spx(metrics::BODY))
                                            .font_weight(if active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if active {
                                                text_primary()
                                            } else {
                                                text_secondary()
                                            })
                                            .child(tag_label),
                                    ),
                            )
                            .child(render_count_pill(count, active)),
                    );
                }
            }

            scroll_col = scroll_col.child(
                div()
                    .my(spx(8.0))
                    .h(px(1.0))
                    .w_full()
                    .bg(Hsla::from(border_subtle()).alpha(0.70)),
            );
        }

        // Groups header (clean label; right-click group for actions, bottom button to add group).
        scroll_col = scroll_col.child(
            div()
                .px(spx(10.0))
                .pb(spx(4.0))
                .text_size(spx(metrics::CAPTION))
                .text_color(Hsla::from(text_secondary()).alpha(0.85))
                .child("分组"),
        );

        // Hierarchical groups tree with inline connections.
        let mut flat_groups = Vec::new();
        let collapsed_opt = gq.is_empty().then_some(&self.collapsed_group_ids);
        collect_group_tree(&self.groups, None, 0, collapsed_opt, &mut flat_groups);

        for (g, idx, depth) in flat_groups {
            let subtree = group_subtree_ids(&self.groups, &g.id);
            let subtree_count = self
                .connections
                .iter()
                .filter(|c| c.group.as_deref().is_some_and(|gid| subtree.contains(gid)))
                .count();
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
            let any_descendant_matches = !gq.is_empty()
                && self.connections.iter().any(|c| {
                    c.group.as_deref().is_some_and(|gid| subtree.contains(gid))
                        && conn_matches_query(c, &gq)
                });
            if !g_matches && matching_conns.is_empty() && !any_descendant_matches {
                continue;
            }
            let collapsed = gq.is_empty() && self.collapsed_group_ids.contains(&g.id);
            let active = self.group_panel.filter == GroupFilter::Group(idx);
            let is_renaming = self.group_panel.rename_id.as_deref() == Some(g.id.as_str());
            let indent_px = px(f32::from(u16::try_from(depth).unwrap_or(8)) * 12.0 + 4.0);
            let gid_toggle = g.id.clone();
            let gid_select = g.id.clone();
            let gid_drop = g.id.clone();
            let gid_sub_btn = g.id.clone();
            let g_ctx_right = g.clone();
            let g_ctx_btn = g.clone();
            let row_group: SharedString = format!("grp-row-{idx}").into();
            let row_group_hover = row_group.clone();
            let is_drag_group_target =
                self.conn.drag.as_ref().is_some_and(|d| {
                    d.active && d.hover_group_id.as_deref() == Some(g.id.as_str())
                });

            let row = div()
                .id(("grp-tree-row", idx))
                .group(row_group)
                .flex()
                .items_center()
                .justify_between()
                .flex_shrink_0()
                .h(spx(35.0))
                .pl(indent_px)
                .pr(spx(8.0))
                .rounded(spx(5.0))
                .border_1()
                .cursor_pointer()
                .when(is_drag_group_target, |d| {
                    d.bg(bg_active_pill()).border_color(accent())
                })
                .when(!is_drag_group_target && active, |d| {
                    d.bg(bg_active_pill())
                        .border_color(gpui::transparent_black())
                })
                .when(!is_drag_group_target && !active, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|s| s.bg(Hsla::from(bg_hover()).alpha(0.55)))
                })
                .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                    if ev.dragging()
                        && let Some(drag) = this.conn.drag.as_mut()
                        && drag.active
                    {
                        if drag.hover_group_id.as_deref() != Some(gid_drop.as_str())
                            || drag.hover_conn.is_some()
                        {
                            drag.hover_group_id = Some(gid_drop.clone());
                            drag.hover_conn = None;
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.group_panel.context_menu = Some(GroupContextMenu {
                            group: g_ctx_right.clone(),
                            pos: ev.position,
                            choosing_parent: false,
                        });
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.group_panel.filter == GroupFilter::Group(idx) {
                        if !this.collapsed_group_ids.remove(&gid_select) {
                            this.collapsed_group_ids.insert(gid_select.clone());
                        }
                    } else {
                        this.collapsed_group_ids.remove(&gid_select);
                        this.group_panel.filter = GroupFilter::Group(idx);
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(5.0))
                        .flex_1()
                        .overflow_hidden()
                        .child(
                            div()
                                .id(("grp-fold", idx))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(spx(18.0))
                                .rounded(spx(4.0))
                                .hover(|s| s.bg(bg_tertiary()))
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
                                        .size(spx(11.5))
                                        .text_color(text_secondary()),
                                ),
                        )
                        .when(g.is_default, |d| {
                            d.child(
                                svg()
                                    .path("icons/star-fill.svg")
                                    .size(spx(11.0))
                                    .text_color(warning()),
                            )
                        })
                        .child(if is_renaming {
                            div()
                                .flex_1()
                                .child(self.input_view(InputId::GroupRename))
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .text_size(spx(13.0))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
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
                        .flex_shrink_0()
                        .when(!is_renaming, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(1.0))
                                    .opacity(0.0)
                                    .group_hover(row_group_hover, |s| s.opacity(1.0))
                                    .child(
                                        div()
                                            .id(("grp-add-sub", idx))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(spx(18.0))
                                            .rounded(spx(4.0))
                                            .hover(|s| s.bg(bg_tertiary()))
                                            .tooltip(make_tooltip("新建子分组"))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.new_group_parent_id =
                                                    Some(gid_sub_btn.clone());
                                                this.new_group_open = true;
                                                this.new_group_name.clear();
                                                this.set_input_value(InputId::GroupNew, "", cx);
                                                this.set_input_placeholder(
                                                    InputId::GroupNew,
                                                    "子分组名称，回车确认…",
                                                    cx,
                                                );
                                                this.focus_input(InputId::GroupNew, window, cx);
                                                cx.notify();
                                            }))
                                            .child(
                                                svg()
                                                    .path("icons/plus.svg")
                                                    .size(spx(11.0))
                                                    .text_color(text_secondary()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(("grp-more-btn", idx))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(spx(18.0))
                                            .rounded(spx(4.0))
                                            .hover(|s| s.bg(bg_tertiary()))
                                            .tooltip(make_tooltip("更多操作"))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |this, ev: &MouseDownEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        this.group_panel.context_menu =
                                                            Some(GroupContextMenu {
                                                                group: g_ctx_btn.clone(),
                                                                pos: ev.position,
                                                                choosing_parent: false,
                                                            });
                                                        cx.notify();
                                                    },
                                                ),
                                            )
                                            .child(
                                                svg()
                                                    .path("icons/more.svg")
                                                    .size(spx(11.5))
                                                    .text_color(text_secondary()),
                                            ),
                                    ),
                            )
                        })
                        .child(render_count_pill(subtree_count, active)),
                );
            scroll_col = scroll_col.child(row);

            // Inline connections under expanded group (all items; aligned dot gutter).
            if !collapsed {
                let conn_list = if gq.is_empty() {
                    group_conns
                } else {
                    matching_conns
                };
                for (ci, c) in conn_list.into_iter().enumerate() {
                    let cid_open = c.profile.id.clone();
                    let cid_drag = c.profile.id.clone();
                    let label_drag = c.profile.name.clone();
                    let cid_pin = c.profile.id.clone();
                    let c_ctx = c.clone();
                    let is_pinned = c.pinned.unwrap_or(false);
                    let has_tag = c.color_tag.as_deref().is_some_and(|t| !t.is_empty());
                    let dot_hex = conn_tag_rgb(c.color_tag.as_deref());
                    let conn_row_group: SharedString = format!("grp-c-{idx}-{ci}").into();
                    let conn_row_group_hover = conn_row_group.clone();
                    scroll_col = scroll_col.child(
                        div()
                            .id(SharedString::from(format!("grp-{idx}-c-{ci}")))
                            .group(conn_row_group)
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .pl(indent_px + px(14.0))
                            .pr(spx(8.0))
                            .flex_shrink_0()
                            .h(spx(31.0))
                            .rounded(spx(metrics::RADIUS))
                            .cursor_pointer()
                            .text_color(text_secondary())
                            .hover(|s| {
                                s.bg(Hsla::from(bg_hover()).alpha(0.55))
                                    .text_color(text_primary())
                            })
                            .tooltip(make_tooltip(format!(
                                "双击连接 {}@{}:{}（可拖到其他分组）",
                                c.profile.username, c.profile.host, c.profile.port
                            )))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.conn.context_menu = Some(ConnContextMenu {
                                        conn: c_ctx.clone(),
                                        pos: ev.position,
                                    });
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    if ev.click_count >= 2 {
                                        this.conn.drag = None;
                                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                                        this.backend.connect_saved(cid_open.clone(), 120, 36);
                                        cx.notify();
                                    } else {
                                        this.conn.drag = Some(crate::ui::ConnDragState {
                                            conn_id: cid_drag.clone(),
                                            label: label_drag.clone(),
                                            start: ev.position,
                                            current: ev.position,
                                            active: false,
                                            hover_group_id: None,
                                            hover_conn: None,
                                        });
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(spx(12.0))
                                    .flex_shrink_0()
                                    .when(has_tag, |d| {
                                        d.child(
                                            div().size(spx(7.0)).rounded_full().bg(rgb(dot_hex)),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(spx(metrics::BODY))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(c.profile.name.clone()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("grp-{idx}-c-{ci}-pin")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(18.0))
                                    .rounded(spx(4.0))
                                    .flex_shrink_0()
                                    .when(!is_pinned, |d| {
                                        d.opacity(0.0)
                                            .group_hover(conn_row_group_hover, |s| s.opacity(1.0))
                                    })
                                    .hover(|s| s.bg(bg_tertiary()))
                                    .tooltip(make_tooltip(if is_pinned {
                                        "取消置顶"
                                    } else {
                                        "置顶"
                                    }))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(target_conn) = this
                                            .connections
                                            .iter()
                                            .find(|c| c.profile.id == cid_pin)
                                            .cloned()
                                            && this.backend.toggle_pin(&target_conn).is_ok()
                                        {
                                            this.connections = this.backend.list_connections();
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path(if is_pinned {
                                                "icons/pin-fill.svg"
                                            } else {
                                                "icons/pin.svg"
                                            })
                                            .size(spx(11.0))
                                            .text_color(if is_pinned {
                                                accent()
                                            } else {
                                                text_secondary()
                                            }),
                                    ),
                            ),
                    );
                }
            }
        }

        // Bottom pinned "+ 新建分组" footer matching main branch.
        let new_group_footer = div()
            .relative()
            .child(self.edit_zone_probe(crate::edit_dismiss::EditZone::GroupNew))
            .flex()
            .flex_col()
            .gap(spx(6.0))
            .pt(spx(10.0))
            .mt(spx(6.0))
            .border_t_1()
            .border_color(border_subtle())
            .when(self.new_group_open, |d| {
                d.child(self.input_view(InputId::GroupNew))
            })
            .child(
                div()
                    .id("new-group-toggle")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(spx(6.0))
                    .h(spx(34.0))
                    .rounded(spx(5.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_subtle())
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(Hsla::from(bg_hover()).alpha(0.55))
                            .border_color(border_color())
                    })
                    .text_size(spx(metrics::BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_group_parent_id = None;
                        this.new_group_open = !this.new_group_open;
                        if this.new_group_open {
                            this.set_input_placeholder(
                                InputId::GroupNew,
                                "分组名称，回车确认…",
                                cx,
                            );
                            this.focus_input(InputId::GroupNew, window, cx);
                        } else {
                            this.blur_inputs(window, cx);
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(spx(13.0))
                            .text_color(icon_muted()),
                    )
                    .child("新建分组"),
            );

        div()
            .flex()
            .flex_col()
            .w(spx(metrics::SIDEBAR))
            .flex_shrink_0()
            .h_full()
            .p(spx(metrics::INSET))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(ai_entry)
            .child(ai_divider)
            .child(nav_label)
            .child(group_search_box)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(scroll_col)
                    .child(crate::ui::vertical_scrollbar(
                        "conn-group-panel-sb",
                        self.group_panel.panel_scroll.clone(),
                    )),
            )
            .child(new_group_footer)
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
        let (heading_icon, active_group_heading) = match &self.group_panel.filter {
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
            .gap(spx(metrics::INSET))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(metrics::GAP))
                    .overflow_hidden()
                    .child(
                        svg()
                            .path(heading_icon)
                            .size(spx(15.0))
                            .text_color(text_secondary()),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(active_group_heading),
                    )
                    .child(
                        div()
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .whitespace_nowrap()
                            .child(summary_txt),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::CAPTION))
                            .text_color(text_secondary())
                            .truncate()
                            .child("/ 搜索    ↑ ↓ 选择    Enter 连接"),
                    )
                    .when(filters_active, |d| {
                        d.child(
                            div()
                                .id("conn-clear-filters-btn")
                                .px(spx(7.0))
                                .py(px(2.0))
                                .rounded(spx(5.0))
                                .bg(bg_tertiary())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()))
                                .text_size(spx(11.0))
                                .text_color(accent())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.search_query.clear();
                                    this.set_input_value(InputId::ConnSearch, "", cx);
                                    this.conn.color_filter = None;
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
                    .gap(spx(7.0))
                    .child(
                        div()
                            .relative()
                            .child(
                                div()
                                    .id("conn-tools-more-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(spx(28.0))
                                    .rounded(spx(metrics::RADIUS))
                                    .when(self.conn.tools_menu_open, |d| d.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .tooltip(make_tooltip("工具菜单"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.conn.tools_menu_open = !this.conn.tools_menu_open;
                                        this.conn.tag_dropdown_open = false;
                                        this.conn.sort_dropdown_open = false;
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/more.svg")
                                            .size(spx(15.0))
                                            .text_color(icon_muted()),
                                    ),
                            )
                            .when(self.conn.tools_menu_open, |d| {
                                let ids_batch = filtered_ids_for_batch.clone();
                                d.child(gpui::deferred(
                                    div()
                                        .id("conn-tools-popover")
                                        .absolute()
                                        .right_0()
                                        .top(px(34.0))
                                        .occlude()
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .flex()
                                        .flex_col()
                                        .w(spx(156.0))
                                        .p(spx(4.0))
                                        .gap(px(2.0))
                                        .rounded(spx(8.0))
                                        .bg(bg_primary())
                                        .border_1()
                                        .border_color(border_color())
                                        .shadow_lg()
                                        .child(crate::ui::menu_item(
                                            "batch-test-conns-btn",
                                            "icons/connection-test.svg",
                                            "批量测试",
                                            false,
                                            cx.listener(move |this, _, _, cx| {
                                                this.conn.tools_menu_open = false;
                                                if ids_batch.is_empty() {
                                                    "当前列表没有可测试的连接"
                                                        .clone_into(&mut this.status_line);
                                                } else {
                                                    for cid in &ids_batch {
                                                        this.conn.test_badges.insert(
                                                            cid.clone(),
                                                            ConnTestBadge::Testing,
                                                        );
                                                        this.backend
                                                            .test_saved_connection(cid.clone());
                                                    }
                                                    this.status_line = format!(
                                                        "正在批量测试 {} 台主机的连通性…",
                                                        ids_batch.len()
                                                    );
                                                }
                                                cx.notify();
                                            }),
                                        ))
                                        .child(crate::ui::menu_item(
                                            "import-conns-btn",
                                            "icons/download.svg",
                                            "导入配置 (JSON)",
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.conn.tools_menu_open = false;
                                                this.import_connections_json(cx);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(crate::ui::menu_item(
                                            "export-conns-btn",
                                            "icons/upload.svg",
                                            "导出配置 (JSON)",
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.conn.tools_menu_open = false;
                                                this.export_connections_json(cx);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(crate::ui::menu_item(
                                            "refresh-conns-btn",
                                            "icons/refresh.svg",
                                            "刷新列表",
                                            false,
                                            cx.listener(|this, _, _, cx| {
                                                this.conn.tools_menu_open = false;
                                                this.connections = this.backend.list_connections();
                                                this.groups = this.backend.list_groups();
                                                "连接列表已刷新".clone_into(&mut this.status_line);
                                                cx.notify();
                                            }),
                                        )),
                                ))
                            }),
                    )
                    .child(
                        crate::ui::Button::new("add-conn-primary-btn", "新建连接")
                            .variant(crate::ui::ButtonVariant::Primary)
                            .icon("icons/plus.svg")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_conn_modal();
                                this.sync_conn_modal_inputs(cx);
                                this.focus_input(InputId::ModalName, window, cx);
                                cx.notify();
                            })),
                    ),
            );

        // Row 2: Full-width expanding search box + compact dropdowns + density toggle.
        let search_box = div()
            .flex_1()
            .min_w(spx(200.0))
            .child(self.input_view(InputId::ConnSearch));

        let active_tag_info = self.conn.color_filter.as_deref().and_then(|tag| {
            COLOR_TAG_FILTERS
                .iter()
                .find(|(id, _, _)| *id == tag)
                .copied()
        });
        let tag_dropdown = div()
            .relative()
            .child(
                div()
                    .id("conn-tag-dropdown-btn")
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .h(spx(metrics::CONTROL))
                    .px(spx(10.0))
                    .rounded(spx(7.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if self.conn.tag_dropdown_open {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(Hsla::from(bg_hover()).alpha(0.45))
                            .border_color(border_color())
                    })
                    .text_size(spx(12.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn.tag_dropdown_open = !this.conn.tag_dropdown_open;
                        this.conn.sort_dropdown_open = false;
                        this.conn.tools_menu_open = false;
                        cx.notify();
                    }))
                    .when_some(active_tag_info, |d, (_, _, hex)| {
                        d.child(div().size(spx(7.5)).rounded_full().bg(rgb(hex)))
                    })
                    .child(active_tag_info.map_or("标签筛选", |(_, label, _)| label))
                    .child(
                        svg()
                            .path("icons/chevron-down.svg")
                            .size(spx(11.0))
                            .text_color(text_secondary()),
                    ),
            )
            .when(self.conn.tag_dropdown_open, |d| {
                let mut menu = div()
                    .id("conn-tag-dropdown-menu")
                    .absolute()
                    .right_0()
                    .top(px(34.0))
                    .flex()
                    .flex_col()
                    .w(spx(130.0))
                    .p(spx(4.0))
                    .gap(px(2.0))
                    .rounded(spx(8.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg()
                    .child(
                        div()
                            .id("conn-tag-opt-all")
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(self.conn.color_filter.is_none(), |x| x.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn.color_filter = None;
                                this.conn.tag_dropdown_open = false;
                                cx.notify();
                            }))
                            .child("全部标签"),
                    );
                for (ti, &(tag_id, tag_label, tag_hex)) in COLOR_TAG_FILTERS.iter().enumerate() {
                    let is_sel = self.conn.color_filter.as_deref() == Some(tag_id);
                    let tag_owned = tag_id.to_owned();
                    menu = menu.child(
                        div()
                            .id(("conn-tag-opt", ti))
                            .flex()
                            .items_center()
                            .gap(spx(7.0))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(is_sel, |x| x.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.conn.color_filter = Some(tag_owned.clone());
                                this.conn.tag_dropdown_open = false;
                                cx.notify();
                            }))
                            .child(div().size(spx(8.0)).rounded_full().bg(rgb(tag_hex)))
                            .child(tag_label),
                    );
                }
                d.child(gpui::deferred(
                    menu.occlude()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                ))
            });

        let cur_sort_label = SORT_OPTIONS
            .iter()
            .find(|(m, _)| *m == self.conn.sort_mode)
            .map_or("手动排序", |(_, l)| *l);
        let sort_dropdown = div()
            .relative()
            .child(
                div()
                    .id("conn-sort-dropdown-btn")
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .h(spx(metrics::CONTROL))
                    .px(spx(10.0))
                    .rounded(spx(7.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if self.conn.sort_dropdown_open {
                        accent()
                    } else {
                        border_subtle()
                    })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(Hsla::from(bg_hover()).alpha(0.45))
                            .border_color(border_color())
                    })
                    .text_size(spx(12.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.conn.sort_dropdown_open = !this.conn.sort_dropdown_open;
                        this.conn.tag_dropdown_open = false;
                        this.conn.tools_menu_open = false;
                        cx.notify();
                    }))
                    .child(cur_sort_label)
                    .child(
                        svg()
                            .path("icons/chevron-down.svg")
                            .size(spx(11.0))
                            .text_color(text_secondary()),
                    ),
            )
            .when(self.conn.sort_dropdown_open, |d| {
                let mut menu = div()
                    .id("conn-sort-dropdown-menu")
                    .absolute()
                    .right_0()
                    .top(px(34.0))
                    .flex()
                    .flex_col()
                    .w(spx(120.0))
                    .p(spx(4.0))
                    .gap(px(2.0))
                    .rounded(spx(8.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .shadow_lg();
                for (si, &(mode, label)) in SORT_OPTIONS.iter().enumerate() {
                    let is_sel = self.conn.sort_mode == mode;
                    menu = menu.child(
                        div()
                            .id(("conn-sort-opt", si))
                            .px(spx(8.0))
                            .py(spx(5.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .when(is_sel, |x| x.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(12.0))
                            .text_color(text_primary())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.conn.sort_mode = mode;
                                this.conn.sort_dropdown_open = false;
                                cx.notify();
                            }))
                            .child(label),
                    );
                }
                d.child(gpui::deferred(
                    menu.occlude()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                ))
            });

        let app = cx.entity().downgrade();
        let density_toggle = crate::ui::segmented_control(
            [
                ("conn-density-standard", "标准", false),
                ("conn-density-compact", "紧凑", true),
            ]
            .into_iter()
            .map(|(id, label, value)| crate::ui::SegmentedOption {
                id: id.into(),
                label: label.into(),
                value,
            })
            .collect(),
            &self.conn.compact,
            move |compact, _, cx| {
                let _ = app.update(cx, |this, cx| {
                    this.conn.compact = compact;
                    this.prefs.compact_connections = compact;
                    this.backend.save_preferences(&this.prefs);
                    cx.notify();
                });
            },
        );

        let filter_row = div()
            .flex()
            .items_center()
            .gap(spx(metrics::GAP))
            .child(search_box)
            .child(tag_dropdown)
            .child(sort_dropdown)
            .child(density_toggle);

        div()
            .flex()
            .flex_col()
            .gap(spx(10.0))
            .pb(spx(12.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(header_row)
            .child(filter_row)
    }

    #[allow(clippy::too_many_lines)]
    fn render_multi_select_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected_count = self.conn.selected_ids.len();
        let mut chips = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(spx(5.0))
            .flex_1();
        for (ci, cid) in self.conn.selected_ids.iter().enumerate() {
            if let Some(c) = self.connections.iter().find(|c| &c.profile.id == cid) {
                let cid_rm = cid.clone();
                let has_tag = c.color_tag.as_deref().is_some_and(|t| !t.is_empty());
                let dot_hex = conn_tag_rgb(c.color_tag.as_deref());
                chips = chips.child(
                    div()
                        .id(("conn-sel-chip", ci))
                        .flex()
                        .items_center()
                        .gap(spx(5.0))
                        .px(spx(7.0))
                        .py(px(2.0))
                        .rounded(spx(5.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .hover(|s| s.border_color(accent()))
                        .tooltip(make_tooltip("点击移除此主机"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.conn.selected_ids.retain(|id| id != &cid_rm);
                            cx.notify();
                        }))
                        .when(has_tag, |d| {
                            d.child(div().size(spx(6.5)).rounded_full().bg(rgb(dot_hex)))
                        })
                        .child(
                            div()
                                .text_size(spx(11.0))
                                .text_color(text_primary())
                                .child(c.profile.name.clone()),
                        )
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(spx(9.5))
                                .text_color(text_secondary()),
                        ),
                );
            }
        }

        let multi_cta = if selected_count > 1 {
            format!("与 {selected_count} 台协同对话")
        } else {
            "AI 会话".to_owned()
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(10.0))
            .mt(spx(8.0))
            .px(spx(12.0))
            .py(spx(7.0))
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_color())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(metrics::GAP))
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child(format!("已选 {selected_count} 台服务器")),
                    )
                    .child(chips),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(metrics::GAP))
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("conn-multi-clear-btn")
                            .px(spx(8.0))
                            .py(spx(4.0))
                            .rounded(spx(metrics::RADIUS))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn.selected_ids.clear();
                                this.conn.last_selected_id = None;
                                cx.notify();
                            }))
                            .child("清空选择"),
                    )
                    .child(
                        div()
                            .id("conn-multi-ai-btn")
                            .flex()
                            .items_center()
                            .gap(spx(5.0))
                            .px(spx(12.0))
                            .py(spx(5.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .tooltip(make_tooltip("使用 AI 协同管理选中服务器"))
                            .text_size(spx(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, window, cx| {
                                let ids = this.conn.selected_ids.clone();
                                this.open_ai_workspace(Some(ids));
                                this.focus_input(InputId::AiPrompt, window, cx);
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/ai-chat.svg")
                                    .size(spx(12.5))
                                    .text_color(accent_text()),
                            )
                            .child(multi_cta),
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

        crate::ui::empty_state(
            if filters_active {
                "icons/search.svg"
            } else {
                "icons/terminal.svg"
            },
            title,
            subtitle,
        )
        .pt(spx(68.0))
        .when(filters_active, |d| {
            d.child(
                crate::ui::Button::new("conn-empty-clear-filters", "清除筛选").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.search_query.clear();
                        this.set_input_value(InputId::ConnSearch, "", cx);
                        this.conn.color_filter = None;
                        cx.notify();
                    }),
                ),
            )
        })
        .when(!filters_active, |d| {
            d.child(
                crate::ui::Button::new("conn-empty-new-btn", "新建连接")
                    .variant(crate::ui::ButtonVariant::Primary)
                    .icon("icons/plus.svg")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_new_conn_modal();
                        this.sync_conn_modal_inputs(cx);
                        this.focus_input(InputId::ModalName, window, cx);
                        cx.notify();
                    })),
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
        let compact = self.conn.compact;
        let is_live = self
            .sessions
            .iter()
            .any(|s| s.connection_id == conn.profile.id && !s.disconnected);
        let is_selected = self
            .conn
            .selected_ids
            .iter()
            .any(|id| id == &conn.profile.id);
        let pinned_flag = conn.pinned.unwrap_or(false);
        let use_count = conn.use_count.unwrap_or(0);
        let has_color_tag = conn.color_tag.as_deref().is_some_and(|t| !t.is_empty());
        let tag_rgb_val = conn_tag_rgb(conn.color_tag.as_deref());
        let group_badge = if matches!(self.group_panel.filter, GroupFilter::Group(_)) {
            None
        } else {
            conn.group.as_deref().and_then(|gid| {
                self.groups
                    .iter()
                    .find(|g| g.id == gid)
                    .map(|g| g.name.clone())
            })
        };
        let note_snippet = conn
            .note
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| truncate_chars(n, 48));
        let test_badge = self.conn.test_badges.get(&conn.profile.id).cloned();

        let conn_id_row = conn.profile.id.clone();
        let conn_id_drag = conn.profile.id.clone();
        let conn_id_hover = conn.profile.id.clone();
        let conn_drag_label = conn.profile.name.clone();
        let conn_id_check = conn.profile.id.clone();
        let conn_id_connect = conn.profile.id.clone();
        let conn_id_ai = conn.profile.id.clone();
        let conn_for_ctx_right = conn.clone();
        let conn_for_ctx_more = conn.clone();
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
            .size(spx(14.0))
            .flex_shrink_0()
            .rounded(spx(4.0))
            .border_1()
            .border_color(if is_selected {
                accent()
            } else {
                border_color()
            })
            .bg(if is_selected {
                accent()
            } else {
                gpui::transparent_black().into()
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.conn.context_menu = None;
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
                        .size(spx(9.5))
                        .text_color(accent_text()),
                )
            });

        let name_and_badges = div()
            .flex()
            .items_center()
            .gap(spx(6.5))
            .overflow_hidden()
            .when(pinned_flag, |d| {
                d.child(
                    svg()
                        .path("icons/pin-fill.svg")
                        .size(spx(11.0))
                        .text_color(accent()),
                )
            })
            .child(
                div()
                    .text_size(spx(if compact { 12.0 } else { 13.0 }))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_primary())
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(conn.profile.name.clone()),
            )
            .when(has_color_tag, |d| {
                d.child(
                    div()
                        .size(spx(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(tag_rgb_val)),
                )
            })
            .when(is_live, |d| {
                d.child(
                    div()
                        .size(spx(6.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(success()),
                )
            })
            .when_some(test_badge, |d, badge| match badge {
                ConnTestBadge::Testing => d.child(
                    div()
                        .text_size(spx(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(warning())
                        .whitespace_nowrap()
                        .child("测试中"),
                ),
                ConnTestBadge::Ok(ms) => d.child(
                    div()
                        .text_size(spx(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(success())
                        .whitespace_nowrap()
                        .child(format!("{ms}ms")),
                ),
                ConnTestBadge::Fail => d.child(
                    div()
                        .text_size(spx(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(danger())
                        .whitespace_nowrap()
                        .child("失败"),
                ),
            });

        let addr_str = format!(
            "{}@{}:{}",
            conn.profile.username, conn.profile.host, conn.profile.port
        );

        let main_content = if compact {
            div()
                .flex()
                .items_center()
                .gap(spx(metrics::INSET))
                .flex_1()
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(7.0))
                        .w(spx(220.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(checkbox)
                        .child(name_and_badges),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(metrics::GAP))
                        .flex_1()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(spx(11.0))
                                .text_color(text_secondary())
                                .whitespace_nowrap()
                                .child(addr_str),
                        )
                        .when_some(group_badge, |d, gname| {
                            d.child(
                                div()
                                    .text_size(spx(11.0))
                                    .text_color(Hsla::from(text_secondary()).alpha(0.75))
                                    .whitespace_nowrap()
                                    .child(format!("· 分组: {gname}")),
                            )
                        }),
                )
        } else {
            let mut meta_parts: Vec<String> = Vec::new();
            if let Some(gname) = group_badge {
                meta_parts.push(format!("分组: {gname}"));
            }
            if let Some(note) = note_snippet {
                meta_parts.push(note);
            }
            if use_count > 0 {
                meta_parts.push(format!("使用 {use_count} 次"));
            }
            if let Some(rel) = last_rel {
                meta_parts.push(rel);
            }
            let meta_tail = if meta_parts.is_empty() {
                None
            } else {
                Some(format!("· {}", meta_parts.join(" · ")))
            };

            div()
                .flex()
                .items_center()
                .gap(spx(10.0))
                .flex_1()
                .overflow_hidden()
                .child(checkbox)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(spx(4.0))
                        .overflow_hidden()
                        .child(name_and_badges)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(6.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(
                                    div()
                                        .text_size(spx(11.2))
                                        .text_color(text_secondary())
                                        .child(addr_str),
                                )
                                .when_some(meta_tail, |d, tail| {
                                    d.child(
                                        div()
                                            .text_size(spx(11.2))
                                            .text_color(Hsla::from(text_secondary()).alpha(0.80))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .child(tail),
                                    )
                                }),
                        ),
                )
        };

        // Right column: strictly 3 minimal ghost icon buttons (link, ai-chat, more).
        let actions = div()
            .flex()
            .items_center()
            .gap(spx(4.0))
            .flex_shrink_0()
            .child(
                div()
                    .id(("btn-connect", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(26.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Hsla::from(bg_active_pill()).alpha(0.75)))
                    .tooltip(make_tooltip("连接"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.conn.context_menu = None;
                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                        this.backend.connect_saved(conn_id_connect.clone(), 120, 36);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plug.svg")
                            .size(spx(13.5))
                            .text_color(icon_muted()),
                    ),
            )
            .child(
                div()
                    .id(("btn-ai", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(26.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Hsla::from(bg_active_pill()).alpha(0.75)))
                    .tooltip(make_tooltip("AI 会话"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_ai_workspace(Some(vec![conn_id_ai.clone()]));
                        this.focus_input(InputId::AiPrompt, window, cx);
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/ai-chat.svg")
                            .size(spx(13.5))
                            .text_color(icon_muted()),
                    ),
            )
            .child(
                div()
                    .id(("btn-more", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(26.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Hsla::from(bg_active_pill()).alpha(0.75)))
                    .tooltip(make_tooltip("更多操作"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.conn.context_menu = Some(ConnContextMenu {
                                conn: conn_for_ctx_more.clone(),
                                pos: ev.position,
                            });
                            cx.notify();
                        }),
                    )
                    .child(
                        svg()
                            .path("icons/more.svg")
                            .size(spx(14.0))
                            .text_color(icon_muted()),
                    ),
            );

        let row_bounds_cell =
            std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let row_bounds_move = row_bounds_cell.clone();
        let drag_marker = self.conn.drag.as_ref().filter(|d| d.active).and_then(|d| {
            d.hover_conn
                .as_ref()
                .filter(|(id, _)| id == &conn.profile.id)
                .map(|(_, after)| *after)
        });

        div()
            .id(("conn-card", idx))
            .when(self.conn.cursor.as_ref() == Some(&conn.profile.id), |d| {
                d.border_1().border_color(accent())
            })
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(metrics::INSET))
            .flex_shrink_0()
            .h(spx(metrics::Density::from(compact).row()))
            .px(spx(10.0))
            .rounded(spx(metrics::RADIUS))
            .border_b_1()
            .border_color(if self.conn.cursor.as_ref() == Some(&conn.profile.id) {
                Hsla::from(accent())
            } else {
                Hsla::from(border_subtle()).alpha(0.65)
            })
            .when(drag_marker == Some(false), |d| {
                d.border_t_2().border_color(accent())
            })
            .when(drag_marker == Some(true), |d| {
                d.border_b_2().border_color(accent())
            })
            .bg(if is_selected {
                Hsla::from(accent()).alpha(0.10)
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .hover(move |s| {
                if is_selected {
                    s.bg(Hsla::from(accent()).alpha(0.14))
                } else {
                    s.bg(Hsla::from(bg_hover()).alpha(0.50))
                }
            })
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        row_bounds_cell.set(bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(is_selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(5.0))
                        .bottom(px(5.0))
                        .w(spx(3.0))
                        .rounded(px(2.0))
                        .bg(accent()),
                )
            })
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                if ev.dragging()
                    && this.conn.sort_mode == ConnSortMode::Default
                    && let Some(drag) = this.conn.drag.as_mut()
                    && drag.active
                    && drag.conn_id != conn_id_hover
                {
                    let b = row_bounds_move.get();
                    let mid_y = f32::from(b.origin.y) + f32::from(b.size.height) * 0.5;
                    let after = f32::from(ev.position.y) >= mid_y;
                    let next = Some((conn_id_hover.clone(), after));
                    if drag.hover_conn != next || drag.hover_group_id.is_some() {
                        drag.hover_conn = next;
                        drag.hover_group_id = None;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.conn.context_menu = None;
                    this.conn.tools_menu_open = false;
                    this.conn.tag_dropdown_open = false;
                    this.conn.sort_dropdown_open = false;
                    this.conn.cursor = Some(conn_id_row.clone());
                    if ev.click_count >= 2 {
                        this.conn.drag = None;
                        "正在建立 SSH 连接…".clone_into(&mut this.status_line);
                        this.backend.connect_saved(conn_id_row.clone(), 120, 36);
                    } else {
                        this.conn.drag = Some(crate::ui::ConnDragState {
                            conn_id: conn_id_drag.clone(),
                            label: conn_drag_label.clone(),
                            start: ev.position,
                            current: ev.position,
                            active: false,
                            hover_conn: None,
                            hover_group_id: None,
                        });
                        let multi_active = this.conn.selected_ids.len() > 1;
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
                    this.conn.context_menu = Some(ConnContextMenu {
                        conn: conn_for_ctx_right.clone(),
                        pos: ev.position,
                    });
                    cx.notify();
                }),
            )
            .child(main_content)
            .child(actions)
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_conn_context_menu(
        &self,
        menu: &ConnContextMenu,
        viewport: gpui::Size<gpui::Pixels>,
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

        let mut move_list = div()
            .id("conn-ctx-move-groups-scroll")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(spx(150.0))
            .overflow_y_scroll()
            .child(Self::conn_ctx_group_item(
                SharedString::from("conn-ctx-move-none"),
                "未分组".to_owned(),
                current_group_id.is_none(),
                cx.listener(move |this, _, _, cx| {
                    this.conn.context_menu = None;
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
                    this.conn.context_menu = None;
                    this.move_connection_to_group(&cid, Some(gid.clone()));
                    cx.notify();
                }),
            ));
        }

        let card = crate::ui::menu_container("conn-ctx-menu-card", 224.0, viewport)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(8.0))
                    .py(spx(4.0))
                    .mb(px(2.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .text_size(spx(metrics::CAPTION))
                            .text_color(text_secondary())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(conn_name),
                    )
                    .child(
                        div()
                            .id("conn-ctx-close")
                            .px(spx(4.0))
                            .cursor_pointer()
                            .text_size(spx(12.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.conn.context_menu = None;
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
                    this.conn.context_menu = None;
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
                    this.conn.context_menu = None;
                    this.conn
                        .test_badges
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
                cx.listener(move |this, _, window, cx| {
                    this.conn.context_menu = None;
                    this.open_edit_conn_modal(&conn_for_edit);
                    this.sync_conn_modal_inputs(cx);
                    this.focus_input(InputId::ModalName, window, cx);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-dup",
                "icons/copy.svg",
                "复制连接",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.conn.context_menu = None;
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
                    this.conn.context_menu = None;
                    if this.backend.toggle_pin(&conn_for_pin).is_ok() {
                        this.connections = this.backend.list_connections();
                    }
                    cx.notify();
                }),
            ))
            .child(div().my(spx(3.0)).h(px(1.0)).w_full().bg(border_subtle()))
            .child(
                div()
                    .px(spx(8.0))
                    .py(px(2.0))
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .child("移动到分组"),
            )
            .child(move_list)
            .child(div().my(spx(3.0)).h(px(1.0)).w_full().bg(border_subtle()))
            .child(Self::conn_ctx_menu_btn(
                "conn-ctx-delete",
                "icons/trash.svg",
                "删除",
                true,
                cx.listener(move |this, _, _, cx| {
                    this.conn.context_menu = None;
                    if this.backend.delete_connection(&id_delete).is_ok() {
                        this.conn.selected_ids.retain(|id| id != &id_delete);
                        if this.conn.last_selected_id.as_deref() == Some(id_delete.as_str()) {
                            this.conn.last_selected_id = None;
                        }
                        this.connections = this.backend.list_connections();
                        "已删除连接".clone_into(&mut this.status_line);
                    }
                    cx.notify();
                }),
            ));

        crate::ui::context_menu(
            "conn-ctx-backdrop",
            menu.pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.conn.context_menu = None;
                cx.notify();
            }),
        )
    }

    fn conn_ctx_menu_btn(
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        is_danger: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        crate::ui::menu_item(id, icon, label, is_danger, on_click)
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
            .gap(spx(6.0))
            .px(spx(8.0))
            .py(spx(5.0))
            .rounded(spx(5.0))
            .cursor_pointer()
            .when(is_current, |d| d.bg(bg_active_pill()))
            .hover(|s| s.bg(bg_hover()))
            .on_click(on_click)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(7.0))
                    .overflow_hidden()
                    .child(
                        svg()
                            .path("icons/folder.svg")
                            .size(spx(12.0))
                            .text_color(if is_current { accent() } else { icon_muted() }),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::CAPTION))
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
                        .size(spx(11.5))
                        .text_color(accent()),
                )
            })
    }

    fn move_group_parent(&mut self, group_id: &str, new_parent: Option<String>) {
        let excluded = group_subtree_ids(&self.groups, group_id);
        if let Some(pid) = new_parent.as_deref()
            && excluded.contains(pid)
        {
            "不能将分组移动到自身或子分组下".clone_into(&mut self.status_line);
            return;
        }
        let Some(mut g) = self.groups.iter().find(|g| g.id == group_id).cloned() else {
            return;
        };
        g.parent_id.clone_from(&new_parent);
        if self.backend.save_group(&g).is_ok() {
            self.groups = self.backend.list_groups();
            if let Some(pid) = new_parent {
                self.collapsed_group_ids.remove(&pid);
            }
            "已移动分组".clone_into(&mut self.status_line);
        }
    }

    fn reorder_group_sibling(&mut self, group_id: &str, move_up: bool) {
        let Some(target) = self.groups.iter().find(|g| g.id == group_id).cloned() else {
            return;
        };
        let parent_key = target.parent_id.as_deref();
        let mut siblings: Vec<Group> = self
            .groups
            .iter()
            .filter(|g| g.parent_id.as_deref() == parent_key)
            .cloned()
            .collect();
        siblings.sort_by_key(|g| (g.order, g.name.to_lowercase()));
        let Some(pos) = siblings.iter().position(|g| g.id == group_id) else {
            return;
        };
        let swap_idx = if move_up {
            if pos == 0 {
                return;
            }
            pos - 1
        } else {
            if pos + 1 >= siblings.len() {
                return;
            }
            pos + 1
        };
        siblings.swap(pos, swap_idx);
        for (order_i, mut sib) in siblings.into_iter().enumerate() {
            sib.order = i64::try_from(order_i).unwrap_or(0);
            let _ = self.backend.save_group(&sib);
        }
        self.groups = self.backend.list_groups();
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_group_context_menu(
        &self,
        menu: &GroupContextMenu,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let g = &menu.group;
        let gid = g.id.clone();
        let is_default = g.is_default;
        let is_collapsed = self.collapsed_group_ids.contains(&g.id);
        let group_idx = self.groups.iter().position(|item| item.id == g.id);

        let subtree = group_subtree_ids(&self.groups, &g.id);
        let mut group_conn_ids: Vec<(i64, String)> = self
            .connections
            .iter()
            .filter(|c| c.group.as_deref().is_some_and(|id| subtree.contains(id)))
            .map(|c| (c.order.unwrap_or(i64::MAX), c.profile.id.clone()))
            .collect();
        group_conn_ids.sort_by_key(|(ord, _)| *ord);
        let ai_conn_ids: Vec<String> = group_conn_ids.into_iter().map(|(_, id)| id).collect();

        if menu.choosing_parent {
            let mut move_card = crate::ui::menu_container("grp-ctx-move-card", 220.0, viewport)
                .child(Self::conn_ctx_menu_btn(
                    "grp-move-back",
                    "icons/chevron-left.svg",
                    "移动到…",
                    false,
                    cx.listener(|this, _, _, cx| {
                        if let Some(m) = this.group_panel.context_menu.as_mut() {
                            m.choosing_parent = false;
                        }
                        cx.notify();
                    }),
                ))
                .child(div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle()));

            let already_top = g.parent_id.is_none();
            let gid_top = gid.clone();
            move_card = move_card.child(
                div()
                    .id("grp-move-top")
                    .flex()
                    .items_center()
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(5.0))
                    .text_size(spx(12.0))
                    .when(already_top, |d| {
                        d.opacity(0.45).text_color(text_secondary())
                    })
                    .when(!already_top, |d| {
                        d.cursor_pointer()
                            .text_color(text_primary())
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group_panel.context_menu = None;
                                this.move_group_parent(&gid_top, None);
                                cx.notify();
                            }))
                    })
                    .child("顶层分组"),
            );

            for (ti, cand) in self.groups.iter().enumerate() {
                if subtree.contains(&cand.id) {
                    continue;
                }
                let is_cur_parent = g.parent_id.as_deref() == Some(cand.id.as_str());
                let path_lbl = group_path_label(&self.groups, &cand.id);
                let gid_mv = gid.clone();
                let pid_mv = cand.id.clone();
                move_card = move_card.child(
                    div()
                        .id(("grp-move-tgt", ti))
                        .flex()
                        .items_center()
                        .px(spx(10.0))
                        .py(spx(6.0))
                        .rounded(spx(5.0))
                        .text_size(spx(12.0))
                        .when(is_cur_parent, |d| {
                            d.opacity(0.45).text_color(text_secondary())
                        })
                        .when(!is_cur_parent, |d| {
                            d.cursor_pointer()
                                .text_color(text_primary())
                                .hover(|s| s.bg(bg_hover()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.group_panel.context_menu = None;
                                    this.move_group_parent(&gid_mv, Some(pid_mv.clone()));
                                    cx.notify();
                                }))
                        })
                        .child(div().truncate().child(path_lbl)),
                );
            }

            return crate::ui::context_menu(
                "grp-ctx-backdrop",
                menu.pos,
                move_card,
                cx.listener(|this, _, _, cx| {
                    this.group_panel.context_menu = None;
                    cx.notify();
                }),
            );
        }

        let gid_open = gid.clone();
        let gid_sub = gid.clone();
        let gid_ren = gid.clone();
        let gname_ren = g.name.clone();
        let gid_def = gid.clone();
        let gid_fold = gid.clone();
        let gid_up = gid.clone();
        let gid_down = gid.clone();
        let gid_remove = gid;
        let ai_count = ai_conn_ids.len();

        let card = crate::ui::menu_container("grp-ctx-menu-card", 198.0, viewport)
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-open",
                "icons/folder.svg",
                "打开分组",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_panel.context_menu = None;
                    if let Some(i) = group_idx {
                        this.collapsed_group_ids.remove(&gid_open);
                        this.group_panel.filter = GroupFilter::Group(i);
                    }
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .id("grp-ctx-ai")
                    .flex()
                    .items_center()
                    .gap(spx(8.0))
                    .px(spx(10.0))
                    .py(spx(6.0))
                    .rounded(spx(5.0))
                    .text_size(spx(12.0))
                    .when(ai_count == 0, |d| {
                        d.opacity(0.45).text_color(text_secondary())
                    })
                    .when(ai_count > 0, |d| {
                        d.cursor_pointer()
                            .text_color(text_primary())
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group_panel.context_menu = None;
                                this.open_ai_workspace(Some(ai_conn_ids.clone()));
                                cx.notify();
                            }))
                    })
                    .child(
                        svg()
                            .path("icons/ai.svg")
                            .size(spx(13.0))
                            .text_color(text_secondary()),
                    )
                    .child(if ai_count > 0 {
                        format!("与本组 AI 对话 ({ai_count})")
                    } else {
                        "本组暂无连接".to_owned()
                    }),
            )
            .child(div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle()))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-sub",
                "icons/plus.svg",
                "新建子分组",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.group_panel.context_menu = None;
                    this.new_group_parent_id = Some(gid_sub.clone());
                    this.new_group_open = true;
                    this.new_group_name.clear();
                    this.set_input_value(InputId::GroupNew, "", cx);
                    this.set_input_placeholder(InputId::GroupNew, "子分组名称，回车确认…", cx);
                    this.focus_input(InputId::GroupNew, window, cx);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-move",
                "icons/folder.svg",
                "移动到…",
                false,
                cx.listener(|this, _, _, cx| {
                    if let Some(m) = this.group_panel.context_menu.as_mut() {
                        m.choosing_parent = true;
                    }
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-rename",
                "icons/edit.svg",
                "重命名",
                false,
                cx.listener(move |this, _, window, cx| {
                    this.group_panel.context_menu = None;
                    this.group_panel.rename_id = Some(gid_ren.clone());
                    this.group_panel.rename_draft.clone_from(&gname_ren);
                    this.set_input_value(InputId::GroupRename, gname_ren.clone(), cx);
                    this.focus_input(InputId::GroupRename, window, cx);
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
                        this.group_panel.context_menu = None;
                        this.set_default_group(&gid_def);
                        cx.notify();
                    }),
                ))
            })
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-fold",
                if is_collapsed {
                    "icons/chevron-right.svg"
                } else {
                    "icons/chevron-down.svg"
                },
                if is_collapsed { "展开" } else { "折叠" },
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_panel.context_menu = None;
                    if !this.collapsed_group_ids.remove(&gid_fold) {
                        this.collapsed_group_ids.insert(gid_fold.clone());
                    }
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-up",
                "icons/arrow-up.svg",
                "上移",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_panel.context_menu = None;
                    this.reorder_group_sibling(&gid_up, true);
                    cx.notify();
                }),
            ))
            .child(Self::conn_ctx_menu_btn(
                "grp-ctx-down",
                "icons/arrow-down.svg",
                "下移",
                false,
                cx.listener(move |this, _, _, cx| {
                    this.group_panel.context_menu = None;
                    this.reorder_group_sibling(&gid_down, false);
                    cx.notify();
                }),
            ))
            .when(!is_default, |d| {
                d.child(div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle()))
                    .child(Self::conn_ctx_menu_btn(
                        "grp-ctx-del",
                        "icons/trash.svg",
                        "删除分组",
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.group_panel.context_menu = None;
                            let parent_of_deleted = this
                                .groups
                                .iter()
                                .find(|g| g.id == gid_remove)
                                .and_then(|g| g.parent_id.clone());
                            let child_updates: Vec<Group> = this
                                .groups
                                .iter()
                                .filter(|g| g.parent_id.as_deref() == Some(gid_remove.as_str()))
                                .cloned()
                                .map(|mut g| {
                                    g.parent_id.clone_from(&parent_of_deleted);
                                    g
                                })
                                .collect();
                            for child in &child_updates {
                                let _ = this.backend.save_group(child);
                            }
                            let conn_updates: Vec<Connection> = this
                                .connections
                                .iter()
                                .filter(|c| c.group.as_deref() == Some(gid_remove.as_str()))
                                .cloned()
                                .map(|mut c| {
                                    c.group = None;
                                    c
                                })
                                .collect();
                            for conn in &conn_updates {
                                let _ = this.backend.save_connection(conn);
                            }
                            if this.backend.delete_group(&gid_remove).is_ok() {
                                this.groups = this.backend.list_groups();
                                this.connections = this.backend.list_connections();
                                this.group_panel.filter = GroupFilter::All;
                                "已删除分组".clone_into(&mut this.status_line);
                            }
                            cx.notify();
                        }),
                    ))
            });

        crate::ui::context_menu(
            "grp-ctx-backdrop",
            menu.pos,
            card,
            cx.listener(|this, _, _, cx| {
                this.group_panel.context_menu = None;
                cx.notify();
            }),
        )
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

#[cfg(test)]
mod tests {
    use super::{group_path_label, group_subtree_ids};
    use lc_protocol::Group;

    fn mk_group(id: &str, name: &str, parent_id: Option<&str>) -> Group {
        Group {
            id: id.to_owned(),
            name: name.to_owned(),
            order: 0,
            is_default: false,
            parent_id: parent_id.map(str::to_owned),
        }
    }

    #[test]
    fn computes_group_subtree_and_path_safely() {
        let groups = vec![
            mk_group("root", "生产", None),
            mk_group("child", "华东", Some("root")),
            mk_group("leaf", "Web", Some("child")),
            mk_group("other", "测试", None),
        ];
        let sub = group_subtree_ids(&groups, "root");
        assert!(sub.contains("root"));
        assert!(sub.contains("child"));
        assert!(sub.contains("leaf"));
        assert!(!sub.contains("other"));
        assert_eq!(group_path_label(&groups, "leaf"), "生产 / 华东 / Web");
    }
}
