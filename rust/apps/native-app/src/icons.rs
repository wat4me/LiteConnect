use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    Terminal,
    Database,
    Mcp,
    Folder,
    File,
    Monitor,
    Docker,
    Plus,
    Close,
    Refresh,
    Search,
    Pin,
    Play,
    Stop,
    Restart,
    ArrowUp,
    Download,
    Shield,
}

/// Paints a crisp 1.6px-stroke vector icon centered in `rect` (matching `LiteConnect`'s Lucide style).
#[allow(clippy::too_many_lines)]
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let stroke = Stroke::new((s * 0.1).clamp(1.3, 1.9), color);
    let u = s * 0.36;

    match icon {
        Icon::Home => {
            let roof = [
                Pos2::new(c.x - u, c.y - u * 0.05),
                Pos2::new(c.x, c.y - u * 0.95),
                Pos2::new(c.x + u, c.y - u * 0.05),
            ];
            painter.line_segment([roof[0], roof[1]], stroke);
            painter.line_segment([roof[1], roof[2]], stroke);
            let body = [
                Pos2::new(c.x - u * 0.72, c.y - u * 0.2),
                Pos2::new(c.x - u * 0.72, c.y + u * 0.85),
                Pos2::new(c.x + u * 0.72, c.y + u * 0.85),
                Pos2::new(c.x + u * 0.72, c.y - u * 0.2),
            ];
            painter.line_segment([body[0], body[1]], stroke);
            painter.line_segment([body[1], body[2]], stroke);
            painter.line_segment([body[2], body[3]], stroke);
        }
        Icon::Terminal => {
            let box_rect = Rect::from_center_size(c, Vec2::new(u * 2.1, u * 1.65));
            painter.rect_stroke(box_rect, 2.5, stroke, egui::StrokeKind::Middle);
            // `>_`
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.55, c.y - u * 0.28),
                    Pos2::new(c.x - u * 0.15, c.y + u * 0.02),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.15, c.y + u * 0.02),
                    Pos2::new(c.x - u * 0.55, c.y + u * 0.32),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + u * 0.05, c.y + u * 0.32),
                    Pos2::new(c.x + u * 0.55, c.y + u * 0.32),
                ],
                stroke,
            );
        }
        Icon::Database => {
            let w = u * 1.5;
            let top_r =
                Rect::from_center_size(Pos2::new(c.x, c.y - u * 0.55), Vec2::new(w, u * 0.45));
            painter.rect_stroke(top_r, u * 0.22, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(c.x - w * 0.5, c.y - u * 0.55),
                    Pos2::new(c.x - w * 0.5, c.y + u * 0.6),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + w * 0.5, c.y - u * 0.55),
                    Pos2::new(c.x + w * 0.5, c.y + u * 0.6),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - w * 0.5, c.y + u * 0.05),
                    Pos2::new(c.x + w * 0.5, c.y + u * 0.05),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - w * 0.5, c.y + u * 0.6),
                    Pos2::new(c.x + w * 0.5, c.y + u * 0.6),
                ],
                stroke,
            );
        }
        Icon::Mcp => {
            painter.circle_stroke(Pos2::new(c.x - u * 0.55, c.y), u * 0.28, stroke);
            painter.circle_stroke(Pos2::new(c.x + u * 0.55, c.y - u * 0.45), u * 0.24, stroke);
            painter.circle_stroke(Pos2::new(c.x + u * 0.55, c.y + u * 0.45), u * 0.24, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.28, c.y - u * 0.1),
                    Pos2::new(c.x + u * 0.32, c.y - u * 0.38),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.28, c.y + u * 0.1),
                    Pos2::new(c.x + u * 0.32, c.y + u * 0.38),
                ],
                stroke,
            );
        }
        Icon::Folder => {
            let body = Rect::from_min_max(
                Pos2::new(c.x - u * 0.95, c.y - u * 0.4),
                Pos2::new(c.x + u * 0.95, c.y + u * 0.78),
            );
            painter.rect_stroke(body, 2.0, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.95, c.y - u * 0.4),
                    Pos2::new(c.x - u * 0.7, c.y - u * 0.75),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.7, c.y - u * 0.75),
                    Pos2::new(c.x - u * 0.15, c.y - u * 0.75),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.15, c.y - u * 0.75),
                    Pos2::new(c.x + u * 0.05, c.y - u * 0.4),
                ],
                stroke,
            );
        }
        Icon::File => {
            let body = Rect::from_center_size(c, Vec2::new(u * 1.4, u * 1.8));
            painter.rect_stroke(body, 1.5, stroke, egui::StrokeKind::Middle);
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.35, c.y - u * 0.15),
                    Pos2::new(c.x + u * 0.35, c.y - u * 0.15),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.35, c.y + u * 0.25),
                    Pos2::new(c.x + u * 0.25, c.y + u * 0.25),
                ],
                stroke,
            );
        }
        Icon::Monitor => {
            let pts = [
                Pos2::new(c.x - u, c.y + u * 0.05),
                Pos2::new(c.x - u * 0.45, c.y + u * 0.05),
                Pos2::new(c.x - u * 0.2, c.y - u * 0.7),
                Pos2::new(c.x + u * 0.2, c.y + u * 0.7),
                Pos2::new(c.x + u * 0.48, c.y + u * 0.05),
                Pos2::new(c.x + u, c.y + u * 0.05),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
        Icon::Docker => {
            let base = Rect::from_min_max(
                Pos2::new(c.x - u, c.y - u * 0.05),
                Pos2::new(c.x + u, c.y + u * 0.65),
            );
            painter.rect_stroke(base, 3.0, stroke, egui::StrokeKind::Middle);
            for dx in [-0.55_f32, 0.0, 0.55] {
                let box_r = Rect::from_center_size(
                    Pos2::new(c.x + u * dx, c.y - u * 0.42),
                    Vec2::new(u * 0.36, u * 0.36),
                );
                painter.rect_stroke(box_r, 1.0, stroke, egui::StrokeKind::Middle);
            }
        }
        Icon::Plus => {
            painter.line_segment(
                [Pos2::new(c.x - u * 0.7, c.y), Pos2::new(c.x + u * 0.7, c.y)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - u * 0.7), Pos2::new(c.x, c.y + u * 0.7)],
                stroke,
            );
        }
        Icon::Close => {
            let d = u * 0.58;
            painter.line_segment(
                [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
                stroke,
            );
        }
        Icon::Refresh => {
            painter.circle_stroke(c, u * 0.65, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x + u * 0.35, c.y - u * 0.65),
                    Pos2::new(c.x + u * 0.75, c.y - u * 0.3),
                ],
                stroke,
            );
        }
        Icon::Search => {
            let lens = Pos2::new(c.x - u * 0.18, c.y - u * 0.18);
            painter.circle_stroke(lens, u * 0.52, stroke);
            painter.line_segment(
                [
                    Pos2::new(lens.x + u * 0.36, lens.y + u * 0.36),
                    Pos2::new(c.x + u * 0.8, c.y + u * 0.8),
                ],
                stroke,
            );
        }
        Icon::Pin => {
            painter.circle_stroke(Pos2::new(c.x, c.y - u * 0.35), u * 0.32, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - u * 0.03),
                    Pos2::new(c.x, c.y + u * 0.78),
                ],
                stroke,
            );
        }
        Icon::Play => {
            let p1 = Pos2::new(c.x - u * 0.45, c.y - u * 0.65);
            let p2 = Pos2::new(c.x + u * 0.65, c.y);
            let p3 = Pos2::new(c.x - u * 0.45, c.y + u * 0.65);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
            painter.line_segment([p3, p1], stroke);
        }
        Icon::Stop => {
            let r = Rect::from_center_size(c, Vec2::splat(u * 1.15));
            painter.rect_stroke(r, 1.5, stroke, egui::StrokeKind::Middle);
        }
        Icon::Restart => {
            painter.circle_stroke(c, u * 0.6, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - u * 0.9),
                    Pos2::new(c.x + u * 0.35, c.y - u * 0.55),
                ],
                stroke,
            );
        }
        Icon::ArrowUp => {
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - u * 0.65),
                    Pos2::new(c.x, c.y + u * 0.65),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.5, c.y - u * 0.15),
                    Pos2::new(c.x, c.y - u * 0.65),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + u * 0.5, c.y - u * 0.15),
                    Pos2::new(c.x, c.y - u * 0.65),
                ],
                stroke,
            );
        }
        Icon::Download => {
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - u * 0.7),
                    Pos2::new(c.x, c.y + u * 0.35),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.42, c.y - u * 0.05),
                    Pos2::new(c.x, c.y + u * 0.38),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + u * 0.42, c.y - u * 0.05),
                    Pos2::new(c.x, c.y + u * 0.38),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - u * 0.65, c.y + u * 0.72),
                    Pos2::new(c.x + u * 0.65, c.y + u * 0.72),
                ],
                stroke,
            );
        }
        Icon::Shield => {
            let pts = [
                Pos2::new(c.x, c.y - u * 0.85),
                Pos2::new(c.x + u * 0.72, c.y - u * 0.52),
                Pos2::new(c.x + u * 0.62, c.y + u * 0.25),
                Pos2::new(c.x, c.y + u * 0.85),
                Pos2::new(c.x - u * 0.62, c.y + u * 0.25),
                Pos2::new(c.x - u * 0.72, c.y - u * 0.52),
                Pos2::new(c.x, c.y - u * 0.85),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
    }
}

/// Interactive icon button matching `LiteConnect`'s `.toolbar-icon-btn` / `.home-btn` aesthetic.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    size: f32,
    active: bool,
    tooltip: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            Color32::from_rgb(0x3a, 0x35, 0x30)
        } else if resp.hovered() {
            Color32::from_rgb(0x2d, 0x29, 0x26)
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 7.0, bg);
        }
        if active {
            ui.painter().rect_stroke(
                rect,
                7.0,
                Stroke::new(1.0, Color32::from_rgb(0x57, 0x4f, 0x47)),
                egui::StrokeKind::Inside,
            );
        }
        let fg = if active || resp.hovered() {
            crate::theme::TEXT_PRIMARY
        } else {
            crate::theme::ICON_MUTED
        };
        paint_icon(ui.painter(), rect.shrink(size * 0.22), icon, fg);
    }
    resp.on_hover_text(tooltip)
}
