//! Refined macOS-inspired Mission Control UI (100% Pure `Iced` GPU Scene):
//! - Controlled blurred Desktop Wallpaper + subtle adaptive dimming scrim (legible over bright & dark wallpapers)
//! - Top Frosted Spaces Shelf (`120px`) with horizontal scrolling, aligned `16:9` Desktop thumbnails,
//!   hover-reveal remove buttons, and a fully visible, aligned `+` Add Desktop card (never clipped!)
//! - Responsive Proportional Exposé Layout accounting for card header height & Dock edge insets across
//!   1, 2, 3, 4–6, and 7+ windows at 100%–200% DPI
//! - Cohesive Window Card system: clipped rounded real snapshots + Refined Liquid Glass fallback cards
//!   for minimized/inaccessible windows + hover-reveal workspace pills and close button

use std::collections::HashMap;

use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{
    button, column, container, image, mouse_area, row, scrollable, stack, text, text_input, Space,
};
use iced::{Alignment, Background, Border, Color, ContentFit, Element, Length, Shadow, Theme, Vector};

use crate::theme::FONT_SEMIBOLD;
use win32_platform::monitor::MonitorInfo;
use win32_platform::window::NativeWindowInfo;
use wm_core::{WorkspaceId, WorkspaceManager};

pub const MC_SPACES_SHELF_H: f32 = 120.0;
pub const MC_STAGE_PAD_X: f32 = 56.0;
pub const MC_STAGE_PAD_TOP: f32 = 22.0;
#[cfg(test)]
pub const MC_STAGE_PAD_BOTTOM: f32 = 96.0; // Clean breathing room above Liquid Glass Dock
pub const MC_EXPOSE_GAP: f32 = 24.0;
pub const MC_CARD_HEADER_H: f32 = 30.0;

#[derive(Debug, Clone)]
pub struct ExposeItem {
    pub hwnd: usize,
    pub workspace_id: WorkspaceId,
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub is_minimized: bool,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Default)]
pub struct ExposeLayout {
    pub rows: Vec<Vec<ExposeItem>>,
}

impl ExposeLayout {
    pub fn first_hwnd(&self) -> Option<usize> {
        self.rows.first().and_then(|r| r.first()).map(|i| i.hwnd)
    }

    pub fn hwnd_at(&self, index: usize) -> Option<usize> {
        self.rows.iter().flatten().nth(index).map(|i| i.hwnd)
    }

    pub fn total_count(&self) -> usize {
        self.rows.iter().map(|r| r.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| r.is_empty())
    }
}

#[derive(Default)]
pub struct MissionControlState {
    pub search_query: String,
    pub filter_workspace: Option<WorkspaceId>,
    pub filter_app: Option<(String, String)>,
    pub selected_idx: usize,
    pub hovered_hwnd: Option<usize>,
    pub hovered_space: Option<WorkspaceId>,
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
        self.selected_idx = 0;
        self.hovered_hwnd = None;
        self.hovered_space = None;
    }
}

/// Computes a responsive Proportional Exposé Row-Packing layout:
/// - Preserves each window's real aspect ratio & relative proportions.
/// - Evaluates candidate row counts and selects the balanced grid that maximizes preview area
///   while strictly reserving `MC_CARD_HEADER_H` per row and `dock_insets` on every edge.
/// - Supports 1, 2, 3, 4–6, and 7+ windows cleanly across 100%–200% DPI.
pub fn compute_expose_layout(
    monitor: &MonitorInfo,
    wm: &WorkspaceManager,
    window_index: &HashMap<usize, NativeWindowInfo>,
    filter_workspace: Option<WorkspaceId>,
    filter_app_id: Option<&str>,
    search_query: &str,
    dock_insets: (f32, f32, f32),
) -> ExposeLayout {
    let query = search_query.trim().to_lowercase();
    let mut items: Vec<(WorkspaceId, &NativeWindowInfo)> = Vec::new();

    // Cross-Space Search: when the user types a query, automatically search across ALL Spaces!
    let effective_ws_filter = if query.is_empty() {
        filter_workspace
    } else {
        None
    };
    let primary_active_ws = wm.monitor(monitor.handle).map(|m| m.active_workspace);

    // Multi-Monitor Exposé: include primary monitor's matching spaces AND secondary monitors'
    // active workspaces when viewing All, searching, or viewing primary's active workspace.
    for mon in wm.all_monitors() {
        let is_primary = mon.monitor_id == monitor.handle;
        for ws in &mon.workspaces {
            if is_primary {
                if let Some(only_ws) = effective_ws_filter {
                    if ws.id != only_ws {
                        continue;
                    }
                }
            } else {
                let show_secondary =
                    effective_ws_filter.is_none() || effective_ws_filter == primary_active_ws;
                if !show_secondary || ws.id != mon.active_workspace {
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

    if items.is_empty() {
        return ExposeLayout::default();
    }

    // Spatial sort: preserve natural top-to-bottom, left-to-right screen order
    items.sort_by_key(|(ws_id, info)| {
        (
            *ws_id,
            info.visible_frame.top / 180,
            info.visible_frame.left,
        )
    });

    let scale_dpi = monitor.scale_factor.max(1.0);
    let mon_w = monitor.logical_width();
    let mon_h = monitor.logical_height();

    // Natural logical dimensions for each window (with clean 16:10 fallback if minimized/tiny)
    let raw_entries: Vec<(WorkspaceId, &NativeWindowInfo, f32, f32)> = items
        .into_iter()
        .map(|(ws_id, info)| {
            let (nat_w, nat_h) = if info.is_minimized
                || info.visible_frame.width() < 120
                || info.visible_frame.height() < 90
            {
                (mon_w * 0.44, mon_w * 0.44 * 0.625)
            } else {
                let lw = (info.visible_frame.width() as f32 / scale_dpi).clamp(240.0, mon_w);
                let lh = (info.visible_frame.height() as f32 / scale_dpi).clamp(180.0, mon_h);
                (lw, lh)
            };
            (ws_id, info, nat_w, nat_h)
        })
        .collect();

    let count = raw_entries.len();
    let (pad_l, pad_r, pad_b) = dock_insets;
    let avail_w = (mon_w - pad_l - pad_r).max(320.0);
    let avail_h = (mon_h - MC_SPACES_SHELF_H - MC_STAGE_PAD_TOP - pad_b).max(200.0);

    // Evaluate balanced row candidates and choose the one that yields the largest clean preview scale
    let candidate_rows: Vec<usize> = match count {
        1 => vec![1],
        2 => vec![1],
        3 => vec![1, 2],
        4..=6 => vec![2],
        7..=12 => vec![2, 3],
        _ => vec![3, 4],
    };

    let mut best_scale = 0.0_f32;
    let mut best_groups: Vec<Vec<(WorkspaceId, &NativeWindowInfo, f32, f32)>> = Vec::new();

    for &num_rows in &candidate_rows {
        let base_per_row = count / num_rows;
        let remainder = count % num_rows;
        let mut grouped: Vec<Vec<(WorkspaceId, &NativeWindowInfo, f32, f32)>> =
            Vec::with_capacity(num_rows);
        let mut cursor = 0;
        for r in 0..num_rows {
            let take = base_per_row + if r < remainder { 1 } else { 0 };
            grouped.push(raw_entries[cursor..cursor + take].to_vec());
            cursor += take;
        }

        let mut scale: f32 = if count == 1 { 0.68 } else { 0.72 };
        let mut total_nat_h = 0.0_f32;

        for r in &grouped {
            let row_nat_w: f32 = r.iter().map(|(_, _, w, _)| *w).sum();
            let row_nat_h: f32 = r.iter().map(|(_, _, _, h)| *h).fold(0.0_f32, f32::max);
            let row_gaps = MC_EXPOSE_GAP * (r.len().saturating_sub(1)) as f32;
            if row_nat_w > 1.0 {
                let s_w = (avail_w - row_gaps).max(160.0) / row_nat_w;
                scale = scale.min(s_w);
            }
            total_nat_h += row_nat_h;
        }

        let v_gaps = MC_EXPOSE_GAP * (grouped.len().saturating_sub(1)) as f32;
        let headers_h = MC_CARD_HEADER_H * grouped.len() as f32;
        if total_nat_h > 1.0 {
            let s_h = (avail_h - v_gaps - headers_h).max(120.0) / total_nat_h;
            scale = scale.min(s_h);
        }
        scale = scale.clamp(0.14, 0.72);

        if scale > best_scale {
            best_scale = scale;
            best_groups = grouped;
        }
    }

    let uniform_scale = best_scale.clamp(0.14, 0.72);

    let rows = best_groups
        .into_iter()
        .map(|r| {
            r.into_iter()
                .map(|(ws_id, info, nat_w, nat_h)| {
                    let mut w = (nat_w * uniform_scale).round();
                    let mut h = (nat_h * uniform_scale).round();
                    // Keep compact floating notes comfortably legible & clickable
                    if w < 184.0 || h < 120.0 {
                        let boost = (184.0 / w.max(1.0)).max(120.0 / h.max(1.0)).min(2.0);
                        w = (w * boost).round().max(184.0);
                        h = (h * boost).round().max(120.0);
                    }
                    ExposeItem {
                        hwnd: info.hwnd,
                        workspace_id: ws_id,
                        app_id: info.app_id.clone(),
                        app_name: info.app_name.clone(),
                        title: info.title.clone(),
                        is_minimized: info.is_minimized,
                        width: w,
                        height: h,
                    }
                })
                .collect()
        })
        .collect();

    ExposeLayout { rows }
}

pub fn search_input_id() -> text_input::Id {
    text_input::Id::new("mc-search-input")
}

#[allow(clippy::too_many_arguments)]
pub fn view_mission_control<'a, M: Clone + 'a>(
    wm: &WorkspaceManager,
    monitor_handle: usize,
    mc: &MissionControlState,
    layout: &ExposeLayout,
    anim_progress: f32,
    show_card_actions: bool,
    dock_insets: (f32, f32, f32),
    snapshots: &'a HashMap<usize, image::Handle>,
    app_icons: &'a HashMap<String, image::Handle>,
    blurred_wallpaper: Option<&'a image::Handle>,
    space_wallpaper: Option<&'a image::Handle>,
    on_filter_ws: impl Fn(Option<WorkspaceId>) -> M + Copy + 'a,
    on_create_ws: M,
    on_remove_ws: impl Fn(WorkspaceId) -> M + Copy + 'a,
    on_search_change: impl Fn(String) -> M + 'a,
    on_search_submit: M,
    on_select_window: impl Fn(usize) -> M + Copy + 'a,
    on_move_window_to_ws: impl Fn(usize, WorkspaceId) -> M + Copy + 'a,
    on_close_window: impl Fn(usize) -> M + Copy + 'a,
    on_hover_window: impl Fn(Option<usize>) -> M + Copy + 'a,
    on_hover_space: impl Fn(Option<WorkspaceId>) -> M + Copy + 'a,
    on_dismiss: M,
) -> Element<'a, M> {
    // Authentic macOS ease-out cubic spatial zoom-out & shelf slide-in curve (190ms)
    let t = 1.0 - (1.0 - anim_progress.clamp(0.0, 1.0)).powi(3);
    let shelf_h = (MC_SPACES_SHELF_H * (0.65 + 0.35 * t)).round();
    let zoom_scale = 1.0 + (1.0 - t) * 0.12;
    let stage_gap = (MC_EXPOSE_GAP * (0.60 + 0.40 * t)).round();

    let mut ws_list: Vec<(WorkspaceId, String)> = Vec::new();

    // 1. Refined Top Frosted Spaces Strip (aligned thumbnails, horizontal scroll, visible `+` card)
    let mut spaces_strip = row![].spacing(16).align_y(Alignment::Center);

    // Aligned "All Spaces" tile (matches 75px thumbnail height + 12px bottom label baseline)
    let all_selected = mc.filter_workspace.is_none();
    let all_thumb = button(
        column![
            text("All")
                .size(14)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
            text("Windows")
                .size(10)
                .color(Color::from_rgba8(220, 230, 248, 0.78)),
        ]
        .spacing(2)
        .align_x(Alignment::Center),
    )
    .width(Length::Fixed(72.0))
    .height(Length::Fixed(75.0))
    .padding([8, 6])
    .style(space_thumb_style(all_selected))
    .on_press(on_filter_ws(None));

    spaces_strip = spaces_strip.push(
        column![
            all_thumb,
            text("All Spaces")
                .size(11)
                .font(if all_selected {
                    FONT_SEMIBOLD
                } else {
                    iced::font::Font::DEFAULT
                })
                .color(if all_selected {
                    Color::WHITE
                } else {
                    Color::from_rgba8(230, 236, 248, 0.80)
                }),
        ]
        .spacing(5)
        .align_x(Alignment::Center),
    );

    if let Some(mon) = wm.monitor(monitor_handle) {
        let can_remove_spaces = mon.workspaces.len() > 1;
        for ws in &mon.workspaces {
            ws_list.push((ws.id, ws.name.clone()));
            let is_selected = mc.filter_workspace == Some(ws.id);
            let is_hovered = mc.hovered_space == Some(ws.id);
            let win_count = ws.windows.len();
            let base_label = if ws.id == 1 {
                "Desktop".into()
            } else {
                format!("Desktop {}", ws.name)
            };
            let label = if win_count > 0 {
                format!("{base_label} ({win_count})")
            } else {
                base_label
            };
            // Gather up to 3 window snapshot handles for miniature Desktop preview
            let mini_snaps: Vec<&'a image::Handle> = ws
                .windows
                .iter()
                .filter_map(|h| snapshots.get(h))
                .take(3)
                .collect();

            let remove_msg = if can_remove_spaces && ws.id > 1 {
                Some(on_remove_ws(ws.id))
            } else {
                None
            };

            spaces_strip = spaces_strip.push(space_thumbnail_button(
                ws.id,
                label,
                ws.name.clone(),
                space_wallpaper,
                mini_snaps,
                is_selected,
                is_hovered,
                on_filter_ws(Some(ws.id)),
                remove_msg,
                on_hover_space,
            ));
        }
    }

    // Fully visible, aligned Add Desktop card (never clipped by the right screen edge!)
    let add_plus_circle = container(
        text("+")
            .size(18)
            .font(FONT_SEMIBOLD)
            .color(Color::WHITE),
    )
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(|_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.18))),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.34),
            width: 0.9,
            radius: 15.0.into(),
        },
        ..Default::default()
    });

    let add_tile_inner: Element<'a, M> = if let Some(wp) = space_wallpaper {
        stack![
            image(wp.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill),
            container(add_plus_circle)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
                .style(|_t: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba8(14, 18, 28, 0.42))),
                    ..Default::default()
                }),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        container(add_plus_circle)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
    };

    let add_space_tile = column![
        button(
            container(add_tile_inner)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(|_t: &Theme| container::Style {
                    border: Border {
                        radius: 6.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        )
        .width(Length::Fixed(72.0))
        .height(Length::Fixed(75.0))
        .padding(0)
        .style(macos_add_tile_style)
        .on_press(on_create_ws),
        text("Add Desktop")
            .size(11)
            .color(Color::from_rgba8(230, 236, 248, 0.78)),
    ]
    .spacing(5)
    .align_x(Alignment::Center);

    spaces_strip = spaces_strip.push(add_space_tile);

    // Horizontally scrollable Spaces strip (centers naturally when spaces fit; scrolls cleanly with 8+ Spaces)
    let scrollable_spaces = scrollable(
        container(spaces_strip)
            .padding([0, 24])
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
    )
    .direction(Direction::Horizontal(
        Scrollbar::new().width(4).scroller_width(4),
    ))
    .width(Length::Shrink);

    // Hidden-until-typed Spotlight search focus sink
    let hidden_or_active_search: Element<'a, M> =
        if mc.search_query.is_empty() && mc.filter_app.is_none() {
            text_input("", &mc.search_query)
                .id(search_input_id())
                .width(Length::Fixed(1.0))
                .size(1)
                .padding(0)
                .style(invisible_input_style)
                .on_input(on_search_change)
                .on_submit(on_search_submit)
                .into()
        } else {
            let placeholder = match &mc.filter_app {
                Some((_, app_name)) => format!("App Exposé · {app_name}"),
                None => "Search windows...".into(),
            };
            text_input(&placeholder, &mc.search_query)
                .id(search_input_id())
                .width(Length::Fixed(220.0))
                .size(12)
                .padding([5, 12])
                .style(active_spotlight_style)
                .on_input(on_search_change)
                .on_submit(on_search_submit)
                .into()
        };

    let top_shelf = container(
        row![
            Space::with_width(Length::Fixed(16.0)),
            hidden_or_active_search,
            Space::with_width(Length::Fill),
            scrollable_spaces,
            Space::with_width(Length::Fill),
            Space::with_width(Length::Fixed(16.0)),
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(shelf_h))
    .align_y(Alignment::Center)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            18.0 / 255.0,
            22.0 / 255.0,
            32.0 / 255.0,
            0.52 * t,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16 * t),
            width: 0.6,
            radius: 0.0.into(),
        },
        ..Default::default()
    });

    // 2. Proportional Exposé Floating Windows Stage (with macOS Zoom-Out animation)
    let stage_content: Element<'a, M> = if layout.is_empty() {
        container(
            column![
                text("No open windows in this Desktop")
                    .size(15)
                    .font(FONT_SEMIBOLD)
                    .color(Color::from_rgba8(245, 248, 255, 0.90)),
                text("Click another Desktop above or press Esc to return")
                    .size(12)
                    .color(Color::from_rgba8(215, 224, 240, 0.65)),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    } else {
        let mut rows_col = column![]
            .spacing(stage_gap)
            .align_x(Alignment::Center);

        let mut flat_idx = 0usize;
        for expose_row in &layout.rows {
            let mut r = row![].spacing(stage_gap).align_y(Alignment::Center);
            for item in expose_row {
                let is_kbd_selected = flat_idx == mc.selected_idx && layout.total_count() > 1;
                let is_hovered = mc.hovered_hwnd == Some(item.hwnd);
                let is_active_card = is_hovered || is_kbd_selected;
                flat_idx += 1;

                let card_visual: Element<'a, M> = if let Some(handle) = snapshots.get(&item.hwnd) {
                    container(
                        image(handle.clone())
                            .content_fit(ContentFit::Fill)
                            .width(Length::Fill)
                            .height(Length::Fill),
                    )
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .clip(true)
                    .style(|_t: &Theme| container::Style {
                        border: Border {
                            radius: 8.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    })
                    .into()
                } else {
                    // Refined Liquid Glass Fallback Card for minimized / inaccessible windows
                    let icon_el: Element<'a, M> = if let Some(ico) = app_icons.get(&item.app_id) {
                        container(
                            image(ico.clone())
                                .width(Length::Fixed(48.0))
                                .height(Length::Fixed(48.0)),
                        )
                        .padding(10)
                        .style(|_t: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(
                                255, 255, 255, 0.08,
                            ))),
                            border: Border {
                                color: Color::from_rgba8(255, 255, 255, 0.14),
                                width: 0.75,
                                radius: 16.0.into(),
                            },
                            ..Default::default()
                        })
                        .into()
                    } else {
                        Space::new(48.0, 48.0).into()
                    };

                    let short_title = if item.title.chars().count() > 30 {
                        let s: String = item.title.chars().take(29).collect();
                        format!("{s}…")
                    } else {
                        item.title.clone()
                    };
                    let status_note = if item.is_minimized {
                        "Minimized"
                    } else {
                        "Live preview unavailable"
                    };

                    let mut fb_col = column![
                        icon_el,
                        text(item.app_name.clone())
                            .size(13)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    ]
                    .spacing(6)
                    .align_x(Alignment::Center);

                    if !short_title.eq_ignore_ascii_case(&item.app_name) {
                        fb_col = fb_col.push(
                            text(short_title)
                                .size(11)
                                .color(Color::from_rgba8(225, 232, 246, 0.76)),
                        );
                    }
                    fb_col = fb_col.push(
                        container(
                            text(status_note)
                                .size(10)
                                .color(Color::from_rgba8(205, 218, 240, 0.74)),
                        )
                        .padding([2, 8])
                        .style(|_t: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(
                                255, 255, 255, 0.10,
                            ))),
                            border: Border {
                                color: Color::from_rgba8(255, 255, 255, 0.14),
                                width: 0.6,
                                radius: 8.0.into(),
                            },
                            ..Default::default()
                        }),
                    );

                    container(fb_col)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .padding(12)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center)
                        .clip(true)
                        .style(|_theme: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(
                                24, 29, 42, 0.84,
                            ))),
                            border: Border {
                                color: Color::from_rgba8(255, 255, 255, 0.12),
                                width: 0.6,
                                radius: 8.0.into(),
                            },
                            ..Default::default()
                        })
                        .into()
                };

                let anim_w = (item.width * zoom_scale).round();
                let anim_h = (item.height * zoom_scale).round();
                let window_btn = button(card_visual)
                    .width(Length::Fixed(anim_w))
                    .height(Length::Fixed(anim_h))
                    .padding(1)
                    .style(macos_expose_window_style(is_active_card))
                    .on_press(on_select_window(item.hwnd));

                let card_inner: Element<'a, M> = if show_card_actions {
                    let mut header_row = row![].spacing(6).align_y(Alignment::Center);
                    if let Some(ico) = app_icons.get(&item.app_id) {
                        header_row = header_row.push(
                            image(ico.clone())
                                .width(Length::Fixed(14.0))
                                .height(Length::Fixed(14.0)),
                        );
                    }

                    // Show secondary Space pills & Close button on hover/selection; show clean
                    // current-Space badge when resting so cards stay calm and uncluttered!
                    let show_full_controls = is_active_card;
                    let shown_ws_count = if ws_list.len() > 1 {
                        if show_full_controls {
                            ws_list.len().min(4)
                        } else {
                            1
                        }
                    } else {
                        0
                    };
                    let pills_w = shown_ws_count as f32 * 20.0;
                    let close_w = if show_full_controls { 24.0 } else { 0.0 };
                    let reserved_w = 14.0 + 20.0 + pills_w + close_w;
                    let avail_text_w = (anim_w - reserved_w).max(0.0);
                    let max_chars = (avail_text_w / 6.8).floor() as usize;
                    if max_chars >= 4 {
                        let short_name = if item.app_name.chars().count() > max_chars {
                            let s: String = item
                                .app_name
                                .chars()
                                .take(max_chars.saturating_sub(1))
                                .collect();
                            format!("{s}…")
                        } else {
                            item.app_name.clone()
                        };
                        header_row = header_row.push(
                            text(short_name)
                                .size(11)
                                .font(FONT_SEMIBOLD)
                                .color(Color::WHITE),
                        );
                    }
                    header_row = header_row.push(Space::with_width(Length::Fill));

                    if ws_list.len() > 1 {
                        if show_full_controls {
                            let mut sp_row = row![].spacing(3).align_y(Alignment::Center);
                            for (ws_id, ws_name) in ws_list.iter().take(4) {
                                let is_here = item.workspace_id == *ws_id;
                                sp_row = sp_row.push(
                                    button(
                                        text(ws_name.clone())
                                            .size(10)
                                            .font(FONT_SEMIBOLD)
                                            .color(Color::WHITE),
                                    )
                                    .padding([1, 5])
                                    .style(mc_mini_space_pill_style(is_here))
                                    .on_press(on_move_window_to_ws(item.hwnd, *ws_id)),
                                );
                            }
                            header_row = header_row.push(sp_row);
                        } else {
                            let cur_name = ws_list
                                .iter()
                                .find(|(id, _)| *id == item.workspace_id)
                                .map(|(_, n)| n.clone())
                                .unwrap_or_else(|| item.workspace_id.to_string());
                            header_row = header_row.push(
                                container(
                                    text(cur_name)
                                        .size(10)
                                        .font(FONT_SEMIBOLD)
                                        .color(Color::WHITE),
                                )
                                .padding([1, 5])
                                .style(|_t: &Theme| container::Style {
                                    background: Some(Background::Color(Color::from_rgba8(
                                        10, 132, 255, 0.78,
                                    ))),
                                    border: Border {
                                        radius: 4.0.into(),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }),
                            );
                        }
                    }

                    if show_full_controls {
                        let close_btn = button(
                            container(
                                text("×")
                                    .size(12)
                                    .line_height(1.0)
                                    .color(Color::WHITE),
                            )
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .align_x(Alignment::Center)
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fixed(18.0))
                        .height(Length::Fixed(18.0))
                        .padding(0)
                        .style(mc_close_pill_style)
                        .on_press(on_close_window(item.hwnd));
                        header_row = header_row.push(close_btn);
                    }

                    let header_bar = container(header_row)
                        .width(Length::Fixed(anim_w))
                        .height(Length::Fixed(24.0))
                        .padding([2, 8])
                        .align_y(Alignment::Center)
                        .clip(true)
                        .style(move |_t: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(
                                18,
                                22,
                                34,
                                if is_active_card { 0.84 } else { 0.64 },
                            ))),
                            border: Border {
                                color: Color::from_rgba8(
                                    255,
                                    255,
                                    255,
                                    if is_active_card { 0.24 } else { 0.14 },
                                ),
                                width: 0.65,
                                radius: 7.0.into(),
                            },
                            ..Default::default()
                        });

                    column![header_bar, window_btn]
                        .spacing(5)
                        .align_x(Alignment::Center)
                        .into()
                } else {
                    window_btn.into()
                };

                let hwnd = item.hwnd;
                let card_el = mouse_area(card_inner)
                    .on_enter(on_hover_window(Some(hwnd)))
                    .on_exit(on_hover_window(None));

                r = r.push(card_el);
            }
            rows_col = rows_col.push(r);
        }

        container(rows_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
    };

    let stage_dismiss_bg =
        mouse_area(Space::new(Length::Fill, Length::Fill)).on_press(on_dismiss);

    let (stage_pad_l, stage_pad_r, stage_pad_b) = dock_insets;
    let stage = stack![
        stage_dismiss_bg,
        container(stage_content)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: MC_STAGE_PAD_TOP,
                right: stage_pad_r,
                bottom: stage_pad_b,
                left: stage_pad_l,
            }),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let foreground = column![top_shelf, stage]
        .width(Length::Fill)
        .height(Length::Fill);

    if let Some(wp) = blurred_wallpaper {
        let dimming_scrim = container(Space::new(Length::Fill, Length::Fill)).style(
            move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    10.0 / 255.0,
                    14.0 / 255.0,
                    24.0 / 255.0,
                    0.28 * t,
                ))),
                ..Default::default()
            },
        );
        stack![
            image(wp.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill),
            dimming_scrim,
            foreground,
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        container(foreground)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(20, 26, 40, 1.0))),
                ..Default::default()
            })
            .into()
    }
}

#[allow(clippy::too_many_arguments)]
fn space_thumbnail_button<'a, M: Clone + 'a>(
    ws_id: WorkspaceId,
    label: String,
    fallback_badge: String,
    wallpaper: Option<&'a image::Handle>,
    mini_snaps: Vec<&'a image::Handle>,
    selected: bool,
    hovered: bool,
    on_press: M,
    on_remove: Option<M>,
    on_hover_space: impl Fn(Option<WorkspaceId>) -> M + Copy + 'a,
) -> Element<'a, M> {
    let base_bg: Element<'a, M> = if let Some(wp) = wallpaper {
        image(wp.clone())
            .content_fit(ContentFit::Cover)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        container(
            text(fallback_badge)
                .size(13)
                .color(Color::from_rgba8(240, 245, 255, 0.90)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
    };

    // Overlay miniature window previews inside the 16:9 Desktop thumbnail
    let thumb_inner: Element<'a, M> = if mini_snaps.is_empty() {
        base_bg
    } else {
        let mut mini_row = row![].spacing(4).align_y(Alignment::Center);
        let max_w = match mini_snaps.len() {
            1 => 84.0,
            2 => 54.0,
            _ => 38.0,
        };
        let max_h = match mini_snaps.len() {
            1 => 50.0,
            2 => 42.0,
            _ => 34.0,
        };
        for snap in mini_snaps {
            let mini_card = container(
                image((*snap).clone())
                    .content_fit(ContentFit::Cover)
                    .width(Length::Fixed(max_w))
                    .height(Length::Fixed(max_h)),
            )
            .clip(true)
            .style(|_theme: &Theme| container::Style {
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.45),
                    width: 0.5,
                    radius: 2.5.into(),
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 4.0,
                },
                ..Default::default()
            });
            mini_row = mini_row.push(mini_card);
        }

        stack![
            base_bg,
            container(mini_row)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(6)
                .align_x(Alignment::Center)
                .align_y(Alignment::Center)
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    let thumb_btn = button(
        container(thumb_inner)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(|_t: &Theme| container::Style {
                border: Border {
                    radius: 5.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
    )
    .width(Length::Fixed(134.0))
    .height(Length::Fixed(75.0))
    .padding(0)
    .style(space_thumb_style(selected))
    .on_press(on_press);

    let thumb_widget: Element<'a, M> = if let Some(rem_msg) = on_remove.filter(|_| hovered) {
        let rm_btn = button(
            container(
                text("×")
                    .size(12)
                    .line_height(1.0)
                    .color(Color::WHITE),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        .width(Length::Fixed(18.0))
        .height(Length::Fixed(18.0))
        .padding(0)
        .style(mc_close_pill_style)
        .on_press(rem_msg);
        stack![
            thumb_btn,
            container(rm_btn)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(4)
                .align_x(Alignment::End)
                .align_y(Alignment::Start)
        ]
        .width(Length::Fixed(134.0))
        .height(Length::Fixed(75.0))
        .into()
    } else {
        thumb_btn.into()
    };

    mouse_area(
        column![
            thumb_widget,
            text(label)
                .size(11)
                .font(if selected {
                    FONT_SEMIBOLD
                } else {
                    iced::font::Font::DEFAULT
                })
                .color(if selected {
                    Color::WHITE
                } else {
                    Color::from_rgba8(230, 236, 248, 0.80)
                }),
        ]
        .spacing(5)
        .align_x(Alignment::Center),
    )
    .on_enter(on_hover_space(Some(ws_id)))
    .on_exit(on_hover_space(None))
    .into()
}

fn mc_mini_space_pill_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            Color::from_rgb8(10, 132, 255)
        } else if hovered {
            Color::from_rgba8(255, 255, 255, 0.28)
        } else {
            Color::from_rgba8(255, 255, 255, 0.14)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn mc_close_pill_style(_t: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hovered {
            Color::from_rgb8(255, 69, 58)
        } else {
            Color::from_rgba8(255, 255, 255, 0.18)
        })),
        text_color: Color::WHITE,
        border: Border {
            radius: 9.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn space_thumb_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border_color = if selected {
            Color::from_rgb8(10, 132, 255)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.82)
        } else {
            Color::from_rgba8(255, 255, 255, 0.28)
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba8(28, 36, 54, 0.88))),
            text_color: Color::WHITE,
            border: Border {
                color: border_color,
                width: if selected { 2.5 } else { 1.0 },
                radius: 6.5.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
        }
    }
}

fn macos_expose_window_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let hovered = active || matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(Color::TRANSPARENT)),
            text_color: Color::WHITE,
            border: Border {
                color: if hovered {
                    Color::from_rgb8(10, 132, 255)
                } else {
                    Color::from_rgba8(255, 255, 255, 0.22)
                },
                width: if hovered { 2.4 } else { 0.85 },
                radius: 9.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if hovered { 0.56 } else { 0.40 }),
                offset: Vector::new(0.0, 10.0),
                blur_radius: if hovered { 30.0 } else { 20.0 },
            },
        }
    }
}

fn macos_add_tile_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(Color::from_rgba8(28, 36, 54, 0.84))),
        text_color: Color::WHITE,
        border: Border {
            color: if hovered {
                Color::from_rgba8(255, 255, 255, 0.82)
            } else {
                Color::from_rgba8(255, 255, 255, 0.28)
            },
            width: 1.0,
            radius: 6.5.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 10.0,
        },
    }
}

fn invisible_input_style(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: Color::TRANSPARENT,
        placeholder: Color::TRANSPARENT,
        value: Color::TRANSPARENT,
        selection: Color::TRANSPARENT,
    }
}

fn active_spotlight_style(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::from_rgba8(20, 24, 34, 0.86)),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.32),
            width: 1.0,
            radius: 14.0.into(),
        },
        icon: Color::WHITE,
        placeholder: Color::from_rgba8(220, 228, 240, 0.70),
        value: Color::WHITE,
        selection: Color::from_rgba8(10, 132, 255, 0.45),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use win32_platform::monitor::Rect;

    fn mock_monitor() -> MonitorInfo {
        MonitorInfo {
            handle: 1,
            device_name: "DISPLAY1".into(),
            bounds: Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_area: Rect {
                left: 0,
                top: 35,
                right: 1920,
                bottom: 994,
            },
            scale_factor: 1.25,
            is_primary: true,
        }
    }

    fn mock_win(hwnd: usize, w: i32, h: i32, x: i32, y: i32) -> NativeWindowInfo {
        NativeWindowInfo {
            hwnd,
            pid: 1000 + hwnd as u32,
            app_id: format!("app_{hwnd}"),
            app_name: format!("App {hwnd}"),
            exe_path: None,
            title: format!("Window {hwnd}"),
            class_name: "TestWnd".into(),
            monitor_handle: 1,
            visible_frame: Rect {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            is_minimized: false,
            is_cloaked: false,
        }
    }

    #[test]
    fn proportional_expose_fits_stage_and_preserves_relative_size() {
        let mon = mock_monitor();
        let mut wm = WorkspaceManager::new();
        wm.register_monitor(1);
        let mut idx = HashMap::new();
        // 3 large windows + 1 compact Sticky Notes window
        for (hwnd, w, h, x, y) in [
            (10, 1920, 960, 0, 35),
            (20, 1400, 900, 100, 40),
            (30, 1600, 920, 200, 40),
            (40, 420, 420, 1300, 120),
        ] {
            idx.insert(hwnd, mock_win(hwnd, w, h, x, y));
            wm.register_window(1, hwnd);
        }

        let insets = (MC_STAGE_PAD_X, MC_STAGE_PAD_X, MC_STAGE_PAD_BOTTOM);
        let layout = compute_expose_layout(&mon, &wm, &idx, Some(1), None, "", insets);
        assert_eq!(layout.rows.len(), 2);

        let avail_w = mon.logical_width() - MC_STAGE_PAD_X * 2.0;
        let avail_h =
            mon.logical_height() - MC_SPACES_SHELF_H - MC_STAGE_PAD_TOP - MC_STAGE_PAD_BOTTOM;
        let mut total_h = 0.0_f32;
        for row in &layout.rows {
            let row_w: f32 = row.iter().map(|i| i.width).sum::<f32>()
                + MC_EXPOSE_GAP * (row.len().saturating_sub(1)) as f32;
            assert!(row_w <= avail_w + 4.0, "row_w {row_w} exceeded {avail_w}");
            total_h += row.iter().map(|i| i.height).fold(0.0_f32, f32::max) + MC_CARD_HEADER_H;
        }
        total_h += MC_EXPOSE_GAP * (layout.rows.len().saturating_sub(1)) as f32;
        assert!(
            total_h <= avail_h + 4.0,
            "total_h {total_h} exceeded {avail_h}"
        );

        let big = layout.rows.iter().flatten().find(|i| i.hwnd == 10).unwrap();
        let note = layout.rows.iter().flatten().find(|i| i.hwnd == 40).unwrap();
        assert!(
            big.width > note.width * 2.0,
            "IDE should stay much wider than Sticky Notes"
        );
    }

    #[test]
    fn expose_handles_one_to_eight_windows_including_minimized() {
        let mon = mock_monitor();
        let insets = (MC_STAGE_PAD_X, MC_STAGE_PAD_X, MC_STAGE_PAD_BOTTOM);
        for count in [1usize, 2, 3, 5, 8] {
            let mut wm = WorkspaceManager::new();
            wm.register_monitor(1);
            let mut idx = HashMap::new();
            for i in 1..=count {
                let mut w = mock_win(i, 1280, 760, (i as i32) * 40, 40);
                if i == count && count > 2 {
                    w.is_minimized = true;
                }
                idx.insert(i, w);
                wm.register_window(1, i);
            }
            let layout = compute_expose_layout(&mon, &wm, &idx, Some(1), None, "", insets);
            assert_eq!(layout.total_count(), count);
            let avail_w = mon.logical_width() - MC_STAGE_PAD_X * 2.0;
            for row in &layout.rows {
                let row_w: f32 = row.iter().map(|i| i.width).sum::<f32>()
                    + MC_EXPOSE_GAP * (row.len().saturating_sub(1)) as f32;
                assert!(
                    row_w <= avail_w + 4.0,
                    "count={count}: row_w={row_w} > avail_w={avail_w}"
                );
            }
        }
    }

    #[test]
    fn expose_respects_right_dock_insets() {
        let mon = mock_monitor();
        let mut wm = WorkspaceManager::new();
        wm.register_monitor(1);
        let mut idx = HashMap::new();
        for (hwnd, w, h, x, y) in [(1, 1600, 900, 0, 28), (2, 1600, 900, 100, 40)] {
            idx.insert(hwnd, mock_win(hwnd, w, h, x, y));
            wm.register_window(1, hwnd);
        }

        let right_dock_insets = (56.0, 110.0, 34.0);
        let layout = compute_expose_layout(&mon, &wm, &idx, Some(1), None, "", right_dock_insets);
        let avail_w = mon.logical_width() - right_dock_insets.0 - right_dock_insets.1;
        let row_w: f32 = layout.rows[0].iter().map(|i| i.width).sum::<f32>()
            + MC_EXPOSE_GAP * (layout.rows[0].len().saturating_sub(1)) as f32;
        assert!(
            row_w <= avail_w + 4.0,
            "Right Dock inset violated: row_w={row_w} > avail_w={avail_w}"
        );
    }

    #[test]
    fn search_query_searches_across_all_workspaces() {
        let mon = mock_monitor();
        let mut wm = WorkspaceManager::new();
        wm.register_monitor(1);
        let mut idx = HashMap::new();
        idx.insert(1, mock_win(1, 1200, 800, 0, 28));
        wm.register_window(1, 1);
        wm.switch_workspace(1, 2);
        let mut w2 = mock_win(2, 1200, 800, 0, 28);
        w2.title = "Spotify Player".into();
        idx.insert(2, w2);
        wm.register_window(1, 2);
        wm.switch_workspace(1, 1);

        // Even while filtered to WS 1, typing "spotify" finds Window 2 on WS 2!
        let layout = compute_expose_layout(
            &mon,
            &wm,
            &idx,
            Some(1),
            None,
            "spotify",
            (56.0, 56.0, 96.0),
        );
        assert_eq!(layout.first_hwnd(), Some(2));
    }

    #[test]
    fn expose_includes_secondary_monitor_windows() {
        let mon = mock_monitor(); // handle = 1
        let mut wm = WorkspaceManager::new();
        wm.register_monitor(1);
        wm.register_monitor(2);
        let mut idx = HashMap::new();
        idx.insert(10, mock_win(10, 1200, 800, 0, 28));
        wm.sync_window_monitor(1, 10);

        let mut w_sec = mock_win(20, 1200, 800, 1920, 28);
        w_sec.monitor_handle = 2;
        idx.insert(20, w_sec);
        wm.sync_window_monitor(2, 20);

        let layout = compute_expose_layout(&mon, &wm, &idx, Some(1), None, "", (56.0, 56.0, 96.0));
        let hwnds: Vec<usize> = layout.rows.iter().flatten().map(|i| i.hwnd).collect();
        assert!(hwnds.contains(&10));
        assert!(hwnds.contains(&20));
    }
}
