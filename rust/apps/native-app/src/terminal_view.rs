use crate::theme::{ACCENT, BG_TERMINAL, TEXT_PRIMARY, vt_color_to_egui};
use bytes::Bytes;
use eframe::egui::{self, Align2, Color32, Event, FontId, Key, Pos2, Rect, Sense, Vec2};
use std::num::NonZeroU16;

const SCROLLBACK_LINES: usize = 5000;

/// GPU-rendered VT100/ANSI terminal widget styled to match `LiteConnect`'s Clay Dark xterm surface.
pub struct NativeTerminal {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
    font_size: f32,
    scroll_offset: usize,
    selection: Option<((u16, u16), (u16, u16))>,
}

impl NativeTerminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        let safe_cols = NonZeroU16::new(cols.max(20)).unwrap_or(vt100::Parser::DEFAULT_COLS);
        let safe_rows = NonZeroU16::new(rows.max(5)).unwrap_or(vt100::Parser::DEFAULT_ROWS);
        Self {
            parser: vt100::Parser::new(safe_rows, safe_cols, SCROLLBACK_LINES),
            cols: safe_cols.get(),
            rows: safe_rows.get(),
            font_size: 14.0,
            scroll_offset: 0,
            selection: None,
        }
    }

    pub fn feed_bytes(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
        if self.scroll_offset > 0 {
            self.parser.screen_mut().set_scrollback(self.scroll_offset);
        }
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection?;
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return None;
        }
        let screen = self.parser.screen();
        let mut out = String::new();
        for row in start.0..=end.0 {
            let c_start = if row == start.0 { start.1 } else { 0 };
            let c_end = if row == end.0 {
                end.1
            } else {
                self.cols.saturating_sub(1)
            };
            let mut line = String::new();
            for col in c_start..=c_end {
                if let Some(cell) = screen.cell(row, col)
                    && !cell.is_wide_continuation()
                {
                    let txt = cell.contents();
                    if txt.is_empty() {
                        line.push(' ');
                    } else {
                        line.push_str(txt);
                    }
                }
            }
            out.push_str(line.trim_end());
            if row < end.0 {
                out.push('\n');
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// Renders the terminal grid, captures keyboard/paste/selection/scroll events, and returns
    /// `(outbound_input_bytes, optional_new_size)`.
    #[allow(clippy::too_many_lines)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        is_focused_pane: bool,
    ) -> (Vec<Bytes>, Option<(u32, u32)>) {
        let mut outbound = Vec::new();
        let mut resized = None;

        let font_id = FontId::monospace(self.font_size);
        let (cell_w, cell_h) = measure_cell(ui, &font_id);

        let avail = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        if response.clicked() {
            response.request_focus();
            self.selection = None;
        }
        if is_focused_pane && !ui.ctx().egui_wants_keyboard_input() {
            response.request_focus();
        }

        let pad_x = 12.0;
        let pad_y = 8.0;
        let origin = Pos2::new(rect.min.x + pad_x, rect.min.y + pad_y);

        // Compute dynamic terminal grid size from viewport pixels.
        let inner_w = (rect.width() - pad_x * 2.0).max(cell_w * 20.0);
        let inner_h = (rect.height() - pad_y * 2.0).max(cell_h * 5.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let target_cols = ((inner_w / cell_w).floor() as u16).clamp(20, 400);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let target_rows = ((inner_h / cell_h).floor() as u16).clamp(5, 200);

        if target_cols != self.cols || target_rows != self.rows {
            self.cols = target_cols;
            self.rows = target_rows;
            if let (Some(r), Some(c)) = (NonZeroU16::new(target_rows), NonZeroU16::new(target_cols))
            {
                self.parser.set_size(r, c);
            }
            resized = Some((u32::from(target_cols), u32::from(target_rows)));
        }

        // Mouse drag text selection.
        let pos_to_cell = |pos: Pos2| -> (u16, u16) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let col = (((pos.x - origin.x) / cell_w).floor().max(0.0) as u16)
                .min(self.cols.saturating_sub(1));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let row = (((pos.y - origin.y) / cell_h).floor().max(0.0) as u16)
                .min(self.rows.saturating_sub(1));
            (row, col)
        };
        if response.drag_started()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let cell = pos_to_cell(pos);
            self.selection = Some((cell, cell));
        } else if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some((start, _)) = self.selection
        {
            self.selection = Some((start, pos_to_cell(pos)));
        }

        // Handle scrollback mouse wheel.
        if response.hovered() {
            let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_delta.abs() > 1.0 {
                #[allow(clippy::cast_possible_truncation)]
                let lines = (scroll_delta / cell_h).round() as isize;
                if lines > 0 {
                    self.scroll_offset = self
                        .scroll_offset
                        .saturating_add(usize::try_from(lines).unwrap_or(0))
                        .min(SCROLLBACK_LINES);
                } else if lines < 0 {
                    self.scroll_offset = self
                        .scroll_offset
                        .saturating_sub(usize::try_from(-lines).unwrap_or(0));
                }
                self.parser.screen_mut().set_scrollback(self.scroll_offset);
            }
        }

        // Handle keyboard / text / copy / paste when terminal has focus.
        if response.has_focus() || is_focused_pane {
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                if let Event::Key {
                    key: Key::C,
                    pressed: true,
                    modifiers,
                    ..
                } = ev
                    && modifiers.ctrl
                    && modifiers.shift
                {
                    if let Some(text) = self.selected_text() {
                        ui.ctx().copy_text(text);
                    }
                    continue;
                }
                if let Some(bytes) = translate_event(&ev) {
                    if self.scroll_offset > 0 {
                        self.scroll_offset = 0;
                        self.parser.screen_mut().set_scrollback(0);
                    }
                    self.selection = None;
                    outbound.push(bytes);
                }
            }
        }

        // Paint terminal background + selection + cells.
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BG_TERMINAL);

        let normalized_sel = self
            .selection
            .map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
        let screen = self.parser.screen();
        let (cursor_row, cursor_col) = screen.cursor_position();

        for row in 0..self.rows {
            #[allow(clippy::cast_precision_loss)]
            let y = origin.y + f32::from(row) * cell_h;
            paint_row(
                &painter,
                screen,
                row,
                self.cols,
                origin.x,
                y,
                cell_w,
                cell_h,
                &font_id,
                normalized_sel,
            );
        }

        // Paint bar cursor (matching LiteConnect's 2px bar cursor).
        if self.scroll_offset == 0
            && !screen.hide_cursor()
            && cursor_row < self.rows
            && cursor_col < self.cols
        {
            #[allow(clippy::cast_precision_loss)]
            let cx = origin.x + f32::from(cursor_col) * cell_w;
            #[allow(clippy::cast_precision_loss)]
            let cy = origin.y + f32::from(cursor_row) * cell_h;
            let cursor_rect = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(2.0, cell_h));
            painter.rect_filled(cursor_rect, 0.0, ACCENT);
        }

        if self.scroll_offset > 0 {
            let badge_pos = Pos2::new(rect.max.x - 14.0, rect.min.y + 10.0);
            painter.text(
                badge_pos,
                Align2::RIGHT_TOP,
                format!("↑ 回滚 {} 行 (按键返回底部)", self.scroll_offset),
                FontId::proportional(11.0),
                ACCENT,
            );
        }

        (outbound, resized)
    }
}

fn measure_cell(ui: &egui::Ui, font_id: &FontId) -> (f32, f32) {
    ui.fonts_mut(|fonts| {
        let w = fonts.glyph_width(font_id, 'W').max(7.0);
        let h = (fonts.row_height(font_id) * 1.16).max(16.0);
        (w, h)
    })
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    painter: &egui::Painter,
    screen: &vt100::Screen,
    row: u16,
    cols: u16,
    origin_x: f32,
    y: f32,
    cell_w: f32,
    cell_h: f32,
    font_id: &FontId,
    selection: Option<((u16, u16), (u16, u16))>,
) {
    let mut run_text = String::new();
    let mut run_start_col: u16 = 0;
    let mut run_fg = TEXT_PRIMARY;
    let sel_bg = Color32::from_rgba_unmultiplied(0xde, 0xa1, 0x7b, 0x48);

    let flush_run = |text: &mut String, start_col: u16, fg: Color32| {
        if text.is_empty() {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let x = origin_x + f32::from(start_col) * cell_w;
        painter.text(
            Pos2::new(x, y),
            Align2::LEFT_TOP,
            &*text,
            font_id.clone(),
            fg,
        );
        text.clear();
    };

    for col in 0..cols {
        let Some(cell) = screen.cell(row, col) else {
            continue;
        };
        if cell.is_wide_continuation() {
            continue;
        }

        let is_selected = selection
            .is_some_and(|(start, end)| (row, col) >= start && (row, col) <= end && start != end);

        let mut fg = vt_color_to_egui(cell.fgcolor(), TEXT_PRIMARY);
        let mut bg = vt_color_to_egui(cell.bgcolor(), BG_TERMINAL);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.dim() {
            fg = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 165);
        }

        if is_selected || bg != BG_TERMINAL {
            #[allow(clippy::cast_precision_loss)]
            let bx = origin_x + f32::from(col) * cell_w;
            let width_mult = if cell.is_wide() { 2.0 } else { 1.0 };
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(bx, y), Vec2::new(cell_w * width_mult, cell_h)),
                0.0,
                if is_selected { sel_bg } else { bg },
            );
        }

        let content = cell.contents();
        if content.is_empty() || content == " " {
            flush_run(&mut run_text, run_start_col, run_fg);
            continue;
        }

        if cell.is_wide() {
            flush_run(&mut run_text, run_start_col, run_fg);
            #[allow(clippy::cast_precision_loss)]
            let wx = origin_x + f32::from(col) * cell_w;
            painter.text(
                Pos2::new(wx, y),
                Align2::LEFT_TOP,
                content,
                font_id.clone(),
                fg,
            );
            continue;
        }

        if run_text.is_empty() {
            run_start_col = col;
            run_fg = fg;
            run_text.push_str(content);
        } else if run_fg == fg {
            run_text.push_str(content);
        } else {
            flush_run(&mut run_text, run_start_col, run_fg);
            run_start_col = col;
            run_fg = fg;
            run_text.push_str(content);
        }
    }

    flush_run(&mut run_text, run_start_col, run_fg);
}

fn translate_event(event: &Event) -> Option<Bytes> {
    match event {
        Event::Text(text) | Event::Paste(text) if !text.is_empty() => {
            Some(Bytes::from(text.as_bytes().to_vec()))
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            if modifiers.ctrl
                && !modifiers.alt
                && let Some(ctrl_byte) = key_to_ctrl_byte(*key)
            {
                return Some(Bytes::from(vec![ctrl_byte]));
            }
            let seq: &[u8] = match key {
                Key::Enter => b"\r",
                Key::Backspace => b"\x7f",
                Key::Tab => b"\t",
                Key::Escape => b"\x1b",
                Key::ArrowUp => b"\x1b[A",
                Key::ArrowDown => b"\x1b[B",
                Key::ArrowRight => b"\x1b[C",
                Key::ArrowLeft => b"\x1b[D",
                Key::Home => b"\x1b[H",
                Key::End => b"\x1b[F",
                Key::PageUp => b"\x1b[5~",
                Key::PageDown => b"\x1b[6~",
                Key::Delete => b"\x1b[3~",
                Key::Insert => b"\x1b[2~",
                _ => return None,
            };
            Some(Bytes::from_static(seq))
        }
        _ => None,
    }
}

fn key_to_ctrl_byte(key: Key) -> Option<u8> {
    let offset = match key {
        Key::A => 1,
        Key::B => 2,
        Key::C => 3,
        Key::D => 4,
        Key::E => 5,
        Key::F => 6,
        Key::G => 7,
        Key::H => 8,
        Key::I => 9,
        Key::J => 10,
        Key::K => 11,
        Key::L => 12,
        Key::M => 13,
        Key::N => 14,
        Key::O => 15,
        Key::P => 16,
        Key::Q => 17,
        Key::R => 18,
        Key::S => 19,
        Key::T => 20,
        Key::U => 21,
        Key::V => 22,
        Key::W => 23,
        Key::X => 24,
        Key::Y => 25,
        Key::Z => 26,
        _ => return None,
    };
    Some(offset)
}
