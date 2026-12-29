use crate::theme::{
    accent, bg_active_pill, bg_primary, border_color, border_subtle, text_primary, text_secondary,
};
use crate::ui::metrics;
use crate::ui::metrics::spx;
use crate::ui::tooltip::make_tooltip;
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton, Pixels, Point, Render, SharedString,
    UTF16Selection, Window, canvas, div, prelude::*, px, svg,
};
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInputEvent {
    Change(String),
    Submit { shift: bool },
    Tab,
    Escape,
}

/// Reusable GPUI text input with native IME (`EntityInputHandler`), cursor movement,
/// selection, copy/cut/paste, optional leading icon, clear button, and multiline mode.
#[allow(clippy::struct_excessive_bools)]
pub struct TextInput {
    focus_handle: FocusHandle,
    value: String,
    placeholder: SharedString,
    masked: bool,
    multiline: bool,
    fill_height: bool,
    custom_height: Option<f32>,
    selected_range: Range<usize>,
    marked_range: Option<Range<usize>>,
    leading_icon: Option<&'static str>,
    clearable: bool,
    monospace: bool,
    compact: bool,
    borderless: bool,
    scroll_x: f32,
    last_bounds: Bounds<Pixels>,
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>, placeholder: impl Into<SharedString>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            value: String::new(),
            placeholder: placeholder.into(),
            masked: false,
            multiline: false,
            fill_height: false,
            custom_height: None,
            selected_range: 0..0,
            marked_range: None,
            leading_icon: None,
            clearable: true,
            monospace: false,
            compact: false,
            borderless: false,
            scroll_x: 0.0,
            last_bounds: Bounds::default(),
        }
    }

    pub fn with_icon(mut self, icon: &'static str) -> Self {
        self.leading_icon = Some(icon);
        self
    }

    pub fn with_masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn with_multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        if multiline {
            self.clearable = false;
        }
        self
    }

    pub fn with_height(mut self, height: f32) -> Self {
        self.custom_height = Some(height);
        self
    }

    pub fn with_fill_height(mut self, fill: bool) -> Self {
        self.fill_height = fill;
        self
    }

    pub fn with_clearable(mut self, clearable: bool) -> Self {
        self.clearable = clearable;
        self
    }

    pub fn with_monospace(mut self, mono: bool) -> Self {
        self.monospace = mono;
        self
    }

    pub fn with_compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn with_borderless(mut self, borderless: bool) -> Self {
        self.borderless = borderless;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        let end = self.value.len();
        self.selected_range = end..end;
        self.marked_range = None;
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        cx.notify();
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Whether point falls inside the input box as laid out in the last painted frame.
    pub fn contains_point(&self, point: Point<Pixels>) -> bool {
        self.last_bounds.contains(&point)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
    }

    fn clear_text(&mut self, cx: &mut Context<Self>) {
        if self.value.is_empty() {
            return;
        }
        self.value.clear();
        self.selected_range = 0..0;
        self.marked_range = None;
        cx.emit(TextInputEvent::Change(String::new()));
        cx.notify();
    }

    #[allow(clippy::too_many_lines)]
    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if ks.key == "escape" {
            cx.emit(TextInputEvent::Escape);
            cx.stop_propagation();
            return;
        }
        if ks.key == "tab" {
            cx.emit(TextInputEvent::Tab);
            cx.stop_propagation();
            return;
        }
        if ks.key == "enter" {
            if self.multiline && !ks.modifiers.control {
                self.apply_replace(None, "\n", false);
                cx.emit(TextInputEvent::Change(self.value.clone()));
                cx.stop_propagation();
                cx.notify();
                return;
            }
            cx.emit(TextInputEvent::Submit {
                shift: ks.modifiers.shift,
            });
            cx.stop_propagation();
            return;
        }
        if ks.modifiers.control && !ks.modifiers.alt {
            if ks.key.eq_ignore_ascii_case("a") {
                self.selected_range = 0..self.value.len();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key.eq_ignore_ascii_case("c") {
                if !self.masked && !self.selected_range.is_empty() {
                    let s = self.selected_range.start.min(self.value.len());
                    let e = self.selected_range.end.min(self.value.len());
                    if s < e {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.value[s..e].to_owned(),
                        ));
                    }
                }
                cx.stop_propagation();
                return;
            }
            if ks.key.eq_ignore_ascii_case("x") {
                if !self.masked && !self.selected_range.is_empty() {
                    let s = self.selected_range.start.min(self.value.len());
                    let e = self.selected_range.end.min(self.value.len());
                    if s < e {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.value[s..e].to_owned(),
                        ));
                        self.apply_replace(Some(s..e), "", false);
                        cx.emit(TextInputEvent::Change(self.value.clone()));
                    }
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if ks.key.eq_ignore_ascii_case("v") {
                if let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    let cleaned = if self.multiline {
                        text.replace("\r\n", "\n").replace('\r', "\n")
                    } else {
                        text.replace(['\r', '\n'], "")
                    };
                    self.replace_text_in_range(None, &cleaned, window, cx);
                }
                cx.stop_propagation();
                return;
            }
        }

        match ks.key.as_str() {
            "backspace" => {
                self.delete_backward();
                cx.emit(TextInputEvent::Change(self.value.clone()));
                cx.stop_propagation();
                cx.notify();
            }
            "delete" => {
                self.delete_forward();
                cx.emit(TextInputEvent::Change(self.value.clone()));
                cx.stop_propagation();
                cx.notify();
            }
            "left" => {
                self.marked_range = None;
                self.move_left(ks.modifiers.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "right" => {
                self.marked_range = None;
                self.move_right(ks.modifiers.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "home" => {
                self.marked_range = None;
                self.selected_range = if ks.modifiers.shift {
                    0..self.selected_range.end
                } else {
                    0..0
                };
                cx.stop_propagation();
                cx.notify();
            }
            "end" => {
                self.marked_range = None;
                let end = self.value.len();
                self.selected_range = if ks.modifiers.shift {
                    self.selected_range.start..end
                } else {
                    end..end
                };
                cx.stop_propagation();
                cx.notify();
            }
            // Leave printable keys unhandled. On Windows, consuming keydown prevents
            // TranslateMessage from delivering text to EntityInputHandler.
            _ => {}
        }
    }

    fn apply_replace(&mut self, range: Option<Range<usize>>, new_text: &str, mark: bool) {
        let target = range
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let start = clamp_char_boundary(&self.value, target.start);
        let end = clamp_char_boundary(&self.value, target.end.max(start));
        self.value.replace_range(start..end, new_text);
        let new_end = start + new_text.len();
        if mark && !new_text.is_empty() {
            self.marked_range = Some(start..new_end);
        } else {
            self.marked_range = None;
        }
        self.selected_range = new_end..new_end;
    }

    fn delete_backward(&mut self) {
        if self.selected_range.start != self.selected_range.end {
            self.apply_replace(Some(self.selected_range.clone()), "", false);
            return;
        }
        let cursor = clamp_char_boundary(&self.value, self.selected_range.start);
        if cursor == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.value, cursor);
        self.apply_replace(Some(prev..cursor), "", false);
    }

    fn delete_forward(&mut self) {
        if self.selected_range.start != self.selected_range.end {
            self.apply_replace(Some(self.selected_range.clone()), "", false);
            return;
        }
        let cursor = clamp_char_boundary(&self.value, self.selected_range.end);
        if cursor >= self.value.len() {
            return;
        }
        let next = next_char_boundary(&self.value, cursor);
        self.apply_replace(Some(cursor..next), "", false);
    }

    fn move_left(&mut self, extend: bool) {
        let pos = clamp_char_boundary(&self.value, self.selected_range.start);
        let prev = prev_char_boundary(&self.value, pos);
        self.selected_range = if extend {
            prev..self.selected_range.end
        } else {
            prev..prev
        };
    }

    fn move_right(&mut self, extend: bool) {
        let pos = clamp_char_boundary(&self.value, self.selected_range.end);
        let next = next_char_boundary(&self.value, pos);
        self.selected_range = if extend {
            self.selected_range.start..next
        } else {
            next..next
        };
    }

    fn display_text(&self) -> String {
        if self.masked {
            "•".repeat(self.value.chars().count())
        } else {
            self.value.clone()
        }
    }
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = range_from_utf16(&self.value, &range_utf16);
        *adjusted_range = Some(range_to_utf16(&self.value, &range));
        Some(self.value[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(&self.value, &self.selected_range),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|r| range_to_utf16(&self.value, r))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let byte_range = range_utf16.map(|r| range_from_utf16(&self.value, &r));
        let cleaned = if self.multiline {
            new_text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            new_text.replace(['\r', '\n'], "")
        };
        self.apply_replace(byte_range, &cleaned, false);
        cx.emit(TextInputEvent::Change(self.value.clone()));
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let byte_range = range_utf16.map(|r| range_from_utf16(&self.value, &r));
        self.apply_replace(byte_range, new_text, true);
        if let Some(sel_u16) = new_selected_range_utf16 {
            let start = self.marked_range.as_ref().map_or(0, |r| r.start);
            let local_start = offset_from_utf16(&self.value[start..], sel_u16.start);
            let local_end = offset_from_utf16(&self.value[start..], sel_u16.end);
            self.selected_range = (start + local_start)..(start + local_end);
        }
        cx.emit(TextInputEvent::Change(self.value.clone()));
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let approx_x = element_bounds.left()
            + px(f32::from(
                u16::try_from(
                    self.value[..self.selected_range.start.min(self.value.len())]
                        .chars()
                        .count(),
                )
                .unwrap_or(40),
            ) * 7.5);
        Some(Bounds::new(
            Point::new(
                approx_x.min(element_bounds.right() - px(4.0)),
                element_bounds.top(),
            ),
            gpui::Size::new(px(2.0), element_bounds.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(offset_to_utf16(&self.value, self.selected_range.end))
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.value.encode_utf16().count())
    }
}

impl Render for TextInput {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let has_value = !self.value.is_empty();
        let display = self.display_text();
        let show_placeholder = display.is_empty();
        let height = self.custom_height.unwrap_or(if self.compact {
            metrics::COMPACT
        } else {
            metrics::CONTROL
        });
        let font_sz = if self.compact {
            metrics::CAPTION
        } else {
            metrics::BODY
        };
        let view_entity = cx.entity();
        let focus_handle = self.focus_handle.clone();

        let visible_w = (f32::from(self.last_bounds.size.width) - 24.0).max(40.0);
        if !self.multiline {
            if show_placeholder {
                self.scroll_x = 0.0;
            } else {
                let caret_byte = clamp_char_boundary(&self.value, self.selected_range.end);
                let prefix = if self.masked {
                    ""
                } else {
                    &self.value[..caret_byte]
                };
                let caret_units = if self.masked {
                    f32::from(
                        u16::try_from(self.value[..caret_byte].chars().count()).unwrap_or(u16::MAX),
                    )
                } else {
                    estimate_text_cols(prefix)
                };
                let total_units = if self.masked {
                    f32::from(u16::try_from(self.value.chars().count()).unwrap_or(u16::MAX))
                } else {
                    estimate_text_cols(&self.value)
                };
                let char_w = font_sz * if self.monospace { 0.60 } else { 0.56 };
                self.scroll_x = compute_single_line_scroll_x(
                    self.scroll_x,
                    caret_units * char_w,
                    total_units * char_w,
                    visible_w,
                );
            }
        }
        let scroll_offset_x = self.scroll_x;

        let text_content = if self.multiline {
            self.render_multiline_content(focused, &display)
        } else if show_placeholder {
            div()
                .flex()
                .items_center()
                .when(focused, |d| {
                    d.child(div().w(px(1.5)).h(spx(14.0)).bg(accent()).mr(px(1.0)))
                })
                .child(
                    div()
                        .text_color(text_secondary())
                        .child(self.placeholder.clone()),
                )
                .into_any_element()
        } else if !self.masked {
            let sel_start = clamp_char_boundary(&display, self.selected_range.start);
            let sel_end = clamp_char_boundary(&display, self.selected_range.end.max(sel_start));
            let has_sel = sel_start < sel_end;
            let before = display[..sel_start].to_owned();
            let mid = display[sel_start..sel_end].to_owned();
            let after = display[sel_end..].to_owned();
            let marked = self.marked_range.is_some();

            div()
                .flex()
                .items_center()
                .ml(px(-scroll_offset_x))
                .text_color(text_primary())
                .when(!before.is_empty(), |d| d.child(before))
                .when(has_sel, |d| {
                    d.child(
                        div()
                            .bg(Hsla::from(accent()).alpha(0.30))
                            .when(marked, |m| m.border_b_1().border_color(accent()))
                            .child(mid),
                    )
                })
                .when(focused && !has_sel, |d| {
                    d.child(div().w(px(1.5)).h(spx(14.0)).bg(accent()))
                })
                .when(!after.is_empty(), |d| d.child(after))
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .ml(px(-scroll_offset_x))
                .text_color(text_primary())
                .child(display)
                .when(focused, |d| {
                    d.child(div().w(px(1.5)).h(spx(14.0)).bg(accent()).ml(px(1.0)))
                })
                .into_any_element()
        };

        let ime_layer = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                view_entity.update(cx, |this, _| {
                    this.last_bounds = bounds;
                });
                window.handle_input(
                    &focus_handle,
                    ElementInputHandler::new(bounds, view_entity.clone()),
                    cx,
                );
            },
        )
        .absolute()
        .inset_0();

        div()
            .relative()
            .flex()
            .when(self.multiline, gpui::Styled::items_start)
            .when(!self.multiline, gpui::Styled::items_center)
            .gap(spx(6.0))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .when(self.fill_height, |d| d.flex_1().h_full().min_h_0())
            .when(!self.fill_height, |d| d.h(spx(height)))
            .px(spx(if self.borderless {
                2.0
            } else if self.compact {
                7.0
            } else {
                9.0
            }))
            .when(self.multiline, |d| {
                d.py(spx(if self.borderless { 2.0 } else { 6.0 }))
            })
            .when(self.borderless, |d| d.bg(gpui::transparent_black()))
            .when(!self.borderless, |d| {
                d.rounded(spx(if self.compact { 5.0 } else { metrics::RADIUS }))
                    .bg(bg_primary())
                    .border_1()
                    .border_color(if focused { accent() } else { border_subtle() })
                    .when(!focused, |d| d.hover(|s| s.border_color(border_color())))
            })
            .cursor_text()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus_handle.focus(window, cx);
                    cx.notify();
                }),
            )
            .child(ime_layer)
            .when_some(self.leading_icon, |d, icon| {
                d.child(
                    svg()
                        .path(icon)
                        .size(spx(if self.compact { 11.5 } else { 13.0 }))
                        .text_color(text_secondary()),
                )
            })
            .child(
                div()
                    .id("ui-input-scroll")
                    .flex_1()
                    .min_w_0()
                    .when(self.multiline, |d| {
                        d.h_full().overflow_y_scroll().overflow_x_hidden()
                    })
                    .when(!self.multiline, |d| {
                        d.flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                    })
                    .when(self.monospace, |d| d.font_family(metrics::mono_font()))
                    .text_size(spx(font_sz))
                    .child(text_content),
            )
            .when(self.clearable && has_value, |d| {
                d.child(
                    div()
                        .id("ui-input-clear")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(spx(16.0))
                        .rounded(spx(4.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_active_pill()))
                        .tooltip(make_tooltip("清空"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_text(cx);
                        }))
                        .child(
                            svg()
                                .path("icons/close.svg")
                                .size(spx(9.5))
                                .text_color(text_secondary()),
                        ),
                )
            })
    }
}

impl TextInput {
    fn render_multiline_content(&self, focused: bool, display: &str) -> gpui::AnyElement {
        if display.is_empty() {
            return div()
                .flex()
                .items_center()
                .when(focused, |d| {
                    d.child(div().w(px(1.5)).h(spx(14.0)).bg(accent()).mr(px(1.0)))
                })
                .child(
                    div()
                        .text_color(text_secondary())
                        .child(self.placeholder.clone()),
                )
                .into_any_element();
        }
        let cursor = clamp_char_boundary(display, self.selected_range.end);
        let mut col = div().flex().flex_col().w_full().min_w_0().gap(px(2.0));
        let mut byte_pos = 0usize;
        for line in display.split('\n') {
            let line_end = byte_pos + line.len();
            let has_caret = focused && cursor >= byte_pos && cursor <= line_end;
            if has_caret {
                let rel = clamp_char_boundary(line, cursor - byte_pos);
                let before = line[..rel].to_owned();
                let after = line[rel..].to_owned();
                col = col.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .w_full()
                        .min_w_0()
                        .min_h(spx(18.0))
                        .line_height(spx(18.0))
                        .text_color(text_primary())
                        .when(!before.is_empty(), |d| {
                            d.child(div().min_w_0().child(before))
                        })
                        .child(div().w(px(1.5)).h(spx(14.0)).flex_shrink_0().bg(accent()))
                        .when(!after.is_empty(), |d| d.child(div().min_w_0().child(after))),
                );
            } else {
                col = col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .min_h(spx(18.0))
                        .line_height(spx(18.0))
                        .text_color(text_primary())
                        .child(if line.is_empty() {
                            " ".to_owned()
                        } else {
                            line.to_owned()
                        }),
                );
            }
            byte_pos = line_end + 1;
        }
        col.into_any_element()
    }
}

fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut out = idx.min(s.len());
    while out > 0 && !s.is_char_boundary(out) {
        out -= 1;
    }
    out
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let cur = clamp_char_boundary(s, idx);
    s[..cur].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let cur = clamp_char_boundary(s, idx);
    s[cur..]
        .char_indices()
        .nth(1)
        .map_or(s.len(), |(i, _)| cur + i)
}

fn offset_from_utf16(text: &str, utf16_offset: usize) -> usize {
    let mut u16_count = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if u16_count >= utf16_offset {
            return byte_idx;
        }
        u16_count += ch.len_utf16();
    }
    text.len()
}

fn offset_to_utf16(text: &str, byte_offset: usize) -> usize {
    let clamped = clamp_char_boundary(text, byte_offset);
    text[..clamped].encode_utf16().count()
}

fn range_from_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    let a = offset_from_utf16(text, range.start);
    let b = offset_from_utf16(text, range.end);
    a.min(b)..a.max(b)
}

fn range_to_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    offset_to_utf16(text, range.start)..offset_to_utf16(text, range.end)
}

fn estimate_text_cols(text: &str) -> f32 {
    text.chars().fold(
        0.0_f32,
        |acc, ch| {
            if ch.is_ascii() { acc + 1.0 } else { acc + 1.85 }
        },
    )
}

fn compute_single_line_scroll_x(current: f32, caret_x: f32, total_w: f32, visible_w: f32) -> f32 {
    let pad = 8.0_f32.min(visible_w * 0.25);
    let max_scroll = (total_w - visible_w + pad).max(0.0);
    if max_scroll <= 0.0 {
        return 0.0;
    }
    let mut next = current.clamp(0.0, max_scroll);
    if caret_x > next + visible_w - pad {
        next = caret_x - (visible_w - pad);
    } else if caret_x < next + pad {
        next = caret_x - pad;
    }
    next.clamp(0.0, max_scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_utf16_and_utf8_offsets_with_cjk() {
        let s = "hi中文!";
        // 'h'(1), 'i'(1), '中'(1 utf16 / 3 utf8), '文'(1 utf16 / 3 utf8), '!'(1)
        assert_eq!(offset_from_utf16(s, 0), 0);
        assert_eq!(offset_from_utf16(s, 2), 2);
        assert_eq!(offset_from_utf16(s, 3), 5);
        assert_eq!(offset_from_utf16(s, 4), 8);
        assert_eq!(offset_from_utf16(s, 5), 9);

        assert_eq!(offset_to_utf16(s, 5), 3);
        assert_eq!(offset_to_utf16(s, 8), 4);
        assert_eq!(range_to_utf16(s, &(2..8)), 2..4);
        assert_eq!(range_from_utf16(s, &(2..4)), 2..8);
    }

    #[test]
    fn clamps_char_boundaries_safely() {
        let s = "中文测试";
        assert_eq!(clamp_char_boundary(s, 1), 0);
        assert_eq!(clamp_char_boundary(s, 4), 3);
        assert_eq!(prev_char_boundary(s, 6), 3);
        assert_eq!(next_char_boundary(s, 3), 6);
        assert_eq!(next_char_boundary(s, s.len()), s.len());
    }

    #[test]
    fn scrolls_single_line_input_to_keep_caret_visible() {
        assert!((compute_single_line_scroll_x(0.0, 20.0, 60.0, 100.0) - 0.0).abs() < f32::EPSILON);
        let scrolled = compute_single_line_scroll_x(0.0, 180.0, 200.0, 100.0);
        assert!(scrolled > 80.0);
        let back = compute_single_line_scroll_x(scrolled, 4.0, 200.0, 100.0);
        assert!((back - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn supports_ime_mark_commit_and_edit_helpers() {
        // Pure buffer edit simulation reusing the exact helpers from TextInput.
        let mut buf = "hello".to_owned();
        let mut sel: Range<usize> = 5..5;

        // Simulate IME mark "ni"
        let s = clamp_char_boundary(&buf, sel.start);
        let e = clamp_char_boundary(&buf, sel.end);
        buf.replace_range(s..e, "ni");
        let mut marked: Option<Range<usize>> = Some(s..(s + 2));
        sel = (s + 2)..(s + 2);
        assert_eq!(buf, "helloni");
        assert_eq!(marked, Some(5..7));

        // Simulate IME commit "你" replacing marked range
        let r = marked.take().unwrap_or(sel);
        let cs = clamp_char_boundary(&buf, r.start);
        let ce = clamp_char_boundary(&buf, r.end);
        buf.replace_range(cs..ce, "你");
        sel = (cs + "你".len())..(cs + "你".len());
        assert_eq!(buf, "hello你");
        assert_eq!(sel, 8..8);

        // Simulate backspace over multi-byte CJK character
        let prev = prev_char_boundary(&buf, sel.start);
        buf.replace_range(prev..sel.start, "");
        sel = prev..prev;
        assert_eq!(buf, "hello");
        assert_eq!(sel, 5..5);

        // Simulate cursor left + forward delete
        let left = prev_char_boundary(&buf, sel.start);
        let next = next_char_boundary(&buf, left);
        buf.replace_range(left..next, "");
        assert_eq!(buf, "hell");
    }

    #[test]
    fn normalizes_multiline_paste_newlines() {
        let raw = "line1\r\nline2\rline3\nline4";
        let multi = raw.replace("\r\n", "\n").replace('\r', "\n");
        assert_eq!(multi, "line1\nline2\nline3\nline4");
        let single = raw.replace(['\r', '\n'], "");
        assert_eq!(single, "line1line2line3line4");
    }
}
