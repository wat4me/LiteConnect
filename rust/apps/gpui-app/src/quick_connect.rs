use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::*;
use crate::ui::metrics;
use crate::views_connections::{conn_matches_query, conn_tag_label};
use gpui::{Context, MouseButton, Pixels, ScrollHandle, Window, div, prelude::*, px, svg};
use lc_protocol::SessionId;
use std::cmp::Reverse;

pub(crate) struct QuickConnect {
    anchor: Pixels,
    snippet_target: Option<SessionId>,
    query: String,
    selected: usize,
    scroll: ScrollHandle,
}

impl QuickConnect {
    pub fn search(&mut self, text: &str) {
        self.query = text.trim().to_ascii_lowercase();
        self.selected = 0;
        self.scroll.scroll_to_top_of_item(0);
    }

    fn results(&self, app: &LiteConnectGpuiApp) -> Vec<(String, String, String)> {
        if self.snippet_target.is_some() {
            return app
                .snippets
                .iter()
                .filter(|s| {
                    s.name.to_ascii_lowercase().contains(&self.query)
                        || s.command.to_ascii_lowercase().contains(&self.query)
                })
                .map(|s| (s.id.clone(), s.name.clone(), s.command.clone()))
                .collect();
        }
        let mut rows: Vec<_> = app
            .connections
            .iter()
            .filter(|c| {
                conn_matches_query(c, &self.query)
                    || c.color_tag.as_deref().is_some_and(|tag| {
                        tag.contains(&self.query) || conn_tag_label(tag).contains(&self.query)
                    })
            })
            .collect();
        rows.sort_by_key(|c| Reverse(c.last_connected_at));
        rows.into_iter()
            .map(|c| {
                let p = &c.profile;
                (
                    p.id.clone(),
                    p.name.clone(),
                    format!("{}@{}:{}", p.username, p.host, p.port),
                )
            })
            .collect()
    }
}

impl LiteConnectGpuiApp {
    pub(crate) fn open_quick_connect(
        &mut self,
        anchor: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_connect = Some(QuickConnect {
            anchor,
            snippet_target: None,
            query: String::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
        });
        self.set_input_value(InputId::QuickConnect, "", cx);
        self.focus_input(InputId::QuickConnect, window, cx);
        cx.notify();
    }

    pub(crate) fn open_snippet_picker(
        &mut self,
        sid: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_connect = Some(QuickConnect {
            anchor: window.viewport_size().width * 0.5 - px(168.0),
            snippet_target: Some(sid),
            query: String::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
        });
        self.set_input_value(InputId::SnippetSearch, "", cx);
        self.focus_input(InputId::SnippetSearch, window, cx);
        cx.notify();
    }

    fn close_quick_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick_connect = None;
        self.blur_inputs(window, cx);
        cx.notify();
    }

    fn connect_picked(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .quick_connect
            .as_ref()
            .and_then(|p| p.snippet_target.clone());
        self.close_quick_connect(window, cx);
        if let Some(sid) = target {
            if self.can_send_snippet(&sid) {
                if let Some(snip) = self.snippets.iter().find(|s| s.id == id) {
                    self.send_bytes_to_focused_terminal(bytes::Bytes::from(format!(
                        "{}\n",
                        snip.command
                    )));
                }
            } else {
                self.status_line = "终端已切换或启用同步输入，未发送命令".to_owned();
            }
            return;
        }
        self.status_line = "正在建立 SSH 连接…".to_owned();
        self.backend.connect_saved(id, 120, 36);
    }

    pub(crate) fn quick_connect_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &self.quick_connect else {
            return;
        };
        if key == "escape" {
            self.close_quick_connect(window, cx);
            return;
        }
        if !matches!(key, "up" | "down" | "enter") {
            return;
        }
        let rows = picker.results(self);
        let len = rows.len();
        if len == 0 {
            return;
        }
        if key == "enter" {
            if let Some(row) = rows.get(picker.selected) {
                self.connect_picked(row.0.clone(), window, cx);
            }
            return;
        }
        let Some(picker) = &mut self.quick_connect else {
            return;
        };
        picker.selected = next_row(picker.selected, len, key == "down");
        picker.scroll.scroll_to_item(picker.selected);
        cx.notify();
    }

    pub(crate) fn render_quick_connect(
        &self,
        picker: &QuickConnect,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let viewport = window.viewport_size();
        let width = px(368.0).min(viewport.width - px(16.0));
        let left = (picker.anchor - px(16.0))
            .min(viewport.width - width - px(8.0))
            .max(px(8.0));
        let rows = picker.results(self);
        let snippets = picker.snippet_target.is_some();
        let heading = if snippets {
            "命令片段 · 点击或回车发送到当前终端".to_owned()
        } else if picker.query.is_empty() {
            "已保存的连接 · 最近使用优先".to_owned()
        } else {
            format!("搜索结果 · {}", rows.len())
        };
        let mut list = div()
            .id("quick-connect-results")
            .flex()
            .flex_col()
            .gap(px(3.0))
            .max_h(px(342.0).min((viewport.height - px(140.0)).max(px(48.0))))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll);
        if rows.is_empty() {
            list = list.child(
                div()
                    .p(px(14.0))
                    .text_color(text_secondary())
                    .child(if snippets {
                        "没有匹配的命令片段"
                    } else if self.connections.is_empty() {
                        "暂无已保存的连接，请先在首页新建连接"
                    } else {
                        "没有匹配的连接"
                    }),
            );
        }
        for (index, (id, title, subtitle)) in rows.into_iter().enumerate() {
            list = list.child(
                div()
                    .id(("quick-connect-row", index))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .flex_shrink_0()
                    .h(px(50.0))
                    .px(px(10.0))
                    .rounded(px(metrics::RADIUS))
                    .cursor_pointer()
                    .when(index == picker.selected, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.connect_picked(id.clone(), window, cx)
                    }))
                    .child(
                        svg()
                            .path(if snippets {
                                "icons/snippets.svg"
                            } else {
                                "icons/terminal.svg"
                            })
                            .size(px(15.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .gap(px(2.0))
                            .child(div().truncate().text_size(px(13.0)).child(title))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(text_secondary())
                                    .text_size(px(metrics::CAPTION))
                                    .child(subtitle),
                            ),
                    ),
            );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_quick_connect(window, cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(39.0))
                    .left(left)
                    .w(width)
                    .p(px(10.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_subtle())
                    .rounded(px(metrics::PANEL_RADIUS))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(self.input_view(if snippets {
                        InputId::SnippetSearch
                    } else {
                        InputId::QuickConnect
                    }))
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(9.0))
                            .text_size(px(metrics::CAPTION))
                            .text_color(text_secondary())
                            .child(heading),
                    )
                    .child(list),
            )
    }
}

fn next_row(index: usize, len: usize, down: bool) -> usize {
    if down {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_connect_navigation_wraps() {
        assert_eq!(next_row(0, 4, false), 3);
        assert_eq!(next_row(3, 4, true), 0);
        assert_eq!(next_row(0, 1, false), 0);
    }
}
