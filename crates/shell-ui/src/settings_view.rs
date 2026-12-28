//! macOS `System Settings > Desktop & Dock` × Pop!_OS `COSMIC Settings` Split-View UI.
//! Zero "Apply" button — every change updates live immediately and persists to `settings.toml`.

use iced::font::{Font, Weight};
use iced::widget::{button, column, container, row, scrollable, slider, text, Space};
use iced::{Alignment, Background, Border, Color, Element, Length, Theme};

use wm_core::settings::{DockAvoidance, DockPosition, ShellSettings};
use wm_core::LayoutMode;

pub const SETTINGS_WINDOW_TITLE: &str = "Macnux Pro — Settings";
pub const SETTINGS_W: f32 = 760.0;
pub const SETTINGS_H: f32 = 520.0;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Dock,
    TopBar,
    Tiling,
    PresetsAndShortcuts,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    SelectTab(SettingsTab),
    DockEnabled(bool),
    DockIconSize(u32),
    DockPosition(DockPosition),
    DockAvoidance(DockAvoidance),
    DockOpacity(u32),
    DockCornerRadius(u32),
    DockHideNativeTaskbar(bool),
    DockShowIndicators(bool),
    TopBarEnabled(bool),
    TopBarHeight(u32),
    TopBarFloating(bool),
    TopBarOpacity(u32),
    DefaultLayout(LayoutMode),
    OuterGap(u32),
    InnerGap(u32),
    MasterRatio(u32),
    HotCornerEnabled(bool),
    ApplyPresetMacOs,
    ApplyPresetCosmic,
    ApplyPresetDockOnly,
    Close,
}

pub fn view_settings<'a, M: Clone + 'a>(
    tab: SettingsTab,
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    // Left Sidebar (200px macOS-style inset sidebar)
    let sidebar_title = row![
        container(Space::new(10.0, 10.0)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb8(10, 132, 255))),
            border: Border {
                radius: 5.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        text("Macnux Pro")
            .size(14)
            .font(FONT_SEMIBOLD)
            .color(Color::WHITE),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let sidebar = container(
        column![
            sidebar_title,
            Space::with_height(Length::Fixed(10.0)),
            sidebar_item("Dock (Taskbar)", tab == SettingsTab::Dock, map_msg(SettingsMsg::SelectTab(SettingsTab::Dock))),
            sidebar_item("Top Bar (Panel)", tab == SettingsTab::TopBar, map_msg(SettingsMsg::SelectTab(SettingsTab::TopBar))),
            sidebar_item("Mission Control & Tiling", tab == SettingsTab::Tiling, map_msg(SettingsMsg::SelectTab(SettingsTab::Tiling))),
            sidebar_item("Presets & Shortcuts", tab == SettingsTab::PresetsAndShortcuts, map_msg(SettingsMsg::SelectTab(SettingsTab::PresetsAndShortcuts))),
            Space::with_height(Length::Fill),
            text("Auto-saved · Alt + ,")
                .size(11)
                .color(Color::from_rgba8(190, 202, 224, 0.55)),
        ]
        .spacing(6)
        .padding([18, 12]),
    )
    .width(Length::Fixed(210.0))
    .height(Length::Fill)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(18, 22, 32, 0.96))),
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
        SettingsTab::PresetsAndShortcuts => ("Presets & Shortcuts", view_presets_tab(map_msg)),
    };

    let header = row![
        text(heading)
            .size(18)
            .font(FONT_SEMIBOLD)
            .color(Color::WHITE),
        Space::with_width(Length::Fill),
        button(text("Done").size(12).color(Color::WHITE))
            .padding([5, 14])
            .style(done_btn_style)
            .on_press(map_msg(SettingsMsg::Close)),
    ]
    .align_y(Alignment::Center);

    let detail = container(
        column![
            header,
            Space::with_height(Length::Fixed(12.0)),
            scrollable(body).height(Length::Fill),
        ]
        .padding([18, 22]),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(24, 28, 38, 0.98))),
        ..Default::default()
    });

    container(row![sidebar, detail])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(20, 24, 34, 1.0))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.18),
                width: 1.0,
                radius: 14.0.into(),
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
    let card_main = inset_card(
        column![
            toggle_row("Show Dock", d.enabled, map_msg(SettingsMsg::DockEnabled(!d.enabled))),
            hairline(),
            slider_row(
                "Icon Size",
                format!("{} px", d.icon_size),
                32..=64,
                d.icon_size,
                move |v| map_msg(SettingsMsg::DockIconSize(v)),
            ),
            hairline(),
            segmented_row(
                "Position on Screen",
                vec![
                    ("Bottom", d.position == DockPosition::Bottom, map_msg(SettingsMsg::DockPosition(DockPosition::Bottom))),
                    ("Left", d.position == DockPosition::Left, map_msg(SettingsMsg::DockPosition(DockPosition::Left))),
                    ("Right", d.position == DockPosition::Right, map_msg(SettingsMsg::DockPosition(DockPosition::Right))),
                ],
            ),
            hairline(),
            segmented_row(
                "Window Avoidance",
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
                40..=100,
                d.opacity,
                move |v| map_msg(SettingsMsg::DockOpacity(v)),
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
                d.show_running_indicators,
                map_msg(SettingsMsg::DockShowIndicators(!d.show_running_indicators)),
            ),
            hairline(),
            toggle_row(
                "Hide native Windows Taskbar",
                d.hide_native_taskbar,
                map_msg(SettingsMsg::DockHideNativeTaskbar(!d.hide_native_taskbar)),
            ),
        ]
        .spacing(10),
    );

    column![
        section_label("LAYOUT & BEHAVIOR"),
        card_main,
        section_label("APPEARANCE & INTEGRATION"),
        card_appearance,
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
    .into()
}

fn view_top_bar_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let t = &s.top_bar;
    let card = inset_card(
        column![
            toggle_row("Show Top Bar", t.enabled, map_msg(SettingsMsg::TopBarEnabled(!t.enabled))),
            hairline(),
            slider_row(
                "Top Bar Height (auto-reflows maximized apps)",
                format!("{} px", t.height),
                24..=40,
                t.height,
                move |v| map_msg(SettingsMsg::TopBarHeight(v)),
            ),
            hairline(),
            segmented_row(
                "Bar Style",
                vec![
                    ("Edge-to-Edge (macOS)", !t.floating_island, map_msg(SettingsMsg::TopBarFloating(false))),
                    ("Floating Island (COSMIC)", t.floating_island, map_msg(SettingsMsg::TopBarFloating(true))),
                ],
            ),
            hairline(),
            slider_row(
                "Background Opacity",
                format!("{}%", t.opacity),
                40..=100,
                t.opacity,
                move |v| map_msg(SettingsMsg::TopBarOpacity(v)),
            ),
        ]
        .spacing(10),
    );

    column![section_label("MENU BAR / PANEL"), card].spacing(10).into()
}

fn view_tiling_tab<'a, M: Clone + 'a>(
    s: &ShellSettings,
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let tl = &s.tiling;
    let card = inset_card(
        column![
            segmented_row(
                "Default Layout for New Workspaces",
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
            hairline(),
            toggle_row(
                "Hot Corner (Top-Left → Mission Control)",
                tl.hot_corner_enabled,
                map_msg(SettingsMsg::HotCornerEnabled(!tl.hot_corner_enabled)),
            ),
        ]
        .spacing(10),
    );

    column![section_label("WORKSPACES & COSMIC AUTO-TILING"), card]
        .spacing(10)
        .into()
}

fn view_presets_tab<'a, M: Clone + 'a>(
    map_msg: impl Fn(SettingsMsg) -> M + Copy + 'a,
) -> Element<'a, M> {
    let presets = inset_card(
        column![
            preset_row(
                "macOS Tahoe Default",
                "Edge-to-edge 28px Menu Bar · 42px Icon Dock · Reserve Space",
                map_msg(SettingsMsg::ApplyPresetMacOs),
            ),
            hairline(),
            preset_row(
                "Pop!_OS COSMIC Pro",
                "Floating Top Bar · Auto-Tile default · Smart Auto-Hide Dock",
                map_msg(SettingsMsg::ApplyPresetCosmic),
            ),
            hairline(),
            preset_row(
                "Dock-Only Minimal",
                "No Top Bar (100% native top edge) · 44px Liquid Glass Dock",
                map_msg(SettingsMsg::ApplyPresetDockOnly),
            ),
        ]
        .spacing(10),
    );

    let shortcuts = inset_card(
        column![
            shortcut_row("Mission Control", "Alt + Up  /  Top-Left Corner"),
            hairline(),
            shortcut_row("App Exposé (Active App)", "Alt + Down"),
            hairline(),
            shortcut_row("Switch Workspace 1–9", "Alt + 1..9  /  Alt + Left/Right"),
            hairline(),
            shortcut_row("Move Window to Space", "Alt + Shift + 1..9"),
            hairline(),
            shortcut_row("Toggle Auto-Tiling", "Alt + T"),
            hairline(),
            shortcut_row("Open Settings", "Alt + ,"),
        ]
        .spacing(8),
    );

    column![
        section_label("1-CLICK PRESETS"),
        presets,
        section_label("GLOBAL SHORTCUTS"),
        shortcuts,
        Space::with_height(Length::Fixed(10.0)),
    ]
    .spacing(10)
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
            background: Some(Background::Color(Color::from_rgba8(34, 39, 52, 0.90))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.09),
                width: 1.0,
                radius: 12.0.into(),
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

fn toggle_row<'a, M: Clone + 'a>(label: &'a str, active: bool, on_press: M) -> Element<'a, M> {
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

    row![
        text(label).size(13).color(Color::WHITE),
        Space::with_width(Length::Fill),
        switch,
    ]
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
        slider(range, value, on_change).height(18.0),
    ]
    .spacing(6)
    .into()
}

fn segmented_row<'a, M: Clone + 'a>(
    label: &'a str,
    options: Vec<(&'a str, bool, M)>,
) -> Element<'a, M> {
    let mut seg = row![].spacing(4);
    for (text_label, selected, msg) in options {
        seg = seg.push(
            button(text(text_label).size(11).color(Color::WHITE))
                .padding([5, 10])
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

    row![
        text(label).size(13).color(Color::WHITE),
        Space::with_width(Length::Fill),
        seg,
    ]
    .align_y(Alignment::Center)
    .into()
}

fn preset_row<'a, M: Clone + 'a>(title: &'a str, desc: &'a str, on_apply: M) -> Element<'a, M> {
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
        button(text("Apply").size(11).color(Color::WHITE))
            .padding([5, 12])
            .style(done_btn_style)
            .on_press(on_apply),
    ]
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

fn sidebar_item<'a, M: Clone + 'a>(label: &'a str, active: bool, on_press: M) -> Element<'a, M> {
    button(text(label).size(12).font(if active {
        FONT_SEMIBOLD
    } else {
        Font::DEFAULT
    }))
    .width(Length::Fill)
    .padding([8, 12])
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

fn done_btn_style(_theme: &Theme, status: button::Status) -> button::Style {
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
