use crate::theme::{
    accent, accent_hover, accent_text, bg_active_pill, bg_hover, bg_primary, bg_secondary,
    border_subtle, danger, icon_muted, text_primary, text_secondary,
};
use crate::ui::metrics;
use crate::ui::metrics::spx;
use crate::ui::tooltip::make_tooltip;
use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, Rgba, SharedString, Stateful, Window, div, prelude::*,
    px, svg,
};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonVariant {
    Primary,
    #[default]
    Secondary,
    Ghost,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IconSize {
    Xs,
    #[default]
    Sm,
    Md,
}

impl IconSize {
    fn dims(self) -> (f32, f32) {
        match self {
            Self::Xs => (20.0, 11.5),
            Self::Sm => (24.0, 14.0),
            Self::Md => (28.0, 15.5),
        }
    }
}

pub struct IconButton {
    id: ElementId,
    icon_path: &'static str,
    btn_size: f32,
    icon_size: f32,
    active: bool,
    danger_style: bool,
    color: Option<Rgba>,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn rail(id: &'static str, icon: &'static str, label: &'static str, active: bool) -> Self {
        Self::new(id, icon)
            .dims(metrics::TOOL, 17.0)
            .tooltip(label)
            .active(active)
    }

    pub fn new(id: impl Into<ElementId>, icon_path: &'static str) -> Self {
        let (btn_size, icon_size) = IconSize::Sm.dims();
        Self {
            id: id.into(),
            icon_path,
            btn_size,
            icon_size,
            active: false,
            danger_style: false,
            color: None,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        let (b, i) = size.dims();
        self.btn_size = b;
        self.icon_size = i;
        self
    }

    pub fn dims(mut self, btn_size: f32, icon_size: f32) -> Self {
        self.btn_size = btn_size;
        self.icon_size = icon_size;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn danger(mut self, is_danger: bool) -> Self {
        self.danger_style = is_danger;
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl IntoElement for IconButton {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        let fg = self.color.unwrap_or_else(|| {
            if self.danger_style {
                danger()
            } else if self.active {
                accent()
            } else {
                icon_muted()
            }
        });
        let is_danger = self.danger_style;
        let mut el = div()
            .id(self.id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(spx(self.btn_size))
            .rounded(spx(5.0))
            .cursor_pointer()
            .when(self.active, |d| d.bg(bg_active_pill()))
            .hover(move |s| {
                if is_danger {
                    s.bg(Hsla::from(danger()).alpha(0.18))
                } else {
                    s.bg(bg_active_pill())
                }
            })
            .child(
                svg()
                    .path(self.icon_path)
                    .size(spx(self.icon_size))
                    .text_color(fg),
            );
        if let Some(tip) = self.tooltip {
            el = el.tooltip(make_tooltip(tip));
        }
        if let Some(handler) = self.on_click {
            el = el.on_click(handler);
        }
        el
    }
}

pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    icon_path: Option<&'static str>,
    compact: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::Secondary,
            icon_path: None,
            compact: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn icon(mut self, path: &'static str) -> Self {
        self.icon_path = Some(path);
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl IntoElement for Button {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        let (bg, hover_bg, fg, border): (Hsla, Hsla, Rgba, Option<Rgba>) = match self.variant {
            ButtonVariant::Primary => (accent().into(), accent_hover().into(), accent_text(), None),
            ButtonVariant::Secondary => (
                bg_primary().into(),
                bg_active_pill().into(),
                text_primary(),
                Some(border_subtle()),
            ),
            ButtonVariant::Ghost => (
                gpui::transparent_black(),
                bg_active_pill().into(),
                text_secondary(),
                None,
            ),
            ButtonVariant::Danger => (
                Hsla::from(danger()).alpha(0.16),
                Hsla::from(danger()).alpha(0.26),
                danger(),
                None,
            ),
        };
        let (pad_x, height, fs) = if self.compact {
            (metrics::GAP, metrics::COMPACT, metrics::CAPTION)
        } else {
            (metrics::INSET, metrics::CONTROL, metrics::BODY)
        };
        let mut el = div()
            .id(self.id)
            .flex()
            .items_center()
            .justify_center()
            .gap(spx(5.0))
            .px(spx(pad_x))
            .h(spx(height))
            .flex_shrink_0()
            .whitespace_nowrap()
            .rounded(spx(metrics::RADIUS))
            .bg(bg)
            .when_some(border, |d, bc| d.border_1().border_color(bc))
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .text_size(spx(fs))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(fg)
            .when_some(self.icon_path, |d, icon| {
                d.child(
                    svg()
                        .path(icon)
                        .size(spx(if self.compact { 11.5 } else { 13.0 }))
                        .text_color(fg),
                )
            })
            .child(self.label);
        if let Some(tip) = self.tooltip {
            el = el.tooltip(make_tooltip(tip));
        }
        if let Some(handler) = self.on_click {
            el = el.on_click(handler);
        }
        el
    }
}

pub struct SegmentedOption<T: Clone + 'static> {
    pub id: ElementId,
    pub label: SharedString,
    pub value: T,
}

pub fn segmented_control<T: Clone + PartialEq + 'static>(
    options: Vec<SegmentedOption<T>>,
    active_value: &T,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let cb = std::rc::Rc::new(on_select);
    let mut row = div()
        .flex()
        .items_center()
        .h(spx(metrics::CONTROL))
        .flex_shrink_0()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(spx(7.0))
        .bg(bg_secondary())
        .border_1()
        .border_color(border_subtle());
    for opt in options {
        let active = &opt.value == active_value;
        let val = opt.value;
        let cb_c = std::rc::Rc::clone(&cb);
        row = row.child(
            div()
                .id(opt.id)
                .flex()
                .items_center()
                .h_full()
                .px(spx(8.0))
                .rounded(spx(5.0))
                .cursor_pointer()
                .text_size(spx(metrics::CAPTION))
                .text_color(if active {
                    text_primary()
                } else {
                    text_secondary()
                })
                .when(active, |d| {
                    d.bg(bg_primary())
                        .text_color(accent())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                })
                .when(!active, |d| d.hover(|s| s.bg(bg_hover())))
                .on_click(move |_, window, cx| cb_c(val.clone(), window, cx))
                .child(opt.label),
        );
    }
    row
}

// Legacy convenience wrappers kept for compatibility with existing views.
pub fn icon_btn(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    btn_size: f32,
    icon_size: f32,
    active: bool,
    color: Rgba,
) -> Stateful<Div> {
    IconButton::new(id, icon_path)
        .dims(btn_size, icon_size)
        .active(active)
        .color(color)
        .into_element()
}

pub fn icon_btn_tip(
    id: impl Into<ElementId>,
    icon_path: &'static str,
    btn_size: f32,
    icon_size: f32,
    active: bool,
    color: Rgba,
    tooltip: impl Into<SharedString>,
) -> Stateful<Div> {
    IconButton::new(id, icon_path)
        .dims(btn_size, icon_size)
        .active(active)
        .color(color)
        .tooltip(tooltip)
        .into_element()
}

pub fn pill_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Stateful<Div> {
    Button::new(id, label)
        .variant(if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        })
        .compact()
        .into_element()
}
