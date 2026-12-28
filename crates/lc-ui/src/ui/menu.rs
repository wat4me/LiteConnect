use crate::ui::metrics::spx;
use crate::theme::{
    bg_hover, bg_primary, border_color, border_subtle, danger, icon_muted, text_primary,
    text_secondary,
};
use crate::ui::metrics;
use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, MouseButton, Pixels, Point, SharedString, Stateful,
    Window, div, prelude::*, px, svg,
};

pub fn menu_item(
    id: impl Into<ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
    is_danger: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(spx(metrics::GAP))
        .px(spx(8.0))
        .h(spx(metrics::CONTROL))
        .flex_shrink_0()
        .rounded(spx(metrics::RADIUS))
        .cursor_pointer()
        .hover(move |s| {
            if is_danger {
                s.bg(Hsla::from(danger()).alpha(0.16))
            } else {
                s.bg(bg_hover())
            }
        })
        .on_click(on_click)
        .child(svg().path(icon).size(spx(13.0)).text_color(if is_danger {
            danger()
        } else {
            icon_muted()
        }))
        .child(
            div()
                .text_size(spx(12.0))
                .text_color(if is_danger { danger() } else { text_primary() })
                .child(label.into()),
        )
}

pub fn menu_header(title: impl Into<SharedString>) -> Div {
    div()
        .px(spx(8.0))
        .py(spx(4.0))
        .border_b_1()
        .border_color(border_subtle())
        .text_size(spx(11.0))
        .text_color(text_secondary())
        .overflow_hidden()
        .whitespace_nowrap()
        .child(title.into())
}

pub fn menu_divider() -> Div {
    div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle())
}

pub fn menu_container(
    id: impl Into<ElementId>,
    width: f32,
    viewport: gpui::Size<Pixels>,
) -> Stateful<Div> {
    div()
        .id(id)
        .max_h((viewport.height - px(16.0)).max(px(1.0)))
        .max_w((viewport.width - px(16.0)).max(px(1.0)))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .w(spx(width))
        .p(spx(5.0))
        .gap(px(2.0))
        .rounded(spx(metrics::PANEL_RADIUS))
        .bg(bg_primary())
        .border_1()
        .border_color(border_color())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
}

pub fn context_menu(
    id: impl Into<ElementId>,
    pos: Point<Pixels>,
    card: Stateful<Div>,
    on_dismiss: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    menu_backdrop(id, on_dismiss).child(
        gpui::anchored()
            .position(pos)
            .snap_to_window_with_margin(px(8.0))
            .child(card),
    )
}

pub fn menu_backdrop(
    id: impl Into<ElementId>,
    on_dismiss: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let cb = std::rc::Rc::new(on_dismiss);
    let cb2 = std::rc::Rc::clone(&cb);
    div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |ev, w, cx| cb(ev, w, cx))
        .on_mouse_down(MouseButton::Right, move |ev, w, cx| cb2(ev, w, cx))
}
