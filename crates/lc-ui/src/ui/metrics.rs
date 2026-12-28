//! Shared logical pixels and runtime font state. GPUI applies the window scale factor.
use gpui::SharedString;
use std::sync::{OnceLock, RwLock};

pub const UI_FONT: &str = "Segoe UI Variable Text";
pub const MONO_FONT: &str = "Cascadia Mono";
pub const BASE_REM_SIZE: f32 = 16.0;
pub const UI_SCALE_MIN: f32 = 0.85;
pub const UI_SCALE_MAX: f32 = 1.35;
pub const UI_SCALE_STEP: f32 = 0.05;
pub const UI_SCALE_PRESETS: &[(f32, &str)] = &[
    (0.90, "紧凑"),
    (1.00, "标准"),
    (1.10, "舒适"),
    (1.20, "偏大"),
];
pub const TITLE: f32 = 18.0;
pub const BODY: f32 = 12.5;
pub const CAPTION: f32 = 11.5;
pub const GAP: f32 = 8.0;
pub const INSET: f32 = 12.0;
pub const CONTROL: f32 = 32.0;
pub const COMPACT: f32 = 26.0;
pub const RADIUS: f32 = 6.0;
pub const PANEL_RADIUS: f32 = 9.0;
pub const RAIL: f32 = 48.0;
pub const SIDEBAR: f32 = 232.0;
pub const BAR: f32 = 38.0;
pub const TOOL: f32 = 34.0;

#[inline]
pub fn spx(design_px: f32) -> gpui::Rems {
    gpui::rems(design_px / BASE_REM_SIZE)
}

pub fn clamp_ui_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    let clamped = scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX);
    (clamped * 20.0).round() / 20.0
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn ui_scale_percent(scale: f32) -> u32 {
    (clamp_ui_scale(scale) * 100.0).round() as u32
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontOption {
    pub family: &'static str,
    pub label: &'static str,
    pub builtin: bool,
}

static ACTIVE_UI_FONT: OnceLock<RwLock<SharedString>> = OnceLock::new();
static ACTIVE_MONO_FONT: OnceLock<RwLock<SharedString>> = OnceLock::new();

fn ui_font_slot() -> &'static RwLock<SharedString> {
    ACTIVE_UI_FONT.get_or_init(|| RwLock::new(SharedString::from(UI_FONT)))
}

fn mono_font_slot() -> &'static RwLock<SharedString> {
    ACTIVE_MONO_FONT.get_or_init(|| RwLock::new(SharedString::from(MONO_FONT)))
}

pub fn ui_font() -> SharedString {
    ui_font_slot()
        .read()
        .map_or_else(|_| SharedString::from(UI_FONT), |g| g.clone())
}

pub fn mono_font() -> SharedString {
    mono_font_slot()
        .read()
        .map_or_else(|_| SharedString::from(MONO_FONT), |g| g.clone())
}

/// Extracts the first concrete font family from a CSS font-family stack
/// (e.g. `"Consolas, monospace"` -> `Some("Consolas")`).
pub fn normalize_font_family(raw: &str) -> Option<String> {
    const GENERICS: &[&str] = &[
        "monospace",
        "sans-serif",
        "serif",
        "system-ui",
        "-apple-system",
        "blinkmacsystemfont",
        "ui-sans-serif",
        "ui-monospace",
        "cursive",
        "fantasy",
        "emoji",
        "math",
        "fangsong",
    ];
    for part in raw.split(',') {
        let mut s = part.trim();
        if s.len() >= 2
            && ((s.starts_with('"') && s.ends_with('"'))
                || (s.starts_with('\'') && s.ends_with('\'')))
        {
            s = s[1..s.len() - 1].trim();
        }
        if s.is_empty() {
            continue;
        }
        if GENERICS.iter().any(|g| g.eq_ignore_ascii_case(s)) {
            continue;
        }
        return Some(s.to_owned());
    }
    None
}

pub fn set_ui_font(name: &str) {
    let Some(normalized) = normalize_font_family(name) else {
        return;
    };
    if let Ok(mut g) = ui_font_slot().write() {
        *g = SharedString::from(normalized);
    }
}

pub fn set_mono_font(name: &str) {
    let Some(normalized) = normalize_font_family(name) else {
        return;
    };
    if let Ok(mut g) = mono_font_slot().write() {
        *g = SharedString::from(normalized);
    }
}

/// Filters candidate fonts to those installed on the host or embedded directly in the binary.
pub fn filter_available_fonts(
    installed: &[String],
    candidates: &[(&'static str, &'static str)],
    builtin: &[&'static str],
) -> Vec<FontOption> {
    candidates
        .iter()
        .filter_map(|&(family, label)| {
            let is_builtin = builtin
                .iter()
                .any(|b| b.eq_ignore_ascii_case(family));
            let is_installed = installed
                .iter()
                .any(|name| name.eq_ignore_ascii_case(family));
            (is_builtin || is_installed).then_some(FontOption {
                family,
                label,
                builtin: is_builtin,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub enum Density {
    Standard,
    Compact,
}

impl Density {
    pub fn row(self) -> f32 {
        match self {
            Self::Standard => 60.0,
            Self::Compact => 38.0,
        }
    }
    pub fn gap(self) -> f32 {
        match self {
            Self::Standard => 4.0,
            Self::Compact => 2.0,
        }
    }
}
impl From<bool> for Density {
    fn from(compact: bool) -> Self {
        if compact {
            Self::Compact
        } else {
            Self::Standard
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_uninstalled_fonts_while_keeping_builtins() {
        let installed = vec!["Cascadia Mono".to_owned(), "consolas".to_owned()];
        let candidates = [
            ("JetBrains Mono", "JetBrains Mono"),
            ("Fira Code", "Fira Code"),
            ("Cascadia Mono", "Cascadia Mono"),
            ("Consolas", "Consolas"),
            ("Sarasa Mono SC", "更纱黑体 Mono"),
        ];
        let builtins = ["JetBrains Mono", "Fira Code"];
        let got = filter_available_fonts(&installed, &candidates, &builtins);
        assert_eq!(
            got,
            vec![
                FontOption {
                    family: "JetBrains Mono",
                    label: "JetBrains Mono",
                    builtin: true,
                },
                FontOption {
                    family: "Fira Code",
                    label: "Fira Code",
                    builtin: true,
                },
                FontOption {
                    family: "Cascadia Mono",
                    label: "Cascadia Mono",
                    builtin: false,
                },
                FontOption {
                    family: "Consolas",
                    label: "Consolas",
                    builtin: false,
                },
            ]
        );
    }

    #[test]
    fn ignores_empty_font_names() {
        set_mono_font("JetBrains Mono");
        assert_eq!(mono_font().as_ref(), "JetBrains Mono");
        set_mono_font("   ");
        assert_eq!(mono_font().as_ref(), "JetBrains Mono");
        set_mono_font(MONO_FONT);
    }

    #[test]
    fn normalizes_css_font_family_stacks() {
        assert_eq!(
            normalize_font_family("Consolas, monospace").as_deref(),
            Some("Consolas")
        );
        assert_eq!(
            normalize_font_family("  \"Cascadia Mono\", 'Courier New', monospace ").as_deref(),
            Some("Cascadia Mono")
        );
        assert_eq!(
            normalize_font_family("system-ui, -apple-system, 'Segoe UI', sans-serif").as_deref(),
            Some("Segoe UI")
        );
        assert_eq!(normalize_font_family("monospace, sans-serif"), None);
        assert_eq!(normalize_font_family("   "), None);
    }

    #[test]
    fn ui_scale_clamps_snaps_and_converts() {
        assert!((clamp_ui_scale(f32::NAN) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(f32::INFINITY) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(0.5) - UI_SCALE_MIN).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(2.0) - UI_SCALE_MAX).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(1.074) - 1.05).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(1.076) - 1.10).abs() < f32::EPSILON);
        assert_eq!(ui_scale_percent(1.0), 100);
        assert_eq!(ui_scale_percent(0.85), 85);
        assert_eq!(ui_scale_percent(1.35), 135);
        assert_eq!(ui_scale_percent(1.12), 110);
        assert_eq!(spx(16.0), gpui::rems(1.0));
        assert_eq!(spx(12.0), gpui::rems(0.75));
    }
}
