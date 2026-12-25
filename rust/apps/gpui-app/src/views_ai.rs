use crate::ui::metrics;
use crate::app::LiteConnectGpuiApp;
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary,
};
use crate::ui::{badge_pill, icon_btn, pill_btn};
use bytes::Bytes;
use gpui::{
    ClipboardItem, Context, Div, ElementId, SharedString, Stateful, div, prelude::*, px, svg,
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
    pub scope_id: String,
    pub id: String,
    pub title: String,
    pub host_label: String,
    pub connection_ids: Vec<String>,
    pub updated_at: i64,
    pub message_count: usize,
    pub pinned: bool,
    pub archived: bool,
}

fn date_group_label(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return "更早".to_owned();
    }
    let tz_offset_ms = 8 * 3_600 * 1_000_i64;
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(ts_ms);
    let today_day = (now_ms + tz_offset_ms).div_euclid(86_400_000);
    let item_day = (ts_ms + tz_offset_ms).div_euclid(86_400_000);
    if item_day >= today_day {
        "今天".to_owned()
    } else if item_day == today_day - 1 {
        "昨天".to_owned()
    } else {
        // Howard Hinnant's civil-from-days algorithm.
        let z = item_day + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = if m <= 2 { y + 1 } else { y };
        format!("{year}年{m:02}月{d:02}日")
    }
}

fn truncate_chars_simple(s: &str, max: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Text(String),
    Code { lang: String, code: String },
}

const QUICK_PROMPTS: &[(&str, &str, &str)] = &[
    (
        "icons/folder.svg",
        "排查磁盘占用",
        "排查当前服务器磁盘占用和大文件",
    ),
    (
        "icons/activity.svg",
        "查看负载与进程",
        "查看 CPU、内存负载和 Top 进程",
    ),
    (
        "icons/file-text.svg",
        "检查系统错误日志",
        "检查最近的系统错误日志",
    ),
    (
        "icons/plug.svg",
        "查看端口与网络连接",
        "查看当前监听端口与网络连接",
    ),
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
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_workspace_page(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let sidebar = self.render_ai_workspace_sidebar(cx);
        let header = self.render_ai_workspace_header(cx);
        let host_picker_card = self.ai_host_picker_open.then(|| {
            div()
                .w_full()
                .max_w(px(780.0))
                .mx_auto()
                .px(px(24.0))
                .pt(px(8.0))
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(10.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_color())
                        .shadow_sm()
                        .child(self.render_ai_ws_hosts_section(cx)),
                )
                .into_any_element()
        });
        let model_picker_card = self.ai_show_model_picker.then(|| {
            div()
                .w_full()
                .max_w(px(780.0))
                .mx_auto()
                .px(px(24.0))
                .pt(px(8.0))
                .child(self.render_ai_model_picker(cx))
                .into_any_element()
        });
        let config_card = self.ai_show_config.then(|| {
            div()
                .w_full()
                .max_w(px(780.0))
                .mx_auto()
                .px(px(24.0))
                .pt(px(8.0))
                .child(self.render_ai_config_panel(cx))
                .into_any_element()
        });

        let mut inner = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(780.0))
            .mx_auto()
            .px(px(24.0))
            .py(px(18.0))
            .gap(px(18.0));

        if self.ai_messages.is_empty() {
            inner = inner.child(self.render_ai_workspace_empty(cx));
        } else {
            let total = self.ai_messages.len();
            for (idx, msg) in self.ai_messages.iter().enumerate() {
                let is_last = idx + 1 == total;
                inner = inner.child(self.render_ai_ws_message(idx, msg, is_last, cx));
            }
        }

        let msg_area = div()
            .id("ai-ws-messages-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .child(inner);

        let composer_footer = div()
            .w_full()
            .flex_shrink_0()
            .child(
                div()
                    .w_full()
                    .max_w(px(780.0))
                    .mx_auto()
                    .px(px(24.0))
                    .pt(px(6.0))
                    .pb(px(14.0))
                    .child(self.render_ai_ws_composer(cx)),
            );

        div()
            .flex()
            .size_full()
            .overflow_hidden()
            .child(sidebar)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .bg(bg_primary())
                    .overflow_hidden()
                    .child(header)
                    .children(host_picker_card)
                    .children(model_picker_card)
                    .children(config_card)
                    .child(msg_area)
                    .child(composer_footer),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_workspace_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active_count = self.ai_threads.iter().filter(|t| !t.archived).count();
        let archived_count = self.ai_threads.iter().filter(|t| t.archived).count();

        let back_link = div()
            .id("ai-ws-back-connections")
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(26.0))
            .px(px(6.0))
            .mb(px(8.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(px(12.5))
            .text_color(text_secondary())
            .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)).text_color(text_primary()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai_workspace_active = false;
                this.home_active = true;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/chevron-left.svg")
                    .size(px(12.5))
                    .text_color(text_secondary()),
            )
            .child("返回连接列表");

        let new_btn = div()
            .id("ai-ws-new-thread")
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .h(px(32.0))
            .w_full()
            .rounded(px(7.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_subtle())
            .shadow_xs()
            .cursor_pointer()
            .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.45)).border_color(border_color()))
            .text_size(px(12.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(text_primary())
            .on_click(cx.listener(|this, _, window, cx| {
                this.new_ai_thread();
                this.ai_confirm_exec_key = None;
                this.focus_input(InputId::AiPrompt, window, cx);
                cx.notify();
            }))
            .child(svg().path("icons/plus.svg").size(px(13.0)).text_color(icon_muted()))
            .child("新建对话");

        // Currently active session card under "已打开会话"
        let active_thread = self
            .ai_threads
            .iter()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id);
        let active_card = active_thread.map(|t| {
            let live_any = t.connection_ids.iter().any(|cid| {
                self.sessions
                    .iter()
                    .any(|s| &s.connection_id == cid && !s.disconnected)
            });
            let multi_n = t.connection_ids.len();
            let title = if t.title.trim().is_empty() {
                "新对话".to_owned()
            } else {
                truncate_chars_simple(t.title.trim(), 22)
            };
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .px(px(6.0))
                        .text_size(px(11.0))
                        .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                        .child("已打开会话"),
                )
                .child(
                    div()
                        .id("ai-ws-active-session-card")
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
                        .shadow_xs()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(px(6.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(if live_any { success() } else { accent() }),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(12.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(text_primary())
                                                .child(title),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(10.5))
                                        .text_color(text_secondary())
                                        .child(t.host_label.clone()),
                                ),
                        )
                        .when(multi_n > 1, |d| {
                            d.child(badge_pill(format!("{multi_n} 台"), text_secondary()))
                        }),
                )
        });

        let hist_header = div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(6.0))
            .pt(px(10.0))
            .pb(px(4.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                    .child(if self.ai_show_archived {
                        format!("已归档 {archived_count}")
                    } else {
                        format!("历史会话 {active_count}")
                    }),
            )
            .child(
                div()
                    .id("ai-ws-toggle-archived")
                    .cursor_pointer()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                    .text_size(px(11.0))
                    .text_color(if self.ai_show_archived {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_show_archived = !this.ai_show_archived;
                        cx.notify();
                    }))
                    .child(if self.ai_show_archived {
                        "返回列表"
                    } else {
                        "已归档"
                    }),
            );

        let mut thread_rows = div()
            .id("ai-ws-threads-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(80.0))
            .gap(px(2.0))
            .pb(px(8.0))
            .overflow_y_scroll();

        let mut last_date_label = String::new();
        let mut shown = 0usize;
        for (idx, thread) in self.ai_threads.iter().enumerate() {
            if thread.archived != self.ai_show_archived {
                continue;
            }
            shown += 1;
            let day_label = if thread.pinned {
                "已置顶".to_owned()
            } else {
                date_group_label(thread.updated_at)
            };
            if day_label != last_date_label {
                thread_rows = thread_rows.child(
                    div()
                        .px(px(8.0))
                        .pt(px(if shown == 1 { 2.0 } else { 8.0 }))
                        .pb(px(2.0))
                        .text_size(px(10.5))
                        .text_color(gpui::Hsla::from(text_secondary()).alpha(0.75))
                        .child(day_label.clone()),
                );
                last_date_label = day_label;
            }
            thread_rows = thread_rows.child(self.render_ai_ws_thread_row(idx, thread, cx));
        }
        if shown == 0 {
            thread_rows = thread_rows.child(
                div()
                    .px(px(8.0))
                    .py(px(16.0))
                    .text_size(px(11.5))
                    .text_color(text_secondary())
                    .child(if self.ai_show_archived {
                        "暂无已归档对话"
                    } else {
                        "暂无对话记录"
                    }),
            );
        }

        let manage_models_footer = div()
            .flex_shrink_0()
            .pt(px(8.0))
            .mt(px(4.0))
            .border_t_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("ai-ws-manage-models")
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)))
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_show_config = !this.ai_show_config;
                        if this.ai_show_config {
                            this.ai_show_model_picker = false;
                            this.ai_host_picker_open = false;
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/settings.svg")
                            .size(px(13.0))
                            .text_color(icon_muted()),
                    )
                    .child("管理模型"),
            );

        div()
            .flex()
            .flex_col()
            .w(px(244.0))
            .flex_shrink_0()
            .h_full()
            .p(px(10.0))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(back_link)
            .child(new_btn)
            .child(div().my(px(10.0)).h(px(1.0)).w_full().bg(gpui::Hsla::from(border_subtle()).alpha(0.80)))
            .children(active_card)
            .child(hist_header)
            .child(thread_rows)
            .child(manage_models_footer)
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_ws_thread_row(
        &self,
        idx: usize,
        thread: &AiThreadSummary,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_active =
            thread.scope_id == self.ai_active_scope_id && thread.id == self.ai_active_thread_id;
        let sw_scope = thread.scope_id.clone();
        let sw_id = thread.id.clone();
        let pin_scope = thread.scope_id.clone();
        let pin_id = thread.id.clone();
        let arc_scope = thread.scope_id.clone();
        let arc_id = thread.id.clone();
        let del_scope = thread.scope_id.clone();
        let del_id = thread.id.clone();
        let title = if thread.title.trim().is_empty() {
            "未命名对话".to_owned()
        } else {
            thread.title.clone()
        };
        let multi_n = thread.connection_ids.len();

        div()
            .id(("ai-ws-thread-row", idx))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .when(is_active, |d| {
                d.bg(gpui::Hsla::from(bg_active_pill()).alpha(0.75))
            })
            .when(!is_active, |d| {
                d.hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_ai_thread(sw_scope.clone(), sw_id.clone());
                this.ai_confirm_exec_key = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_1()
                            .min_w_0()
                            .when(thread.pinned, |d| {
                                d.child(
                                    svg()
                                        .path("icons/pin-fill.svg")
                                        .size(px(9.5))
                                        .flex_shrink_0()
                                        .text_color(accent()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .font_weight(if is_active {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(text_primary())
                                    .child(title),
                            ),
                    )
                    .when(is_active, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .flex_shrink_0()
                                .child(
                                    icon_btn(
                                        ("ai-ws-thread-pin", idx),
                                        if thread.pinned {
                                            "icons/pin-fill.svg"
                                        } else {
                                            "icons/pin.svg"
                                        },
                                        18.0,
                                        10.0,
                                        false,
                                        if thread.pinned {
                                            accent()
                                        } else {
                                            text_secondary()
                                        },
                                    )
                                    .tooltip(crate::ui::make_tooltip(if thread.pinned {
                                        "取消置顶"
                                    } else {
                                        "置顶"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_pin_ai_thread(&pin_scope, &pin_id);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    icon_btn(
                                        ("ai-ws-thread-arc", idx),
                                        if thread.archived {
                                            "icons/refresh.svg"
                                        } else {
                                            "icons/folder.svg"
                                        },
                                        18.0,
                                        10.0,
                                        false,
                                        text_secondary(),
                                    )
                                    .tooltip(crate::ui::make_tooltip(if thread.archived {
                                        "恢复对话"
                                    } else {
                                        "归档"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_archive_ai_thread(&arc_scope, &arc_id);
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    div()
                                        .id(("ai-ws-thread-del", idx))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(18.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_tertiary()))
                                        .tooltip(crate::ui::make_tooltip("删除对话"))
                                        .text_size(px(11.5))
                                        .text_color(text_secondary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.delete_ai_thread(&del_scope, &del_id);
                                            this.ai_confirm_exec_key = None;
                                            cx.notify();
                                        }))
                                        .child("×"),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(gpui::Hsla::from(text_secondary()).alpha(0.80))
                            .child(thread.host_label.clone()),
                    )
                    .when(multi_n > 1, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.0))
                                .text_color(text_secondary())
                                .child(format!("{multi_n} 台")),
                        )
                    }),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_ws_hosts_section(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host_count = self.ai_workspace_hosts.len();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                            .child("关联主机"),
                    )
                    .when(host_count > 0, |d| {
                        d.child(badge_pill(host_count.to_string(), accent()))
                    }),
            )
            .child(
                div()
                    .id("ai-ws-pick-hosts")
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(self.ai_host_picker_open, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .text_size(px(11.0))
                    .text_color(if self.ai_host_picker_open {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_host_picker_open = !this.ai_host_picker_open;
                        cx.notify();
                    }))
                    .child(if self.ai_host_picker_open {
                        "完成"
                    } else {
                        "选择主机"
                    }),
            );

        let picker = self.ai_host_picker_open.then(|| {
            let mut list = div()
                .id("ai-ws-host-picker-scroll")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .max_h(px(170.0))
                .mb(px(8.0))
                .p(px(4.0))
                .rounded(px(7.0))
                .bg(bg_primary())
                .border_1()
                .border_color(border_subtle())
                .overflow_y_scroll();

            if self.connections.is_empty() {
                list = list.child(
                    div()
                        .p(px(8.0))
                        .text_size(px(11.5))
                        .text_color(text_secondary())
                        .child("暂无已保存主机"),
                );
            } else {
                for (ci, conn) in self.connections.iter().enumerate() {
                    let cid = conn.profile.id.clone();
                    let checked = self.ai_workspace_hosts.iter().any(|id| id == &cid);
                    list = list.child(
                        div()
                            .id(("ai-ws-pick-conn", ci))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(6.0))
                            .py(px(5.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_ai_workspace_host(&cid);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(if checked { accent() } else { border_color() })
                                    .bg(if checked {
                                        accent()
                                    } else {
                                        gpui::transparent_black().into()
                                    })
                                    .when(checked, |d| {
                                        d.child(
                                            svg()
                                                .path("icons/check.svg")
                                                .size(px(9.0))
                                                .text_color(accent_text()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .text_color(text_primary())
                                            .child(conn.profile.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(10.5))
                                            .text_color(text_secondary())
                                            .child(conn.profile.host.clone()),
                                    ),
                            ),
                    );
                }
            }
            list
        });

        let mut attached = div()
            .id("ai-ws-attached-hosts")
            .flex()
            .flex_col()
            .gap(px(4.0))
            .max_h(px(190.0))
            .overflow_y_scroll();

        let mut rendered_any = false;
        for (hi, cid) in self.ai_workspace_hosts.iter().enumerate() {
            let Some(conn) = self.connections.iter().find(|c| &c.profile.id == cid) else {
                continue;
            };
            rendered_any = true;
            let is_live = self
                .sessions
                .iter()
                .any(|s| &s.connection_id == cid && !s.disconnected);
            let cid_term = cid.clone();
            let cid_rm = cid.clone();
            attached = attached.child(
                div()
                    .id(("ai-ws-host-card", hi))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .when(is_live, |d| {
                                        d.child(div().size(px(6.0)).rounded_full().bg(success()))
                                    })
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(text_primary())
                                            .child(conn.profile.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(text_secondary())
                                    .child(format!(
                                        "{}@{}:{}",
                                        conn.profile.username, conn.profile.host, conn.profile.port
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_shrink_0()
                            .child(
                                icon_btn(
                                    ("ai-ws-host-term", hi),
                                    "icons/terminal.svg",
                                    22.0,
                                    12.0,
                                    false,
                                    icon_muted(),
                                )
                                .tooltip(crate::ui::make_tooltip(if is_live {
                                    "切换到此主机终端"
                                } else {
                                    "连接并打开终端"
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_host_terminal_from_ai(&cid_term);
                                    cx.notify();
                                })),
                            )
                            .child(
                                icon_btn(
                                    ("ai-ws-host-rm", hi),
                                    "icons/close.svg",
                                    20.0,
                                    10.5,
                                    false,
                                    text_secondary(),
                                )
                                .tooltip(crate::ui::make_tooltip("取消关联"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_ai_workspace_host(&cid_rm);
                                    cx.notify();
                                })),
                            ),
                    ),
            );
        }

        if !rendered_any && !self.ai_host_picker_open {
            attached = attached.child(
                div()
                    .px(px(4.0))
                    .py(px(6.0))
                    .text_size(px(11.5))
                    .text_color(text_secondary())
                    .child("未关联主机（通用对话模式）"),
            );
        }

        div()
            .flex()
            .flex_col()
            .child(header)
            .children(picker)
            .child(attached)
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_workspace_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self
            .ai_threads
            .iter()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id)
            .map(|t| t.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("新对话")
            .to_owned();

        let total_hosts = self.ai_workspace_hosts.len();
        let live_hosts = self
            .ai_workspace_hosts
            .iter()
            .filter(|cid| {
                self.sessions
                    .iter()
                    .any(|s| &s.connection_id == *cid && !s.disconnected)
            })
            .count();
        let host_pill_label = if total_hosts == 0 {
            "选择主机".to_owned()
        } else {
            format!("已连接 {live_hosts}/{total_hosts}")
        };
        let first_host_id = self.ai_workspace_hosts.first().cloned();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .h(px(44.0))
            .flex_shrink_0()
            .px(px(20.0))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .max_w(px(360.0))
                            .text_size(px(14.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child(title),
                    )
                    .child(
                        div()
                            .id("ai-ws-header-hosts-pill")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(if self.ai_host_picker_open {
                                bg_active_pill()
                            } else {
                                bg_tertiary()
                            })
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(px(11.0))
                            .text_color(if live_hosts > 0 && live_hosts == total_hosts {
                                success()
                            } else {
                                text_secondary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_host_picker_open = !this.ai_host_picker_open;
                                if this.ai_host_picker_open {
                                    this.ai_show_config = false;
                                    this.ai_show_model_picker = false;
                                }
                                cx.notify();
                            }))
                            .child(host_pill_label)
                            .child(
                                svg()
                                    .path("icons/chevron-down.svg")
                                    .size(px(10.0))
                                    .text_color(text_secondary()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .when_some(first_host_id, |d, hid| {
                        d.child(
                            icon_btn(
                                "ai-ws-open-term",
                                "icons/terminal.svg",
                                26.0,
                                13.5,
                                false,
                                icon_muted(),
                            )
                            .tooltip(crate::ui::make_tooltip("打开关联主机终端"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_host_terminal_from_ai(&hid);
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        icon_btn(
                            "ai-ws-clear-chat",
                            "icons/trash.svg",
                            26.0,
                            13.5,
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
                    .child(
                        icon_btn(
                            "ai-ws-header-close",
                            "icons/close.svg",
                            26.0,
                            13.0,
                            false,
                            text_secondary(),
                        )
                        .tooltip(crate::ui::make_tooltip("关闭 AI 会话"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_ai_workspace();
                            cx.notify();
                        })),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_ws_message(
        &self,
        idx: usize,
        msg: &AiChatBubble,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if msg.role == AiRole::User {
            return div()
                .flex()
                .justify_end()
                .w_full()
                .child(
                    div()
                        .max_w(px(560.0))
                        .px(px(14.0))
                        .py(px(9.0))
                        .rounded(px(14.0))
                        .bg(bg_tertiary())
                        .text_size(px(13.0))
                        .text_color(text_primary())
                        .child(msg.content.clone()),
                )
                .into_any_element();
        }

        let mut col = div().flex().flex_col().w_full().gap(px(8.0));

        if !msg.reasoning.trim().is_empty() {
            let expanded = msg.reasoning_expanded;
            let mut r_block = div().flex().flex_col().gap(px(4.0)).child(
                div()
                    .id(("ai-ws-reason-toggle", idx))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .hover(|s| s.text_color(text_primary()))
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
                            .size(px(11.0))
                            .text_color(text_secondary()),
                    )
                    .child("深度思考"),
            );
            if expanded {
                r_block = r_block.child(
                    div()
                        .pl(px(12.0))
                        .border_l_2()
                        .border_color(border_subtle())
                        .text_size(px(12.0))
                        .text_color(text_secondary())
                        .child(msg.reasoning.clone()),
                );
            }
            col = col.child(r_block);
        }

        if msg.content.trim().is_empty() && msg.streaming {
            col = col.child(
                div()
                    .text_size(px(13.0))
                    .text_color(text_secondary())
                    .child("正在生成…"),
            );
        } else {
            let mut block_idx = 0usize;
            for block in parse_markdown_blocks(&msg.content) {
                match block {
                    MdBlock::Text(text) => {
                        for para in text.split("\n\n") {
                            let trimmed = para.trim();
                            if !trimmed.is_empty() {
                                col = col.child(
                                    div()
                                        .w_full()
                                        .text_size(px(13.5))
                                        .line_height(px(21.5))
                                        .text_color(text_primary())
                                        .child(trimmed.to_owned()),
                                );
                            }
                        }
                    }
                    MdBlock::Code { lang, code } => {
                        col = col.child(self.render_ai_code_block(idx, block_idx, &lang, &code, cx));
                        block_idx += 1;
                    }
                }
            }
        }

        if !msg.streaming {
            col = col.child(self.render_ai_message_footer(idx, msg, is_last, cx));
        }

        col.into_any_element()
    }

    fn render_ai_ws_composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_streaming = self.ai_active_request_id.is_some();
        let host_count = self.ai_workspace_hosts.len();

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .w_full()
            .p(px(10.0))
            .rounded(px(12.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_xs()
            .child(self.input_view(InputId::AiPrompt))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(self.render_ai_model_badge(cx))
                            .when(host_count > 0, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(text_secondary())
                                        .child(format!("已关联 {host_count} 台主机")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("ai-ws-send-or-stop")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(30.0))
                            .rounded(px(8.0))
                            .bg(if is_streaming {
                                bg_active_pill()
                            } else {
                                accent()
                            })
                            .hover(|s| {
                                s.bg(if is_streaming {
                                    bg_hover()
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
                    ),
            )
    }

    fn render_ai_workspace_empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host_count = self
            .ai_workspace_hosts
            .iter()
            .filter(|cid| self.connections.iter().any(|c| &c.profile.id == *cid))
            .count();
        let subtitle = if host_count == 0 {
            "独立工作台支持通用对话，也可在左侧「关联主机」绑定一台或多台服务器提供上下文。".to_owned()
        } else {
            format!("已关联 {host_count} 台主机，提问时会自动携带服务器信息上下文。")
        };

        let mut grid = div().flex().flex_wrap().gap(px(8.0)).pt(px(14.0));
        for (idx, &(icon, label, prompt)) in QUICK_PROMPTS.iter().enumerate() {
            grid = grid.child(
                div()
                    .id(("ai-ws-quick-prompt", idx))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .w(px(360.0))
                    .px(px(12.0))
                    .py(px(11.0))
                    .rounded(px(8.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_subtle())
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                    .tooltip(crate::ui::make_tooltip(prompt))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_quick_ai_prompt(prompt);
                        cx.notify();
                    }))
                    .child(svg().path(icon).size(px(15.0)).text_color(accent()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child(label),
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
            .pt(px(48.0))
            .child(
                div()
                    .text_size(px(20.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("AI 会话工作台"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(text_secondary())
                    .child(subtitle),
            )
            .child(grid)
    }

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
            .gap(px(metrics::GAP))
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
            .max_w(px(180.0))
            .px(px(7.0))
            .py(px(2.5))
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
                            .text_size(px(metrics::BODY))
                            .text_color(text_primary())
                            .whitespace_nowrap()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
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
                    .justify_center()
                    .size(px(24.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip("新对话"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.new_ai_thread();
                        this.ai_show_threads = false;
                        this.ai_confirm_exec_key = None;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(px(15.0))
                            .text_color(icon_muted()),
                    ),
            )
            .child(
                div()
                    .id("ai-toggle-threads")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip("历史对话"))
                    .when(self.ai_show_threads, |d| d.bg(bg_active_pill()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai_show_threads = !this.ai_show_threads;
                        if this.ai_show_threads {
                            this.ai_show_config = false;
                            this.ai_show_model_picker = false;
                        }
                        cx.notify();
                    }))
                    .child(svg().path("icons/history.svg").size(px(14.0)).text_color(
                        if self.ai_show_threads {
                            accent()
                        } else {
                            icon_muted()
                        },
                    )),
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
        let is_active =
            thread.scope_id == self.ai_active_scope_id && thread.id == self.ai_active_thread_id;
        let switch_scope = thread.scope_id.clone();
        let switch_id = thread.id.clone();
        let delete_scope = thread.scope_id.clone();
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
                this.switch_ai_thread(switch_scope.clone(), switch_id.clone());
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
                        this.delete_ai_thread(&delete_scope, &delete_id);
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
                if !thread.archived {
                    rows = rows.child(self.render_ai_thread_row(idx, thread, cx));
                }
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
        let mut actions = div().flex().flex_col().gap(px(2.0)).pt(px(10.0));
        for (idx, &(icon, label, prompt)) in QUICK_PROMPTS.iter().enumerate() {
            actions = actions.child(
                div()
                    .id(("ai-quick-prompt", idx))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(9.0))
                    .h(px(36.0))
                    .rounded(px(metrics::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip(prompt))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_quick_ai_prompt(prompt);
                        cx.notify();
                    }))
                    .child(svg().path(icon).size(px(15.0)).text_color(accent()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(metrics::BODY))
                            .text_color(text_primary())
                            .child(label),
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
            .pt(px(32.0))
            .px(px(6.0))
            .child(
                div()
                    .px(px(9.0))
                    .text_size(px(17.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("需要排查什么？"),
            )
            .child(
                div()
                    .px(px(9.0))
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("选择一项开始，或在下方输入问题。"),
            )
            .child(actions)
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
            .rounded(px(metrics::RADIUS))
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
                            .font_family(metrics::MONO_FONT)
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
                    .font_family(metrics::MONO_FONT)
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
                d.child(badge_pill(label, text_secondary()).font_family(metrics::MONO_FONT))
            })
    }

    fn render_ai_composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_streaming = self.ai_active_request_id.is_some();

        div()
            .flex()
            .items_end()
            .gap(px(metrics::GAP))
            .pt(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.input_view(InputId::AiPrompt)),
            )
            .child(
                div()
                    .id("ai-send-or-stop")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.0))
                    .rounded(px(metrics::RADIUS))
                    .bg(if is_streaming {
                        bg_active_pill()
                    } else {
                        accent()
                    })
                    .hover(|s| {
                        s.bg(if is_streaming {
                            bg_hover()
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
            .child(crate::ui::form_field(
                "地址",
                self.input_view(InputId::AiBaseUrl),
            ))
            .child(crate::ui::form_field(
                "模型",
                self.input_view(InputId::AiModel),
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
            .child(pill_btn("ai-save-cfg", "保存", true).on_click(cx.listener(
                |this, _, window, cx| {
                    match this.backend.save_ai_profile(&this.ai_profile) {
                        Ok(()) => {
                            this.ai_show_config = false;
                            this.focus_input(InputId::AiPrompt, window, cx);
                            "AI 配置已保存".clone_into(&mut this.status_line);
                        }
                        Err(err) => {
                            this.status_line = format!("保存配置失败: {err}");
                        }
                    }
                    cx.notify();
                },
            )))
    }

    fn render_ai_api_key_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
                    .w(px(64.0))
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(text_secondary())
                    .child("密钥"),
            )
            .child(div().flex_1().child(self.input_view(InputId::AiApiKey)))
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
                        this.set_input_masked(InputId::AiApiKey, !this.ai_reveal_key, cx);
                        cx.notify();
                    }))
                    .child(toggle_label),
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
