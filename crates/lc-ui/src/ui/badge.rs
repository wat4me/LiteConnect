use crate::theme::{bg_panel, border_subtle, text_primary, text_secondary};
use crate::ui::metrics;
use crate::ui::metrics::spx;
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
        .p(spx(14.0))
        .rounded(spx(7.0))
        .bg(bg_panel())
        .border_1()
        .border_color(border_subtle())
}

pub fn badge_pill(label: impl Into<SharedString>, color: Rgba) -> Div {
    div()
        .px(spx(6.0))
        .py(px(1.0))
        .rounded(spx(4.0))
        .bg(gpui::Hsla::from(color).alpha(0.10))
        .text_size(spx(10.5))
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
        .gap(spx(metrics::INSET))
        .flex_shrink_0()
        .child(
            div()
                .w(spx(68.0))
                .flex_shrink_0()
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(input))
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
        .gap(spx(metrics::GAP))
        .px(spx(metrics::INSET))
        .py(spx(28.0))
        .text_center()
        .flex_shrink_0()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(spx(40.0))
                .rounded(spx(metrics::PANEL_RADIUS))
                .bg(crate::theme::bg_active_pill())
                .child(
                    svg()
                        .path(icon)
                        .size(spx(20.0))
                        .text_color(crate::theme::accent()),
                ),
        )
        .child(
            div()
                .text_size(spx(13.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(text_primary())
                .child(title.into()),
        )
        .child(
            div()
                .text_size(spx(12.0))
                .text_color(text_secondary())
                .child(desc.into()),
        )
}
