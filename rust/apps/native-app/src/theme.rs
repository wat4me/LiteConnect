use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Vec2, Visuals,
};
use std::path::Path;
use std::sync::Arc;
use vt100::Color;

/// Exact Clay Dark tokens copied from `src/styles/main.css` (`[data-theme="dark"]`).
pub const BG_PRIMARY: Color32 = Color32::from_rgb(0x24, 0x22, 0x20);
pub const BG_SECONDARY: Color32 = Color32::from_rgb(0x1b, 0x19, 0x17);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x1f, 0x1d, 0x1b);
pub const BG_TERTIARY: Color32 = Color32::from_rgb(0x30, 0x2c, 0x28);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2e, 0x2b, 0x28);
pub const BG_ACTIVE_PILL: Color32 = Color32::from_rgb(0x39, 0x34, 0x2f);
pub const BG_TERMINAL: Color32 = Color32::from_rgb(0x24, 0x22, 0x20);
pub const BORDER: Color32 = Color32::from_rgb(0x45, 0x40, 0x3a);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(0x34, 0x30, 0x2c);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xf3, 0xee, 0xe7);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xb6, 0xab, 0xa0);
pub const ICON_MUTED: Color32 = Color32::from_rgb(0xd8, 0xcf, 0xc5);
pub const ACCENT: Color32 = Color32::from_rgb(0xde, 0xa1, 0x7b);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(0x1b, 0x17, 0x14);
pub const SUCCESS: Color32 = Color32::from_rgb(0xa1, 0xc2, 0x8c);
pub const WARNING: Color32 = Color32::from_rgb(0xeb, 0xbc, 0x78);
pub const DANGER: Color32 = Color32::from_rgb(0xf1, 0x84, 0x83);
pub const FILE_FOLDER: Color32 = Color32::from_rgb(0xd9, 0xa6, 0x5f);
pub const FILE_CODE: Color32 = Color32::from_rgb(0x8e, 0xaa, 0xe2);

const ANSI_16: [Color32; 16] = [
    Color32::from_rgb(0x1b, 0x19, 0x17), // 0 black
    Color32::from_rgb(0xf1, 0x84, 0x83), // 1 red
    Color32::from_rgb(0xa1, 0xc2, 0x8c), // 2 green
    Color32::from_rgb(0xeb, 0xbc, 0x78), // 3 yellow
    Color32::from_rgb(0x8e, 0xaa, 0xe2), // 4 blue
    Color32::from_rgb(0xb9, 0xa0, 0xe6), // 5 magenta
    Color32::from_rgb(0x74, 0xbd, 0xb3), // 6 cyan
    Color32::from_rgb(0xe6, 0xe0, 0xd8), // 7 white
    Color32::from_rgb(0x73, 0x6b, 0x63), // 8 bright black
    Color32::from_rgb(0xf6, 0xa0, 0x9f), // 9 bright red
    Color32::from_rgb(0xb8, 0xd8, 0xa3), // 10 bright green
    Color32::from_rgb(0xf5, 0xd3, 0x97), // 11 bright yellow
    Color32::from_rgb(0xa9, 0xc1, 0xef), // 12 bright blue
    Color32::from_rgb(0xce, 0xb9, 0xf2), // 13 bright magenta
    Color32::from_rgb(0x91, 0xd4, 0xcb), // 14 bright cyan
    Color32::from_rgb(0xf8, 0xf5, 0xf0), // 15 bright white
];

pub fn apply_clay_dark_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_SECONDARY;
    visuals.window_fill = BG_PRIMARY;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = BG_SECONDARY;
    visuals.faint_bg_color = BG_TERTIARY;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xde, 0xa1, 0x7b, 0x48);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    visuals.widgets.noninteractive.bg_fill = BG_PRIMARY;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BG_TERTIARY;
    visuals.widgets.inactive.weak_bg_fill = BG_TERTIARY;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = BG_ACTIVE_PILL;
    visuals.widgets.hovered.weak_bg_fill = BG_ACTIVE_PILL;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = Color32::from_rgb(0x45, 0x3e, 0x38);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 5.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.bar_inner_margin = 2.0;
    ctx.set_global_style(style);
}

/// Primary warm-terracotta button matching `.ui-btn-primary` (`#dea17b`).
pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .color(ACCENT_TEXT)
            .strong()
            .size(12.5),
    )
    .fill(ACCENT)
    .stroke(Stroke::NONE)
    .corner_radius(6.0);
    let resp = ui.add(btn);
    if resp.hovered() {
        ui.painter().rect_filled(
            resp.rect,
            6.0,
            Color32::from_rgba_unmultiplied(0xff, 0xff, 0xff, 18),
        );
    }
    resp
}

/// Subtle ghost/outline button matching `.ui-btn`.
pub fn subtle_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(TEXT_PRIMARY).size(12.0))
            .fill(BG_TERTIARY)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(6.0),
    )
}

/// Danger ghost button matching `.ui-btn-danger`.
pub fn danger_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(DANGER).size(12.0))
            .fill(Color32::from_rgba_unmultiplied(0xf1, 0x84, 0x83, 24))
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(0xf1, 0x84, 0x83, 72),
            ))
            .corner_radius(6.0),
    )
}

/// Loads native monospace (Cascadia Mono / Consolas) and CJK (Microsoft `YaHei`) system fonts.
pub fn configure_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let mono_candidates = [
        r"C:\Windows\Fonts\CascadiaMono.ttf",
        r"C:\Windows\Fonts\CascadiaCode.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ];
    for path in mono_candidates {
        if let Some(data) = try_read_font(path) {
            fonts
                .font_data
                .insert("sys_mono".to_owned(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "sys_mono".to_owned());
            break;
        }
    }

    let cjk_candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for path in cjk_candidates {
        if let Some(data) = try_read_font(path) {
            fonts
                .font_data
                .insert("sys_cjk".to_owned(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "sys_cjk".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("sys_cjk".to_owned());
            break;
        }
    }

    ctx.set_fonts(fonts);
}

fn try_read_font(path: &str) -> Option<Vec<u8>> {
    let p = Path::new(path);
    if !p.exists() {
        return None;
    }
    std::fs::read(p).ok()
}

pub fn vt_color_to_egui(color: Color, default: Color32) -> Color32 {
    match color {
        Color::Default => default,
        Color::Idx(idx) => ansi_256_color(idx),
        Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

fn ansi_256_color(idx: u8) -> Color32 {
    if usize::from(idx) < ANSI_16.len() {
        return ANSI_16[usize::from(idx)];
    }
    if idx < 232 {
        let v = idx - 16;
        let r = v / 36;
        let g = (v % 36) / 6;
        let b = v % 6;
        let scale = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
        return Color32::from_rgb(scale(r), scale(g), scale(b));
    }
    let gray = 8 + (idx - 232) * 10;
    Color32::from_rgb(gray, gray, gray)
}
