use crate::theme::{
    bg_hover, bg_primary, border_color, border_subtle, danger, icon_muted, text_primary,
    text_secondary,
};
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
        .gap(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |s| {
            if is_danger {
                s.bg(Hsla::from(danger()).alpha(0.16))
            } else {
                s.bg(bg_hover())
            }
        })
        .on_click(on_click)
        .child(svg().path(icon).size(px(13.0)).text_color(if is_danger {
            danger()
        } else {
            icon_muted()
        }))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(if is_danger { danger() } else { text_primary() })
                .child(label.into()),
        )
}

pub fn menu_header(title: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.0))
        .py(px(4.0))
        .border_b_1()
        .border_color(border_subtle())
        .text_size(px(11.0))
        .text_color(text_secondary())
        .overflow_hidden()
        .whitespace_nowrap()
        .child(title.into())
}

pub fn menu_divider() -> Div {
    div().my(px(2.0)).h(px(1.0)).w_full().bg(border_subtle())
}

pub fn menu_container(id: impl Into<ElementId>, width: f32, pos: Point<Pixels>) -> Stateful<Div> {
    let left = f32::from(pos.x).max(8.0);
    let top = f32::from(pos.y).max(40.0);
    div()
        .id(id)
        .absolute()
        .left(px(left))
        .top(px(top))
        .flex()
        .flex_col()
        .w(px(width))
        .p(px(5.0))
        .gap(px(2.0))
        .rounded(px(9.0))
        .bg(bg_primary())
        .border_1()
        .border_color(border_color())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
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
        .on_mouse_down(MouseButton::Left, move |ev, w, cx| cb(ev, w, cx))
        .on_mouse_down(MouseButton::Right, move |ev, w, cx| cb2(ev, w, cx))
}
