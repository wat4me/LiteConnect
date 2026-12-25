//! Shared logical pixels. GPUI applies the window scale factor.
pub const UI_FONT: &str = "Segoe UI Variable Text";
pub const MONO_FONT: &str = "Cascadia Mono";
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

#[derive(Clone, Copy)]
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
