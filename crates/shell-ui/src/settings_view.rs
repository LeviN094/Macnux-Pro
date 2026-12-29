//! Authentic macOS `System Settings` × Pop!_OS `COSMIC Settings` Split-View UI.
//! - Draggable top header + macOS red traffic-light close button
//! - Pure-vector colored macOS sidebar icons (zero missing-glyph boxes on Win10)
//! - Zero-lag live sliders (`on_change` previews immediately; `on_release` commits AppBar work area)
//! - Smart dependent sections (hides child controls when parent toggle is off)
//! - Live `Active` preset badge + `General` tab (`Start with Windows`, Reset, Open Config, System Info)

use iced::font::Font;
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, slider, text, Space,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use crate::theme::FONT_SEMIBOLD;
use wm_core::settings::{
    DockAvoidance, DockIconStyle, DockPosition, HotCorner, PresetId, ShellSettings, ThemeMode,
};
use wm_core::LayoutMode;

pub const SETTINGS_WINDOW_TITLE: &str = "Macnux Pro — Settings";
pub const SETTINGS_W: f32 = 800.0;
pub const SETTINGS_H: f32 = 560.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Dock,
    TopBar,
    Tiling,
    PresetsAndShortcuts,
    General,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    SelectTab(SettingsTab),
    DragWindow,
    CommitWorkArea,
    DockEnabled(bool),
    DockIconSize(u32),
    DockIconSpacing(u32),
    DockEdgeMargin(u32),
    DockPosition(DockPosition),
    DockAvoidance(DockAvoidance),
    DockOpacity(u32),
    DockCornerRadius(u32),
    DockGlassBlur(bool),
    DockShowBorder(bool),
    DockHideNativeTaskbar(bool),
    DockShowIndicators(bool),
    DockMagnification(u32),
    DockShowDownloads(bool),
    DockShowTrash(bool),
    DockIconStyle(DockIconStyle),
    OpenCustomIconsFolder,
    DockUnpinApp(String),
    DockMovePinned(String, isize),
    TopBarEnabled(bool),
    TopBarHeight(u32),
    TopBarFloating(bool),
    TopBarOpacity(u32),
    TopBarGlassBlur(bool),
    TopBarClearGlass(bool),
    TopBarShowAppName(bool),
    TopBarShowWorkspaces(bool),
    TopBarShowTilingBadge(bool),
    TopBarShowSystemIcons(bool),
    TopBarShowClock(bool),
    TopBarClock24h(bool),
    TopBarDynamicIsland(bool),
    DefaultLayout(LayoutMode),
    OuterGap(u32),
    InnerGap(u32),
    MasterRatio(u32),
    HotCorner(HotCorner),
    McShowCardActions(bool),
    ApplyPresetMacOs,
    ApplyPresetCosmic,
    ApplyPresetDockOnly,
    ToggleLaunchAtStartup(bool),
    SetThemeMode(ThemeMode),
    SetReducedMotion(bool),
    SetHideDesktopIcons(bool),
    RelaunchAsAdmin,
    OpenConfigFolder,
    RestoreNativeDesktop,
    ResetDefaults,
    Minimize,
    Close,
}

pub struct SettingsViewContext<'a> {
    pub tab: SettingsTab,
    pub settings: &'a ShellSettings,
    pub launch_at_startup: bool,
    pub is_elevated: bool,
    pub os_info: &'a str,
    pub config_path: &'a str,
}

pub fn view_settings<'a, M: Clone + 'a>(
    ctx: SettingsViewContext<'a>,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let tab = ctx.tab;
    let s = ctx.settings;

    // Top-left macOS traffic-light close button + draggable brand header
    let close_dot = button(Space::new(12.0, 12.0))
        .padding(0)
        .style(|_t: &Theme, status| {
            let bg = if matches!(status, button::Status::Hovered) {
                Color::from_rgb8(255, 118, 110)
            } else {
                Color::from_rgb8(255, 95, 87)
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    color: Color::from_rgba8(0, 0, 0, 0.25),
                    width: 0.5,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(map_msg(SettingsMsg::Close));

    let minimize_dot = button(Space::new(12.0, 12.0))
        .padding(0)
        .style(|_t: &Theme, status| {
            let bg = if matches!(status, button::Status::Hovered) {
                Color::from_rgb8(255, 206, 84)
            } else {
                Color::from_rgb8(254, 188, 46)
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    color: Color::from_rgba8(0, 0, 0, 0.25),
                    width: 0.5,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(map_msg(SettingsMsg::Minimize));

    let passive_dot = |c: Color| {
        container(Space::new(12.0, 12.0)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border {
                color: Color::from_rgba8(0, 0, 0, 0.22),
                width: 0.5,
                radius: 6.0.into(),
            },
            ..Default::default()
        })
    };

    let sidebar_drag_header = mouse_area(
        row![
            close_dot,
            minimize_dot,
            passive_dot(Color::from_rgba8(40, 200, 64, 0.45)),
            Space::with_width(Length::Fixed(6.0)),
            text("Macnux Pro")
                .size(13)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba8(245, 248, 255, 0.94)),
            Space::with_width(Length::Fill),
        ]
        .spacing(7)
        .padding([16, 14])
        .align_y(Alignment::Center),
    )
    .on_press(map_msg(SettingsMsg::DragWindow));

    let sidebar_nav = column![
        sidebar_item(
            "Dock (Taskbar)",
            tab == SettingsTab::Dock,
            Color::from_rgb8(10, 132, 255),
            SidebarGlyph::Dock,
            map_msg(SettingsMsg::SelectTab(SettingsTab::Dock)),
        ),
        sidebar_item(
            "Top Bar (Panel)",
            tab == SettingsTab::TopBar,
            Color::from_rgb8(94, 92, 230),
            SidebarGlyph::TopBar,
            map_msg(SettingsMsg::SelectTab(SettingsTab::TopBar)),
        ),
        sidebar_item(
            "Spaces & Tiling",
            tab == SettingsTab::Tiling,
            Color::from_rgb8(255, 159, 10),
            SidebarGlyph::Tiling,
            map_msg(SettingsMsg::SelectTab(SettingsTab::Tiling)),
        ),
        sidebar_item(
            "Presets & Keys",
            tab == SettingsTab::PresetsAndShortcuts,
            Color::from_rgb8(48, 176, 199),
            SidebarGlyph::Presets,
            map_msg(SettingsMsg::SelectTab(SettingsTab::PresetsAndShortcuts)),
        ),
        sidebar_item(
            "General",
            tab == SettingsTab::General,
            Color::from_rgb8(120, 128, 144),
            SidebarGlyph::General,
            map_msg(SettingsMsg::SelectTab(SettingsTab::General)),
        ),
        Space::with_height(Length::Fill),
        text("Auto-saved · Alt + ,")
            .size(11)
            .color(Color::from_rgba8(185, 198, 222, 0.50)),
    ]
    .spacing(5)
    .padding(iced::Padding {
        top: 2.0,
        right: 12.0,
        bottom: 14.0,
        left: 12.0,
    });

    let sidebar = container(column![sidebar_drag_header, sidebar_nav])
        .width(Length::Fixed(226.0))
        .height(Length::Fill)
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb8(24, 28, 38))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.10),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });

    // Right Detail Pane
    let (heading, body): (&str, Element<'a, M>) = match tab {
        SettingsTab::Dock => ("Dock (Taskbar)", view_dock_tab(s, map_msg)),
        SettingsTab::TopBar => ("Top Bar (Panel)", view_top_bar_tab(s, map_msg)),
        SettingsTab::Tiling => ("Mission Control & Tiling", view_tiling_tab(s, map_msg)),
        SettingsTab::PresetsAndShortcuts => {
            ("Presets & Shortcuts", view_presets_tab(s, map_msg))
        }
        SettingsTab::General => ("General", view_general_tab(&ctx, map_msg)),
    };

    // Entire detail header title area is draggable (just like macOS System Settings!)
    let drag_title = mouse_area(
        row![
            text(heading)
                .size(18)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
            Space::with_width(Length::Fill),
        ]
        .align_y(Alignment::Center),
    )
    .on_press(map_msg(SettingsMsg::DragWindow));

    let header = row![
        drag_title,
        button(text("Done").size(12).font(FONT_SEMIBOLD).color(Color::WHITE))
            .padding([5, 16])
            .style(primary_btn_style)
            .on_press(map_msg(SettingsMsg::Close)),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let detail = container(
        column![
            header,
            Space::with_height(Length::Fixed(12.0)),
            scrollable(body).height(Length::Fill),
        ]
        .padding([16, 22]),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgb8(32, 36, 48))),
        ..Default::default()
    });

    let top_specular = container(Space::new(Length::Fill, 1.0)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
        ..Default::default()
    });

    container(column![top_specular, row![sidebar, detail]])
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(18, 22, 32, 1.0))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.22),
                width: 1.0,
                radius: 16.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn view_dock_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let d = &s.dock;
    let master_toggle = inset_card(toggle_row(
        "Show Liquid Glass Dock",
        Some("Floating macOS-style app launcher & window switcher"),
        d.enabled,
        map_msg(SettingsMsg::DockEnabled(!d.enabled)),
    ));

    if !d.enabled {
        return column![
            section_label("DOCK"),
            master_toggle,
            info_banner(
                "Dock is currently hidden. Enable Show Liquid Glass Dock above to configure icon size, position, spacing, and window avoidance.",
            ),
        ]
        .spacing(10)
        .into();
    }

    let avoidance_hint = match d.avoidance {
        DockAvoidance::ReserveSpace => {
            "Maximized windows snap cleanly above the Dock (zero overlap)."
        }
        DockAvoidance::SmartAutoHide => {
            "Dock automatically dodges overlapping windows; move cursor to edge to reveal."
        }
        DockAvoidance::AlwaysFloat => {
            "Dock stays floating on top of all windows without reserving screen space."
        }
    };

    let card_layout = inset_card(
        column![
            slider_row_release(
                "Icon Size",
                format!("{} px", d.icon_size),
                20..=64,
                d.icon_size,
                move |v| map_msg(SettingsMsg::DockIconSize(v)),
                map_msg(SettingsMsg::CommitWorkArea),
            ),
            hairline(),
            slider_row(
                "Icon Spacing",
                format!("{} px", d.icon_spacing),
                4..=16,
                d.icon_spacing,
                move |v| map_msg(SettingsMsg::DockIconSpacing(v)),
            ),
            hairline(),
            slider_row(
                "Hover Magnification",
                if d.magnification == 0 {
                    "Off".into()
                } else {
                    format!("{}%", d.magnification)
                },
                0..=100,
                d.magnification,
                move |v| map_msg(SettingsMsg::DockMagnification(v)),
            ),
            hairline(),
            slider_row_release(
                "Screen Edge Margin",
                format!("{} px", d.edge_margin),
                0..=20,
                d.edge_margin,
                move |v| map_msg(SettingsMsg::DockEdgeMargin(v)),
                map_msg(SettingsMsg::CommitWorkArea),
            ),
            hairline(),
            segmented_row(
                "Position on Screen",
                None,
                vec![
                    ("Bottom", d.position == DockPosition::Bottom, map_msg(SettingsMsg::DockPosition(DockPosition::Bottom))),
                    ("Left", d.position == DockPosition::Left, map_msg(SettingsMsg::DockPosition(DockPosition::Left))),
                    ("Right", d.position == DockPosition::Right, map_msg(SettingsMsg::DockPosition(DockPosition::Right))),
                ],
            ),
            hairline(),
            segmented_row(
                "Window Avoidance",
                Some(avoidance_hint),
                vec![
                    ("Reserve Space", d.avoidance == DockAvoidance::ReserveSpace, map_msg(SettingsMsg::DockAvoidance(DockAvoidance::ReserveSpace))),
                    ("Auto-Hide", d.avoidance == DockAvoidance::SmartAutoHide, map_msg(SettingsMsg::DockAvoidance(DockAvoidance::SmartAutoHide))),
                    ("Always Float", d.avoidance == DockAvoidance::AlwaysFloat, map_msg(SettingsMsg::DockAvoidance(DockAvoidance::AlwaysFloat))),
                ],
            ),
        ]
        .spacing(10),
    );

    let card_appearance = inset_card(
        column![
            slider_row(
                "Background Opacity",
                format!("{}%", d.opacity),
                0..=100,
                d.opacity,
                move |v| map_msg(SettingsMsg::DockOpacity(v)),
            ),
            hairline(),
            segmented_row(
                "Dock Icon Style",
                Some("Built-in macOS theme for Explorer/Terminal/Notes/Downloads/Trash + Apple Squircle, or Windows Native 256px"),
                vec![
                    ("macOS Squircle", d.icon_style == DockIconStyle::MacOsSquircle, map_msg(SettingsMsg::DockIconStyle(DockIconStyle::MacOsSquircle))),
                    ("Windows Native", d.icon_style == DockIconStyle::WindowsNative, map_msg(SettingsMsg::DockIconStyle(DockIconStyle::WindowsNative))),
                ],
            ),
            hairline(),
            row![
                column![
                    text("Custom Icon Pack Folder")
                        .size(13)
                        .color(Color::from_rgba8(244, 247, 255, 0.94)),
                    text("Drop any macosicons.com PNG (e.g. finder.png, chrome.png, trash.png) here to override")
                        .size(11)
                        .color(Color::from_rgba8(180, 194, 220, 0.66)),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    text("Open Icons Folder")
                        .size(12)
                        .font(FONT_SEMIBOLD)
                        .color(Color::WHITE),
                )
                .padding([6, 12])
                .style(secondary_btn_style)
                .on_press(map_msg(SettingsMsg::OpenCustomIconsFolder)),
            ]
            .align_y(Alignment::Center),
            hairline(),
            toggle_row(
                "Liquid Glass Blur (Win32 Acrylic)",
                Some("Real frosted glass refraction behind the Dock (turn off + 0% opacity for pure floating icons)"),
                d.glass_blur,
                map_msg(SettingsMsg::DockGlassBlur(!d.glass_blur)),
            ),
            hairline(),
            toggle_row(
                "Subtle Glass Border",
                Some("Off by default for authentic borderless macOS Dock"),
                d.show_border,
                map_msg(SettingsMsg::DockShowBorder(!d.show_border)),
            ),
            hairline(),
            slider_row(
                "Corner Radius",
                format!("{} px", d.corner_radius),
                8..=28,
                d.corner_radius,
                move |v| map_msg(SettingsMsg::DockCornerRadius(v)),
            ),
            hairline(),
            toggle_row(
                "Show running app indicators",
                Some("Subtle glow dots beneath open apps (wider pill for multiple windows)"),
                d.show_running_indicators,
                map_msg(SettingsMsg::DockShowIndicators(!d.show_running_indicators)),
            ),
            hairline(),
            toggle_row(
                "Show Downloads folder in Dock",
                Some("Quick macOS-style Downloads shortcut next to Recycle Bin"),
                d.show_downloads,
                map_msg(SettingsMsg::DockShowDownloads(!d.show_downloads)),
            ),
            hairline(),
            toggle_row(
                "Show Recycle Bin in Dock",
                None,
                d.show_trash,
                map_msg(SettingsMsg::DockShowTrash(!d.show_trash)),
            ),
            hairline(),
            toggle_row(
                "Hide native Windows Taskbar",
                Some("Safely hides Shell_TrayWnd and auto-restores on exit or crash"),
                d.hide_native_taskbar,
                map_msg(SettingsMsg::DockHideNativeTaskbar(!d.hide_native_taskbar)),
            ),
        ]
        .spacing(10),
    );

    let mut page = column![
        section_label("DOCK"),
        master_toggle,
        section_label("SIZE, POSITION & WINDOW AVOIDANCE"),
        card_layout,
        section_label("APPEARANCE & INTEGRATION"),
        card_appearance,
    ]
    .spacing(10);

    if !d.pinned_apps.is_empty() {
        let mut pin_col = column![].spacing(8);
        let total = d.pinned_apps.len();
        for (i, p) in d.pinned_apps.iter().enumerate() {
            if i > 0 {
                pin_col = pin_col.push(hairline());
            }
            let mut btns = row![].spacing(4).align_y(Alignment::Center);
            if i > 0 {
                btns = btns.push(
                    button(text("<").size(11).color(Color::WHITE))
                        .padding([3, 8])
                        .style(secondary_btn_style)
                        .on_press(map_msg(SettingsMsg::DockMovePinned(p.app_id.clone(), -1))),
                );
            }
            if i + 1 < total {
                btns = btns.push(
                    button(text(">").size(11).color(Color::WHITE))
                        .padding([3, 8])
                        .style(secondary_btn_style)
                        .on_press(map_msg(SettingsMsg::DockMovePinned(p.app_id.clone(), 1))),
                );
            }
            btns = btns.push(
                button(text("Unpin").size(11).color(Color::from_rgb8(255, 110, 102)))
                    .padding([3, 8])
                    .style(secondary_btn_style)
                    .on_press(map_msg(SettingsMsg::DockUnpinApp(p.app_id.clone()))),
            );
            pin_col = pin_col.push(
                row![
                    text(p.name.clone()).size(12).color(Color::WHITE),
                    Space::with_width(Length::Fill),
                    btns,
                ]
                .align_y(Alignment::Center),
            );
        }
        page = page
            .push(section_label("PINNED APPS (FIXED DOCK ORDER)"))
            .push(inset_card(pin_col));
    }

    page.push(Space::with_height(Length::Fixed(10.0))).into()
}

fn view_top_bar_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let t = &s.top_bar;
    let master_toggle = inset_card(toggle_row(
        "Show Top Bar",
        Some("macOS-style Menu Bar with active app, workspaces, tiling & clock"),
        t.enabled,
        map_msg(SettingsMsg::TopBarEnabled(!t.enabled)),
    ));

    if !t.enabled {
        return column![
            section_label("TOP BAR"),
            master_toggle,
            info_banner(
                "Top Bar is hidden — Windows apps use 100% of the top screen edge. You can still open Settings anytime via Alt + ,",
            ),
        ]
        .spacing(10)
        .into();
    }

    let card_style = inset_card(
        column![
            slider_row_release(
                "Top Bar Height",
                format!("{} px", t.height),
                24..=40,
                t.height,
                move |v| map_msg(SettingsMsg::TopBarHeight(v)),
                map_msg(SettingsMsg::CommitWorkArea),
            ),
            hairline(),
            segmented_row(
                "Bar Style",
                Some("Edge-to-Edge pins flush to y = 0; Floating Island adds COSMIC outer margins."),
                vec![
                    ("Edge-to-Edge", !t.floating_island, map_msg(SettingsMsg::TopBarFloating(false))),
                    ("Floating Island", t.floating_island, map_msg(SettingsMsg::TopBarFloating(true))),
                ],
            ),
            hairline(),
            slider_row(
                "Background Opacity (0% = macOS Tahoe Transparent)",
                format!("{}%", t.opacity),
                0..=100,
                t.opacity,
                move |v| map_msg(SettingsMsg::TopBarOpacity(v)),
            ),
            hairline(),
            toggle_row(
                "Liquid Glass Blur (Win32 Acrylic)",
                Some("Frosted backdrop behind the Top Menu Bar (0% opacity = macOS Tahoe transparent bar)"),
                t.glass_blur,
                map_msg(SettingsMsg::TopBarGlassBlur(!t.glass_blur)),
            ),
            hairline(),
            segmented_row(
                "Liquid Glass Popover Style",
                Some("macOS Tahoe 26.1 style for Control Center, Apple Menu & Battery sheets."),
                vec![
                    ("Tinted", !t.clear_glass, map_msg(SettingsMsg::TopBarClearGlass(false))),
                    ("Clear", t.clear_glass, map_msg(SettingsMsg::TopBarClearGlass(true))),
                ],
            ),
        ]
        .spacing(10),
    );

    let mut modules_col = column![
        toggle_row(
            "Show Active Application Name",
            None,
            t.show_app_name,
            map_msg(SettingsMsg::TopBarShowAppName(!t.show_app_name)),
        ),
        hairline(),
        toggle_row(
            "Show Workspace Switcher (1 · 2 · 3)",
            None,
            t.show_workspaces,
            map_msg(SettingsMsg::TopBarShowWorkspaces(!t.show_workspaces)),
        ),
        hairline(),
        toggle_row(
            "Show Tiling Mode Badge (Float / Tile)",
            None,
            t.show_tiling_badge,
            map_msg(SettingsMsg::TopBarShowTilingBadge(!t.show_tiling_badge)),
        ),
        hairline(),
        toggle_row(
            "Show System Icons (Network, Audio, Battery)",
            None,
            t.show_system_icons,
            map_msg(SettingsMsg::TopBarShowSystemIcons(!t.show_system_icons)),
        ),
        hairline(),
        toggle_row(
            "Dynamic Island (Media & Live Activity Notch)",
            Some("Shows Now Playing (Spotify, YouTube, VLC) + Volume/Workspace HUD at top center"),
            t.dynamic_island_enabled,
            map_msg(SettingsMsg::TopBarDynamicIsland(!t.dynamic_island_enabled)),
        ),
        hairline(),
        toggle_row(
            "Show Date & Clock",
            None,
            t.show_clock,
            map_msg(SettingsMsg::TopBarShowClock(!t.show_clock)),
        ),
    ]
    .spacing(10);

    if t.show_clock {
        modules_col = modules_col.push(hairline()).push(toggle_row(
            "Use 24-Hour Clock Format",
            None,
            t.clock_24h,
            map_msg(SettingsMsg::TopBarClock24h(!t.clock_24h)),
        ));
    }

    column![
        section_label("TOP BAR"),
        master_toggle,
        section_label("DIMENSIONS & STYLE"),
        card_style,
        section_label("MENU BAR MODULES"),
        inset_card(modules_col),
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
    .into()
}

fn view_tiling_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let tl = &s.tiling;
    let card_tiling = inset_card(
        column![
            segmented_row(
                "Default Layout for New Workspaces",
                Some("Toggle any workspace live with Alt + T or the Top Bar badge."),
                vec![
                    ("Floating", tl.default_layout == LayoutMode::Floating, map_msg(SettingsMsg::DefaultLayout(LayoutMode::Floating))),
                    ("Auto-Tile (COSMIC)", tl.default_layout == LayoutMode::AutoTile, map_msg(SettingsMsg::DefaultLayout(LayoutMode::AutoTile))),
                ],
            ),
            hairline(),
            slider_row(
                "Outer Screen Gap",
                format!("{} px", tl.outer_gap),
                0..=24,
                tl.outer_gap,
                move |v| map_msg(SettingsMsg::OuterGap(v)),
            ),
            hairline(),
            slider_row(
                "Inner Window Gap",
                format!("{} px", tl.inner_gap),
                0..=24,
                tl.inner_gap,
                move |v| map_msg(SettingsMsg::InnerGap(v)),
            ),
            hairline(),
            slider_row(
                "Master Column Width",
                format!("{}%", tl.master_ratio),
                45..=70,
                tl.master_ratio,
                move |v| map_msg(SettingsMsg::MasterRatio(v)),
            ),
        ]
        .spacing(10),
    );

    let card_hot_corner = inset_card(
        column![
            segmented_row(
                "Mission Control Hot Corner",
                Some("Dwell cursor in selected corner to open Mission Control (auto-disabled in fullscreen games)."),
                vec![
                    ("Off", tl.hot_corner == HotCorner::Off, map_msg(SettingsMsg::HotCorner(HotCorner::Off))),
                    ("Top-Left", tl.hot_corner == HotCorner::TopLeft, map_msg(SettingsMsg::HotCorner(HotCorner::TopLeft))),
                    ("Top-Right", tl.hot_corner == HotCorner::TopRight, map_msg(SettingsMsg::HotCorner(HotCorner::TopRight))),
                    ("Bottom-Left", tl.hot_corner == HotCorner::BottomLeft, map_msg(SettingsMsg::HotCorner(HotCorner::BottomLeft))),
                    ("Bottom-Right", tl.hot_corner == HotCorner::BottomRight, map_msg(SettingsMsg::HotCorner(HotCorner::BottomRight))),
                ],
            ),
            hairline(),
            toggle_row(
                "Show Space Mover & Close Bar on Cards",
                Some("Displays [1 2 3] Space buttons and × close above each window in Mission Control"),
                tl.mc_show_card_actions,
                map_msg(SettingsMsg::McShowCardActions(!tl.mc_show_card_actions)),
            ),
        ]
        .spacing(10),
    );

    column![
        section_label("POP!_OS COSMIC AUTO-TILING"),
        card_tiling,
        section_label("MACOS HOT CORNERS"),
        card_hot_corner,
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
    .into()
}

fn view_presets_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let active = s.active_preset;
    let presets = inset_card(
        column![
            preset_row(
                "macOS Tahoe Default",
                "Edge-to-edge Menu Bar · Icon Dock · Reserve Space (auto-remembers your tweaks)",
                active == PresetId::MacOs,
                map_msg(SettingsMsg::ApplyPresetMacOs),
            ),
            hairline(),
            preset_row(
                "Pop!_OS COSMIC Pro",
                "Floating Top Bar · Auto-Tile default · Smart Auto-Hide Dock (auto-remembers your tweaks)",
                active == PresetId::Cosmic,
                map_msg(SettingsMsg::ApplyPresetCosmic),
            ),
            hairline(),
            preset_row(
                "Dock-Only Minimal",
                "No Top Bar (100% native top edge) · Liquid Glass Dock (auto-remembers your tweaks)",
                active == PresetId::DockOnly,
                map_msg(SettingsMsg::ApplyPresetDockOnly),
            ),
        ]
        .spacing(10),
    );

    let shortcuts = inset_card(
        column![
            shortcut_row("Mission Control", "Alt + Up  /  Hot Corner"),
            hairline(),
            shortcut_row("All Applications (Launchpad)", "Alt + A"),
            hairline(),
            shortcut_row("App Expose (Active App)", "Alt + Down"),
            hairline(),
            shortcut_row("Switch Workspace 1-9", "Alt + 1..9  /  Alt + Left/Right"),
            hairline(),
            shortcut_row("Move Window to Space", "Alt + Shift + 1..9"),
            hairline(),
            shortcut_row("Toggle Auto-Tiling", "Alt + T"),
            hairline(),
            shortcut_row("Open Settings", "Alt + ,"),
            hairline(),
            shortcut_row("Close Active Overlay", "Esc"),
        ]
        .spacing(8),
    );

    column![
        section_label("1-CLICK DESKTOP PRESETS"),
        presets,
        section_label("GLOBAL KEYBOARD SHORTCUTS"),
        shortcuts,
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
    .into()
}

fn view_general_tab<'a, M: Clone + 'a>(
    ctx: &SettingsViewContext<'a>,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let card_startup = inset_card(
        column![
            toggle_row(
                "Launch Macnux Pro at Windows Startup",
                Some("Writes per-user HKCU\\...\\Run entry (no Administrator rights required)"),
                ctx.launch_at_startup,
                map_msg(SettingsMsg::ToggleLaunchAtStartup(!ctx.launch_at_startup)),
            ),
            hairline(),
            action_row(
                "Configuration File (settings.toml)",
                ctx.config_path,
                "Open Folder",
                false,
                map_msg(SettingsMsg::OpenConfigFolder),
            ),
        ]
        .spacing(10),
    );

    let elev_row: Element<'a, M> = if ctx.is_elevated {
        row![
            column![
                text("Administrator Mode (UIPI)")
                    .size(13)
                    .color(Color::WHITE),
                text("Running elevated — Task Manager & Admin windows can be focused from Dock")
                    .size(11)
                    .color(Color::from_rgba8(190, 202, 224, 0.62)),
            ]
            .spacing(2),
            Space::with_width(Length::Fill),
            container(
                text("Elevated")
                    .size(11)
                    .font(FONT_SEMIBOLD)
                    .color(Color::from_rgb8(130, 224, 170)),
            )
            .padding([4, 10])
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(48, 209, 88, 0.18))),
                border: Border {
                    color: Color::from_rgba8(48, 209, 88, 0.45),
                    width: 1.0,
                    radius: 7.0.into(),
                },
                ..Default::default()
            }),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
    } else {
        action_row(
            "Administrator Mode (for Task Manager)",
            "Windows UIPI blocks normal apps from focusing Task Manager; restart as Admin to enable",
            "Restart as Admin",
            false,
            map_msg(SettingsMsg::RelaunchAsAdmin),
        )
    };

    let card_recovery = inset_card(
        column![
            elev_row,
            hairline(),
            action_row(
                "Restore Windows Taskbar & Work Area",
                "Immediately reveals Shell_TrayWnd and recalculates desktop bounds",
                "Restore Now",
                false,
                map_msg(SettingsMsg::RestoreNativeDesktop),
            ),
            hairline(),
            action_row(
                "Reset All Settings to Defaults",
                "Restores macOS Tahoe Default layout & saves to settings.toml",
                "Reset Defaults",
                true,
                map_msg(SettingsMsg::ResetDefaults),
            ),
        ]
        .spacing(10),
    );

    let card_appearance_motion = inset_card(
        column![
            segmented_row(
                "Appearance Theme",
                Some("Adaptive automatically balances glass contrast over bright and dark wallpapers"),
                vec![
                    ("Adaptive", ctx.settings.theme_mode == ThemeMode::Adaptive, map_msg(SettingsMsg::SetThemeMode(ThemeMode::Adaptive))),
                    ("Dark", ctx.settings.theme_mode == ThemeMode::Dark, map_msg(SettingsMsg::SetThemeMode(ThemeMode::Dark))),
                    ("Light", ctx.settings.theme_mode == ThemeMode::Light, map_msg(SettingsMsg::SetThemeMode(ThemeMode::Light))),
                ],
            ),
            hairline(),
            toggle_row(
                "Reduce Motion",
                Some("Snaps Mission Control, Launchpad, and Popover transitions immediately with zero spring motion"),
                ctx.settings.reduced_motion,
                map_msg(SettingsMsg::SetReducedMotion(!ctx.settings.reduced_motion)),
            ),
            hairline(),
            toggle_row(
                "Hide Windows Desktop Icons",
                Some("Hides desktop shortcut icons for a clean macOS-style desktop (automatically restored on Quit)"),
                ctx.settings.hide_desktop_icons,
                map_msg(SettingsMsg::SetHideDesktopIcons(!ctx.settings.hide_desktop_icons)),
            ),
        ]
        .spacing(10),
    );

    let card_about = inset_card(
        row![
            column![
                text(concat!("Macnux Pro · v", env!("CARGO_PKG_VERSION")))
                    .size(13)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
                text(ctx.os_info)
                    .size(11)
                    .color(Color::from_rgba8(198, 210, 232, 0.72)),
            ]
            .spacing(3),
            Space::with_width(Length::Fill),
            container(
                text("Pure Rust · Crash-Safe")
                    .size(11)
                    .color(Color::from_rgb8(130, 224, 170)),
            )
            .padding([4, 10])
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(48, 209, 88, 0.16))),
                border: Border {
                    color: Color::from_rgba8(48, 209, 88, 0.40),
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }),
        ]
        .align_y(Alignment::Center),
    );

    column![
        section_label("APPEARANCE & MOTION"),
        card_appearance_motion,
        section_label("STARTUP & CONFIGURATION"),
        card_startup,
        section_label("SAFETY & MAINTENANCE"),
        card_recovery,
        section_label("ABOUT"),
        card_about,
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
    .into()
}

// ---------------------------------------------------------------------------
// Reusable Apple System Settings × COSMIC UI Primitives
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum SidebarGlyph {
    Dock,
    TopBar,
    Tiling,
    Presets,
    General,
}

fn sidebar_icon_badge<'a, M: 'a>(bg: Color, glyph: SidebarGlyph) -> Element<'a, M> {
    let white = Color::from_rgba8(255, 255, 255, 0.94);
    let dim = Color::from_rgba8(255, 255, 255, 0.55);
    let inner: Element<'a, M> = match glyph {
        SidebarGlyph::Dock => column![
            Space::with_height(Length::Fill),
            container(Space::new(14.0, 4.0)).style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(white)),
                border: Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        ]
        .padding([4, 0])
        .align_x(Alignment::Center)
        .into(),
        SidebarGlyph::TopBar => column![
            container(Space::new(14.0, 4.0)).style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(white)),
                border: Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            Space::with_height(Length::Fill),
        ]
        .padding([4, 0])
        .align_x(Alignment::Center)
        .into(),
        SidebarGlyph::Tiling => {
            let sq = |c: Color| {
                container(Space::new(5.5, 5.5)).style(move |_t: &Theme| container::Style {
                    background: Some(Background::Color(c)),
                    border: Border {
                        radius: 1.5.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
            };
            column![
                row![sq(white), sq(dim)].spacing(2),
                row![sq(dim), sq(white)].spacing(2),
            ]
            .spacing(2)
            .into()
        }
        SidebarGlyph::Presets => container(Space::new(9.0, 9.0))
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::TRANSPARENT)),
                border: Border {
                    color: white,
                    width: 2.0,
                    radius: 4.5.into(),
                },
                ..Default::default()
            })
            .into(),
        SidebarGlyph::General => container(Space::new(10.0, 10.0))
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::TRANSPARENT)),
                border: Border {
                    color: white,
                    width: 2.2,
                    radius: 5.0.into(),
                },
                ..Default::default()
            })
            .into(),
    };

    container(inner)
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 6.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn sidebar_item<'a, M: Clone + 'a>(
    label: &'a str,
    active: bool,
    icon_bg: Color,
    glyph: SidebarGlyph,
    on_press: M,
) -> Element<'a, M> {
    button(
        row![
            sidebar_icon_badge(icon_bg, glyph),
            text(label)
                .size(12)
                .font(if active { FONT_SEMIBOLD } else { Font::DEFAULT }),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([7, 10])
    .style(move |_t: &Theme, status| {
        let bg = if active {
            Color::from_rgb8(10, 132, 255)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.10)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .on_press(on_press)
    .into()
}

fn section_label<'a, M: 'a>(label: &'a str) -> Element<'a, M> {
    text(label)
        .size(11)
        .font(FONT_SEMIBOLD)
        .color(Color::from_rgba8(185, 196, 218, 0.65))
        .into()
}

fn inset_card<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(content)
        .width(Length::Fill)
        .padding([12, 14])
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.07))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.14),
                width: 0.9,
                radius: 14.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn info_banner<'a, M: 'a>(message: &'a str) -> Element<'a, M> {
    container(
        text(message)
            .size(12)
            .color(Color::from_rgba8(198, 210, 232, 0.78)),
    )
    .width(Length::Fill)
    .padding([12, 14])
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.05))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.08),
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn hairline<'a, M: 'a>() -> Element<'a, M> {
    container(Space::new(Length::Fill, 1.0))
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.07))),
            ..Default::default()
        })
        .into()
}

fn toggle_row<'a, M: Clone + 'a>(
    label: &'a str,
    subtitle: Option<&'a str>,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    let knob = container(Space::new(16.0, 16.0)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::WHITE)),
        border: Border {
            radius: 8.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    let track = row![
        if active {
            Space::with_width(Length::Fixed(16.0))
        } else {
            Space::with_width(Length::Fixed(0.0))
        },
        knob,
        if active {
            Space::with_width(Length::Fixed(0.0))
        } else {
            Space::with_width(Length::Fixed(16.0))
        },
    ]
    .align_y(Alignment::Center);

    let switch = button(track)
        .padding(3)
        .style(move |_t: &Theme, _s| button::Style {
            background: Some(Background::Color(if active {
                Color::from_rgb8(10, 132, 255)
            } else {
                Color::from_rgba8(255, 255, 255, 0.20)
            })),
            border: Border {
                radius: 11.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .on_press(on_press);

    let label_col: Element<'a, M> = if let Some(sub) = subtitle {
        column![
            text(label).size(13).color(Color::WHITE),
            text(sub)
                .size(11)
                .color(Color::from_rgba8(190, 202, 224, 0.62)),
        ]
        .spacing(2)
        .into()
    } else {
        text(label).size(13).color(Color::WHITE).into()
    };

    row![label_col, Space::with_width(Length::Fill), switch]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
}

fn slider_row<'a, M: Clone + 'a>(
    label: &'a str,
    value_label: String,
    range: std::ops::RangeInclusive<u32>,
    value: u32,
    on_change: impl Fn(u32) -> M + 'a,
) -> Element<'a, M> {
    column![
        row![
            text(label).size(13).color(Color::WHITE),
            Space::with_width(Length::Fill),
            text(value_label)
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgb8(10, 132, 255)),
        ]
        .align_y(Alignment::Center),
        slider(range, value, on_change)
            .height(18.0)
            .style(macos_settings_slider_style),
    ]
    .spacing(6)
    .into()
}

/// Zero-lag slider: previews live on `on_change`, commits AppBar / window reflow ONCE on `on_release`.
fn slider_row_release<'a, M: Clone + 'a>(
    label: &'a str,
    value_label: String,
    range: std::ops::RangeInclusive<u32>,
    value: u32,
    on_change: impl Fn(u32) -> M + 'a,
    on_release: M,
) -> Element<'a, M> {
    column![
        row![
            text(label).size(13).color(Color::WHITE),
            Space::with_width(Length::Fill),
            text(value_label)
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgb8(10, 132, 255)),
        ]
        .align_y(Alignment::Center),
        slider(range, value, on_change)
            .on_release(on_release)
            .height(18.0)
            .style(macos_settings_slider_style),
    ]
    .spacing(6)
    .into()
}

fn macos_settings_slider_style(_t: &Theme, status: slider::Status) -> slider::Style {
    let active = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(Color::from_rgb8(10, 132, 255)),
                Background::Color(Color::from_rgba8(255, 255, 255, 0.16)),
            ),
            width: 5.0,
            border: Border {
                radius: 2.5.into(),
                ..Default::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: if active { 8.0 } else { 7.0 },
            },
            background: Background::Color(Color::WHITE),
            border_width: 0.6,
            border_color: Color::from_rgba8(0, 0, 0, 0.25),
        },
    }
}

fn segmented_row<'a, M: Clone + 'a>(
    label: &'a str,
    subtitle: Option<&'a str>,
    options: Vec<(&'a str, bool, M)>,
) -> Element<'a, M> {
    let mut seg = row![].spacing(4);
    for (text_label, selected, msg) in options {
        seg = seg.push(
            button(text(text_label).size(11).color(Color::WHITE))
                .padding([5, 9])
                .style(move |_t: &Theme, status| {
                    let bg = if selected {
                        Color::from_rgb8(10, 132, 255)
                    } else if matches!(status, button::Status::Hovered) {
                        Color::from_rgba8(255, 255, 255, 0.16)
                    } else {
                        Color::from_rgba8(255, 255, 255, 0.08)
                    };
                    button::Style {
                        background: Some(Background::Color(bg)),
                        text_color: Color::WHITE,
                        border: Border {
                            radius: 7.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                })
                .on_press(msg),
        );
    }

    let top = row![
        text(label).size(13).color(Color::WHITE),
        Space::with_width(Length::Fill),
        seg,
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    if let Some(sub) = subtitle {
        column![
            top,
            text(sub)
                .size(11)
                .color(Color::from_rgba8(190, 202, 224, 0.62)),
        ]
        .spacing(4)
        .into()
    } else {
        top.into()
    }
}

fn preset_row<'a, M: Clone + 'a>(
    title: &'a str,
    desc: &'a str,
    is_active: bool,
    on_apply: M,
) -> Element<'a, M> {
    let right: Element<'a, M> = if is_active {
        container(
            text("Active")
                .size(11)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgb8(130, 224, 170)),
        )
        .padding([4, 10])
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(48, 209, 88, 0.18))),
            border: Border {
                color: Color::from_rgba8(48, 209, 88, 0.45),
                width: 1.0,
                radius: 7.0.into(),
            },
            ..Default::default()
        })
        .into()
    } else {
        button(text("Apply").size(11).color(Color::WHITE))
            .padding([5, 12])
            .style(primary_btn_style)
            .on_press(on_apply)
            .into()
    };

    row![
        column![
            text(title)
                .size(13)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
            text(desc)
                .size(11)
                .color(Color::from_rgba8(200, 210, 228, 0.68)),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        right,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn action_row<'a, M: Clone + 'a>(
    title: &'a str,
    subtitle: &'a str,
    btn_label: &'a str,
    danger: bool,
    on_press: M,
) -> Element<'a, M> {
    row![
        column![
            text(title).size(13).color(Color::WHITE),
            text(subtitle)
                .size(11)
                .color(Color::from_rgba8(190, 202, 224, 0.62)),
        ]
        .spacing(2),
        Space::with_width(Length::Fill),
        button(text(btn_label).size(11).color(Color::WHITE))
            .padding([6, 12])
            .style(if danger {
                danger_btn_style
            } else {
                secondary_btn_style
            })
            .on_press(on_press),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn shortcut_row<'a, M: 'a>(label: &'a str, keys: &'a str) -> Element<'a, M> {
    row![
        text(label).size(12).color(Color::WHITE),
        Space::with_width(Length::Fill),
        container(text(keys).size(11).color(Color::from_rgb8(210, 224, 248)))
            .padding([3, 8])
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.09))),
                border: Border {
                    radius: 6.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
    ]
    .align_y(Alignment::Center)
    .into()
}

fn primary_btn_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgb8(30, 148, 255)
    } else {
        Color::from_rgb8(10, 132, 255)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            radius: 7.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn secondary_btn_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 255, 255, 0.20)
    } else {
        Color::from_rgba8(255, 255, 255, 0.11)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.16),
            width: 1.0,
            radius: 7.0.into(),
        },
        ..Default::default()
    }
}

fn danger_btn_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 69, 58, 0.90)
    } else {
        Color::from_rgba8(255, 69, 58, 0.30)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 69, 58, 0.50),
            width: 1.0,
            radius: 7.0.into(),
        },
        ..Default::default()
    }
}
