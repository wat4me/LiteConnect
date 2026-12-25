use gpui::{Hsla, Rgba, rgb};
use std::sync::atomic::{AtomicUsize, Ordering};
use vt100::Color;

#[derive(Debug, Clone, Copy)]
pub struct ThemeSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub bg_primary: u32,
    pub bg_secondary: u32,
    pub bg_panel: u32,
    pub bg_tertiary: u32,
    pub bg_hover: u32,
    pub bg_active_pill: u32,
    pub border_color: u32,
    pub border_subtle: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub icon_muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_text: u32,
    pub success: u32,
    pub warning: u32,
    pub danger: u32,
    pub file_folder: u32,
    pub file_code: u32,
}

/// Surface, selection and semantic colors shared by native GPUI views.
pub const THEMES: &[ThemeSpec] = &[
    ThemeSpec {
        id: "dark",
        label: "深色",
        bg_primary: 0x19_1c23,
        bg_secondary: 0x12_151b,
        bg_panel: 0x1e_222b,
        bg_tertiary: 0x29_2f3b,
        bg_hover: 0x2c_3340,
        bg_active_pill: 0x26_3c5b,
        border_color: 0x40_4858,
        border_subtle: 0x30_3643,
        text_primary: 0xe6_ebf3,
        text_secondary: 0xa2_adbf,
        icon_muted: 0x97_a5b9,
        accent: 0x86_b6ff,
        accent_hover: 0xa6_caff,
        accent_text: 0x10_1e35,
        success: 0x5b_d6a1,
        warning: 0xf5_be71,
        danger: 0xff_858e,
        file_folder: 0xe9_ba73,
        file_code: 0x88_b7ff,
    },
    ThemeSpec {
        id: "light",
        label: "浅色",
        bg_primary: 0xff_ffff,
        bg_secondary: 0xf1_f4f9,
        bg_panel: 0xf8_fafd,
        bg_tertiary: 0xe8_edf5,
        bg_hover: 0xe9_eef6,
        bg_active_pill: 0xe0_ebff,
        border_color: 0xc7_d1e0,
        border_subtle: 0xe0_e6ef,
        text_primary: 0x18_2439,
        text_secondary: 0x52_6279,
        icon_muted: 0x5c_6c84,
        accent: 0x22_5cca,
        accent_hover: 0x17_4baa,
        accent_text: 0xff_ffff,
        success: 0x09_845f,
        warning: 0x99_610e,
        danger: 0xc4_3746,
        file_folder: 0xc5_8a33,
        file_code: 0x32_6aca,
    },
    ThemeSpec {
        id: "eyecare",
        label: "护眼",
        bg_primary: 0xff_fdf7,
        bg_secondary: 0xf1_f0e8,
        bg_panel: 0xf8_f7ef,
        bg_tertiary: 0xeb_ece3,
        bg_hover: 0xe8_ede4,
        bg_active_pill: 0xd9_ede3,
        border_color: 0xcd_d4c8,
        border_subtle: 0xe1_e5da,
        text_primary: 0x23_3631,
        text_secondary: 0x51_665f,
        icon_muted: 0x58_6d64,
        accent: 0x12_6750,
        accent_hover: 0x0d_523f,
        accent_text: 0xff_ffff,
        success: 0x16_764d,
        warning: 0x91_5e13,
        danger: 0xba_4140,
        file_folder: 0xb4_8235,
        file_code: 0x38_6e98,
    },
    ThemeSpec {
        id: "nord",
        label: "Nord",
        bg_primary: 0x2e_3440,
        bg_secondary: 0x27_2d38,
        bg_panel: 0x2b_303b,
        bg_tertiary: 0x3b_4252,
        bg_hover: 0x37_3e4d,
        bg_active_pill: 0x43_4c5e,
        border_color: 0x4c_566a,
        border_subtle: 0x3c_4454,
        text_primary: 0xec_eff4,
        text_secondary: 0xb9_c3d4,
        icon_muted: 0xd8_dee9,
        accent: 0x88_c0d0,
        accent_hover: 0xa3_d4df,
        accent_text: 0x24_2933,
        success: 0xa3_be8c,
        warning: 0xeb_cb8b,
        danger: 0xe0_8791,
        file_folder: 0xeb_cb8b,
        file_code: 0x88_c0d0,
    },
    ThemeSpec {
        id: "catppuccin-mocha",
        label: "Catppuccin",
        bg_primary: 0x1e_1e2e,
        bg_secondary: 0x18_1825,
        bg_panel: 0x1b_1b2a,
        bg_tertiary: 0x31_3244,
        bg_hover: 0x2b_2c3e,
        bg_active_pill: 0x3b_3d52,
        border_color: 0x45_475a,
        border_subtle: 0x31_3244,
        text_primary: 0xcd_d6f4,
        text_secondary: 0xa6_adc8,
        icon_muted: 0xba_c2de,
        accent: 0xcb_a6f7,
        accent_hover: 0xdd_c2ff,
        accent_text: 0x18_1825,
        success: 0xa6_e3a1,
        warning: 0xf9_e2af,
        danger: 0xf3_8ba8,
        file_folder: 0xf9_e2af,
        file_code: 0xcb_a6f7,
    },
    ThemeSpec {
        id: "solarized-light",
        label: "Solarized",
        bg_primary: 0xfd_f6e3,
        bg_secondary: 0xee_e8d5,
        bg_panel: 0xf5_efdc,
        bg_tertiary: 0xe7_e0cb,
        bg_hover: 0xe4_ddc8,
        bg_active_pill: 0xdb_d3bc,
        border_color: 0xd1_c9b3,
        border_subtle: 0xe0_d9c3,
        text_primary: 0x33_4c54,
        text_secondary: 0x4c_646c,
        icon_muted: 0x4c_646c,
        accent: 0x14_727b,
        accent_hover: 0x0f_5a63,
        accent_text: 0xfd_f6e3,
        success: 0x4f_641a,
        warning: 0x8b_5819,
        danger: 0xa9_3636,
        file_folder: 0x8b_5819,
        file_code: 0x14_727b,
    },
    ThemeSpec {
        id: "mist-blue",
        label: "雾蓝",
        bg_primary: 0xf7_faff,
        bg_secondary: 0xe8_effa,
        bg_panel: 0xf0_f5fc,
        bg_tertiary: 0xdd_e8f7,
        bg_hover: 0xd9_e4f5,
        bg_active_pill: 0xcc_dbf0,
        border_color: 0xbd_cde0,
        border_subtle: 0xd3_dfee,
        text_primary: 0x1c_2b4a,
        text_secondary: 0x44_5774,
        icon_muted: 0x44_5774,
        accent: 0x31_58a6,
        accent_hover: 0x26_4887,
        accent_text: 0xff_ffff,
        success: 0x28_684b,
        warning: 0x77_501e,
        danger: 0xa7_3552,
        file_folder: 0x77_501e,
        file_code: 0x31_58a6,
    },
    ThemeSpec {
        id: "pine",
        label: "松绿",
        bg_primary: 0x18_1f1c,
        bg_secondary: 0x11_1815,
        bg_panel: 0x14_1b18,
        bg_tertiary: 0x23_2e28,
        bg_hover: 0x20_2b25,
        bg_active_pill: 0x2b_3931,
        border_color: 0x3d_4f45,
        border_subtle: 0x2a_3730,
        text_primary: 0xe6_f0e8,
        text_secondary: 0xa8_beb0,
        icon_muted: 0xa8_beb0,
        accent: 0x79_c69a,
        accent_hover: 0x9a_dab2,
        accent_text: 0x11_1815,
        success: 0x98_c88e,
        warning: 0xe6_c27b,
        danger: 0xef_9599,
        file_folder: 0xe6_c27b,
        file_code: 0x79_c69a,
    },
    ThemeSpec {
        id: "dusk-plum",
        label: "暮梅",
        bg_primary: 0x24_1e2c,
        bg_secondary: 0x1b_1621,
        bg_panel: 0x1f_1a26,
        bg_tertiary: 0x34_2b3d,
        bg_hover: 0x2f_2738,
        bg_active_pill: 0x3e_3349,
        border_color: 0x51_4358,
        border_subtle: 0x3c_3245,
        text_primary: 0xf3_e9f2,
        text_secondary: 0xc4_aec5,
        icon_muted: 0xc4_aec5,
        accent: 0xe5_a6cb,
        accent_hover: 0xf3_bddb,
        accent_text: 0x1b_1621,
        success: 0xa0_cb9f,
        warning: 0xec_c486,
        danger: 0xf5_949b,
        file_folder: 0xec_c486,
        file_code: 0xe5_a6cb,
    },
];

static ACTIVE_THEME: AtomicUsize = AtomicUsize::new(0);

pub fn current_theme() -> &'static ThemeSpec {
    let idx = ACTIVE_THEME.load(Ordering::Relaxed);
    &THEMES[idx % THEMES.len()]
}

pub fn set_theme_by_id(id: &str) {
    if let Some(pos) = THEMES.iter().position(|t| t.id == id) {
        ACTIVE_THEME.store(pos, Ordering::Relaxed);
    }
}

pub fn bg_primary() -> Rgba {
    rgb(current_theme().bg_primary)
}
pub fn bg_secondary() -> Rgba {
    rgb(current_theme().bg_secondary)
}
pub fn bg_panel() -> Rgba {
    rgb(current_theme().bg_panel)
}
pub fn bg_tertiary() -> Rgba {
    rgb(current_theme().bg_tertiary)
}
pub fn bg_hover() -> Rgba {
    rgb(current_theme().bg_hover)
}
pub fn bg_active_pill() -> Rgba {
    rgb(current_theme().bg_active_pill)
}
pub fn border_color() -> Rgba {
    rgb(current_theme().border_color)
}
pub fn border_subtle() -> Rgba {
    rgb(current_theme().border_subtle)
}
pub fn text_primary() -> Rgba {
    rgb(current_theme().text_primary)
}
pub fn text_secondary() -> Rgba {
    rgb(current_theme().text_secondary)
}
pub fn icon_muted() -> Rgba {
    rgb(current_theme().icon_muted)
}
pub fn accent() -> Rgba {
    rgb(current_theme().accent)
}
pub fn accent_hover() -> Rgba {
    rgb(current_theme().accent_hover)
}
pub fn accent_text() -> Rgba {
    rgb(current_theme().accent_text)
}
pub fn success() -> Rgba {
    rgb(current_theme().success)
}
pub fn warning() -> Rgba {
    rgb(current_theme().warning)
}
pub fn danger() -> Rgba {
    rgb(current_theme().danger)
}
pub fn file_folder() -> Rgba {
    rgb(current_theme().file_folder)
}
pub fn file_code() -> Rgba {
    rgb(current_theme().file_code)
}

// Keep standard terminal colors readable on paper and other light surfaces.
const ANSI_LIGHT: [u32; 16] = [
    0x20_2836, 0xb8_293b, 0x13_7046, 0x92_5b0c, 0x25_54be, 0x8d_4092, 0x06_6976, 0xda_dfe5,
    0x62_6b77, 0xce_3440, 0x0c_8054, 0xa4_6209, 0x26_64d6, 0xa0_399c, 0x00_7986, 0xff_ffff,
];

const ANSI_16: [u32; 16] = [
    0x1b_1917, 0xf1_8483, 0xa1_c28c, 0xeb_bc78, 0x8e_aae2, 0xb9_a0e6, 0x74_bdb3, 0xe6_e0d8,
    0x73_6b63, 0xf6_a09f, 0xb8_d8a3, 0xf5_d397, 0xa9_c1ef, 0xce_b9f2, 0x91_d4cb, 0xf8_f5f0,
];

pub fn vt_color_to_hsla(color: Color, default: Hsla) -> Hsla {
    match color {
        Color::Default => default,
        Color::Idx(idx) => ansi_256(idx).into(),
        Color::Rgb(r, g, b) => {
            let hex = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            rgb(hex).into()
        }
    }
}

fn ansi_256(idx: u8) -> Rgba {
    if usize::from(idx) < ANSI_16.len() {
        let palette = if current_theme().bg_primary >> 16 > 0x90 {
            ANSI_LIGHT
        } else {
            ANSI_16
        };
        return rgb(palette[usize::from(idx)]);
    }
    if idx < 232 {
        let v = idx - 16;
        let r = v / 36;
        let g = (v % 36) / 6;
        let b = v % 6;
        let scale = |c: u8| {
            if c == 0 {
                0_u32
            } else {
                55 + u32::from(c) * 40
            }
        };
        let hex = (scale(r) << 16) | (scale(g) << 8) | scale(b);
        return rgb(hex);
    }
    let g = 8_u32 + u32::from(idx - 232) * 10;
    rgb((g << 16) | (g << 8) | g)
}
