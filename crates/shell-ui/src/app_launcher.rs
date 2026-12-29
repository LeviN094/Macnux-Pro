//! Full-screen All Applications Launcher (Ubuntu `Win + A` / macOS Launchpad):
//! - Reuses our pre-warmed full-screen GPU window (0ms open, 0 flicker)
//! - Centered Spotlight Search Pill (type-to-filter, Enter launches top match, Esc closes)
//! - Crisp 6-column centered icon grid covering all Win32 & Microsoft Store/UWP apps
//! - Smooth 60/120fps entrance scale transition

use iced::font::{Font, Weight};
use iced::widget::{
    button, column, container, image, mouse_area, row, scrollable, stack, text, text_input, Space,
};
use iced::{Alignment, Background, Border, Color, ContentFit, Element, Length, Shadow, Theme, Vector};
use wm_core::settings::PinnedApp;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LauncherTab {
    #[default]
    Apps,
    QuickActions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickActionId {
    OpenSettings,
    TaskManager,
    ToggleTiling,
    ToggleWinTaskbar,
    OpenDownloads,
    OpenRecycleBin,
    LockScreen,
    Sleep,
}

const QUICK_ACTIONS: &[(QuickActionId, &str, &str)] = &[
    (QuickActionId::OpenSettings, "Macnux Pro Settings", "Customize Dock, Top Bar & Hot Corners (Alt+,)"),
    (QuickActionId::TaskManager, "Task Manager", "Monitor CPU, Memory & running Windows processes"),
    (QuickActionId::ToggleTiling, "Toggle Auto-Tiling", "Switch active Desktop between Floating & COSMIC Tile (Alt+T)"),
    (QuickActionId::ToggleWinTaskbar, "Toggle Windows Taskbar", "Hide or restore the native Windows taskbar"),
    (QuickActionId::OpenDownloads, "Open Downloads Folder", "Browse recent downloads in File Explorer"),
    (QuickActionId::OpenRecycleBin, "Open Recycle Bin", "Inspect or empty deleted files"),
    (QuickActionId::LockScreen, "Lock Screen", "Immediately lock Windows session"),
    (QuickActionId::Sleep, "Sleep PC", "Put Windows into low-power sleep mode"),
];

#[derive(Debug, Clone)]
pub struct LauncherApp {
    pub name: String,
    pub launch_id: String,
    pub icon: Option<image::Handle>,
}

pub fn launcher_search_id() -> text_input::Id {
    text_input::Id::new("launcher-search-input")
}

pub fn filter_launcher_apps<'a>(apps: &'a [LauncherApp], query: &str) -> Vec<&'a LauncherApp> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        apps.iter().collect()
    } else {
        apps.iter()
            .filter(|a| a.name.to_lowercase().contains(&q))
            .collect()
    }
}

pub fn first_matching_quick_action(query: &str) -> Option<QuickActionId> {
    let q = query.trim().to_lowercase();
    QUICK_ACTIONS
        .iter()
        .find(|(_, title, desc)| {
            q.is_empty()
                || title.to_lowercase().contains(&q)
                || desc.to_lowercase().contains(&q)
        })
        .map(|(id, _, _)| *id)
}

#[allow(clippy::too_many_arguments)]
pub fn view_app_launcher<'a, M: Clone + 'a>(
    apps: &'a [LauncherApp],
    pinned_apps: &'a [PinnedApp],
    loading: bool,
    query: &'a str,
    active_tab: LauncherTab,
    anim_progress: f32,
    dock_insets: (f32, f32, f32),
    blurred_wallpaper: Option<&'a image::Handle>,
    on_search_change: impl Fn(String) -> M + 'a,
    on_search_submit: M,
    on_select_tab: impl Fn(LauncherTab) -> M + Copy + 'a,
    on_refresh_apps: M,
    on_launch_app: impl Fn(String) -> M + Copy + 'a,
    on_pin_app: impl Fn(String, String) -> M + Copy + 'a,
    on_run_action: impl Fn(QuickActionId) -> M + Copy + 'a,
    on_dismiss: M,
) -> Element<'a, M> {
    let t = 1.0 - (1.0 - anim_progress.clamp(0.0, 1.0)).powi(3);
    let top_pad = 32.0 + (1.0 - t) * 24.0;
    let icon_sz = (56.0 * (0.90 + 0.10 * t)).round();
    let tile_w = 132.0;
    let tile_h = 108.0;

    let search_box = container(
        text_input(
            if active_tab == LauncherTab::Apps {
                "Search applications... (Enter to launch, Right-click to Pin)"
            } else {
                "Search quick actions... (Esc to close)"
            },
            query,
        )
        .id(launcher_search_id())
        .width(Length::Fixed(460.0))
        .size(14)
        .padding([10, 16])
        .style(launcher_search_style)
        .on_input(on_search_change)
        .on_submit(on_search_submit),
    )
    .width(Length::Fill)
    .align_x(Alignment::Center);

    let tab_btn = |label: &'static str, tab: LauncherTab| {
        let active = active_tab == tab;
        button(
            text(label)
                .size(12)
                .font(if active { FONT_SEMIBOLD } else { Font::DEFAULT })
                .color(Color::WHITE),
        )
        .padding([5, 16])
        .style(launcher_tab_style(active))
        .on_press(on_select_tab(tab))
    };

    let tabs_bar = container(
        row![
            container(
                row![
                    tab_btn("Applications", LauncherTab::Apps),
                    tab_btn("Quick Actions", LauncherTab::QuickActions),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding(3)
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(20, 26, 40, 0.72))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.18),
                    width: 0.8,
                    radius: 14.0.into(),
                },
                ..Default::default()
            }),
            button(
                text(if loading { "Scanning..." } else { "Refresh" })
                    .size(11)
                    .color(Color::from_rgba8(225, 236, 255, 0.90)),
            )
            .padding([6, 12])
            .style(launcher_tab_style(false))
            .on_press(on_refresh_apps),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .align_x(Alignment::Center);

    let (pad_l, pad_r, pad_b) = dock_insets;
    let body: Element<'a, M> = if active_tab == LauncherTab::QuickActions {
        let q = query.trim().to_lowercase();
        let matched: Vec<_> = QUICK_ACTIONS
            .iter()
            .filter(|(_, title, desc)| {
                q.is_empty()
                    || title.to_lowercase().contains(&q)
                    || desc.to_lowercase().contains(&q)
            })
            .collect();
        let mut grid = column![].spacing(12).align_x(Alignment::Center);
        for chunk in matched.chunks(2) {
            let mut r = row![].spacing(14).align_y(Alignment::Center);
            for (id, title, desc) in chunk {
                let card = button(
                    column![
                        text(*title).size(14).font(FONT_SEMIBOLD).color(Color::WHITE),
                        text(*desc)
                            .size(11)
                            .color(Color::from_rgba8(210, 222, 242, 0.75)),
                    ]
                    .spacing(4),
                )
                .width(Length::Fixed(320.0))
                .padding([14, 16])
                .style(launcher_action_card_style)
                .on_press(on_run_action(*id));
                r = r.push(card);
            }
            grid = grid.push(r);
        }
        container(grid)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(iced::Padding {
                top: 12.0,
                right: pad_r.max(48.0),
                bottom: pad_b.max(36.0),
                left: pad_l.max(48.0),
            })
            .align_x(Alignment::Center)
            .into()
    } else {
        let filtered = filter_launcher_apps(apps, query);
        if loading && apps.is_empty() {
            container(
                text("Loading installed applications...")
                    .size(15)
                    .color(Color::from_rgba8(255, 255, 255, 0.85)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
        } else if filtered.is_empty() {
            container(
                text("No matching applications")
                    .size(15)
                    .color(Color::from_rgba8(255, 255, 255, 0.80)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into()
        } else {
            const COLS: usize = 7;
            let mut grid = column![].spacing(18).align_x(Alignment::Start);
            for chunk in filtered.chunks(COLS) {
                let mut r = row![].spacing(18).align_y(Alignment::Start);
                for app in chunk {
                    let icon_el: Element<'a, M> = if let Some(ref handle) = app.icon {
                        image(handle.clone())
                            .content_fit(ContentFit::Contain)
                            .width(Length::Fixed(icon_sz))
                            .height(Length::Fixed(icon_sz))
                            .into()
                    } else {
                        let mono: String = app.name.chars().take(2).collect();
                        container(
                            text(mono)
                                .size(18)
                                .font(FONT_SEMIBOLD)
                                .color(Color::WHITE),
                        )
                        .width(Length::Fixed(icon_sz))
                        .height(Length::Fixed(icon_sz))
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center)
                        .style(|_theme: &Theme| container::Style {
                            background: Some(Background::Color(Color::from_rgba8(64, 78, 108, 0.90))),
                            border: Border {
                                radius: 14.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        })
                        .into()
                    };

                    let label = if app.name.chars().count() > 14 {
                        let s: String = app.name.chars().take(13).collect();
                        format!("{s}…")
                    } else {
                        app.name.clone()
                    };

                    let is_pinned = pinned_apps
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(&app.name));
                    let label_inner: Element<'a, M> = if is_pinned {
                        let pin_dot = container(Space::new(5.0, 5.0)).style(|_t: &Theme| {
                            container::Style {
                                background: Some(Background::Color(Color::from_rgb8(10, 132, 255))),
                                border: Border {
                                    radius: 2.5.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            }
                        });
                        row![pin_dot, text(label).size(12).color(Color::WHITE)]
                            .spacing(4)
                            .align_y(Alignment::Center)
                            .into()
                    } else {
                        text(label).size(12).color(Color::WHITE).into()
                    };
                    // Fixed 18px single-line label box guarantees every icon aligns on the exact same row baseline!
                    let label_row = container(label_inner)
                        .width(Length::Fill)
                        .height(Length::Fixed(18.0))
                        .clip(true)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center);

                    let tile_btn = button(
                        container(
                            column![icon_el, label_row]
                                .spacing(8)
                                .align_x(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_x(Alignment::Center)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fixed(tile_w))
                    .height(Length::Fixed(tile_h))
                    .padding([10, 6])
                    .style(launcher_tile_style)
                    .on_press(on_launch_app(app.launch_id.clone()));

                    let tile = mouse_area(tile_btn)
                        .on_right_press(on_pin_app(app.name.clone(), app.launch_id.clone()));

                    r = r.push(tile);
                }
                // Pad incomplete last row with invisible placeholders so columns always align left-to-right!
                for _ in chunk.len()..COLS {
                    r = r.push(Space::new(tile_w, tile_h));
                }
                grid = grid.push(r);
            }

            scrollable(
                container(grid)
                    .width(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(iced::Padding {
                        top: 10.0,
                        right: pad_r.max(48.0),
                        bottom: pad_b.max(36.0), // Clears active Dock edge (Bottom / Left / Right)
                        left: pad_l.max(48.0),
                    }),
            )
            .height(Length::Fill)
            .into()
        }
    };

    let dismiss_bg = mouse_area(Space::new(Length::Fill, Length::Fill))
        .on_press(on_dismiss);

    let foreground = container(
        stack![
            dismiss_bg,
            column![
                Space::with_height(Length::Fixed(top_pad)),
                search_box,
                Space::with_height(Length::Fixed(10.0)),
                tabs_bar,
                Space::with_height(Length::Fixed(16.0)),
                body,
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            12.0 / 255.0,
            16.0 / 255.0,
            26.0 / 255.0,
            0.34 * t,
        ))),
        ..Default::default()
    });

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
                background: Some(Background::Color(Color::from_rgba8(20, 26, 42, 1.0))),
                ..Default::default()
            })
            .into()
    }
}

fn launcher_search_style(_theme: &Theme, _status: text_input::Status) -> text_input::Style {
    text_input::Style {
        background: Background::Color(Color::from_rgba8(24, 30, 44, 0.78)),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.32),
            width: 1.0,
            radius: 18.0.into(),
        },
        icon: Color::WHITE,
        placeholder: Color::from_rgba8(215, 224, 240, 0.65),
        value: Color::WHITE,
        selection: Color::from_rgba8(10, 132, 255, 0.45),
    }
}

fn launcher_tile_style(_theme: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hovered {
            Color::from_rgba8(255, 255, 255, 0.16)
        } else {
            Color::TRANSPARENT
        })),
        text_color: Color::WHITE,
        border: Border {
            color: if hovered {
                Color::from_rgba8(255, 255, 255, 0.30)
            } else {
                Color::TRANSPARENT
            },
            width: if hovered { 1.0 } else { 0.0 },
            radius: 16.0.into(),
        },
        shadow: if hovered {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 14.0,
            }
        } else {
            Shadow::default()
        },
    }
}

fn launcher_tab_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_t, status| {
        let hovered = matches!(status, button::Status::Hovered);
        let bg = if active {
            Color::from_rgb8(10, 132, 255)
        } else if hovered {
            Color::from_rgba8(255, 255, 255, 0.14)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: 11.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn launcher_action_card_style(_t: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered);
    button::Style {
        background: Some(Background::Color(if hovered {
            Color::from_rgba8(255, 255, 255, 0.20)
        } else {
            Color::from_rgba8(24, 30, 46, 0.72)
        })),
        text_color: Color::WHITE,
        border: Border {
            color: if hovered {
                Color::from_rgb8(10, 132, 255)
            } else {
                Color::from_rgba8(255, 255, 255, 0.18)
            },
            width: 1.0,
            radius: 14.0.into(),
        },
        ..Default::default()
    }
}
