use crate::app::LiteConnectGpuiApp;
use crate::backend::{
    AiChatSegment, AiKnowledgeMode, AiToolPermission, AiToolRunItem, AiToolRunStatus,
};
use crate::inputs::InputId;
use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_primary,
    bg_secondary, bg_tertiary, border_color, border_subtle, danger, icon_muted, success,
    text_primary, text_secondary,
};
use crate::ui::metrics;
use crate::ui::spx;
use crate::ui::{badge_pill, icon_btn, make_tooltip, pill_btn};
use bytes::Bytes;
use gpui::{
    ClipboardItem, Context, FontStyle, FontWeight, HighlightStyle, SharedString, StyledText,
    UnderlineStyle, div, prelude::*, px, svg,
};
use lc_ai::{AiProtocol, AiRole, AiUsage};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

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

pub use crate::backend::AiThreadSummary;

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
    Heading {
        level: u8,
        text: String,
    },
    Code {
        lang: String,
        code: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    ListItem {
        marker: String,
        text: String,
    },
    Blockquote(String),
    Rule,
    Paragraph(String),
}

#[derive(Debug, Clone)]
struct ParsedInlineText {
    plain: SharedString,
    spans: Vec<(Range<usize>, InlineSpanKind)>,
}

impl ParsedInlineText {
    fn parse(text: &str) -> Self {
        let (plain, spans) = parse_inline_markdown(text);
        Self {
            plain: SharedString::from(plain),
            spans,
        }
    }
}

#[derive(Debug, Clone)]
enum CachedRichMdBlock {
    Heading {
        level: u8,
        inline: ParsedInlineText,
    },
    Code {
        lang: String,
        code: String,
    },
    Table {
        headers: Vec<ParsedInlineText>,
        rows: Vec<Vec<ParsedInlineText>>,
    },
    ListItem {
        marker: SharedString,
        inline: ParsedInlineText,
    },
    Blockquote(ParsedInlineText),
    Rule,
    Paragraph(ParsedInlineText),
}

struct MdCacheEntry {
    source: String,
    blocks: Arc<Vec<CachedRichMdBlock>>,
    last_used: u64,
}

#[derive(Default)]
struct MdCacheState {
    tick: u64,
    entries: HashMap<(usize, u64), MdCacheEntry>,
}

const MD_CACHE_MAX_ENTRIES: usize = 256;

thread_local! {
    static RICH_MD_CACHE: RefCell<MdCacheState> = RefCell::new(MdCacheState::default());
}

fn hash_md_key(content: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    (content.len(), hasher.finish())
}

fn compile_cached_rich_markdown(content: &str) -> Vec<CachedRichMdBlock> {
    parse_rich_markdown(content)
        .into_iter()
        .map(|block| match block {
            RichMdBlock::Heading { level, text } => CachedRichMdBlock::Heading {
                level,
                inline: ParsedInlineText::parse(&text),
            },
            RichMdBlock::Code { lang, code } => CachedRichMdBlock::Code { lang, code },
            RichMdBlock::Table { headers, rows } => CachedRichMdBlock::Table {
                headers: headers.iter().map(|h| ParsedInlineText::parse(h)).collect(),
                rows: rows
                    .iter()
                    .map(|r| r.iter().map(|c| ParsedInlineText::parse(c)).collect())
                    .collect(),
            },
            RichMdBlock::ListItem { marker, text } => CachedRichMdBlock::ListItem {
                marker: SharedString::from(marker),
                inline: ParsedInlineText::parse(&text),
            },
            RichMdBlock::Blockquote(text) => {
                CachedRichMdBlock::Blockquote(ParsedInlineText::parse(&text))
            }
            RichMdBlock::Rule => CachedRichMdBlock::Rule,
            RichMdBlock::Paragraph(text) => {
                CachedRichMdBlock::Paragraph(ParsedInlineText::parse(&text))
            }
        })
        .collect()
}

fn cached_rich_markdown(content: &str) -> Arc<Vec<CachedRichMdBlock>> {
    let key = hash_md_key(content);
    RICH_MD_CACHE.with(|cell| {
        let mut state = cell.borrow_mut();
        state.tick = state.tick.wrapping_add(1);
        let tick = state.tick;
        if let Some(entry) = state.entries.get_mut(&key)
            && entry.source == content
        {
            entry.last_used = tick;
            return Arc::clone(&entry.blocks);
        }
        let blocks = Arc::new(compile_cached_rich_markdown(content));
        if state.entries.len() >= MD_CACHE_MAX_ENTRIES {
            let mut order: Vec<((usize, u64), u64)> = state
                .entries
                .iter()
                .map(|(k, v)| (*k, v.last_used))
                .collect();
            order.sort_unstable_by_key(|(_, ts)| *ts);
            let evict_count = order.len() / 2;
            for (k, _) in order.into_iter().take(evict_count) {
                state.entries.remove(&k);
            }
        }
        state.entries.insert(
            key,
            MdCacheEntry {
                source: content.to_owned(),
                blocks: Arc::clone(&blocks),
                last_used: tick,
            },
        );
        blocks
    })
}

fn push_bold_inner(inner: &str, out: &mut String, spans: &mut Vec<(Range<usize>, InlineSpanKind)>) {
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

fn clamp_char_boundary(text: &str, idx: usize) -> usize {
    let mut i = idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn word_bounds_at(text: &str, byte_ix: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(text, byte_ix).min(text.len());
    let classify = |ch: char| -> u8 {
        if ch.is_whitespace() {
            0
        } else if ch.is_alphanumeric() || ch == '_' || ch == '-' || ch == '.' {
            1
        } else if !ch.is_ascii() {
            2
        } else {
            3
        }
    };
    let anchor_ch = text[idx..]
        .chars()
        .next()
        .or_else(|| text[..idx].chars().next_back());
    let Some(anchor_ch) = anchor_ch else {
        return 0..0;
    };
    let target_kind = classify(anchor_ch);
    let mut start = idx;
    for (off, ch) in text[..idx].char_indices().rev() {
        if classify(ch) == target_kind {
            start = off;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (off, ch) in text[idx..].char_indices() {
        if classify(ch) == target_kind {
            end = idx + off + ch.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

fn merge_selection_highlight(
    base: Vec<(Range<usize>, HighlightStyle)>,
    sel: Option<Range<usize>>,
    sel_bg: gpui::Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(sel) = sel.filter(|r| r.start < r.end) else {
        return base;
    };
    let mut out = Vec::with_capacity(base.len() + 3);
    let mut cursor = sel.start;
    for (range, style) in base {
        if range.end <= sel.start || range.start >= sel.end {
            if range.start >= sel.end && cursor < sel.end {
                out.push((
                    cursor..sel.end,
                    HighlightStyle {
                        background_color: Some(sel_bg),
                        ..Default::default()
                    },
                ));
                cursor = sel.end;
            }
            out.push((range, style));
            continue;
        }
        // Part before selection
        if range.start < sel.start {
            out.push((range.start..sel.start, style));
        }
        // Unstyled gap inside selection before this span
        let ov_start = range.start.max(sel.start);
        if cursor < ov_start {
            out.push((
                cursor..ov_start,
                HighlightStyle {
                    background_color: Some(sel_bg),
                    ..Default::default()
                },
            ));
        }
        // Overlapping part inside selection
        let ov_end = range.end.min(sel.end);
        if ov_start < ov_end {
            let mut merged_style = style;
            merged_style.background_color = Some(sel_bg);
            out.push((ov_start..ov_end, merged_style));
            cursor = ov_end;
        }
        // Part after selection
        if range.end > sel.end {
            out.push((sel.end..range.end, style));
        }
    }
    if cursor < sel.end {
        out.push((
            cursor..sel.end,
            HighlightStyle {
                background_color: Some(sel_bg),
                ..Default::default()
            },
        ));
    }
    out
}

fn ai_sel_key(a: u64, b: u64, c: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for v in [a, b, c] {
        h ^= v;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn inline_md_highlights(inline: &ParsedInlineText) -> Vec<(Range<usize>, HighlightStyle)> {
    inline
        .spans
        .iter()
        .map(|(range, kind)| {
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
            (range.clone(), style)
        })
        .collect()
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
        if let Some(rest) = trimmed
            .strip_prefix("> ")
            .or_else(|| trimmed.strip_prefix('>'))
        {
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
        .find_map(|m| {
            m.usage
                .as_ref()
                .and_then(|u| u.total_tokens)
                .filter(|&t| t > 0)
        })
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

impl LiteConnectGpuiApp {
    /// First tool call of the active request that is waiting for the user's approval.
    pub(crate) fn pending_ai_approval(&self) -> Option<&AiToolRunItem> {
        self.ai.active_request_id.as_ref()?;
        self.ai
            .messages
            .last()?
            .tool_runs
            .iter()
            .find(|r| r.status == AiToolRunStatus::AwaitingApproval)
    }

    /// Changes the tool permission, including for a request that is already running:
    /// the next tool call uses the new mode, and a call waiting for approval is
    /// answered right away when the new mode makes the question moot.
    pub(crate) fn set_ai_tool_permission(&mut self, permission: AiToolPermission) {
        self.ai.tool_permission = permission;
        self.backend.set_ai_live_permission(permission);
        let decision = match permission {
            AiToolPermission::AutoExec => Some(crate::backend::AiToolApproval::Allow),
            AiToolPermission::ReadOnly => Some(crate::backend::AiToolApproval::Reject),
            AiToolPermission::Ask => None,
        };
        if let Some(decision) = decision
            && let Some(id) = self.pending_ai_approval().map(|r| r.id.clone())
        {
            self.answer_ai_approval(&id, decision);
        }
    }
    pub(crate) fn answer_ai_approval(
        &mut self,
        run_id: &str,
        decision: crate::backend::AiToolApproval,
    ) {
        let delivered = self.backend.resolve_ai_tool_approval(run_id, decision);
        if let Some(run) = self
            .ai
            .messages
            .last_mut()
            .and_then(|m| m.tool_runs.iter_mut().find(|r| r.id == run_id))
        {
            run.status = match decision {
                crate::backend::AiToolApproval::Reject => {
                    run.is_error = true;
                    "用户拒绝执行".clone_into(&mut run.output);
                    AiToolRunStatus::Error
                }
                _ if delivered => AiToolRunStatus::Running,
                _ => {
                    run.is_error = true;
                    "请求已结束".clone_into(&mut run.output);
                    AiToolRunStatus::Error
                }
            };
        }
    }

    /// The AI panel is on screen, so approvals show as a card above its composer
    /// (Electron `AiToolApprovals`). Otherwise they fall back to a modal.
    pub(crate) fn ai_approval_inline(&self) -> bool {
        !self.show_settings
            && self.app_mode == crate::app::AppMode::Ssh
            && (self.ai.workspace_active || self.ai_drawer_active())
    }

    /// Approval waiting in a modal (AI panel hidden); blocks terminal input and Esc rejects it.
    pub(crate) fn pending_ai_approval_modal(&self) -> Option<&AiToolRunItem> {
        self.pending_ai_approval()
            .filter(|_| !self.ai_approval_inline())
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_approval_card(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let run = self.pending_ai_approval()?;
        let (action_label, _) = format_tool_run_display(run);
        let detail = approval_detail(run);
        let id_allow = run.id.clone();
        let id_all = run.id.clone();
        let id_reject = run.id.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(spx(6.0))
                .w_full()
                .px(spx(10.0))
                .py(spx(8.0))
                .rounded(spx(10.0))
                .bg(bg_secondary())
                .border_1()
                .border_color(gpui::Hsla::from(accent()).alpha(0.55))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(spx(6.0))
                        .min_w_0()
                        .when(!run.host_label.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(spx(5.0))
                                    .rounded(spx(4.0))
                                    .bg(bg_tertiary())
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .child(run.host_label.clone()),
                            )
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(spx(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary())
                                .child(action_label),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(spx(11.0))
                                .text_color(text_secondary())
                                .child("可能修改服务器，确认后才会执行"),
                        ),
                )
                .child(
                    div()
                        .id("ai-approval-inline-detail")
                        .max_h(spx(150.0))
                        .overflow_y_scroll()
                        .px(spx(8.0))
                        .py(spx(6.0))
                        .rounded(spx(6.0))
                        .bg(bg_primary())
                        .font_family(metrics::mono_font())
                        .text_size(spx(11.5))
                        .text_color(text_primary())
                        .child(detail),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(spx(6.0))
                        .child(
                            crate::ui::Button::new("ai-approval-inline-reject", "拒绝")
                                .variant(crate::ui::ButtonVariant::Ghost)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_ai_approval(
                                        &id_reject,
                                        crate::backend::AiToolApproval::Reject,
                                    );
                                    cx.notify();
                                })),
                        )
                        .child(
                            crate::ui::Button::new("ai-approval-inline-all", "本轮全部允许")
                                .variant(crate::ui::ButtonVariant::Secondary)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_ai_approval(
                                        &id_all,
                                        crate::backend::AiToolApproval::AllowForRequest,
                                    );
                                    cx.notify();
                                })),
                        )
                        .child(
                            crate::ui::Button::new("ai-approval-inline-allow", "允许执行")
                                .variant(crate::ui::ButtonVariant::Primary)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.answer_ai_approval(
                                        &id_allow,
                                        crate::backend::AiToolApproval::Allow,
                                    );
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
    pub(crate) fn render_ai_approval_modal(
        run: &AiToolRunItem,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (action_label, _) = format_tool_run_display(run);
        let id_allow = run.id.clone();
        let id_all = run.id.clone();
        let id_reject = run.id.clone();
        let id_close = run.id.clone();
        let target = if run.host_label.is_empty() {
            action_label
        } else {
            format!("{} · {}", run.host_label, action_label)
        };
        crate::ui::modal_backdrop("ai-approval-backdrop").child(
            crate::ui::modal_card(
                "ai-approval-card",
                "ai-approval-close",
                520.0,
                "AI 请求执行操作",
                cx.listener(move |this, _, _, cx| {
                    this.answer_ai_approval(&id_close, crate::backend::AiToolApproval::Reject);
                    cx.notify();
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(8.0))
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .text_color(text_secondary())
                            .child("这个操作可能修改服务器上的文件或系统状态，确认后才会执行。"),
                    )
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child(target),
                    )
                    .child(
                        div()
                            .id("ai-approval-detail")
                            .max_h(spx(220.0))
                            .overflow_y_scroll()
                            .p(spx(8.0))
                            .rounded(spx(metrics::RADIUS))
                            .bg(crate::theme::bg_primary())
                            .font_family(metrics::mono_font())
                            .text_size(spx(11.5))
                            .child(approval_detail(run)),
                    ),
            )
            .child(
                crate::ui::modal_footer()
                    .child(
                        crate::ui::Button::new("ai-approval-reject", "拒绝")
                            .variant(crate::ui::ButtonVariant::Ghost)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.answer_ai_approval(
                                    &id_reject,
                                    crate::backend::AiToolApproval::Reject,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(spx(8.0))
                            .child(
                                crate::ui::Button::new("ai-approval-all", "本轮全部允许")
                                    .variant(crate::ui::ButtonVariant::Secondary)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.answer_ai_approval(
                                            &id_all,
                                            crate::backend::AiToolApproval::AllowForRequest,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                crate::ui::Button::new("ai-approval-allow", "允许执行")
                                    .variant(crate::ui::ButtonVariant::Primary)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.answer_ai_approval(
                                            &id_allow,
                                            crate::backend::AiToolApproval::Allow,
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            ),
        )
    }
}

/// Rows of the per-message usage popover, Electron order: input, cache hit rate,
/// uncached, cache read, cache write, output, reasoning.
fn usage_detail_rows(u: &AiUsage) -> Vec<(&'static str, String)> {
    let tok = |v: Option<u64>| v.map_or_else(|| "未报告".to_owned(), |n| format!("{n} tok"));
    let mut rows = vec![
        ("输入", tok(u.input_tokens)),
        (
            "缓存命中率",
            u.cache_hit_rate()
                .map_or_else(|| "未报告".to_owned(), |r| format!("{:.1}%", r * 100.0)),
        ),
        (
            "未缓存",
            if u.cached_input_tokens.is_some() {
                tok(u.uncached_input_tokens())
            } else {
                "未报告".to_owned()
            },
        ),
        ("缓存读取", tok(u.cached_input_tokens)),
    ];
    if u.cache_write_tokens.is_some() {
        rows.push(("缓存写入", tok(u.cache_write_tokens)));
    }
    rows.push(("输出", tok(u.output_tokens)));
    if u.reasoning_tokens.is_some() {
        rows.push(("其中推理", tok(u.reasoning_tokens)));
    }
    rows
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
    let parsed_args = serde_json::from_str::<serde_json::Value>(run.args.trim()).ok();
    let label = match run.name.as_str() {
        "exec" | "ssh_exec" | "run_command" => {
            let is_sched = parsed_args
                .as_ref()
                .is_some_and(|v| v.get("startAfterMs").is_some() || v.get("startAt").is_some());
            let is_bg = parsed_args
                .as_ref()
                .and_then(|v| v.get("background"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if is_sched {
                "定时执行命令"
            } else if is_bg {
                "后台执行命令"
            } else {
                "执行命令"
            }
        }
        "get_job" => "查看后台任务",
        "cancel_job" => "取消后台任务",
        "list_jobs" => "列出后台任务",
        "read_file" | "sftp_read" => "读取文件",
        "write_file" | "sftp_write" => "写入文件",
        "edit_file" => "编辑文件",
        "list_dir" | "sftp_list" => "列出目录",
        "grep" | "search_files" => "搜索内容",
        "upload_file" => "上传文件",
        "download_file" => "下载文件",
        "knowledge_list" | "knowledge_search" => "检索知识库",
        "knowledge_read" => "读取知识文档",
        "knowledge_save" => "保存知识文档",
        other => other,
    }
    .to_owned();

    let raw = run.args.trim();
    let hint = parsed_args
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

/// Full command or arguments for an approval, so the user sees exactly what will run.
fn approval_detail(run: &AiToolRunItem) -> String {
    let parsed = serde_json::from_str::<serde_json::Value>(run.args.trim()).ok();
    let full = parsed
        .as_ref()
        .and_then(|v| {
            ["command", "path", "remotePath", "localPath"]
                .iter()
                .find_map(|k| v.get(*k).and_then(serde_json::Value::as_str))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| run.args.trim().to_owned());
    truncate_chars_simple(&full, 8000)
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

fn format_duration_short(secs: i64, countdown: bool) -> String {
    let s = secs.max(0);
    let text = if s >= 3600 {
        format!("{}h{}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m{}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    };
    if countdown {
        format!("{text} 后")
    } else {
        text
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

impl LiteConnectGpuiApp {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_workspace_page(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let sidebar = self.render_ai_workspace_sidebar(cx);
        // Rebuilt by the selectable text blocks rendered this frame.
        self.ai.sel_registry.borrow_mut().clear();
        let header = self.render_ai_workspace_header(cx);
        let host_picker_card = self.ai.host_picker_open.then(|| {
            div()
                .p(spx(12.0))
                .rounded(spx(10.0))
                .bg(bg_panel())
                .border_1()
                .border_color(border_color())
                .shadow_lg()
                .child(self.render_ai_ws_hosts_section(cx))
                .into_any_element()
        });
        // AI settings open as a dialog (see ai_settings.rs).
        let config_card: Option<gpui::AnyElement> = None;

        let total_msgs = self.ai.messages.len();
        if self.ai.ws_list.item_count() != total_msgs {
            self.ai.ws_list.reset(total_msgs);
            if total_msgs > 0 {
                self.ai.ws_list.set_follow_mode(gpui::FollowMode::Tail);
                self.ai.ws_list.scroll_to_end();
            }
        }

        let scroll_btn =
            self.render_ai_scroll_to_bottom("ai-ws-scroll-bottom", self.ai.ws_list.clone(), cx);
        let float_bottom = if scroll_btn.is_some() { 52.0 } else { 14.0 };
        let msg_area = if total_msgs == 0 {
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .max_w(spx(780.0))
                                .mx_auto()
                                .px(spx(24.0))
                                .py(spx(18.0))
                                .child(self.render_ai_workspace_empty(cx)),
                        ),
                )
                .when_some(
                    self.render_ai_background_task_float("ai-ws-task", float_bottom, cx),
                    gpui::ParentElement::child,
                )
        } else {
            let ws_list = gpui::list(
                self.ai.ws_list.clone(),
                cx.processor(|this, idx, _window, cx| {
                    let Some(msg) = this.ai.messages.get(idx) else {
                        return div().into_any_element();
                    };
                    let is_last = idx + 1 == this.ai.messages.len();
                    div()
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .max_w(spx(780.0))
                                .mx_auto()
                                .px(spx(24.0))
                                .when(idx == 0, |d| d.pt(spx(18.0)))
                                .pb(spx(18.0))
                                .child(this.render_ai_ws_message(idx, msg, is_last, false, cx)),
                        )
                        .into_any_element()
                }),
            )
            .flex_1()
            .w_full()
            .h_full();
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(ws_list)
                .child(crate::ui::list_vertical_scrollbar(
                    "ai-ws-messages-sb",
                    self.ai.ws_list.clone(),
                ))
                .when_some(scroll_btn, gpui::ParentElement::child)
                .when_some(
                    self.render_ai_background_task_float("ai-ws-task", float_bottom, cx),
                    gpui::ParentElement::child,
                )
        };

        let composer_footer = div().w_full().flex_shrink_0().child(
            div()
                .w_full()
                .max_w(spx(780.0))
                .mx_auto()
                .px(spx(24.0))
                .pt(spx(6.0))
                .pb(spx(14.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(spx(6.0))
                        .w_full()
                        .children(self.render_ai_approval_card(cx))
                        .child(self.render_ai_ws_composer(false, cx)),
                ),
        );

        let mut chat_col = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(bg_primary())
            .overflow_hidden()
            .child(header)
            .child(msg_area)
            .child(composer_footer);

        if let Some(popover_body) = host_picker_card.or(config_card) {
            chat_col = chat_col
                .child(
                    div()
                        .id("ai-ws-popover-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.ai.host_picker_open = false;
                                this.ai.show_config = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.ai.host_picker_open = false;
                                this.ai.show_config = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(48.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .px(spx(24.0))
                        .child(
                            div()
                                .w_full()
                                .max_w(spx(732.0))
                                .rounded(spx(10.0))
                                .shadow_lg()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(popover_body),
                        ),
                );
        }

        div()
            .flex()
            .size_full()
            .overflow_hidden()
            .child(sidebar)
            .child(chat_col)
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_workspace_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let active_count = self.ai.threads.iter().filter(|t| !t.archived).count();
        let archived_count = self.ai.threads.iter().filter(|t| t.archived).count();

        let back_link = div()
            .id("ai-ws-back-connections")
            .flex()
            .items_center()
            .gap(spx(5.0))
            .h(spx(26.0))
            .px(spx(6.0))
            .mb(spx(8.0))
            .rounded(spx(6.0))
            .cursor_pointer()
            .text_size(spx(11.5))
            .text_color(text_secondary())
            .hover(|s| {
                s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55))
                    .text_color(text_primary())
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai.workspace_active = false;
                this.home_active = true;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/chevron-left.svg")
                    .size(spx(12.0))
                    .text_color(text_secondary()),
            )
            .child("返回连接列表");

        let new_btn = div()
            .id("ai-ws-new-thread")
            .flex()
            .items_center()
            .justify_center()
            .gap(spx(6.0))
            .h(spx(32.0))
            .w_full()
            .rounded(spx(7.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_subtle())
            .shadow_xs()
            .cursor_pointer()
            .hover(|s| {
                s.bg(gpui::Hsla::from(bg_hover()).alpha(0.45))
                    .border_color(border_color())
            })
            .text_size(spx(11.5))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(text_primary())
            .on_click(cx.listener(|this, _, window, cx| {
                this.new_ai_thread();
                this.ai.confirm_exec_key = None;
                this.focus_input(InputId::AiPrompt, window, cx);
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/plus.svg")
                    .size(spx(12.0))
                    .text_color(icon_muted()),
            )
            .child("新建对话");

        // Currently active session card under "已打开会话"
        let active_thread =
            self.ai.threads.iter().find(|t| {
                t.scope_id == self.ai.active_scope_id && t.id == self.ai.active_thread_id
            });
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
                .gap(spx(4.0))
                .child(
                    div()
                        .px(spx(6.0))
                        .text_size(spx(10.5))
                        .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                        .child("已打开会话"),
                )
                .child(
                    div()
                        .id("ai-ws-active-session-card")
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(6.0))
                        .px(spx(9.0))
                        .py(spx(7.0))
                        .rounded(spx(7.0))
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
                                        .gap(spx(5.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(spx(6.0))
                                                .flex_shrink_0()
                                                .rounded_full()
                                                .bg(if live_any { success() } else { accent() }),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(spx(11.5))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(text_primary())
                                                .child(title),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(spx(10.5))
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
            .px(spx(6.0))
            .pt(spx(10.0))
            .pb(spx(4.0))
            .child(
                div()
                    .text_size(spx(10.5))
                    .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                    .child(if self.ai.show_archived {
                        format!("已归档 {archived_count}")
                    } else {
                        format!("历史会话 {active_count}")
                    }),
            )
            .child(
                div()
                    .id("ai-ws-toggle-archived")
                    .cursor_pointer()
                    .px(spx(4.0))
                    .py(px(1.0))
                    .rounded(spx(4.0))
                    .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                    .text_size(spx(10.5))
                    .text_color(if self.ai.show_archived {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.show_archived = !this.ai.show_archived;
                        cx.notify();
                    }))
                    .child(if self.ai.show_archived {
                        "返回列表"
                    } else {
                        "已归档"
                    }),
            );

        let filtered_threads: Vec<(usize, &AiThreadSummary)> = self
            .ai
            .threads
            .iter()
            .enumerate()
            .filter(|(_, t)| t.archived == self.ai.show_archived)
            .collect();
        let total_filtered = filtered_threads.len();

        let mut thread_rows = div()
            .id("ai-ws-threads-scroll")
            .track_scroll(&self.ai.threads_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .h_full()
            .gap(px(2.0))
            .pb(spx(8.0))
            .pr(spx(8.0))
            .overflow_y_scroll();

        let mut last_date_label = String::new();
        let mut shown = 0usize;
        for (idx, thread) in filtered_threads.into_iter().take(self.ai.history_limit) {
            shown += 1;
            let day_label = if thread.pinned {
                "已置顶".to_owned()
            } else {
                date_group_label(thread.updated_at)
            };
            if day_label != last_date_label {
                thread_rows = thread_rows.child(
                    div()
                        .px(spx(8.0))
                        .pt(spx(if shown == 1 { 2.0 } else { 8.0 }))
                        .pb(px(2.0))
                        .text_size(spx(10.5))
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
                    .px(spx(8.0))
                    .py(spx(16.0))
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child(if self.ai.show_archived {
                        "暂无已归档对话"
                    } else {
                        "暂无对话记录"
                    }),
            );
        } else if total_filtered > self.ai.history_limit || self.ai.history_limit > 20 {
            let remaining = total_filtered.saturating_sub(self.ai.history_limit);
            let mut pager = div()
                .flex()
                .items_center()
                .justify_center()
                .gap(spx(6.0))
                .pt(spx(6.0))
                .pb(px(2.0));
            if remaining > 0 {
                pager = pager.child(
                    div()
                        .id("ai-ws-threads-more")
                        .px(spx(10.0))
                        .py(spx(4.0))
                        .rounded(spx(6.0))
                        .bg(bg_primary())
                        .border_1()
                        .border_color(border_subtle())
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                        .text_size(spx(10.5))
                        .text_color(text_secondary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai.history_limit += 20;
                            cx.notify();
                        }))
                        .child(format!("展开更多（剩余 {remaining}）")),
                );
            }
            if self.ai.history_limit > 20 && total_filtered > 20 {
                pager = pager.child(
                    div()
                        .id("ai-ws-threads-collapse")
                        .px(spx(8.0))
                        .py(spx(4.0))
                        .rounded(spx(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                        .text_size(spx(10.5))
                        .text_color(text_secondary())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai.history_limit = 20;
                            this.ai.threads_scroll.scroll_to_top_of_item(0);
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
            .min_h(spx(80.0))
            .w_full()
            .child(thread_rows)
            .child(crate::ui::vertical_scrollbar(
                "ai-ws-threads-sb",
                self.ai.threads_scroll.clone(),
            ));

        let manage_models_footer = div()
            .flex_shrink_0()
            .pt(spx(8.0))
            .mt(spx(4.0))
            .border_t_1()
            .border_color(border_subtle())
            .child(
                div()
                    .id("ai-ws-manage-models")
                    .flex()
                    .items_center()
                    .gap(spx(7.0))
                    .h(spx(30.0))
                    .px(spx(8.0))
                    .rounded(spx(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)))
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.show_config = !this.ai.show_config;
                        if this.ai.show_config {
                            this.ai.show_model_picker = false;
                            this.ai.host_picker_open = false;
                        }
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/settings.svg")
                            .size(spx(12.0))
                            .text_color(icon_muted()),
                    )
                    .child("管理模型"),
            );

        div()
            .flex()
            .flex_col()
            .w(spx(244.0))
            .flex_shrink_0()
            .h_full()
            .p(spx(10.0))
            .bg(bg_panel())
            .border_r_1()
            .border_color(border_subtle())
            .child(back_link)
            .child(new_btn)
            .child(
                div()
                    .my(spx(10.0))
                    .h(px(1.0))
                    .w_full()
                    .bg(gpui::Hsla::from(border_subtle()).alpha(0.80)),
            )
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
            thread.scope_id == self.ai.active_scope_id && thread.id == self.ai.active_thread_id;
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
            .px(spx(8.0))
            .py(spx(6.0))
            .rounded(spx(6.0))
            .border_1()
            .cursor_pointer()
            .when(is_active, |d| {
                d.bg(bg_primary()).border_color(border_subtle()).shadow_xs()
            })
            .when(!is_active, |d| {
                d.border_color(gpui::transparent_black())
                    .hover(|s| s.bg(gpui::Hsla::from(bg_hover()).alpha(0.55)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.switch_ai_thread(sw_scope.clone(), sw_id.clone());
                this.ai.confirm_exec_key = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .flex_1()
                            .min_w_0()
                            .when(thread.pinned, |d| {
                                d.child(
                                    svg()
                                        .path("icons/pin-fill.svg")
                                        .size(spx(9.5))
                                        .flex_shrink_0()
                                        .text_color(accent()),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(spx(11.5))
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
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_pin_ai_thread(&pin_scope, &pin_id);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    icon_btn(
                                        ("ai-ws-thread-arc", idx),
                                        if thread.archived {
                                            "icons/refresh.svg"
                                        } else {
                                            "icons/archive.svg"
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
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.toggle_archive_ai_thread(&arc_scope, &arc_id);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    div()
                                        .id(("ai-ws-thread-del", idx))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(spx(16.0))
                                        .rounded(spx(4.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_tertiary()))
                                        .tooltip(crate::ui::make_tooltip("删除对话"))
                                        .text_size(spx(11.0))
                                        .text_color(text_secondary())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.delete_ai_thread(&del_scope, &del_id);
                                            this.ai.confirm_exec_key = None;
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
                    .gap(spx(6.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(spx(10.5))
                            .text_color(gpui::Hsla::from(text_secondary()).alpha(0.80))
                            .child(thread.host_label.clone()),
                    )
                    .when(multi_n > 1, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(spx(10.0))
                                .text_color(text_secondary())
                                .child(format!("{multi_n} 台")),
                        )
                    }),
            )
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_ws_hosts_section(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host_count = self.ai.workspace_hosts.len();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .pb(spx(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .child(
                        div()
                            .text_size(spx(10.5))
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
                    .px(spx(7.0))
                    .py(px(2.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .when(self.ai.host_picker_open, |d| d.bg(bg_active_pill()))
                    .hover(|s| s.bg(bg_hover()))
                    .text_size(spx(10.5))
                    .text_color(if self.ai.host_picker_open {
                        accent()
                    } else {
                        text_secondary()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.host_picker_open = !this.ai.host_picker_open;
                        cx.notify();
                    }))
                    .child(if self.ai.host_picker_open {
                        "完成"
                    } else {
                        "选择主机"
                    }),
            );

        let picker = self.ai.host_picker_open.then(|| {
            let mut list = div()
                .id("ai-ws-host-picker-scroll")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .max_h(spx(170.0))
                .mb(spx(8.0))
                .p(spx(4.0))
                .rounded(spx(7.0))
                .bg(bg_primary())
                .border_1()
                .border_color(border_subtle())
                .overflow_y_scroll();

            if self.connections.is_empty() {
                list = list.child(
                    div()
                        .p(spx(8.0))
                        .text_size(spx(11.0))
                        .text_color(text_secondary())
                        .child("暂无已保存主机"),
                );
            } else {
                for (ci, conn) in self.connections.iter().enumerate() {
                    let cid = conn.profile.id.clone();
                    let checked = self.ai.workspace_hosts.iter().any(|id| id == &cid);
                    list = list.child(
                        div()
                            .id(("ai-ws-pick-conn", ci))
                            .flex()
                            .items_center()
                            .gap(spx(7.0))
                            .px(spx(6.0))
                            .py(spx(5.0))
                            .rounded(spx(5.0))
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
                                    .size(spx(12.0))
                                    .flex_shrink_0()
                                    .rounded(spx(3.0))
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
                                                .size(spx(9.0))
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
                                            .text_size(spx(11.5))
                                            .text_color(text_primary())
                                            .child(conn.profile.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(spx(10.5))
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
            .gap(spx(4.0))
            .max_h(spx(190.0))
            .overflow_y_scroll();

        let mut rendered_any = false;
        for (hi, cid) in self.ai.workspace_hosts.iter().enumerate() {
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
                    .gap(spx(6.0))
                    .px(spx(8.0))
                    .py(spx(6.0))
                    .rounded(spx(6.0))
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
                                    .gap(spx(5.0))
                                    .when(is_live, |d| {
                                        d.child(div().size(spx(6.0)).rounded_full().bg(success()))
                                    })
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(spx(11.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(text_primary())
                                            .child(conn.profile.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(spx(10.5))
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
                                    20.0,
                                    11.0,
                                    false,
                                    icon_muted(),
                                )
                                .tooltip(crate::ui::make_tooltip(if is_live {
                                    "切换到此主机终端"
                                } else {
                                    "连接并打开终端"
                                }))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.open_host_terminal_from_ai(&cid_term);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                icon_btn(
                                    ("ai-ws-host-rm", hi),
                                    "icons/close.svg",
                                    18.5,
                                    9.5,
                                    false,
                                    text_secondary(),
                                )
                                .tooltip(crate::ui::make_tooltip("取消关联"))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.toggle_ai_workspace_host(&cid_rm);
                                        cx.notify();
                                    },
                                )),
                            ),
                    ),
            );
        }

        if !rendered_any && !self.ai.host_picker_open {
            attached = attached.child(
                div()
                    .px(spx(4.0))
                    .py(spx(6.0))
                    .text_size(spx(11.0))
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
            .ai
            .threads
            .iter()
            .find(|t| t.scope_id == self.ai.active_scope_id && t.id == self.ai.active_thread_id)
            .map(|t| t.title.trim())
            .filter(|t| !t.is_empty())
            .unwrap_or("新对话")
            .to_owned();

        let total_hosts = self.ai.workspace_hosts.len();
        let live_hosts = self
            .ai
            .workspace_hosts
            .iter()
            .filter(|cid| {
                self.ai.connected_hosts.get(*cid).copied().unwrap_or(false)
                    || self
                        .sessions
                        .iter()
                        .any(|s| &s.connection_id == *cid && !s.disconnected)
            })
            .count();
        let host_pill_label = if total_hosts == 0 {
            "选择主机".to_owned()
        } else if total_hosts == 1 {
            let name = self.ai.workspace_hosts.first().and_then(|cid| {
                self.connections
                    .iter()
                    .find(|c| &c.profile.id == cid)
                    .map(|c| c.profile.name.as_str())
            });
            let state = if live_hosts > 0 {
                "已连接"
            } else {
                "未连接"
            };
            name.map_or_else(
                || format!("已连接 {live_hosts}/{total_hosts}"),
                |n| format!("{n} · {state}"),
            )
        } else {
            format!("已连接 {live_hosts}/{total_hosts}")
        };
        let first_host_id = self.ai.workspace_hosts.first().cloned();

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(12.0))
            .h(spx(44.0))
            .flex_shrink_0()
            .px(spx(20.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(10.0))
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .max_w(spx(360.0))
                            .text_size(spx(13.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child(title),
                    )
                    .child(
                        div()
                            .id("ai-ws-header-hosts-pill")
                            .flex()
                            .items_center()
                            .gap(spx(4.0))
                            .h(spx(24.0))
                            .px(spx(8.0))
                            .rounded(spx(6.0))
                            .bg(if self.ai.host_picker_open {
                                bg_active_pill()
                            } else {
                                bg_tertiary()
                            })
                            .border_1()
                            .border_color(border_subtle())
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .text_size(spx(10.5))
                            .text_color(if live_hosts > 0 && live_hosts == total_hosts {
                                success()
                            } else {
                                text_secondary()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai.host_picker_open = !this.ai.host_picker_open;
                                if this.ai.host_picker_open {
                                    this.ai.show_config = false;
                                    this.ai.show_model_picker = false;
                                }
                                cx.notify();
                            }))
                            .child(host_pill_label)
                            .child(
                                svg()
                                    .path("icons/chevron-down.svg")
                                    .size(spx(10.0))
                                    .text_color(text_secondary()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(4.0))
                    .flex_shrink_0()
                    .when_some(first_host_id, |d, hid| {
                        d.child(
                            div()
                                .id("ai-ws-open-term")
                                .flex()
                                .items_center()
                                .gap(spx(5.0))
                                .h(spx(28.0))
                                .px(spx(10.0))
                                .rounded(spx(7.0))
                                .bg(bg_primary())
                                .border_1()
                                .border_color(border_subtle())
                                .cursor_pointer()
                                .hover(|s| s.bg(bg_hover()).border_color(border_color()))
                                .tooltip(crate::ui::make_tooltip("打开关联主机终端"))
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_host_terminal_from_ai(&hid);
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/terminal.svg")
                                        .size(spx(12.0))
                                        .text_color(icon_muted()),
                                )
                                .child("显示终端"),
                        )
                    })
                    .child(
                        icon_btn(
                            "ai-ws-clear-chat",
                            "icons/trash.svg",
                            24.0,
                            12.5,
                            false,
                            icon_muted(),
                        )
                        .tooltip(crate::ui::make_tooltip("清空当前对话"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ai.messages.clear();
                            this.sync_ai_lists_reset(false);
                            this.ai.confirm_exec_key = None;
                            this.persist_ai_history();
                            "已清空当前对话".clone_into(&mut this.status_line);
                            cx.notify();
                        })),
                    )
                    .child(
                        icon_btn(
                            "ai-ws-header-close",
                            "icons/close.svg",
                            24.0,
                            12.0,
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
            let user_key = ai_sel_key(idx as u64, 0, 1);
            return div()
                .flex()
                .justify_end()
                .w_full()
                .child(
                    div()
                        .max_w(spx(if compact { 280.0 } else { 540.0 }))
                        .px(spx(11.0))
                        .py(spx(6.5))
                        .rounded(spx(12.0))
                        .bg(bg_tertiary())
                        .border_1()
                        .border_color(border_subtle())
                        .text_size(spx(if compact { 11.5 } else { 12.0 }))
                        .line_height(spx(if compact { 17.5 } else { 18.0 }))
                        .text_color(text_primary())
                        .child(self.render_selectable_styled_text(
                            user_key,
                            user_key,
                            0,
                            SharedString::from(msg.content.clone()),
                            Vec::new(),
                            cx,
                        )),
                )
                .into_any_element();
        }

        let mut col = div().flex().flex_col().w_full().gap(spx(6.0));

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
                            if compact { 11.5 } else { 12.0 },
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
                                col = col.child(self.render_standalone_reasoning_segment(
                                    idx, seg_idx, text, expanded, cx,
                                ));
                            }
                        }
                    } else {
                        rendered_any = true;
                        let expanded = msg.expanded_segments.contains(&start);
                        col = col.child(self.render_process_group_segment(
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
                    .text_size(spx(12.0))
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
        &self,
        msg_idx: usize,
        seg_idx: usize,
        text: &str,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut r_block = div().flex().flex_col().gap(spx(4.0)).child(
            div()
                .id(SharedString::from(format!(
                    "ai-ws-reason-{msg_idx}-{seg_idx}"
                )))
                .flex()
                .items_center()
                .gap(spx(5.0))
                .cursor_pointer()
                .text_size(spx(11.5))
                .text_color(text_secondary())
                .hover(|s| s.text_color(text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.ai.messages.get_mut(msg_idx)
                        && !m.expanded_segments.remove(&seg_idx)
                    {
                        m.expanded_segments.insert(seg_idx);
                    }
                    this.sync_ai_lists_remeasure(msg_idx);
                    cx.notify();
                }))
                .child(
                    svg()
                        .path(if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        })
                        .size(spx(10.5))
                        .text_color(text_secondary()),
                )
                .child("深度思考"),
        );
        if expanded {
            let reason_key = ai_sel_key(msg_idx as u64, seg_idx as u64, 2);
            r_block = r_block.child(
                div()
                    .pl(spx(10.0))
                    .border_l_2()
                    .border_color(border_subtle())
                    .text_size(spx(11.0))
                    .line_height(spx(17.5))
                    .text_color(text_secondary())
                    .child(self.render_selectable_styled_text(
                        reason_key,
                        reason_key,
                        0,
                        SharedString::from(text.to_owned()),
                        Vec::new(),
                        cx,
                    )),
            );
        }
        r_block
    }

    #[allow(clippy::too_many_lines)]
    fn render_process_group_segment(
        &self,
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

        let mut group = div().flex().flex_col().gap(spx(4.0)).child(
            div()
                .id(SharedString::from(format!(
                    "ai-ws-proc-{msg_idx}-{group_key}"
                )))
                .flex()
                .items_center()
                .gap(spx(5.0))
                .cursor_pointer()
                .text_size(spx(11.5))
                .text_color(if running.is_some() {
                    accent()
                } else if err_cnt > 0 {
                    danger()
                } else {
                    text_secondary()
                })
                .hover(|s| s.text_color(text_primary()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.ai.messages.get_mut(msg_idx)
                        && !m.expanded_segments.remove(&group_key)
                    {
                        m.expanded_segments.insert(group_key);
                    }
                    this.sync_ai_lists_remeasure(msg_idx);
                    cx.notify();
                }))
                .child(
                    svg()
                        .path(if expanded {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        })
                        .size(spx(10.5))
                        .text_color(text_secondary()),
                )
                .child(summary_label),
        );

        if expanded {
            let mut steps = div().flex().flex_col().gap(spx(4.0)).pl(spx(10.0));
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
                        let mut r_step = div().flex().flex_col().gap(spx(3.0)).child(
                            div()
                                .id(SharedString::from(format!(
                                    "ai-proc-reason-{msg_idx}-{step_key}"
                                )))
                                .flex()
                                .items_center()
                                .gap(spx(5.0))
                                .min_w_0()
                                .px(spx(6.0))
                                .py(spx(3.0))
                                .rounded(spx(5.0))
                                .cursor_pointer()
                                .text_size(spx(11.0))
                                .text_color(text_secondary())
                                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = this.ai.messages.get_mut(msg_idx)
                                        && !m.expanded_steps.remove(&step_key)
                                    {
                                        m.expanded_steps.insert(step_key);
                                    }
                                    this.sync_ai_lists_remeasure(msg_idx);
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path(if step_open {
                                            "icons/chevron-down.svg"
                                        } else {
                                            "icons/chevron-right.svg"
                                        })
                                        .size(spx(10.0))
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
                                            .text_size(spx(10.5))
                                            .text_color(text_secondary())
                                            .child(preview),
                                    )
                                }),
                        );
                        if step_open {
                            let step_reason_key = ai_sel_key(msg_idx as u64, step_key as u64, 3);
                            r_step = r_step.child(
                                div()
                                    .ml(spx(10.0))
                                    .pl(spx(10.0))
                                    .border_l_2()
                                    .border_color(border_subtle())
                                    .text_size(spx(11.0))
                                    .line_height(spx(17.5))
                                    .text_color(text_secondary())
                                    .child(self.render_selectable_styled_text(
                                        step_reason_key,
                                        step_reason_key,
                                        0,
                                        SharedString::from(text.clone()),
                                        Vec::new(),
                                        cx,
                                    )),
                            );
                        }
                        steps = steps.child(r_step);
                    }
                    AiChatSegment::Tool(run_id) => {
                        if let Some(run) = all_runs.iter().find(|r| &r.id == run_id) {
                            let (action_label, hint) = format_tool_run_display(run);
                            let hint_preview =
                                hint.split_whitespace().collect::<Vec<_>>().join(" ");
                            let show_hint_preview = !step_open && !hint_preview.is_empty();
                            let out_preview = if step_open {
                                truncate_chars_simple(run.output.trim(), 480)
                            } else {
                                String::new()
                            };
                            let (dot_color, status_label) = match run.status {
                                AiToolRunStatus::AwaitingApproval => {
                                    (crate::theme::warning(), "待确认")
                                }
                                AiToolRunStatus::Running => (accent(), "执行中"),
                                AiToolRunStatus::Done => (success(), "完成"),
                                AiToolRunStatus::Error => (danger(), "失败"),
                            };
                            let mut t_step = div().flex().flex_col().gap(spx(3.0)).child(
                                div()
                                    .id(SharedString::from(format!(
                                        "ai-tool-step-{msg_idx}-{step_key}"
                                    )))
                                    .flex()
                                    .items_center()
                                    .gap(spx(6.0))
                                    .min_w_0()
                                    .px(spx(6.0))
                                    .py(spx(3.0))
                                    .rounded(spx(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(m) = this.ai.messages.get_mut(msg_idx)
                                            && !m.expanded_steps.remove(&step_key)
                                        {
                                            m.expanded_steps.insert(step_key);
                                        }
                                        this.sync_ai_lists_remeasure(msg_idx);
                                        cx.notify();
                                    }))
                                    .child(
                                        svg()
                                            .path(if step_open {
                                                "icons/chevron-down.svg"
                                            } else {
                                                "icons/chevron-right.svg"
                                            })
                                            .size(spx(10.0))
                                            .flex_shrink_0()
                                            .text_color(text_secondary()),
                                    )
                                    .child(
                                        div()
                                            .size(spx(6.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(dot_color),
                                    )
                                    .when(!run.host_label.is_empty(), |d| {
                                        d.child(div().flex_shrink_0().child(badge_pill(
                                            run.host_label.clone(),
                                            text_secondary(),
                                        )))
                                    })
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(spx(11.0))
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
                                                .text_size(spx(10.5))
                                                .text_color(text_secondary())
                                                .child(hint_preview),
                                        )
                                    })
                                    .when(!show_hint_preview, |d| d.child(div().flex_1()))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(spx(10.5))
                                            .text_color(dot_color)
                                            .child(status_label),
                                    ),
                            );
                            if step_open && (!hint.is_empty() || !out_preview.is_empty()) {
                                t_step = t_step.child(
                                    div()
                                        .ml(spx(10.0))
                                        .flex()
                                        .flex_col()
                                        .gap(spx(4.0))
                                        .p(spx(8.0))
                                        .rounded(spx(6.0))
                                        .bg(bg_panel())
                                        .border_1()
                                        .border_color(border_subtle())
                                        .when(!hint.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .font_family(metrics::mono_font())
                                                    .text_size(spx(10.5))
                                                    .text_color(text_secondary())
                                                    .child(hint),
                                            )
                                        })
                                        .when(!out_preview.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .font_family(metrics::mono_font())
                                                    .text_size(spx(10.5))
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

    fn format_compact_tokens(n: u64) -> String {
        if n < 1_000 {
            n.to_string()
        } else if n < 10_000 {
            let s = format!("{:.1}", (n as f64) / 1000.0);
            format!("{}k", s.trim_end_matches(".0"))
        } else if n < 1_000_000 {
            format!("{}k", n / 1_000)
        } else {
            let s = format!("{:.1}", (n as f64) / 1_000_000.0);
            format!("{}M", s.trim_end_matches(".0"))
        }
    }

    fn render_ai_ws_message_footer(
        &self,
        idx: usize,
        msg: &AiChatBubble,
        is_last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_text = msg.content.clone();
        let usage_opt = msg.usage.as_ref().and_then(|u| {
            u.total_tokens
                .filter(|&t| t > 0)
                .map(|t| (t, usage_detail_rows(u)))
        });
        let popover_open = self.ai.usage_popover_msg == Some(idx);

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(8.0))
            .pt(px(2.0))
            .child(
                div()
                    .relative()
                    .when_some(usage_opt, |d, (total, detail_rows)| {
                        let compact = format!("用量 {} tok", Self::format_compact_tokens(total));
                        d.child(
                            div()
                                .id(("ai-msg-usage-btn", idx))
                                .flex()
                                .items_center()
                                .gap(spx(4.5))
                                .px(spx(5.0))
                                .py(px(2.0))
                                .rounded(spx(4.0))
                                .cursor_pointer()
                                .when(popover_open, |b| b.bg(bg_active_pill()))
                                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                .text_size(spx(10.5))
                                .text_color(gpui::Hsla::from(text_secondary()).alpha(0.85))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.ai.usage_popover_msg == Some(idx) {
                                        this.ai.usage_popover_msg = None;
                                    } else {
                                        this.ai.usage_popover_msg = Some(idx);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/database.svg")
                                        .size(spx(11.0))
                                        .text_color(gpui::Hsla::from(text_secondary()).alpha(0.8)),
                                )
                                .child(compact),
                        )
                        .when(popover_open, |wrap| {
                            wrap.child(gpui::deferred(
                                div()
                                    .id(("ai-msg-usage-popover", idx))
                                    .absolute()
                                    .left_0()
                                    .bottom(px(26.0))
                                    .w(spx(240.0))
                                    .p(spx(10.0))
                                    .rounded(spx(8.0))
                                    .bg(bg_panel())
                                    .border_1()
                                    .border_color(border_color())
                                    .shadow_lg()
                                    .occlude()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(spx(5.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .pb(spx(4.0))
                                            .border_b_1()
                                            .border_color(border_subtle())
                                            .text_size(spx(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(text_primary())
                                            .child("用量详情")
                                            .child(format!("{total} tok")),
                                    )
                                    .children(detail_rows.into_iter().map(|(label, value)| {
                                        div()
                                            .flex()
                                            .justify_between()
                                            .text_size(spx(10.5))
                                            .text_color(text_secondary())
                                            .child(label)
                                            .child(div().text_color(text_primary()).child(value))
                                    })),
                            ))
                        })
                    }),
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
                            22.0,
                            11.5,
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
                    .when(is_last && self.ai.active_request_id.is_none(), |d| {
                        d.child(
                            icon_btn(
                                ("ai-ws-msg-regen", idx),
                                "icons/refresh.svg",
                                22.0,
                                11.5,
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
                            22.0,
                            11.5,
                            false,
                            text_secondary(),
                        )
                        .tooltip(crate::ui::make_tooltip("删除此消息"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if idx < this.ai.messages.len() {
                                this.ai.messages.remove(idx);
                                this.sync_ai_lists_splice(idx..idx + 1, 0, false);
                                this.persist_ai_history();
                            }
                            cx.notify();
                        })),
                    ),
            )
    }

    /// Selectable text block. Blocks sharing `group` form one selection that can span
    /// them; `order` sorts the blocks top to bottom.
    fn render_selectable_styled_text(
        &self,
        block_key: u64,
        group: u64,
        order: u64,
        text: SharedString,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.ai
            .sel_registry
            .borrow_mut()
            .insert((group, order), text.clone());
        let sel_range = self
            .ai
            .text_selection
            .as_ref()
            .filter(|s| s.group == group)
            .and_then(|s| s.range_in(order));
        let sel_bg = gpui::Hsla::from(accent()).alpha(0.28);
        let merged = merge_selection_highlight(base_highlights, sel_range, sel_bg);
        let styled = StyledText::new(text.clone()).with_highlights(merged);
        let layout_down = styled.layout().clone();
        let layout_move = styled.layout().clone();
        let text_down = text.clone();
        let text_move = text;

        div()
            .id(("ai-sel-txt", block_key))
            .w_full()
            .cursor_text()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let raw_ix = match layout_down.index_for_position(ev.position) {
                        Ok(i) | Err(i) => i,
                    };
                    let ix = clamp_char_boundary(&text_down, raw_ix);
                    let (anchor, head, dragging) = if ev.click_count >= 3 {
                        (0, text_down.len(), false)
                    } else if ev.click_count == 2 {
                        let r = word_bounds_at(&text_down, ix);
                        (r.start, r.end, false)
                    } else {
                        (ix, ix, true)
                    };
                    let mut texts: std::collections::BTreeMap<u64, SharedString> = this
                        .ai
                        .sel_registry
                        .borrow()
                        .iter()
                        .filter(|((g, _), _)| *g == group)
                        .map(|((_, o), t)| (*o, t.clone()))
                        .collect();
                    texts.insert(order, text_down.clone());
                    this.ai.text_selection = Some(crate::app::AiTextSelection {
                        group,
                        anchor: (order, anchor),
                        head: (order, head),
                        dragging,
                        texts,
                    });
                    this.blur_inputs(window, cx);
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                let Some(sel) = this.ai.text_selection.as_mut() else {
                    return;
                };
                if sel.group != group || !sel.dragging {
                    return;
                }
                if !ev.dragging() {
                    sel.dragging = false;
                    return;
                }
                let raw_ix = match layout_move.index_for_position(ev.position) {
                    Ok(i) | Err(i) => i,
                };
                let ix = clamp_char_boundary(&text_move, raw_ix);
                if sel.head != (order, ix) {
                    sel.head = (order, ix);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    if let Some(sel) = this.ai.text_selection.as_mut()
                        && sel.group == group
                    {
                        sel.dragging = false;
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, _, _| {
                    if let Some(sel) = this.ai.text_selection.as_mut()
                        && sel.group == group
                    {
                        sel.dragging = false;
                    }
                }),
            )
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    if let Some(sel_text) = this
                        .ai
                        .text_selection
                        .as_ref()
                        .filter(|s| s.group == group)
                        .and_then(crate::app::AiTextSelection::selected_text)
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel_text));
                        "已复制选中文本".clone_into(&mut this.status_line);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .child(styled)
    }

    #[allow(clippy::too_many_lines)]
    fn render_rich_md_blocks(
        &self,
        msg_idx: usize,
        content: &str,
        base_size: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut col = div().flex().flex_col().w_full().gap(spx(4.5));
        let mut code_idx = 0usize;
        let line_h = px(base_size * 1.56);

        // All blocks of one message form one selection group, so a drag can span them.
        let md_group = ai_sel_key(msg_idx as u64, u64::MAX, 0);
        let cached = cached_rich_markdown(content);
        for (block_i, block) in cached.iter().enumerate() {
            match block {
                CachedRichMdBlock::Heading { level, inline } => {
                    let sz = match level {
                        1 => base_size + 1.5,
                        2 => base_size + 1.0,
                        _ => base_size,
                    };
                    let key = ai_sel_key(msg_idx as u64, block_i as u64, 10);
                    let order = (block_i as u64) * 1_000_000;
                    col = col.child(
                        div()
                            .w_full()
                            .pt(spx(4.0))
                            .text_size(spx(sz))
                            .line_height(spx(sz * 1.4))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child(self.render_selectable_styled_text(
                                key,
                                md_group,
                                order,
                                inline.plain.clone(),
                                inline_md_highlights(inline),
                                cx,
                            )),
                    );
                }
                CachedRichMdBlock::Code { lang, code } => {
                    col = col.child(self.render_ai_code_block(msg_idx, code_idx, lang, code, cx));
                    code_idx += 1;
                }
                CachedRichMdBlock::Table { headers, rows } => {
                    let mut table = div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .my(spx(4.0))
                        .rounded(spx(7.0))
                        .border_1()
                        .border_color(border_subtle())
                        .overflow_hidden();
                    let mut head_row = div()
                        .flex()
                        .w_full()
                        .bg(bg_panel())
                        .border_b_1()
                        .border_color(border_subtle());
                    for (ci, cell) in headers.iter().enumerate() {
                        let key = ai_sel_key(msg_idx as u64, block_i as u64, 1000 + ci as u64);
                        let order = (block_i as u64) * 1_000_000 + 1000 + ci as u64;
                        head_row = head_row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(spx(8.0))
                                .py(spx(4.5))
                                .text_size(spx(base_size - 1.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_primary())
                                .child(self.render_selectable_styled_text(
                                    key,
                                    md_group,
                                    order,
                                    cell.plain.clone(),
                                    inline_md_highlights(cell),
                                    cx,
                                )),
                        );
                    }
                    table = table.child(head_row);
                    let row_count = rows.len();
                    for (ri, row) in rows.iter().enumerate() {
                        let mut r_div = div().flex().w_full().when(ri + 1 < row_count, |d| {
                            d.border_b_1().border_color(border_subtle())
                        });
                        for (ci, cell) in row.iter().enumerate() {
                            let key = ai_sel_key(
                                msg_idx as u64,
                                block_i as u64,
                                2000 + (ri as u64) * 64 + ci as u64,
                            );
                            let order =
                                (block_i as u64) * 1_000_000 + 2000 + (ri as u64) * 64 + ci as u64;
                            r_div = r_div.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(spx(8.0))
                                    .py(spx(4.5))
                                    .text_size(spx(base_size - 1.0))
                                    .text_color(text_primary())
                                    .child(self.render_selectable_styled_text(
                                        key,
                                        md_group,
                                        order,
                                        cell.plain.clone(),
                                        inline_md_highlights(cell),
                                        cx,
                                    )),
                            );
                        }
                        table = table.child(r_div);
                    }
                    col = col.child(table);
                }
                CachedRichMdBlock::ListItem { marker, inline } => {
                    let key = ai_sel_key(msg_idx as u64, block_i as u64, 11);
                    let order = (block_i as u64) * 1_000_000;
                    col = col.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(spx(6.0))
                            .pl(spx(4.0))
                            .w_full()
                            .text_size(spx(base_size))
                            .line_height(line_h)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .min_w(spx(12.0))
                                    .text_color(text_secondary())
                                    .child(marker.clone()),
                            )
                            .child(div().flex_1().min_w_0().text_color(text_primary()).child(
                                self.render_selectable_styled_text(
                                    key,
                                    md_group,
                                    order,
                                    inline.plain.clone(),
                                    inline_md_highlights(inline),
                                    cx,
                                ),
                            )),
                    );
                }
                CachedRichMdBlock::Blockquote(inline) => {
                    let key = ai_sel_key(msg_idx as u64, block_i as u64, 12);
                    let order = (block_i as u64) * 1_000_000;
                    col = col.child(
                        div()
                            .w_full()
                            .pl(spx(10.0))
                            .py(px(2.0))
                            .border_l_2()
                            .border_color(border_color())
                            .text_size(spx(base_size - 0.5))
                            .line_height(line_h)
                            .text_color(text_secondary())
                            .child(self.render_selectable_styled_text(
                                key,
                                md_group,
                                order,
                                inline.plain.clone(),
                                inline_md_highlights(inline),
                                cx,
                            )),
                    );
                }
                CachedRichMdBlock::Rule => {
                    col = col.child(div().my(spx(4.0)).h(px(1.0)).w_full().bg(border_subtle()));
                }
                CachedRichMdBlock::Paragraph(inline) => {
                    let key = ai_sel_key(msg_idx as u64, block_i as u64, 13);
                    let order = (block_i as u64) * 1_000_000;
                    col = col.child(
                        div()
                            .w_full()
                            .text_size(spx(base_size))
                            .line_height(line_h)
                            .text_color(text_primary())
                            .child(self.render_selectable_styled_text(
                                key,
                                md_group,
                                order,
                                inline.plain.clone(),
                                inline_md_highlights(inline),
                                cx,
                            )),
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
        let is_streaming = self.ai.active_request_id.is_some();
        let has_prompt = !self.ai.prompt.trim().is_empty();
        let kb_hosts = self.current_ai_host_ids();
        let has_kb = !kb_hosts.is_empty();
        let kb_count = self.ai.knowledge_total_count;
        let kb_mode = self.ai.knowledge_mode;
        let can_distill = !is_streaming && !self.ai.messages.is_empty();
        let (ctx_used, ctx_window, ctx_pct) =
            estimate_context_usage(&self.ai.messages, &self.ai.profile.model);
        let ctx_ring_pct = (ctx_pct.round().clamp(0.0, 100.0)) as u32;

        div()
            .relative()
            .flex()
            .flex_col()
            .gap(spx(5.0))
            .w_full()
            .px(spx(12.0))
            .py(spx(8.0))
            .rounded(spx(12.0))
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
                                .gap(spx(10.0))
                                .child(
                                    div()
                                        .id("ai-ws-kb-open")
                                        .flex()
                                        .items_center()
                                        .gap(spx(6.0))
                                        .px(spx(4.0))
                                        .py(px(2.0))
                                        .rounded(spx(5.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                        .text_size(spx(11.0))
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
                                        .gap(spx(6.0))
                                        .child(
                                            div()
                                                .text_size(spx(11.0))
                                                .text_color(text_secondary())
                                                .child("AI 使用"),
                                        )
                                        .child(Self::render_ai_knowledge_mode_dropdown(
                                            if compact {
                                                "ai-drawer-kb-mode"
                                            } else {
                                                "ai-ws-kb-mode"
                                            },
                                            kb_mode,
                                            crate::ui::DropdownPlacement::TopLeft,
                                            false,
                                            cx,
                                        )),
                                ),
                        )
                        .when(can_distill, |r| {
                            r.child(
                                div()
                                    .id("ai-ws-kb-distill")
                                    .px(spx(6.0))
                                    .py(px(2.0))
                                    .rounded(spx(5.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                                    .text_size(spx(11.0))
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
                    .gap(spx(8.0))
                    .pt(spx(8.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(12.0))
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
                                        .gap(spx(5.0))
                                        .text_size(spx(11.0))
                                        .text_color(meter_color)
                                        .tooltip(crate::ui::make_tooltip(format!(
                                            "约 {ctx_used} / {ctx_window} tokens"
                                        )))
                                        .child(
                                            svg()
                                                .path(SharedString::from(format!(
                                                    "icons/ctx-ring/{ctx_ring_pct}.svg"
                                                )))
                                                .size(spx(13.0))
                                                .text_color(meter_color),
                                        )
                                        .child(format!("上下文 {ctx_pct:.1}%")),
                                )
                            })
                            .child(self.render_ai_tool_permission_dropdown(compact, cx)),
                    )
                    .child(
                        div()
                            .id("ai-ws-send-or-stop")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(34.0))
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
                                if this.ai.active_request_id.is_some() {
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
                                    .size(spx(14.0))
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
            .when(self.ai.show_model_picker, |d| {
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

    fn render_ai_knowledge_mode_dropdown(
        id: &'static str,
        current: AiKnowledgeMode,
        placement: crate::ui::DropdownPlacement,
        include_prefix: bool,
        cx: &mut Context<Self>,
    ) -> crate::ui::Dropdown {
        let trigger_label: SharedString = if include_prefix {
            format!("AI 使用: {}", current.label()).into()
        } else {
            current.label().into()
        };
        let label_fg = match current {
            AiKnowledgeMode::Off => text_secondary(),
            AiKnowledgeMode::Read => text_primary(),
            AiKnowledgeMode::ReadWrite => accent(),
        };

        let modes = [
            (
                AiKnowledgeMode::Off,
                "不再自动附加知识，AI 不能检索、读取或更新文档",
                None,
            ),
            (
                AiKnowledgeMode::Read,
                "AI 可按需检索和读取已有知识，不能修改文档",
                None,
            ),
            (
                AiKnowledgeMode::ReadWrite,
                "AI 可检索已有知识，并可保存或更新知识文档（只读权限下仍禁写）",
                Some(accent()),
            ),
        ];

        let mut dropdown = crate::ui::Dropdown::new(id, trigger_label)
            .style(crate::ui::DropdownTriggerStyle::Compact)
            .placement(placement)
            .label_color(label_fg)
            .tooltip("选择知识库 AI 使用模式")
            .menu_width(260.0)
            .menu_title("知识库 AI 使用模式");

        for (mode, desc, tint) in modes {
            let mut opt = crate::ui::DropdownOption::new(mode.label())
                .description(desc)
                .selected(current == mode)
                .on_select(cx.listener(move |this, _, _, cx| {
                    this.set_ai_knowledge_mode(mode);
                    cx.notify();
                }));
            if let Some(color) = tint {
                opt = opt.accent_color(color);
            }
            dropdown = dropdown.option(opt);
        }

        dropdown
    }

    fn render_ai_tool_permission_dropdown(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> crate::ui::Dropdown {
        let current = self.ai.tool_permission;
        let trigger_label = match current {
            AiToolPermission::Ask => {
                if compact {
                    "确认"
                } else {
                    "每次确认"
                }
            }
            AiToolPermission::AutoExec => {
                if compact {
                    "自动"
                } else {
                    "自动执行"
                }
            }
            AiToolPermission::ReadOnly => "只读",
        };
        let is_readonly = current == AiToolPermission::ReadOnly;

        crate::ui::Dropdown::new(
            if compact {
                "ai-drawer-perm-select"
            } else {
                "ai-ws-perm-select"
            },
            trigger_label,
        )
        .style(crate::ui::DropdownTriggerStyle::Ghost)
        .placement(crate::ui::DropdownPlacement::TopLeft)
        .icon("icons/shield.svg")
        .icon_color(if is_readonly { accent() } else { icon_muted() })
        .label_color(if is_readonly {
            accent()
        } else {
            text_secondary()
        })
        .tooltip("选择 AI 工具执行权限")
        .menu_width(256.0)
        .menu_title("AI 工具权限")
        .option(
            crate::ui::DropdownOption::new("每次确认")
                .description("查询类操作直接执行；会修改系统的命令和文件写入、上传需要你确认")
                .selected(current == AiToolPermission::Ask)
                .on_select(cx.listener(|this, _, _, cx| {
                    this.set_ai_tool_permission(AiToolPermission::Ask);
                    cx.notify();
                })),
        )
        .option(
            crate::ui::DropdownOption::new("自动执行")
                .description("允许 AI 自动执行运维与查询工具，明确高危操作仍会拦截或确认")
                .selected(current == AiToolPermission::AutoExec)
                .on_select(cx.listener(|this, _, _, cx| {
                    this.set_ai_tool_permission(AiToolPermission::AutoExec);
                    cx.notify();
                })),
        )
        .option(
            crate::ui::DropdownOption::new("只读")
                .description("AI 只能查看和分析，不能执行任何修改类操作")
                .accent_color(accent())
                .selected(current == AiToolPermission::ReadOnly)
                .on_select(cx.listener(|this, _, _, cx| {
                    this.set_ai_tool_permission(AiToolPermission::ReadOnly);
                    cx.notify();
                })),
        )
    }

    fn render_ai_scroll_to_bottom(
        &self,
        id: &'static str,
        list_state: gpui::ListState,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let _ = self;
        let max_y = f32::from(list_state.max_offset_for_scrollbar().y);
        let cur_y = (-f32::from(list_state.scroll_px_offset_for_scrollbar().y)).max(0.0);
        if max_y <= 24.0 || max_y - cur_y <= 80.0 || list_state.is_following_tail() {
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
                .gap(spx(4.0))
                .px(spx(10.0))
                .h(spx(28.0))
                .rounded_full()
                .bg(bg_primary())
                .border_1()
                .border_color(border_color())
                .shadow_md()
                .cursor_pointer()
                .text_size(spx(11.0))
                .text_color(text_secondary())
                .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    list_state.set_follow_mode(gpui::FollowMode::Tail);
                    list_state.scroll_to_end();
                    cx.notify();
                }))
                .child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .size(spx(11.5))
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
        let active_host = self.ai.knowledge_host_id.as_deref();
        let mode = self.ai.knowledge_mode;
        let selected_id = self.ai.knowledge_selected_id.as_deref();
        let always = self.ai.knowledge_always_include;
        let has_selected = selected_id.is_some();

        let mut host_tabs = div().flex().flex_wrap().gap(spx(4.0));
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
                    .px(spx(8.0))
                    .py(spx(3.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .when(is_cur, |d| {
                        d.bg(bg_active_pill())
                            .text_color(text_primary())
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!is_cur, |d| {
                        d.bg(bg_tertiary()).text_color(text_secondary())
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai.knowledge_host_id = Some(cid_click.clone());
                        this.refresh_ai_knowledge();
                        this.new_ai_knowledge_doc(cx);
                        cx.notify();
                    }))
                    .child(label),
            );
        }

        let mut doc_list = div()
            .id("kb-docs-scroll")
            .track_scroll(&self.ai.knowledge_list_scroll)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(spx(4.0))
            .overflow_y_scroll();

        if self.ai.knowledge_docs.is_empty() {
            doc_list = doc_list.child(
                div()
                    .py(spx(24.0))
                    .text_size(spx(11.0))
                    .text_color(text_secondary())
                    .child("暂无知识文档，点击上方新建或用「提炼对话知识」自动生成。"),
            );
        } else {
            for (di, doc) in self.ai.knowledge_docs.iter().enumerate() {
                let is_sel = selected_id == Some(doc.id.as_str());
                let doc_id = doc.id.clone();
                doc_list = doc_list.child(
                    div()
                        .id(("kb-doc-row", di))
                        .flex()
                        .flex_col()
                        .gap(spx(3.0))
                        .px(spx(9.0))
                        .py(spx(7.5))
                        .rounded(spx(6.0))
                        .cursor_pointer()
                        .when(is_sel, |d| d.bg(bg_active_pill()))
                        .when(!is_sel, |d| d.hover(|s| s.bg(bg_hover())))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_ai_knowledge_doc(&doc_id, cx);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(spx(4.0))
                                .child(
                                    div()
                                        .text_size(spx(11.5))
                                        .when(is_sel, |d| d.font_weight(FontWeight::MEDIUM))
                                        .text_color(text_primary())
                                        .truncate()
                                        .child(doc.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(spx(6.0))
                                .text_size(spx(10.5))
                                .text_color(text_secondary())
                                .child(if doc.always_include {
                                    "常驻"
                                } else {
                                    "按需"
                                })
                                .child(format!(
                                    "rev {} · {} 字",
                                    doc.revision,
                                    doc.content.chars().count()
                                )),
                        ),
                );
            }
        }

        let selected_doc_pair = selected_id.and_then(|id| {
            self.ai
                .knowledge_docs
                .iter()
                .enumerate()
                .find(|(_, d)| d.id == id)
        });
        let editing = self.ai.knowledge_editing || selected_doc_pair.is_none();
        let history_open = self.ai.knowledge_history_open;

        let card = div()
            .id("ai-knowledge-modal-card")
            .flex()
            .flex_col()
            .w(spx(940.0))
            .h(spx(620.0))
            .rounded(spx(12.0))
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
                    .px(spx(16.0))
                    .h(spx(48.0))
                    .flex_shrink_0()
                    .rounded_t(spx(11.0))
                    .bg(bg_primary())
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(10.0))
                            .child(
                                div()
                                    .text_size(spx(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_primary())
                                    .child("服务器知识库"),
                            )
                            .child(
                                div()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .child("仅存本机"),
                            )
                            .child(host_tabs),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(spx(6.0))
                            .child(Self::render_ai_knowledge_mode_dropdown(
                                "kb-modal-mode-select",
                                mode,
                                crate::ui::DropdownPlacement::BottomRight,
                                true,
                                cx,
                            ))
                            .child(
                                icon_btn(
                                    "kb-modal-refresh",
                                    "icons/refresh.svg",
                                    24.0,
                                    12.0,
                                    false,
                                    icon_muted(),
                                )
                                .tooltip(crate::ui::make_tooltip("刷新"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_ai_knowledge();
                                    if let Some(id) = this.ai.knowledge_selected_id.clone() {
                                        this.select_ai_knowledge_doc(&id, cx);
                                    }
                                    cx.notify();
                                })),
                            )
                            .child(
                                icon_btn(
                                    "kb-modal-close",
                                    "icons/close.svg",
                                    24.0,
                                    12.0,
                                    false,
                                    icon_muted(),
                                )
                                .tooltip(crate::ui::make_tooltip("关闭"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.ai.knowledge_open = false;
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
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(spx(224.0))
                            .flex_shrink_0()
                            .p(spx(12.0))
                            .gap(spx(8.0))
                            .rounded_bl(px(11.0))
                            .bg(bg_primary())
                            .border_r_1()
                            .border_color(border_subtle())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(spx(6.0))
                                    .child(
                                        div()
                                            .id("kb-new-doc")
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .h(spx(28.0))
                                            .rounded(spx(6.0))
                                            .bg(bg_tertiary())
                                            .border_1()
                                            .border_color(border_color())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(bg_hover()))
                                            .text_size(spx(11.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.new_ai_knowledge_doc(cx);
                                                this.focus_input(InputId::KnowledgeTitle, window, cx);
                                                cx.notify();
                                            }))
                                            .child("+ 新建"),
                                    )
                                    .child(
                                        div()
                                            .id("kb-import-doc")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .px(spx(10.0))
                                            .h(spx(28.0))
                                            .rounded(spx(6.0))
                                            .bg(bg_tertiary())
                                            .border_1()
                                            .border_color(border_color())
                                            .cursor_pointer()
                                            .hover(|s| s.bg(bg_hover()))
                                            .text_size(spx(11.0))
                                            .text_color(text_primary())
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                let rx = cx.prompt_for_paths(
                                                    gpui::PathPromptOptions {
                                                        files: true,
                                                        directories: false,
                                                        multiple: false,
                                                        prompt: Some(
                                                            "选择要导入的 Markdown/文本文件".into(),
                                                        ),
                                                    },
                                                );
                                                cx.spawn(async move |entity, cx| {
                                                    if let Ok(Ok(Some(mut paths))) = rx.await
                                                        && let Some(path) = paths.pop()
                                                        && let Ok(content) =
                                                            std::fs::read_to_string(&path)
                                                    {
                                                        let file_name = path
                                                            .file_name()
                                                            .and_then(|n| n.to_str())
                                                            .unwrap_or("导入文档.md")
                                                            .to_owned();
                                                        let _ = entity.update(cx, |app, cx| {
                                                            app.new_ai_knowledge_doc(cx);
                                                            app.ai.knowledge_title_draft =
                                                                file_name.clone();
                                                            app.ai.knowledge_content_draft =
                                                                content.clone();
                                                            app.set_input_value(
                                                                InputId::KnowledgeTitle,
                                                                &file_name,
                                                                cx,
                                                            );
                                                            app.set_input_value(
                                                                InputId::KnowledgeContent,
                                                                &content,
                                                                cx,
                                                            );
                                                            app.status_line = format!(
                                                                "已导入 {file_name}，点击保存生效"
                                                            );
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            }))
                                            .child("导入"),
                                    ),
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
                                        self.ai.knowledge_list_scroll.clone(),
                                    )),
                            ),
                    )
                    .child({
                        let mut main_col = div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .rounded_br(px(11.0))
                            .overflow_hidden()
                            .p(spx(14.0))
                            .gap(spx(10.0));

                        if !editing
                            && let Some((doc_idx, doc)) = selected_doc_pair
                        {
                            let export_title = doc.title.clone();
                            let export_content = doc.content.clone();
                            let history_len = doc.history.len();
                            let history_entries = doc.history.clone();

                            main_col = main_col
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(spx(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(spx(6.0))
                                                .child(
                                                    pill_btn("kb-edit-doc", "编辑", false)
                                                        .px(spx(10.0))
                                                        .py(spx(4.0))
                                                        .text_size(spx(11.0))
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.ai.knowledge_editing = true;
                                                                this.focus_input(
                                                                    InputId::KnowledgeContent,
                                                                    window,
                                                                    cx,
                                                                );
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    pill_btn("kb-export-doc", "导出", false)
                                                        .px(spx(10.0))
                                                        .py(spx(4.0))
                                                        .text_size(spx(11.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let safe_name: String = export_title
                                                                    .chars()
                                                                    .map(|c| {
                                                                        if matches!(
                                                                            c,
                                                                            '<' | '>'
                                                                                | ':'
                                                                                | '"'
                                                                                | '/'
                                                                                | '\\'
                                                                                | '|'
                                                                                | '?'
                                                                                | '*'
                                                                        ) {
                                                                            '_'
                                                                        } else {
                                                                            c
                                                                        }
                                                                    })
                                                                    .collect();
                                                                let file_name = if safe_name
                                                                    .ends_with(".md")
                                                                {
                                                                    safe_name
                                                                } else {
                                                                    format!("{safe_name}.md")
                                                                };
                                                                let dir = dirs::download_dir()
                                                                    .unwrap_or_else(|| {
                                                                        std::path::PathBuf::from(
                                                                            ".",
                                                                        )
                                                                    });
                                                                let dest = dir.join(&file_name);
                                                                match std::fs::write(
                                                                    &dest,
                                                                    &export_content,
                                                                ) {
                                                                    Ok(()) => {
                                                                        this.status_line = format!(
                                                                            "已导出知识文档到 {}",
                                                                            dest.display()
                                                                        );
                                                                    }
                                                                    Err(err) => {
                                                                        this.status_line = format!(
                                                                            "导出失败：{err}"
                                                                        );
                                                                    }
                                                                }
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .id("kb-delete-doc")
                                                        .px(spx(10.0))
                                                        .py(spx(4.0))
                                                        .rounded(spx(5.0))
                                                        .bg(bg_tertiary())
                                                        .cursor_pointer()
                                                        .text_size(spx(11.0))
                                                        .text_color(danger())
                                                        .hover(|s| s.bg(bg_hover()))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.delete_ai_knowledge_doc(cx);
                                                        }))
                                                        .child("删除"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(spx(10.5))
                                                .text_color(text_secondary())
                                                .child(format!(
                                                    "{} · rev {} · {} 字",
                                                    if doc.always_include {
                                                        "常驻注入"
                                                    } else {
                                                        "按需检索"
                                                    },
                                                    doc.revision,
                                                    doc.content.chars().count()
                                                )),
                                        ),
                                )
                                .child({
                                    let mut preview = div()
                                        .id("kb-preview-scroll")
                                        .track_scroll(&self.ai.knowledge_preview_scroll)
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_h_0()
                                        .min_w_0()
                                        .pr(spx(10.0))
                                        .gap(spx(10.0))
                                        .overflow_y_scroll()
                                        .child(
                                            div()
                                                .text_size(spx(14.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(text_primary())
                                                .child(doc.title.clone()),
                                        )
                                        .child(if doc.content.trim().is_empty() {
                                            div()
                                                .text_size(spx(11.5))
                                                .text_color(text_secondary())
                                                .child("文档内容为空，点击「编辑」开始编写。")
                                                .into_any_element()
                                        } else {
                                            self.render_rich_md_blocks(
                                                900_000 + doc_idx,
                                                &doc.content,
                                                12.0,
                                                cx,
                                            )
                                            .into_any_element()
                                        });

                                    if history_len > 0 {
                                        let mut hist_box = div()
                                            .flex()
                                            .flex_col()
                                            .gap(spx(6.0))
                                            .mt(spx(8.0))
                                            .pt(spx(8.0))
                                            .border_t_1()
                                            .border_color(border_subtle())
                                            .child(
                                                div()
                                                    .id("kb-history-toggle")
                                                    .flex()
                                                    .items_center()
                                                    .gap(spx(5.0))
                                                    .cursor_pointer()
                                                    .text_size(spx(11.0))
                                                    .text_color(text_secondary())
                                                    .hover(|s| s.text_color(text_primary()))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.ai.knowledge_history_open =
                                                            !this.ai.knowledge_history_open;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        svg()
                                                            .path(if history_open {
                                                                "icons/chevron-down.svg"
                                                            } else {
                                                                "icons/chevron-right.svg"
                                                            })
                                                            .size(spx(10.5))
                                                            .text_color(text_secondary()),
                                                    )
                                                    .child(format!("历史版本（{history_len}）")),
                                            );
                                        if history_open {
                                            for (hi, h) in history_entries.iter().rev().enumerate()
                                            {
                                                let rev = h.revision;
                                                let snippet =
                                                    truncate_chars_simple(h.content.trim(), 140);
                                                hist_box = hist_box.child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(spx(4.0))
                                                        .p(spx(8.0))
                                                        .rounded(spx(6.0))
                                                        .bg(bg_secondary())
                                                        .border_1()
                                                        .border_color(border_subtle())
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(
                                                                    div()
                                                                        .text_size(spx(10.5))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(text_primary())
                                                                        .child(format!(
                                                                            "rev {rev} · {} 字",
                                                                            h.content
                                                                                .chars()
                                                                                .count()
                                                                        )),
                                                                )
                                                                .child(
                                                                    pill_btn(
                                                                        SharedString::from(format!(
                                                                            "kb-restore-{hi}"
                                                                        )),
                                                                        "恢复",
                                                                        false,
                                                                    )
                                                                    .px(spx(7.0))
                                                                    .py(px(2.0))
                                                                    .text_size(spx(10.5))
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.restore_ai_knowledge_revision(
                                                                                rev,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_family(metrics::mono_font())
                                                                .text_size(spx(10.5))
                                                                .text_color(text_secondary())
                                                                .child(snippet),
                                                        ),
                                                );
                                            }
                                        }
                                        preview = preview.child(hist_box);
                                    }

                                    div()
                                        .relative()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_h_0()
                                        .min_w_0()
                                        .child(preview)
                                        .child(crate::ui::vertical_scrollbar(
                                            "kb-preview-sb",
                                            self.ai.knowledge_preview_scroll.clone(),
                                        ))
                                });
                        } else {
                            main_col = main_col
                                .child(self.input_view(InputId::KnowledgeTitle))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(spx(8.0))
                                        .child(
                                            div()
                                                .id("kb-always-include")
                                                .flex()
                                                .items_center()
                                                .gap(spx(6.0))
                                                .px(spx(8.0))
                                                .py(spx(3.0))
                                                .rounded(spx(4.0))
                                                .cursor_pointer()
                                                .bg(if always {
                                                    bg_active_pill()
                                                } else {
                                                    bg_tertiary()
                                                })
                                                .text_size(spx(11.0))
                                                .text_color(if always {
                                                    accent()
                                                } else {
                                                    text_secondary()
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.ai.knowledge_always_include =
                                                        !this.ai.knowledge_always_include;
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
                                                .gap(spx(6.0))
                                                .when(has_selected, |d| {
                                                    d.child(
                                                        pill_btn("kb-cancel-edit", "取消", false)
                                                            .px(spx(10.0))
                                                            .py(spx(4.0))
                                                            .text_size(spx(11.0))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    if let Some(id) = this
                                                                        .ai.knowledge_selected_id
                                                                        .clone()
                                                                    {
                                                                        this.select_ai_knowledge_doc(
                                                                            &id,
                                                                            cx,
                                                                        );
                                                                    } else {
                                                                        this.ai.knowledge_editing =
                                                                            false;
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("kb-delete-doc")
                                                            .px(spx(10.0))
                                                            .py(spx(4.0))
                                                            .rounded(spx(5.0))
                                                            .bg(bg_tertiary())
                                                            .cursor_pointer()
                                                            .text_size(spx(11.0))
                                                            .text_color(danger())
                                                            .hover(|s| s.bg(bg_hover()))
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.delete_ai_knowledge_doc(
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("删除"),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id("kb-save-doc")
                                                        .px(spx(14.0))
                                                        .py(spx(4.0))
                                                        .rounded(spx(5.0))
                                                        .bg(accent())
                                                        .cursor_pointer()
                                                        .text_size(spx(11.0))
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
                                        .min_w_0()
                                        .child(self.input_view(InputId::KnowledgeContent)),
                                );
                        }
                        main_col
                    }),
            );

        crate::ui::modal_backdrop("ai-knowledge-modal-backdrop").child(card)
    }

    fn render_ai_workspace_empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let host_count = self
            .ai
            .workspace_hosts
            .iter()
            .filter(|cid| self.connections.iter().any(|c| &c.profile.id == *cid))
            .count();
        let subtitle = if host_count == 0 {
            "独立工作台支持通用对话，也可在左侧「关联主机」绑定一台或多台服务器提供上下文。"
                .to_owned()
        } else {
            format!("已关联 {host_count} 台主机，提问时会自动携带服务器信息上下文。")
        };

        let mut grid = div().flex().flex_wrap().gap(spx(8.0)).pt(spx(14.0));
        for (idx, &(icon, label, prompt)) in QUICK_PROMPTS.iter().enumerate() {
            grid = grid.child(
                div()
                    .id(("ai-ws-quick-prompt", idx))
                    .flex()
                    .items_center()
                    .gap(spx(9.0))
                    .w(spx(360.0))
                    .px(spx(12.0))
                    .py(spx(11.0))
                    .rounded(spx(8.0))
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
                    .child(svg().path(icon).size(spx(14.0)).text_color(accent()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(spx(11.5))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(text_primary())
                            .child(label),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(spx(10.5))
                            .text_color(icon_muted()),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(6.0))
            .pt(spx(48.0))
            .child(
                div()
                    .text_size(spx(18.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("AI 会话工作台"),
            )
            .child(
                div()
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child(subtitle),
            )
            .child(grid)
    }

    fn visible_bg_jobs(&self) -> Vec<&lc_mcp::McpJobSummary> {
        let target_cids = self.current_ai_host_ids();
        let active_sid = self
            .active_session_idx
            .and_then(|i| self.sessions.get(i))
            .map(|s| s.session_id.as_str());
        let mut jobs: Vec<&lc_mcp::McpJobSummary> = self
            .ai
            .bg_jobs
            .iter()
            .filter(|j| {
                if let Some(cid) = j.connection_id.as_deref()
                    && !target_cids.is_empty()
                {
                    return target_cids.iter().any(|id| id == cid);
                }
                if let Some(sid) = active_sid
                    && j.session_id == sid
                {
                    return true;
                }
                j.ai_scope_id.as_deref() == Some(self.ai.active_scope_id.as_str())
                    || target_cids.is_empty()
            })
            .collect();
        let mut active_count = 0usize;
        let mut finished_count = 0usize;
        jobs.retain(|j| {
            if j.status.is_active() {
                active_count += 1;
                true
            } else if finished_count < 6 {
                finished_count += 1;
                true
            } else {
                false
            }
        });
        let _ = active_count;
        jobs
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_background_task_float(
        &self,
        id_prefix: &'static str,
        bottom_px: f32,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let jobs = self.visible_bg_jobs();
        if jobs.is_empty() {
            return None;
        }

        let running_count = jobs
            .iter()
            .filter(|j| j.status == lc_mcp::McpJobStatus::Running)
            .count();
        let scheduled_count = jobs
            .iter()
            .filter(|j| j.status == lc_mcp::McpJobStatus::Scheduled)
            .count();
        let has_error = jobs.iter().any(|j| {
            matches!(
                j.status,
                lc_mcp::McpJobStatus::Failed | lc_mcp::McpJobStatus::Timeout
            )
        });
        let is_running = running_count > 0;
        let is_scheduled_only = !is_running && scheduled_count > 0;
        let is_dragging = self.ai.task_float_drag.is_some_and(|d| d.active);
        let tucked_edge = if is_dragging {
            None
        } else {
            self.ai.task_float_tucked
        };

        let bounds_cell = std::rc::Rc::clone(&self.ai.task_float_bounds);
        let measured = self.ai.task_float_bounds.get();
        let cw = f32::from(measured.size.width);
        let ch = f32::from(measured.size.height);
        let has_bounds = cw >= 80.0 && ch >= 80.0;

        let trigger_size = if tucked_edge.is_some() {
            28.0_f32
        } else {
            38.0_f32
        };
        let pad_x = 12.0_f32;
        let pad_top = 10.0_f32;
        let (left_px, top_px) = if let Some(drag) = self.ai.task_float_drag.filter(|d| d.active) {
            (drag.current_left, drag.current_top)
        } else if has_bounds {
            let min_x = pad_x;
            let max_x = (cw - pad_x - trigger_size).max(min_x);
            let min_y = pad_top;
            let max_y = (ch - bottom_px - trigger_size).max(min_y);
            let x = min_x + (max_x - min_x) * self.ai.task_float_x_ratio.clamp(0.0, 1.0);
            let y = min_y + (max_y - min_y) * self.ai.task_float_y_ratio.clamp(0.0, 1.0);
            match tucked_edge {
                Some(crate::app::AiTaskFloatEdge::Left) => (-8.0, y),
                Some(crate::app::AiTaskFloatEdge::Right) => (cw - trigger_size + 8.0, y),
                Some(crate::app::AiTaskFloatEdge::Top) => (x, -8.0),
                Some(crate::app::AiTaskFloatEdge::Bottom) => (x, ch - trigger_size + 8.0),
                None => (x, y),
            }
        } else {
            (0.0, 0.0)
        };

        let now_ms = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(0);

        let popover_el = self.ai.task_panel_open.then(|| {
            let mut body = div()
                .id(SharedString::from(format!("{id_prefix}-body")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(spx(8.0))
                .gap(spx(6.0));

            for (idx, job) in jobs.iter().enumerate() {
                let job_id = job.job_id.clone();
                let job_id_stop = job.job_id.clone();
                let is_expanded = self.ai.task_expanded_jobs.contains(&job.job_id);
                let (dot_color, status_label) = match job.status {
                    lc_mcp::McpJobStatus::Running => (accent(), "运行中"),
                    lc_mcp::McpJobStatus::Scheduled => (text_secondary(), "待执行"),
                    lc_mcp::McpJobStatus::Completed => (success(), "已完成"),
                    lc_mcp::McpJobStatus::Failed => (danger(), "失败"),
                    lc_mcp::McpJobStatus::Timeout => (danger(), "超时"),
                    lc_mcp::McpJobStatus::Cancelled => (text_secondary(), "已取消"),
                };
                let timing_text = if job.status == lc_mcp::McpJobStatus::Scheduled {
                    let rem_secs = job
                        .due_at
                        .map_or(0, |d| (d.saturating_sub(now_ms) + 999) / 1000)
                        .max(0);
                    format_duration_short(rem_secs, true)
                } else {
                    let end = job.finished_at.unwrap_or(now_ms);
                    let elapsed = (end.saturating_sub(job.started_at) / 1000).max(0);
                    format_duration_short(elapsed, false)
                };
                let cmd_line = job.command.split_whitespace().collect::<Vec<_>>().join(" ");
                let detail = is_expanded
                    .then(|| self.ai.task_job_details.get(&job.job_id))
                    .flatten();

                body = body.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-row-{idx}")))
                        .flex()
                        .flex_col()
                        .gap(spx(4.0))
                        .p(spx(8.0))
                        .rounded(spx(6.0))
                        .bg(bg_panel())
                        .border_1()
                        .border_color(border_subtle())
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-head-{idx}")))
                                .flex()
                                .items_center()
                                .gap(spx(6.0))
                                .min_w_0()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.ai.task_expanded_jobs.remove(&job_id) {
                                        this.ai.task_expanded_jobs.insert(job_id.clone());
                                        if let Some(d) = this.backend.get_bg_job_detail(&job_id) {
                                            this.ai.task_job_details.insert(job_id.clone(), d);
                                        }
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .size(spx(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(dot_color),
                                )
                                .when_some(
                                    job.connection_name.as_deref().filter(|s| !s.is_empty()),
                                    |d, host| {
                                        d.child(
                                            div().flex_shrink_0().child(badge_pill(
                                                host.to_owned(),
                                                text_secondary(),
                                            )),
                                        )
                                    },
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(metrics::mono_font())
                                        .text_size(spx(10.5))
                                        .text_color(text_primary())
                                        .child(cmd_line),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(spx(10.5))
                                        .text_color(dot_color)
                                        .child(status_label),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(spx(10.0))
                                        .text_color(text_secondary())
                                        .child(timing_text),
                                )
                                .when(job.status.is_active(), |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "{id_prefix}-stop-{idx}"
                                            )))
                                            .px(spx(5.0))
                                            .py(px(1.5))
                                            .rounded(spx(4.0))
                                            .border_1()
                                            .border_color(danger())
                                            .cursor_pointer()
                                            .text_size(spx(10.0))
                                            .text_color(danger())
                                            .hover(|s| s.bg(bg_hover()))
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let _ = this.backend.cancel_bg_job(&job_id_stop);
                                                cx.notify();
                                            }))
                                            .child(
                                                if job.status == lc_mcp::McpJobStatus::Scheduled {
                                                    "取消"
                                                } else {
                                                    "停止"
                                                },
                                            ),
                                    )
                                }),
                        )
                        .when_some(job.note.as_deref().filter(|s| !s.is_empty()), |d, note| {
                            d.child(
                                div()
                                    .text_size(spx(10.5))
                                    .text_color(text_secondary())
                                    .truncate()
                                    .child(note.to_owned()),
                            )
                        })
                        .when_some(detail, |d, det| {
                            let stdout_preview = truncate_chars_simple(det.stdout.trim(), 1200);
                            let stderr_preview = truncate_chars_simple(det.stderr.trim(), 600);
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(spx(4.0))
                                    .pt(spx(4.0))
                                    .border_t_1()
                                    .border_color(border_subtle())
                                    .child(
                                        div()
                                            .font_family(metrics::mono_font())
                                            .text_size(spx(10.5))
                                            .text_color(text_primary())
                                            .p(spx(6.0))
                                            .rounded(spx(4.0))
                                            .bg(bg_primary())
                                            .child(det.summary.command.clone()),
                                    )
                                    .when_some(det.summary.error.as_ref(), |el, err| {
                                        el.child(
                                            div()
                                                .text_size(spx(10.5))
                                                .text_color(danger())
                                                .child(err.clone()),
                                        )
                                    })
                                    .when(!stdout_preview.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .font_family(metrics::mono_font())
                                                .text_size(spx(10.5))
                                                .text_color(text_secondary())
                                                .p(spx(6.0))
                                                .rounded(spx(4.0))
                                                .bg(bg_primary())
                                                .child(stdout_preview),
                                        )
                                    })
                                    .when(!stderr_preview.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .font_family(metrics::mono_font())
                                                .text_size(spx(10.5))
                                                .text_color(danger())
                                                .p(spx(6.0))
                                                .rounded(spx(4.0))
                                                .bg(bg_primary())
                                                .child(stderr_preview),
                                        )
                                    })
                                    .when(
                                        !det.summary.status.is_active()
                                            && det.stdout.trim().is_empty()
                                            && det.stderr.trim().is_empty()
                                            && det.summary.error.is_none(),
                                        |el| {
                                            el.child(
                                                div()
                                                    .text_size(spx(10.5))
                                                    .text_color(text_secondary())
                                                    .child("(无输出)"),
                                            )
                                        },
                                    ),
                            )
                        }),
                );
            }

            let pop_w = if has_bounds {
                340.0_f32.min((cw - 24.0).max(240.0))
            } else {
                340.0
            };
            let mut pop = div()
                .absolute()
                .flex()
                .flex_col()
                .w(px(pop_w))
                .max_h(spx(340.0))
                .rounded(spx(10.0))
                .bg(bg_secondary())
                .border_1()
                .border_color(border_color())
                .shadow_lg()
                .overflow_hidden()
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                });

            if has_bounds {
                let align_right = left_px + trigger_size * 0.5 > cw * 0.5;
                let pop_left = if align_right {
                    (left_px + trigger_size - pop_w).clamp(12.0, (cw - pop_w - 12.0).max(12.0))
                } else {
                    left_px.clamp(12.0, (cw - pop_w - 12.0).max(12.0))
                };
                let open_above = top_px + trigger_size >= ch - top_px;
                pop = pop.left(px(pop_left));
                if open_above {
                    pop = pop.bottom(px((ch - top_px + 8.0).max(12.0)));
                } else {
                    pop = pop.top(px((top_px + trigger_size + 8.0).min((ch - 120.0).max(12.0))));
                }
            } else {
                pop = pop.right(px(16.0)).bottom(px(bottom_px + 46.0));
            }

            pop.child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(6.0))
                    .px(spx(10.0))
                    .py(spx(8.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .flex_shrink_0()
                    .child(
                        svg()
                            .path("icons/background-tasks.svg")
                            .size(spx(12.0))
                            .text_color(if is_running { accent() } else { icon_muted() }),
                    )
                    .child(
                        div()
                            .text_size(spx(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_primary())
                            .child("后台任务"),
                    )
                    .when(running_count > 0, |d| {
                        d.child(badge_pill(format!("{running_count} 运行中"), accent()))
                    })
                    .when(scheduled_count > 0, |d| {
                        d.child(badge_pill(
                            format!("{scheduled_count} 待执行"),
                            text_secondary(),
                        ))
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-close")))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(spx(18.0))
                            .rounded(spx(4.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai.task_panel_open = false;
                                cx.notify();
                            }))
                            .child(
                                svg()
                                    .path("icons/close.svg")
                                    .size(spx(10.5))
                                    .text_color(text_secondary()),
                            ),
                    ),
            )
            .child(body)
        });

        let badge_count = if running_count > 0 {
            running_count
        } else {
            scheduled_count
        };
        let drag_start_left = left_px.max(0.0);
        let drag_start_top = top_px.max(0.0);
        let mut trigger = div()
            .id(SharedString::from(format!("{id_prefix}-trigger")))
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .size(spx(trigger_size))
            .rounded_full()
            .bg(bg_secondary())
            .border_1()
            .border_color(if is_running {
                accent()
            } else if has_error {
                danger()
            } else {
                border_color()
            })
            .shadow_md()
            .occlude()
            .cursor(if is_dragging {
                gpui::CursorStyle::ClosedHand
            } else {
                gpui::CursorStyle::OpenHand
            })
            .hover(|s| s.bg(bg_hover()))
            .tooltip(make_tooltip(if tucked_edge.is_some() {
                "后台任务（点击展开，按住拖动可移动位置）"
            } else {
                "后台任务（点击查看详情，按住拖动可移动或贴边收起）"
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let cur_bounds = this.ai.task_float_bounds.get();
                    let w = f32::from(cur_bounds.size.width);
                    let h = f32::from(cur_bounds.size.height);
                    let start_l = if w >= 80.0 {
                        drag_start_left.clamp(0.0, (w - 38.0).max(0.0))
                    } else {
                        0.0
                    };
                    let start_t = if h >= 80.0 {
                        drag_start_top.clamp(0.0, (h - 38.0).max(0.0))
                    } else {
                        0.0
                    };
                    this.ai.task_float_drag = Some(crate::app::AiTaskFloatDrag {
                        start_mouse: ev.position,
                        start_left: start_l,
                        start_top: start_t,
                        current_left: start_l,
                        current_top: start_t,
                        active: false,
                    });
                }),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                if std::mem::take(&mut this.suppress_next_task_click) {
                    return;
                }
                if this.ai.task_float_tucked.is_some() {
                    this.ai.task_float_tucked = None;
                }
                this.ai.task_panel_open = !this.ai.task_panel_open;
                cx.notify();
            }))
            .child(
                svg()
                    .path("icons/background-tasks.svg")
                    .size(spx(if tucked_edge.is_some() { 13.0 } else { 16.0 }))
                    .text_color(if is_running {
                        accent()
                    } else if has_error {
                        danger()
                    } else {
                        text_secondary()
                    }),
            )
            .when(badge_count > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-4.0))
                        .right(px(-4.0))
                        .min_w(spx(16.0))
                        .h(spx(16.0))
                        .px(spx(3.0))
                        .rounded_full()
                        .bg(if is_scheduled_only {
                            bg_tertiary()
                        } else {
                            accent()
                        })
                        .border_1()
                        .border_color(bg_secondary())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(spx(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_scheduled_only {
                            text_secondary()
                        } else {
                            accent_text()
                        })
                        .child(if badge_count > 99 {
                            "99+".to_owned()
                        } else {
                            badge_count.to_string()
                        }),
                )
            })
            .when(has_error && !is_running, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .size(spx(8.0))
                        .rounded_full()
                        .bg(danger())
                        .border_1()
                        .border_color(bg_secondary()),
                )
            });

        if has_bounds {
            trigger = trigger.left(px(left_px)).top(px(top_px));
        } else {
            trigger = trigger.right(px(16.0)).bottom(px(bottom_px));
        }

        let bounds_probe = gpui::canvas(
            move |bounds, _, _| {
                if f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0 {
                    bounds_cell.set(bounds);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        Some(
            div()
                .absolute()
                .inset_0()
                .child(bounds_probe)
                .children(popover_el)
                .child(trigger)
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn render_ai_drawer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Rebuilt by the selectable text blocks rendered this frame.
        self.ai.sel_registry.borrow_mut().clear();
        let header = self.render_ai_header(cx);
        let threads_card = self
            .ai
            .show_threads
            .then(|| self.render_ai_threads_panel(cx).into_any_element());
        // AI settings open as a dialog (see ai_settings.rs).
        let config_card: Option<gpui::AnyElement> = None;

        let total_msgs = self.ai.messages.len();
        if self.ai.drawer_list.item_count() != total_msgs {
            self.ai.drawer_list.reset(total_msgs);
            if total_msgs > 0 {
                self.ai.drawer_list.set_follow_mode(gpui::FollowMode::Tail);
                self.ai.drawer_list.scroll_to_end();
            }
        }

        let scroll_btn = self.render_ai_scroll_to_bottom(
            "ai-drawer-scroll-bottom",
            self.ai.drawer_list.clone(),
            cx,
        );
        let float_bottom = if scroll_btn.is_some() { 52.0 } else { 14.0 };
        let msg_area = if total_msgs == 0 {
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .w_full()
                        .h_full()
                        .px(spx(14.0))
                        .py(spx(12.0))
                        .child(Self::render_ai_empty_state(cx)),
                )
                .when_some(
                    self.render_ai_background_task_float("ai-drawer-task", float_bottom, cx),
                    gpui::ParentElement::child,
                )
        } else {
            let drawer_list = gpui::list(
                self.ai.drawer_list.clone(),
                cx.processor(|this, idx, _window, cx| {
                    let Some(msg) = this.ai.messages.get(idx) else {
                        return div().into_any_element();
                    };
                    let is_last = idx + 1 == this.ai.messages.len();
                    div()
                        .w_full()
                        .px(spx(14.0))
                        .when(idx == 0, |d| d.pt(spx(12.0)))
                        .pb(spx(14.0))
                        .child(this.render_ai_ws_message(idx, msg, is_last, true, cx))
                        .into_any_element()
                }),
            )
            .flex_1()
            .w_full()
            .h_full();
            div()
                .relative()
                .flex()
                .flex_1()
                .w_full()
                .min_h_0()
                .child(drawer_list)
                .child(crate::ui::list_vertical_scrollbar(
                    "ai-drawer-messages-sb",
                    self.ai.drawer_list.clone(),
                ))
                .when_some(scroll_btn, gpui::ParentElement::child)
                .when_some(
                    self.render_ai_background_task_float("ai-drawer-task", float_bottom, cx),
                    gpui::ParentElement::child,
                )
        };

        let composer = div()
            .flex_shrink_0()
            .px(spx(12.0))
            .pt(spx(6.0))
            .pb(spx(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(spx(6.0))
                    .w_full()
                    .children(self.render_ai_approval_card(cx))
                    .child(self.render_ai_ws_composer(true, cx)),
            );

        let mut drawer = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .child(header)
            .child(msg_area)
            .child(composer);

        if let Some(popover_body) = threads_card.or(config_card) {
            drawer = drawer
                .child(
                    div()
                        .id("ai-drawer-popover-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.ai.show_threads = false;
                                this.ai.show_config = false;
                                cx.notify();
                            }),
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(|this, _, _, cx| {
                                this.ai.show_threads = false;
                                this.ai.show_config = false;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(44.0))
                        .left(px(10.0))
                        .right(px(10.0))
                        .rounded(spx(8.0))
                        .shadow_lg()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(popover_body),
                );
        }

        drawer
    }

    fn render_ai_model_badge(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let model_label = if self.ai.profile.model.trim().is_empty() {
            "未配置模型".to_owned()
        } else {
            self.ai.profile.model.clone()
        };

        div()
            .id("ai-model-badge")
            .flex()
            .items_center()
            .gap(spx(4.5))
            .max_w(spx(if compact { 126.0 } else { 190.0 }))
            .px(spx(6.0))
            .py(spx(3.0))
            .rounded(spx(6.0))
            .when(self.ai.show_model_picker, |d| d.bg(bg_active_pill()))
            .hover(|s| s.bg(bg_hover()))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.ai.show_model_picker = !this.ai.show_model_picker;
                if this.ai.show_model_picker {
                    this.ai.show_threads = false;
                    this.ai.show_config = false;
                }
                cx.notify();
            }))
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .truncate()
                    .text_size(spx(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if self.ai.show_model_picker {
                        accent()
                    } else {
                        text_primary()
                    })
                    .child(model_label),
            )
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(spx(10.0))
                    .flex_shrink_0()
                    .text_color(if self.ai.show_model_picker {
                        accent()
                    } else {
                        icon_muted()
                    }),
            )
    }

    fn render_ai_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self
            .ai
            .threads
            .iter()
            .find(|t| t.scope_id == self.ai.active_scope_id && t.id == self.ai.active_thread_id)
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
            .gap(spx(8.0))
            .h(spx(44.0))
            .flex_shrink_0()
            .px(spx(14.0))
            .bg(bg_secondary())
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(spx(5.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        icon_btn(
                            "ai-drawer-expand",
                            "icons/ai-chat.svg",
                            20.0,
                            12.5,
                            false,
                            icon_muted(),
                        )
                        .tooltip(crate::ui::make_tooltip("在独立 AI 会话中打开"))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                let hosts = active_conn_id.clone().map(|id| vec![id]);
                                this.open_ai_workspace(hosts);
                                this.focus_input(InputId::AiPrompt, window, cx);
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(spx(11.5))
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
            .gap(spx(3.0))
            .child(
                div()
                    .id("ai-new-thread")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(22.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip("新对话"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.new_ai_thread();
                        this.ai.show_threads = false;
                        this.ai.confirm_exec_key = None;
                        cx.notify();
                    }))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(spx(14.0))
                            .text_color(icon_muted()),
                    ),
            )
            .child(
                div()
                    .id("ai-toggle-threads")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(spx(22.0))
                    .rounded(spx(5.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip("历史对话"))
                    .when(self.ai.show_threads, |d| d.bg(bg_active_pill()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.show_threads = !this.ai.show_threads;
                        if this.ai.show_threads {
                            this.ai.show_config = false;
                            this.ai.show_model_picker = false;
                        }
                        cx.notify();
                    }))
                    .child(svg().path("icons/history.svg").size(spx(13.0)).text_color(
                        if self.ai.show_threads {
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
                    20.0,
                    11.5,
                    self.ai.show_config,
                    if self.ai.show_config {
                        accent()
                    } else {
                        icon_muted()
                    },
                )
                .tooltip(crate::ui::make_tooltip("AI 模型设置"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai.show_config = !this.ai.show_config;
                    if this.ai.show_config {
                        this.ai.show_threads = false;
                        this.ai.show_model_picker = false;
                    }
                    cx.notify();
                })),
            )
            .child(
                icon_btn(
                    "ai-clear-chat",
                    "icons/trash.svg",
                    20.0,
                    11.5,
                    false,
                    icon_muted(),
                )
                .tooltip(crate::ui::make_tooltip("清空当前对话"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ai.messages.clear();
                    this.sync_ai_lists_reset(false);
                    this.ai.confirm_exec_key = None;
                    this.persist_ai_history();
                    "已清空当前对话".clone_into(&mut this.status_line);
                    cx.notify();
                })),
            )
            .child(
                icon_btn(
                    "ai-drawer-close",
                    "icons/close.svg",
                    20.0,
                    11.5,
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
            thread.scope_id == self.ai.active_scope_id && thread.id == self.ai.active_thread_id;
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
            .gap(spx(6.0))
            .px(spx(7.0))
            .py(spx(5.0))
            .rounded(spx(5.0))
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
                this.ai.show_threads = false;
                this.ai.confirm_exec_key = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(spx(10.5))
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
                    .size(spx(16.0))
                    .rounded(spx(4.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_tertiary()))
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.delete_ai_thread(&delete_scope, &delete_id);
                        this.ai.confirm_exec_key = None;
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
            .gap(spx(3.0))
            .max_h(spx(180.0))
            .overflow_y_scroll();

        if self.ai.threads.is_empty() {
            rows = rows.child(
                div()
                    .py(spx(6.0))
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .child("暂无历史对话"),
            );
        } else {
            for (idx, thread) in self.ai.threads.iter().enumerate() {
                if !thread.archived {
                    rows = rows.child(self.render_ai_thread_row(idx, thread, cx));
                }
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(spx(6.0))
            .p(spx(9.0))
            .rounded(spx(8.0))
            .bg(bg_panel())
            .border_1()
            .border_color(border_color())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child("历史对话"),
                    )
                    .child(
                        pill_btn("ai-threads-new-btn", "+ 新建对话", false)
                            .px(spx(6.0))
                            .py(px(2.0))
                            .text_size(spx(10.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.new_ai_thread();
                                this.ai.show_threads = false;
                                this.ai.confirm_exec_key = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(rows)
    }

    #[allow(clippy::too_many_lines)]
    fn render_ai_model_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cur_proto = self.ai.profile.protocol;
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
                .px(spx(12.0))
                .py(spx(4.0))
                .text_size(spx(10.5))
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
                    .gap(spx(8.0))
                    .px(spx(12.0))
                    .py(spx(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ai.profile.protocol = proto;
                        this.ai.show_model_picker = false;
                        match this.backend.save_ai_profile(&this.ai.profile) {
                            Ok(()) => {
                                this.ai.provider_groups = this.backend.load_ai_provider_groups();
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
                            .text_size(spx(11.5))
                            .text_color(text_primary())
                            .child(label),
                    )
                    .when(active, |d| {
                        d.child(
                            svg()
                                .path("icons/check.svg")
                                .size(spx(12.0))
                                .flex_shrink_0()
                                .text_color(text_primary()),
                        )
                    }),
            );
        }

        let has_grouped_models = self.ai.provider_groups.iter().any(|g| !g.models.is_empty());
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
            for group in &self.ai.provider_groups {
                if group.models.is_empty() {
                    continue;
                }
                if !first_group {
                    models_scroll = models_scroll.child(
                        div()
                            .h(px(1.0))
                            .mx(spx(8.0))
                            .my(spx(4.0))
                            .bg(border_subtle()),
                    );
                }
                first_group = false;
                models_scroll = models_scroll.child(
                    div()
                        .px(spx(12.0))
                        .pt(spx(4.0))
                        .pb(spx(3.0))
                        .text_size(spx(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text_secondary())
                        .child(group.name.clone()),
                );
                for model in &group.models {
                    let provider_id = group.id.clone();
                    let model_id = model.clone();
                    let active = group.is_active && self.ai.profile.model == *model;
                    let item_id = row_seq;
                    row_seq += 1;
                    models_scroll = models_scroll.child(
                        div()
                            .id(("ai-picker-model", item_id))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(spx(8.0))
                            .px(spx(12.0))
                            .py(spx(6.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ai.show_model_picker = false;
                                match this
                                    .backend
                                    .switch_ai_provider_model(&provider_id, &model_id)
                                {
                                    Ok(profile) => {
                                        this.ai.profile = profile;
                                        this.set_input_value(
                                            InputId::AiModel,
                                            model_id.clone(),
                                            cx,
                                        );
                                        this.ai.provider_groups =
                                            this.backend.load_ai_provider_groups();
                                        this.ai.discovered_models =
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
                                    .text_size(spx(11.5))
                                    .text_color(text_primary())
                                    .child(model.clone()),
                            )
                            .when(active, |d| {
                                d.child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(spx(12.0))
                                        .flex_shrink_0()
                                        .text_color(text_primary()),
                                )
                            }),
                    );
                }
            }
        } else if !self.ai.discovered_models.is_empty() {
            models_scroll = models_scroll.child(
                div()
                    .px(spx(12.0))
                    .pt(spx(4.0))
                    .pb(spx(3.0))
                    .text_size(spx(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_secondary())
                    .child("可用模型"),
            );
            for (idx, model) in self.ai.discovered_models.iter().enumerate() {
                let model_id = model.clone();
                let active = self.ai.profile.model == *model;
                models_scroll = models_scroll.child(
                    div()
                        .id(("ai-picker-model-fb", idx))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(spx(8.0))
                        .px(spx(12.0))
                        .py(spx(6.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_hover()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ai.profile.model.clone_from(&model_id);
                            this.set_input_value(InputId::AiModel, model_id.clone(), cx);
                            this.ai.show_model_picker = false;
                            match this.backend.save_ai_profile(&this.ai.profile) {
                                Ok(()) => {
                                    this.ai.provider_groups =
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
                                .text_size(spx(11.5))
                                .text_color(text_primary())
                                .child(model.clone()),
                        )
                        .when(active, |d| {
                            d.child(
                                svg()
                                    .path("icons/check.svg")
                                    .size(spx(12.0))
                                    .flex_shrink_0()
                                    .text_color(text_primary()),
                            )
                        }),
                );
            }
        } else {
            models_scroll = models_scroll.child(
                div()
                    .px(spx(12.0))
                    .py(spx(8.0))
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .child("暂无模型列表，点击下方拉取或设置"),
            );
        }

        div()
            .flex()
            .flex_col()
            .w(spx(240.0))
            .max_h(spx(360.0))
            .py(spx(6.0))
            .rounded(spx(12.0))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .overflow_hidden()
            .child(proto_section)
            .child(
                div()
                    .h(px(1.0))
                    .mx(spx(8.0))
                    .my(spx(4.0))
                    .bg(border_subtle()),
            )
            .child(models_scroll)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(spx(10.0))
                    .pt(spx(6.0))
                    .mt(spx(4.0))
                    .border_t_1()
                    .border_color(border_subtle())
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("ai-picker-refresh-models")
                            .px(spx(6.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                "正在拉取模型列表…".clone_into(&mut this.status_line);
                                this.backend.discover_ai_models(this.ai.profile.clone());
                                cx.notify();
                            }))
                            .child("拉取模型"),
                    )
                    .child(
                        div()
                            .id("ai-picker-open-cfg")
                            .px(spx(6.0))
                            .py(spx(3.0))
                            .rounded(spx(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(bg_hover()).text_color(text_primary()))
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai.show_model_picker = false;
                                this.ai.show_config = true;
                                cx.notify();
                            }))
                            .child("设置"),
                    ),
            )
    }

    fn render_ai_empty_state(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut actions = div().flex().flex_col().gap(px(2.0)).pt(spx(10.0));
        for (idx, &(icon, label, prompt)) in QUICK_PROMPTS.iter().enumerate() {
            actions = actions.child(
                div()
                    .id(("ai-quick-prompt", idx))
                    .flex()
                    .items_center()
                    .gap(spx(10.0))
                    .px(spx(9.0))
                    .h(spx(36.0))
                    .rounded(spx(metrics::RADIUS))
                    .cursor_pointer()
                    .hover(|s| s.bg(bg_hover()))
                    .tooltip(crate::ui::make_tooltip(prompt))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send_quick_ai_prompt(prompt);
                        cx.notify();
                    }))
                    .child(svg().path(icon).size(spx(14.0)).text_color(accent()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(spx(metrics::BODY))
                            .text_color(text_primary())
                            .child(label),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(spx(10.5))
                            .text_color(icon_muted()),
                    ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(spx(6.0))
            .pt(spx(32.0))
            .px(spx(6.0))
            .child(
                div()
                    .px(spx(9.0))
                    .text_size(spx(15.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child("需要排查什么？"),
            )
            .child(
                div()
                    .px(spx(9.0))
                    .text_size(spx(11.5))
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
        let confirming = self.ai.confirm_exec_key.as_deref() == Some(block_key.as_str());
        let code_copy = code.to_owned();
        let code_insert = code.to_owned();
        let code_exec = code.to_owned();

        div()
            .flex()
            .items_center()
            .gap(spx(4.0))
            .child(
                div()
                    .id(SharedString::from(format!(
                        "ai-cb-copy-{msg_idx}-{block_idx}"
                    )))
                    .px(spx(5.0))
                    .py(px(1.5))
                    .rounded(spx(4.0))
                    .bg(bg_primary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(spx(10.0))
                    .text_color(text_secondary())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(code_copy.clone()));
                        this.ai.confirm_exec_key = None;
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
                    .px(spx(5.0))
                    .py(px(1.5))
                    .rounded(spx(4.0))
                    .bg(bg_primary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(spx(10.0))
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
                        this.ai.confirm_exec_key = None;
                        cx.notify();
                    }))
                    .child("填入"),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "ai-cb-exec-{msg_idx}-{block_idx}"
                    )))
                    .px(spx(5.0))
                    .py(px(1.5))
                    .rounded(spx(4.0))
                    .bg(if confirming { danger() } else { accent() })
                    .hover(move |s| s.bg(if confirming { danger() } else { accent_hover() }))
                    .cursor_pointer()
                    .text_size(spx(10.0))
                    .text_color(accent_text())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.ai.confirm_exec_key.as_deref() == Some(block_key.as_str()) {
                            let trimmed = code_exec.trim_end_matches(['\r', '\n']);
                            let payload = format!("{trimmed}\n");
                            if this
                                .send_bytes_to_focused_terminal(Bytes::from(payload.into_bytes()))
                            {
                                "已在终端执行命令".clone_into(&mut this.status_line);
                            } else {
                                "没有可执行的活跃 SSH 终端".clone_into(&mut this.status_line);
                            }
                            this.ai.confirm_exec_key = None;
                        } else {
                            this.ai.confirm_exec_key = Some(block_key.clone());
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
            .rounded(spx(8.0))
            .bg(bg_secondary())
            .border_1()
            .border_color(border_subtle())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(spx(6.0))
                    .px(spx(10.0))
                    .py(spx(5.0))
                    .bg(bg_panel())
                    .border_b_1()
                    .border_color(border_subtle())
                    .child(
                        div()
                            .font_family(metrics::mono_font())
                            .text_size(spx(10.5))
                            .text_color(text_secondary())
                            .child(lang_label),
                    )
                    .child(self.render_ai_code_actions(msg_idx, block_idx, code, cx)),
            )
            .child(
                div()
                    .px(spx(10.0))
                    .py(spx(7.0))
                    .font_family(metrics::mono_font())
                    .text_size(spx(11.0))
                    .line_height(spx(17.5))
                    .text_color(text_primary())
                    // Code blocks select on their own; they have a copy button for the whole block.
                    .child(self.render_selectable_styled_text(
                        ai_sel_key(msg_idx as u64, block_idx as u64, 99),
                        ai_sel_key(msg_idx as u64, block_idx as u64, 99),
                        0,
                        SharedString::from(code_display),
                        Vec::new(),
                        cx,
                    )),
            )
    }

    pub(crate) fn render_ai_api_key_field(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let toggle_label = if self.ai.reveal_key {
            "隐藏"
        } else {
            "显示"
        };

        div()
            .flex()
            .items_center()
            .gap(spx(6.0))
            .child(
                div()
                    .w(spx(64.0))
                    .flex_shrink_0()
                    .text_size(spx(11.5))
                    .text_color(text_secondary())
                    .child("密钥"),
            )
            .child(div().flex_1().child(self.input_view(InputId::AiApiKey)))
            .child(
                div()
                    .id("ai-toggle-key-reveal")
                    .px(spx(6.0))
                    .py(spx(3.0))
                    .rounded(spx(5.0))
                    .bg(bg_tertiary())
                    .hover(|s| s.bg(bg_hover()))
                    .cursor_pointer()
                    .text_size(spx(10.5))
                    .text_color(text_secondary())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ai.reveal_key = !this.ai.reveal_key;
                        this.set_input_masked(InputId::AiApiKey, !this.ai.reveal_key, cx);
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
                ..AiUsage::default()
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

    #[test]
    fn cached_rich_markdown_reuses_parsed_arc_and_preserves_spans() {
        use super::{CachedRichMdBlock, InlineSpanKind, cached_rich_markdown};
        use std::sync::Arc;

        let src = "## 标题 **加粗**\n\n段落含 `code` 与 [链接](https://example.com)\n\n```sql\nSELECT 1;\n```";
        let first = cached_rich_markdown(src);
        let second = cached_rich_markdown(src);
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.len(), 3);
        assert!(matches!(
            &first[0],
            CachedRichMdBlock::Heading { level: 2, inline }
            if inline.plain.as_ref() == "标题 加粗"
                && inline.spans.iter().any(|(_, k)| *k == InlineSpanKind::Bold)
        ));
        assert!(matches!(
            &first[1],
            CachedRichMdBlock::Paragraph(inline)
            if inline.spans.iter().any(|(_, k)| *k == InlineSpanKind::Code)
                && inline.spans.iter().any(|(_, k)| *k == InlineSpanKind::Link)
        ));
        assert!(matches!(
            &first[2],
            CachedRichMdBlock::Code { lang, code }
            if lang == "sql" && code == "SELECT 1;"
        ));
    }

    #[test]
    fn merges_selection_highlight_without_overlaps() {
        use super::merge_selection_highlight;
        use gpui::{HighlightStyle, Hsla};

        let sel_bg = Hsla::from(gpui::rgb(0x3366_ff));
        let base_style = HighlightStyle {
            font_weight: Some(gpui::FontWeight::SEMIBOLD),
            ..Default::default()
        };
        let merged = merge_selection_highlight(
            vec![(2..6, base_style), (8..12, base_style)],
            Some(4..10),
            sel_bg,
        );
        // Expected: [2..4 base], [4..6 base+sel], [6..8 sel], [8..10 base+sel], [10..12 base]
        assert_eq!(merged.len(), 5);
        assert_eq!(merged[0].0, 2..4);
        assert!(merged[0].1.background_color.is_none());
        assert_eq!(merged[1].0, 4..6);
        assert_eq!(merged[1].1.background_color, Some(sel_bg));
        assert_eq!(merged[1].1.font_weight, Some(gpui::FontWeight::SEMIBOLD));
        assert_eq!(merged[2].0, 6..8);
        assert_eq!(merged[2].1.background_color, Some(sel_bg));
        assert_eq!(merged[3].0, 8..10);
        assert_eq!(merged[3].1.background_color, Some(sel_bg));
        assert_eq!(merged[4].0, 10..12);
        assert!(merged[4].1.background_color.is_none());

        // Selection completely before base span
        let before = merge_selection_highlight(vec![(5..8, base_style)], Some(1..3), sel_bg);
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].0, 1..3);
        assert_eq!(before[1].0, 5..8);
    }

    #[test]
    fn word_bounds_handles_ascii_and_unicode() {
        use super::word_bounds_at;
        let text = "hello world 你好";
        assert_eq!(&text[word_bounds_at(text, 2)], "hello");
        assert_eq!(&text[word_bounds_at(text, 7)], "world");
        let zh_start = text.find('你').unwrap_or(0);
        assert_eq!(&text[word_bounds_at(text, zh_start)], "你好");
    }

    #[test]
    fn formats_compact_token_counts() {
        use super::LiteConnectGpuiApp;
        assert_eq!(LiteConnectGpuiApp::format_compact_tokens(512), "512");
        assert_eq!(LiteConnectGpuiApp::format_compact_tokens(4401), "4.4k");
        assert_eq!(LiteConnectGpuiApp::format_compact_tokens(2000), "2k");
        assert_eq!(LiteConnectGpuiApp::format_compact_tokens(555_123), "555k");
        assert_eq!(LiteConnectGpuiApp::format_compact_tokens(1_200_000), "1.2M");
    }
}
