//! Authentic macOS Tahoe / BoringNotch Dynamic Island (60/120fps Apple Damped Spring Physics):
//! - Dynamically scales its Compact Pill height & typography to fit 100% flush inside ANY Top Bar
//!   height (`24px..=40px`) without ever overflowing!
//! - Fixed transparent GPU canvas (`372 × 132` logical -> 0 DX12 SwapChain recreations!)
//! - Two rich modes:
//!   1. **Now Playing Media Mode** (Spotify, YouTube, Chrome, VLC): Album Art + Title + Equalizer
//!      -> Hover expands to full Media Controls (`Prev`, `Play/Pause`, `Next`).
//!   2. **Ambient macOS Live Notch Mode** (when no media is playing): Sleek compact `CPU · RAM`
//!      live telemetry pill -> Hover expands to Quick System Dashboard (live CPU/RAM bars +
//!      1-click `Mission Control` / `All Apps` / `Settings`).

use iced::font::{Font, Weight};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path};
use iced::widget::{
    button, canvas as canvas_widget, column, container, image, mouse_area, row, text, Space,
};
use iced::{Alignment, Background, Border, Color, ContentFit, Element, Length, Point, Rectangle, Theme};

pub const ISLAND_CANVAS_W: f32 = 372.0;
pub const ISLAND_CANVAS_H: f32 = 132.0;

pub const ISLAND_COMPACT_MEDIA_W: f32 = 220.0;
pub const ISLAND_COMPACT_AMBIENT_W: f32 = 176.0;
pub const ISLAND_EXPANDED_W: f32 = 348.0;
pub const ISLAND_EXPANDED_H: f32 = 118.0;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Real underdamped Apple spring integrator (`0.0` = compact pill, `1.0` = expanded island).
#[derive(Debug, Clone, Copy)]
pub struct IslandSpring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Default for IslandSpring {
    fn default() -> Self {
        Self {
            value: 0.0,
            velocity: 0.0,
            target: 0.0,
        }
    }
}

impl IslandSpring {
    pub fn set_target(&mut self, expanded: bool) {
        self.target = if expanded { 1.0 } else { 0.0 };
    }

    pub fn is_animating(&self) -> bool {
        (self.target - self.value).abs() > 0.002 || self.velocity.abs() > 0.002
    }

    /// Advances the asymmetric Apple damped harmonic oscillator by `dt` seconds:
    /// - Expanding (`target > 0.5`): silky underdamped spring with gentle organic bounce (~3% overshoot).
    /// - Collapsing (`target <= 0.5`): critically damped spring that snaps shut cleanly with zero wobble.
    pub fn step(&mut self, dt_secs: f32) {
        let dt = dt_secs.clamp(0.001, 0.032);
        let (stiffness, damping) = if self.target > 0.5 {
            (285.0_f32, 23.5_f32)
        } else {
            (360.0_f32, 38.0_f32)
        };
        let force = stiffness * (self.target - self.value) - damping * self.velocity;
        self.velocity += force * dt;
        self.value += self.velocity * dt;

        if !self.is_animating() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }

    /// Computes the current animated pill `(width, height, radius)` in logical pixels,
    /// using Apple Dynamic Island's organic width-lead curve (width widens slightly ahead of height)
    /// while adapting `compact_h` strictly to the user's Top Bar height (`20..=34px`).
    pub fn current_pill_size(&self, compact_w: f32, compact_h: f32) -> (f32, f32, f32) {
        let base = self.value.clamp(0.0, 1.0);
        let overshoot = (self.value - base).clamp(-0.02, 0.05);
        // Width leads slightly on expansion & trails slightly on collapse for authentic liquid feel
        let w_t = (base.powf(0.80) + overshoot * 0.9).clamp(-0.02, 1.045);
        let h_t = (base.powf(1.12) + overshoot * 1.0).clamp(-0.02, 1.045);
        let w = (compact_w + (ISLAND_EXPANDED_W - compact_w) * w_t)
            .clamp(compact_w * 0.96, ISLAND_CANVAS_W);
        let h = (compact_h + (ISLAND_EXPANDED_H - compact_h) * h_t)
            .clamp(compact_h * 0.96, ISLAND_CANVAS_H);
        let compact_r = (compact_h / 2.0).clamp(9.0, 16.0);
        let r = (compact_r + (24.0 - compact_r) * base).clamp(9.0, 26.0);
        (w, h, r)
    }
}

#[derive(Debug, Clone)]
pub struct IslandHudToast {
    pub label: String,
    pub accent: Color,
}

#[derive(Debug, Clone, Default)]
pub struct IslandMediaView {
    pub has_session: bool,
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub album_art: Option<image::Handle>,
}

#[derive(Debug, Clone, Copy)]
pub struct IslandAmbientStats<'a> {
    pub cpu_pct: u8,
    pub ram_pct: u8,
    pub workspace_id: u32,
    pub date_label: &'a str,
}

#[allow(clippy::too_many_arguments)]
pub fn view_dynamic_island<'a, M: Clone + 'a>(
    spring: IslandSpring,
    compact_w: f32,
    compact_h: f32,
    media: &'a IslandMediaView,
    ambient: IslandAmbientStats<'a>,
    toast: Option<&'a IslandHudToast>,
    eq_phase: u8,
    on_enter: M,
    on_exit: M,
    on_prev: M,
    on_toggle_play: M,
    on_next: M,
    on_open_mc: M,
    on_open_apps: M,
    on_open_settings: M,
) -> Element<'a, M> {
    let (pill_w, pill_h, radius) = spring.current_pill_size(compact_w, compact_h);
    let show_expanded_body = spring.value > 0.38;
    let content_alpha = if show_expanded_body {
        ((spring.value - 0.38) / 0.52).clamp(0.0, 1.0)
    } else {
        (1.0 - spring.value / 0.36).clamp(0.0, 1.0)
    };

    let inner: Element<'a, M> = if show_expanded_body {
        if media.has_session {
            view_expanded_media(media, content_alpha, on_prev, on_toggle_play, on_next)
        } else {
            view_expanded_ambient(
                ambient,
                content_alpha,
                on_open_mc,
                on_open_apps,
                on_open_settings,
            )
        }
    } else if let Some(hud) = toast {
        view_toast_pill(hud, compact_h, content_alpha)
    } else if media.has_session {
        view_compact_media_pill(media, compact_h, eq_phase, content_alpha)
    } else {
        view_compact_ambient_pill(ambient, compact_h, content_alpha)
    };

    let pill = mouse_area(
        container(inner)
            .width(Length::Fixed(pill_w))
            .height(Length::Fixed(pill_h))
            .clip(true)
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(8, 10, 16, 0.97))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.14),
                    width: 0.75,
                    radius: radius.into(),
                },
                ..Default::default()
            }),
    )
    .on_enter(on_enter)
    .on_exit(on_exit);

    // Center the animated pill horizontally at the top of the fixed transparent canvas
    container(pill)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Start)
        .into()
}

fn compact_font_size(compact_h: f32) -> f32 {
    if compact_h <= 22.0 {
        10.0
    } else if compact_h <= 26.0 {
        11.0
    } else {
        12.0
    }
}

fn view_toast_pill<'a, M: 'a>(toast: &'a IslandHudToast, compact_h: f32, alpha: f32) -> Element<'a, M> {
    let dot_sz = (compact_h * 0.30).clamp(6.0, 8.5);
    let accent = Color {
        a: toast.accent.a * alpha,
        ..toast.accent
    };
    let dot = container(Space::new(dot_sz, dot_sz)).style(move |_t: &Theme| container::Style {
        background: Some(Background::Color(accent)),
        border: Border {
            radius: (dot_sz / 2.0).into(),
            ..Default::default()
        },
        ..Default::default()
    });
    container(
        row![
            dot,
            text(toast.label.clone())
                .size(compact_font_size(compact_h))
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba(1.0, 1.0, 1.0, alpha)),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .padding([0, 10])
    .into()
}

fn view_compact_ambient_pill<'a, M: 'a>(
    ambient: IslandAmbientStats<'a>,
    compact_h: f32,
    alpha: f32,
) -> Element<'a, M> {
    let dot_sz = (compact_h * 0.28).clamp(5.5, 8.0);
    let fs = compact_font_size(compact_h);
    let cpu_color = if ambient.cpu_pct >= 80 {
        Color::from_rgba(1.0, 69.0 / 255.0, 58.0 / 255.0, alpha)
    } else if ambient.cpu_pct >= 50 {
        Color::from_rgba(1.0, 159.0 / 255.0, 10.0 / 255.0, alpha)
    } else {
        Color::from_rgba(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0, alpha)
    };
    let dot = container(Space::new(dot_sz, dot_sz)).style(move |_t: &Theme| container::Style {
        background: Some(Background::Color(cpu_color)),
        border: Border {
            radius: (dot_sz / 2.0).into(),
            ..Default::default()
        },
        ..Default::default()
    });

    container(
        row![
            dot,
            text(format!("CPU {}%", ambient.cpu_pct))
                .size(fs)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba(0.95, 0.97, 1.0, 0.92 * alpha)),
            text("·")
                .size(fs)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.40 * alpha)),
            text(format!("RAM {}%", ambient.ram_pct))
                .size(fs)
                .color(Color::from_rgba(0.82, 0.87, 0.96, 0.84 * alpha)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .padding([0, 10])
    .into()
}

fn view_compact_media_pill<'a, M: 'a>(
    media: &'a IslandMediaView,
    compact_h: f32,
    eq_phase: u8,
    alpha: f32,
) -> Element<'a, M> {
    let art_sz = (compact_h - 6.0).clamp(13.0, 22.0);
    let left_art: Element<'a, M> = if let Some(ref handle) = media.album_art {
        container(
            image(handle.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fixed(art_sz))
                .height(Length::Fixed(art_sz)),
        )
        .style(|_t: &Theme| container::Style {
            border: Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
    } else {
        let dot_sz = (compact_h * 0.30).clamp(6.0, 9.0);
        container(Space::new(dot_sz, dot_sz))
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(if media.is_playing {
                    Color::from_rgba(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0, alpha)
                } else {
                    Color::from_rgba(10.0 / 255.0, 132.0 / 255.0, 1.0, alpha)
                })),
                border: Border {
                    radius: (dot_sz / 2.0).into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    };

    let short_title = truncate_str(&media.title, 20);
    let eq = equalizer_bars(media.is_playing, compact_h, eq_phase, alpha);

    container(
        row![
            left_art,
            Space::with_width(Length::Fixed(7.0)),
            text(short_title)
                .size(compact_font_size(compact_h))
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba(0.96, 0.97, 1.0, 0.94 * alpha)),
            Space::with_width(Length::Fill),
            eq,
        ]
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding([0, 9])
    .align_y(Alignment::Center)
    .into()
}

fn view_expanded_ambient<'a, M: Clone + 'a>(
    ambient: IslandAmbientStats<'a>,
    alpha: f32,
    on_open_mc: M,
    on_open_apps: M,
    on_open_settings: M,
) -> Element<'a, M> {
    let meter = |label: &'static str, pct: u8, fill: Color| {
        let bar_w = ((pct as f32 / 100.0) * 110.0).clamp(4.0, 110.0);
        let fill_c = Color {
            a: fill.a * alpha,
            ..fill
        };
        row![
            text(label)
                .size(11)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba(0.84, 0.89, 0.98, 0.85 * alpha))
                .width(Length::Fixed(34.0)),
            container(
                container(Space::new(bar_w, 6.0)).style(move |_t: &Theme| container::Style {
                    background: Some(Background::Color(fill_c)),
                    border: Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            )
            .width(Length::Fixed(110.0))
            .height(Length::Fixed(6.0))
            .style(move |_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12 * alpha))),
                border: Border {
                    radius: 3.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            text(format!("{pct}%"))
                .size(11)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.92 * alpha)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
    };

    let header = row![
        text(format!("Desktop {}", ambient.workspace_id))
            .size(12)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba(1.0, 1.0, 1.0, alpha)),
        Space::with_width(Length::Fill),
        text(ambient.date_label)
            .size(11)
            .color(Color::from_rgba(0.76, 0.82, 0.92, 0.72 * alpha)),
    ]
    .align_y(Alignment::Center);

    let actions = row![
        transport_btn("Mission Control", true, alpha, on_open_mc),
        transport_btn("All Apps", false, alpha, on_open_apps),
        transport_btn("Settings", false, alpha, on_open_settings),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    container(
        column![
            header,
            meter("CPU", ambient.cpu_pct, Color::from_rgb8(48, 209, 88)),
            meter("RAM", ambient.ram_pct, Color::from_rgb8(10, 132, 255)),
            Space::with_height(Length::Fixed(4.0)),
            actions,
        ]
        .spacing(6),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding([12, 16])
    .align_y(Alignment::Center)
    .into()
}

fn view_expanded_media<'a, M: Clone + 'a>(
    media: &'a IslandMediaView,
    alpha: f32,
    on_prev: M,
    on_toggle_play: M,
    on_next: M,
) -> Element<'a, M> {
    let art_sz = (74.0 * (0.86 + 0.14 * alpha)).round();
    let art: Element<'a, M> = if let Some(ref handle) = media.album_art {
        container(
            image(handle.clone())
                .content_fit(ContentFit::Cover)
                .width(Length::Fixed(art_sz))
                .height(Length::Fixed(art_sz)),
        )
        .style(|_t: &Theme| container::Style {
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.16),
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        })
        .into()
    } else {
        container(
            text("NOW")
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72 * alpha)),
        )
        .width(Length::Fixed(art_sz))
        .height(Length::Fixed(art_sz))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(32, 42, 66, 0.90))),
            border: Border {
                color: Color::from_rgba8(255, 255, 255, 0.14),
                width: 1.0,
                radius: 14.0.into(),
            },
            ..Default::default()
        })
        .into()
    };

    let title = truncate_str(&media.title, 26);
    let artist = if media.artist.is_empty() {
        "Playing Media".to_string()
    } else {
        truncate_str(&media.artist, 28)
    };

    let controls = row![
        media_icon_btn(MediaGlyph::Prev, false, alpha, on_prev),
        media_icon_btn(
            if media.is_playing {
                MediaGlyph::Pause
            } else {
                MediaGlyph::Play
            },
            true,
            alpha,
            on_toggle_play,
        ),
        media_icon_btn(MediaGlyph::Next, false, alpha, on_next),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let meta = column![
        text(title)
            .size(13)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba(1.0, 1.0, 1.0, alpha)),
        text(artist)
            .size(11)
            .color(Color::from_rgba(0.75, 0.80, 0.90, 0.72 * alpha)),
        Space::with_height(Length::Fixed(8.0)),
        controls,
    ]
    .spacing(2);

    container(row![art, Space::with_width(Length::Fixed(14.0)), meta].align_y(Alignment::Center))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([12, 16])
        .align_y(Alignment::Center)
        .into()
}

#[derive(Debug, Clone, Copy)]
enum MediaGlyph {
    Prev,
    Play,
    Pause,
    Next,
}

#[derive(Debug, Clone, Copy)]
struct MediaGlyphCanvas {
    kind: MediaGlyph,
    alpha: f32,
}

impl<M> canvas::Program<M> for MediaGlyphCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        let col = Color::from_rgba(1.0, 1.0, 1.0, self.alpha);
        match self.kind {
            MediaGlyph::Play => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(w * 0.24, h * 0.14));
                    b.line_to(Point::new(w * 0.86, h * 0.50));
                    b.line_to(Point::new(w * 0.24, h * 0.86));
                    b.close();
                });
                frame.fill(&p, col);
            }
            MediaGlyph::Pause => {
                let r1 = Path::rectangle(Point::new(w * 0.22, h * 0.16), iced::Size::new(w * 0.22, h * 0.68));
                let r2 = Path::rectangle(Point::new(w * 0.56, h * 0.16), iced::Size::new(w * 0.22, h * 0.68));
                frame.fill(&r1, col);
                frame.fill(&r2, col);
            }
            MediaGlyph::Prev => {
                let bar = Path::rectangle(Point::new(w * 0.14, h * 0.20), iced::Size::new(w * 0.13, h * 0.60));
                let t1 = Path::new(|b| {
                    b.move_to(Point::new(w * 0.56, h * 0.20));
                    b.line_to(Point::new(w * 0.26, h * 0.50));
                    b.line_to(Point::new(w * 0.56, h * 0.80));
                    b.close();
                });
                let t2 = Path::new(|b| {
                    b.move_to(Point::new(w * 0.88, h * 0.20));
                    b.line_to(Point::new(w * 0.58, h * 0.50));
                    b.line_to(Point::new(w * 0.88, h * 0.80));
                    b.close();
                });
                frame.fill(&bar, col);
                frame.fill(&t1, col);
                frame.fill(&t2, col);
            }
            MediaGlyph::Next => {
                let bar = Path::rectangle(Point::new(w * 0.73, h * 0.20), iced::Size::new(w * 0.13, h * 0.60));
                let t1 = Path::new(|b| {
                    b.move_to(Point::new(w * 0.12, h * 0.20));
                    b.line_to(Point::new(w * 0.42, h * 0.50));
                    b.line_to(Point::new(w * 0.12, h * 0.80));
                    b.close();
                });
                let t2 = Path::new(|b| {
                    b.move_to(Point::new(w * 0.44, h * 0.20));
                    b.line_to(Point::new(w * 0.74, h * 0.50));
                    b.line_to(Point::new(w * 0.44, h * 0.80));
                    b.close();
                });
                frame.fill(&bar, col);
                frame.fill(&t1, col);
                frame.fill(&t2, col);
            }
        }
        vec![frame.into_geometry()]
    }
}

fn media_icon_btn<'a, M: Clone + 'a>(
    kind: MediaGlyph,
    primary: bool,
    alpha: f32,
    on_press: M,
) -> Element<'a, M> {
    let sz = if primary { 30.0 } else { 26.0 };
    let glyph_sz = if primary { 14.0 } else { 13.0 };
    button(
        container(
            canvas_widget(MediaGlyphCanvas { kind, alpha })
                .width(Length::Fixed(glyph_sz))
                .height(Length::Fixed(glyph_sz)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(sz))
    .height(Length::Fixed(sz))
    .padding(0)
    .style(move |_t: &Theme, status| {
        let bg = if primary {
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(30.0 / 255.0, 148.0 / 255.0, 1.0, alpha)
            } else {
                Color::from_rgba(10.0 / 255.0, 132.0 / 255.0, 1.0, alpha)
            }
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.22 * alpha)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.11 * alpha)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, alpha),
            border: Border {
                radius: (sz / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .on_press(on_press)
    .into()
}

fn transport_btn<'a, M: Clone + 'a>(
    label: &'a str,
    primary: bool,
    alpha: f32,
    on_press: M,
) -> Element<'a, M> {
    button(
        text(label)
            .size(11)
            .font(if primary { FONT_SEMIBOLD } else { Font::DEFAULT })
            .color(Color::from_rgba(1.0, 1.0, 1.0, alpha)),
    )
    .padding([5, 11])
    .style(move |_t: &Theme, status| {
        let bg = if primary {
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(30.0 / 255.0, 148.0 / 255.0, 1.0, alpha)
            } else {
                Color::from_rgba(10.0 / 255.0, 132.0 / 255.0, 1.0, alpha)
            }
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba(1.0, 1.0, 1.0, 0.22 * alpha)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.11 * alpha)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, alpha),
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

fn equalizer_bars<'a, M: 'a>(playing: bool, compact_h: f32, phase: u8, alpha: f32) -> Element<'a, M> {
    let max_h = (compact_h * 0.44).clamp(7.0, 13.0);
    let heights = if playing {
        match phase % 3 {
            0 => [max_h * 0.92, max_h * 0.48, max_h * 0.74],
            1 => [max_h * 0.48, max_h, max_h * 0.58],
            _ => [max_h * 0.74, max_h * 0.58, max_h],
        }
    } else {
        [3.5, 3.5, 3.5]
    };
    let color = if playing {
        Color::from_rgba(48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0, alpha)
    } else {
        Color::from_rgba(0.78, 0.83, 0.91, 0.45 * alpha)
    };
    let bar = |h: f32| {
        container(Space::new(2.2, h)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: 1.1.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![bar(heights[0]), bar(heights[1]), bar(heights[2])]
        .spacing(1.8)
        .align_y(Alignment::End)
        .into()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() > max_chars {
        let cut: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}
