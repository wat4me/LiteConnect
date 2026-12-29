use crate::theme::{bg_panel, border_color, border_subtle, text_primary};
use crate::ui::IconButton;
use crate::ui::metrics;
use crate::ui::metrics::spx;
use gpui::{
    App, ClickEvent, Div, ElementId, MouseButton, SharedString, Stateful, Window, div, prelude::*,
    rgba,
};

pub fn modal_backdrop(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .p(spx(16.0))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x0e16_256e))
}

pub fn modal_surface(id: impl Into<ElementId>, width: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .w(spx(width))
        .max_w_full()
        .max_h_full()
        .overflow_y_scroll()
        .p(spx(18.0))
        .gap(spx(metrics::INSET))
        .rounded(spx(metrics::PANEL_RADIUS))
        .bg(bg_panel())
        .border_1()
        .border_color(border_color())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

pub fn modal_footer() -> Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(spx(metrics::GAP))
        .pt(spx(metrics::INSET))
        .border_t_1()
        .border_color(border_subtle())
}

pub fn modal_card(
    id: impl Into<ElementId>,
    close_id: impl Into<ElementId>,
    width: f32,
    title: impl Into<SharedString>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    modal_surface(id, width).child(
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(spx(metrics::GAP))
            .pb(spx(metrics::INSET))
            .border_b_1()
            .border_color(border_subtle())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(spx(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(text_primary())
                    .child(title.into()),
            )
            .child(
                IconButton::new(close_id, "icons/close.svg")
                    .tooltip("关闭 (Esc)")
                    .on_click(on_close),
            ),
    )
}
