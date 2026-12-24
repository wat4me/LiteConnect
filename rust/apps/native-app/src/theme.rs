use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Stroke, Visuals};
use std::path::Path;
use std::sync::Arc;
use vt100::Color;

/// Clay Dark palette matching `LiteConnect`'s signature warm dark look.
pub const BG_PRIMARY: Color32 = Color32::from_rgb(0x24, 0x22, 0x20);
pub const BG_SECONDARY: Color32 = Color32::from_rgb(0x1b, 0x19, 0x17);
pub const BG_TERTIARY: Color32 = Color32::from_rgb(0x30, 0x2c, 0x28);
pub const BG_TERMINAL: Color32 = Color32::from_rgb(0x16, 0x15, 0x14);
pub const BORDER: Color32 = Color32::from_rgb(0x45, 0x40, 0x3a);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xf3, 0xee, 0xe7);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xb6, 0xab, 0xa0);
pub const ACCENT: Color32 = Color32::from_rgb(0xde, 0xa1, 0x7b);
pub const SUCCESS: Color32 = Color32::from_rgb(0xa1, 0xc2, 0x8c);
pub const WARNING: Color32 = Color32::from_rgb(0xeb, 0xbc, 0x78);
pub const DANGER: Color32 = Color32::from_rgb(0xf1, 0x84, 0x83);

const ANSI_16: [Color32; 16] = [
    Color32::from_rgb(0x1b, 0x19, 0x17), // 0 black
    Color32::from_rgb(0xe0, 0x6c, 0x75), // 1 red
    Color32::from_rgb(0x98, 0xc3, 0x79), // 2 green
    Color32::from_rgb(0xe5, 0xc0, 0x7b), // 3 yellow
    Color32::from_rgb(0x61, 0xaf, 0xef), // 4 blue
    Color32::from_rgb(0xc6, 0x78, 0xdd), // 5 magenta
    Color32::from_rgb(0x56, 0xb6, 0xc2), // 6 cyan
    Color32::from_rgb(0xd7, 0xd1, 0xc9), // 7 white
    Color32::from_rgb(0x63, 0x5d, 0x56), // 8 bright black
    Color32::from_rgb(0xf1, 0x84, 0x83), // 9 bright red
    Color32::from_rgb(0xb5, 0xd9, 0x9c), // 10 bright green
    Color32::from_rgb(0xf5, 0xd5, 0x95), // 11 bright yellow
    Color32::from_rgb(0x84, 0xc4, 0xf7), // 12 bright blue
    Color32::from_rgb(0xd8, 0x9b, 0xec), // 13 bright magenta
    Color32::from_rgb(0x7d, 0xd3, 0xde), // 14 bright cyan
    Color32::from_rgb(0xf8, 0xf5, 0xf0), // 15 bright white
];

pub fn apply_clay_dark_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_SECONDARY;
    visuals.window_fill = BG_PRIMARY;
    visuals.extreme_bg_color = BG_TERMINAL;
    visuals.faint_bg_color = BG_TERTIARY;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(0xde, 0xa1, 0x7b, 0x55);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_fill = BG_PRIMARY;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = BG_TERTIARY;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x3b, 0x36, 0x31);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0x47, 0x40, 0x39);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    ctx.set_visuals(visuals);
}

/// Loads native monospace (Cascadia Mono / Consolas) and CJK (Microsoft `YaHei`) system fonts
/// so both UI Chinese labels and terminal glyphs render crisply with zero bundled font bloat.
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
            // Also register as fallback for Monospace so CJK text inside SSH terminals renders cleanly.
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
