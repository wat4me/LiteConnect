use crate::theme::{
    bg_panel, bg_tertiary, border_subtle, icon_muted, text_primary, text_secondary,
};
use gpui::{Div, Rgba, SharedString, div, prelude::*, px, svg};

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

pub fn form_field(label: impl Into<SharedString>, input: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(64.0))
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(text_secondary())
                .child(label.into()),
        )
        .child(div().flex_1().overflow_hidden().child(input))
}

pub fn empty_state(
    icon: &'static str,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .py(px(40.0))
        .child(svg().path(icon).size(px(28.0)).text_color(icon_muted()))
        .child(
            div()
                .text_size(px(13.5))
                .text_color(text_primary())
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(text_secondary())
                .child(desc.into()),
        )
}
