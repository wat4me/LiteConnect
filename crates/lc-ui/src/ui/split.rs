use crate::ui::metrics::spx;
use crate::theme::{accent, bg_panel, border_color, text_primary, text_secondary};
use crate::ui::metrics;
use gpui::{AnyElement, Bounds, Hsla, Pixels, Point, div, prelude::*, px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SplitMode {
    #[default]
    None,
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Left,
    Right,
    Top,
    Bottom,
}

impl SplitSide {
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }

    pub const fn is_secondary_first(self) -> bool {
        matches!(self, Self::Left | Self::Top)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitDropTarget {
    pub mode: SplitMode,
    pub side: Option<SplitSide>,
}

/// Resolves a pointer drop over the terminal workspace into a split edge or center cancel zone.
pub fn resolve_split_drop_target(
    point: Point<Pixels>,
    bounds: Bounds<Pixels>,
) -> Option<SplitDropTarget> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0.0 || height <= 0.0 || !bounds.contains(&point) {
        return None;
    }

    let rel_x = f32::from(point.x - bounds.origin.x) / width;
    let rel_y = f32::from(point.y - bounds.origin.y) / height;
    const EDGE: f32 = 0.30;

    if (EDGE..=1.0 - EDGE).contains(&rel_x) && (EDGE..=1.0 - EDGE).contains(&rel_y) {
        return Some(SplitDropTarget {
            mode: SplitMode::None,
            side: None,
        });
    }

    let mut candidates: Vec<(f32, SplitMode, SplitSide)> = Vec::with_capacity(4);
    if rel_x < EDGE {
        candidates.push((rel_x, SplitMode::Vertical, SplitSide::Left));
    }
    if rel_x > 1.0 - EDGE {
        candidates.push((1.0 - rel_x, SplitMode::Vertical, SplitSide::Right));
    }
    if rel_y < EDGE {
        candidates.push((rel_y, SplitMode::Horizontal, SplitSide::Top));
    }
    if rel_y > 1.0 - EDGE {
        candidates.push((1.0 - rel_y, SplitMode::Horizontal, SplitSide::Bottom));
    }

    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, mode, side)) = candidates.into_iter().next() else {
        return Some(SplitDropTarget {
            mode: SplitMode::None,
            side: None,
        });
    };

    Some(SplitDropTarget {
        mode,
        side: Some(side),
    })
}

/// Computes the updated primary pane share while dragging the split divider.
pub fn compute_split_ratio(
    start_ratio: f32,
    delta_px: f32,
    container_extent: f32,
    secondary_side: SplitSide,
) -> f32 {
    if container_extent <= 1.0 {
        return start_ratio.clamp(0.2, 0.8);
    }
    let signed = if secondary_side.is_secondary_first() {
        -delta_px
    } else {
        delta_px
    };
    (start_ratio + signed / container_extent).clamp(0.2, 0.8)
}

#[derive(Debug, Clone)]
pub struct TabSplitDrag {
    pub session_idx: usize,
    pub label: String,
    pub start: Point<Pixels>,
    pub current: Point<Pixels>,
    pub active: bool,
    pub target: Option<SplitDropTarget>,
}

#[derive(Debug, Clone, Copy)]
pub enum ResizeDrag {
    TerminalSplit {
        start_pos: f32,
        start_ratio: f32,
        container_extent: f32,
        mode: SplitMode,
        secondary_side: SplitSide,
    },
    SshDrawer {
        is_right: bool,
        start_x: f32,
        start_width: f32,
    },
    DbNav {
        start_x: f32,
        start_width: f32,
    },
    DbQueryEditor {
        start_y: f32,
        start_height: f32,
    },
}

/// Renders the visual drop preview overlay over the terminal workspace while dragging a tab.
pub fn render_split_drop_overlay(target: SplitDropTarget, label: &str) -> AnyElement {
    let Some(side) = target.side.filter(|_| target.mode != SplitMode::None) else {
        return div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(Hsla::from(bg_panel()).alpha(0.35))
            .child(
                div()
                    .px(spx(12.0))
                    .py(spx(6.0))
                    .rounded(spx(99.0))
                    .bg(bg_panel())
                    .border_1()
                    .border_color(border_color())
                    .shadow_md()
                    .text_size(spx(12.0))
                    .text_color(text_secondary())
                    .child("释放取消分屏"),
            )
            .into_any_element();
    };

    let side_text = match side {
        SplitSide::Left => format!("左侧分屏 · {label}"),
        SplitSide::Right => format!("右侧分屏 · {label}"),
        SplitSide::Top => format!("上方分屏 · {label}"),
        SplitSide::Bottom => format!("下方分屏 · {label}"),
    };

    let preview_half = div()
        .flex_1()
        .m(spx(6.0))
        .rounded(spx(8.0))
        .bg(Hsla::from(accent()).alpha(0.16))
        .border_2()
        .border_color(accent())
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .px(spx(12.0))
                .py(spx(6.0))
                .rounded(spx(99.0))
                .bg(bg_panel())
                .border_1()
                .border_color(accent())
                .shadow_md()
                .text_size(spx(12.0))
                .text_color(text_primary())
                .child(side_text),
        );

    let mut overlay = div().absolute().inset_0().flex();
    match side {
        SplitSide::Left => {
            overlay = overlay
                .flex_row()
                .child(preview_half)
                .child(div().flex_1());
        }
        SplitSide::Right => {
            overlay = overlay
                .flex_row()
                .child(div().flex_1())
                .child(preview_half);
        }
        SplitSide::Top => {
            overlay = overlay
                .flex_col()
                .child(preview_half)
                .child(div().flex_1());
        }
        SplitSide::Bottom => {
            overlay = overlay
                .flex_col()
                .child(div().flex_1())
                .child(preview_half);
        }
    }

    overlay.into_any_element()
}

/// Renders a floating ghost pill tracking the cursor during tab drag-to-split.
pub fn render_tab_drag_pill(pos: Point<Pixels>, label: &str) -> AnyElement {
    div()
        .absolute()
        .left(pos.x + px(12.0))
        .top(pos.y + px(12.0))
        .flex()
        .items_center()
        .gap(spx(6.0))
        .px(spx(10.0))
        .py(spx(5.0))
        .rounded(spx(metrics::RADIUS))
        .bg(bg_panel())
        .border_1()
        .border_color(accent())
        .shadow_lg()
        .text_size(spx(11.5))
        .text_color(text_primary())
        .child(format!("拖到终端边缘分屏 · {label}"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn sample_bounds() -> Bounds<Pixels> {
        Bounds::new(Point::new(px(100.0), px(50.0)), size(px(1000.0), px(500.0)))
    }

    #[test]
    fn resolves_outside_and_center_cancel() {
        let bounds = sample_bounds();
        assert_eq!(
            resolve_split_drop_target(Point::new(px(50.0), px(200.0)), bounds),
            None
        );
        assert_eq!(
            resolve_split_drop_target(Point::new(px(600.0), px(300.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::None,
                side: None,
            })
        );
    }

    #[test]
    fn resolves_all_four_edges() {
        let bounds = sample_bounds();
        assert_eq!(
            resolve_split_drop_target(Point::new(px(150.0), px(300.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Vertical,
                side: Some(SplitSide::Left),
            })
        );
        assert_eq!(
            resolve_split_drop_target(Point::new(px(1050.0), px(300.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Vertical,
                side: Some(SplitSide::Right),
            })
        );
        assert_eq!(
            resolve_split_drop_target(Point::new(px(600.0), px(80.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Horizontal,
                side: Some(SplitSide::Top),
            })
        );
        assert_eq!(
            resolve_split_drop_target(Point::new(px(600.0), px(520.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Horizontal,
                side: Some(SplitSide::Bottom),
            })
        );
    }

    #[test]
    fn resolves_corner_tie_break_by_relative_distance() {
        let bounds = sample_bounds();
        // rel_x = 0.05, rel_y = 0.20 => Left wins
        assert_eq!(
            resolve_split_drop_target(Point::new(px(150.0), px(150.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Vertical,
                side: Some(SplitSide::Left),
            })
        );
        // rel_x = 0.20, rel_y = 0.04 => Top wins
        assert_eq!(
            resolve_split_drop_target(Point::new(px(300.0), px(70.0)), bounds),
            Some(SplitDropTarget {
                mode: SplitMode::Horizontal,
                side: Some(SplitSide::Top),
            })
        );
    }

    #[test]
    fn computes_split_ratio_with_direction_and_clamping() {
        let r1 = compute_split_ratio(0.5, 100.0, 1000.0, SplitSide::Right);
        assert!((r1 - 0.6).abs() < 1e-4);

        let r2 = compute_split_ratio(0.5, 100.0, 1000.0, SplitSide::Left);
        assert!((r2 - 0.4).abs() < 1e-4);

        let r_max = compute_split_ratio(0.5, 900.0, 1000.0, SplitSide::Right);
        assert!((r_max - 0.8).abs() < 1e-4);

        let r_min = compute_split_ratio(0.5, -900.0, 1000.0, SplitSide::Bottom);
        assert!((r_min - 0.2).abs() < 1e-4);

        let r_zero = compute_split_ratio(0.95, 10.0, 0.0, SplitSide::Right);
        assert!((r_zero - 0.8).abs() < 1e-4);
    }
}
