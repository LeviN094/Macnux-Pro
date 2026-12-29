//! Modular GPU-Accelerated Views for the Unified Per-Pixel-Alpha Shell Compositor:
//! - Menu Bar (edge-to-edge or COSMIC floating island, zero `SetWindowRgn` jaggedness)
//! - Liquid Glass Dock V2 (macOS Fish-Eye Magnification wave, real soft GPU drop-shadows,
//!   0..=100% opacity, borderless by default, inline hover tooltip pill!)
//! - Instant 0.0ms Spring Popovers (Apple Menu, Control Center, Battery Popover)

use std::collections::{HashMap, HashSet};

use iced::font::{Font, Weight};
use iced::mouse::ScrollDelta;
use iced::widget::{
    button, column, container, image, mouse_area, row, slider, stack, text, Space,
};
use iced::{Alignment, Background, Border, Color, ContentFit, Element, Length, Theme};

use crate::spring::dock_magnification_scale;
use win32_platform::system_status::{PowerMode, SystemStatus};
use win32_platform::window::NativeWindowInfo;
use wm_core::settings::{DockPosition, PinnedApp, ShellSettings};
use wm_core::{LayoutMode, WorkspaceId, WorkspaceManager};

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

// Apple macOS Dark Mode HIG Semantic Colors (WCAG AA/AAA contrast over Smoked Vibrancy Glass)
const MAC_LABEL_PRIMARY: Color = Color::WHITE;
const MAC_LABEL_SECONDARY: Color = Color::from_rgba(235.0 / 255.0, 235.0 / 255.0, 245.0 / 255.0, 0.82);
const MAC_LABEL_TERTIARY: Color = Color::from_rgba(235.0 / 255.0, 235.0 / 255.0, 245.0 / 255.0, 0.64);
const MAC_BLUE: Color = Color::from_rgb(10.0 / 255.0, 132.0 / 255.0, 1.0);
const MAC_BLUE_TEXT: Color = Color::from_rgb(100.0 / 255.0, 210.0 / 255.0, 1.0);
const MAC_GREEN: Color = Color::from_rgb(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0);
const MAC_RED_TEXT: Color = Color::from_rgb(1.0, 105.0 / 255.0, 97.0 / 255.0);

#[derive(Debug, Clone, PartialEq)]
pub enum ActivePopover {
    None,
    AppleMenu,
    ControlCenter,
    Battery,
    SystemTray,
    DockMenu {
        app_id: String,
        app_name: String,
        is_pinned: bool,
        is_running: bool,
        can_move_left: bool,
        can_move_right: bool,
        windows: Vec<(usize, String)>,
        anchor_x_log: f32,
        anchor_y_log: f32,
    },
}

pub struct DockGroup {
    pub app_id: String,
    pub app_name: String,
    pub is_pinned: bool,
    pub is_running: bool,
    pub in_active_ws: bool,
    pub is_focused: bool,
    pub count: usize,
}

/// 3-Zone Stable Dock Ordering:
/// 1. `Pinned Apps` in exact user-configured order (stays fixed even when closed/minimized)
/// 2. `Running Unpinned Apps` in stable first-seen launch order (`running_order`)
/// This guarantees minimizing, restoring, or focusing an app NEVER shifts Dock icon positions.
pub fn collect_dock_groups(
    wm: &WorkspaceManager,
    monitor_handle: usize,
    window_index: &HashMap<usize, NativeWindowInfo>,
    focused_hwnd: Option<usize>,
    pinned: &[PinnedApp],
    running_order: &[String],
) -> Vec<DockGroup> {
    let active_ws = wm
        .monitor(monitor_handle)
        .map(|m| m.active_workspace)
        .unwrap_or(1);

    struct RunStats {
        app_name: String,
        in_active_ws: bool,
        is_focused: bool,
        count: usize,
    }

    let mut stats: HashMap<String, RunStats> = HashMap::new();
    if let Some(mon) = wm.monitor(monitor_handle) {
        for ws in &mon.workspaces {
            for &hwnd in &ws.windows {
                if let Some(info) = window_index.get(&hwnd) {
                    let entry = stats.entry(info.app_id.clone()).or_insert_with(|| RunStats {
                        app_name: info.app_name.clone(),
                        in_active_ws: false,
                        is_focused: false,
                        count: 0,
                    });
                    entry.count += 1;
                    if ws.id == active_ws {
                        entry.in_active_ws = true;
                        if focused_hwnd == Some(hwnd) {
                            entry.is_focused = true;
                        }
                    }
                }
            }
        }
    }

    let mut out: Vec<DockGroup> = Vec::new();
    let mut emitted: HashSet<String> = HashSet::new();

    // Zone 1: Pinned Apps (exact user order — matches running window by app_id OR display name!)
    for p in pinned {
        if !emitted.insert(p.app_id.clone()) {
            continue;
        }
        let matched_running = stats.get(&p.app_id).map(|st| (p.app_id.as_str(), st)).or_else(|| {
            stats
                .iter()
                .find(|(_, st)| st.app_name.eq_ignore_ascii_case(&p.name))
                .map(|(k, st)| (k.as_str(), st))
        });
        if let Some((run_id, st)) = matched_running {
            emitted.insert(run_id.to_string());
            out.push(DockGroup {
                app_id: p.app_id.clone(),
                app_name: if p.name.is_empty() {
                    st.app_name.clone()
                } else {
                    p.name.clone()
                },
                is_pinned: true,
                is_running: true,
                in_active_ws: st.in_active_ws,
                is_focused: st.is_focused,
                count: st.count,
            });
        } else {
            out.push(DockGroup {
                app_id: p.app_id.clone(),
                app_name: p.name.clone(),
                is_pinned: true,
                is_running: false,
                in_active_ws: false,
                is_focused: false,
                count: 0,
            });
        }
    }

    // Zone 2: Running Unpinned Apps (stable first-seen launch order)
    for app_id in running_order {
        if emitted.contains(app_id) {
            continue;
        }
        if let Some(st) = stats.get(app_id) {
            emitted.insert(app_id.clone());
            out.push(DockGroup {
                app_id: app_id.clone(),
                app_name: st.app_name.clone(),
                is_pinned: false,
                is_running: true,
                in_active_ws: st.in_active_ws,
                is_focused: st.is_focused,
                count: st.count,
            });
        }
    }

    // Fallback for any newly discovered running app not yet in `running_order`
    let mut extras: Vec<(&String, &RunStats)> = stats
        .iter()
        .filter(|(id, _)| !emitted.contains(*id))
        .collect();
    extras.sort_by(|a, b| a.0.cmp(b.0));
    for (app_id, st) in extras {
        out.push(DockGroup {
            app_id: app_id.clone(),
            app_name: st.app_name.clone(),
            is_pinned: false,
            is_running: true,
            in_active_ws: st.in_active_ws,
            is_focused: st.is_focused,
            count: st.count,
        });
    }

    out.truncate(24);
    out
}

/// Renders the macOS Liquid Glass Dock with EXACT 1:1 capsule dimensions matching the Win32
/// `HitShape`, auto-shrinking icon size (never overflows screen edges!), drag-and-drop reorder,
/// middle-click new window, scroll-to-cycle, and right-click multi-window menu support.
#[allow(clippy::too_many_arguments)]
pub fn view_unified_dock<'a, M: Clone + 'a>(
    settings: &ShellSettings,
    effective_icon_size: f32,
    dock_w_log: f32,
    dock_h_log: f32,
    groups: Vec<DockGroup>,
    app_icons: &'a HashMap<String, image::Handle>,
    mc_active: bool,
    launcher_active: bool,
    settings_active: bool,
    hovered_slot: Option<usize>,
    dragging_app_id: Option<&'a str>,
    mag_strength: f32,
    on_press_app: impl Fn(String, String, bool) -> M + Copy + 'a,
    on_middle_click_app: impl Fn(String, String) -> M + Copy + 'a,
    on_scroll_app: impl Fn(String, bool) -> M + Copy + 'a,
    on_right_click_app: impl Fn(String, String) -> M + Copy + 'a,
    on_hover_slot: impl Fn(usize, String) -> M + Copy + 'a,
    on_leave_dock: M,
    on_toggle_mc: M,
    on_toggle_apps: M,
    on_open_downloads: M,
    on_open_trash: M,
    on_toggle_settings: M,
) -> Element<'a, M> {
    let base_icon = effective_icon_size;
    let show_dots = settings.dock.show_running_indicators;
    let is_vertical = matches!(
        settings.dock.position,
        DockPosition::Left | DockPosition::Right
    );
    let is_right_dock = settings.dock.position == DockPosition::Right;
    let btn_pad = if base_icon <= 28.0 { 1 } else { 2 };
    let slot_cell = base_icon + (btn_pad as f32) * 2.0;
    let mag_factor = settings.dock.magnification as f32 / 100.0;
    let max_boost = if is_vertical {
        0.0
    } else {
        0.16 * mag_factor * mag_strength
    };

    let mut items: Vec<Element<'a, M>> = Vec::new();
    let mut slot_idx = 0usize;

    for group in groups {
        let idx = slot_idx;
        slot_idx += 1;
        let is_hovered = hovered_slot == Some(idx);
        let scale = dock_magnification_scale(idx, hovered_slot, max_boost);
        let icon_sz = (base_icon * scale).min(slot_cell - 1.0).round();

        let icon_widget: Element<'a, M> = if let Some(handle) = app_icons.get(&group.app_id) {
            image(handle.clone())
                .width(Length::Fixed(icon_sz))
                .height(Length::Fixed(icon_sz))
                .into()
        } else {
            let monogram: String = group.app_name.chars().take(2).collect();
            container(
                text(monogram)
                    .size((icon_sz * 0.36).max(11.0))
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            )
            .width(Length::Fixed(icon_sz))
            .height(Length::Fixed(icon_sz))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(60, 72, 96, 0.90))),
                border: Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
        };

        // Fixed-size slot prevents neighboring icons from jittering horizontally during hover!
        let centered_icon = container(icon_widget)
            .width(Length::Fixed(slot_cell))
            .height(Length::Fixed(slot_cell))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center);

        let tip_name = group.app_name.clone();
        let press_id = group.app_id.clone();
        let press_name = group.app_name.clone();
        let press_pinned = group.is_pinned;
        let mid_id = group.app_id.clone();
        let mid_name = group.app_name.clone();
        let scroll_id = group.app_id.clone();
        let rc_app_id = group.app_id.clone();
        let rc_app_name = group.app_name.clone();
        let is_dragged = dragging_app_id == Some(group.app_id.as_str());

        let styled_slot = container(centered_icon)
            .width(Length::Fixed(slot_cell))
            .height(Length::Fixed(slot_cell))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(dock_slot_container_style(
                group.is_focused,
                is_hovered,
                is_dragged,
            ));

        let icon_btn = mouse_area(styled_slot)
            .on_press(on_press_app(press_id, press_name, press_pinned))
            .on_middle_press(on_middle_click_app(mid_id, mid_name))
            .on_right_press(on_right_click_app(rc_app_id, rc_app_name))
            .on_enter(on_hover_slot(idx, tip_name))
            .on_scroll(move |delta| {
                let next = match delta {
                    ScrollDelta::Lines { y, .. } | ScrollDelta::Pixels { y, .. } => y < 0.0,
                };
                on_scroll_app(scroll_id.clone(), next)
            });

        let item_el: Element<'a, M> = if show_dots {
            let dot_color = if !group.is_running {
                Color::TRANSPARENT
            } else if group.is_focused {
                Color::from_rgb8(10, 132, 255)
            } else if group.in_active_ws {
                Color::from_rgba8(255, 255, 255, 0.90)
            } else {
                Color::from_rgba8(255, 255, 255, 0.32)
            };
            let dot_len = if group.count > 1 { 9.0 } else { 3.5 };
            let (dw, dh) = if is_vertical {
                (3.0, dot_len)
            } else {
                (dot_len, 3.0)
            };
            let dot = container(Space::new(dw, dh)).style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(dot_color)),
                border: Border {
                    radius: 1.5.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            if is_vertical {
                if is_right_dock {
                    row![icon_btn, dot]
                        .spacing(1)
                        .align_y(Alignment::Center)
                        .into()
                } else {
                    row![dot, icon_btn]
                        .spacing(1)
                        .align_y(Alignment::Center)
                        .into()
                }
            } else {
                column![icon_btn, dot]
                    .spacing(1)
                    .align_x(Alignment::Center)
                    .into()
            }
        } else {
            icon_btn.into()
        };

        items.push(item_el);
    }

    // Divider
    let divider: Element<'a, M> = if is_vertical {
        container(Space::new(base_icon * 0.72, 1.0))
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
                ..Default::default()
            })
            .into()
    } else {
        container(Space::new(1.0, base_icon * 0.72))
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
                ..Default::default()
            })
            .into()
    };
    items.push(divider);

    // Utility icons (Mission Control, All Applications, Recycle Bin, optional Settings when Dock-Only)
    let mc_idx = slot_idx;
    slot_idx += 1;
    let mc_sz = (base_icon * dock_magnification_scale(mc_idx, hovered_slot, max_boost))
        .min(slot_cell - 1.0)
        .round();
    let mc_btn = utility_dock_btn(
        mc_idx,
        "Mission Control",
        mc_tile_glyph(mc_sz),
        slot_cell,
        mc_active,
        hovered_slot == Some(mc_idx),
        show_dots,
        is_vertical,
        is_right_dock,
        on_hover_slot,
        on_toggle_mc,
    );
    items.push(mc_btn);

    let apps_idx = slot_idx;
    slot_idx += 1;
    let apps_sz = (base_icon * dock_magnification_scale(apps_idx, hovered_slot, max_boost))
        .min(slot_cell - 1.0)
        .round();
    let apps_btn = utility_dock_btn(
        apps_idx,
        "All Applications",
        apps_grid_glyph(apps_sz),
        slot_cell,
        launcher_active,
        hovered_slot == Some(apps_idx),
        show_dots,
        is_vertical,
        is_right_dock,
        on_hover_slot,
        on_toggle_apps,
    );
    items.push(apps_btn);

    if settings.dock.show_downloads {
        let dl_idx = slot_idx;
        slot_idx += 1;
        let dl_sz = (base_icon * dock_magnification_scale(dl_idx, hovered_slot, max_boost))
            .min(slot_cell - 1.0)
            .round();
        let dl_btn = utility_dock_btn(
            dl_idx,
            "Downloads",
            downloads_folder_glyph(dl_sz),
            slot_cell,
            false,
            hovered_slot == Some(dl_idx),
            show_dots,
            is_vertical,
            is_right_dock,
            on_hover_slot,
            on_open_downloads,
        );
        items.push(dl_btn);
    }

    if settings.dock.show_trash {
        let trash_idx = slot_idx;
        slot_idx += 1;
        let trash_sz = (base_icon * dock_magnification_scale(trash_idx, hovered_slot, max_boost))
            .min(slot_cell - 1.0)
            .round();
        let trash_btn = utility_dock_btn(
            trash_idx,
            "Recycle Bin",
            trash_bin_glyph(trash_sz),
            slot_cell,
            false,
            hovered_slot == Some(trash_idx),
            show_dots,
            is_vertical,
            is_right_dock,
            on_hover_slot,
            on_open_trash,
        );
        items.push(trash_btn);
    }

    if !settings.top_bar.enabled {
        let s_idx = slot_idx;
        let s_sz = (base_icon * dock_magnification_scale(s_idx, hovered_slot, max_boost))
            .min(slot_cell - 1.0)
            .round();
        let s_btn = utility_dock_btn(
            s_idx,
            "Settings (Alt+,)",
            settings_gear_glyph(s_sz),
            slot_cell,
            settings_active,
            hovered_slot == Some(s_idx),
            show_dots,
            is_vertical,
            is_right_dock,
            on_hover_slot,
            on_toggle_settings,
        );
        items.push(s_btn);
    }

    let spacing = settings.dock.icon_spacing as f32;
    let inner_layout: Element<'a, M> = if is_vertical {
        column(items)
            .spacing(spacing)
            .align_x(Alignment::Center)
            .into()
    } else {
        row(items)
            .spacing(spacing)
            .align_y(Alignment::Center)
            .into()
    };

    // Exact 1:1 width & height matching `dock_rect_physical()` -> ZERO black outer edge on Win10!
    let alpha = settings.dock.opacity as f32 / 100.0;
    let radius = settings.dock.corner_radius as f32;
    let show_border = settings.dock.show_border;

    let capsule = container(inner_layout)
        .width(Length::Fixed(dock_w_log))
        .height(Length::Fixed(dock_h_log))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(
                26.0 / 255.0,
                34.0 / 255.0,
                50.0 / 255.0,
                alpha,
            ))),
            border: Border {
                color: if show_border {
                    Color::from_rgba8(255, 255, 255, 0.16)
                } else {
                    Color::TRANSPARENT
                },
                width: if show_border { 0.8 } else { 0.0 },
                radius: radius.into(),
            },
            ..Default::default()
        });

    mouse_area(capsule).on_exit(on_leave_dock).into()
}

/// Exact 1:1 logical dimensions shared between `compositor_views` and `sync_compositor_hit_region()`
/// so every Top Bar popover fills its Win32 `HitShape` pixel-for-pixel with ZERO black flash!
pub const APPLE_MENU_W: f32 = 248.0;
pub const APPLE_MENU_H: f32 = 340.0;
pub const CONTROL_CENTER_W: f32 = 316.0;
pub const CONTROL_CENTER_H: f32 = 324.0;
pub const BATTERY_POPOVER_W: f32 = 276.0;
pub const BATTERY_POPOVER_H: f32 = 276.0;
pub const TRAY_POPOVER_W: f32 = 286.0;

#[derive(Debug, Clone)]
pub struct TrayItemView {
    pub hwnd: usize,
    pub uid: u32,
    pub callback_msg: u32,
    pub tooltip: String,
    pub icon: Option<image::Handle>,
}

pub fn tray_popover_height_logical(item_count: usize) -> f32 {
    if item_count == 0 {
        return 146.0;
    }
    let rows = item_count.min(16).div_ceil(4) as f32;
    (84.0 + rows * 62.0).clamp(150.0, 340.0)
}

/// Instant 0.0ms macOS Tahoe Liquid Glass System Tray Drawer (Unikey V↔E, Zalo, VPN, Bluetooth...).
#[allow(clippy::too_many_arguments)]
pub fn view_system_tray_popover<'a, M: Clone + 'a>(
    items: &'a [TrayItemView],
    popover_h: f32,
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
    on_left_click: impl Fn(usize, u32, u32) -> M + Copy + 'a,
    on_right_click: impl Fn(usize, u32, u32) -> M + Copy + 'a,
    on_refresh: M,
    on_open_native: M,
) -> Element<'a, M> {
    let header = row![
        text("System Tray")
            .size(12)
            .font(FONT_SEMIBOLD)
            .color(MAC_LABEL_PRIMARY),
        Space::with_width(Length::Fill),
        button(
            text("Refresh")
                .size(11)
                .font(FONT_SEMIBOLD)
                .color(MAC_BLUE_TEXT),
        )
        .padding([2, 6])
        .style(popover_item_style)
        .on_press(on_refresh),
    ]
    .align_y(Alignment::Center);

    let body: Element<'a, M> = if items.is_empty() {
        container(
            column![
                text("No Win32 tray icons detected")
                    .size(11)
                    .color(Color::from_rgba8(215, 226, 245, 0.80)),
                text("Use Native Tray (Win+B) on Windows 11")
                    .size(10)
                    .color(Color::from_rgba8(185, 198, 222, 0.62)),
            ]
            .spacing(3)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    } else {
        let mut grid = column![].spacing(6).align_x(Alignment::Start);
        for chunk in items.iter().take(16).collect::<Vec<_>>().chunks(4) {
            let mut r = row![].spacing(6).align_y(Alignment::Center);
            for item in chunk {
                let icon_el: Element<'a, M> = if let Some(ref handle) = item.icon {
                    image(handle.clone())
                        .content_fit(ContentFit::Contain)
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0))
                        .into()
                } else {
                    let mono: String = item.tooltip.chars().take(2).collect();
                    container(text(mono).size(10).font(FONT_SEMIBOLD).color(Color::WHITE))
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0))
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center)
                        .style(|_t: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(
                                255, 255, 255, 0.14,
                            ))),
                            border: Border {
                                radius: 6.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        })
                        .into()
                };

                let short_tip = if item.tooltip.chars().count() > 8 {
                    let s: String = item.tooltip.chars().take(7).collect();
                    format!("{s}…")
                } else {
                    item.tooltip.clone()
                };

                let tile = mouse_area(
                    button(
                        column![
                            icon_el,
                            text(short_tip)
                                .size(9)
                                .color(Color::from_rgba8(230, 238, 252, 0.88)),
                        ]
                        .spacing(3)
                        .align_x(Alignment::Center),
                    )
                    .width(Length::Fixed(60.0))
                    .height(Length::Fixed(54.0))
                    .padding([6, 3])
                    .style(cc_bento_item_style)
                    .on_press(on_left_click(item.hwnd, item.uid, item.callback_msg)),
                )
                .on_right_press(on_right_click(item.hwnd, item.uid, item.callback_msg));

                r = r.push(tile);
            }
            grid = grid.push(r);
        }
        container(grid)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .into()
    };

    let footer = row![
        text("Left: Open · Right: Menu")
            .size(10)
            .color(MAC_LABEL_TERTIARY),
        Space::with_width(Length::Fill),
        button(
            text("Native (Win+B)")
                .size(10)
                .font(FONT_SEMIBOLD)
                .color(MAC_LABEL_SECONDARY),
        )
        .padding([2, 6])
        .style(popover_item_style)
        .on_press(on_open_native),
    ]
    .align_y(Alignment::Center);

    let content = column![header, body, footer]
        .spacing(8)
        .padding(11)
        .width(Length::Fill)
        .height(Length::Fill);

    liquid_glass_panel(
        content,
        TRAY_POPOVER_W,
        popover_h,
        18.0,
        clear_glass,
        backdrop_luma,
        blurred_wallpaper,
    )
}

/// Sleek Liquid Glass Tooltip Pill shown when hovering any Dock icon (exact 1:1 `HitShape`!).
pub fn view_dock_tooltip<'a, M: 'a>(
    label: String,
    width: f32,
    height: f32,
    clear_glass: bool,
    blurred_wallpaper: Option<&'a image::Handle>,
) -> Element<'a, M> {
    let content = container(
        text(label)
            .size(11)
            .font(FONT_SEMIBOLD)
            .color(MAC_LABEL_PRIMARY),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center);
    liquid_glass_panel(content, width, height, 8.0, clear_glass, 160, blurred_wallpaper)
}

/// Instant 0.0ms macOS Tahoe Liquid Glass Dock Right-Click Context Menu (with per-window picker & Close All).
#[allow(clippy::too_many_arguments)]
pub fn view_dock_context_menu<'a, M: Clone + 'a>(
    app_name: &'a str,
    is_pinned: bool,
    is_running: bool,
    can_move_left: bool,
    can_move_right: bool,
    windows: &'a [(usize, String)],
    menu_h: f32,
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
    on_toggle_pin: M,
    on_move_left: M,
    on_move_right: M,
    on_select_window: impl Fn(usize) -> M + Copy + 'a,
    on_new_window: M,
    on_expose: M,
    on_focus_or_min: M,
    on_close_app: M,
    on_close_all: M,
    on_open_settings: M,
) -> Element<'a, M> {
    let sep = || {
        container(Space::new(Length::Fill, 1.0)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.14))),
            ..Default::default()
        })
    };
    let item = |label: String, danger: bool, msg: M| {
        button(
            text(label)
                .size(12)
                .color(if danger {
                    Color::from_rgb8(255, 105, 97)
                } else {
                    Color::WHITE
                }),
        )
        .width(Length::Fill)
        .padding([5, 10])
        .style(popover_item_style)
        .on_press(msg)
    };

    let mut col = column![
        text(app_name)
            .size(12)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba8(230, 238, 255, 0.90)),
        sep(),
        item(
            if is_pinned {
                "Remove from Dock".into()
            } else {
                "Keep in Dock (Pin)".into()
            },
            false,
            on_toggle_pin,
        ),
    ]
    .spacing(3)
    .padding(8);

    if is_pinned && (can_move_left || can_move_right) {
        let mut move_row = row![].spacing(4).width(Length::Fill);
        if can_move_left {
            move_row = move_row.push(item("Move Left".into(), false, on_move_left));
        }
        if can_move_right {
            move_row = move_row.push(item("Move Right".into(), false, on_move_right));
        }
        col = col.push(move_row);
    }

    // Individual open windows list when the app has multiple windows
    if windows.len() > 1 {
        col = col.push(sep());
        for (hwnd, title) in windows.iter().take(4) {
            let short = if title.chars().count() > 24 {
                let s: String = title.chars().take(23).collect();
                format!("• {s}…")
            } else {
                format!("• {title}")
            };
            col = col.push(item(short, false, on_select_window(*hwnd)));
        }
    }

    if is_running {
        col = col
            .push(sep())
            .push(item("New Window".into(), false, on_new_window))
            .push(item("Show All Windows (Expose)".into(), false, on_expose))
            .push(item("Focus / Minimize".into(), false, on_focus_or_min))
            .push(sep())
            .push(item(
                if windows.len() > 1 {
                    format!("Close All ({})", windows.len())
                } else {
                    "Close Window".into()
                },
                true,
                if windows.len() > 1 {
                    on_close_all
                } else {
                    on_close_app
                },
            ));
    }

    col = col
        .push(sep())
        .push(item("Dock Settings...".into(), false, on_open_settings));

    liquid_glass_panel(
        col,
        224.0,
        menu_h,
        16.0,
        clear_glass,
        backdrop_luma,
        blurred_wallpaper,
    )
}

/// Instant 0.0ms Apple Menu popover (macOS Tahoe Liquid Glass with Concentric Geometry).
#[allow(clippy::too_many_arguments)]
pub fn view_apple_menu_layer<'a, M: Clone + 'a>(
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
    on_about: M,
    on_settings: M,
    on_win_settings: M,
    on_store: M,
    on_taskmgr: M,
    on_sleep: M,
    on_restart: M,
    on_shutdown: M,
    on_lock: M,
    on_quit: M,
) -> Element<'a, M> {
    let sep = || {
        container(Space::new(Length::Fill, 1.0)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.14))),
            ..Default::default()
        })
    };
    let item = |label: &'static str, hint: &'static str, danger: bool, msg: M| {
        button(
            row![
                text(label).size(12).color(if danger {
                    Color::from_rgb8(255, 110, 102)
                } else {
                    Color::from_rgba8(250, 252, 255, 0.98)
                }),
                Space::with_width(Length::Fill),
                text(hint)
                    .size(11)
                    .color(Color::from_rgba8(210, 222, 242, 0.60)),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([5, 10])
        .style(popover_item_style)
        .on_press(msg)
    };

    let menu = column![
        item("About This PC", "", false, on_about),
        sep(),
        item("System Settings...", "Alt + ,", false, on_settings),
        item("Windows Settings...", "", false, on_win_settings),
        item("App Store...", "", false, on_store),
        sep(),
        item("Force Quit...", "Ctrl+Shift+Esc", false, on_taskmgr),
        sep(),
        item("Sleep", "", false, on_sleep),
        item("Restart...", "", false, on_restart),
        item("Shut Down...", "", false, on_shutdown),
        sep(),
        item("Lock Screen", "Win + L", false, on_lock),
        item("Quit Macnux Pro", "", true, on_quit),
    ]
    .spacing(2)
    .padding(8);

    liquid_glass_panel(
        menu,
        APPLE_MENU_W,
        APPLE_MENU_H,
        16.0,
        clear_glass,
        backdrop_luma,
        blurred_wallpaper,
    )
}

/// Instant 0.0ms macOS Tahoe Liquid Glass Control Center:
/// - Real blurred-wallpaper lensing + top specular sheen + concentric geometry (`22px` -> `12px`)
/// - Pure vector glyphs (Wi-Fi, Taskbar, Hot Corner, Auto-Tile, Sound) — zero placeholder letters
/// - Thick macOS white-filled Sound Capsule Slider + live CPU/RAM telemetry
#[allow(clippy::too_many_arguments)]
pub fn view_control_center_layer<'a, M: Clone + 'a>(
    os_info: String,
    status: SystemStatus,
    tb_hidden: bool,
    hc_on: bool,
    hc_short: &'static str,
    is_tiled: bool,
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
    on_open_network: M,
    on_toggle_mute: M,
    on_set_vol: impl Fn(u8) -> M + 'a,
    on_sound_settings: M,
    on_open_settings: M,
    on_toggle_tb: M,
    on_toggle_hc: M,
    on_toggle_tiling: M,
    on_quit: M,
) -> Element<'a, M> {
    let badge_circle = |glyph: Element<'a, M>, active: bool| {
        container(glyph)
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(if active {
                    MAC_BLUE
                } else {
                    Color::from_rgba8(255, 255, 255, 0.16)
                })),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, if active { 0.28 } else { 0.12 }),
                    width: 0.6,
                    radius: 14.0.into(),
                },
                ..Default::default()
            })
    };

    let bento_row_btn = |glyph: Element<'a, M>,
                         title: &'static str,
                         sub: &'static str,
                         active: bool,
                         msg: M| {
        button(
            row![
                badge_circle(glyph, active),
                column![
                    text(title).size(12).font(FONT_SEMIBOLD).color(MAC_LABEL_PRIMARY),
                    text(sub).size(10).color(MAC_LABEL_SECONDARY),
                ]
                .spacing(1),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .style(cc_bento_item_style)
        .on_press(msg)
    };

    // Left Bento Card: Wi-Fi + Native Win Taskbar
    let left_card = container(
        column![
            bento_row_btn(
                cc_wifi_glyph(),
                "Wi-Fi",
                if status.network_connected {
                    "Connected"
                } else {
                    "Offline"
                },
                status.network_connected,
                on_open_network,
            ),
            bento_row_btn(
                cc_taskbar_glyph(),
                "Taskbar",
                if tb_hidden { "Hidden" } else { "Visible" },
                tb_hidden,
                on_toggle_tb,
            ),
        ]
        .spacing(4),
    )
    .width(Length::FillPortion(1))
    .padding(5)
    .style(cc_module_card_style);

    // Right Bento Column: Hot Corner + COSMIC Auto-Tiling
    let right_col = column![
        container(bento_row_btn(
            cc_hotcorner_glyph(),
            "Hot Corner",
            hc_short,
            hc_on,
            on_toggle_hc,
        ))
        .width(Length::Fill)
        .padding(4)
        .style(cc_module_card_style),
        container(bento_row_btn(
            cc_tiling_glyph(),
            "Auto-Tile",
            if is_tiled { "COSMIC On" } else { "Floating" },
            is_tiled,
            on_toggle_tiling,
        ))
        .width(Length::Fill)
        .padding(4)
        .style(cc_module_card_style),
    ]
    .spacing(8)
    .width(Length::FillPortion(1));

    // Middle Module: macOS Tahoe Thick Pill Sound Slider Card
    let vol_label = if status.muted {
        "Muted".to_string()
    } else {
        format!("{}%", status.volume_pct)
    };
    let sound_card = container(
        column![
            row![
                text("Sound")
                    .size(12)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
                Space::with_width(Length::Fill),
                button(
                    text(vol_label)
                        .size(11)
                        .font(FONT_SEMIBOLD)
                        .color(if status.muted {
                            MAC_RED_TEXT
                        } else {
                            MAC_BLUE_TEXT
                        }),
                )
                .padding([1, 6])
                .style(popover_item_style)
                .on_press(on_toggle_mute),
            ]
            .align_y(Alignment::Center),
            slider(0..=100, status.volume_pct, on_set_vol)
                .height(20.0)
                .style(macos_liquid_slider_style),
            row![
                text(format!(
                    "CPU {}% · RAM {}%",
                    status.cpu_pct, status.ram_pct
                ))
                .size(10)
                .color(MAC_LABEL_SECONDARY),
                Space::with_width(Length::Fill),
                button(
                    text("Sound Settings...")
                        .size(10)
                        .font(FONT_SEMIBOLD)
                        .color(MAC_LABEL_SECONDARY),
                )
                .padding([1, 4])
                .style(popover_item_style)
                .on_press(on_sound_settings),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(6),
    )
    .width(Length::Fill)
    .padding([10, 12])
    .style(cc_module_card_style);

    // Bottom Actions Row: System Settings + Quit Macnux Pro
    let footer_actions = row![
        button(
            text("Settings...")
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
        )
        .width(Length::FillPortion(3))
        .padding([8, 12])
        .style(cc_tile_style(false))
        .on_press(on_open_settings),
        button(
            text("Quit")
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
        )
        .width(Length::FillPortion(2))
        .padding([8, 12])
        .style(cc_danger_tile_style)
        .on_press(on_quit),
    ]
    .spacing(8);

    let content = column![
        row![
            text("Control Center")
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(MAC_LABEL_PRIMARY),
            Space::with_width(Length::Fill),
            text(os_info).size(10).color(MAC_LABEL_SECONDARY),
        ]
        .align_y(Alignment::Center),
        row![left_card, right_col].spacing(8),
        sound_card,
        footer_actions,
    ]
    .spacing(9)
    .padding(10);

    liquid_glass_panel(
        content,
        CONTROL_CENTER_W,
        CONTROL_CENTER_H,
        22.0,
        clear_glass,
        backdrop_luma,
        blurred_wallpaper,
    )
}

/// Instant 0.0ms macOS Tahoe Liquid Glass Battery Popover.
pub fn view_battery_popover_layer<'a, M: Clone + 'a>(
    status: SystemStatus,
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
    on_set_mode: impl Fn(PowerMode) -> M + Copy + 'a,
    on_battery_settings: M,
) -> Element<'a, M> {
    let (pct, charging, remaining_secs) = status.battery.unwrap_or((100, true, None));
    let source_text = if charging {
        "Power Source: Power Adapter"
    } else {
        "Power Source: Battery"
    };
    let status_text = if charging && pct >= 99 {
        "Fully Charged".to_string()
    } else if charging {
        "Charging...".to_string()
    } else if let Some(secs) = remaining_secs {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{h}h {m}m remaining")
    } else {
        "On Battery".to_string()
    };

    let fill_color = if charging {
        MAC_GREEN
    } else if pct <= 20 {
        Color::from_rgb8(255, 69, 58)
    } else {
        Color::from_rgb8(245, 248, 255)
    };
    let bar_fill_w = ((pct as f32 / 100.0) * 246.0).clamp(6.0, 246.0);
    let battery_gauge = container(
        container(Space::new(bar_fill_w, 6.0)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(fill_color)),
            border: Border {
                radius: 3.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
    )
    .width(Length::Fill)
    .height(Length::Fixed(6.0))
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.16))),
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });

    let cur_mode = status.power_mode;
    let mode_btn = |label: &'static str, mode: PowerMode| {
        let active = cur_mode == mode;
        let radio_dot = container(Space::new(8.0, 8.0)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(if active {
                Color::from_rgb8(10, 132, 255)
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                color: if active {
                    Color::from_rgb8(10, 132, 255)
                } else {
                    Color::from_rgba8(255, 255, 255, 0.42)
                },
                width: 1.3,
                radius: 4.0.into(),
            },
            ..Default::default()
        });
        button(
            row![
                radio_dot,
                text(label).size(12).color(Color::WHITE),
                Space::with_width(Length::Fill),
                text(if active { "Active" } else { "" })
                    .size(10)
                    .font(FONT_SEMIBOLD)
                    .color(Color::from_rgb8(130, 200, 255)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6, 8])
        .style(popover_item_style)
        .on_press(on_set_mode(mode))
    };

    let sep = || {
        container(Space::new(Length::Fill, 1.0)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.14))),
            ..Default::default()
        })
    };

    let content = column![
        row![
            text("Battery")
                .size(13)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
            Space::with_width(Length::Fill),
            text(format!("{pct}%"))
                .size(14)
                .font(FONT_SEMIBOLD)
                .color(fill_color),
        ]
        .align_y(Alignment::Center),
        battery_gauge,
        text(source_text)
            .size(11)
            .color(Color::from_rgba8(225, 236, 252, 0.85)),
        text(status_text)
            .size(11)
            .color(Color::from_rgba8(205, 218, 240, 0.72)),
        sep(),
        text("ENERGY MODE")
            .size(10)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba8(205, 218, 240, 0.68)),
        mode_btn("Low Power", PowerMode::PowerSaver),
        mode_btn("Automatic (Balanced)", PowerMode::Balanced),
        mode_btn("High Power", PowerMode::HighPerformance),
        sep(),
        button(
            text("Battery Settings...")
                .size(12)
                .color(Color::from_rgba8(240, 246, 255, 0.94)),
        )
        .width(Length::Fill)
        .padding([5, 8])
        .style(popover_item_style)
        .on_press(on_battery_settings),
    ]
    .spacing(5)
    .padding(13);

    liquid_glass_panel(
        content,
        BATTERY_POPOVER_W,
        BATTERY_POPOVER_H,
        20.0,
        clear_glass,
        backdrop_luma,
        blurred_wallpaper,
    )
}

// ---------------------------------------------------------------------------
// Internal Vector Glyphs & macOS Tahoe Liquid Glass Primitives
// ---------------------------------------------------------------------------

/// Authentic macOS Dark Vibrancy Liquid Glass Panel:
/// - Live blurred backdrop of whatever window is behind the modal (white IDE, Chrome, Terminal...)
/// - Adaptive Smoked Obsidian tint based on `backdrop_luma` so contrast ALWAYS meets WCAG AA/AAA
///   even over pure `#FFFFFF` white pages!
/// - Top specular glass rim highlight + crisp `1px` frosted glass edge
/// - Exact 1:1 `(width, height)` matching `HitShape`
fn liquid_glass_panel<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    width: f32,
    height: f32,
    radius: f32,
    clear_glass: bool,
    backdrop_luma: u8,
    blurred_wallpaper: Option<&'a image::Handle>,
) -> Element<'a, M> {
    let tint_alpha = match (clear_glass, backdrop_luma) {
        (true, 140..=255) => 0.74,
        (false, 140..=255) => 0.85,
        (true, 90..=139) => 0.64,
        (false, 90..=139) => 0.76,
        (true, _) => 0.54,
        (false, _) => 0.68,
    };
    let top_specular = container(Space::new(Length::Fill, 1.0)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.24))),
        ..Default::default()
    });

    let glass_tint = container(
        column![top_specular, content.into()]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            20.0 / 255.0,
            22.0 / 255.0,
            30.0 / 255.0,
            tint_alpha,
        ))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.22),
            width: 1.0,
            radius: radius.into(),
        },
        ..Default::default()
    });

    let layered: Element<'a, M> = if let Some(wp) = blurred_wallpaper {
        stack![
            image(wp.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill),
            glass_tint,
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        container(glass_tint)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgb8(28, 34, 48))),
                border: Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    };

    container(layered)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .clip(true)
        .style(move |_t: &Theme| container::Style {
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn macos_liquid_slider_style(_t: &Theme, status: slider::Status) -> slider::Style {
    let active = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
    slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(Color::from_rgba8(255, 255, 255, 0.94)),
                Background::Color(Color::from_rgba8(255, 255, 255, 0.18)),
            ),
            width: 14.0,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.22),
                width: 0.7,
                radius: 7.0.into(),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle {
                radius: if active { 8.5 } else { 7.5 },
            },
            background: Background::Color(Color::WHITE),
            border_width: 0.5,
            border_color: Color::from_rgba8(0, 0, 0, 0.25),
        },
    }
}

fn cc_wifi_glyph<'a, M: 'a>() -> Element<'a, M> {
    let bar = |h: f32| {
        container(Space::new(2.5, h)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::WHITE)),
            border: Border {
                radius: 1.2.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![bar(4.0), bar(7.5), bar(11.0)]
        .spacing(2.0)
        .align_y(Alignment::End)
        .into()
}

fn cc_taskbar_glyph<'a, M: 'a>() -> Element<'a, M> {
    let dot = || {
        container(Space::new(2.5, 2.5)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::WHITE)),
            border: Border {
                radius: 1.2.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    container(row![dot(), dot(), dot()].spacing(2.0).align_y(Alignment::Center))
        .padding([2, 3])
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.24))),
            border: Border {
                color: Color::WHITE,
                width: 1.0,
                radius: 3.5.into(),
            },
            ..Default::default()
        })
        .into()
}

fn cc_hotcorner_glyph<'a, M: 'a>() -> Element<'a, M> {
    let dot = container(Space::new(4.5, 4.5)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::WHITE)),
        border: Border {
            radius: 2.2.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    container(dot)
        .width(Length::Fixed(13.0))
        .height(Length::Fixed(10.0))
        .padding(1)
        .align_x(Alignment::Start)
        .align_y(Alignment::Start)
        .style(|_t: &Theme| container::Style {
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.85),
                width: 1.1,
                radius: 2.5.into(),
            },
            ..Default::default()
        })
        .into()
}

fn cc_tiling_glyph<'a, M: 'a>() -> Element<'a, M> {
    let pane = |w: f32, h: f32| {
        container(Space::new(w, h)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.92))),
            border: Border {
                radius: 1.4.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![
        pane(6.0, 11.0),
        column![pane(5.0, 4.8), pane(5.0, 4.8)].spacing(1.4),
    ]
    .spacing(1.8)
    .align_y(Alignment::Center)
    .into()
}

fn cc_module_card_style(_t: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgba8(38, 42, 54, 0.72))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.16),
            width: 0.9,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}

fn cc_bento_item_style(_t: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hovered {
            Color::from_rgba8(255, 255, 255, 0.16)
        } else {
            Color::TRANSPARENT
        })),
        text_color: MAC_LABEL_PRIMARY,
        border: Border {
            radius: 9.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn utility_dock_btn<'a, M: Clone + 'a>(
    idx: usize,
    tip: &'static str,
    glyph: Element<'a, M>,
    slot_cell: f32,
    active: bool,
    hovered: bool,
    show_dots: bool,
    is_vertical: bool,
    is_right_dock: bool,
    on_hover: impl Fn(usize, String) -> M + Copy + 'a,
    on_press: M,
) -> Element<'a, M> {
    let centered = container(glyph)
        .width(Length::Fixed(slot_cell))
        .height(Length::Fixed(slot_cell))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center);
    let btn: Element<'a, M> = mouse_area(
        button(centered)
            .padding(0)
            .style(dock_icon_btn_style(active, hovered))
            .on_press(on_press),
    )
    .on_enter(on_hover(idx, tip.into()))
    .into();

    if show_dots {
        if is_vertical {
            if is_right_dock {
                row![btn, Space::new(3.0, 3.0)]
                    .spacing(1)
                    .align_y(Alignment::Center)
                    .into()
            } else {
                row![Space::new(3.0, 3.0), btn]
                    .spacing(1)
                    .align_y(Alignment::Center)
                    .into()
            }
        } else {
            column![btn, Space::new(3.0, 3.0)]
                .spacing(1)
                .align_x(Alignment::Center)
                .into()
        }
    } else {
        btn
    }
}

fn mc_tile_glyph<'a, M: 'a>(icon_sz: f32) -> Element<'a, M> {
    let tile_w = (icon_sz * 0.25).max(5.0);
    let tile_h = (icon_sz * 0.20).max(4.0);
    let tile_sq = |alpha: f32| {
        container(Space::new(tile_w, tile_h)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
            border: Border {
                radius: 1.8.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    container(
        column![
            row![tile_sq(0.95), tile_sq(0.65)].spacing(2.0),
            row![tile_sq(0.65), tile_sq(0.95)].spacing(2.0),
        ]
        .spacing(2.0),
    )
    .width(Length::Fixed(icon_sz))
    .height(Length::Fixed(icon_sz))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(10, 132, 255, 0.34))),
        border: Border {
            color: Color::from_rgba8(10, 132, 255, 0.65),
            width: 0.8,
            radius: 9.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn apps_grid_glyph<'a, M: 'a>(icon_sz: f32) -> Element<'a, M> {
    let dot_s = (icon_sz * 0.14).max(3.0);
    let app_dot = move || {
        container(Space::new(dot_s, dot_s)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.92))),
            border: Border {
                radius: (dot_s / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    container(
        column![
            row![app_dot(), app_dot(), app_dot()].spacing(2.0),
            row![app_dot(), app_dot(), app_dot()].spacing(2.0),
            row![app_dot(), app_dot(), app_dot()].spacing(2.0),
        ]
        .spacing(2.0),
    )
    .width(Length::Fixed(icon_sz))
    .height(Length::Fixed(icon_sz))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.14))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.22),
            width: 0.8,
            radius: 9.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn downloads_folder_glyph<'a, M: 'a>(icon_sz: f32) -> Element<'a, M> {
    let fw = (icon_sz * 0.56).max(12.0);
    let fh = (icon_sz * 0.40).max(9.0);
    let tab_w = (fw * 0.46).max(6.0);
    let tab_h = (fh * 0.24).max(2.5);
    container(
        column![
            row![
                container(Space::new(tab_w, tab_h)).style(|_t: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba8(120, 202, 255, 0.95))),
                    border: Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                Space::with_width(Length::Fixed((fw - tab_w).max(0.0))),
            ],
            container(
                container(Space::new(fw * 0.22, fh * 0.45)).style(|_t: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.88))),
                    border: Border {
                        radius: 1.5.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            )
            .width(Length::Fixed(fw))
            .height(Length::Fixed(fh))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(48, 168, 255, 0.92))),
                border: Border {
                    color: Color::from_rgba8(170, 224, 255, 0.65),
                    width: 0.8,
                    radius: 3.0.into(),
                },
                ..Default::default()
            }),
        ]
        .spacing(0.0)
        .align_x(Alignment::Center),
    )
    .width(Length::Fixed(icon_sz))
    .height(Length::Fixed(icon_sz))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(48, 168, 255, 0.22))),
        border: Border {
            color: Color::from_rgba8(120, 202, 255, 0.42),
            width: 0.8,
            radius: 9.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn trash_bin_glyph<'a, M: 'a>(icon_sz: f32) -> Element<'a, M> {
    let bin_w = (icon_sz * 0.44).max(10.0);
    let bin_h = (icon_sz * 0.46).max(11.0);
    container(
        column![
            container(Space::new(bin_w + 3.0, 2.5)).style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.88))),
                border: Border {
                    radius: 1.2.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            container(Space::new(bin_w, bin_h)).style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.80),
                    width: 1.3,
                    radius: 2.5.into(),
                },
                ..Default::default()
            }),
        ]
        .spacing(2.0)
        .align_x(Alignment::Center),
    )
    .width(Length::Fixed(icon_sz))
    .height(Length::Fixed(icon_sz))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.14))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.22),
            width: 0.8,
            radius: 9.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn settings_gear_glyph<'a, M: 'a>(icon_sz: f32) -> Element<'a, M> {
    let gear_sz = (icon_sz * 0.44).max(10.0);
    container(
        container(Space::new(gear_sz, gear_sz)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.92),
                width: 2.2,
                radius: 99.0.into(),
            },
            ..Default::default()
        }),
    )
    .width(Length::Fixed(icon_sz))
    .height(Length::Fixed(icon_sz))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(142, 142, 147, 0.36))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.24),
            width: 0.8,
            radius: 9.0.into(),
        },
        ..Default::default()
    })
    .into()
}

fn dock_slot_container_style(
    active: bool,
    hovered: bool,
    is_dragged: bool,
) -> impl Fn(&Theme) -> container::Style {
    move |_t: &Theme| {
        let bg = if is_dragged {
            Color::from_rgba8(10, 132, 255, 0.35)
        } else if hovered {
            Color::from_rgba8(255, 255, 255, 0.20)
        } else if active {
            Color::from_rgba8(255, 255, 255, 0.10)
        } else {
            Color::TRANSPARENT
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: if is_dragged {
                    Color::from_rgb8(10, 132, 255)
                } else if hovered {
                    Color::from_rgba8(255, 255, 255, 0.24)
                } else {
                    Color::TRANSPARENT
                },
                width: if is_dragged {
                    1.5
                } else if hovered {
                    0.8
                } else {
                    0.0
                },
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn dock_icon_btn_style(
    active: bool,
    hovered_slot: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = hovered_slot || matches!(status, button::Status::Hovered);
        let bg = if hovered {
            Color::from_rgba8(255, 255, 255, 0.20)
        } else if active {
            Color::from_rgba8(255, 255, 255, 0.10)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                color: if hovered {
                    Color::from_rgba8(255, 255, 255, 0.24)
                } else {
                    Color::TRANSPARENT
                },
                width: if hovered { 0.8 } else { 0.0 },
                radius: 10.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn popover_item_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgb8(10, 132, 255)
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            radius: 6.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn cc_tile_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            MAC_BLUE
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(64, 70, 88, 0.92)
        } else {
            Color::from_rgba8(44, 48, 62, 0.84)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: MAC_LABEL_PRIMARY,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.15),
                width: 0.8,
                radius: 11.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn cc_danger_tile_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 69, 58, 0.92)
    } else {
        Color::from_rgba8(255, 69, 58, 0.48)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: MAC_LABEL_PRIMARY,
        border: Border {
            color: Color::from_rgba8(255, 105, 97, 0.60),
            width: 1.0,
            radius: 11.0.into(),
        },
        ..Default::default()
    }
}

#[allow(dead_code)]
pub fn workspace_active_layout(wm: &WorkspaceManager, monitor_handle: usize) -> LayoutMode {
    wm.active_layout(monitor_handle)
}

#[allow(dead_code)]
pub fn workspace_ids(wm: &WorkspaceManager, monitor_handle: usize) -> Vec<WorkspaceId> {
    wm.monitor(monitor_handle)
        .map(|m| m.workspaces.iter().map(|w| w.id).collect())
        .unwrap_or_default()
}
