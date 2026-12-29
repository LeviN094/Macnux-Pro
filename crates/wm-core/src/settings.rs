//! Persistent user settings combining macOS `Desktop & Dock` and Pop!_OS COSMIC `Desktop` ergonomics.
//! Supports per-preset profile slots (`macos`, `cosmic`, `dock_only`) so customizing a preset and
//! switching back and forth NEVER loses user adjustments. Saved to `%APPDATA%\MacnuxPro\settings.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::LayoutMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PresetId {
    #[default]
    MacOs,
    Cosmic,
    DockOnly,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum HotCorner {
    Off,
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedApp {
    /// Canonical lowercase app identifier (e.g. `"chrome.exe"` or `"windows terminal"`).
    pub app_id: String,
    /// Friendly display name shown in Dock tooltips and menus.
    pub name: String,
    /// Launch target: either a full `.exe` path or a `shell:AppsFolder\<AUMID>` string.
    pub launch_target: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    /// Adapts glass tint automatically to real behind-window luminance (default).
    #[default]
    Adaptive,
    /// Deep smoked obsidian dark theme across shell chrome and Settings.
    Dark,
    /// Bright frosted pearl light theme across shell chrome and Settings.
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DockIconStyle {
    /// Authentic macOS Tahoe Continuous Superellipse Squircle unification (default).
    #[default]
    MacOsSquircle,
    /// Pure 256px Windows Native Shell icons without squircle backing plates.
    WindowsNative,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockSettings {
    pub enabled: bool,
    /// Icon size in logical pixels (`20..=64`).
    pub icon_size: u32,
    /// Spacing between Dock icons in logical pixels (`4..=16`).
    pub icon_spacing: u32,
    /// Margin from screen edge in logical pixels (`0..=20`).
    pub edge_margin: u32,
    pub position: DockPosition,
    pub avoidance: DockAvoidance,
    /// Opacity percentage (`0..=100`).
    pub opacity: u32,
    /// Capsule corner radius in logical pixels (`8..=28`).
    pub corner_radius: u32,
    /// Enables real Win32 Acrylic Blur-Behind (`ACCENT_ENABLE_ACRYLICBLURBEHIND`).
    pub glass_blur: bool,
    /// Draws a subtle glass border (`false` by default — clean borderless macOS Dock!).
    pub show_border: bool,
    pub hide_native_taskbar: bool,
    pub show_running_indicators: bool,
    /// Hover magnification strength percentage (`0..=100`, 0 = disabled).
    pub magnification: u32,
    /// Shows the Downloads folder shortcut on the right side of the Dock.
    pub show_downloads: bool,
    /// Shows the Recycle Bin shortcut on the right side of the Dock.
    pub show_trash: bool,
    /// Icon aesthetic style (`MacOsSquircle` unified Apple tiles vs `WindowsNative` crisp 256px).
    pub icon_style: DockIconStyle,
    /// User-pinned apps displayed in fixed order on the left zone of the Dock.
    pub pinned_apps: Vec<PinnedApp>,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 42,
            icon_spacing: 7,
            edge_margin: 8,
            position: DockPosition::Bottom,
            avoidance: DockAvoidance::ReserveSpace,
            opacity: 42,
            corner_radius: 20,
            glass_blur: true,
            show_border: false,
            hide_native_taskbar: false,
            show_running_indicators: true,
            magnification: 50,
            show_downloads: true,
            show_trash: true,
            icon_style: DockIconStyle::MacOsSquircle,
            pinned_apps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopBarSettings {
    pub enabled: bool,
    /// Height in logical pixels (`24..=40`).
    pub height: u32,
    /// `false` = macOS Edge-to-Edge, `true` = COSMIC Floating Island.
    pub floating_island: bool,
    /// Opacity percentage (`0..=100`).
    pub opacity: u32,
    /// Enables real Win32 Acrylic Blur-Behind for the Top Menu Bar.
    pub glass_blur: bool,
    pub show_app_name: bool,
    pub show_workspaces: bool,
    pub show_tiling_badge: bool,
    pub show_system_icons: bool,
    pub show_clock: bool,
    pub clock_24h: bool,
    /// Enables the macOS Tahoe Dynamic Island / Live Activity Notch (Spotify, YouTube, HUD toasts).
    pub dynamic_island_enabled: bool,
    /// macOS Tahoe 26.1 Liquid Glass tint mode (`true` = Clear ultra-translucent glass, `false` = Tinted high-contrast glass).
    pub clear_glass: bool,
}

impl Default for TopBarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            height: 28,
            floating_island: false,
            opacity: 72,
            glass_blur: true,
            show_app_name: true,
            show_workspaces: true,
            show_tiling_badge: true,
            show_system_icons: true,
            show_clock: true,
            clock_24h: true,
            dynamic_island_enabled: true,
            clear_glass: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingSettings {
    pub default_layout: LayoutMode,
    /// Outer screen-edge gap in logical pixels (`0..=24`).
    pub outer_gap: u32,
    /// Gap between adjacent tiled windows in logical pixels (`0..=24`).
    pub inner_gap: u32,
    /// Master column width percentage (`45..=70`).
    pub master_ratio: u32,
    /// Screen corner that triggers Mission Control on dwell (`Off` disables Hot Corners).
    pub hot_corner: HotCorner,
    /// Shows the compact header bar (Space mover pills `1 2 3` + `×` close) above Mission Control cards.
    pub mc_show_card_actions: bool,
}

impl Default for TilingSettings {
    fn default() -> Self {
        Self {
            default_layout: LayoutMode::Floating,
            outer_gap: 10,
            inner_gap: 8,
            master_ratio: 55,
            hot_corner: HotCorner::TopLeft,
            mc_show_card_actions: true,
        }
    }
}

/// Snapshot of a single preset's settings (stored per-preset inside `settings.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileSnapshot {
    pub dock: DockSettings,
    pub top_bar: TopBarSettings,
    pub tiling: TilingSettings,
}

impl Default for ProfileSnapshot {
    fn default() -> Self {
        Self::factory(PresetId::MacOs)
    }
}

impl ProfileSnapshot {
    pub fn factory(preset: PresetId) -> Self {
        match preset {
            PresetId::MacOs => Self {
                dock: DockSettings::default(),
                top_bar: TopBarSettings::default(),
                tiling: TilingSettings::default(),
            },
            PresetId::Cosmic => Self {
                dock: DockSettings {
                    enabled: true,
                    icon_size: 36,
                    icon_spacing: 6,
                    edge_margin: 6,
                    position: DockPosition::Bottom,
                    avoidance: DockAvoidance::SmartAutoHide,
                    opacity: 65,
                    corner_radius: 16,
                    glass_blur: true,
                    show_border: false,
                    hide_native_taskbar: true,
                    show_running_indicators: true,
                    magnification: 50,
                    show_downloads: true,
                    show_trash: true,
                    icon_style: DockIconStyle::MacOsSquircle,
                    pinned_apps: Vec::new(),
                },
                top_bar: TopBarSettings {
                    enabled: true,
                    height: 30,
                    floating_island: true,
                    opacity: 78,
                    ..TopBarSettings::default()
                },
                tiling: TilingSettings {
                    default_layout: LayoutMode::AutoTile,
                    outer_gap: 8,
                    inner_gap: 8,
                    master_ratio: 55,
                    hot_corner: HotCorner::TopLeft,
                    mc_show_card_actions: true,
                },
            },
            PresetId::DockOnly => Self {
                dock: DockSettings {
                    enabled: true,
                    icon_size: 44,
                    icon_spacing: 8,
                    edge_margin: 8,
                    position: DockPosition::Bottom,
                    avoidance: DockAvoidance::ReserveSpace,
                    opacity: 42,
                    corner_radius: 22,
                    glass_blur: true,
                    show_border: false,
                    hide_native_taskbar: true,
                    show_running_indicators: true,
                    magnification: 50,
                    show_downloads: true,
                    show_trash: true,
                    icon_style: DockIconStyle::MacOsSquircle,
                    pinned_apps: Vec::new(),
                },
                top_bar: TopBarSettings {
                    enabled: false,
                    ..TopBarSettings::default()
                },
                tiling: TilingSettings::default(),
            },
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.dock.icon_size = self.dock.icon_size.clamp(20, 64);
        self.dock.icon_spacing = self.dock.icon_spacing.clamp(4, 16);
        self.dock.edge_margin = self.dock.edge_margin.clamp(0, 20);
        self.dock.opacity = self.dock.opacity.clamp(0, 100);
        self.dock.corner_radius = self.dock.corner_radius.clamp(8, 28);
        self.dock.magnification = self.dock.magnification.clamp(0, 100);
        // Self-heal any legacy pinned UWP entries that used `applicationframehost.exe` or raw exe names
        for p in &mut self.dock.pinned_apps {
            if p.name.eq_ignore_ascii_case("microsoft.media.player") {
                p.name = "Media Player".into();
            }
            if p.app_id.contains("applicationframehost") {
                p.app_id = format!("uwp:{}", p.name.trim().to_lowercase());
            }
        }
        self.top_bar.height = self.top_bar.height.clamp(24, 40);
        self.top_bar.opacity = self.top_bar.opacity.clamp(0, 100);
        self.tiling.outer_gap = self.tiling.outer_gap.clamp(0, 24);
        self.tiling.inner_gap = self.tiling.inner_gap.clamp(0, 24);
        self.tiling.master_ratio = self.tiling.master_ratio.clamp(45, 70);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedProfiles {
    pub macos: ProfileSnapshot,
    pub cosmic: ProfileSnapshot,
    pub dock_only: ProfileSnapshot,
}

impl Default for SavedProfiles {
    fn default() -> Self {
        Self {
            macos: ProfileSnapshot::factory(PresetId::MacOs),
            cosmic: ProfileSnapshot::factory(PresetId::Cosmic),
            dock_only: ProfileSnapshot::factory(PresetId::DockOnly),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellSettings {
    pub active_preset: PresetId,
    /// Shell visual theme (`Adaptive`, `Dark`, or `Light`).
    pub theme_mode: ThemeMode,
    /// Reduces or snaps spring animations for accessibility / instant response.
    pub reduced_motion: bool,
    /// Optionally hides Windows Desktop shortcut icons for a clean macOS-style desktop (restored on Quit).
    pub hide_desktop_icons: bool,
    pub dock: DockSettings,
    pub top_bar: TopBarSettings,
    pub tiling: TilingSettings,
    pub profiles: SavedProfiles,
}

impl ShellSettings {
    /// Saves the currently active `dock`/`top_bar`/`tiling` into its corresponding preset slot,
    /// then switches `active_preset` to `target` and loads `target`'s saved customizations
    /// while keeping user's `pinned_apps` intact across all presets!
    pub fn switch_preset(&mut self, target: PresetId) {
        let shared_pins = self.dock.pinned_apps.clone();
        self.sync_active_to_profile();
        self.active_preset = target;
        let loaded = match target {
            PresetId::MacOs => self.profiles.macos.clone(),
            PresetId::Cosmic => self.profiles.cosmic.clone(),
            PresetId::DockOnly => self.profiles.dock_only.clone(),
        };
        self.dock = loaded.dock;
        self.dock.pinned_apps = shared_pins;
        self.top_bar = loaded.top_bar;
        self.tiling = loaded.tiling;
    }

    /// Mirrors current `dock`/`top_bar`/`tiling` into the active preset's saved slot so switching
    /// presets later preserves every user adjustment.
    pub fn sync_active_to_profile(&mut self) {
        let snap = ProfileSnapshot {
            dock: self.dock.clone(),
            top_bar: self.top_bar.clone(),
            tiling: self.tiling.clone(),
        }
        .sanitized();
        match self.active_preset {
            PresetId::MacOs => self.profiles.macos = snap,
            PresetId::Cosmic => self.profiles.cosmic = snap,
            PresetId::DockOnly => self.profiles.dock_only = snap,
        }
    }

    /// Resets ALL presets and current settings back to factory macOS Tahoe Default.
    pub fn reset_all_to_factory() -> Self {
        Self {
            active_preset: PresetId::MacOs,
            theme_mode: ThemeMode::Adaptive,
            reduced_motion: false,
            hide_desktop_icons: false,
            dock: DockSettings::default(),
            top_bar: TopBarSettings::default(),
            tiling: TilingSettings::default(),
            profiles: SavedProfiles::default(),
        }
    }

    pub fn sanitized(mut self) -> Self {
        let snap = ProfileSnapshot {
            dock: self.dock,
            top_bar: self.top_bar,
            tiling: self.tiling,
        }
        .sanitized();
        self.dock = snap.dock;
        self.top_bar = snap.top_bar;
        self.tiling = snap.tiling;
        self.profiles.macos = self.profiles.macos.sanitized();
        self.profiles.cosmic = self.profiles.cosmic.sanitized();
        self.profiles.dock_only = self.profiles.dock_only.sanitized();
        self.sync_active_to_profile();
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
            return Self::reset_all_to_factory();
        };
        toml::from_str::<Self>(&content)
            .unwrap_or_else(|_| Self::reset_all_to_factory())
            .sanitized()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let mut copy = self.clone();
        copy.sync_active_to_profile();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        let encoded = toml::to_string_pretty(&copy).map_err(|e| e.to_string())?;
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
        let mut s = ShellSettings::reset_all_to_factory();
        s.switch_preset(PresetId::Cosmic);
        s.dock.icon_size = 999; // Should clamp to 64
        s.dock.icon_spacing = 0; // Should clamp to 4
        s.dock.edge_margin = 99; // Should clamp to 20
        s.top_bar.height = 10; // Should clamp to 24
        s.top_bar.clock_24h = false;
        s.tiling.master_ratio = 80; // Should clamp to 70
        s.tiling.hot_corner = HotCorner::TopRight;

        let raw = toml::to_string_pretty(&s).unwrap();
        let parsed = toml::from_str::<ShellSettings>(&raw).unwrap().sanitized();

        assert_eq!(parsed.active_preset, PresetId::Cosmic);
        assert_eq!(parsed.dock.icon_size, 64);
        assert_eq!(parsed.dock.icon_spacing, 4);
        assert_eq!(parsed.dock.edge_margin, 20);
        assert_eq!(parsed.top_bar.height, 24);
        assert!(!parsed.top_bar.clock_24h);
        assert_eq!(parsed.tiling.master_ratio, 70);
        assert_eq!(parsed.tiling.hot_corner, HotCorner::TopRight);
    }

    #[test]
    fn switching_presets_preserves_per_preset_user_customizations() {
        let mut s = ShellSettings::reset_all_to_factory();
        assert_eq!(s.active_preset, PresetId::MacOs);
        // Customize macOS preset
        s.dock.icon_size = 24;
        s.top_bar.height = 25;

        // Switch to COSMIC and customize it too
        s.switch_preset(PresetId::Cosmic);
        assert_eq!(s.active_preset, PresetId::Cosmic);
        assert_eq!(s.dock.icon_size, 36);
        s.dock.icon_size = 30;

        // Switch back to macOS -> customizations MUST be preserved!
        s.switch_preset(PresetId::MacOs);
        assert_eq!(s.dock.icon_size, 24);
        assert_eq!(s.top_bar.height, 25);

        // Switch back to COSMIC -> customizations MUST be preserved!
        s.switch_preset(PresetId::Cosmic);
        assert_eq!(s.dock.icon_size, 30);
    }

    #[test]
    fn pinned_apps_roundtrip_toml() {
        let mut s = ShellSettings::reset_all_to_factory();
        s.dock.pinned_apps.push(PinnedApp {
            app_id: "chrome.exe".into(),
            name: "Google Chrome".into(),
            launch_target: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".into(),
        });
        let raw = toml::to_string_pretty(&s).unwrap();
        let parsed = toml::from_str::<ShellSettings>(&raw).unwrap();
        assert_eq!(parsed.dock.pinned_apps.len(), 1);
        assert_eq!(parsed.dock.pinned_apps[0].app_id, "chrome.exe");
    }
}
