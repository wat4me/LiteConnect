use crate::backend::{AiChatSegment, AiKnowledgeMode, AiToolPermission, AiToolRunItem, AiToolRunStatus};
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
    ClipboardItem, Context, Div, ElementId, FontStyle, FontWeight, HighlightStyle, SharedString,
    Stateful, StyledText, UnderlineStyle, div, prelude::*, px, svg,
};
use std::collections::HashSet;
use std::ops::Range;
use lc_ai::{AiProtocol, AiRole, AiUsage};

#[derive(Debug, Clone)]
pub struct AiChatBubble {
    pub role: AiRole,
    pub content: String,
    pub reasoning: String,
    pub tool_runs: Vec<AiToolRunItem>,
    pub segments: Vec<AiChatSegment>,
    pub expanded_segments: HashSet<usize>,
    pub expanded_steps: HashSet<usize>,
    pub usage: Option<AiUsage>,
    pub streaming: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineSpanKind {
    Bold,
    BoldCode,
    Italic,
    Code,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RichMdBlock {
    Heading { level: u8, text: String },
    Code { lang: String, code: String },
    Table { headers: Vec<String>, rows: Vec<Vec<String>> },
    ListItem { marker: String, text: String },
    Blockquote(String),
    Rule,
    Paragraph(String),
}

fn push_bold_inner(
    inner: &str,
    out: &mut String,
    spans: &mut Vec<(Range<usize>, InlineSpanKind)>,
) {
    let mut j = 0usize;
    while j < inner.len() {
        let rest = &inner[j..];
        if let Some(after_esc) = rest.strip_prefix("\\`") {
            let s = out.len();
            out.push('`');
            spans.push((s..out.len(), InlineSpanKind::Bold));
            j = inner.len() - after_esc.len();
            continue;
        }
        if rest.starts_with('`')
            && let Some(end_rel) = rest[1..].find('`')
        {
            let code_inner = &rest[1..=end_rel];
            if !code_inner.is_empty() {
                let s = out.len();
                out.push_str(code_inner);
                spans.push((s..out.len(), InlineSpanKind::BoldCode));
            }
            j += 1 + end_rel + 1;
            continue;
        }
        let plain_start = out.len();
        let next_tick = rest.find('`').unwrap_or(rest.len());
        let next_esc = rest.find("\\`").unwrap_or(rest.len());
        let chunk_end = next_tick.min(next_esc).max(1);
        let safe_end = if rest.is_char_boundary(chunk_end) {
            chunk_end
        } else {
            rest.chars().next().map_or(rest.len(), char::len_utf8)
        };
        out.push_str(&rest[..safe_end]);
        if out.len() > plain_start {
            spans.push((plain_start..out.len(), InlineSpanKind::Bold));
        }
        j += safe_end;
    }
}

fn parse_inline_markdown(input: &str) -> (String, Vec<(Range<usize>, InlineSpanKind)>) {
    let mut out = String::with_capacity(input.len());
    let mut spans = Vec::new();
    let mut i = 0usize;
    let bytes = input.as_bytes();

    while i < input.len() {
        let rest = &input[i..];
        if rest.starts_with("\\`") {
            out.push('`');
            i += 2;
            continue;
        }
        if rest.starts_with('`')
            && let Some(end_rel) = rest[1..].find('`')
        {
            let inner = &rest[1..=end_rel];
            if !inner.is_empty() {
                let s = out.len();
                out.push_str(inner);
                spans.push((s..out.len(), InlineSpanKind::Code));
            }
            i += 1 + end_rel + 1;
            continue;
        }
        if (rest.starts_with("**") || rest.starts_with("__")) && rest.len() > 2 {
            let delim = &rest[..2];
            if let Some(end_rel) = rest[2..].find(delim) {
                let inner = &rest[2..2 + end_rel];
                if !inner.is_empty() {
                    push_bold_inner(inner, &mut out, &mut spans);
                }
                i += 2 + end_rel + 2;
                continue;
            }
        }
        if rest.starts_with('*')
            && !rest.starts_with("**")
            && !rest.starts_with("* ")
            && let Some(end_rel) = rest[1..].find('*')
        {
            let inner = &rest[1..=end_rel];
            if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                let s = out.len();
                out.push_str(inner);
                spans.push((s..out.len(), InlineSpanKind::Italic));
                i += 1 + end_rel + 1;
                continue;
            }
        }
        if bytes[i] == b'['
            && let Some(close_bracket) = rest[1..].find(']')
        {
            let after_bracket = &rest[1 + close_bracket + 1..];
            if after_bracket.starts_with('(')
                && let Some(close_paren) = after_bracket[1..].find(')')
            {
                let label = &rest[1..=close_bracket];
                if !label.is_empty() {
                    let s = out.len();
                    out.push_str(label);
                    spans.push((s..out.len(), InlineSpanKind::Link));
                }
                i += 1 + close_bracket + 1 + 1 + close_paren + 1;
                continue;
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    (out, spans)
}

fn render_inline_md(text: &str) -> StyledText {
    let (plain, raw_spans) = parse_inline_markdown(text);
    let highlights = raw_spans.into_iter().map(|(range, kind)| {
        let style = match kind {
            InlineSpanKind::Bold => HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
            InlineSpanKind::BoldCode => HighlightStyle {
                color: Some(text_primary().into()),
                font_weight: Some(FontWeight::SEMIBOLD),
                background_color: Some(bg_tertiary().into()),
                ..Default::default()
            },
            InlineSpanKind::Italic => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            InlineSpanKind::Code => HighlightStyle {
                color: Some(text_primary().into()),
                background_color: Some(bg_tertiary().into()),
                ..Default::default()
            },
            InlineSpanKind::Link => HighlightStyle {
                color: Some(accent().into()),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(accent().into()),
                    wavy: false,
                }),
                ..Default::default()
            },
        };
        (range, style)
    });
    StyledText::new(plain).with_highlights(highlights)
}

fn is_md_rule(trimmed: &str) -> bool {
    let clean: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.len() < 3 {
        return false;
    }
    clean.chars().all(|c| c == '-')
        || clean.chars().all(|c| c == '*')
        || clean.chars().all(|c| c == '_')
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c == '|' || c == '-' || c == ':' || c.is_whitespace())
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(rest) = s.strip_prefix('|') {
        s = rest;
    }
    if let Some(rest) = s.strip_suffix('|') {
        s = rest;
    }
    s.split('|').map(|cell| cell.trim().to_owned()).collect()
}

fn parse_ordered_list_item(trimmed: &str) -> Option<(String, &str)> {
    let dot_pos = trimmed.find(". ")?;
    if dot_pos == 0 || dot_pos > 4 {
        return None;
    }
    if !trimmed[..dot_pos].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((
        trimmed[..=dot_pos].to_owned(),
        trimmed[dot_pos + 2..].trim_start(),
    ))
}

fn flush_paragraph(para_lines: &mut Vec<String>, out: &mut Vec<RichMdBlock>) {
    if !para_lines.is_empty() {
        out.push(RichMdBlock::Paragraph(para_lines.join("\n")));
        para_lines.clear();
    }
}

fn parse_rich_markdown(text: &str) -> Vec<RichMdBlock> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0usize;
    let mut para_lines: Vec<String> = Vec::new();

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Fenced code block
        if let Some((open_ticks, lang)) = parse_fence_open(line) {
            flush_paragraph(&mut para_lines, &mut blocks);
            let mut code_lines = Vec::new();
            i += 1;
            while i < lines.len() && !is_fence_close(lines[i], open_ticks) {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(RichMdBlock::Code {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        if trimmed.is_empty() {
            flush_paragraph(&mut para_lines, &mut blocks);
            i += 1;
            continue;
        }

        // Table: header line + separator line
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            flush_paragraph(&mut para_lines, &mut blocks);
            let headers = split_table_row(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_table_row(lines[i]));
                i += 1;
            }
            blocks.push(RichMdBlock::Table { headers, rows });
            continue;
        }

        // Heading (# .. ####)
        let hash_count = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) && trimmed[hash_count..].starts_with(' ') {
            flush_paragraph(&mut para_lines, &mut blocks);
            let level = u8::try_from(hash_count.min(4)).unwrap_or(4);
            blocks.push(RichMdBlock::Heading {
                level,
                text: trimmed[hash_count + 1..].trim().to_owned(),
            });
            i += 1;
            continue;
        }

        // Horizontal rule
        if is_md_rule(trimmed) {
            flush_paragraph(&mut para_lines, &mut blocks);
            blocks.push(RichMdBlock::Rule);
            i += 1;
            continue;
        }

        // Blockquote
        if let Some(rest) = trimmed.strip_prefix("> ").or_else(|| trimmed.strip_prefix('>')) {
            flush_paragraph(&mut para_lines, &mut blocks);
            blocks.push(RichMdBlock::Blockquote(rest.trim().to_owned()));
            i += 1;
            continue;
        }

        // Unordered list item
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            flush_paragraph(&mut para_lines, &mut blocks);
            blocks.push(RichMdBlock::ListItem {
                marker: "•".to_owned(),
                text: rest.trim_start().to_owned(),
            });
            i += 1;
            continue;
        }

        // Ordered list item
        if let Some((marker, rest)) = parse_ordered_list_item(trimmed) {
            flush_paragraph(&mut para_lines, &mut blocks);
            blocks.push(RichMdBlock::ListItem {
                marker,
                text: rest.to_owned(),
            });
            i += 1;
            continue;
        }

        para_lines.push(trimmed.to_owned());
        i += 1;
    }

    flush_paragraph(&mut para_lines, &mut blocks);
    blocks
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

fn estimate_context_usage(messages: &[AiChatBubble], model: &str) -> (u64, u64, f32) {
    let lower = model.to_ascii_lowercase();
    let window: u64 = if lower.contains("gemini") {
        1_000_000
    } else if lower.contains("claude") {
        200_000
    } else if lower.contains("deepseek") {
        64_000
    } else {
        128_000
    };

    let used = messages
        .iter()
        .rev()
        .find_map(|m| m.usage.as_ref().and_then(|u| u.total_tokens).filter(|&t| t > 0))
        .unwrap_or_else(|| {
            let chars: usize = messages
                .iter()
                .map(|m| {
                    m.content.chars().count()
                        + m.reasoning.chars().count()
                        + m.tool_runs
                            .iter()
                            .map(|r| r.args.chars().count() + r.output.chars().count())
                            .sum::<usize>()
                })
                .sum();
            u64::try_from(chars / 2).unwrap_or(u64::MAX)
        });

    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let pct = ((used as f64 / window as f64) * 100.0).clamp(0.0, 100.0) as f32;
    (used, window, pct)
}

fn format_tool_run_display(run: &AiToolRunItem) -> (String, String) {
    const HINT_KEYS: &[&str] = &[
        "command",
        "pattern",
        "path",
        "remotePath",
        "localPath",
        "query",
        "documentId",
        "host",
        "name",
        "title",
        "unit",
        "action",
        "jobId",
    ];
    let label = match run.name.as_str() {
        "exec" | "ssh_exec" | "run_command" => "执行命令",
        "read_file" | "sftp_read" => "读取文件",
        "write_file" | "sftp_write" => "写入文件",
        "edit_file" => "编辑文件",
        "list_dir" | "sftp_list" => "列出目录",
        "grep" | "search_files" => "搜索内容",
        "upload_file" => "上传文件",
        "download_file" => "下载文件",
        "knowledge_list" => "查看知识库",
        "knowledge_read" => "读取知识文档",
        "knowledge_save" => "保存知识文档",
        other => other,
    }
    .to_owned();

    let raw = run.args.trim();
    let hint = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|v| {
            let obj = v.as_object()?;
            HINT_KEYS.iter().find_map(|key| {
                obj.get(*key)
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
        })
        .map_or_else(
            || truncate_chars_simple(raw, 140),
            |extracted| truncate_chars_simple(&extracted, 140),
        );
    (label, hint)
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

#[cfg(test)]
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
#[cfg(test)]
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

#[cfg(test)]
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

        let total_msgs = self.ai_messages.len();
        let start_idx = total_msgs.saturating_sub(self.ai_messages_limit);

        let mut inner = div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(780.0))
            .mx_auto()
            .px(px(24.0))
            .py(px(18.0))
            .gap(px(18.0));

        if total_msgs == 0 {
            inner = inner.child(self.render_ai_workspace_empty(cx));
        } else {
            if start_idx > 0 {
                inner = inner.child(
                    div()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("ai-ws-load-more-msgs")
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded_full()
                                .bg(bg_panel())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                                .text_size(px(11.5))
                                .text_color(text_secondary())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ai_messages_limit += 30;
                                    cx.notify();
                                }))
                                .child(format!("加载更早的 {start_idx} 条消息")),
                        ),
                );
            }
            for (idx, msg) in self.ai_messages.iter().enumerate().skip(start_idx) {
                let is_last = idx + 1 == total_msgs;
                inner = inner.child(self.render_ai_ws_message(idx, msg, is_last, false, cx));
            }
        }

        let scroll_btn = self.render_ai_scroll_to_bottom("ai-ws-scroll-bottom", cx);
        let float_bottom = if scroll_btn.is_some() { 52.0 } else { 14.0 };
        let msg_area = div()
            .relative()
            .flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .child(
                div()
                    .id("ai-ws-messages-scroll")
                    .track_scroll(&self.ai_messages_scroll)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .overflow_y_scroll()
                    .child(inner),
            )
            .child(crate::ui::vertical_scrollbar(
                "ai-ws-messages-sb",
                self.ai_messages_scroll.clone(),
            ))
            .when_some(scroll_btn, gpui::ParentElement::child)
            .when_some(
                self.render_ai_background_task_float("ai-ws-task", float_bottom, cx),
                gpui::ParentElement::child,
            );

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
                    .child(self.render_ai_ws_composer(false, cx)),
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

        let filtered_threads: Vec<(usize, &AiThreadSummary)> = self
            .ai_threads
            .iter()
            .enumerate()
            .filter(|(_, t)| t.archived == self.ai_show_archived)
            .collect();
        let total_filtered = filtered_threads.len();

        let mut thread_rows = div()
            .id("ai-ws-threads-scroll")
            .track_scroll(&self.ai_threads_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .h_full()
            .gap(px(2.0))
            .pb(px(8.0))
            .pr(px(8.0))
            .overflow_y_scroll();

        let mut last_date_label = String::new();
        let mut shown = 0usize;
        for (idx, thread) in filtered_threads.into_iter().take(self.ai_history_limit) {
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
        } else if total_filtered > self.ai_history_limit || self.ai_history_limit > 20 {
            let remaining = total_filtered.saturating_sub(self.ai_history_limit);
            let mut pager = div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .pt(px(6.0))
                .pb(px(2.0));
            if remaining > 0 {
                pager = pager.child(
                    div()
                        .id("ai-ws-threads-more")
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                        .text_size(px(11.0))
                        .text_color(text_secondary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai_history_limit += 20;
                            cx.notify();
                        }))
                        .child(format!("展开更多（剩余 {remaining}）")),
                );
            }
            if self.ai_history_limit > 20 && total_filtered > 20 {
                pager = pager.child(
                    div()
                        .id("ai-ws-threads-collapse")
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                        .text_size(px(11.0))
                        .text_color(text_secondary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai_history_limit = 20;
                            this.ai_threads_scroll.scroll_to_top_of_item(0);
                            cx.notify();
                        }))
                        .child("收起"),
                );
            }
            thread_rows = thread_rows.child(pager);
        }

        let thread_rows = div()
            .relative()
            .flex()
            .flex_1()
            .min_h(px(80.0))
            .w_full()
            .child(thread_rows)
            .child(crate::ui::vertical_scrollbar(
                "ai-ws-threads-sb",
                self.ai_threads_scroll.clone(),
            ));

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
            .border_1()
            .cursor_pointer()
            .when(is_active, |d| {
                d.bg(bg_primary())
                    .border_color(border_subtle())
                    .shadow_xs()
            })
            .when(!is_active, |d| {
                d.border_color(gpui::transparent_black())
                    .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)))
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
                self.ai_connected_hosts.get(*cid).copied().unwrap_or(false)
                    || self
                        .sessions
                        .iter()
                        .any(|s| &s.connection_id == *cid && !s.disconnected)
            })
            .count();
        let host_pill_label = if total_hosts == 0 {
            "选择主机".to_owned()
        } else if total_hosts == 1 {
            let name = self.ai_workspace_hosts.first().and_then(|cid| {
                self.connections
                    .iter()
                    .find(|c| &c.profile.id == cid)
                    .map(|c| c.profile.name.as_str())
            });
            let state = if live_hosts > 0 { "已连接" } else { "未连接" };
            name.map_or_else(
                || format!("已连接 {live_hosts}/{total_hosts}"),
                |n| format!("{n} · {state}"),
            )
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
            .bg(bg_secondary())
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
                            div()
                                .id("ai-ws-open-term")
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(7.0))
                                .bg(bg_primary())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                                .tooltip(crate::ui::make_tooltip("打开关联主机终端"))
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_host_terminal_from_ai(&hid);
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/terminal.svg")
                                        .size(px(13.0))
                                        .text_color(icon_muted()),
                                )
                                .child("显示终端"),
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
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        if msg.role == AiRole::User {
            return div()
                .flex()
                .justify_end()
                .w_full()
                .child(
                    div()
                        .max_w(px(if compact { 290.0 } else { 560.0 }))
                        .px(px(14.0))
                        .py(px(9.0))
                        .rounded(px(14.0))
                        .bg(bg_tertiary())
                        .border_1()
                        .border_color(border_subtle())
                        .text_size(px(13.0))
                        .line_height(px(20.0))
                        .text_color(text_primary())
                        .child(msg.content.clone()),
                )
                .into_any_element();
        }

        let mut col = div().flex().flex_col().w_full().gap(px(8.0));

        // Use recorded timeline segments; fall back to reasoning → tool runs → content for legacy messages.
        let fallback_segments: Vec<AiChatSegment>;
        let segments: &[AiChatSegment] = if msg.segments.is_empty() {
            let mut synth = Vec::new();
            if !msg.reasoning.trim().is_empty() {
                synth.push(AiChatSegment::Reasoning(msg.reasoning.clone()));
            }
            for run in &msg.tool_runs {
                synth.push(AiChatSegment::Tool(run.id.clone()));
            }
            if !msg.content.trim().is_empty() {
                synth.push(AiChatSegment::Content(msg.content.clone()));
            }
            fallback_segments = synth;
            &fallback_segments
        } else {
            &msg.segments
        };

        let mut rendered_any = false;
        let mut i = 0usize;
        while i < segments.len() {
            match &segments[i] {
                AiChatSegment::Content(text) => {
                    if !text.trim().is_empty() {
                        rendered_any = true;
                        col = col.child(self.render_rich_md_blocks(
                            idx * 1000 + i,
                            text,
                            13.5,
                            cx,
                        ));
                    }
                    i += 1;
                }
                AiChatSegment::Reasoning(_) | AiChatSegment::Tool(_) => {
                    let start = i;
                    while i < segments.len()
                        && !matches!(&segments[i], AiChatSegment::Content(t) if !t.trim().is_empty())
                    {
                        i += 1;
                    }
                    let span = &segments[start..i];
                    let tool_runs_in_span: Vec<&AiToolRunItem> = span
                        .iter()
                        .filter_map(|seg| match seg {
                            AiChatSegment::Tool(run_id) => {
                                msg.tool_runs.iter().find(|r| &r.id == run_id)
                            }
                            _ => None,
                        })
                        .collect();

                    if tool_runs_in_span.is_empty() {
                        for (offset, seg) in span.iter().enumerate() {
                            if let AiChatSegment::Reasoning(text) = seg
                                && !text.trim().is_empty()
                            {
                                rendered_any = true;
                                let seg_idx = start + offset;
                                let expanded = msg.expanded_segments.contains(&seg_idx);
                                col = col.child(Self::render_standalone_reasoning_segment(
                                    idx,
                                    seg_idx,
                                    text,
                                    expanded,
                                    cx,
                                ));
                            }
                        }
                    } else {
                        rendered_any = true;
                        let expanded = msg.expanded_segments.contains(&start);
                        col = col.child(Self::render_process_group_segment(
                            idx,
                            start,
                            span,
                            &msg.tool_runs,
                            &tool_runs_in_span,
                            expanded,
                            &msg.expanded_steps,
                            cx,
                        ));
                    }
                }
            }
        }

        if !rendered_any && msg.streaming {
            col = col.child(
                div()
                    .text_size(px(13.0))
                    .text_color(text_secondary())
                    .child("正在生成…"),
            );
        }

        if !msg.streaming {
            col = col.child(self.render_ai_ws_message_footer(idx, msg, is_last, cx));
        }

        col.into_any_element()
    }

    fn render_standalone_reasoning_segment(
        msg_idx: usize,
        seg_idx: usize,
        text: &str,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut r_block = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .id(SharedString::from(format!("ai-ws-reason-{msg_idx}-{seg_idx}")))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(text_secondary())
                .hover(|s| s.text_color(text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.ai_messages.get_mut(msg_idx)
                        && !m.expanded_segments.remove(&seg_idx)
                    {
                        m.expanded_segments.insert(seg_idx);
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
                    .child(text.to_owned()),
            );
        }
        r_block
    }

    #[allow(clippy::too_many_lines)]
    fn render_process_group_segment(
        msg_idx: usize,
        group_key: usize,
        span: &[AiChatSegment],
        all_runs: &[AiToolRunItem],
        span_runs: &[&AiToolRunItem],
        expanded: bool,
        expanded_steps: &HashSet<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let running = span_runs
            .iter()
            .copied()
            .find(|r| r.status == AiToolRunStatus::Running);
        let err_cnt = span_runs.iter().filter(|r| r.is_error).count();
        let summary_label = if let Some(r) = running {
            if r.host_label.is_empty() {
                format!("正在执行 {}…", r.name)
            } else {
                format!("正在 {} 执行 {}…", r.host_label, r.name)
            }
        } else if err_cnt > 0 {
            format!("处理了 {} 步 · {} 步失败", span_runs.len(), err_cnt)
        } else {
            format!("处理了 {} 步", span_runs.len())
        };

        let mut group = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .id(SharedString::from(format!("ai-ws-proc-{msg_idx}-{group_key}")))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(if running.is_some() {
                    accent()
                } else if err_cnt > 0 {
                    danger()
                } else {
                    text_secondary()
                })
                .hover(|s| s.text_color(text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.ai_messages.get_mut(msg_idx)
                        && !m.expanded_segments.remove(&group_key)
                    {
                        m.expanded_segments.insert(group_key);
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
                .child(summary_label),
        );

        if expanded {
            let mut steps = div().flex().flex_col().gap(px(4.0)).pl(px(10.0));
            for (offset, seg) in span.iter().enumerate() {
                let step_key = group_key + offset;
                let step_open = expanded_steps.contains(&step_key);
                match seg {
                    AiChatSegment::Reasoning(text) if !text.trim().is_empty() => {
                        let preview = if step_open {
                            String::new()
                        } else {
                            let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
                            truncate_chars_simple(&compact, 80)
                        };
                        let mut r_step = div().flex().flex_col().gap(px(3.0)).child(
                            div()
                                .id(SharedString::from(format!(
                                    "ai-proc-reason-{msg_idx}-{step_key}"
                                )))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .min_w_0()
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(text_secondary())
                                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = this.ai_messages.get_mut(msg_idx)
                                        && !m.expanded_steps.remove(&step_key)
                                    {
                                        m.expanded_steps.insert(step_key);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(if step_open {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        })
                                        .size(px(10.5))
                                        .flex_shrink_0()
                                        .text_color(text_secondary()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child("深度思考"),
                                )
                                .when(!step_open && !preview.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(text_secondary())
                                            .child(preview),
                                    )
                                }),
                        );
                        if step_open {
                            r_step = r_step.child(
                                div()
                                    .ml(px(10.0))
                                    .pl(px(10.0))
                                    .border_l_2()
                                    .border_color(border_subtle())
                                    .text_size(px(12.0))
                                    .text_color(text_secondary())
                                    .child(text.clone()),
                            );
                        }
                        steps = steps.child(r_step);
                    }
                    AiChatSegment::Tool(run_id) => {
                        if let Some(run) = all_runs.iter().find(|r| &r.id == run_id) {
                            let (action_label, hint) = format_tool_run_display(run);
                            let hint_preview = hint.split_whitespace().collect::<Vec<_>>().join(" ");
                            let show_hint_preview = !step_open && !hint_preview.is_empty();
                            let out_preview = if step_open {
                                truncate_chars_simple(run.output.trim(), 480)
                            } else {
                                String::new()
                            };
                            let (dot_color, status_label) = match run.status {
                                AiToolRunStatus::Running => (accent(), "执行中"),
                                AiToolRunStatus::Done => (success(), "完成"),
                                AiToolRunStatus::Error => (danger(), "失败"),
                            };
                            let mut t_step = div().flex().flex_col().gap(px(3.0)).child(
                                div()
                                    .id(SharedString::from(format!(
                                        "ai-tool-step-{msg_idx}-{step_key}"
                                    )))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(m) = this.ai_messages.get_mut(msg_idx)
                                            && !m.expanded_steps.remove(&step_key)
                                        {
                                            m.expanded_steps.insert(step_key);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path(if step_open {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            })
                                            .size(px(10.5))
                                            .flex_shrink_0()
                                            .text_color(text_secondary()),
                                    )
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(dot_color),
                                    )
                                    .when(!run.host_label.is_empty(), |d| {
                                        d.child(
                                            div().flex_shrink_0().child(badge_pill(
                                                run.host_label.clone(),
                                                text_secondary(),
                                            )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(text_primary())
                                            .child(action_label),
                                    )
                                    .when(show_hint_preview, |d| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_family(metrics::mono_font())
                                                .text_size(px(10.5))
                                                .text_color(text_secondary())
                                                .child(hint_preview),
                                        )
                                    })
                                    .when(!show_hint_preview, |d| {
                                        d.child(div().flex_1())
                                    })
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.5))
                                            .text_color(dot_color)
                                            .child(status_label),
                                    ),
                            );
                            if step_open && (!hint.is_empty() || !out_preview.is_empty()) {
                                t_step = t_step.child(
                                    div()
                                        .ml(px(10.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.0))
                                        .p(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(bg_panel())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .when(!hint.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .font_family(metrics::mono_font())
                                                    .text_size(px(10.5))
                                                    .text_color(text_secondary())
                                                    .child(hint),
                                            )
                                        })
                                        .when(!out_preview.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .font_family(metrics::mono_font())
                                                    .text_size(px(10.5))
                                                    .text_color(if run.is_error {
                                                        danger()
                                                    } else {
                                                        text_primary()
                                                    })
                                                    .child(out_preview),
                                            )
                                        }),
                                );
                            }
                            steps = steps.child(t_step);
                        }
                    }
                    _ => {}
                }
            }
            group = group.child(steps);
        }

        group
    }

    fn render_ai_ws_message_footer(
        &self,
        idx: usize,
        msg: &AiChatBubble,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_text = msg.content.clone();
        let usage_label = msg.usage.as_ref().and_then(|u| {
            let total = u.total_tokens?;
            if total == 0 {
                return None;
            }
            Some(if let Some(p) = u.input_tokens {
                if let Some(c) = u.output_tokens {
                    format!("用量 {total} tok（{p} / {c}）")
                } else {
                    format!("用量 {total} tok")
                }
            } else {
                format!("用量 {total} tok")
            })
        });

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .pt(px(2.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(gpui::Hsla::from(text_secondary()).alpha(0.75))
                    .when_some(usage_label, gpui::ParentElement::child),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        icon_btn(
                            ("ai-ws-msg-copy", idx),
                            "icons/copy.svg",
                            24.0,
                            12.5,
                            false,
                            text_secondary(),
                        )
                        .tooltip(crate::ui::make_tooltip("复制回复"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                            "已复制回复".clone_into(&mut this.status_line);
                            cx.notify();
                        })),
                    )
                    .when(is_last && self.ai_active_request_id.is_none(), |d| {
                        d.child(
                            icon_btn(
                                ("ai-ws-msg-regen", idx),
                                "icons/refresh.svg",
                                24.0,
                                12.5,
                                false,
                                text_secondary(),
                            )
                            .tooltip(crate::ui::make_tooltip("重新生成"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.regenerate_last_ai_reply();
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        icon_btn(
                            ("ai-ws-msg-del", idx),
                            "icons/trash.svg",
                            24.0,
                            12.5,
                            false,
                            text_secondary(),
                        )
                        .tooltip(crate::ui::make_tooltip("删除此消息"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if idx < this.ai_messages.len() {
                                this.ai_messages.remove(idx);
                                this.persist_ai_history();
                            }
                            cx.notify();
                        })),
                    ),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_rich_md_blocks(
        &self,
        msg_idx: usize,
        content: &str,
        base_size: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut col = div().flex().flex_col().w_full().gap(px(6.0));
        let mut code_idx = 0usize;
        let line_h = px(base_size * 1.6);

        for block in parse_rich_markdown(content) {
            match block {
                RichMdBlock::Heading { level, text } => {
                    let sz = match level {
                        1 => base_size + 3.5,
                        2 => base_size + 2.0,
                        3 => base_size + 1.0,
                        _ => base_size,
                    };
                    col = col.child(
                        div()
                            .w_full()
                            .pt(px(6.0))
                            .text_size(px(sz))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child(render_inline_md(&text)),
                    );
                }
                RichMdBlock::Code { lang, code } => {
                    col = col.child(self.render_ai_code_block(msg_idx, code_idx, &lang, &code, cx));
                    code_idx += 1;
                }
                RichMdBlock::Table { headers, rows } => {
                    let mut table = div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .my(px(4.0))
                        .rounded(px(7.0))
                        .border_1()
                        .border_color(border_subtle())
                        .overflow_hidden();
                    let mut head_row = div()
                        .flex()
                        .w_full()
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle());
                    for cell in &headers {
                        head_row = head_row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.0))
                                .py(px(6.0))
                                .text_size(px(base_size - 1.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_primary())
                                .child(render_inline_md(cell)),
                        );
                    }
                    table = table.child(head_row);
                    let row_count = rows.len();
                    for (ri, row) in rows.into_iter().enumerate() {
                        let mut r_div = div().flex().w_full().when(ri + 1 < row_count, |d| {
                            d.border_b_1().border_color(border_subtle())
                        });
                        for cell in &row {
                            r_div = r_div.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(5.5))
                                    .text_size(px(base_size - 1.0))
                                    .text_color(text_primary())
                                    .child(render_inline_md(cell)),
                            );
                        }
                        table = table.child(r_div);
                    }
                    col = col.child(table);
                }
                RichMdBlock::ListItem { marker, text } => {
                    col = col.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(7.0))
                            .pl(px(6.0))
                            .w_full()
                            .text_size(px(base_size))
                            .line_height(line_h)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .min_w(px(12.0))
                                    .text_color(text_secondary())
                                    .child(marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(text_primary())
                                    .child(render_inline_md(&text)),
                            ),
                    );
                }
                RichMdBlock::Blockquote(text) => {
                    col = col.child(
                        div()
                            .w_full()
                            .pl(px(11.0))
                            .py(px(2.0))
                            .border_l_2()
                            .border_color(border_color())
                            .text_size(px(base_size - 0.5))
                            .line_height(line_h)
                            .text_color(text_secondary())
                            .child(render_inline_md(&text)),
                    );
                }
                RichMdBlock::Rule => {
                    col = col.child(div().my(px(4.0)).h(px(1.0)).w_full().bg(border_subtle()));
                }
                RichMdBlock::Paragraph(text) => {
                    col = col.child(
                        div()
                            .w_full()
                            .text_size(px(base_size))
                            .line_height(line_h)
                            .text_color(text_primary())
                            .child(render_inline_md(&text)),
                    );
                }
            }
        }
        col
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_ws_composer(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_streaming = self.ai_active_request_id.is_some();
        let has_prompt = !self.ai_prompt.trim().is_empty();
        let kb_hosts = self.current_ai_host_ids();
        let has_kb = !kb_hosts.is_empty();
        let kb_count = self.ai_knowledge_total_count;
        let kb_mode = self.ai_knowledge_mode;
        let can_distill = !is_streaming && !self.ai_messages.is_empty();
        let (ctx_used, ctx_window, ctx_pct) =
            estimate_context_usage(&self.ai_messages, &self.ai_profile.model);
        let ctx_ring_pct = (ctx_pct.round().clamp(0.0, 100.0)) as u32;

        div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(14.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_sm()
            .when(has_kb, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .id("ai-ws-kb-open")
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .px(px(4.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                        .text_size(px(11.5))
                                        .text_color(text_secondary())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_ai_knowledge_modal(cx);
                                            cx.notify();
                                        }))
                                        .child("知识文档")
                                        .child(
                                            div()
                                                .text_color(text_primary())
                                                .child(kb_count.to_string()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(text_secondary())
                                                .child("AI 使用"),
                                        )
                                        .child(
                                            div()
                                                .id("ai-ws-kb-mode")
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .h(px(24.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(bg_tertiary())
                                                .border_1()
                                                .border_color(border_color())
                                                .cursor_pointer()
                                                .hover(|s| s.bg(bg_hover()))
                                                .tooltip(crate::ui::make_tooltip(
                                                    "切换知识库 AI 使用模式：关闭 / 只读 / 读写",
                                                ))
                                                .text_size(px(11.0))
                                                .text_color(match kb_mode {
                                                    AiKnowledgeMode::Off => text_secondary(),
                                                    AiKnowledgeMode::Read => text_primary(),
                                                    AiKnowledgeMode::ReadWrite => accent(),
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cycle_ai_knowledge_mode();
                                                    cx.notify();
                                                }))
                                                .child(kb_mode.label())
                                                .child(
                                                    svg()
                                                        .path("icons/chevron-down.svg")
                                                        .size(px(10.0))
                                                        .text_color(icon_muted()),
                                                ),
                                        ),
                                ),
                        )
                        .when(can_distill, |r| {
                            r.child(
                                div()
                                    .id("ai-ws-kb-distill")
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                    .text_size(px(11.5))
                                    .text_color(text_secondary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.distill_ai_conversation_knowledge();
                                        cx.notify();
                                    }))
                                    .child("提炼对话知识"),
                            )
                        }),
                )
            })
            .child(self.input_view(InputId::AiPrompt))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(self.render_ai_model_badge(compact, cx))
                            .when(!compact && ctx_used > 0, |d| {
                                let meter_color = if ctx_pct >= 90.0 {
                                    danger()
                                } else if ctx_pct >= 75.0 {
                                    accent()
                                } else {
                                    text_secondary()
                                };
                                d.child(
                                    div()
                                        .id("ai-ws-ctx-meter")
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.5))
                                        .text_color(meter_color)
                                        .tooltip(crate::ui::make_tooltip(format!(
                                            "约 {ctx_used} / {ctx_window} tokens"
                                        )))
                                        .child(
                                            svg()
                                                .path(SharedString::from(format!(
                                                    "icons/ctx-ring/{ctx_ring_pct}.svg"
                                                )))
                                                .size(px(14.0))
                                                .text_color(meter_color),
                                        )
                                        .child(format!("上下文 {ctx_pct:.1}%")),
                                )
                            })
                            .child(
                                div()
                                    .id("ai-ws-perm-toggle")
                                    .flex()
                                    .items_center()
                                    .gap(px(4.5))
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .tooltip(crate::ui::make_tooltip("切换工具权限：自动执行 / 只读"))
                                    .text_size(px(11.5))
                                    .text_color(
                                        if self.ai_tool_permission == AiToolPermission::ReadOnly {
                                            accent()
                                        } else {
                                            text_secondary()
                                        },
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_tool_permission = match this.ai_tool_permission {
                                            AiToolPermission::AutoExec => AiToolPermission::ReadOnly,
                                            AiToolPermission::ReadOnly => AiToolPermission::AutoExec,
                                        };
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path("icons/shield.svg")
                                            .size(px(12.5))
                                            .text_color(
                                                if self.ai_tool_permission
                                                    == AiToolPermission::ReadOnly
                                                {
                                                    accent()
                                                } else {
                                                    icon_muted()
                                                },
                                            ),
                                    )
                                    .child(if self.ai_tool_permission == AiToolPermission::AutoExec {
                                        if compact { "自动" } else { "自动执行" }
                                    } else {
                                        "只读"
                                    })
                                    .child(
                                        svg()
                                            .path("icons/chevron-down.svg")
                                            .size(px(10.0))
                                            .text_color(icon_muted()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("ai-ws-send-or-stop")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(34.0))
                            .rounded_full()
                            .bg(if is_streaming {
                                bg_active_pill()
                            } else if has_prompt {
                                accent()
                            } else {
                                bg_tertiary()
                            })
                            .hover(|s| {
                                s.bg(if is_streaming {
                                    bg_hover()
                                } else if has_prompt {
                                    accent_hover()
                                } else {
                                    bg_hover()
                                })
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.ai_active_request_id.is_some() {
                                    this.abort_active_ai_request();
                                } else {
                                    this.submit_ai_prompt();
                                    this.set_input_value(InputId::AiPrompt, "", cx);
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
                                    .size(px(15.0))
                                    .text_color(if is_streaming {
                                        danger()
                                    } else if has_prompt {
                                        accent_text()
                                    } else {
                                        text_secondary()
                                    }),
                            ),
                    ),
            )
            .when(self.ai_show_model_picker, |d| {
                d.child(gpui::deferred(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .bottom(px(52.0))
                        .occlude()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(self.render_ai_model_picker(cx)),
                ))
            })
    }

    fn render_ai_scroll_to_bottom(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let max_y = f32::from(self.ai_messages_scroll.max_offset().y);
        let cur_y = (-f32::from(self.ai_messages_scroll.offset().y)).max(0.0);
        if max_y <= 24.0 || max_y - cur_y <= 80.0 {
            return None;
        }
        Some(
            div()
                .id(id)
                .absolute()
                .bottom(px(12.0))
                .right(px(20.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(10.0))
                .h(px(28.0))
                .rounded_full()
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .shadow_md()
                .cursor_pointer()
                .text_size(px(11.5))
                .text_color(text_secondary())
                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let target_max = f32::from(this.ai_messages_scroll.max_offset().y).max(0.0);
                    this.ai_messages_scroll
                        .set_offset(gpui::Point::new(px(0.0), px(-target_max)));
                    cx.notify();
                }))
                .child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .size(px(12.0))
                        .text_color(text_secondary()),
                )
                .child("回到底部"),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_knowledge_modal(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let host_ids = self.current_ai_host_ids();
        let active_host = self.ai_knowledge_host_id.as_deref();
        let mode = self.ai_knowledge_mode;
        let selected_id = self.ai_knowledge_selected_id.as_deref();
        let always = self.ai_knowledge_always_include;
        let has_selected = selected_id.is_some();

        let mut host_tabs = div().flex().flex_wrap().gap(px(4.0));
        for (hi, cid) in host_ids.iter().enumerate() {
            let label = self
                .connections
                .iter()
                .find(|c| &c.profile.id == cid)
                .map_or_else(|| cid.clone(), |c| c.profile.name.clone());
            let is_cur = active_host == Some(cid.as_str());
            let cid_click = cid.clone();
            host_tabs = host_tabs.child(
                div()
                    .id(("kb-host-tab", hi))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(is_cur, |d| {
                        d.bg(bg_active_pill())
                            .text_color(text_primary())
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!is_cur, |d| {
                        d.bg(bg_tertiary()).text_color(text_secondary())
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_knowledge_host_id = Some(cid_click.clone());
                        this.refresh_ai_knowledge();
                        this.new_ai_knowledge_doc(cx);
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut doc_list = div()
            .id("kb-docs-scroll")
            .track_scroll(&self.ai_knowledge_list_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(4.0))
            .overflow_y_scroll();

        if self.ai_knowledge_docs.is_empty() {
            doc_list = doc_list.child(
                div()
                    .py(px(24.0))
                    .text_size(px(11.5))
                    .text_color(text_secondary())
                    .child("暂无知识文档，点击上方新建或用「提炼对话知识」自动生成。"),
            );
        } else {
            for (di, doc) in self.ai_knowledge_docs.iter().enumerate() {
                let is_sel = selected_id == Some(doc.id.as_str());
                let doc_id = doc.id.clone();
                doc_list = doc_list.child(
                    div()
                        .id(("kb-doc-row", di))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .when(is_sel, |d| {
                            d.bg(bg_active_pill()).border_1().border_color(accent())
                        })
                        .when(!is_sel, |d| {
                            d.bg(bg_panel())
                                .border_1()
                                .border_color(border_subtle())
                                .hover(|s| s.bg(bg_hover()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_ai_knowledge_doc(&doc_id, cx);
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
                                        .text_size(px(12.0))
                                        .text_color(text_primary())
                                        .truncate()
                                        .child(doc.title.clone()),
                                )
                                .when(doc.always_include, |d| {
                                    d.child(badge_pill("常驻", accent()))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(text_secondary())
                                .child(format!(
                                    "rev {} · {} 字",
                                    doc.revision,
                                    doc.content.chars().count()
                                )),
                        ),
                );
            }
        }

        let card = div()
            .id("ai-knowledge-modal-card")
            .flex()
            .flex_col()
            .w(px(860.0))
            .h(px(560.0))
            .rounded(px(12.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(16.0))
                    .h(px(46.0))
                    .flex_shrink_0()
                    .bg(bg_panel())
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(text_primary())
                                    .child("服务器知识库"),
                            )
                            .child(host_tabs),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("kb-modal-mode-toggle")
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(bg_tertiary())
                                    .cursor_pointer()
                                    .text_size(px(11.5))
                                    .text_color(match mode {
                                        AiKnowledgeMode::Off => text_secondary(),
                                        AiKnowledgeMode::Read => text_primary(),
                                        AiKnowledgeMode::ReadWrite => accent(),
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cycle_ai_knowledge_mode();
                                        cx.notify();
                                    }))
                                    .child(format!("AI 使用: {}", mode.label())),
                            )
                            .child(
                                icon_btn(
                                    "kb-modal-close",
                                    "icons/close.svg",
                                    26.0,
                                    13.0,
                                    false,
                                    icon_muted(),
                                )
                                .tooltip(crate::ui::make_tooltip("关闭"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ai_knowledge_open = false;
                                    this.blur_inputs(window, cx);
                                    cx.notify();
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(240.0))
                            .flex_shrink_0()
                            .p(px(12.0))
                            .gap(px(8.0))
                            .bg(bg_secondary())
                            .border_r_1()
                            .border_color(border_subtle())
                            .child(
                                div()
                                    .id("kb-new-doc")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(30.0))
                                    .rounded(px(6.0))
                                    .bg(bg_tertiary())
                                    .border_1()
                                    .border_color(border_color())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_ai_knowledge_doc(cx);
                                        cx.notify();
                                    }))
                                    .child("+ 新建文档"),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h_0()
                                    .child(doc_list)
                                    .child(crate::ui::vertical_scrollbar(
                                        "kb-docs-sb",
                                        self.ai_knowledge_list_scroll.clone(),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .p(px(14.0))
                            .gap(px(10.0))
                            .child(self.input_view(InputId::KnowledgeTitle))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("kb-always-include")
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .bg(if always {
                                                bg_active_pill()
                                            } else {
                                                bg_tertiary()
                                            })
                                            .text_size(px(11.5))
                                            .text_color(if always {
                                                accent()
                                            } else {
                                                text_secondary()
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.ai_knowledge_always_include =
                                                    !this.ai_knowledge_always_include;
                                                cx.notify();
                                            }))
                                            .child(if always {
                                                "始终注入上下文: 开"
                                            } else {
                                                "始终注入上下文: 关"
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .when(has_selected, |d| {
                                                d.child(
                                                    div()
                                                        .id("kb-delete-doc")
                                                        .px(px(10.0))
                                                        .py(px(4.0))
                                                        .rounded(px(5.0))
                                                        .bg(bg_tertiary())
                                                        .cursor_pointer()
                                                        .text_size(px(11.5))
                                                        .text_color(danger())
                                                        .hover(|s| s.bg(bg_hover()))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.delete_ai_knowledge_doc(cx);
                                                        }))
                                                        .child("删除"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id("kb-save-doc")
                                                    .px(px(14.0))
                                                    .py(px(4.0))
                                                    .rounded(px(5.0))
                                                    .bg(accent())
                                                    .cursor_pointer()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(accent_text())
                                                    .hover(|s| s.opacity(0.9))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.save_ai_knowledge_doc(cx);
                                                    }))
                                                    .child("保存"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(self.input_view(InputId::KnowledgeContent)),
                            ),
                    ),
            );

        crate::ui::modal_backdrop("ai-knowledge-modal-backdrop").child(card)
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

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_background_task_float(
        &self,
        id_prefix: &'static str,
        bottom_px: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let is_running = self.ai_active_request_id.is_some();
        let mut runs: Vec<&AiToolRunItem> = self
            .ai_messages
            .iter()
            .rev()
            .flat_map(|m| m.tool_runs.iter().rev())
            .collect();
        if !is_running && runs.is_empty() {
            return None;
        }
        // Keep running tasks at the top, followed by most recent finished tasks.
        runs.sort_by_key(|r| i32::from(r.status != AiToolRunStatus::Running));
        runs.truncate(8);

        let running_count = self.ai_running_task_count();
        let has_error = runs.iter().any(|r| r.is_error);

        let mut container = div()
            .absolute()
            .right(px(16.0))
            .bottom(px(bottom_px))
            .flex()
            .flex_col()
            .items_end()
            .gap(px(8.0))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });

        if self.ai_task_panel_open {
            let mut body = div()
                .id(SharedString::from(format!("{id_prefix}-body")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(8.0))
                .gap(px(6.0));

            if is_running && runs.is_empty() {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(8.0))
                        .py(px(8.0))
                        .rounded(px(6.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_subtle())
                        .child(div().size(px(6.0)).rounded_full().bg(accent()))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(text_primary())
                                .child("AI 正在生成响应…"),
                        ),
                );
            } else {
                for (r_idx, run) in runs.iter().enumerate() {
                    let (action_label, hint) = format_tool_run_display(run);
                    let hint_line = hint.split_whitespace().collect::<Vec<_>>().join(" ");
                    let (dot_color, status_label) = match run.status {
                        AiToolRunStatus::Running => (accent(), "执行中"),
                        AiToolRunStatus::Done => (success(), "完成"),
                        AiToolRunStatus::Error => (danger(), "失败"),
                    };
                    body = body.child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-row-{r_idx}")))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .p(px(8.0))
                            .rounded(px(6.0))
                            .bg(bg_panel())
                            .border_1()
                            .border_color(border_subtle())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(dot_color),
                                    )
                                    .when(!run.host_label.is_empty(), |d| {
                                        d.child(
                                            div().flex_shrink_0().child(badge_pill(
                                                run.host_label.clone(),
                                                text_secondary(),
                                            )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(text_primary())
                                            .child(action_label),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.5))
                                            .text_color(dot_color)
                                            .child(status_label),
                                    ),
                            )
                            .when(!hint_line.is_empty(), |d| {
                                d.child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .font_family(metrics::mono_font())
                                        .text_size(px(10.5))
                                        .text_color(text_secondary())
                                        .child(hint_line),
                                )
                            }),
                    );
                }
            }

            let popover = div()
                .flex()
                .flex_col()
                .w(px(320.0))
                .max_h(px(320.0))
                .rounded(px(10.0))
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .shadow_lg()
                .overflow_hidden()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(border_subtle())
                        .flex_shrink_0()
                        .child(
                            svg()
                                .path("icons/background-tasks.svg")
                                .size(px(13.0))
                                .text_color(if is_running { accent() } else { icon_muted() }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child("后台任务"),
                        )
                        .when(running_count > 0, |d| {
                            d.child(badge_pill(format!("{running_count} 运行中"), accent()))
                        })
                        .child(div().flex_1())
                        .when(is_running, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-stop")))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(danger())
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .text_color(danger())
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.abort_active_ai_request();
                                        cx.notify();
                                    }))
                                    .child("停止"),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-close")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(20.0))
                                .rounded(px(4.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ai_task_panel_open = false;
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/close.svg")
                                        .size(px(11.0))
                                        .text_color(text_secondary()),
                                ),
                        ),
                )
                .child(body);

            container = container.child(popover);
        }

        let trigger = div()
            .id(SharedString::from(format!("{id_prefix}-trigger")))
            .relative()
            .flex()
            .items_center()
            .gap(px(5.0))
            .h(px(34.0))
            .px(px(10.0))
            .rounded_full()
            .bg(bg_secondary())
            .border_1()
            .border_color(if is_running {
                accent()
            } else {
                border_color()
            })
            .shadow_md()
            .cursor_pointer()
            .hover(|s| s.bg(bg_hover()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai_task_panel_open = !this.ai_task_panel_open;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/background-tasks.svg")
                    .size(px(15.0))
                    .text_color(if is_running {
                        accent()
                    } else if has_error {
                        danger()
                    } else {
                        text_secondary()
                    }),
            )
            .when(running_count > 0, |d| {
                d.child(
                    div()
                        .min_w(px(16.0))
                        .h(px(16.0))
                        .px(px(4.0))
                        .rounded_full()
                        .bg(accent())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(accent_text())
                        .child(if running_count > 99 {
                            "99+".to_owned()
                        } else {
                            running_count.to_string()
                        }),
                )
            });

        Some(container.child(trigger).into_any_element())
    }

    pub(crate) fn render_ai_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let header = self.render_ai_header(cx);
        let threads_card = self.ai_show_threads.then(|| {
            div()
                .px(px(12.0))
                .pt(px(8.0))
                .child(self.render_ai_threads_panel(cx))
                .into_any_element()
        });
        let config_card = self.ai_show_config.then(|| {
            div()
                .px(px(12.0))
                .pt(px(8.0))
                .child(self.render_ai_config_panel(cx))
                .into_any_element()
        });

        let total_msgs = self.ai_messages.len();
        let start_idx = total_msgs.saturating_sub(self.ai_messages_limit);

        let mut inner = div()
            .flex()
            .flex_col()
            .w_full()
            .px(px(14.0))
            .py(px(12.0))
            .gap(px(14.0));

        if total_msgs == 0 {
            inner = inner.child(Self::render_ai_empty_state(cx));
        } else {
            if start_idx > 0 {
                inner = inner.child(
                    div()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("ai-drawer-load-more-msgs")
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded_full()
                                .bg(bg_panel())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                                .text_size(px(11.0))
                                .text_color(text_secondary())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ai_messages_limit += 30;
                                    cx.notify();
                                }))
                                .child(format!("加载更早的 {start_idx} 条消息")),
                        ),
                );
            }
            for (idx, msg) in self.ai_messages.iter().enumerate().skip(start_idx) {
                let is_last = idx + 1 == total_msgs;
                inner = inner.child(self.render_ai_ws_message(idx, msg, is_last, true, cx));
            }
        }

        let scroll_btn = self.render_ai_scroll_to_bottom("ai-drawer-scroll-bottom", cx);
        let float_bottom = if scroll_btn.is_some() { 52.0 } else { 14.0 };
        let msg_area = div()
            .relative()
            .flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .child(
                div()
                    .id("ai-messages-scroll")
                    .track_scroll(&self.ai_messages_scroll)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .h_full()
                    .overflow_y_scroll()
                    .child(inner),
            )
            .child(crate::ui::vertical_scrollbar(
                "ai-drawer-messages-sb",
                self.ai_messages_scroll.clone(),
            ))
            .when_some(scroll_btn, gpui::ParentElement::child)
            .when_some(
                self.render_ai_background_task_float("ai-drawer-task", float_bottom, cx),
                gpui::ParentElement::child,
            );

        let composer = div()
            .flex_shrink_0()
            .px(px(12.0))
            .pt(px(6.0))
            .pb(px(12.0))
            .child(self.render_ai_ws_composer(true, cx));

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .child(header)
            .children(threads_card)
            .children(config_card)
            .child(msg_area)
            .child(composer)
    }

    fn render_ai_model_badge(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let model_label = if self.ai_profile.model.trim().is_empty() {
            "未配置模型".to_owned()
        } else {
            self.ai_profile.model.clone()
        };

        div()
            .id("ai-model-badge")
            .flex()
            .items_center()
            .gap(px(4.5))
            .max_w(px(if compact { 126.0 } else { 190.0 }))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .when(self.ai_show_model_picker, |d| d.bg(bg_active_pill()))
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
                    .truncate()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if self.ai_show_model_picker {
                        accent()
                    } else {
                        text_primary()
                    })
                    .child(model_label),
            )
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(px(10.5))
                    .flex_shrink_0()
                    .text_color(if self.ai_show_model_picker {
                        accent()
                    } else {
                        icon_muted()
                    }),
            )
    }

    fn render_ai_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self
            .ai_threads
            .iter()
            .find(|t| t.scope_id == self.ai_active_scope_id && t.id == self.ai_active_thread_id)
            .map(|t| t.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("AI 助手")
            .to_owned();
        let active_conn_id = self
            .active_session_idx
            .and_then(|i| self.sessions.get(i))
            .map(|s| s.connection_id.clone());

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .h(px(44.0))
            .flex_shrink_0()
            .px(px(14.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        icon_btn(
                            "ai-drawer-expand",
                            "icons/ai-chat.svg",
                            22.0,
                            13.5,
                            false,
                            icon_muted(),
                        )
                        .tooltip(crate::ui::make_tooltip("在独立 AI 会话中打开"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let hosts = active_conn_id.clone().map(|id| vec![id]);
                            this.open_ai_workspace(hosts);
                            this.focus_input(InputId::AiPrompt, window, cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(text_primary())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .child(self.render_ai_header_actions(cx))
    }

    #[allow(clippy::too_many_lines)]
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
            .child(
                icon_btn(
                    "ai-drawer-close",
                    "icons/close.svg",
                    22.0,
                    12.5,
                    false,
                    text_secondary(),
                )
                .tooltip(crate::ui::make_tooltip("关闭 AI 助手"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_ai_drawer();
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

    #[allow(clippy::too_many_lines)]
    fn render_ai_model_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cur_proto = self.ai_profile.protocol;
        let proto_options: Vec<(AiProtocol, &'static str)> = if cur_proto == AiProtocol::Anthropic {
            vec![
                (AiProtocol::OpenAiChat, "Chat Completions"),
                (AiProtocol::OpenAiResponses, "Responses"),
                (AiProtocol::Anthropic, "Anthropic"),
            ]
        } else {
            vec![
                (AiProtocol::OpenAiChat, "Chat Completions"),
                (AiProtocol::OpenAiResponses, "Responses"),
            ]
        };

        let mut proto_section = div().flex().flex_col().child(
            div()
                .px(px(12.0))
                .py(px(4.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_secondary())
                .child("本会话接口"),
        );
        for (idx, (proto, label)) in proto_options.into_iter().enumerate() {
            let active = cur_proto == proto;
            proto_section = proto_section.child(
                div()
                    .id(("ai-picker-proto", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai_profile.protocol = proto;
                        this.ai_show_model_picker = false;
                        match this.backend.save_ai_profile(&this.ai_profile) {
                            Ok(()) => {
                                this.ai_provider_groups = this.backend.load_ai_provider_groups();
                                this.status_line = format!("已切换接口：{label}");
                            }
                            Err(err) => {
                                this.status_line = format!("保存接口失败: {err}");
                            }
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font_family(metrics::mono_font())
                            .text_size(px(12.0))
                            .text_color(text_primary())
                            .child(label),
                    )
                    .when(active, |d| {
                        d.child(
                            svg()
                                .path("icons/check.svg")
                                .size(px(13.0))
                                .flex_shrink_0()
                                .text_color(text_primary()),
                        )
                    }),
            );
        }

        let has_grouped_models = self.ai_provider_groups.iter().any(|g| !g.models.is_empty());
        let mut models_scroll = div()
            .id("ai-picker-models-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();

        if has_grouped_models {
            let mut row_seq = 0usize;
            let mut first_group = true;
            for group in &self.ai_provider_groups {
                if group.models.is_empty() {
                    continue;
                }
                if !first_group {
                    models_scroll = models_scroll.child(
                        div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(border_subtle()),
                    );
                }
                first_group = false;
                models_scroll = models_scroll.child(
                    div()
                        .px(px(12.0))
                        .pt(px(4.0))
                        .pb(px(3.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text_secondary())
                        .child(group.name.clone()),
                );
                for model in &group.models {
                    let provider_id = group.id.clone();
                    let model_id = model.clone();
                    let active = group.is_active && self.ai_profile.model == *model;
                    let item_id = row_seq;
                    row_seq += 1;
                    models_scroll = models_scroll.child(
                        div()
                            .id(("ai-picker-model", item_id))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai_show_model_picker = false;
                                match this
                                    .backend
                                    .switch_ai_provider_model(&provider_id, &model_id)
                                {
                                    Ok(profile) => {
                                        this.ai_profile = profile;
                                        this.set_input_value(
                                            InputId::AiModel,
                                            model_id.clone(),
                                            cx,
                                        );
                                        this.ai_provider_groups =
                                            this.backend.load_ai_provider_groups();
                                        this.ai_discovered_models =
                                            this.backend.load_ai_configured_models();
                                        this.status_line = format!("已切换模型：{model_id}");
                                    }
                                    Err(err) => {
                                        this.status_line = format!("保存模型失败: {err}");
                                    }
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(metrics::mono_font())
                                    .text_size(px(12.0))
                                    .text_color(text_primary())
                                    .child(model.clone()),
                            )
                            .when(active, |d| {
                                d.child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(px(13.0))
                                        .flex_shrink_0()
                                        .text_color(text_primary()),
                                )
                            }),
                    );
                }
            }
        } else if !self.ai_discovered_models.is_empty() {
            models_scroll = models_scroll.child(
                div()
                    .px(px(12.0))
                    .pt(px(4.0))
                    .pb(px(3.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_secondary())
                    .child("可用模型"),
            );
            for (idx, model) in self.ai_discovered_models.iter().enumerate() {
                let model_id = model.clone();
                let active = self.ai_profile.model == *model;
                models_scroll = models_scroll.child(
                    div()
                        .id(("ai-picker-model-fb", idx))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .px(px(12.0))
                        .py(px(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ai_profile.model.clone_from(&model_id);
                            this.set_input_value(InputId::AiModel, model_id.clone(), cx);
                            this.ai_show_model_picker = false;
                            match this.backend.save_ai_profile(&this.ai_profile) {
                                Ok(()) => {
                                    this.ai_provider_groups =
                                        this.backend.load_ai_provider_groups();
                                    this.status_line = format!("已切换模型：{model_id}");
                                }
                                Err(err) => {
                                    this.status_line = format!("保存模型失败: {err}");
                                }
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(metrics::mono_font())
                                .text_size(px(12.0))
                                .text_color(text_primary())
                                .child(model.clone()),
                        )
                        .when(active, |d| {
                            d.child(
                                svg()
                                    .path("icons/check.svg")
                                    .size(px(13.0))
                                    .flex_shrink_0()
                                    .text_color(text_primary()),
                            )
                        }),
                );
            }
        } else {
            models_scroll = models_scroll.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(11.0))
                    .text_color(text_secondary())
                    .child("暂无模型列表，点击下方拉取或设置"),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(px(240.0))
            .max_h(px(360.0))
            .py(px(6.0))
            .rounded(px(12.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .overflow_hidden()
            .child(proto_section)
            .child(div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(border_subtle()))
            .child(models_scroll)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .mt(px(4.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("ai-picker-refresh-models")
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                "正在拉取模型列表…".clone_into(&mut this.status_line);
                                this.backend.discover_ai_models(this.ai_profile.clone());
                                cx.notify();
                            }))
                            .child("拉取模型"),
                    )
                    .child(
                        div()
                            .id("ai-picker-open-cfg")
                            .px(px(6.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                            .text_size(px(11.0))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_show_model_picker = false;
                                this.ai_show_config = true;
                                cx.notify();
                            }))
                            .child("设置"),
                    ),
            )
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
                        let payload = if trimmed.contains('\n') {
                            format!("\x1b[200~{trimmed}\x1b[201~")
                        } else {
                            trimmed.to_owned()
                        };
                        if this.send_bytes_to_focused_terminal(Bytes::from(payload.into_bytes())) {
                            "已填入终端".clone_into(&mut this.status_line);
                        } else {
                            "没有可写入的活跃 SSH 终端".clone_into(&mut this.status_line);
                        }
                        this.ai_confirm_exec_key = None;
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
                            if this.send_bytes_to_focused_terminal(Bytes::from(payload.into_bytes()))
                            {
                                "已在终端执行命令".clone_into(&mut this.status_line);
                            } else {
                                "没有可执行的活跃 SSH 终端".clone_into(&mut this.status_line);
                            }
                            this.ai_confirm_exec_key = None;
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
            .rounded(px(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .bg(bg_panel())
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .font_family(metrics::mono_font())
                            .text_size(px(10.5))
                            .text_color(text_secondary())
                            .child(lang_label),
                    )
                    .child(self.render_ai_code_actions(msg_idx, block_idx, code, cx)),
            )
            .child(
                div()
                    .px(px(12.0))
                    .py(px(9.0))
                    .font_family(metrics::mono_font())
                    .text_size(px(11.5))
                    .line_height(px(18.0))
                    .text_color(text_primary())
                    .child(code_display),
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
                            this.ai_provider_groups = this.backend.load_ai_provider_groups();
                            this.ai_discovered_models = this.backend.load_ai_configured_models();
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

    #[test]
    fn parses_inline_markdown_bold_code_and_links() {
        use super::{InlineSpanKind, parse_inline_markdown};
        let (plain, spans) =
            parse_inline_markdown("中文 **重要** 和 `CHECK TABLE` 见 [文档](https://a.test)");
        assert_eq!(plain, "中文 重要 和 CHECK TABLE 见 文档");
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].1, InlineSpanKind::Bold);
        assert_eq!(&plain[spans[0].0.clone()], "重要");
        assert_eq!(spans[1].1, InlineSpanKind::Code);
        assert_eq!(&plain[spans[1].0.clone()], "CHECK TABLE");
        assert_eq!(spans[2].1, InlineSpanKind::Link);
        assert_eq!(&plain[spans[2].0.clone()], "文档");
    }

    #[test]
    fn parses_markdown_headings_lists_and_tables() {
        use super::{RichMdBlock, parse_rich_markdown};
        let src = "## 总览\n- 第一项\n1. 编号项\n\n| 时间 | 状态 |\n|---|---|\n| 10:00 | OK |";
        let blocks = parse_rich_markdown(src);
        assert_eq!(blocks.len(), 4);
        assert_eq!(
            blocks[0],
            RichMdBlock::Heading {
                level: 2,
                text: "总览".to_owned(),
            }
        );
        assert_eq!(
            blocks[1],
            RichMdBlock::ListItem {
                marker: "•".to_owned(),
                text: "第一项".to_owned(),
            }
        );
        assert_eq!(
            blocks[2],
            RichMdBlock::ListItem {
                marker: "1.".to_owned(),
                text: "编号项".to_owned(),
            }
        );
        assert_eq!(
            blocks[3],
            RichMdBlock::Table {
                headers: vec!["时间".to_owned(), "状态".to_owned()],
                rows: vec![vec!["10:00".to_owned(), "OK".to_owned()]],
            }
        );
    }

    #[test]
    fn parses_nested_code_inside_bold() {
        use super::{InlineSpanKind, parse_inline_markdown};
        let (plain, spans) =
            parse_inline_markdown("**不建议直接开 `innodb_force_recovery` 风险很高**");
        assert_eq!(plain, "不建议直接开 innodb_force_recovery 风险很高");
        assert!(!plain.contains('`'));
        assert!(!plain.contains("**"));
        assert!(spans.iter().any(|(_, k)| *k == InlineSpanKind::BoldCode));
        assert!(spans.iter().any(|(_, k)| *k == InlineSpanKind::Bold));
        // Ensure strictly non-overlapping, sorted spans for StyledText.
        let mut prev_end = 0usize;
        for (r, _) in &spans {
            assert!(r.start >= prev_end && r.start < r.end);
            assert!(plain.is_char_boundary(r.start) && plain.is_char_boundary(r.end));
            prev_end = r.end;
        }
    }

    #[test]
    fn formats_tool_run_display_with_human_labels_and_json_hints() {
        use super::{AiToolRunItem, AiToolRunStatus, format_tool_run_display};
        let run = AiToolRunItem {
            id: "r1".to_owned(),
            name: "exec".to_owned(),
            args: r#"{"command":"systemctl status nginx","timeout":10}"#.to_owned(),
            host_label: "10.0.0.1".to_owned(),
            output: String::new(),
            status: AiToolRunStatus::Done,
            is_error: false,
        };
        assert_eq!(
            format_tool_run_display(&run),
            ("执行命令".to_owned(), "systemctl status nginx".to_owned())
        );

        let read_run = AiToolRunItem {
            id: "r2".to_owned(),
            name: "read_file".to_owned(),
            args: r#"{"remotePath":"/etc/hosts"}"#.to_owned(),
            host_label: String::new(),
            output: String::new(),
            status: AiToolRunStatus::Done,
            is_error: false,
        };
        assert_eq!(
            format_tool_run_display(&read_run),
            ("读取文件".to_owned(), "/etc/hosts".to_owned())
        );

        let fallback_run = AiToolRunItem {
            id: "r3".to_owned(),
            name: "custom_mcp_tool".to_owned(),
            args: "raw arg text".to_owned(),
            host_label: String::new(),
            output: String::new(),
            status: AiToolRunStatus::Done,
            is_error: false,
        };
        assert_eq!(
            format_tool_run_display(&fallback_run),
            ("custom_mcp_tool".to_owned(), "raw arg text".to_owned())
        );
    }

    #[test]
    fn estimates_ai_context_usage_from_actual_and_fallback() {
        use super::{AiChatBubble, AiRole, AiUsage, estimate_context_usage};
        use std::collections::HashSet;

        let empty = estimate_context_usage(&[], "deepseek-chat");
        assert_eq!(empty.0, 0);
        assert_eq!(empty.1, 64_000);

        let fallback_msgs = vec![AiChatBubble {
            role: AiRole::User,
            content: "a".repeat(200),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: HashSet::new(),
            expanded_steps: HashSet::new(),
            usage: None,
            streaming: false,
        }];
        let (used, win, pct) = estimate_context_usage(&fallback_msgs, "claude-sonnet-4");
        assert_eq!(used, 100);
        assert_eq!(win, 200_000);
        assert!(pct > 0.0 && pct < 1.0);

        let actual_msgs = vec![AiChatBubble {
            role: AiRole::Assistant,
            content: "ok".to_owned(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: HashSet::new(),
            expanded_steps: HashSet::new(),
            usage: Some(AiUsage {
                input_tokens: Some(400),
                output_tokens: Some(100),
                total_tokens: Some(500),
            }),
            streaming: false,
        }];
        let (used2, win2, _) = estimate_context_usage(&actual_msgs, "gemini-2.5-pro");
        assert_eq!(used2, 500);
        assert_eq!(win2, 1_000_000);
    }

    #[test]
    fn ai_process_step_expansion_is_independent_from_group_expansion() {
        use super::{AiChatBubble, AiRole};
        use std::collections::HashSet;

        let mut msg = AiChatBubble {
            role: AiRole::Assistant,
            content: String::new(),
            reasoning: String::new(),
            tool_runs: Vec::new(),
            segments: Vec::new(),
            expanded_segments: HashSet::new(),
            expanded_steps: HashSet::new(),
            usage: None,
            streaming: false,
        };
        let group_key = 0usize;
        let step_key = group_key; // offset == 0 collides if stored in the same set
        msg.expanded_segments.insert(group_key);
        assert!(msg.expanded_segments.contains(&group_key));
        assert!(!msg.expanded_steps.contains(&step_key));

        msg.expanded_steps.insert(step_key);
        assert!(msg.expanded_segments.contains(&group_key));
        assert!(msg.expanded_steps.contains(&step_key));

        msg.expanded_steps.remove(&step_key);
        assert!(msg.expanded_segments.contains(&group_key));
        assert!(!msg.expanded_steps.contains(&step_key));
    }
}
