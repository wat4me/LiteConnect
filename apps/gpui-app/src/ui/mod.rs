#![allow(dead_code, unused_imports)]

mod badge;
mod button;
mod dock;
mod input;
mod menu;
pub(crate) mod metrics;
mod modal;
mod split;
mod toast;
mod tooltip;

pub use badge::{badge_pill, divider_h, empty_state, form_field, section_card, text_input_display};
pub use button::{
    Button, ButtonVariant, IconButton, IconSize, SegmentedOption, icon_btn, icon_btn_tip, pill_btn,
    segmented_control,
};
pub use dock::{
    ConnDragState, ToolContextMenu, ToolDragState, ToolPlacement, WorkspaceDockLayout,
    WorkspaceEdge, WorkspaceTool,
};
pub use input::{TextInput, TextInputEvent};
pub use menu::{context_menu, menu_backdrop, menu_container, menu_divider, menu_header, menu_item};
pub use modal::{modal_backdrop, modal_card, modal_footer, modal_surface};
pub use split::{
    ResizeDrag, SplitDropTarget, SplitMode, SplitSide, TabSplitDrag, compute_split_ratio,
    render_split_drop_overlay, render_tab_drag_pill, resolve_split_drop_target,
};
pub use toast::{ToastItem, ToastTone, infer_toast_tone, render_toast_stack};
pub use tooltip::make_tooltip;

#[derive(Clone)]
struct ScrollbarDrag {
    key: String,
    grab_offset: f32,
}

thread_local! {
    static ACTIVE_SCROLL_DRAG: std::cell::RefCell<Option<ScrollbarDrag>> =
        const { std::cell::RefCell::new(None) };
}

fn clear_drag_if_matches(key: &str) {
    ACTIVE_SCROLL_DRAG.with(|slot| {
        if slot.borrow().as_ref().is_some_and(|d| d.key == key) {
            *slot.borrow_mut() = None;
        }
    });
}

fn is_dragging_key(key: &str) -> bool {
    ACTIVE_SCROLL_DRAG.with(|slot| slot.borrow().as_ref().is_some_and(|d| d.key == key))
}

struct ScrollbarMetrics {
    track_top: f32,
    thumb_h: f32,
    scrollable_track: f32,
    thumb_y: f32,
}

fn scrollbar_geometry(
    bounds: gpui::Bounds<gpui::Pixels>,
    thumb_fraction: f32,
    position_ratio: f32,
) -> ScrollbarMetrics {
    let track_top = f32::from(bounds.top()) + 4.0;
    let track_h = (f32::from(bounds.size.height) - 8.0).max(1.0);
    let min_thumb = 28.0_f32.min(track_h);
    let thumb_h = (thumb_fraction * track_h).clamp(min_thumb, track_h);
    let scrollable_track = (track_h - thumb_h).max(1.0);
    let thumb_y = track_top + position_ratio.clamp(0.0, 1.0) * scrollable_track;
    ScrollbarMetrics {
        track_top,
        thumb_h,
        scrollable_track,
        thumb_y,
    }
}

fn bind_scrollbar_drag(
    key: String,
    bounds: gpui::Bounds<gpui::Pixels>,
    metrics: &ScrollbarMetrics,
    on_ratio: impl Fn(f32, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
    window: &mut gpui::Window,
) {
    use gpui::{DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};

    let ScrollbarMetrics {
        track_top,
        thumb_h,
        scrollable_track,
        thumb_y,
    } = *metrics;

    let down_key = key.clone();
    let down_cb = on_ratio.clone();
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture
            || ev.button != MouseButton::Left
            || !bounds.contains(&ev.position)
        {
            return;
        }
        let click_y = f32::from(ev.position.y);
        let grab_offset = if click_y >= thumb_y && click_y <= thumb_y + thumb_h {
            click_y - thumb_y
        } else {
            let centered = thumb_h * 0.5;
            let ratio = ((click_y - centered - track_top) / scrollable_track).clamp(0.0, 1.0);
            down_cb(ratio, window, cx);
            centered
        };
        ACTIVE_SCROLL_DRAG.with(|slot| {
            *slot.borrow_mut() = Some(ScrollbarDrag {
                key: down_key.clone(),
                grab_offset,
            });
        });
        cx.stop_propagation();
        window.refresh();
    });

    let move_key = key.clone();
    let move_cb = on_ratio;
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let grab_offset = ACTIVE_SCROLL_DRAG.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|d| d.key == move_key)
                .map(|d| d.grab_offset)
        });
        let Some(grab_offset) = grab_offset else {
            return;
        };
        if !ev.dragging() {
            clear_drag_if_matches(&move_key);
            window.refresh();
            return;
        }
        let ratio =
            ((f32::from(ev.position.y) - grab_offset - track_top) / scrollable_track).clamp(0.0, 1.0);
        move_cb(ratio, window, cx);
        cx.stop_propagation();
        window.refresh();
    });

    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
            return;
        }
        if is_dragging_key(&key) {
            clear_drag_if_matches(&key);
            cx.stop_propagation();
            window.refresh();
        }
    });
}

fn paint_scrollbar_thumb(
    bounds: gpui::Bounds<gpui::Pixels>,
    thumb_y: f32,
    thumb_h: f32,
    dragging: bool,
    window: &mut gpui::Window,
) {
    use gpui::{Bounds, Hsla, Point, fill, px, size};

    let thumb_bounds = Bounds::new(
        Point::new(bounds.right() - px(9.0), px(thumb_y)),
        size(px(6.0), px(thumb_h)),
    );
    let color: Hsla = crate::theme::text_secondary().into();
    let alpha = if dragging { 0.60 } else { 0.35 };
    window.paint_quad(fill(thumb_bounds, color.alpha(alpha)).corner_radii(px(3.0)));
}

/// Lightweight interactive vertical scrollbar overlay driven directly by `ScrollHandle`.
/// Supports click-to-jump and smooth thumb dragging without triggering extra view re-renders.
pub fn vertical_scrollbar(id: &'static str, handle: gpui::ScrollHandle) -> impl gpui::IntoElement {
    use gpui::{Point, Styled, canvas, div, prelude::*, px};

    let paint_handle = handle;
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(12.0))
        .cursor_default()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let max_y = f32::from(paint_handle.max_offset().y);
                    if max_y <= 1.0 {
                        clear_drag_if_matches(id);
                        return;
                    }
                    let viewport_h = f32::from(paint_handle.bounds().size.height).max(1.0);
                    let content_h = viewport_h + max_y;
                    let scroll_y = (-f32::from(paint_handle.offset().y)).clamp(0.0, max_y);
                    let metrics =
                        scrollbar_geometry(bounds, viewport_h / content_h, scroll_y / max_y);

                    paint_scrollbar_thumb(
                        bounds,
                        metrics.thumb_y,
                        metrics.thumb_h,
                        is_dragging_key(id),
                        window,
                    );

                    let cb_handle = paint_handle.clone();
                    bind_scrollbar_drag(
                        id.to_owned(),
                        bounds,
                        &metrics,
                        move |ratio, _, _| {
                            cb_handle.set_offset(Point::new(px(0.0), px(-(ratio * max_y))));
                        },
                        window,
                    );
                },
            )
            .size_full(),
        )
}

/// Interactive vertical scrollbar overlay for the SSH terminal scrollback buffer.
/// `scroll_offset == 0` corresponds to the bottom of the buffer.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn terminal_scrollbar(
    id: String,
    scroll_offset: usize,
    max_scrollback: usize,
    visible_rows: usize,
    on_scroll: impl Fn(usize, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> impl gpui::IntoElement {
    use gpui::{Styled, canvas, div, prelude::*, px};

    let elem_id = gpui::SharedString::from(id.clone());
    div()
        .id(elem_id)
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(12.0))
        .cursor_default()
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    if max_scrollback == 0 {
                        clear_drag_if_matches(&id);
                        return;
                    }
                    let visible = visible_rows.max(1);
                    let total_lines = visible + max_scrollback;
                    let clamped_offset = scroll_offset.min(max_scrollback);
                    let top_ratio = 1.0 - (clamped_offset as f32 / max_scrollback as f32);
                    let metrics = scrollbar_geometry(
                        bounds,
                        visible as f32 / total_lines as f32,
                        top_ratio,
                    );

                    paint_scrollbar_thumb(
                        bounds,
                        metrics.thumb_y,
                        metrics.thumb_h,
                        is_dragging_key(&id),
                        window,
                    );

                    let cb = on_scroll.clone();
                    bind_scrollbar_drag(
                        id.clone(),
                        bounds,
                        &metrics,
                        move |ratio, window, cx| {
                            let new_offset =
                                ((1.0 - ratio) * max_scrollback as f32).round() as usize;
                            cb(new_offset.min(max_scrollback), window, cx);
                        },
                        window,
                    );
                },
            )
            .size_full(),
        )
}
