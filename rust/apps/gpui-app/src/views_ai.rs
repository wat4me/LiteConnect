use crate::app::{ActiveInputField, LiteConnectGpuiApp};
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_primary, bg_secondary,
    bg_tertiary, border_color, border_subtle, danger, icon_muted, success, text_primary,
    text_secondary,
};
use crate::ui::{badge_pill, icon_btn, pill_btn, text_input_display};
use bytes::Bytes;
use gpui::{
    ClipboardItem, Context, Div, ElementId, SharedString, Stateful, div, prelude::*, px, rgb, svg,
};
use lc_ai::{AiProtocol, AiRole, AiUsage};

#[derive(Debug, Clone)]
pub struct AiChatBubble {
    pub role: AiRole,
    pub content: String,
    pub reasoning: String,
    pub usage: Option<AiUsage>,
    pub streaming: bool,
    pub reasoning_expanded: bool,
}

#[derive(Debug, Clone)]
pub struct AiThreadSummary {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Text(String),
    Code { lang: String, code: String },
}

const QUICK_PROMPTS: &[&str] = &[
    "排查当前服务器磁盘占用和大文件",
    "查看 CPU、内存负载和 Top 进程",
    "检查最近的系统错误日志",
    "查看当前监听端口与网络连接",
];

fn parse_fence_open(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let after_ticks = trimmed.trim_start_matches('`');
    let ticks = trimmed.len().saturating_sub(after_ticks.len());
    if ticks < 3 {
        return None;
    }
    let rest = after_ticks.trim();
    if rest.contains('`') {
        return None;
    }
    let lang = rest.split_whitespace().next().unwrap_or("").to_owned();
    Some((ticks, lang))
}

fn is_fence_close(line: &str, open_ticks: usize) -> bool {
    let trimmed = line.trim();
    let after_ticks = trimmed.trim_start_matches('`');
    after_ticks.is_empty() && trimmed.len() >= open_ticks
}

/// Splits Markdown text into alternating prose and fenced code blocks,
/// including unclosed fences while a response is still streaming.
pub fn parse_markdown_blocks(text: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut text_lines: Vec<&str> = Vec::new();
    let mut in_code: Option<(usize, String, Vec<&str>)> = None;

    for line in text.lines() {
        if let Some((open_ticks, _, _)) = &in_code
            && is_fence_close(line, *open_ticks)
        {
            if let Some((_, lang, code_lines)) = in_code.take() {
                blocks.push(MdBlock::Code {
                    lang,
                    code: code_lines.join("\n"),
                });
            }
            continue;
        }
        if let Some((_, _, code_lines)) = &mut in_code {
            code_lines.push(line);
            continue;
        }
        if let Some((open_ticks, lang)) = parse_fence_open(line) {
            let pending = text_lines.join("\n");
            let trimmed = pending.trim();
            if !trimmed.is_empty() {
                blocks.push(MdBlock::Text(trimmed.to_owned()));
            }
            text_lines.clear();
            in_code = Some((open_ticks, lang, Vec::new()));
        } else {
            text_lines.push(line);
        }
    }

    if let Some((_, lang, code_lines)) = in_code {
        blocks.push(MdBlock::Code {
            lang,
            code: code_lines.join("\n"),
        });
    } else {
        let pending = text_lines.join("\n");
        let trimmed = pending.trim();
        if !trimmed.is_empty() {
            blocks.push(MdBlock::Text(trimmed.to_owned()));
        }
    }

    blocks
}

fn reasoning_preview(reasoning: &str) -> String {
    let first_line = reasoning
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut out = String::new();
    for (idx, ch) in first_line.chars().enumerate() {
        if idx >= 32 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn format_usage_pill(usage: &AiUsage) -> Option<String> {
    if let Some(total) = usage.total_tokens {
        Some(format!("{total} tokens"))
    } else if let (Some(inp), Some(out)) = (usage.input_tokens, usage.output_tokens) {
        Some(format!("{} tokens", inp.saturating_add(out)))
    } else {
        usage
            .output_tokens
            .or(usage.input_tokens)
            .map(|n| format!("{n} tokens"))
    }
}

fn chip_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .bg(if active { accent() } else { bg_tertiary() })
        .text_color(if active {
            accent_text()
        } else {
            text_secondary()
        })
        .child(label.into())
}

fn footer_action_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    destructive: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(5.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .hover(|s| s.bg(bg_hover()))
        .text_size(px(10.0))
        .text_color(if destructive {
            danger()
        } else {
            text_secondary()
        })
        .child(label.into())
}

impl LiteConnectGpuiApp {
    pub(crate) fn render_ai_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let header = self.render_ai_header(cx);
        let threads_card = self
            .ai_show_threads
            .then(|| self.render_ai_threads_panel(cx).into_any_element());
        let model_picker_card = self
            .ai_show_model_picker
            .then(|| self.render_ai_model_picker(cx).into_any_element());
        let config_card = self
            .ai_show_config
            .then(|| self.render_ai_config_panel(cx).into_any_element());

        let mut msg_list = div()
            .id("ai-messages-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .py(px(8.0))
            .gap(px(8.0))
            .overflow_y_scroll();

        if self.ai_messages.is_empty() {
            msg_list = msg_list.child(Self::render_ai_empty_state(cx));
        } else {
            let total = self.ai_messages.len();
            for (idx, msg) in self.ai_messages.iter().enumerate() {
                let is_last = idx + 1 == total;
                msg_list = msg_list.child(self.render_ai_message(idx, msg, is_last, cx));
            }
        }

        let composer = self.render_ai_composer(cx);

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .children(threads_card)
            .children(model_picker_card)
            .children(config_card)
            .child(msg_list)
            .child(composer)
    }

    fn render_ai_model_badge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let model_label = if self.ai_profile.model.trim().is_empty() {
            "未配置模型".to_owned()
        } else {
            self.ai_profile.model.clone()
        };
        let has_models = !self.ai_discovered_models.is_empty();

        div()
            .id("ai-model-badge")
            .flex()
            .items_center()
            .gap(px(2.0))
            .max_w(px(92.0))
            .px(px(5.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(if self.ai_show_model_picker {
                bg_active_pill()
            } else {
                bg_tertiary()
            })
            .hover(|s| s.bg(bg_hover()))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai_show_model_picker = !this.ai_show_model_picker;
                if this.ai_show_model_picker {
                    this.ai_show_threads = false;
                    this.ai_show_config = false;
                }
                cx.notify();
            }))
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(10.0))
                    .text_color(if self.ai_show_model_picker {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .child(model_label),
            )
            .when(has_models, |d| {
                d.child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .size(px(9.0))
                        .text_color(if self.ai_show_model_picker {
                            accent()
                        } else {
                            icon_muted()
                        }),
                )
            })
    }

    fn render_ai_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .pb(px(8.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .min_w_0()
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
                            .whitespace_nowrap()
                            .child("AI 助手"),
                    )
                    .child(self.render_ai_model_badge(cx)),
            )
            .child(self.render_ai_header_actions(cx))
    }

    fn render_ai_header_actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .id("ai-new-thread")
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .text_size(px(10.5))
                    .text_color(text_secondary())
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.new_ai_thread();
                        this.ai_show_threads = false;
                        this.ai_confirm_exec_key = None;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(px(11.0))
                            .text_color(icon_muted()),
                    )
                    .child("新对话"),
            )
            .child(
                div()
                    .id("ai-toggle-threads")
                    .px(px(5.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(self.ai_show_threads, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .text_size(px(10.5))
                    .text_color(if self.ai_show_threads {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .whitespace_nowrap()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_show_threads = !this.ai_show_threads;
                        if this.ai_show_threads {
                            this.ai_show_config = false;
                            this.ai_show_model_picker = false;
                        }
                        cx.notify();
                    }))
                    .child("历史"),
            )
            .child(
                icon_btn(
                    "ai-toggle-cfg",
                    "icons/settings.svg",
                    22.0,
                    12.5,
                    self.ai_show_config,
                    if self.ai_show_config {
                        accent()
                    } else {
                        icon_muted()
                    },
                )
                .tooltip(crate::ui::make_tooltip("AI 模型设置"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai_show_config = !this.ai_show_config;
                    if this.ai_show_config {
                        this.ai_show_threads = false;
                        this.ai_show_model_picker = false;
                    }
                    cx.notify();
                })),
            )
            .child(
                icon_btn(
                    "ai-clear-chat",
                    "icons/trash.svg",
                    22.0,
                    12.5,
                    false,
                    icon_muted(),
                )
                .tooltip(crate::ui::make_tooltip("清空当前对话"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai_messages.clear();
                    this.ai_confirm_exec_key = None;
                    this.persist_ai_history();
                    "已清空当前对话".clone_into(&mut this.status_line);
                    cx.notify();
                })),
            )
    }

    fn render_ai_thread_row(
        &self,
        idx: usize,
        thread: &AiThreadSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_active = thread.id == self.ai_active_thread_id;
        let switch_id = thread.id.clone();
        let delete_id = thread.id.clone();
        let title = if thread.title.trim().is_empty() {
            "未命名对话".to_owned()
        } else {
            thread.title.clone()
        };

        div()
            .id(("ai-thread-row", idx))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .px(px(7.0))
            .py(px(5.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .bg(if is_active {
                bg_active_pill()
            } else {
                bg_secondary()
            })
            .border_1()
            .border_color(if is_active { accent() } else { border_subtle() })
            .hover(|s| s.bg(bg_hover()))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_ai_thread(switch_id.clone());
                this.ai_show_threads = false;
                this.ai_confirm_exec_key = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.0))
                    .text_color(if is_active {
                        text_primary()
                    } else {
                        text_secondary()
                    })
                    .child(title),
            )
            .child(
                div()
                    .id(("ai-thread-del", idx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_tertiary()))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_ai_thread(&delete_id);
                        this.ai_confirm_exec_key = None;
                        cx.notify();
                    }))
                    .child("×"),
            )
    }

    fn render_ai_threads_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rows = div()
            .id("ai-threads-list")
            .flex()
            .flex_col()
            .gap(px(3.0))
            .max_h(px(180.0))
            .overflow_y_scroll();

        if self.ai_threads.is_empty() {
            rows = rows.child(
                div()
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child("暂无历史对话"),
            );
        } else {
            for (idx, thread) in self.ai_threads.iter().enumerate() {
                rows = rows.child(self.render_ai_thread_row(idx, thread, cx));
            }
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child("历史对话"),
                    )
                    .child(
                        pill_btn("ai-threads-new-btn", "+ 新建对话", false)
                            .px(px(6.0))
                            .py(px(2.0))
                            .text_size(px(10.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_ai_thread();
                                this.ai_show_threads = false;
                                this.ai_confirm_exec_key = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(rows)
    }

    fn render_ai_model_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let body = if self.ai_discovered_models.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.0))
                        .text_color(text_secondary())
                        .child("暂无模型列表，请点击「设置 → 拉取模型」获取"),
                )
                .child(
                    pill_btn("ai-picker-open-cfg", "打开设置", false)
                        .px(px(6.0))
                        .py(px(2.0))
                        .text_size(px(10.5))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai_show_model_picker = false;
                            this.ai_show_config = true;
                            cx.notify();
                        })),
                )
        } else {
            let mut chips = div().flex().flex_wrap().gap(px(4.0));
            for (idx, model) in self.ai_discovered_models.iter().enumerate() {
                let model_id = model.clone();
                let active = self.ai_profile.model == *model;
                chips = chips.child(
                    chip_pill(("ai-quick-model", idx), model.clone(), active)
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .text_size(px(10.5))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ai_profile.model.clone_from(&model_id);
                            this.ai_show_model_picker = false;
                            match this.backend.save_ai_profile(&this.ai_profile) {
                                Ok(()) => {
                                    this.status_line = format!("已切换模型：{model_id}");
                                }
                                Err(err) => {
                                    this.status_line = format!("保存模型失败: {err}");
                                }
                            }
                            cx.notify();
                        })),
                );
            }
            chips
        };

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
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .child("快速切换模型"),
                    )
                    .child(
                        pill_btn("ai-picker-refresh-models", "拉取模型", false)
                            .px(px(6.0))
                            .py(px(2.0))
                            .text_size(px(10.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                "正在拉取模型列表…".clone_into(&mut this.status_line);
                                this.backend.discover_ai_models(this.ai_profile.clone());
                                cx.notify();
                            })),
                    ),
            )
            .child(body)
    }

    fn render_ai_empty_state(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut chips = div().flex().flex_col().gap(px(6.0)).pt(px(6.0));
        for (idx, &prompt) in QUICK_PROMPTS.iter().enumerate() {
            chips = chips.child(
                div()
                    .id(("ai-quick-prompt", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_subtle())
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()).border_color(accent()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_quick_ai_prompt(prompt);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(text_primary())
                            .child(prompt),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(px(11.0))
                            .text_color(icon_muted()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(18.0))
            .px(px(4.0))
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
                    .child("可在当前终端旁实时提问、排查故障或生成运维命令，点击下方示例即可快速开始。"),
            )
            .child(chips)
    }

    fn render_ai_message(
        &self,
        idx: usize,
        msg: &AiChatBubble,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_user = msg.role == AiRole::User;
        let mut bubble = div()
            .flex()
            .flex_col()
            .gap(px(5.0))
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
                .when(msg.streaming, |d| {
                    d.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(text_secondary())
                            .child("生成中…"),
                    )
                }),
        );

        if !msg.reasoning.is_empty() {
            bubble = bubble.child(Self::render_ai_reasoning(idx, msg, cx));
        }

        if msg.content.is_empty() && msg.streaming {
            bubble = bubble.child(
                div()
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("正在思考…"),
            );
        } else if is_user {
            bubble = bubble.child(
                div()
                    .text_size(px(12.0))
                    .text_color(text_primary())
                    .child(msg.content.clone()),
            );
        } else {
            let blocks = parse_markdown_blocks(&msg.content);
            if blocks.is_empty() {
                bubble = bubble.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(text_primary())
                        .child(msg.content.clone()),
                );
            } else {
                for (block_idx, block) in blocks.into_iter().enumerate() {
                    match block {
                        MdBlock::Text(text) => {
                            bubble = bubble.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .child(text),
                            );
                        }
                        MdBlock::Code { lang, code } => {
                            bubble = bubble
                                .child(self.render_ai_code_block(idx, block_idx, &lang, &code, cx));
                        }
                    }
                }
            }
        }

        if !msg.streaming {
            bubble = bubble.child(self.render_ai_message_footer(idx, msg, is_last, cx));
        }

        bubble
    }

    fn render_ai_reasoning(
        idx: usize,
        msg: &AiChatBubble,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let expanded = msg.reasoning_expanded || msg.streaming;
        let snippet = if expanded {
            String::new()
        } else {
            reasoning_preview(&msg.reasoning)
        };
        let reasoning_body = msg.reasoning.clone();

        div()
            .flex()
            .flex_col()
            .rounded(px(5.0))
            .bg(bg_secondary())
            .border_l_2()
            .border_color(accent())
            .child(
                div()
                    .id(("ai-reasoning-toggle", idx))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = this.ai_messages.get_mut(idx) {
                            m.reasoning_expanded = !m.reasoning_expanded;
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path(if expanded {
                                "icons/chevron-down.svg"
                            } else {
                                "icons/chevron-right.svg"
                            })
                            .size(px(10.0))
                            .text_color(accent()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(accent())
                            .whitespace_nowrap()
                            .child(if expanded {
                                "思考过程 · 收起"
                            } else {
                                "思考过程 · 展开"
                            }),
                    )
                    .when(!expanded && !snippet.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(10.5))
                                .text_color(text_secondary())
                                .child(snippet),
                        )
                    }),
            )
            .when(expanded, |d| {
                d.child(
                    div()
                        .px(px(6.0))
                        .pb(px(6.0))
                        .pt(px(2.0))
                        .text_size(px(11.0))
                        .text_color(text_secondary())
                        .child(reasoning_body),
                )
            })
    }

    fn render_ai_code_actions(
        &self,
        msg_idx: usize,
        block_idx: usize,
        code: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let block_key = format!("{msg_idx}:{block_idx}");
        let confirming = self.ai_confirm_exec_key.as_deref() == Some(block_key.as_str());
        let code_copy = code.to_owned();
        let code_insert = code.to_owned();
        let code_exec = code.to_owned();

        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "ai-cb-copy-{msg_idx}-{block_idx}"
                    )))
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(bg_primary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(px(10.0))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(code_copy.clone()));
                        this.ai_confirm_exec_key = None;
                        "已复制代码块".clone_into(&mut this.status_line);
                        cx.notify();
                    }))
                    .child("复制"),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "ai-cb-insert-{msg_idx}-{block_idx}"
                    )))
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(bg_primary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(px(10.0))
                    .text_color(text_primary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let trimmed = code_insert.trim_end_matches(['\r', '\n']);
                        this.send_bytes_to_focused_terminal(Bytes::from(
                            trimmed.as_bytes().to_vec(),
                        ));
                        this.ai_confirm_exec_key = None;
                        "已填入终端".clone_into(&mut this.status_line);
                        cx.notify();
                    }))
                    .child("填入"),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "ai-cb-exec-{msg_idx}-{block_idx}"
                    )))
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(if confirming { danger() } else { accent() })
                    .hover(move |s| s.bg(if confirming { danger() } else { accent_hover() }))
                    .cursor_pointer()
                    .text_size(px(10.0))
                    .text_color(accent_text())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.ai_confirm_exec_key.as_deref() == Some(block_key.as_str()) {
                            let trimmed = code_exec.trim_end_matches(['\r', '\n']);
                            let payload = format!("{trimmed}\n");
                            this.send_bytes_to_focused_terminal(Bytes::from(payload.into_bytes()));
                            this.ai_confirm_exec_key = None;
                            "已在终端执行命令".clone_into(&mut this.status_line);
                        } else {
                            this.ai_confirm_exec_key = Some(block_key.clone());
                            "再次点击「确认执行?」将在当前终端运行该命令"
                                .clone_into(&mut this.status_line);
                        }
                        cx.notify();
                    }))
                    .child(if confirming {
                        "确认执行?"
                    } else {
                        "执行"
                    }),
            )
    }

    fn render_ai_code_block(
        &self,
        msg_idx: usize,
        block_idx: usize,
        lang: &str,
        code: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let lang_label = if lang.is_empty() {
            "代码".to_owned()
        } else {
            lang.to_owned()
        };
        let code_display = code.to_owned();

        div()
            .flex()
            .flex_col()
            .rounded(px(6.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_color())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .bg(bg_tertiary())
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .font_family("Cascadia Mono")
                            .text_size(px(10.0))
                            .text_color(text_secondary())
                            .child(lang_label),
                    )
                    .child(self.render_ai_code_actions(msg_idx, block_idx, code, cx)),
            )
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .font_family("Cascadia Mono")
                    .text_size(px(11.0))
                    .text_color(text_primary())
                    .child(code_display),
            )
    }

    fn render_ai_message_footer(
        &self,
        idx: usize,
        msg: &AiChatBubble,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let content_copy = msg.content.clone();
        let can_regenerate = is_last
            && msg.role == AiRole::Assistant
            && !msg.streaming
            && self.ai_active_request_id.is_none();
        let usage_label = msg.usage.as_ref().and_then(format_usage_pill);

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .pt(px(4.0))
            .mt(px(2.0))
            .border_t_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        footer_action_btn(("ai-msg-copy", idx), "复制", false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    content_copy.clone(),
                                ));
                                "已复制消息内容".clone_into(&mut this.status_line);
                                cx.notify();
                            }),
                        ),
                    )
                    .when(can_regenerate, |d| {
                        d.child(
                            footer_action_btn(("ai-msg-regen", idx), "重新生成", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.ai_confirm_exec_key = None;
                                    this.regenerate_last_ai_reply();
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .child(
                        footer_action_btn(("ai-msg-del", idx), "删除", true).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if idx < this.ai_messages.len() {
                                    this.ai_messages.remove(idx);
                                    this.ai_confirm_exec_key = None;
                                    this.persist_ai_history();
                                    "已删除消息".clone_into(&mut this.status_line);
                                }
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when_some(usage_label, |d, label| {
                d.child(badge_pill(label, text_secondary()).font_family("Cascadia Mono"))
            })
    }

    fn render_ai_composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focused = self.active_field == ActiveInputField::AiPrompt;
        let (prompt_display, prompt_color) =
            text_input_display(&self.ai_prompt, "输入问题，回车发送…", focused, false);
        let is_streaming = self.ai_active_request_id.is_some();

        div()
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
                    .text_color(prompt_color)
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
            )
    }

    fn render_ai_config_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut proto_row = div().flex().gap(px(4.0));
        for (proto, label) in [
            (AiProtocol::OpenAiChat, "OpenAI"),
            (AiProtocol::OpenAiResponses, "Responses"),
            (AiProtocol::Anthropic, "Claude"),
        ] {
            let active = self.ai_profile.protocol == proto;
            proto_row = proto_row.child(
                chip_pill(
                    SharedString::from(format!("ai-proto-{label}")),
                    label,
                    active,
                )
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_size(px(10.5))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.ai_profile.protocol = proto;
                    cx.notify();
                })),
            );
        }

        let mut model_chips = div().flex().flex_wrap().gap(px(4.0));
        for (i, m) in self.ai_discovered_models.iter().enumerate() {
            let model_id = m.clone();
            let active = self.ai_profile.model == *m;
            model_chips = model_chips.child(
                chip_pill(("ai-model-chip", i), m.clone(), active)
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(4.0))
                    .text_size(px(10.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_profile.model.clone_from(&model_id);
                        cx.notify();
                    })),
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
            .child(self.render_ai_api_key_field(cx))
            .when(!self.ai_discovered_models.is_empty(), |d| {
                d.child(model_chips)
            })
            .child(Self::render_ai_config_actions(cx))
    }

    fn render_ai_config_actions(cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
                        pill_btn("ai-fetch-models", "拉取模型", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                "正在拉取模型列表…".clone_into(&mut this.status_line);
                                this.backend.discover_ai_models(this.ai_profile.clone());
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        pill_btn("ai-test-provider", "测试接口", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                "正在测试接口连通性…".clone_into(&mut this.status_line);
                                this.backend.test_ai_profile(this.ai_profile.clone());
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                pill_btn("ai-save-cfg", "保存", true).on_click(cx.listener(|this, _, _, cx| {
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
                })),
            )
    }

    fn render_ai_api_key_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focused = self.active_field == ActiveInputField::AiApiKey;
        let (display, color) = text_input_display(
            &self.ai_profile.api_key,
            "本地加密保存 (支持 Ctrl+V)",
            focused,
            !self.ai_reveal_key,
        );
        let toggle_label = if self.ai_reveal_key {
            "隐藏"
        } else {
            "显示"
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
                    .child("密钥"),
            )
            .child(
                div()
                    .id("inline-f-AiApiKey")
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
                    .text_color(color)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveInputField::AiApiKey;
                        cx.notify();
                    }))
                    .child(display),
            )
            .child(
                div()
                    .id("ai-toggle-key-reveal")
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(5.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(px(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_reveal_key = !this.ai_reveal_key;
                        cx.notify();
                    }))
                    .child(toggle_label),
            )
    }

    pub(crate) fn render_inline_field(
        &self,
        label: &str,
        value: &str,
        placeholder: &str,
        field: ActiveInputField,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.active_field == field;
        let masked = match field {
            ActiveInputField::AiApiKey => !self.ai_reveal_key,
            ActiveInputField::ModalPassword | ActiveInputField::DbModalPassword => true,
            _ => false,
        };
        let (display, color) = text_input_display(value, placeholder, focused, masked);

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
                    .text_color(color)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_field = field;
                        cx.notify();
                    }))
                    .child(display),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{MdBlock, parse_markdown_blocks, reasoning_preview};

    #[test]
    fn parses_plain_text_without_fences() {
        let blocks = parse_markdown_blocks("检查磁盘占用情况");
        assert_eq!(blocks, vec![MdBlock::Text("检查磁盘占用情况".to_owned())]);
    }

    #[test]
    fn parses_closed_fenced_code_blocks() {
        let src = "先运行：\n```bash\ndf -h\ndu -sh /*\n```\n再确认目录。";
        let blocks = parse_markdown_blocks(src);
        assert_eq!(
            blocks,
            vec![
                MdBlock::Text("先运行：".to_owned()),
                MdBlock::Code {
                    lang: "bash".to_owned(),
                    code: "df -h\ndu -sh /*".to_owned(),
                },
                MdBlock::Text("再确认目录。".to_owned()),
            ]
        );
    }

    #[test]
    fn parses_streaming_unclosed_code_fence() {
        let src = "正在生成命令：\n```sql\nSELECT * FROM users;";
        let blocks = parse_markdown_blocks(src);
        assert_eq!(
            blocks,
            vec![
                MdBlock::Text("正在生成命令：".to_owned()),
                MdBlock::Code {
                    lang: "sql".to_owned(),
                    code: "SELECT * FROM users;".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn handles_empty_lang_and_multiple_blocks() {
        let src = "```\necho a\n```\n\n```sh\necho b\n```";
        let blocks = parse_markdown_blocks(src);
        assert_eq!(
            blocks,
            vec![
                MdBlock::Code {
                    lang: String::new(),
                    code: "echo a".to_owned(),
                },
                MdBlock::Code {
                    lang: "sh".to_owned(),
                    code: "echo b".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn truncates_reasoning_preview_safely_on_unicode() {
        let long =
            "这是一段非常非常长的中文思考过程内容用于测试安全截断是否不会在多字节字符中间断开";
        let preview = reasoning_preview(long);
        assert!(preview.ends_with('…'));
        assert_eq!(preview.chars().count(), 33);
    }
}
