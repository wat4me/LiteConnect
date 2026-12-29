//! Appearance preference values and their normalization rules (fonts, UI scale).
//! Shared by settings persistence (`lc-backend`) and rendering (`lc-ui`).

pub const UI_FONT: &str = "Segoe UI Variable Text";
pub const MONO_FONT: &str = "Cascadia Mono";
pub const UI_SCALE_MIN: f32 = 0.85;
pub const UI_SCALE_MAX: f32 = 1.35;
pub const UI_SCALE_STEP: f32 = 0.05;

/// Clamps a UI scale into `[UI_SCALE_MIN, UI_SCALE_MAX]` and snaps it to 0.05 steps.
/// Non-finite input falls back to 1.0.
pub fn clamp_ui_scale(scale: f32) -> f32 {
    if !scale.is_finite() {
        return 1.0;
    }
    let clamped = scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX);
    (clamped * 20.0).round() / 20.0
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn ui_scale_clamps_and_snaps() {
        assert!((clamp_ui_scale(f32::NAN) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(f32::INFINITY) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(0.5) - UI_SCALE_MIN).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(2.0) - UI_SCALE_MAX).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(1.074) - 1.05).abs() < f32::EPSILON);
        assert!((clamp_ui_scale(1.076) - 1.10).abs() < f32::EPSILON);
    }
}
