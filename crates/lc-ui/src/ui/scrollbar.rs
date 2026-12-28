use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Div, ElementId, HitboxBehavior, Hsla,
    IntoElement, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, RenderOnce, ScrollHandle, SharedString, Stateful, Styled, UniformListScrollHandle,
    Window, canvas, div, fill, prelude::*, px, size,
};

/// Thickness (hit-area extent perpendicular to the scroll axis) of overlay scrollbars in pixels.
pub const SCROLLBAR_THICKNESS: f32 = 12.0;

const TRACK_PADDING: f32 = 4.0;
const MIN_THUMB_LEN: f32 = 28.0;
const THUMB_WIDTH_IDLE: f32 = 4.5;
const THUMB_WIDTH_DRAGGING: f32 = 5.5;
const THUMB_EDGE_INSET: f32 = 1.5;
const THUMB_ALPHA_IDLE: f32 = 0.35;
const THUMB_ALPHA_DRAGGING: f32 = 0.60;
const PX_OVERFLOW_THRESHOLD: f32 = 1.0;

#[derive(Clone)]
struct ScrollbarDrag {
    key: SharedString,
    grab_offset: f32,
}

thread_local! {
    static ACTIVE_SCROLL_DRAG: RefCell<Option<ScrollbarDrag>> = const { RefCell::new(None) };
}

fn clear_drag_if_matches(key: &str) {
    ACTIVE_SCROLL_DRAG.with(|slot| {
        if slot.borrow().as_ref().is_some_and(|d| d.key.as_ref() == key) {
            *slot.borrow_mut() = None;
        }
    });
}

fn is_dragging_key(key: &str) -> bool {
    ACTIVE_SCROLL_DRAG.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|d| d.key.as_ref() == key)
    })
}

fn active_grab_offset(key: &str) -> Option<f32> {
    ACTIVE_SCROLL_DRAG.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|d| d.key.as_ref() == key)
            .map(|d| d.grab_offset)
    })
}

fn set_active_drag(key: SharedString, grab_offset: f32) {
    ACTIVE_SCROLL_DRAG.with(|slot| {
        *slot.borrow_mut() = Some(ScrollbarDrag { key, grab_offset });
    });
}

/// Direction of a single scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarAxis {
    Vertical,
    Horizontal,
}

/// Which axes a [`ScrollContainer`] scrolls and displays scrollbars on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollAxes {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

impl ScrollAxes {
    pub const fn has_vertical(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }

    pub const fn has_horizontal(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }
}

/// Snapshot of scroll extent & position along one axis.
///
/// Serves as the single source of truth for whether a scrollbar should be shown
/// (`is_scrollable`) and where its thumb should be placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollMetrics {
    /// Visible viewport extent along the scroll axis (px or logical lines).
    pub viewport: f32,
    /// Maximum scrollable offset along the scroll axis (`>= 0.0`).
    pub max_offset: f32,
    /// Current scroll position in `0.0..=max_offset` (0 = top/left).
    pub offset: f32,
    /// Minimum `max_offset` required before showing the scrollbar.
    pub min_overflow: f32,
}

impl ScrollMetrics {
    /// Measure a `gpui::ScrollHandle` along `axis`.
    pub fn from_scroll_handle(handle: &ScrollHandle, axis: ScrollbarAxis) -> Self {
        let (max_offset, viewport, raw_offset) = match axis {
            ScrollbarAxis::Vertical => (
                f32::from(handle.max_offset().y),
                f32::from(handle.bounds().size.height),
                -f32::from(handle.offset().y),
            ),
            ScrollbarAxis::Horizontal => (
                f32::from(handle.max_offset().x),
                f32::from(handle.bounds().size.width),
                -f32::from(handle.offset().x),
            ),
        };
        let max_offset = max_offset.max(0.0);
        Self {
            viewport: viewport.max(1.0),
            max_offset,
            offset: raw_offset.clamp(0.0, max_offset),
            min_overflow: PX_OVERFLOW_THRESHOLD,
        }
    }

    /// Measure a `gpui::ListState` (vertical-only).
    pub fn from_list_state(state: &ListState) -> Self {
        let max_offset = f32::from(state.max_offset_for_scrollbar().y).max(0.0);
        let viewport = f32::from(state.viewport_bounds().size.height).max(1.0);
        let offset = (-f32::from(state.scroll_px_offset_for_scrollbar().y)).clamp(0.0, max_offset);
        Self {
            viewport,
            max_offset,
            offset,
            min_overflow: PX_OVERFLOW_THRESHOLD,
        }
    }

    /// Measure a line-based terminal scrollback buffer where `scroll_offset == 0` is the bottom.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_scrollback(scroll_offset: usize, max_scrollback: usize, visible_rows: usize) -> Self {
        let visible = visible_rows.max(1) as f32;
        let max_offset = max_scrollback as f32;
        let clamped = scroll_offset.min(max_scrollback) as f32;
        Self {
            viewport: visible,
            max_offset,
            offset: (max_offset - clamped).max(0.0),
            min_overflow: 0.0,
        }
    }

    /// Returns `true` when content overflows enough to display a scrollbar.
    pub fn is_scrollable(self) -> bool {
        self.max_offset > self.min_overflow
    }

    /// Total content extent (`viewport + max_offset`).
    pub fn content_extent(self) -> f32 {
        (self.viewport + self.max_offset).max(1.0)
    }

    /// Fraction of the track covered by the thumb (`viewport / content`).
    pub fn thumb_fraction(self) -> f32 {
        (self.viewport / self.content_extent()).clamp(0.0, 1.0)
    }

    /// Normalized scroll progress in `0.0..=1.0`.
    pub fn position_ratio(self) -> f32 {
        if self.max_offset <= 0.0 {
            0.0
        } else {
            (self.offset / self.max_offset).clamp(0.0, 1.0)
        }
    }
}

type RatioCallback = Rc<dyn Fn(f32, &mut Window, &mut App) + 'static>;

/// Backing state that drives a [`Scrollbar`] or [`ScrollContainer`].
#[derive(Clone)]
pub enum ScrollbarSource {
    /// Standard GPUI `ScrollHandle` (also covers `UniformListScrollHandle`).
    ScrollHandle(ScrollHandle),
    /// Variable-height virtualized `gpui::ListState` (vertical axis).
    ListState(ListState),
    /// Custom scroll source (e.g. terminal scrollback buffer).
    Custom {
        metrics: ScrollMetrics,
        on_ratio: RatioCallback,
    },
}

impl fmt::Debug for ScrollbarSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ScrollHandle(_) => f.write_str("ScrollbarSource::ScrollHandle(..)"),
            Self::ListState(_) => f.write_str("ScrollbarSource::ListState(..)"),
            Self::Custom { metrics, .. } => f
                .debug_struct("ScrollbarSource::Custom")
                .field("metrics", metrics)
                .finish_non_exhaustive(),
        }
    }
}

impl From<ScrollHandle> for ScrollbarSource {
    fn from(handle: ScrollHandle) -> Self {
        Self::ScrollHandle(handle)
    }
}

impl From<&ScrollHandle> for ScrollbarSource {
    fn from(handle: &ScrollHandle) -> Self {
        Self::ScrollHandle(handle.clone())
    }
}

impl From<&UniformListScrollHandle> for ScrollbarSource {
    fn from(handle: &UniformListScrollHandle) -> Self {
        Self::ScrollHandle(handle.0.borrow().base_handle.clone())
    }
}

impl From<UniformListScrollHandle> for ScrollbarSource {
    fn from(handle: UniformListScrollHandle) -> Self {
        Self::from(&handle)
    }
}

impl From<ListState> for ScrollbarSource {
    fn from(state: ListState) -> Self {
        Self::ListState(state)
    }
}

impl From<&ListState> for ScrollbarSource {
    fn from(state: &ListState) -> Self {
        Self::ListState(state.clone())
    }
}

impl ScrollbarSource {
    /// Create a custom scroll source from explicit metrics and a ratio callback (`0.0..=1.0`).
    pub fn custom(
        metrics: ScrollMetrics,
        on_ratio: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self::Custom {
            metrics,
            on_ratio: Rc::new(on_ratio),
        }
    }

    /// Measure current overflow/position along `axis`.
    pub fn metrics(&self, axis: ScrollbarAxis) -> ScrollMetrics {
        match self {
            Self::ScrollHandle(handle) => ScrollMetrics::from_scroll_handle(handle, axis),
            Self::ListState(state) => match axis {
                ScrollbarAxis::Vertical => ScrollMetrics::from_list_state(state),
                ScrollbarAxis::Horizontal => ScrollMetrics {
                    viewport: 1.0,
                    max_offset: 0.0,
                    offset: 0.0,
                    min_overflow: PX_OVERFLOW_THRESHOLD,
                },
            },
            Self::Custom { metrics, .. } => *metrics,
        }
    }

    /// Returns `true` if this source currently overflows along `axis`.
    pub fn is_scrollable(&self, axis: ScrollbarAxis) -> bool {
        self.metrics(axis).is_scrollable()
    }

    fn on_drag_start(&self) {
        if let Self::ListState(state) = self {
            state.scrollbar_drag_started();
        }
    }

    fn on_drag_end(&self) {
        if let Self::ListState(state) = self {
            state.scrollbar_drag_ended();
        }
    }

    fn set_ratio(
        &self,
        axis: ScrollbarAxis,
        ratio: f32,
        max_offset: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let clamped = ratio.clamp(0.0, 1.0);
        match self {
            Self::ScrollHandle(handle) => {
                let current = handle.offset();
                let next = match axis {
                    ScrollbarAxis::Vertical => Point::new(current.x, px(-(clamped * max_offset))),
                    ScrollbarAxis::Horizontal => Point::new(px(-(clamped * max_offset)), current.y),
                };
                handle.set_offset(next);
            }
            Self::ListState(state) => {
                if axis == ScrollbarAxis::Vertical {
                    state.set_offset_from_scrollbar(Point::new(px(0.0), px(-(clamped * max_offset))));
                }
            }
            Self::Custom { on_ratio, .. } => {
                on_ratio(clamped, window, cx);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ThumbGeometry {
    track_start: f32,
    thumb_len: f32,
    scrollable_track: f32,
    thumb_start: f32,
}

impl ThumbGeometry {
    fn compute(
        track_origin: f32,
        track_extent: f32,
        thumb_fraction: f32,
        position_ratio: f32,
    ) -> Self {
        let track_start = track_origin + TRACK_PADDING;
        let track_len = (track_extent - TRACK_PADDING * 2.0).max(1.0);
        let min_thumb = MIN_THUMB_LEN.min(track_len);
        let thumb_len = (thumb_fraction * track_len).clamp(min_thumb, track_len);
        let scrollable_track = (track_len - thumb_len).max(1.0);
        let thumb_start = track_start + position_ratio.clamp(0.0, 1.0) * scrollable_track;
        Self {
            track_start,
            thumb_len,
            scrollable_track,
            thumb_start,
        }
    }

    fn from_bounds(
        bounds: Bounds<Pixels>,
        axis: ScrollbarAxis,
        thumb_fraction: f32,
        position_ratio: f32,
    ) -> Self {
        let (origin, extent) = match axis {
            ScrollbarAxis::Vertical => (f32::from(bounds.top()), f32::from(bounds.size.height)),
            ScrollbarAxis::Horizontal => (f32::from(bounds.left()), f32::from(bounds.size.width)),
        };
        Self::compute(origin, extent, thumb_fraction, position_ratio)
    }

    fn ratio_for_drag(self, pointer_coord: f32, grab_offset: f32) -> f32 {
        ((pointer_coord - grab_offset - self.track_start) / self.scrollable_track).clamp(0.0, 1.0)
    }

    fn hit_test_thumb(self, pointer_coord: f32) -> bool {
        pointer_coord >= self.thumb_start && pointer_coord <= self.thumb_start + self.thumb_len
    }
}

fn axis_coord(point: Point<Pixels>, axis: ScrollbarAxis) -> f32 {
    match axis {
        ScrollbarAxis::Vertical => f32::from(point.y),
        ScrollbarAxis::Horizontal => f32::from(point.x),
    }
}

fn paint_scrollbar_thumb(
    bounds: Bounds<Pixels>,
    axis: ScrollbarAxis,
    geom: ThumbGeometry,
    dragging: bool,
    window: &mut Window,
) {
    let thickness = if dragging {
        THUMB_WIDTH_DRAGGING
    } else {
        THUMB_WIDTH_IDLE
    };
    let thumb_bounds = match axis {
        ScrollbarAxis::Vertical => Bounds::new(
            Point::new(
                bounds.right() - px(thickness + THUMB_EDGE_INSET),
                px(geom.thumb_start),
            ),
            size(px(thickness), px(geom.thumb_len)),
        ),
        ScrollbarAxis::Horizontal => Bounds::new(
            Point::new(
                px(geom.thumb_start),
                bounds.bottom() - px(thickness + THUMB_EDGE_INSET),
            ),
            size(px(geom.thumb_len), px(thickness)),
        ),
    };
    let color: Hsla = crate::theme::text_secondary().into();
    let alpha = if dragging {
        THUMB_ALPHA_DRAGGING
    } else {
        THUMB_ALPHA_IDLE
    };
    window.paint_quad(fill(thumb_bounds, color.alpha(alpha)).corner_radii(px(thickness * 0.5)));
}

fn bind_scrollbar_drag(
    key: SharedString,
    bounds: Bounds<Pixels>,
    axis: ScrollbarAxis,
    geom: ThumbGeometry,
    max_offset: f32,
    source: ScrollbarSource,
    window: &mut Window,
) {
    let down_key = key.clone();
    let down_source = source.clone();
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture
            || ev.button != MouseButton::Left
            || !bounds.contains(&ev.position)
        {
            return;
        }
        down_source.on_drag_start();
        let click = axis_coord(ev.position, axis);
        let grab_offset = if geom.hit_test_thumb(click) {
            click - geom.thumb_start
        } else {
            let centered = geom.thumb_len * 0.5;
            let ratio = geom.ratio_for_drag(click, centered);
            down_source.set_ratio(axis, ratio, max_offset, window, cx);
            centered
        };
        set_active_drag(down_key.clone(), grab_offset);
        cx.stop_propagation();
        window.refresh();
    });

    let move_key = key.clone();
    let move_source = source.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let Some(grab_offset) = active_grab_offset(&move_key) else {
            return;
        };
        if !ev.dragging() {
            clear_drag_if_matches(&move_key);
            move_source.on_drag_end();
            window.refresh();
            return;
        }
        let ratio = geom.ratio_for_drag(axis_coord(ev.position, axis), grab_offset);
        move_source.set_ratio(axis, ratio, max_offset, window, cx);
        cx.stop_propagation();
        window.refresh();
    });

    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
            return;
        }
        if is_dragging_key(&key) {
            clear_drag_if_matches(&key);
            source.on_drag_end();
            cx.stop_propagation();
            window.refresh();
        }
    });
}

/// Interactive overlay scrollbar that automatically hides when its [`ScrollbarSource`]
/// does not overflow.
///
/// Works uniformly across `ScrollHandle`, `UniformListScrollHandle`, `ListState`,
/// and custom line-based sources (such as terminal scrollback).
#[derive(Debug)]
pub struct Scrollbar {
    id: ElementId,
    drag_key: SharedString,
    axis: ScrollbarAxis,
    source: ScrollbarSource,
    corner_inset: bool,
}

impl Scrollbar {
    /// Create a vertical overlay scrollbar driven by `source`.
    pub fn vertical(id: impl Into<SharedString>, source: impl Into<ScrollbarSource>) -> Self {
        let key: SharedString = id.into();
        Self {
            id: ElementId::Name(key.clone()),
            drag_key: key,
            axis: ScrollbarAxis::Vertical,
            source: source.into(),
            corner_inset: false,
        }
    }

    /// Create a horizontal overlay scrollbar driven by `source`.
    ///
    /// Defaults to `corner_inset(true)` so it does not collide with a vertical scrollbar
    /// in the bottom-right corner.
    pub fn horizontal(id: impl Into<SharedString>, source: impl Into<ScrollbarSource>) -> Self {
        let key: SharedString = id.into();
        Self {
            id: ElementId::Name(key.clone()),
            drag_key: key,
            axis: ScrollbarAxis::Horizontal,
            source: source.into(),
            corner_inset: true,
        }
    }

    /// Create a vertical overlay scrollbar for a terminal scrollback buffer
    /// where `scroll_offset == 0` corresponds to the bottom.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn terminal(
        id: impl Into<SharedString>,
        scroll_offset: usize,
        max_scrollback: usize,
        visible_rows: usize,
        on_scroll: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let metrics = ScrollMetrics::from_scrollback(scroll_offset, max_scrollback, visible_rows);
        let source = ScrollbarSource::custom(metrics, move |ratio, window, cx| {
            let new_offset = ((1.0 - ratio) * max_scrollback as f32).round() as usize;
            on_scroll(new_offset.min(max_scrollback), window, cx);
        });
        Self::vertical(id, source)
    }

    /// Reserve [`SCROLLBAR_THICKNESS`] at the trailing corner so perpendicular scrollbars
    /// do not overlap.
    pub fn corner_inset(mut self, inset: bool) -> Self {
        self.corner_inset = inset;
        self
    }
}

impl IntoElement for Scrollbar {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        let axis = self.axis;
        let drag_key = self.drag_key;
        let source = self.source;

        let track = match axis {
            ScrollbarAxis::Vertical => div()
                .id(self.id)
                .absolute()
                .top_0()
                .right_0()
                .w(px(SCROLLBAR_THICKNESS))
                .when(self.corner_inset, |d| d.bottom(px(SCROLLBAR_THICKNESS)))
                .when(!self.corner_inset, Styled::bottom_0),
            ScrollbarAxis::Horizontal => div()
                .id(self.id)
                .absolute()
                .left_0()
                .bottom_0()
                .h(px(SCROLLBAR_THICKNESS))
                .when(self.corner_inset, |d| d.right(px(SCROLLBAR_THICKNESS)))
                .when(!self.corner_inset, Styled::right_0),
        };

        track.child(
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |bounds, hitbox, window, _| {
                    let metrics = source.metrics(axis);
                    if !metrics.is_scrollable() {
                        clear_drag_if_matches(&drag_key);
                        return;
                    }

                    window.set_cursor_style(CursorStyle::Arrow, &hitbox);

                    let geom = ThumbGeometry::from_bounds(
                        bounds,
                        axis,
                        metrics.thumb_fraction(),
                        metrics.position_ratio(),
                    );
                    paint_scrollbar_thumb(
                        bounds,
                        axis,
                        geom,
                        is_dragging_key(&drag_key),
                        window,
                    );
                    bind_scrollbar_drag(
                        drag_key.clone(),
                        bounds,
                        axis,
                        geom,
                        metrics.max_offset,
                        source.clone(),
                        window,
                    );
                },
            )
            .size_full(),
        )
    }
}

enum ScrollContainerMode {
    /// Owns an internal scrollable `Stateful<Div>` whose `ScrollHandle` is either supplied
    /// via [`ScrollContainer::track_scroll`] or auto-persisted per window via `use_keyed_state`.
    Owned {
        handle: Option<ScrollHandle>,
        inner_style: Option<Box<dyn FnOnce(Stateful<Div>) -> Stateful<Div>>>,
        children: Vec<AnyElement>,
    },
    /// Wraps an already-scrollable child element (such as `uniform_list`, `list`, or a
    /// custom `Stateful<Div>`) driven by an external [`ScrollbarSource`].
    Wrapped {
        source: ScrollbarSource,
        content: AnyElement,
    },
}

/// Public scrollable viewport container that automatically judges overflow and renders
/// interactive overlay scrollbars only when needed.
///
/// Supports two usage patterns:
/// 1. **Managed container** (`ScrollContainer::vertical("id")`, `horizontal`, `both`):
///    automatically creates and persists a window-scoped `ScrollHandle` (or accepts an
///    external one via `.track_scroll(&handle)`), configures `overflow_*_scroll`, and
///    overlays scrollbars on demand.
/// 2. **Wrapper for virtual lists or custom scrollers** (`ScrollContainer::wrap("id", source, el)`):
///    wraps `uniform_list`, `list`, or a pre-built scrollable `div` and attaches matching
///    overlay scrollbars and optional floating overlays.
#[derive(IntoElement)]
pub struct ScrollContainer {
    id: SharedString,
    axes: ScrollAxes,
    outer: Div,
    mode: ScrollContainerMode,
    overlays: Vec<AnyElement>,
}

impl fmt::Debug for ScrollContainer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrollContainer")
            .field("id", &self.id)
            .field("axes", &self.axes)
            .finish_non_exhaustive()
    }
}

impl ScrollContainer {
    fn owned(id: impl Into<SharedString>, axes: ScrollAxes) -> Self {
        Self {
            id: id.into(),
            axes,
            outer: div().relative().flex().flex_col(),
            mode: ScrollContainerMode::Owned {
                handle: None,
                inner_style: None,
                children: Vec::new(),
            },
            overlays: Vec::new(),
        }
    }

    /// Create a vertically scrollable container with an automatic overlay scrollbar.
    pub fn vertical(id: impl Into<SharedString>) -> Self {
        Self::owned(id, ScrollAxes::Vertical)
    }

    /// Create a horizontally scrollable container with an automatic overlay scrollbar.
    pub fn horizontal(id: impl Into<SharedString>) -> Self {
        Self::owned(id, ScrollAxes::Horizontal)
    }

    /// Create a bidirectionally scrollable container with automatic overlay scrollbars.
    pub fn both(id: impl Into<SharedString>) -> Self {
        Self::owned(id, ScrollAxes::Both)
    }

    /// Wrap an existing scrollable element (`uniform_list`, `list`, or a custom `Stateful<Div>`)
    /// with automatic overlay scrollbar(s) driven by `source`.
    ///
    /// Defaults to [`ScrollAxes::Vertical`]; call [`.axes(ScrollAxes::Both)`](Self::axes)
    /// when both vertical and horizontal scrollbars are needed.
    pub fn wrap(
        id: impl Into<SharedString>,
        source: impl Into<ScrollbarSource>,
        content: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            axes: ScrollAxes::Vertical,
            outer: div().relative().flex().flex_col(),
            mode: ScrollContainerMode::Wrapped {
                source: source.into(),
                content: content.into_any_element(),
            },
            overlays: Vec::new(),
        }
    }

    /// Configure which scroll axes are enabled.
    pub fn axes(mut self, axes: ScrollAxes) -> Self {
        self.axes = axes;
        self
    }

    /// Bind an explicit external `ScrollHandle` (useful when the caller needs programmatic
    /// scrolling such as `scroll_to_item` or scroll-offset resets).
    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        if let ScrollContainerMode::Owned {
            handle: slot, ..
        } = &mut self.mode
        {
            *slot = Some(handle.clone());
        }
        self
    }

    /// Customize the outer `.relative()` viewport container (sizing, borders, background, etc.).
    pub fn outer(mut self, f: impl FnOnce(Div) -> Div) -> Self {
        self.outer = f(self.outer);
        self
    }

    /// Customize the inner scrollable content `div` (padding, gap, alignment, drop handlers, etc.).
    ///
    /// Has no effect in [`ScrollContainer::wrap`] mode.
    pub fn content(mut self, f: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static) -> Self {
        if let ScrollContainerMode::Owned { inner_style, .. } = &mut self.mode {
            let prev = inner_style.take();
            *inner_style = Some(Box::new(move |d| {
                let d = match prev {
                    Some(prev_fn) => prev_fn(d),
                    None => d,
                };
                f(d)
            }));
        }
        self
    }

    /// Append a floating overlay sibling inside the `.relative()` wrapper (e.g. a
    /// scroll-to-bottom button or floating status indicator).
    pub fn overlay(mut self, element: impl IntoElement) -> Self {
        self.overlays.push(element.into_any_element());
        self
    }

    /// Conditionally append a floating overlay sibling.
    pub fn when_overlay(mut self, element: Option<impl IntoElement>) -> Self {
        if let Some(el) = element {
            self.overlays.push(el.into_any_element());
        }
        self
    }

    // -- Common viewport sizing helpers applied to the outer container --

    pub fn flex_1(mut self) -> Self {
        self.outer = self.outer.flex_1();
        self
    }

    pub fn min_h_0(mut self) -> Self {
        self.outer = self.outer.min_h_0();
        self
    }

    pub fn min_w_0(mut self) -> Self {
        self.outer = self.outer.min_w_0();
        self
    }

    pub fn w_full(mut self) -> Self {
        self.outer = self.outer.w_full();
        self
    }

    pub fn h_full(mut self) -> Self {
        self.outer = self.outer.h_full();
        self
    }

    pub fn size_full(mut self) -> Self {
        self.outer = self.outer.size_full();
        self
    }

    pub fn max_h(mut self, height: impl Into<gpui::Length>) -> Self {
        let len: gpui::Length = height.into();
        self.outer = self.outer.max_h(len);
        self
    }

    pub fn max_w(mut self, width: impl Into<gpui::Length>) -> Self {
        let len: gpui::Length = width.into();
        self.outer = self.outer.max_w(len);
        self
    }
}

impl ParentElement for ScrollContainer {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if let ScrollContainerMode::Owned { children, .. } = &mut self.mode {
            children.extend(elements);
        }
    }
}

impl RenderOnce for ScrollContainer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let base_id = self.id;
        let axes = self.axes;

        let (content_el, source) = match self.mode {
            ScrollContainerMode::Owned {
                handle,
                inner_style,
                children,
            } => {
                let resolved_handle = match handle {
                    Some(h) => h,
                    None => {
                        let state_id =
                            ElementId::Name(SharedString::from(format!("{base_id}::handle")));
                        window
                            .use_keyed_state(state_id, cx, |_, _| ScrollHandle::new())
                            .read(cx)
                            .clone()
                    }
                };

                let mut inner = div()
                    .id(ElementId::Name(base_id.clone()))
                    .flex()
                    .flex_auto()
                    .when(axes == ScrollAxes::Horizontal, Styled::flex_row)
                    .when(axes != ScrollAxes::Horizontal, Styled::flex_col)
                    .when(axes.has_vertical(), |d| d.min_h_0().w_full())
                    .when(axes.has_horizontal(), |d| d.min_w_0().h_full());

                if let Some(style_fn) = inner_style {
                    inner = style_fn(inner);
                }

                inner = match axes {
                    ScrollAxes::Vertical => inner.overflow_y_scroll(),
                    ScrollAxes::Horizontal => inner.overflow_x_scroll(),
                    ScrollAxes::Both => inner.overflow_scroll(),
                };
                inner = inner.track_scroll(&resolved_handle).children(children);

                (
                    inner.into_any_element(),
                    ScrollbarSource::ScrollHandle(resolved_handle),
                )
            }
            ScrollContainerMode::Wrapped { source, content } => (content, source),
        };

        let mut container = self.outer.child(content_el);

        if axes.has_vertical() {
            let vsb_id = SharedString::from(format!("{base_id}::vsb"));
            container = container.child(
                Scrollbar::vertical(vsb_id, source.clone())
                    .corner_inset(axes.has_horizontal()),
            );
        }

        if axes.has_horizontal() {
            let hsb_id = SharedString::from(format!("{base_id}::hsb"));
            container = container.child(
                Scrollbar::horizontal(hsb_id, source).corner_inset(axes.has_vertical()),
            );
        }

        for overlay in self.overlays {
            container = container.child(overlay);
        }

        container
    }
}

/// Lightweight interactive vertical scrollbar overlay driven directly by `ScrollHandle`.
/// Supports click-to-jump and smooth thumb dragging without triggering extra view re-renders.
pub fn vertical_scrollbar(id: &'static str, handle: ScrollHandle) -> impl IntoElement {
    Scrollbar::vertical(id, handle)
}

/// Interactive horizontal scrollbar overlay driven directly by `ScrollHandle`.
/// Supports click-to-jump and smooth thumb dragging while preserving vertical scroll offset.
pub fn horizontal_scrollbar(id: &'static str, handle: ScrollHandle) -> impl IntoElement {
    Scrollbar::horizontal(id, handle)
}

/// Interactive vertical scrollbar overlay driven by `gpui::ListState`.
pub fn list_vertical_scrollbar(id: &'static str, state: ListState) -> impl IntoElement {
    Scrollbar::vertical(id, state)
}

/// Interactive vertical scrollbar overlay for the SSH terminal scrollback buffer.
/// `scroll_offset == 0` corresponds to the bottom of the buffer.
pub fn terminal_scrollbar(
    id: String,
    scroll_offset: usize,
    max_scrollback: usize,
    visible_rows: usize,
    on_scroll: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    Scrollbar::terminal(id, scroll_offset, max_scrollback, visible_rows, on_scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn px_scroll_metrics_hide_subpixel_overflow() {
        let not_overflowing = ScrollMetrics {
            viewport: 400.0,
            max_offset: 0.9,
            offset: 0.0,
            min_overflow: PX_OVERFLOW_THRESHOLD,
        };
        assert!(!not_overflowing.is_scrollable());

        let exact_threshold = ScrollMetrics {
            viewport: 400.0,
            max_offset: 1.0,
            offset: 0.0,
            min_overflow: PX_OVERFLOW_THRESHOLD,
        };
        assert!(!exact_threshold.is_scrollable());

        let overflowing = ScrollMetrics {
            viewport: 400.0,
            max_offset: 1.5,
            offset: 0.75,
            min_overflow: PX_OVERFLOW_THRESHOLD,
        };
        assert!(overflowing.is_scrollable());
        assert!((overflowing.position_ratio() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn scrollback_metrics_map_zero_offset_to_bottom() {
        let empty = ScrollMetrics::from_scrollback(0, 0, 24);
        assert!(!empty.is_scrollable());

        let at_bottom = ScrollMetrics::from_scrollback(0, 100, 25);
        assert!(at_bottom.is_scrollable());
        assert!((at_bottom.position_ratio() - 1.0).abs() < 1e-5);
        assert!((at_bottom.thumb_fraction() - 0.2).abs() < 1e-5);

        let at_top = ScrollMetrics::from_scrollback(100, 100, 25);
        assert!((at_top.position_ratio() - 0.0).abs() < 1e-5);

        let clamped_over = ScrollMetrics::from_scrollback(250, 100, 25);
        assert!((clamped_over.position_ratio() - 0.0).abs() < 1e-5);
    }

    #[test]
    fn thumb_geometry_respects_min_size_and_clamps_drag() {
        let geom = ThumbGeometry::compute(10.0, 208.0, 0.01, 0.5);
        assert!((geom.track_start - 14.0).abs() < 1e-4);
        assert!((geom.thumb_len - MIN_THUMB_LEN).abs() < 1e-4);
        assert!((geom.scrollable_track - (200.0 - MIN_THUMB_LEN)).abs() < 1e-4);
        assert!((geom.thumb_start - (14.0 + 0.5 * (200.0 - MIN_THUMB_LEN))).abs() < 1e-4);

        assert!(geom.hit_test_thumb(geom.thumb_start + 5.0));
        assert!(!geom.hit_test_thumb(geom.thumb_start - 1.0));
        assert!((geom.ratio_for_drag(-100.0, 0.0) - 0.0).abs() < 1e-5);
        assert!((geom.ratio_for_drag(999.0, 0.0) - 1.0).abs() < 1e-5);
    }
}
