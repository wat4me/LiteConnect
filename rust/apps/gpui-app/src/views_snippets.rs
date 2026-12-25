use crate::app::{ActiveInputField, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_primary, bg_tertiary,
    border_color, border_subtle, danger, icon_muted, text_primary, text_secondary,
};
use bytes::Bytes;
use gpui::{Context, div, prelude::*, px, rgb, svg};

#[derive(Debug, Clone)]
pub struct SnippetEntry {
    pub id: String,
    pub name: String,
    pub command: String,
}

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_snippets_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(8.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg()
                            .path("icons/snippets.svg")
                            .size(px(14.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .child("命令片段"),
                    ),
            )
            .child(
                div()
                    .id("snippet-toggle-add")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(self.snippet_add_open, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.snippet_add_open = !this.snippet_add_open;
                        this.active_field = if this.snippet_add_open {
                            ActiveInputField::SnippetName
                        } else {
                            ActiveInputField::None
                        };
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(px(13.0))
                            .text_color(icon_muted()),
                    ),
            );

        let add_card = if self.snippet_add_open {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .my(px(8.0))
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .child(self.render_inline_field(
                        "名称",
                        &self.snippet_name_draft,
                        "如 查看磁盘",
                        ActiveInputField::SnippetName,
                        cx,
                    ))
                    .child(self.render_inline_field(
                        "命令",
                        &self.snippet_cmd_draft,
                        "如 df -h",
                        ActiveInputField::SnippetCmd,
                        cx,
                    ))
                    .child(
                        div().flex().justify_end().child(
                            div()
                                .id("snippet-save-btn")
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(accent())
                                .hover(|s| s.bg(accent_hover()))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(accent_text())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.submit_new_snippet();
                                    cx.notify();
                                }))
                                .child("保存"),
                        ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let mut list = div()
            .id("snippets-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .pt(px(8.0))
            .gap(px(6.0))
            .overflow_y_scroll();

        if self.snippets.is_empty() {
            list = list.child(
                div()
                    .pt(px(20.0))
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("暂无常用命令片段，点击右上角 + 添加，点击片段即可发送到当前终端。"),
            );
        } else {
            for (i, snip) in self.snippets.iter().enumerate() {
                let cmd_send = snip.command.clone();
                let id_del = snip.id.clone();
                list = list.child(
                    div()
                        .id(("snip-card", i))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .p(px(9.0))
                        .rounded(px(7.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .text_color(text_primary())
                                        .child(snip.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .id(("snip-run", i))
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(accent())
                                                .hover(|s| s.bg(accent_hover()))
                                                .cursor_pointer()
                                                .text_size(px(10.5))
                                                .text_color(accent_text())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let payload = format!("{cmd_send}\n");
                                                    this.send_bytes_to_focused_terminal(
                                                        Bytes::from(payload.into_bytes()),
                                                    );
                                                    cx.notify();
                                                }))
                                                .child("发送"),
                                        )
                                        .child(
                                            div()
                                                .id(("snip-del", i))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(20.0))
                                                .rounded(px(4.0))
                                                .bg(bg_tertiary())
                                                .hover(|s| s.bg(rgb(0x0046_2929)))
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.snippets.retain(|s| s.id != id_del);
                                                    this.persist_snippets();
                                                    cx.notify();
                                                }))
                                                .child(
                                                    svg()
                                                        .path("icons/trash.svg")
                                                        .size(px(11.0))
                                                        .text_color(danger()),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .font_family("Cascadia Mono")
                                .text_size(px(11.0))
                                .text_color(text_secondary())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(snip.command.clone()),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .children(add_card)
            .child(list)
    }
}
