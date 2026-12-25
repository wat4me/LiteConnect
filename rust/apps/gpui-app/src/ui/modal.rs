use crate::theme::{bg_active_pill, bg_panel, border_color, text_primary, text_secondary};
use crate::ui::tooltip::make_tooltip;
use gpui::{
    App, ClickEvent, Div, ElementId, MouseButton, SharedString, Stateful, Window, div, prelude::*,
    px, rgba,
};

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

pub fn modal_card(
    id: impl Into<ElementId>,
    close_id: impl Into<ElementId>,
    width: f32,
    title: impl Into<SharedString>,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .w(px(width))
        .p(px(18.0))
        .gap(px(12.0))
        .rounded(px(12.0))
        .bg(bg_panel())
        .border_1()
        .border_color(border_color())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.5))
                        .text_color(text_primary())
                        .child(title.into()),
                )
                .child(
                    div()
                        .id(close_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.0))
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(bg_active_pill()).text_color(text_primary()))
                        .tooltip(make_tooltip("关闭 (Esc)"))
                        .text_color(text_secondary())
                        .on_click(on_close)
                        .child("×"),
                ),
        )
}
