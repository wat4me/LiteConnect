use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, bg_hover, bg_primary, bg_tertiary, border_color, border_subtle, danger, icon_muted,
    text_primary, text_secondary,
};
use crate::ui::metrics;
use crate::ui::spx;
use crate::ui::{icon_btn, pill_btn};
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
    pub(crate) fn render_snippets_drawer(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(spx(8.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(
                        svg()
                            .path("icons/snippets.svg")
                            .size(spx(14.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(spx(metrics::BODY))
                            .text_color(text_primary())
                            .child("命令片段"),
                    ),
            )
            .child(
                icon_btn(
                    "snippet-toggle-add",
                    "icons/plus.svg",
                    22.0,
                    13.0,
                    self.snippet_add_open,
                    icon_muted(),
                )
                .tooltip(crate::ui::make_tooltip("新建命令片段"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.snippet_add_open = !this.snippet_add_open;
                    if this.snippet_add_open {
                        this.focus_input(InputId::SnippetName, window, cx);
                    } else {
                        this.blur_inputs(window, cx);
                    }
                    cx.notify();
                })),
            );

        let add_card = if self.snippet_add_open {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .my(spx(8.0))
                    .p(spx(9.0))
                    .rounded(spx(8.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_color())
                    .child(crate::ui::form_field(
                        "名称",
                        self.input_view(InputId::SnippetName),
                    ))
                    .child(crate::ui::form_field(
                        "命令",
                        self.input_view(InputId::SnippetCmd),
                    ))
                    .child(div().flex().justify_end().child(
                        pill_btn("snippet-save-btn", "保存", true).on_click(cx.listener(
                            |this, _, window, cx| {
                                this.submit_new_snippet();
                                if !this.snippet_add_open {
                                    this.set_input_value(InputId::SnippetName, "", cx);
                                    this.set_input_value(InputId::SnippetCmd, "", cx);
                                    this.blur_inputs(window, cx);
                                }
                                cx.notify();
                            },
                        )),
                    ))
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
            .pt(spx(8.0))
            .gap(spx(6.0))
            .overflow_y_scroll();

        if self.snippets.is_empty() {
            list = list.child(crate::ui::empty_state(
                "icons/snippets.svg",
                "暂无命令片段",
                "点击右上角的「+」保存常用命令。",
            ));
        } else {
            for (i, snip) in self.snippets.iter().enumerate() {
                let cmd_send = snip.command.clone();
                let id_del = snip.id.clone();
                list = list.child(
                    div()
                        .id(("snip-card", i))
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .p(spx(9.0))
                        .rounded(spx(7.0))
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
                                        .text_size(spx(metrics::BODY))
                                        .text_color(text_primary())
                                        .child(snip.name.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(spx(4.0))
                                        .child(
                                            pill_btn(("snip-run", i), "发送", true)
                                                .px(spx(7.0))
                                                .py(px(2.0))
                                                .rounded(spx(4.0))
                                                .text_size(spx(10.5))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let payload = format!("{cmd_send}\n");
                                                    this.send_bytes_to_focused_terminal(
                                                        Bytes::from(payload.into_bytes()),
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id(("snip-del", i))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(spx(20.0))
                                                .rounded(spx(4.0))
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
                                                        .size(spx(11.0))
                                                        .text_color(danger()),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .font_family(metrics::mono_font())
                                .text_size(spx(11.0))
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
