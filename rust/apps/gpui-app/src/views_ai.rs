use crate::app::{ActiveInputField, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_primary, bg_secondary,
    bg_tertiary, border_color, border_subtle, danger, icon_muted, success, text_primary,
    text_secondary,
};
use gpui::{Context, SharedString, div, prelude::*, px, rgb, svg};
use lc_ai::{AiProtocol, AiRole, AiUsage};

#[derive(Debug, Clone)]
pub struct AiChatBubble {
    pub role: AiRole,
    pub content: String,
    pub reasoning: String,
    pub usage: Option<AiUsage>,
    pub streaming: bool,
}

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                            .path("icons/ai.svg")
                            .size(px(14.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .child("AI 助手"),
                    )
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(bg_tertiary())
                            .text_size(px(10.0))
                            .text_color(text_secondary())
                            .child(self.ai_profile.model.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("ai-clear-chat")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_messages.clear();
                                this.persist_ai_history();
                                cx.notify();
                            }))
                            .child("清空"),
                    )
                    .child(
                        div()
                            .id("ai-toggle-cfg")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .when(self.ai_show_config, |d| d.bg(bg_active_pill()))
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_show_config = !this.ai_show_config;
                                cx.notify();
                            }))
                            .child(svg().path("icons/settings.svg").size(px(13.0)).text_color(
                                if self.ai_show_config {
                                    accent()
                                } else {
                                    icon_muted()
                                },
                            )),
                    ),
            );

        let config_card = if self.ai_show_config {
            Some(self.render_ai_config_panel(cx).into_any_element())
        } else {
            None
        };

        let mut msg_list = div()
            .id("ai-messages-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .py(px(8.0))
            .gap(px(8.0))
            .overflow_y_scroll();

        if self.ai_messages.is_empty() {
            msg_list = msg_list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(24.0))
                    .px(px(6.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(text_primary())
                            .child("开始 AI 对话"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_secondary())
                            .child("点击右上角设置配置模型接口与密钥后，即可在当前终端旁实时提问与排查问题。"),
                    ),
            );
        } else {
            for msg in &self.ai_messages {
                let is_user = msg.role == AiRole::User;
                let mut bubble = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .p(px(9.0))
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(if is_user {
                        border_color()
                    } else {
                        border_subtle()
                    })
                    .bg(if is_user { bg_tertiary() } else { bg_primary() });

                bubble = bubble.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if is_user { accent() } else { success() })
                                .child(if is_user { "你" } else { "AI" }),
                        )
                        .when_some(msg.usage.as_ref().and_then(|u| u.total_tokens), |d, tot| {
                            d.child(
                                div()
                                    .font_family("Cascadia Mono")
                                    .text_size(px(10.0))
                                    .text_color(text_secondary())
                                    .child(format!("{tot} tokens")),
                            )
                        }),
                );

                if !msg.reasoning.is_empty() {
                    bubble = bubble.child(
                        div()
                            .p(px(6.0))
                            .rounded(px(5.0))
                            .bg(bg_secondary())
                            .border_l_2()
                            .border_color(accent())
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child(msg.reasoning.clone()),
                    );
                }

                let body_text = if msg.content.is_empty() && msg.streaming {
                    "正在思考…".to_owned()
                } else {
                    msg.content.clone()
                };
                bubble = bubble.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(text_primary())
                        .child(body_text),
                );
                msg_list = msg_list.child(bubble);
            }
        }

        let focused = self.active_field == ActiveInputField::AiPrompt;
        let prompt_display = if self.ai_prompt.is_empty() {
            if focused {
                "|".to_owned()
            } else {
                "输入问题，回车发送…".to_owned()
            }
        } else if focused {
            format!("{}|", self.ai_prompt)
        } else {
            self.ai_prompt.clone()
        };
        let is_streaming = self.ai_active_request_id.is_some();

        let composer = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("ai-prompt-input")
                    .flex_1()
                    .min_h(px(34.0))
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .cursor_text()
                    .text_size(px(12.0))
                    .text_color(if self.ai_prompt.is_empty() && !focused {
                        text_secondary()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::AiPrompt;
                        cx.notify();
                    }))
                    .child(prompt_display),
            )
            .child(
                div()
                    .id("ai-send-or-stop")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded(px(7.0))
                    .bg(if is_streaming {
                        rgb(0x0046_2929)
                    } else {
                        accent()
                    })
                    .hover(|s| {
                        s.bg(if is_streaming {
                            rgb(0x005c_3232)
                        } else {
                            accent_hover()
                        })
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(req_id) = this.ai_active_request_id.take() {
                            this.backend.abort_ai_stream(&req_id);
                            if let Some(last) = this.ai_messages.last_mut() {
                                last.streaming = false;
                            }
                            this.persist_ai_history();
                        } else {
                            this.submit_ai_prompt();
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if is_streaming {
                                "icons/stop.svg"
                            } else {
                                "icons/send.svg"
                            })
                            .size(px(14.0))
                            .text_color(if is_streaming {
                                danger()
                            } else {
                                accent_text()
                            }),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .children(config_card)
            .child(msg_list)
            .child(composer)
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_config_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let masked_key = "•".repeat(self.ai_profile.api_key.chars().count().min(20));
        let mut proto_row = div().flex().gap(px(4.0));
        for (proto, label) in [
            (AiProtocol::OpenAiChat, "OpenAI"),
            (AiProtocol::OpenAiResponses, "Responses"),
            (AiProtocol::Anthropic, "Claude"),
        ] {
            let active = self.ai_profile.protocol == proto;
            proto_row = proto_row.child(
                div()
                    .id(SharedString::from(format!("ai-proto-{label}")))
                    .px(px(7.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .bg(if active { accent() } else { bg_tertiary() })
                    .text_size(px(10.5))
                    .text_color(if active {
                        accent_text()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_profile.protocol = proto;
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut model_chips = div().flex().flex_wrap().gap(px(4.0));
        for (i, m) in self.ai_discovered_models.iter().enumerate() {
            let model_id = m.clone();
            let active = self.ai_profile.model == *m;
            model_chips = model_chips.child(
                div()
                    .id(("ai-model-chip", i))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .bg(if active { accent() } else { bg_tertiary() })
                    .cursor_pointer()
                    .text_size(px(10.0))
                    .text_color(if active {
                        accent_text()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_profile.model.clone_from(&model_id);
                        cx.notify();
                    }))
                    .child(m.clone()),
            );
        }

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
            .child(proto_row)
            .child(self.render_inline_field(
                "地址",
                &self.ai_profile.base_url,
                "https://api.openai.com/v1",
                ActiveInputField::AiBaseUrl,
                cx,
            ))
            .child(self.render_inline_field(
                "模型",
                &self.ai_profile.model,
                "gpt-4o-mini / claude-sonnet-4-6",
                ActiveInputField::AiModel,
                cx,
            ))
            .child(self.render_inline_field(
                "密钥",
                &masked_key,
                "本地加密保存 (支持 Ctrl+V)",
                ActiveInputField::AiApiKey,
                cx,
            ))
            .when(!self.ai_discovered_models.is_empty(), |d| {
                d.child(model_chips)
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(2.0))
                    .child(
                        div()
                            .flex()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .id("ai-fetch-models")
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(5.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        "正在拉取模型列表…".clone_into(&mut this.status_line);
                                        this.backend.discover_ai_models(this.ai_profile.clone());
                                        cx.notify();
                                    }))
                                    .child("拉取模型"),
                            )
                            .child(
                                div()
                                    .id("ai-test-provider")
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(5.0))
                                    .bg(bg_tertiary())
                                    .hover(|s| s.bg(bg_active_pill()))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        "正在测试接口连通性…".clone_into(&mut this.status_line);
                                        this.backend.test_ai_profile(this.ai_profile.clone());
                                        cx.notify();
                                    }))
                                    .child("测试接口"),
                            ),
                    )
                    .child(
                        div()
                            .id("ai-save-cfg")
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(5.0))
                            .bg(accent())
                            .hover(|s| s.bg(accent_hover()))
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .text_color(accent_text())
                            .on_click(cx.listener(|this, _, _, cx| {
                                match this.backend.save_ai_profile(&this.ai_profile) {
                                    Ok(()) => {
                                        this.ai_show_config = false;
                                        this.active_field = ActiveInputField::AiPrompt;
                                        "AI 配置已保存".clone_into(&mut this.status_line);
                                    }
                                    Err(err) => {
                                        this.status_line = format!("保存配置失败: {err}");
                                    }
                                }
                                cx.notify();
                            }))
                            .child("保存"),
                    ),
            )
    }

    pub(crate) fn render_inline_field(
        &self,
        label: &str,
        value: &str,
        placeholder: &str,
        field: ActiveInputField,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = self.active_field == field;
        let display = if value.is_empty() {
            if focused {
                "|".to_owned()
            } else {
                placeholder.to_owned()
            }
        } else if focused {
            format!("{value}|")
        } else {
            value.to_owned()
        };

        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .w(px(36.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("inline-f-{field:?}")))
                    .flex_1()
                    .h(px(26.0))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .rounded(px(5.0))
                    .bg(bg_secondary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .cursor_text()
                    .text_size(px(11.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(if value.is_empty() && !focused {
                        text_secondary()
                    } else {
                        text_primary()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_field = field;
                        cx.notify();
                    }))
                    .child(display),
            )
    }
}
