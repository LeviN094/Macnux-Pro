//! Macnux Pro Central Design System — "macOS Tahoe Refined Liquid Glass"
//!
//! Single source of truth for:
//! - Color Tokens (`Dark`, `Light`, `Adaptive` with WCAG-verified contrast)
//! - Typography (`FONT_REGULAR`, `FONT_SEMIBOLD`, `TypeScale`)
//! - 4px-based Spacing Scale (`SP_1..SP_8`)
//! - Shape System (consistent corner radii across Windows, Popovers, Dock, Cards, Controls)
//! - Material System (`LiquidGlass`, `LightGlass`, `DarkGlass`, `SolidSurface`, `ElevatedSurface`, `FloatingPopover`)

use iced::font::{Font, Weight};
use iced::widget::{button, container};
use iced::{Background, Border, Color, Shadow, Theme, Vector};
use wm_core::settings::ThemeMode;

// ---------------------------------------------------------------------------
// B. Typography Tokens
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub const FONT_REGULAR: Font = Font::DEFAULT;

pub const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

#[allow(dead_code)]
pub const FONT_BOLD: Font = Font {
    weight: Weight::Bold,
    ..Font::DEFAULT
};

#[allow(dead_code)]
pub mod type_scale {
    pub const XS: f32 = 10.0;
    pub const SM: f32 = 11.0;
    pub const BODY: f32 = 12.0;
    pub const SUBHEAD: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
    pub const HEADING: f32 = 18.0;
    pub const DISPLAY: f32 = 24.0;
}

// ---------------------------------------------------------------------------
// C. 4px-Based Spacing Scale
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub mod spacing {
    pub const SP_1: f32 = 4.0;
    pub const SP_2: f32 = 8.0;
    pub const SP_3: f32 = 12.0;
    pub const SP_4: f32 = 16.0;
    pub const SP_5: f32 = 20.0;
    pub const SP_6: f32 = 24.0;
    pub const SP_8: f32 = 32.0;
}

// ---------------------------------------------------------------------------
// D. Shape System (Standardized Corner Radii)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
pub mod shape {
    pub const WINDOW: f32 = 14.0;
    pub const POPOVER: f32 = 20.0;
    pub const DOCK: f32 = 20.0;
    pub const CARD: f32 = 12.0;
    pub const BUTTON: f32 = 8.0;
    pub const CONTROL: f32 = 8.0;
    pub const ICON_CONTAINER: f32 = 10.0;
    pub const PILL: f32 = 999.0;
}

// ---------------------------------------------------------------------------
// A. Color Tokens (Dark, Light, Adaptive)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct Palette {
    pub is_dark: bool,
    // Text hierarchy
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub text_disabled: Color,
    pub text_on_accent: Color,
    // Surfaces
    pub bg_window: Color,
    pub bg_sidebar: Color,
    pub surface_card: Color,
    pub surface_elevated: Color,
    pub surface_hover: Color,
    pub glass_base: Color,
    // Borders & Separators
    pub border_subtle: Color,
    pub border_specular: Color,
    pub separator: Color,
    // Semantic Accents
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_text: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,
    pub danger_surface: Color,
}

impl Palette {
    /// Refined macOS Tahoe Dark Vibrancy Palette (WCAG AA/AAA over dark & light backdrops).
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            text_primary: Color::WHITE,
            text_secondary: Color::from_rgba(235.0 / 255.0, 235.0 / 255.0, 245.0 / 255.0, 0.82),
            text_tertiary: Color::from_rgba(235.0 / 255.0, 235.0 / 255.0, 245.0 / 255.0, 0.62),
            text_disabled: Color::from_rgba(235.0 / 255.0, 235.0 / 255.0, 245.0 / 255.0, 0.34),
            text_on_accent: Color::WHITE,
            bg_window: Color::from_rgb(24.0 / 255.0, 27.0 / 255.0, 35.0 / 255.0),
            bg_sidebar: Color::from_rgb(19.0 / 255.0, 22.0 / 255.0, 29.0 / 255.0),
            surface_card: Color::from_rgba(38.0 / 255.0, 42.0 / 255.0, 54.0 / 255.0, 0.76),
            surface_elevated: Color::from_rgba(48.0 / 255.0, 53.0 / 255.0, 68.0 / 255.0, 0.88),
            surface_hover: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            glass_base: Color::from_rgb(20.0 / 255.0, 22.0 / 255.0, 30.0 / 255.0),
            border_subtle: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            border_specular: Color::from_rgba(1.0, 1.0, 1.0, 0.24),
            separator: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            accent: Color::from_rgb(10.0 / 255.0, 132.0 / 255.0, 1.0),
            accent_hover: Color::from_rgb(42.0 / 255.0, 152.0 / 255.0, 1.0),
            accent_text: Color::from_rgb(100.0 / 255.0, 210.0 / 255.0, 1.0),
            success: Color::from_rgb(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0),
            warning: Color::from_rgb(1.0, 159.0 / 255.0, 10.0 / 255.0),
            danger: Color::from_rgb(1.0, 69.0 / 255.0, 58.0 / 255.0),
            danger_surface: Color::from_rgba(1.0, 69.0 / 255.0, 58.0 / 255.0, 0.48),
        }
    }

    /// Refined macOS Tahoe Frosted Light Palette (high contrast charcoal ink over bright pearl glass).
    #[allow(dead_code)]
    pub const fn light() -> Self {
        Self {
            is_dark: false,
            text_primary: Color::from_rgb(22.0 / 255.0, 25.0 / 255.0, 34.0 / 255.0),
            text_secondary: Color::from_rgba(32.0 / 255.0, 36.0 / 255.0, 48.0 / 255.0, 0.78),
            text_tertiary: Color::from_rgba(44.0 / 255.0, 48.0 / 255.0, 62.0 / 255.0, 0.58),
            text_disabled: Color::from_rgba(44.0 / 255.0, 48.0 / 255.0, 62.0 / 255.0, 0.32),
            text_on_accent: Color::WHITE,
            bg_window: Color::from_rgb(242.0 / 255.0, 244.0 / 255.0, 248.0 / 255.0),
            bg_sidebar: Color::from_rgb(232.0 / 255.0, 236.0 / 255.0, 243.0 / 255.0),
            surface_card: Color::from_rgba(1.0, 1.0, 1.0, 0.80),
            surface_elevated: Color::from_rgba(1.0, 1.0, 1.0, 0.94),
            surface_hover: Color::from_rgba(18.0 / 255.0, 24.0 / 255.0, 38.0 / 255.0, 0.08),
            glass_base: Color::from_rgb(244.0 / 255.0, 246.0 / 255.0, 252.0 / 255.0),
            border_subtle: Color::from_rgba(18.0 / 255.0, 24.0 / 255.0, 38.0 / 255.0, 0.14),
            border_specular: Color::from_rgba(1.0, 1.0, 1.0, 0.85),
            separator: Color::from_rgba(18.0 / 255.0, 24.0 / 255.0, 38.0 / 255.0, 0.10),
            accent: Color::from_rgb(0.0, 122.0 / 255.0, 1.0),
            accent_hover: Color::from_rgb(0.0, 102.0 / 255.0, 224.0 / 255.0),
            accent_text: Color::from_rgb(0.0, 102.0 / 255.0, 214.0 / 255.0),
            success: Color::from_rgb(40.0 / 255.0, 180.0 / 255.0, 74.0 / 255.0),
            warning: Color::from_rgb(230.0 / 255.0, 134.0 / 255.0, 0.0),
            danger: Color::from_rgb(228.0 / 255.0, 52.0 / 255.0, 44.0 / 255.0),
            danger_surface: Color::from_rgba(228.0 / 255.0, 52.0 / 255.0, 44.0 / 255.0, 0.16),
        }
    }

    /// Resolves the active palette for a given `ThemeMode`.
    #[allow(dead_code)]
    pub fn resolve(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark | ThemeMode::Adaptive => Self::dark(),
        }
    }
}

// ---------------------------------------------------------------------------
// E. Material System
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Material {
    LiquidGlass,
    LightGlass,
    DarkGlass,
    SolidSurface,
    ElevatedSurface,
    FloatingPopover,
}

/// Computes adaptive glass opacity so text remains legible over bright (`luma >= 140`),
/// mid-tone (`90..139`), and dark (`< 90`) wallpapers & windows.
pub fn adaptive_glass_alpha(clear_glass: bool, backdrop_luma: u8, is_dark: bool) -> f32 {
    if !is_dark {
        return match (clear_glass, backdrop_luma) {
            (true, 0..=110) => 0.86,
            (false, 0..=110) => 0.92,
            (true, _) => 0.78,
            (false, _) => 0.88,
        };
    }
    match (clear_glass, backdrop_luma) {
        (true, 140..=255) => 0.76,
        (false, 140..=255) => 0.86,
        (true, 90..=139) => 0.66,
        (false, 90..=139) => 0.78,
        (true, _) => 0.56,
        (false, _) => 0.70,
    }
}

#[allow(dead_code)]
pub fn material_container_style(
    material: Material,
    palette: Palette,
    radius: f32,
    clear_glass: bool,
    backdrop_luma: u8,
) -> impl Fn(&Theme) -> container::Style {
    move |_t: &Theme| match material {
        Material::LiquidGlass | Material::FloatingPopover => {
            let a = adaptive_glass_alpha(clear_glass, backdrop_luma, palette.is_dark);
            container::Style {
                background: Some(Background::Color(Color {
                    a,
                    ..palette.glass_base
                })),
                border: Border {
                    color: palette.border_subtle,
                    width: 1.0,
                    radius: radius.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, if palette.is_dark { 0.42 } else { 0.18 }),
                    offset: Vector::new(0.0, 8.0),
                    blur_radius: 24.0,
                },
                ..Default::default()
            }
        }
        Material::LightGlass => container::Style {
            background: Some(Background::Color(Color::from_rgba(0.96, 0.97, 0.99, 0.80))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.65),
                width: 0.9,
                radius: radius.into(),
            },
            ..Default::default()
        },
        Material::DarkGlass => container::Style {
            background: Some(Background::Color(Color::from_rgba(
                20.0 / 255.0,
                22.0 / 255.0,
                30.0 / 255.0,
                0.78,
            ))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                width: 0.9,
                radius: radius.into(),
            },
            ..Default::default()
        },
        Material::SolidSurface => container::Style {
            background: Some(Background::Color(palette.surface_card)),
            border: Border {
                color: palette.border_subtle,
                width: 0.9,
                radius: radius.into(),
            },
            ..Default::default()
        },
        Material::ElevatedSurface => container::Style {
            background: Some(Background::Color(palette.surface_elevated)),
            border: Border {
                color: palette.border_subtle,
                width: 0.9,
                radius: radius.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.22),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            ..Default::default()
        },
    }
}

#[allow(dead_code)]
pub fn ghost_button_style(palette: Palette, radius: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                palette.surface_hover
            } else {
                Color::TRANSPARENT
            })),
            text_color: palette.text_primary,
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_glass_increases_opacity_over_bright_backdrops() {
        let dark_bg = adaptive_glass_alpha(false, 40, true);
        let bright_bg = adaptive_glass_alpha(false, 220, true);
        assert!(bright_bg > dark_bg);
    }

    #[test]
    fn spacing_scale_is_strictly_4px_multiples() {
        for s in [
            spacing::SP_1,
            spacing::SP_2,
            spacing::SP_3,
            spacing::SP_4,
            spacing::SP_5,
            spacing::SP_6,
            spacing::SP_8,
        ] {
            assert_eq!((s as u32) % 4, 0);
        }
    }
}
