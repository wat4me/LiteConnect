use crate::theme::{accent, bg_primary, text_primary, vt_color_to_hsla};
use bytes::Bytes;
use gpui::{
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, SharedString, StyledText, div, prelude::*, px,
};
use std::num::NonZeroU16;
use std::ops::Range;

const SCROLLBACK_LINES: usize = 5000;

/// Terminal emulator state rendered natively by GPUI DirectWrite + `StyledText`.
pub struct GpuiTerminal {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
    font_size: f32,
    scroll_offset: usize,
}

impl GpuiTerminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        let safe_cols = NonZeroU16::new(cols.max(20)).unwrap_or(vt100::Parser::DEFAULT_COLS);
        let safe_rows = NonZeroU16::new(rows.max(5)).unwrap_or(vt100::Parser::DEFAULT_ROWS);
        Self {
            parser: vt100::Parser::new(safe_rows, safe_cols, SCROLLBACK_LINES),
            cols: safe_cols.get(),
            rows: safe_rows.get(),
            font_size: 14.0,
            scroll_offset: 0,
        }
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    pub fn zoom(&mut self, delta: f32) {
        self.font_size = (self.font_size + delta).clamp(10.0, 24.0);
    }

    pub fn set_font_size(&mut self, size: f32) {
        self.font_size = size.clamp(10.0, 24.0);
    }

    pub fn clear_screen(&mut self) {
        self.parser.process(b"\x1b[2J\x1b[H");
        self.scroll_offset = 0;
    }

    pub fn cell_metrics(&self) -> (f32, f32) {
        (self.font_size * 0.6, (self.font_size * 1.42).round())
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        if self.scroll_offset > 0 {
            self.parser.screen_mut().set_scrollback(self.scroll_offset);
        }
    }

    pub fn resize_if_needed(&mut self, cols: u16, rows: u16) -> Option<(u32, u32)> {
        let cols = cols.clamp(20, 400);
        let rows = rows.clamp(5, 200);
        if cols == self.cols && rows == self.rows {
            return None;
        }
        self.cols = cols;
        self.rows = rows;
        if let (Some(r), Some(c)) = (NonZeroU16::new(rows), NonZeroU16::new(cols)) {
            self.parser.set_size(r, c);
        }
        Some((u32::from(cols), u32::from(rows)))
    }

    pub fn scroll_lines(&mut self, delta: isize) {
        if delta > 0 {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(usize::try_from(delta).unwrap_or(0))
                .min(SCROLLBACK_LINES);
        } else if delta < 0 {
            self.scroll_offset = self
                .scroll_offset
                .saturating_sub(usize::try_from(-delta).unwrap_or(0));
        }
        self.parser.screen_mut().set_scrollback(self.scroll_offset);
    }

    pub fn reset_scroll(&mut self) {
        if self.scroll_offset > 0 {
            self.scroll_offset = 0;
            self.parser.screen_mut().set_scrollback(0);
        }
    }

    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.scroll_offset = offset;
        self.parser.screen_mut().set_scrollback(offset);
    }

    /// Searches visible and scrollback lines for `query` (case-insensitive) and returns
    /// matching scrollback offsets (`0` = bottom viewport).
    pub fn find_scroll_offsets(&mut self, query: &str) -> Vec<usize> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let saved = self.scroll_offset;
        let rows = usize::from(self.rows);
        let cols = usize::from(self.cols);
        let mut hits = Vec::new();
        let mut offset = 0_usize;
        let mut last_actual = usize::MAX;
        while offset <= 600 {
            self.parser.screen_mut().set_scrollback(offset);
            let actual = self.parser.screen().scrollback();
            if actual == last_actual {
                break;
            }
            last_actual = actual;
            let screen = self.parser.screen();
            for r in 0..rows {
                let mut line = String::with_capacity(cols);
                for c in 0..cols {
                    if let Some(cell) =
                        screen.cell(u16::try_from(r).unwrap_or(0), u16::try_from(c).unwrap_or(0))
                    {
                        let txt = cell.contents();
                        if txt.is_empty() {
                            line.push(' ');
                        } else {
                            line.push_str(txt);
                        }
                    }
                }
                if line.to_lowercase().contains(&needle) {
                    hits.push(actual);
                    break;
                }
            }
            if rows == 0 {
                break;
            }
            offset = offset.saturating_add(rows);
        }
        self.parser.screen_mut().set_scrollback(saved);
        hits
    }

    #[allow(clippy::similar_names)]
    pub fn render_lines(&self) -> impl IntoElement {
        let screen = self.parser.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let show_cursor = self.scroll_offset == 0 && !screen.hide_cursor();
        let default_fg: Hsla = text_primary().into();
        let default_bg: Hsla = bg_primary().into();
        let cursor_bg: Hsla = accent().into();
        let cursor_fg: Hsla = gpui::rgb(0x001b_1917).into();

        let line_h = (self.font_size * 1.42).round();
        let mut rows_el = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .px(px(12.0))
            .py(px(8.0))
            .font_family("Cascadia Mono")
            .text_size(px(self.font_size))
            .line_height(px(line_h))
            .text_color(text_primary())
            .overflow_hidden();

        for row in 0..self.rows {
            let (line_text, highlights) = build_styled_row(
                screen,
                row,
                self.cols,
                show_cursor && row == cursor_row,
                cursor_col,
                default_fg,
                default_bg,
                cursor_bg,
                cursor_fg,
            );
            rows_el =
                rows_el.child(div().h(px(line_h)).whitespace_nowrap().child(
                    StyledText::new(SharedString::from(line_text)).with_highlights(highlights),
                ));
        }

        if self.scroll_offset > 0 {
            rows_el = rows_el.child(
                div()
                    .absolute()
                    .top(px(8.0))
                    .right(px(14.0))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(6.0))
                    .bg(gpui::rgb(0x0030_2c28))
                    .text_size(px(11.0))
                    .text_color(accent())
                    .child(format!("↑ 回滚 {} 行 (按键返回底部)", self.scroll_offset)),
            );
        }

        rows_el
    }
}

#[allow(clippy::too_many_arguments, clippy::similar_names)]
fn build_styled_row(
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    has_cursor: bool,
    cursor_col: u16,
    default_fg: Hsla,
    default_bg: Hsla,
    cursor_bg: Hsla,
    cursor_fg: Hsla,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::with_capacity(usize::from(cols));
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();

    // Trim trailing empty cells unless cursor sits beyond last non-blank column.
    let mut last_used_col: Option<u16> = None;
    for col in 0..cols {
        if let Some(cell) = screen.cell(row, col)
            && (cell.has_contents() || cell.bgcolor() != vt100::Color::Default || cell.inverse())
        {
            last_used_col = Some(col);
        }
    }
    if has_cursor && cursor_col < cols {
        last_used_col = Some(last_used_col.map_or(cursor_col, |last| last.max(cursor_col)));
    }
    let Some(end_col) = last_used_col else {
        return (" ".to_owned(), highlights);
    };

    for col in 0..=end_col {
        let Some(cell) = screen.cell(row, col) else {
            text.push(' ');
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }

        let start = text.len();
        let contents = cell.contents();
        if contents.is_empty() {
            text.push(' ');
        } else {
            text.push_str(contents);
        }
        let end = text.len();

        let is_cursor = has_cursor && col == cursor_col;
        let (fg, bg) = if is_cursor {
            (cursor_fg, Some(cursor_bg))
        } else {
            let mut f = vt_color_to_hsla(cell.fgcolor(), default_fg);
            let mut b = vt_color_to_hsla(cell.bgcolor(), default_bg);
            if cell.inverse() {
                std::mem::swap(&mut f, &mut b);
            }
            (f, (b != default_bg).then_some(b))
        };

        let needs_style =
            is_cursor || fg != default_fg || bg.is_some() || cell.bold() || cell.dim();
        if needs_style {
            let style = HighlightStyle {
                color: (fg != default_fg || is_cursor).then_some(fg),
                background_color: bg,
                font_weight: cell.bold().then_some(FontWeight::BOLD),
                fade_out: cell.dim().then_some(0.35),
                ..HighlightStyle::default()
            };
            highlights.push((start..end, style));
        }
    }

    if text.is_empty() {
        text.push(' ');
    }
    (text, highlights)
}

/// Translates a GPUI `KeyDownEvent` into VT100/xterm bytes for the SSH PTY.
pub fn translate_gpui_key(event: &KeyDownEvent) -> Option<Bytes> {
    let ks = &event.keystroke;
    let mods = ks.modifiers;

    if mods.control && !mods.alt && !mods.platform {
        let k = ks.key.as_str();
        if k.len() == 1 {
            let b = k.as_bytes()[0].to_ascii_lowercase();
            if b.is_ascii_lowercase() {
                return Some(Bytes::from(vec![b - b'a' + 1]));
            }
        }
    }

    let seq: Option<&[u8]> = match ks.key.as_str() {
        "enter" => Some(b"\r"),
        "backspace" => Some(b"\x7f"),
        "tab" => Some(b"\t"),
        "escape" => Some(b"\x1b"),
        "up" => Some(b"\x1b[A"),
        "down" => Some(b"\x1b[B"),
        "right" => Some(b"\x1b[C"),
        "left" => Some(b"\x1b[D"),
        "home" => Some(b"\x1b[H"),
        "end" => Some(b"\x1b[F"),
        "pageup" => Some(b"\x1b[5~"),
        "pagedown" => Some(b"\x1b[6~"),
        "delete" => Some(b"\x1b[3~"),
        "insert" => Some(b"\x1b[2~"),
        "f1" => Some(b"\x1bOP"),
        "f2" => Some(b"\x1bOQ"),
        "f3" => Some(b"\x1bOR"),
        "f4" => Some(b"\x1bOS"),
        "f5" => Some(b"\x1b[15~"),
        "f6" => Some(b"\x1b[17~"),
        "f7" => Some(b"\x1b[18~"),
        "f8" => Some(b"\x1b[19~"),
        "f9" => Some(b"\x1b[20~"),
        "f10" => Some(b"\x1b[21~"),
        "f11" => Some(b"\x1b[23~"),
        "f12" => Some(b"\x1b[24~"),
        "space" => Some(b" "),
        _ => None,
    };
    if let Some(bytes) = seq {
        return Some(Bytes::from_static(bytes));
    }

    if !mods.control
        && !mods.platform
        && let Some(ch) = ks.key_char.as_deref()
        && !ch.is_empty()
    {
        return Some(Bytes::from(ch.as_bytes().to_vec()));
    }
    None
}
