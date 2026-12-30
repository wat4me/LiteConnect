use crate::theme::{
    accent, accent_text, bg_active_pill, bg_primary, text_primary, vt_color_to_hsla,
};
use crate::ui::metrics;
use bytes::Bytes;
use gpui::{
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, SharedString, StyledText, div, prelude::*, px,
};
use std::num::NonZeroU16;
use std::ops::Range;

const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 12.0;
const SCROLLBACK_LINES: usize = 5000;

#[derive(Clone, Copy)]
pub struct SearchHit {
    offset: usize,
    row: u16,
    start: u16,
    end: u16,
}

type CellPos = (u16, u16);

#[derive(Clone, Copy)]
struct Selection {
    start: CellPos,
    end: CellPos,
    dragging: bool,
}

impl Selection {
    fn ordered(self) -> (CellPos, CellPos) {
        (self.start.min(self.end), self.start.max(self.end))
    }

    fn columns(self, row: u16, cols: u16) -> Range<u16> {
        let ((first, left), (last, right)) = self.ordered();
        if row < first || row > last {
            return 0..0;
        }
        let start = if first == row { left } else { 0 };
        let end = if last == row { right } else { cols };
        start..end
    }
}

/// Terminal emulator state rendered natively by GPUI DirectWrite + `StyledText`.
pub struct GpuiTerminal {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
    font_size: f32,
    pub line_spacing: u16,
    scroll_offset: usize,
    selection: Option<Selection>,
    pub composition: String,
    pub composition_cursor: usize,
    pub search_hit: Option<SearchHit>,
    pub search_current: bool,
    origin: gpui::Point<gpui::Pixels>,
    cell_width: f32,
    force_resize: bool,
    highlighter: crate::terminal_highlight::Highlighter,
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
            line_spacing: 160,
            scroll_offset: 0,
            selection: None,
            composition: String::new(),
            composition_cursor: 0,
            search_hit: None,
            search_current: false,
            origin: gpui::Point::default(),
            cell_width: 0.0,
            force_resize: false,
            highlighter: crate::terminal_highlight::Highlighter::default(),
        }
    }

    pub fn zoom(&mut self, delta: f32) {
        self.font_size = (self.font_size + delta).clamp(10.0, 24.0);
    }

    pub fn set_font_size(&mut self, size: f32) {
        self.font_size = size.clamp(10.0, 24.0);
    }

    pub fn reconnected(&mut self) {
        self.reset_scroll();
        self.selection = None;
        self.composition.clear();
        self.composition_cursor = 0;
        self.search_hit = None;
        self.search_current = false;
        // Reset terminal modes without erasing the previous output.
        self.feed_bytes(b"\x1b[?1049l\x1b[?1l\x1b[?2004l\x1b[?25h\x1b[0m\r\n[SSH reconnected]\r\n");
        // Force a window-change for the new remote PTY on the next layout.
        self.force_resize = true;
    }

    pub fn clear_screen(&mut self) {
        self.search_hit = None;
        self.search_current = false;
        self.selection = None;
        self.parser.process(b"\x1b[2J\x1b[H");
        self.scroll_offset = 0;
    }

    pub fn line_height(&self) -> f32 {
        (self.font_size * f32::from(self.line_spacing) / 100.0).round()
    }

    fn cell_metrics(&self) -> (f32, f32) {
        let width = if self.cell_width > 0.0 {
            self.cell_width
        } else {
            self.font_size * 0.6
        };
        (width, self.line_height())
    }

    pub fn layout_grid(
        &mut self,
        bounds: gpui::Bounds<gpui::Pixels>,
        window: &gpui::Window,
    ) -> (u16, u16) {
        let system = window.text_system();
        let font = system.resolve_font(&gpui::font(metrics::mono_font()));
        self.cell_width = f32::from(system.layout_width(font, px(self.font_size), '0'));
        self.origin = bounds.origin;
        self.grid_size(bounds.size.width.into(), bounds.size.height.into())
    }

    // Selection endpoints are insertion positions. Never split a wide glyph.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn caret(&self, point: gpui::Point<gpui::Pixels>) -> CellPos {
        let (cw, ch) = self.cell_metrics();
        let x = (f32::from(point.x - self.origin.x) - PAD_X) / cw;
        let y = (f32::from(point.y - self.origin.y) - PAD_Y) / ch;
        let row = (y.floor() as u16).min(self.rows - 1);
        let mut col = (x.round() as u16).min(self.cols);
        if col < self.cols
            && self
                .parser
                .screen()
                .cell(row, col)
                .is_some_and(vt100::Cell::is_wide_continuation)
        {
            col = if x < f32::from(col) {
                col.saturating_sub(1)
            } else {
                col + 1
            };
        }
        (row, col)
    }

    pub fn begin_selection(&mut self, point: gpui::Point<gpui::Pixels>) {
        let start = self.caret(point);
        self.selection = Some(Selection {
            start,
            end: start,
            dragging: true,
        });
    }

    pub fn extend_selection(&mut self, point: gpui::Point<gpui::Pixels>, dragging: bool) -> bool {
        let Some(mut sel) = self.selection.filter(|s| s.dragging) else {
            return false;
        };
        let end = self.caret(point);
        let changed = end != sel.end;
        sel.end = end;
        sel.dragging = dragging;
        self.selection = Some(sel);
        changed
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.selection?.ordered();
        let text = self.parser.screen().contents_between(r0, c0, r1, c1);
        (!text.is_empty()).then_some(text)
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn grid_size(&self, width: f32, height: f32) -> (u16, u16) {
        let (cw, ch) = self.cell_metrics();
        let cols = ((width - 2.0 * PAD_X).max(160.0) / cw).floor() as u16;
        let rows = ((height - 2.0 * PAD_Y).max(100.0) / ch).floor() as u16;
        (cols, rows)
    }

    /// Keyword highlight rules applied to output from now on (shared across terminals).
    pub fn set_highlight_rules(
        &mut self,
        rules: std::sync::Arc<crate::terminal_highlight::HighlightRules>,
    ) {
        self.highlighter.set_rules(rules);
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.search_hit = None;
        self.search_current = false;
        // Full-screen apps (vim, htop, less) run on the alternate screen; leave them alone.
        let skip = self.parser.screen().alternate_screen();
        let bytes = self.highlighter.transform(bytes, skip);
        self.parser.process(&bytes);
        if self.scroll_offset > 0 {
            self.parser.screen_mut().set_scrollback(self.scroll_offset);
        }
        self.scroll_offset = self.parser.screen().scrollback();
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    pub fn resize_if_needed(&mut self, cols: u16, rows: u16) -> Option<(u32, u32)> {
        let cols = cols.clamp(20, 400);
        let rows = rows.clamp(5, 200);
        if !std::mem::take(&mut self.force_resize) && cols == self.cols && rows == self.rows {
            return None;
        }
        self.selection = None;
        self.search_hit = None;
        self.search_current = false;
        self.cols = cols;
        self.rows = rows;
        if let (Some(r), Some(c)) = (NonZeroU16::new(rows), NonZeroU16::new(cols)) {
            self.parser.set_size(r, c);
        }
        self.scroll_offset = self.parser.screen().scrollback();
        Some((u32::from(cols), u32::from(rows)))
    }

    pub fn scroll_lines(&mut self, delta: isize) {
        self.set_scroll_offset(self.scroll_offset.saturating_add_signed(delta));
    }

    pub fn reset_scroll(&mut self) {
        if self.scroll_offset > 0 {
            self.set_scroll_offset(0);
        }
    }

    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.parser.screen_mut().set_scrollback(offset);
        let actual = self.parser.screen().scrollback();
        if actual != self.scroll_offset {
            self.selection = None;
            self.scroll_offset = actual;
        }
    }

    pub fn scrollback_metrics(&self) -> (usize, usize, usize) {
        let max_scrollback = self.parser.screen().scrollback_len();
        (
            self.scroll_offset.min(max_scrollback),
            max_scrollback,
            usize::from(self.rows),
        )
    }

    pub fn scroll_page(&mut self, up: bool) {
        let rows = isize::try_from(self.rows - 1).unwrap_or(1);
        self.scroll_lines(if up { rows } else { -rows });
    }

    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    /// Screen row of the cursor (0 = top).
    pub fn cursor_row(&self) -> u16 {
        self.parser.screen().cursor_position().0
    }

    /// Full rows between the cursor row and the bottom of the screen.
    pub fn rows_below_cursor(&self) -> u16 {
        self.rows.saturating_sub(self.cursor_row() + 1)
    }

    pub fn alternate_screen(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    /// Whether the live cursor row is on screen (not scrolled into history).
    pub fn cursor_in_view(&self) -> bool {
        self.scroll_offset == 0 && !self.parser.screen().hide_cursor()
    }

    /// Text of the cursor's logical line (wrapped rows joined): the part before the
    /// cursor and the whole line. Used to capture prompts and submitted commands.
    pub fn cursor_line_texts(&self) -> (String, String) {
        let screen = self.parser.screen();
        let (row, col) = screen.cursor_position();
        let mut start = row;
        while start > 0 && screen.row_wrapped(start - 1) {
            start -= 1;
        }
        let mut end = row;
        while end + 1 < self.rows && screen.row_wrapped(end) {
            end += 1;
        }
        let before = screen.contents_between(start, 0, row, col);
        let full = screen.contents_between(start, 0, end, self.cols);
        (before, full.trim_end().to_owned())
    }
    pub fn cursor_bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        let (row, col) = self.parser.screen().cursor_position();
        let (cw, ch) = self.cell_metrics();
        gpui::Bounds::new(
            gpui::point(
                self.origin.x + px(PAD_X + f32::from(col.min(self.cols - 1)) * cw),
                self.origin.y + px(PAD_Y + f32::from(row) * ch),
            ),
            gpui::size(px(cw), px(ch)),
        )
    }

    pub fn select_unit(&mut self, point: gpui::Point<gpui::Pixels>, line: bool) {
        let (row, col) = self.caret(point);
        let screen = self.parser.screen();
        let is_word = |i| {
            screen.cell(row, i).is_some_and(|cell| {
                cell.is_wide_continuation()
                    || cell
                        .contents()
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || "_-./:@".contains(c))
            })
        };
        let mut left = col.min(self.cols - 1);
        let mut right = left + 1;
        if line {
            left = 0;
            right = self.cols;
        } else if is_word(left) {
            while left > 0 && is_word(left - 1) {
                left -= 1;
            }
            while right < self.cols && is_word(right) {
                right += 1;
            }
        }
        self.selection = Some(Selection {
            start: (row, left),
            end: (row, right),
            dragging: false,
        });
    }

    // Page through the retained grid once. The oldest page may overlap the previous page.
    pub fn find_matches(&mut self, query: &str) -> Vec<SearchHit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let saved = self.parser.screen().scrollback();
        let mut hits = Vec::new();
        let mut offset = 0;
        let mut count = self.rows;
        let mut line = String::new();
        let mut columns = Vec::new();
        loop {
            self.parser.screen_mut().set_scrollback(offset);
            let screen = self.parser.screen();
            for row in 0..count {
                line.clear();
                columns.clear();
                for col in 0..self.cols {
                    let Some(cell) = screen.cell(row, col) else {
                        continue;
                    };
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    if cell.has_contents() {
                        line.extend(cell.contents().chars().flat_map(char::to_lowercase));
                    } else {
                        line.push(' ');
                    }
                    columns.resize(line.len(), (col, col + if cell.is_wide() { 2 } else { 1 }));
                }
                for (pos, _) in line.match_indices(&needle) {
                    hits.push(SearchHit {
                        offset,
                        row,
                        start: columns[pos].0,
                        end: columns[pos + needle.len() - 1].1,
                    });
                }
            }
            let next = (offset + usize::from(self.rows)).min(screen.scrollback_len());
            if next <= offset {
                break;
            }
            count = u16::try_from(next - offset).unwrap_or(self.rows);
            offset = next;
        }
        self.parser.screen_mut().set_scrollback(saved);
        hits
    }

    pub fn show_match(&mut self, hit: SearchHit) {
        self.set_scroll_offset(hit.offset);
        self.search_hit = Some(hit);
    }

    #[allow(clippy::similar_names)]
    pub fn render_lines(&self) -> impl IntoElement {
        let screen = self.parser.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let show_cursor = self.scroll_offset == 0 && !screen.hide_cursor();
        let default_fg: Hsla = text_primary().into();
        let default_bg: Hsla = bg_primary().into();
        let cursor_bg: Hsla = accent().into();
        let cursor_fg: Hsla = accent_text().into();

        let (_, line_h) = self.cell_metrics();
        let mut rows_el = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg_primary())
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .font_family(metrics::mono_font())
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
                self.selection.map_or(0..0, |s| s.columns(row, self.cols)),
                self.search_hit
                    .filter(|hit| hit.offset == self.scroll_offset && hit.row == row)
                    .map_or(0..0, |hit| hit.start..hit.end),
            );
            rows_el = rows_el.child(
                div()
                    .flex_shrink_0()
                    .h(px(line_h))
                    .whitespace_nowrap()
                    .child(
                        StyledText::new(SharedString::from(line_text)).with_highlights(highlights),
                    ),
            );
        }

        if !self.composition.is_empty() {
            let at = self.cursor_bounds().origin;
            rows_el = rows_el.child(
                div()
                    .absolute()
                    .left(at.x - self.origin.x)
                    .top(at.y - self.origin.y)
                    .bg(bg_primary())
                    .text_color(accent())
                    .border_b_1()
                    .border_color(accent())
                    .child(self.composition.clone()),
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
    selected: Range<u16>,
    matched: Range<u16>,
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
    if selected.start < selected.end && selected.end > 0 {
        let sel_last = selected.end.saturating_sub(1).min(cols.saturating_sub(1));
        last_used_col = Some(last_used_col.map_or(sel_last, |last| last.max(sel_last)));
    }
    if matched.start < matched.end && matched.end > 0 {
        let m_last = matched.end.saturating_sub(1).min(cols.saturating_sub(1));
        last_used_col = Some(last_used_col.map_or(m_last, |last| last.max(m_last)));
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
        let (fg, bg) = if selected.contains(&col) {
            (default_fg, Some(bg_active_pill().into()))
        } else if is_cursor || matched.contains(&col) {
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
pub fn translate_gpui_key(event: &KeyDownEvent, application_cursor: bool) -> Option<Bytes> {
    let ks = &event.keystroke;
    let mods = ks.modifiers;

    if mods.control && !mods.alt && !mods.platform {
        let k = ks.key.as_str();
        if k == "space" {
            return Some(Bytes::from_static(b"\x00"));
        }
        if k.len() == 1 {
            let b = k.as_bytes()[0].to_ascii_lowercase();
            if b.is_ascii_lowercase() {
                return Some(Bytes::from(vec![b - b'a' + 1]));
            }
            let ctrl_punct = match b {
                b'[' => Some(0x1bu8),
                b'\\' => Some(0x1c),
                b']' => Some(0x1d),
                b'^' | b'6' => Some(0x1e),
                b'_' | b'-' => Some(0x1f),
                _ => None,
            };
            if let Some(code) = ctrl_punct {
                return Some(Bytes::from(vec![code]));
            }
        }
        let ctrl_arrow: Option<&[u8]> = match k {
            "up" => Some(b"\x1b[1;5A"),
            "down" => Some(b"\x1b[1;5B"),
            "right" => Some(b"\x1b[1;5C"),
            "left" => Some(b"\x1b[1;5D"),
            _ => None,
        };
        if let Some(seq) = ctrl_arrow {
            return Some(Bytes::from_static(seq));
        }
    }

    if mods.alt && !mods.control && !mods.platform {
        let alt_seq: Option<&[u8]> = match ks.key.as_str() {
            "backspace" => Some(b"\x1b\x7f"),
            "left" => Some(b"\x1bb"),
            "right" => Some(b"\x1bf"),
            "up" => Some(b"\x1b[1;3A"),
            "down" => Some(b"\x1b[1;3B"),
            _ => None,
        };
        if let Some(seq) = alt_seq {
            return Some(Bytes::from_static(seq));
        }
        if let Some(ch) = ks.key_char.as_deref()
            && !ch.is_empty()
        {
            let mut out = Vec::with_capacity(1 + ch.len());
            out.push(0x1b);
            out.extend_from_slice(ch.as_bytes());
            return Some(Bytes::from(out));
        }
        if ks.key.len() == 1 && ks.key.as_bytes()[0].is_ascii_graphic() {
            let mut out = vec![0x1b, ks.key.as_bytes()[0].to_ascii_lowercase()];
            if mods.shift {
                out[1] = out[1].to_ascii_uppercase();
            }
            return Some(Bytes::from(out));
        }
    }

    if mods.shift && ks.key == "tab" {
        return Some(Bytes::from_static(b"\x1b[Z"));
    }
    if application_cursor && !mods.control && !mods.shift && !mods.alt {
        let code = match ks.key.as_str() {
            "up" => Some(b'A'),
            "down" => Some(b'B'),
            "right" => Some(b'C'),
            "left" => Some(b'D'),
            "home" => Some(b'H'),
            "end" => Some(b'F'),
            _ => None,
        };
        if let Some(c) = code {
            return Some(Bytes::from(vec![27, b'O', c]));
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

    // Allow plain printable input and Windows AltGr (control && alt).
    if (!mods.control || mods.alt)
        && !mods.platform
        && let Some(ch) = ks.key_char.as_deref()
        && !ch.is_empty()
    {
        return Some(Bytes::from(ch.as_bytes().to_vec()));
    }
    None
}

#[cfg(test)]
mod layout_tests {
    use super::GpuiTerminal;

    #[test]
    fn search_includes_history_and_maps_wide_cells() {
        let mut term = GpuiTerminal::new(20, 5);
        term.feed_bytes("中文Foo foo\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\nfoo".as_bytes());
        let hits = term.find_matches("FOO");
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].offset, 0);
        assert!(hits[1].offset > 0);
        assert_eq!((hits[1].start, hits[1].end), (4, 7));
        assert_eq!((hits[2].start, hits[2].end), (8, 11));
        assert!(term.find_matches("missing").is_empty());
        term.show_match(hits[1]);
        assert_eq!(term.scroll_offset, hits[1].offset);
        term.clear_screen();
        assert!(term.search_hit.is_none());
    }

    #[test]
    fn selection_uses_half_open_columns_across_wide_and_wrapped_text() {
        let mut term = GpuiTerminal::new(20, 5);
        term.feed_bytes("中文abc\r\nsecond".as_bytes());
        let point = |col: f32, row: f32| {
            gpui::point(
                gpui::px(super::PAD_X + col * 8.4),
                gpui::px(super::PAD_Y + row * 22.0),
            )
        };
        term.begin_selection(point(3.0, 1.0));
        term.extend_selection(point(0.7, 0.0), false);
        assert_eq!(term.selected_text().as_deref(), Some("中文abc\nsec"));
        term.begin_selection(point(0.0, 0.0));
        term.extend_selection(point(1.3, 0.0), false);
        assert_eq!(term.selected_text().as_deref(), Some("中"));
        term.clear_screen();
        assert!(term.selected_text().is_none());
        term.feed_bytes(b"01234567890123456789xyz");
        term.begin_selection(point(18.0, 0.0));
        term.extend_selection(point(3.0, 1.0), false);
        assert_eq!(term.selected_text().as_deref(), Some("89xyz"));
    }

    #[test]
    fn scroll_offset_is_clamped_to_available_history() {
        let mut term = GpuiTerminal::new(20, 5);
        term.scroll_lines(100);
        assert_eq!(term.scroll_offset, 0);
        term.feed_bytes(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        term.scroll_lines(100);
        assert_eq!(term.scroll_offset, 1);
        term.scroll_lines(-1);
        assert_eq!(term.scroll_offset, 0);
    }

    #[test]
    fn viewport_excludes_padding_and_uses_rendered_line_height() {
        let mut term = GpuiTerminal::new(80, 24);
        assert_eq!(term.grid_size(873.0, 464.0), (100, 20));
        term.set_font_size(20.0);
        assert_eq!(term.grid_size(1232.0, 664.0), (100, 20));
    }
}
