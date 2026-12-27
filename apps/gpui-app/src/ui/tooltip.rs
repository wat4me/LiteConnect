use crate::theme::{bg_tertiary, border_color, text_primary};
use gpui::{AnyView, App, Context, Render, SharedString, Window, div, prelude::*, px};

struct TooltipView {
    text: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(bg_tertiary())
            .border_1()
            .border_color(border_color())
            .shadow_md()
            .text_size(px(11.0))
            .text_color(text_primary())
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

pub fn make_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_window: &mut Window, cx: &mut App| {
        let label = text.clone();
        cx.new(move |_| TooltipView { text: label }).into()
    }
}
