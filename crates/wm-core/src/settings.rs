//! Persistent user settings combining macOS `Desktop & Dock` and Pop!_OS COSMIC `Desktop` ergonomics.
//! Saved cleanly to `%APPDATA%\MacnuxPro\settings.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::LayoutMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockPosition {
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockAvoidance {
    /// Reserves desktop work area so maximized apps never overlap the Dock.
    ReserveSpace,
    /// Lets maximized apps fill the screen; Dock hides smoothly and reappears on edge hover.
    SmartAutoHide,
    /// Dock always floats on top of windows.
    AlwaysFloat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockSettings {
    pub enabled: bool,
    /// Icon size in logical pixels (`32..=64`).
    pub icon_size: u32,
    pub position: DockPosition,
    pub avoidance: DockAvoidance,
    /// Opacity percentage (`40..=100`).
    pub opacity: u32,
    /// Capsule corner radius in logical pixels (`8..=28`).
    pub corner_radius: u32,
    pub hide_native_taskbar: bool,
    pub show_running_indicators: bool,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 42,
            position: DockPosition::Bottom,
            avoidance: DockAvoidance::ReserveSpace,
            opacity: 88,
            corner_radius: 20,
            hide_native_taskbar: false,
            show_running_indicators: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TopBarSettings {
    pub enabled: bool,
    /// Height in logical pixels (`24..=40`).
    pub height: u32,
    /// `false` = macOS Edge-to-Edge, `true` = COSMIC Floating Island.
    pub floating_island: bool,
    /// Opacity percentage (`40..=100`).
    pub opacity: u32,
}

impl Default for TopBarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 28,
            floating_island: false,
            opacity: 92,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingSettings {
    pub default_layout: LayoutMode,
    /// Outer screen-edge gap in logical pixels (`0..=24`).
    pub outer_gap: u32,
    /// Gap between adjacent tiled windows in logical pixels (`0..=24`).
    pub inner_gap: u32,
    /// Master column width percentage (`45..=70`).
    pub master_ratio: u32,
    pub hot_corner_enabled: bool,
}

impl Default for TilingSettings {
    fn default() -> Self {
        Self {
            default_layout: LayoutMode::Floating,
            outer_gap: 10,
            inner_gap: 8,
            master_ratio: 55,
            hot_corner_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellSettings {
    pub dock: DockSettings,
    pub top_bar: TopBarSettings,
    pub tiling: TilingSettings,
}

impl ShellSettings {
    /// Preset 1: macOS Tahoe Default — Edge-to-edge 28px Menu Bar + 42px Icon Dock (Reserve Space).
    pub fn macos_tahoe_default() -> Self {
        Self {
            dock: DockSettings {
                enabled: true,
                icon_size: 42,
                position: DockPosition::Bottom,
                avoidance: DockAvoidance::ReserveSpace,
                opacity: 88,
                corner_radius: 20,
                hide_native_taskbar: false,
                show_running_indicators: true,
            },
            top_bar: TopBarSettings {
                enabled: true,
                height: 28,
                floating_island: false,
                opacity: 92,
            },
            tiling: TilingSettings {
                default_layout: LayoutMode::Floating,
                outer_gap: 10,
                inner_gap: 8,
                master_ratio: 55,
                hot_corner_enabled: true,
            },
        }
    }

    /// Preset 2: Pop!_OS COSMIC Pro — Floating Island Top Bar + Auto-Tile by default + Compact Dock.
    pub fn cosmic_pro() -> Self {
        Self {
            dock: DockSettings {
                enabled: true,
                icon_size: 36,
                position: DockPosition::Bottom,
                avoidance: DockAvoidance::SmartAutoHide,
                opacity: 90,
                corner_radius: 16,
                hide_native_taskbar: true,
                show_running_indicators: true,
            },
            top_bar: TopBarSettings {
                enabled: true,
                height: 30,
                floating_island: true,
                opacity: 92,
            },
            tiling: TilingSettings {
                default_layout: LayoutMode::AutoTile,
                outer_gap: 8,
                inner_gap: 8,
                master_ratio: 55,
                hot_corner_enabled: true,
            },
        }
    }

    /// Preset 3: Dock-Only Minimal — Hides Top Bar (100% native top screen space), keeps Liquid Glass Dock.
    pub fn dock_only_minimal() -> Self {
        Self {
            dock: DockSettings {
                enabled: true,
                icon_size: 44,
                position: DockPosition::Bottom,
                avoidance: DockAvoidance::ReserveSpace,
                opacity: 90,
                corner_radius: 22,
                hide_native_taskbar: true,
                show_running_indicators: true,
            },
            top_bar: TopBarSettings {
                enabled: false,
                height: 28,
                floating_island: false,
                opacity: 92,
            },
            tiling: TilingSettings {
                default_layout: LayoutMode::Floating,
                outer_gap: 10,
                inner_gap: 8,
                master_ratio: 55,
                hot_corner_enabled: true,
            },
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.dock.icon_size = self.dock.icon_size.clamp(32, 64);
        self.dock.opacity = self.dock.opacity.clamp(40, 100);
        self.dock.corner_radius = self.dock.corner_radius.clamp(8, 28);
        self.top_bar.height = self.top_bar.height.clamp(24, 40);
        self.top_bar.opacity = self.top_bar.opacity.clamp(40, 100);
        self.tiling.outer_gap = self.tiling.outer_gap.clamp(0, 24);
        self.tiling.inner_gap = self.tiling.inner_gap.clamp(0, 24);
        self.tiling.master_ratio = self.tiling.master_ratio.clamp(45, 70);
        self
    }

    /// Default config location: `%APPDATA%\MacnuxPro\settings.toml`.
    pub fn default_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("MacnuxPro").join("settings.toml")
        } else {
            PathBuf::from("settings.toml")
        }
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str::<Self>(&content)
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let encoded = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, encoded).map_err(|e| e.to_string())
    }

    pub fn load() -> Self {
        Self::load_from(&Self::default_path())
    }

    pub fn save(&self) {
        let _ = self.save_to(&Self::default_path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_toml_roundtrip_and_sanitization() {
        let mut s = ShellSettings::cosmic_pro();
        s.dock.icon_size = 999; // Should clamp to 64
        s.top_bar.height = 10; // Should clamp to 24
        s.tiling.master_ratio = 80; // Should clamp to 70

        let raw = toml::to_string_pretty(&s).unwrap();
        let parsed = toml::from_str::<ShellSettings>(&raw).unwrap().sanitized();

        assert_eq!(parsed.dock.icon_size, 64);
        assert_eq!(parsed.top_bar.height, 24);
        assert_eq!(parsed.tiling.master_ratio, 70);
        assert_eq!(parsed.dock.avoidance, DockAvoidance::SmartAutoHide);
        assert_eq!(parsed.tiling.default_layout, LayoutMode::AutoTile);
    }

    #[test]
    fn presets_are_valid_and_within_bounds() {
        for p in [
            ShellSettings::macos_tahoe_default(),
            ShellSettings::cosmic_pro(),
            ShellSettings::dock_only_minimal(),
        ] {
            let s = p.clone().sanitized();
            assert_eq!(s.dock.icon_size, p.dock.icon_size);
            assert_eq!(s.top_bar.height, p.top_bar.height);
            assert_eq!(s.tiling.master_ratio, p.tiling.master_ratio);
        }
    }
}
