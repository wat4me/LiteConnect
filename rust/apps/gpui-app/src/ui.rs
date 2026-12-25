#![allow(dead_code)]

use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_panel, bg_tertiary,
    border_subtle, text_primary, text_secondary,
};
use gpui::{Div, ElementId, Rgba, SharedString, Stateful, div, prelude::*, px, rgba, svg};

pub fn icon_btn(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    btn_size: f32,
    icon_size: f32,
    active: bool,
    color: Rgba,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(btn_size))
        .rounded(px(5.0))
        .cursor_pointer()
        .when(active, |d| d.bg(bg_active_pill()))
        .hover(|s| s.bg(bg_hover()))
        .child(svg().path(icon_path).size(px(icon_size)).text_color(color))
}

pub fn pill_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    let (bg, hover_bg, fg, pad_x, font_size) = if primary {
        (accent(), accent_hover(), accent_text(), 10.0, 11.5)
    } else {
        (bg_tertiary(), bg_active_pill(), text_primary(), 8.0, 11.0)
    };
    div()
        .id(id)
        .px(px(pad_x))
        .py(px(4.0))
        .rounded(px(5.0))
        .bg(bg)
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .text_size(px(font_size))
        .text_color(fg)
        .child(label.into())
}

pub fn text_input_display(
    value: &str,
    placeholder: &str,
    focused: bool,
    masked: bool,
) -> (String, Rgba) {
    if value.is_empty() {
        return if focused {
            ("|".to_owned(), text_primary())
        } else {
            (placeholder.to_owned(), text_secondary())
        };
    }

    let rendered = if masked {
        "•".repeat(value.chars().count().min(20))
    } else {
        value.to_owned()
    };

    if focused {
        (format!("{rendered}|"), text_primary())
    } else {
        (rendered, text_primary())
    }
}

pub fn section_card() -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(bg_panel())
        .border_1()
        .border_color(border_subtle())
}

pub fn modal_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x0c0a_08a8))
}

pub fn badge_pill(label: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(bg_tertiary())
        .text_size(px(10.0))
        .text_color(color)
        .child(label.into())
}

pub fn divider_h() -> Div {
    div().h(px(1.0)).w_full().bg(border_subtle())
}
