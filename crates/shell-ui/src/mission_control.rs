use std::collections::HashMap;

use iced::widget::{button, column, container, image, row, stack, text, text_input, Space};
use iced::{Alignment, Background, Border, Color, ContentFit, Element, Length, Theme};

use win32_platform::monitor::{MonitorInfo, Rect};
use win32_platform::thumbnail::LiveThumbnailPopup;
use win32_platform::window::{
    compute_thumbnail_crop, find_window_by_title, focus_window, is_live_thumbnail_eligible,
    make_non_occluding_overlay, NativeWindowInfo,
};
use wm_core::{WorkspaceId, WorkspaceManager};

pub const MC_WINDOW_TITLE: &str = "Aether Shell — Mission Control";
pub const MC_PAD_X: f32 = 44.0;
pub const MC_PAD_TOP: f32 = 18.0;
pub const MC_SPACES_STRIP_H: f32 = 96.0;
pub const MC_SEARCH_PILL_H: f32 = 34.0;
pub const MC_SECTION_GAP: f32 = 14.0;
pub const MC_GRID_START_Y: f32 =
    MC_PAD_TOP + MC_SPACES_STRIP_H + MC_SECTION_GAP + MC_SEARCH_PILL_H + 18.0; // 180.0 exact
pub const MC_GRID_GAP: f32 = 28.0;
pub const LABEL_PILL_H: f32 = 28.0;

#[derive(Debug, Clone)]
pub struct CardSlot {
    pub hwnd: usize,
    pub workspace_id: WorkspaceId,
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub is_live: bool,
    pub preview_screen_physical: Rect,
}

#[derive(Debug, Clone)]
pub struct GridLayout {
    pub cols: usize,
    pub slot_w: f32,
    pub slot_h: f32,
    pub slots: Vec<CardSlot>,
}

/// Manages active RAII click-through `LiveThumbnailPopup` windows sitting above Mission Control.
#[derive(Default)]
pub struct MissionControlState {
    pub search_query: String,
    /// `None` = All Spaces, `Some(ws_id)` = Filter to specific Space
    pub filter_workspace: Option<WorkspaceId>,
    /// `Some((app_id, app_name))` = macOS App Exposé mode (only windows of that app)
    pub filter_app: Option<(String, String)>,
    pub overlay_hwnd: Option<usize>,
    pub popups: Vec<LiveThumbnailPopup>,
}

impl MissionControlState {
    pub fn reset(&mut self, active_ws: WorkspaceId, filter_app: Option<(String, String)>) {
        self.search_query.clear();
        self.filter_workspace = if filter_app.is_some() {
            None
        } else {
            Some(active_ws)
        };
        self.filter_app = filter_app;
        self.overlay_hwnd = None;
        self.popups.clear();
    }

    pub fn bind_overlay_hwnd(&mut self) {
        self.overlay_hwnd = find_window_by_title(MC_WINDOW_TITLE);
    }

    /// Spawns/updates dedicated click-through `WS_POPUP` DWM live thumbnail windows above `wgpu`,
    /// marks the Mission Control backdrop `WS_EX_LAYERED` (so Chrome never pauses YouTube video!),
    /// and reveals backdrop + all popups atomically in ONE VSync frame.
    pub fn sync_live_thumbnails(&mut self, layout: &GridLayout) {
        self.popups.clear();
        if self.overlay_hwnd.is_none() {
            self.overlay_hwnd = find_window_by_title(MC_WINDOW_TITLE);
        }
        if let Some(mc_hwnd) = self.overlay_hwnd {
            make_non_occluding_overlay(mc_hwnd, 246);
        }

        let mut created = Vec::new();
        for slot in &layout.slots {
            if !slot.is_live {
                continue;
            }
            let crop = compute_thumbnail_crop(slot.hwnd);
            if let Ok(popup) = LiveThumbnailPopup::create_hidden(
                self.overlay_hwnd,
                slot.hwnd,
                slot.preview_screen_physical,
                crop,
            ) {
                created.push(popup);
            }
        }
        LiveThumbnailPopup::reveal_batch_with_owner(self.overlay_hwnd, &created);
        // Ensure Mission Control receives keyboard focus immediately so `Esc` and typing work 100%
        if let Some(mc_hwnd) = self.overlay_hwnd {
            focus_window(mc_hwnd);
        }
        self.popups = created;
    }
}

/// Computes a deterministic macOS-style borderless spatial grid and exact physical screen
/// coordinates for each floating live window thumbnail.
pub fn compute_grid_layout(
    monitor: &MonitorInfo,
    wm: &WorkspaceManager,
    window_index: &HashMap<usize, NativeWindowInfo>,
    filter_workspace: Option<WorkspaceId>,
    filter_app_id: Option<&str>,
    search_query: &str,
) -> GridLayout {
    let query = search_query.trim().to_lowercase();
    let mut items: Vec<(WorkspaceId, &NativeWindowInfo)> = Vec::new();

    if let Some(mon) = wm.monitor(monitor.handle) {
        for ws in &mon.workspaces {
            if let Some(only_ws) = filter_workspace {
                if ws.id != only_ws {
                    continue;
                }
            }
            for &hwnd in &ws.windows {
                if let Some(info) = window_index.get(&hwnd) {
                    if let Some(app_id) = filter_app_id {
                        if info.app_id != app_id {
                            continue;
                        }
                    }
                    if query.is_empty()
                        || info.title.to_lowercase().contains(&query)
                        || info.app_name.to_lowercase().contains(&query)
                    {
                        items.push((ws.id, info));
                    }
                }
            }
        }
    }

    // Deterministic Spatial Sort: Workspace ID, then screen row band, then left-to-right X
    items.sort_by_key(|(ws_id, info)| {
        (
            *ws_id,
            info.visible_frame.top / 160,
            info.visible_frame.left,
        )
    });

    let count = items.len();
    let cols = match count {
        0..=1 => 1,
        2..=4 => 2,
        5..=9 => 3,
        _ => 4,
    };
    let rows = count.div_ceil(cols).max(1);

    let mc_w = monitor.logical_width();
    let mc_h = monitor.logical_height();
    let grid_w = (mc_w - MC_PAD_X * 2.0).max(320.0);
    let grid_h = (mc_h - MC_GRID_START_Y - 36.0).max(200.0);

    let slot_w = (grid_w - MC_GRID_GAP * (cols.saturating_sub(1)) as f32) / cols as f32;
    let max_slot_h = (grid_h - MC_GRID_GAP * (rows.saturating_sub(1)) as f32) / rows as f32;
    let slot_h = max_slot_h.min(slot_w * 0.66).max(150.0);

    let scale = monitor.scale_factor;
    let mon_left = monitor.bounds.left;
    let mon_top = monitor.bounds.top;
    let mut slots = Vec::with_capacity(count);

    for (idx, (ws_id, info)) in items.into_iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let slot_x = MC_PAD_X + c as f32 * (slot_w + MC_GRID_GAP);
        let slot_y = MC_GRID_START_Y + r as f32 * (slot_h + MC_GRID_GAP);

        // Borderless preview area sits above the floating macOS [Icon + Title] pill
        let prev_x = slot_x + 4.0;
        let prev_y = slot_y + 4.0;
        let prev_w = (slot_w - 8.0).max(40.0);
        let prev_h = (slot_h - LABEL_PILL_H - 14.0).max(40.0);

        let fw = info.visible_frame.width().max(1) as f32;
        let fh = info.visible_frame.height().max(1) as f32;
        let aspect = (fw / fh).clamp(0.5, 2.8);
        let (fit_w, fit_h) = if prev_w / prev_h > aspect {
            (prev_h * aspect, prev_h)
        } else {
            (prev_w, prev_w / aspect)
        };
        let fit_x = prev_x + (prev_w - fit_w) / 2.0;
        let fit_y = prev_y + (prev_h - fit_h) / 2.0;

        let preview_screen_physical = Rect {
            left: mon_left + (fit_x * scale).round() as i32,
            top: mon_top + (fit_y * scale).round() as i32,
            right: mon_left + ((fit_x + fit_w) * scale).round() as i32,
            bottom: mon_top + ((fit_y + fit_h) * scale).round() as i32,
        };

        slots.push(CardSlot {
            hwnd: info.hwnd,
            workspace_id: ws_id,
            app_id: info.app_id.clone(),
            app_name: info.app_name.clone(),
            title: info.title.clone(),
            is_live: is_live_thumbnail_eligible(info.hwnd),
            preview_screen_physical,
        });
    }

    GridLayout {
        cols,
        slot_w,
        slot_h,
        slots,
    }
}

pub fn search_input_id() -> text_input::Id {
    text_input::Id::new("mc-search-input")
}

#[allow(clippy::too_many_arguments)]
pub fn view_mission_control<'a, M: Clone + 'a>(
    wm: &WorkspaceManager,
    monitor_handle: usize,
    mc: &MissionControlState,
    layout: &GridLayout,
    snapshots: &'a HashMap<usize, image::Handle>,
    app_icons: &'a HashMap<String, image::Handle>,
    blurred_wallpaper: Option<&'a image::Handle>,
    space_wallpaper: Option<&'a image::Handle>,
    on_filter_ws: impl Fn(Option<WorkspaceId>) -> M + Copy + 'a,
    on_create_ws: M,
    on_search_change: impl Fn(String) -> M + 'a,
    on_search_submit: M,
    on_select_window: impl Fn(usize) -> M + Copy + 'a,
    on_close: M,
) -> Element<'a, M> {
    // 1. macOS Top Spaces Strip: Centered 16:9 miniature wallpaper thumbnails (`Desktop 1`, `Desktop 2`, ...)
    let mut spaces_strip = row![].spacing(14).align_y(Alignment::Center);

    // Subtle "All" Space miniature on left
    spaces_strip = spaces_strip.push(space_thumbnail_button(
        "All Spaces".into(),
        "All".into(),
        None,
        mc.filter_workspace.is_none(),
        on_filter_ws(None),
    ));

    if let Some(mon) = wm.monitor(monitor_handle) {
        for ws in &mon.workspaces {
            let is_selected = mc.filter_workspace == Some(ws.id);
            let label = format!("Desktop {}", ws.name);
            spaces_strip = spaces_strip.push(space_thumbnail_button(
                label,
                ws.name.clone(),
                space_wallpaper,
                is_selected,
                on_filter_ws(Some(ws.id)),
            ));
        }
    }

    // Authentic macOS circular `+` button at the right end of Spaces Strip
    spaces_strip = spaces_strip.push(
        button(
            container(text("+").size(20).color(Color::WHITE))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(34.0))
        .style(glass_circle_btn_style)
        .on_press(on_create_ws),
    );

    let top_strip = container(
        row![
            Space::with_width(Length::Fill),
            spaces_strip,
            Space::with_width(Length::Fill),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(MC_SPACES_STRIP_H))
    .center_y(Length::Fill);

    // 2. Centered Compact macOS Spotlight Search Pill (or App Exposé header badge)
    let placeholder = match &mc.filter_app {
        Some((_, app_name)) => format!("App Exposé · {app_name} — type to filter..."),
        None => "Search windows...".into(),
    };
    let spotlight_input = text_input(&placeholder, &mc.search_query)
        .id(search_input_id())
        .size(13)
        .padding([7, 14])
        .width(Length::Fixed(340.0))
        .style(spotlight_input_style)
        .on_input(on_search_change)
        .on_submit(on_search_submit);

    let search_row = row![
        Space::with_width(Length::Fill),
        spotlight_input,
        Space::with_width(Length::Fill),
        button(text("Esc").size(11).color(Color::from_rgb8(210, 220, 235)))
            .padding([5, 10])
            .style(subtle_glass_pill_style)
            .on_press(on_close),
    ]
    .height(Length::Fixed(MC_SEARCH_PILL_H))
    .align_y(Alignment::Center);

    // 3. Borderless Floating Windows Grid (No heavy card boxes!)
    let mut grid_col = column![].spacing(MC_GRID_GAP);
    if layout.slots.is_empty() {
        grid_col = grid_col.push(
            container(
                text("No windows in this Desktop")
                    .size(15)
                    .color(Color::from_rgba8(235, 240, 250, 0.72)),
            )
            .width(Length::Fill)
            .height(Length::Fixed(220.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        );
    } else {
        for chunk in layout.slots.chunks(layout.cols) {
            let mut r = row![].spacing(MC_GRID_GAP);
            for slot in chunk {
                let inner_preview: Element<'a, M> = if slot.is_live {
                    Space::new(Length::Fill, Length::Fill).into()
                } else if let Some(handle) = snapshots.get(&slot.hwnd) {
                    image(handle.clone())
                        .content_fit(ContentFit::Contain)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                } else {
                    text("Minimized")
                        .size(12)
                        .color(Color::from_rgba8(220, 228, 242, 0.55))
                        .into()
                };

                // Borderless hoverable hit-target (glows with Apple Blue #0A84FF ring on hover)
                let preview_surface = button(
                    container(inner_preview)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fixed((layout.slot_h - LABEL_PILL_H - 6.0).max(40.0)))
                .padding(3)
                .style(borderless_window_hover_style)
                .on_press(on_select_window(slot.hwnd));

                // Floating macOS Glass Badge below the window: [18px App Icon]  App Name · Short Title
                let mut pill_row = row![].spacing(6).align_y(Alignment::Center);
                if let Some(icon_handle) = app_icons.get(&slot.app_id) {
                    pill_row = pill_row.push(
                        image(icon_handle.clone())
                            .width(Length::Fixed(16.0))
                            .height(Length::Fixed(16.0)),
                    );
                }
                let short_title: String = slot.title.chars().take(24).collect();
                let label_text = if mc.filter_workspace.is_none() {
                    format!("{} · {}  (D{})", slot.app_name, short_title, slot.workspace_id)
                } else {
                    format!("{} · {}", slot.app_name, short_title)
                };
                pill_row = pill_row.push(text(label_text).size(12).color(Color::WHITE));

                let floating_label = container(pill_row)
                    .padding([4, 12])
                    .height(Length::Fixed(LABEL_PILL_H))
                    .center_y(Length::Fill)
                    .style(|_theme: &Theme| container::Style {
                        background: Some(Background::Color(Color::from_rgba8(20, 24, 34, 0.78))),
                        border: Border {
                            color: Color::from_rgba8(255, 255, 255, 0.18),
                            width: 1.0,
                            radius: 14.0.into(),
                        },
                        ..Default::default()
                    });

                let window_slot = column![preview_surface, floating_label]
                    .spacing(6)
                    .width(Length::Fixed(layout.slot_w))
                    .height(Length::Fixed(layout.slot_h))
                    .align_x(Alignment::Center);

                r = r.push(window_slot);
            }
            grid_col = grid_col.push(r);
        }
    }

    let foreground = container(
        column![top_strip, search_row, grid_col]
            .spacing(MC_SECTION_GAP)
            .padding([MC_PAD_TOP, MC_PAD_X]),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    // Layer real blurred Desktop Wallpaper underneath Mission Control!
    if let Some(wp) = blurred_wallpaper {
        stack![
            image(wp.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill),
            foreground
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        container(foreground)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(14, 18, 28, 0.94))),
                ..Default::default()
            })
            .into()
    }
}

fn space_thumbnail_button<'a, M: Clone + 'a>(
    label: String,
    fallback_badge: String,
    wallpaper: Option<&'a image::Handle>,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    let thumb_inner: Element<'a, M> = if let Some(wp) = wallpaper {
        image(wp.clone())
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        container(
            text(fallback_badge)
                .size(13)
                .color(Color::from_rgba8(230, 236, 248, 0.85)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    };

    let thumb_btn = button(thumb_inner)
        .width(Length::Fixed(116.0))
        .height(Length::Fixed(66.0))
        .padding(0)
        .style(space_thumb_style(selected))
        .on_press(on_press);

    column![
        thumb_btn,
        text(label).size(11).color(if selected {
            Color::WHITE
        } else {
            Color::from_rgba8(220, 226, 238, 0.72)
        }),
    ]
    .spacing(5)
    .align_x(Alignment::Center)
    .into()
}

fn space_thumb_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border_color = if selected {
            Color::from_rgb8(10, 132, 255) // Apple macOS System Blue
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.65)
        } else {
            Color::from_rgba8(255, 255, 255, 0.22)
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba8(26, 32, 46, 0.82))),
            text_color: Color::WHITE,
            border: Border {
                color: border_color,
                width: if selected { 2.5 } else { 1.0 },
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

fn borderless_window_hover_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hovered {
            Color::from_rgba8(10, 132, 255, 0.12)
        } else {
            Color::TRANSPARENT
        })),
        text_color: Color::WHITE,
        border: Border {
            color: if hovered {
                Color::from_rgb8(10, 132, 255)
            } else {
                Color::TRANSPARENT
            },
            width: if hovered { 2.5 } else { 0.0 },
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

fn spotlight_input_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let focused = matches!(status, text_input::Status::Focused);
    text_input::Style {
        background: Background::Color(Color::from_rgba8(24, 28, 38, 0.78)),
        border: Border {
            color: if focused {
                Color::from_rgba8(10, 132, 255, 0.85)
            } else {
                Color::from_rgba8(255, 255, 255, 0.22)
            },
            width: 1.0,
            radius: 17.0.into(),
        },
        icon: Color::from_rgb8(170, 180, 198),
        placeholder: Color::from_rgba8(205, 214, 230, 0.55),
        value: Color::WHITE,
        selection: Color::from_rgba8(10, 132, 255, 0.45),
    }
}

fn glass_circle_btn_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 255, 255, 0.26)
    } else {
        Color::from_rgba8(255, 255, 255, 0.14)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.26),
            width: 1.0,
            radius: 17.0.into(),
        },
        ..Default::default()
    }
}

fn subtle_glass_pill_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 255, 255, 0.22)
    } else {
        Color::from_rgba8(255, 255, 255, 0.10)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.18),
            width: 1.0,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}
