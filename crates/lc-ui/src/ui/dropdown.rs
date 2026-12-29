use crate::ui::metrics::spx;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use crate::theme::{
    accent, bg_active_pill, bg_hover, bg_primary, bg_tertiary, border_color, border_subtle,
    icon_muted, text_primary, text_secondary,
};
use crate::ui::ScrollContainer;
use crate::ui::metrics;
use crate::ui::tooltip::make_tooltip;
use gpui::{
    Anchor, App, Bounds, ClickEvent, DispatchPhase, ElementId, FontWeight, Hsla, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, RenderOnce, Rgba, SharedString, Window,
    anchored, canvas, deferred, div, point, prelude::*, px, svg,
};

const MENU_GAP: f32 = 4.0;
const MENU_VIEWPORT_MARGIN: f32 = 8.0;
const DROPDOWN_DEFERRED_PRIORITY: usize = 20;

thread_local! {
    static OPEN_DROPDOWN_ID: RefCell<Option<SharedString>> = const { RefCell::new(None) };
}

/// Returns `true` if the dropdown with `id` is currently open.
pub fn is_dropdown_open(id: &str) -> bool {
    OPEN_DROPDOWN_ID.with(|slot| slot.borrow().as_deref() == Some(id))
}

/// Returns `true` if any [`Dropdown`] is currently open.
pub fn is_any_dropdown_open() -> bool {
    OPEN_DROPDOWN_ID.with(|slot| slot.borrow().is_some())
}

/// Closes whichever [`Dropdown`] is currently open, returning `true` if one was open.
pub fn close_open_dropdown() -> bool {
    OPEN_DROPDOWN_ID.with(|slot| slot.borrow_mut().take().is_some())
}

fn close_dropdown_if_matches(id: &str) -> bool {
    OPEN_DROPDOWN_ID.with(|slot| {
        if slot.borrow().as_deref() == Some(id) {
            *slot.borrow_mut() = None;
            true
        } else {
            false
        }
    })
}

fn set_open_dropdown(id: SharedString) {
    OPEN_DROPDOWN_ID.with(|slot| {
        *slot.borrow_mut() = Some(id);
    });
}

/// Preferred opening direction and horizontal alignment of a [`Dropdown`] menu.
///
/// Uses GPUI `anchored().attach(...)`, so menus automatically flip to the opposite side
/// when there is insufficient room near the window edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropdownPlacement {
    #[default]
    BottomLeft,
    BottomRight,
    TopLeft,
    TopRight,
}

impl DropdownPlacement {
    fn anchor_spec(self) -> (Anchor, Anchor, gpui::Point<Pixels>) {
        match self {
            Self::BottomLeft => (
                Anchor::BottomLeft,
                Anchor::TopLeft,
                point(px(0.0), px(MENU_GAP)),
            ),
            Self::BottomRight => (
                Anchor::BottomRight,
                Anchor::TopRight,
                point(px(0.0), px(MENU_GAP)),
            ),
            Self::TopLeft => (
                Anchor::TopLeft,
                Anchor::BottomLeft,
                point(px(0.0), px(-MENU_GAP)),
            ),
            Self::TopRight => (
                Anchor::TopRight,
                Anchor::BottomRight,
                point(px(0.0), px(-MENU_GAP)),
            ),
        }
    }
}

/// Visual preset for the [`Dropdown`] trigger button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropdownTriggerStyle {
    /// Standard bordered select box (toolbars, filters, forms).
    #[default]
    Outline,
    /// Compact tinted pill with subtle border (e.g. inline status/mode pickers).
    Compact,
    /// Borderless subtle pill (e.g. composer footer controls).
    Ghost,
}

type SelectHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Single selectable option inside a [`Dropdown`].
pub struct DropdownOption {
    label: SharedString,
    description: Option<SharedString>,
    icon: Option<&'static str>,
    swatch: Option<Rgba>,
    accent_color: Option<Rgba>,
    selected: bool,
    disabled: bool,
    on_select: Option<SelectHandler>,
}

impl fmt::Debug for DropdownOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DropdownOption")
            .field("label", &self.label)
            .field("description", &self.description)
            .field("selected", &self.selected)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

impl DropdownOption {
    /// Create a selectable option with `label`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            description: None,
            icon: None,
            swatch: None,
            accent_color: None,
            selected: false,
            disabled: false,
            on_select: None,
        }
    }

    /// Add a secondary explanatory line beneath the option label.
    pub fn description(mut self, desc: impl Into<SharedString>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Display a leading SVG icon on this option row.
    pub fn icon(mut self, icon_path: &'static str) -> Self {
        self.icon = Some(icon_path);
        self
    }

    /// Display a small colored dot swatch before the label (e.g. color tags).
    pub fn swatch(mut self, color: Rgba) -> Self {
        self.swatch = Some(color);
        self
    }

    /// Override the option's label/icon color.
    pub fn accent_color(mut self, color: Rgba) -> Self {
        self.accent_color = Some(color);
        self
    }

    /// Mark this option as the currently selected value (highlighted with a check icon).
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Disable interaction on this option.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Callback invoked when the user chooses this option.
    ///
    /// Directly accepts `cx.listener(|this, _, _, cx| ...)` closures.
    pub fn on_select(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some(Box::new(handler));
        self
    }
}

/// Reusable dropdown select component with self-managed open state, global mutual exclusion,
/// automatic window-edge flipping, click-outside & Escape dismissal, and built-in scrolling.
#[derive(IntoElement)]
pub struct Dropdown {
    id: SharedString,
    label: SharedString,
    leading_icon: Option<&'static str>,
    leading_icon_color: Option<Rgba>,
    label_color: Option<Rgba>,
    swatch: Option<Rgba>,
    tooltip: Option<SharedString>,
    trigger_style: DropdownTriggerStyle,
    placement: DropdownPlacement,
    menu_width: f32,
    menu_max_height: f32,
    menu_title: Option<SharedString>,
    options: Vec<DropdownOption>,
}

impl fmt::Debug for Dropdown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dropdown")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("trigger_style", &self.trigger_style)
            .field("placement", &self.placement)
            .field("options_len", &self.options.len())
            .finish_non_exhaustive()
    }
}

impl Dropdown {
    /// Create a new dropdown selector with a unique `id` and current trigger `label`.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            leading_icon: None,
            leading_icon_color: None,
            label_color: None,
            swatch: None,
            tooltip: None,
            trigger_style: DropdownTriggerStyle::Outline,
            placement: DropdownPlacement::BottomLeft,
            menu_width: 220.0,
            menu_max_height: 280.0,
            menu_title: None,
            options: Vec::new(),
        }
    }

    /// Choose the visual preset of the trigger button.
    pub fn style(mut self, style: DropdownTriggerStyle) -> Self {
        self.trigger_style = style;
        self
    }

    /// Set preferred popup placement relative to the trigger button.
    pub fn placement(mut self, placement: DropdownPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Show a leading SVG icon inside the trigger button.
    pub fn icon(mut self, icon_path: &'static str) -> Self {
        self.leading_icon = Some(icon_path);
        self
    }

    /// Override the leading SVG icon color inside the trigger button.
    pub fn icon_color(mut self, color: Rgba) -> Self {
        self.leading_icon_color = Some(color);
        self
    }

    /// Override the trigger button's label text color.
    pub fn label_color(mut self, color: Rgba) -> Self {
        self.label_color = Some(color);
        self
    }

    /// Show a colored dot swatch inside the trigger button.
    pub fn swatch(mut self, color: Rgba) -> Self {
        self.swatch = Some(color);
        self
    }

    /// Set a hover tooltip on the trigger button.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Set the popup menu width in pixels (defaults to `220.0`).
    pub fn menu_width(mut self, width: f32) -> Self {
        self.menu_width = width;
        self
    }

    /// Set the maximum scrollable list height inside the popup menu in pixels (defaults to `280.0`).
    pub fn menu_max_height(mut self, max_height: f32) -> Self {
        self.menu_max_height = max_height;
        self
    }

    /// Show a muted section header at the top of the popup menu.
    pub fn menu_title(mut self, title: impl Into<SharedString>) -> Self {
        self.menu_title = Some(title.into());
        self
    }

    /// Append a single [`DropdownOption`].
    pub fn option(mut self, option: DropdownOption) -> Self {
        self.options.push(option);
        self
    }

    /// Append multiple [`DropdownOption`] entries.
    pub fn options(mut self, options: impl IntoIterator<Item = DropdownOption>) -> Self {
        self.options.extend(options);
        self
    }

    fn build_trigger(
        &self,
        is_open: bool,
        bounds_cell: Rc<Cell<Bounds<Pixels>>>,
    ) -> gpui::Stateful<gpui::Div> {
        let label_fg = self
            .label_color
            .unwrap_or_else(|| match self.trigger_style {
                DropdownTriggerStyle::Outline | DropdownTriggerStyle::Compact => text_primary(),
                DropdownTriggerStyle::Ghost => {
                    if is_open {
                        text_primary()
                    } else {
                        text_secondary()
                    }
                }
            });
        let icon_fg = self
            .leading_icon_color
            .unwrap_or_else(|| if is_open { accent() } else { icon_muted() });
        let chevron_fg = if is_open { accent() } else { icon_muted() };

        let mut btn = div()
            .id(ElementId::Name(self.id.clone()))
            .relative()
            .flex()
            .items_center()
            .cursor_pointer()
            .flex_shrink_0();

        btn = match self.trigger_style {
            DropdownTriggerStyle::Outline => btn
                .gap(spx(6.0))
                .h(spx(metrics::CONTROL))
                .px(spx(10.0))
                .rounded(spx(7.0))
                .bg(bg_primary())
                .border_1()
                .border_color(if is_open { accent() } else { border_subtle() })
                .hover(|s| {
                    s.bg(Hsla::from(bg_hover()).alpha(0.45))
                        .border_color(border_color())
                })
                .text_size(spx(12.0))
                .text_color(label_fg),
            DropdownTriggerStyle::Compact => btn
                .gap(spx(6.0))
                .h(spx(24.0))
                .px(spx(8.0))
                .rounded(spx(6.0))
                .bg(if is_open {
                    bg_active_pill()
                } else {
                    bg_tertiary()
                })
                .border_1()
                .border_color(if is_open { accent() } else { border_color() })
                .hover(|s| s.bg(bg_hover()))
                .text_size(spx(11.0))
                .text_color(label_fg),
            DropdownTriggerStyle::Ghost => btn
                .gap(spx(4.5))
                .px(spx(6.0))
                .py(spx(3.0))
                .rounded(spx(6.0))
                .when(is_open, |d| d.bg(bg_active_pill()))
                .hover(|s| s.bg(bg_hover()))
                .text_size(spx(11.5))
                .text_color(label_fg),
        };

        if let Some(tip) = &self.tooltip
            && !is_open
        {
            btn = btn.tooltip(make_tooltip(tip.clone()));
        }

        if let Some(swatch) = self.swatch {
            btn = btn.child(
                div()
                    .size(spx(8.0))
                    .rounded_full()
                    .bg(swatch)
                    .flex_shrink_0(),
            );
        }

        if let Some(icon_path) = self.leading_icon {
            btn = btn.child(
                svg()
                    .path(icon_path)
                    .size(spx(12.5))
                    .flex_shrink_0()
                    .text_color(icon_fg),
            );
        }

        let open_id = self.id.clone();
        btn = btn
            .child(self.label.clone())
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(spx(10.0))
                    .flex_shrink_0()
                    .text_color(chevron_fg),
            )
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, _, _| {
                        bounds_cell.set(bounds);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_click(move |_, window, _| {
                if is_dropdown_open(&open_id) {
                    close_dropdown_if_matches(&open_id);
                } else {
                    set_open_dropdown(open_id.clone());
                }
                window.refresh();
            });

        btn
    }

    fn render_option(
        dropdown_id: &SharedString,
        idx: usize,
        opt: DropdownOption,
    ) -> impl IntoElement {
        let opt_id = SharedString::from(format!("{dropdown_id}::opt-{idx}"));
        let is_selected = opt.selected;
        let is_disabled = opt.disabled;
        let has_desc = opt.description.is_some();
        let fg = opt.accent_color.unwrap_or_else(|| {
            if is_disabled {
                text_secondary()
            } else {
                text_primary()
            }
        });
        let leading_fg = opt
            .accent_color
            .unwrap_or_else(|| if is_selected { accent() } else { icon_muted() });

        let mut left = div().flex().items_center().gap(spx(6.0)).min_w_0().flex_1();

        if let Some(swatch) = opt.swatch {
            left = left.child(
                div()
                    .size(spx(8.0))
                    .rounded_full()
                    .bg(swatch)
                    .flex_shrink_0(),
            );
        }
        if let Some(icon_path) = opt.icon {
            left = left.child(
                svg()
                    .path(icon_path)
                    .size(spx(12.5))
                    .flex_shrink_0()
                    .text_color(leading_fg),
            );
        }
        left = left.child(
            div()
                .text_size(spx(12.0))
                .when(has_desc || is_selected, |d| {
                    d.font_weight(FontWeight::MEDIUM)
                })
                .text_color(fg)
                .truncate()
                .child(opt.label),
        );

        let mut header_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(spx(8.0))
            .w_full()
            .child(left);
        if is_selected {
            header_row = header_row.child(
                svg()
                    .path("icons/check.svg")
                    .size(spx(12.0))
                    .flex_shrink_0()
                    .text_color(accent()),
            );
        }

        let mut row = div()
            .id(ElementId::Name(opt_id))
            .flex()
            .flex_col()
            .w_full()
            .gap(px(2.0))
            .px(spx(if has_desc { 9.0 } else { 8.0 }))
            .py(spx(if has_desc { 6.5 } else { 5.5 }))
            .rounded(spx(metrics::RADIUS))
            .when(is_selected, |d| d.bg(bg_active_pill()))
            .when(!is_disabled, |d| {
                d.cursor_pointer().hover(|s| s.bg(bg_hover()))
            })
            .when(is_disabled, |d| d.opacity(0.5))
            .child(header_row);

        if let Some(desc) = opt.description {
            row = row.child(
                div()
                    .text_size(spx(10.5))
                    .line_height(spx(14.5))
                    .text_color(text_secondary())
                    .child(desc),
            );
        }

        if !is_disabled {
            let close_id = dropdown_id.clone();
            let handler = opt.on_select;
            row = row.on_click(move |ev, window, cx| {
                close_dropdown_if_matches(&close_id);
                if let Some(ref cb) = handler {
                    cb(ev, window, cx);
                }
                window.refresh();
            });
        }

        row
    }

    fn build_menu(
        self,
        trigger_bounds: Bounds<Pixels>,
        viewport: gpui::Size<Pixels>,
    ) -> impl IntoElement {
        let id = self.id;
        let menu_id = SharedString::from(format!("{id}::menu"));
        let scroll_id = SharedString::from(format!("{id}::scroll"));
        let clamped_w = self
            .menu_width
            .min((f32::from(viewport.width) - 16.0).max(120.0));
        let clamped_max_h = self
            .menu_max_height
            .min((f32::from(viewport.height) - 48.0).max(80.0));

        let mut list = ScrollContainer::vertical(scroll_id)
            .w_full()
            .max_h(px(clamped_max_h))
            .content(|d| d.gap(px(2.0)));

        for (idx, opt) in self.options.into_iter().enumerate() {
            list = list.child(Self::render_option(&id, idx, opt));
        }

        let dismiss_id = id.clone();
        let dismiss_layer = canvas(
            |bounds, _, _| bounds,
            move |menu_bounds, _, window, _| {
                let mouse_id = dismiss_id.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !is_dropdown_open(&mouse_id) {
                        return;
                    }
                    if menu_bounds.contains(&ev.position) {
                        return;
                    }
                    close_dropdown_if_matches(&mouse_id);
                    if ev.button == MouseButton::Left && trigger_bounds.contains(&ev.position) {
                        cx.stop_propagation();
                    }
                    window.refresh();
                });

                let key_id = dismiss_id.clone();
                window.on_key_event(move |ev: &KeyDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !is_dropdown_open(&key_id) {
                        return;
                    }
                    if ev.keystroke.key == "escape" {
                        close_dropdown_if_matches(&key_id);
                        cx.stop_propagation();
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        let mut card = div()
            .id(ElementId::Name(menu_id))
            .relative()
            .flex()
            .flex_col()
            .w(px(clamped_w))
            .p(spx(5.0))
            .gap(px(2.0))
            .rounded(spx(metrics::PANEL_RADIUS))
            .bg(bg_primary())
            .border_1()
            .border_color(border_color())
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(dismiss_layer);

        if let Some(title) = self.menu_title {
            card = card.child(
                div()
                    .px(spx(8.0))
                    .py(spx(4.0))
                    .mb(px(2.0))
                    .border_b_1()
                    .border_color(border_subtle())
                    .text_size(spx(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text_secondary())
                    .child(title),
            );
        }

        card = card.child(list);

        let (target_corner, menu_corner, offset) = self.placement.anchor_spec();
        let anchor_el =
            if trigger_bounds.size.width > px(0.0) && trigger_bounds.size.height > px(0.0) {
                anchored()
                    .attach(trigger_bounds, target_corner)
                    .anchor(menu_corner)
                    .offset(offset)
                    .snap_to_window_with_margin(px(MENU_VIEWPORT_MARGIN))
                    .child(card)
            } else {
                anchored()
                    .anchor(menu_corner)
                    .snap_to_window_with_margin(px(MENU_VIEWPORT_MARGIN))
                    .child(card)
            };

        deferred(anchor_el).with_priority(DROPDOWN_DEFERRED_PRIORITY)
    }
}

impl RenderOnce for Dropdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bounds_state_id = ElementId::Name(SharedString::from(format!("{}::bounds", self.id)));
        let bounds_cell = window
            .use_keyed_state(bounds_state_id, cx, |_, _| {
                Rc::new(Cell::new(Bounds::default()))
            })
            .read(cx)
            .clone();

        let is_open = is_dropdown_open(&self.id);
        let trigger_bounds = bounds_cell.get();
        let trigger = self.build_trigger(is_open, bounds_cell);

        let viewport = window.viewport_size();
        let menu = is_open.then(|| self.build_menu(trigger_bounds, viewport));

        div().relative().child(trigger).children(menu)
    }
}
