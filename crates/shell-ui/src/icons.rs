//! Unified Interface Icon Registry (Macnux Pro Icon Language)
//!
//! Strictly separates **UI Interface Glyphs** (this module — unified Lucide-style vector strokes
//! on a 24×24 optical grid, zero proprietary Apple SF Symbols or Apple logos) from **Application
//! Icons** (`win32-platform::icon` 256×256 Superellipse pipeline).
//!
//! Design Specification:
//! - Default size: `IconSize::Md` (`20px`)
//! - Secondary size: `IconSize::Sm` (`16px`)
//! - Large controls: `IconSize::Lg` (`24px`)
//! - Micro inline badges: `IconSize::Xs` (`14px`)
//! - Stroke weight: `1.75px–2.0px` at 20–24px, round caps, round joins
//! - Monochrome by default; accent color reserved for active/selected states only

use iced::mouse;
use iced::widget::canvas as canvas_widget;
use iced::widget::canvas::{self, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Theme};

use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum UiIcon {
    /// Original Macnux Pro geometric prism/window emblem (zero proprietary Apple artwork).
    Brand,
    Wifi(u8),
    WifiOff,
    Volume(u8),
    VolumeMute,
    Battery { pct: u8, charging: bool },
    Search,
    MissionControl,
    ControlCenter,
    MoreHorizontal,
    Taskbar,
    HotCorner,
    Tiling,
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Dock,
    TopBar,
    Settings,
    Presets,
    General,
    ChevronLeft,
    ChevronRight,
    Lock,
    Refresh,
    Pin,
    Trash,
    Power,
    Sleep,
    Restart,
    Close,
    ExternalLink,
    Info,
    Monitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IconSize {
    /// 14px — compact inline badges & micro indicators.
    Xs,
    /// 16px — secondary size (menu bar glyphs, context menus, popover headers).
    Sm,
    /// 20px — default UI control size (Control Center, primary toolbars).
    Md,
    /// 24px — large controls (media transport, prominent actions).
    Lg,
}

impl IconSize {
    pub const fn px(self) -> f32 {
        match self {
            IconSize::Xs => 14.0,
            IconSize::Sm => 16.0,
            IconSize::Md => 20.0,
            IconSize::Lg => 24.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum IconState {
    Normal,
    Hover,
    Active,
    Disabled,
    Accent,
    Success,
    Warning,
    Danger,
    OnAccent,
}

impl IconState {
    pub fn color(self, p: &Palette) -> Color {
        match self {
            IconState::Normal => Color {
                a: 0.92,
                ..p.text_primary
            },
            IconState::Hover => p.text_primary,
            IconState::Active => p.accent,
            IconState::Disabled => p.text_disabled,
            IconState::Accent => p.accent_text,
            IconState::Success => p.success,
            IconState::Warning => p.warning,
            IconState::Danger => p.danger,
            IconState::OnAccent => p.text_on_accent,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct VectorIconProgram {
    icon: UiIcon,
    color: Color,
    dim_color: Color,
    success_color: Color,
    warning_color: Color,
    danger_color: Color,
}

/// Renders a crisp, DPI-independent UI interface icon from the centralized registry.
pub fn ui_icon<'a, M: 'a>(
    icon: UiIcon,
    size: IconSize,
    state: IconState,
    palette: &Palette,
) -> Element<'a, M> {
    let color = state.color(palette);
    let dim_color = Color {
        a: color.a * 0.28,
        ..color
    };
    let px = size.px();
    let (w, h) = match icon {
        UiIcon::Wifi(_) | UiIcon::WifiOff => (px + 2.0, px),
        UiIcon::Volume(_) | UiIcon::VolumeMute => (px + 3.0, px),
        UiIcon::Battery { .. } => ((px * 1.45).round(), px),
        _ => (px, px),
    };
    canvas_widget(VectorIconProgram {
        icon,
        color,
        dim_color,
        success_color: palette.success,
        warning_color: palette.warning,
        danger_color: palette.danger,
    })
    .width(Length::Fixed(w))
    .height(Length::Fixed(h))
    .into()
}

/// Renders a crisp UI interface icon with an explicit color override (useful for faded animations).
pub fn ui_icon_colored<'a, M: 'a>(
    icon: UiIcon,
    size: IconSize,
    color: Color,
) -> Element<'a, M> {
    let dim_color = Color {
        a: color.a * 0.28,
        ..color
    };
    let px = size.px();
    let (w, h) = match icon {
        UiIcon::Battery { .. } => ((px * 1.45).round(), px),
        _ => (px, px),
    };
    canvas_widget(VectorIconProgram {
        icon,
        color,
        dim_color,
        success_color: Color::from_rgb8(48, 209, 88),
        warning_color: Color::from_rgb8(255, 159, 10),
        danger_color: Color::from_rgb8(255, 69, 58),
    })
    .width(Length::Fixed(w))
    .height(Length::Fixed(h))
    .into()
}

fn round_stroke(color: Color, width: f32) -> Stroke<'static> {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
    .with_color(color)
}

fn arc_path(cx: f32, cy: f32, r: f32, start_deg: f32, end_deg: f32) -> Path {
    let a0 = start_deg.to_radians();
    let a1 = end_deg.to_radians();
    Path::new(|b| {
        let steps = 16;
        for i in 0..=steps {
            let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
            let pt = Point::new(cx + a.cos() * r, cy + a.sin() * r);
            if i == 0 {
                b.move_to(pt);
            } else {
                b.line_to(pt);
            }
        }
    })
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w * 0.5).min(h * 0.5);
    Path::new(|b| {
        b.move_to(Point::new(x + r, y));
        b.line_to(Point::new(x + w - r, y));
        b.quadratic_curve_to(Point::new(x + w, y), Point::new(x + w, y + r));
        b.line_to(Point::new(x + w, y + h - r));
        b.quadratic_curve_to(Point::new(x + w, y + h), Point::new(x + w - r, y + h));
        b.line_to(Point::new(x + r, y + h));
        b.quadratic_curve_to(Point::new(x, y + h), Point::new(x, y + h - r));
        b.line_to(Point::new(x, y + r));
        b.quadratic_curve_to(Point::new(x, y), Point::new(x + r, y));
        b.close();
    })
}

impl<M> canvas::Program<M> for VectorIconProgram {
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
        let s = w.min(h);
        // Lucide optical stroke calibration: ~1.5px at 14px, 1.75px at 16–20px, 2.0px at 24px
        let sw = (s * 0.095).clamp(1.45, 2.0);

        match self.icon {
            UiIcon::Brand => {
                // Original Macnux Pro geometric prism-M crest: sleek rounded diamond shell
                // framing a clean architectural M-chevron (zero proprietary Apple silhouette)
                let shell = rounded_rect_path(
                    w * 0.10,
                    h * 0.10,
                    w * 0.80,
                    h * 0.80,
                    s * 0.24,
                );
                frame.stroke(&shell, round_stroke(self.color, sw * 0.95));
                let m_path = Path::new(|b| {
                    b.move_to(Point::new(w * 0.27, h * 0.72));
                    b.line_to(Point::new(w * 0.27, h * 0.30));
                    b.line_to(Point::new(w * 0.50, h * 0.55));
                    b.line_to(Point::new(w * 0.73, h * 0.30));
                    b.line_to(Point::new(w * 0.73, h * 0.72));
                });
                frame.stroke(&m_path, round_stroke(self.color, sw * 1.05));
            }
            UiIcon::Wifi(sig) => {
                let cx = w * 0.5;
                let cy = h * 0.82;
                frame.fill(
                    &Path::circle(Point::new(cx, cy), (s * 0.085).max(1.25)),
                    if sig > 0 { self.color } else { self.dim_color },
                );
                let rings = [
                    (s * 0.27, sig >= 20),
                    (s * 0.47, sig >= 50),
                    (s * 0.67, sig >= 75),
                ];
                for &(r, on) in &rings {
                    frame.stroke(
                        &arc_path(cx, cy, r, -134.0, -46.0),
                        round_stroke(if on { self.color } else { self.dim_color }, sw),
                    );
                }
            }
            UiIcon::WifiOff => {
                let cx = w * 0.5;
                let cy = h * 0.82;
                frame.fill(
                    &Path::circle(Point::new(cx, cy), (s * 0.085).max(1.25)),
                    self.dim_color,
                );
                for &r in &[s * 0.27, s * 0.47, s * 0.67] {
                    frame.stroke(
                        &arc_path(cx, cy, r, -134.0, -46.0),
                        round_stroke(self.dim_color, sw),
                    );
                }
                frame.stroke(
                    &Path::line(
                        Point::new(w * 0.18, h * 0.16),
                        Point::new(w * 0.82, h * 0.84),
                    ),
                    round_stroke(self.warning_color, sw),
                );
            }
            UiIcon::Volume(vol) => {
                let cone = Path::new(|b| {
                    b.move_to(Point::new(w * 0.08, h * 0.36));
                    b.line_to(Point::new(w * 0.27, h * 0.36));
                    b.line_to(Point::new(w * 0.48, h * 0.18));
                    b.line_to(Point::new(w * 0.48, h * 0.82));
                    b.line_to(Point::new(w * 0.27, h * 0.64));
                    b.line_to(Point::new(w * 0.08, h * 0.64));
                    b.close();
                });
                frame.stroke(&cone, round_stroke(self.color, sw * 0.92));
                frame.fill(&cone, Color { a: self.color.a * 0.85, ..self.color });
                let cx = w * 0.48;
                let cy = h * 0.50;
                for &(r, on) in &[
                    (s * 0.23, vol >= 1),
                    (s * 0.40, vol >= 35),
                    (s * 0.56, vol >= 70),
                ] {
                    frame.stroke(
                        &arc_path(cx, cy, r, -44.0, 44.0),
                        round_stroke(if on { self.color } else { self.dim_color }, sw * 0.92),
                    );
                }
            }
            UiIcon::VolumeMute => {
                let cone = Path::new(|b| {
                    b.move_to(Point::new(w * 0.08, h * 0.36));
                    b.line_to(Point::new(w * 0.27, h * 0.36));
                    b.line_to(Point::new(w * 0.48, h * 0.18));
                    b.line_to(Point::new(w * 0.48, h * 0.82));
                    b.line_to(Point::new(w * 0.27, h * 0.64));
                    b.line_to(Point::new(w * 0.08, h * 0.64));
                    b.close();
                });
                frame.fill(&cone, self.danger_color);
                let st = round_stroke(self.danger_color, sw);
                frame.stroke(
                    &Path::line(Point::new(w * 0.64, h * 0.34), Point::new(w * 0.90, h * 0.66)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.90, h * 0.34), Point::new(w * 0.64, h * 0.66)),
                    st,
                );
            }
            UiIcon::Battery { pct, charging } => {
                let body_x = w * 0.06;
                let body_y = h * 0.18;
                let body_w = w * 0.78;
                let body_h = h * 0.64;
                let outline = rounded_rect_path(body_x, body_y, body_w, body_h, s * 0.16);
                frame.stroke(&outline, round_stroke(self.color, (sw * 0.82).max(1.2)));

                // Positive terminal cap
                let cap_x = body_x + body_w + w * 0.04;
                frame.stroke(
                    &Path::line(
                        Point::new(cap_x, h * 0.36),
                        Point::new(cap_x, h * 0.64),
                    ),
                    round_stroke(self.color, (sw * 0.95).max(1.5)),
                );

                // Proportional inner fill
                let pad = (sw * 1.15).max(2.0);
                let inner_w = ((body_w - pad * 2.0) * (pct.min(100) as f32 / 100.0)).max(2.0);
                let inner_h = (body_h - pad * 2.0).max(2.0);
                let fill_col = if charging {
                    self.success_color
                } else if pct <= 20 {
                    self.warning_color
                } else {
                    self.color
                };
                let fill_rect =
                    rounded_rect_path(body_x + pad, body_y + pad, inner_w, inner_h, s * 0.08);
                frame.fill(&fill_rect, fill_col);
            }
            UiIcon::Search => {
                let cx = w * 0.43;
                let cy = h * 0.43;
                let r = s * 0.28;
                frame.stroke(
                    &Path::circle(Point::new(cx, cy), r),
                    round_stroke(self.color, sw),
                );
                let ang = 45.0_f32.to_radians();
                frame.stroke(
                    &Path::line(
                        Point::new(cx + ang.cos() * r, cy + ang.sin() * r),
                        Point::new(w * 0.85, h * 0.85),
                    ),
                    round_stroke(self.color, sw * 1.08),
                );
            }
            UiIcon::MissionControl => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.12, h * 0.14, w * 0.34, h * 0.30, s * 0.08),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.54, h * 0.14, w * 0.34, h * 0.30, s * 0.08),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.22, h * 0.56, w * 0.56, h * 0.30, s * 0.08),
                    st,
                );
            }
            UiIcon::ControlCenter => {
                let st = round_stroke(self.color, sw * 0.88);
                frame.stroke(
                    &Path::line(Point::new(w * 0.14, h * 0.30), Point::new(w * 0.86, h * 0.30)),
                    st,
                );
                frame.fill(
                    &Path::circle(Point::new(w * 0.30, h * 0.30), s * 0.14),
                    self.color,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.14, h * 0.70), Point::new(w * 0.86, h * 0.70)),
                    st,
                );
                frame.fill(
                    &Path::circle(Point::new(w * 0.70, h * 0.70), s * 0.14),
                    self.color,
                );
            }
            UiIcon::MoreHorizontal => {
                let r = (s * 0.095).max(1.3);
                for &x in &[w * 0.22, w * 0.50, w * 0.78] {
                    frame.fill(&Path::circle(Point::new(x, h * 0.50), r), self.color);
                }
            }
            UiIcon::Taskbar | UiIcon::Dock => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.12, h * 0.16, w * 0.76, h * 0.68, s * 0.12),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.26, h * 0.68), Point::new(w * 0.74, h * 0.68)),
                    round_stroke(self.color, sw * 1.1),
                );
            }
            UiIcon::TopBar => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.12, h * 0.16, w * 0.76, h * 0.68, s * 0.12),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.12, h * 0.36), Point::new(w * 0.88, h * 0.36)),
                    st,
                );
            }
            UiIcon::HotCorner => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.14, h * 0.16, w * 0.72, h * 0.68, s * 0.12),
                    st,
                );
                frame.fill(
                    &Path::circle(Point::new(w * 0.30, h * 0.32), s * 0.12),
                    self.color,
                );
            }
            UiIcon::Tiling => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.12, h * 0.14, w * 0.36, h * 0.72, s * 0.08),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.56, h * 0.14, w * 0.32, h * 0.32, s * 0.08),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.56, h * 0.54, w * 0.32, h * 0.32, s * 0.08),
                    st,
                );
            }
            UiIcon::Play => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(w * 0.26, h * 0.16));
                    b.line_to(Point::new(w * 0.84, h * 0.50));
                    b.line_to(Point::new(w * 0.26, h * 0.84));
                    b.close();
                });
                frame.fill(&p, self.color);
            }
            UiIcon::Pause => {
                frame.fill(
                    &rounded_rect_path(w * 0.22, h * 0.18, w * 0.20, h * 0.64, s * 0.06),
                    self.color,
                );
                frame.fill(
                    &rounded_rect_path(w * 0.58, h * 0.18, w * 0.20, h * 0.64, s * 0.06),
                    self.color,
                );
            }
            UiIcon::SkipBack => {
                frame.fill(
                    &rounded_rect_path(w * 0.14, h * 0.20, w * 0.12, h * 0.60, s * 0.05),
                    self.color,
                );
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
                frame.fill(&t1, self.color);
                frame.fill(&t2, self.color);
            }
            UiIcon::SkipForward => {
                frame.fill(
                    &rounded_rect_path(w * 0.74, h * 0.20, w * 0.12, h * 0.60, s * 0.05),
                    self.color,
                );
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
                frame.fill(&t1, self.color);
                frame.fill(&t2, self.color);
            }
            UiIcon::Settings | UiIcon::General => {
                let cx = w * 0.5;
                let cy = h * 0.5;
                frame.stroke(
                    &Path::circle(Point::new(cx, cy), s * 0.30),
                    round_stroke(self.color, sw),
                );
                frame.fill(&Path::circle(Point::new(cx, cy), s * 0.10), self.color);
                // 4 subtle cardinal ticks
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(&Path::line(Point::new(cx, h * 0.10), Point::new(cx, h * 0.20)), st);
                frame.stroke(&Path::line(Point::new(cx, h * 0.80), Point::new(cx, h * 0.90)), st);
                frame.stroke(&Path::line(Point::new(w * 0.10, cy), Point::new(w * 0.20, cy)), st);
                frame.stroke(&Path::line(Point::new(w * 0.80, cy), Point::new(w * 0.90, cy)), st);
            }
            UiIcon::Presets => {
                let st = round_stroke(self.color, sw);
                frame.stroke(
                    &Path::line(Point::new(w * 0.5, h * 0.14), Point::new(w * 0.5, h * 0.86)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.14, h * 0.5), Point::new(w * 0.86, h * 0.5)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.25, h * 0.25), Point::new(w * 0.75, h * 0.75)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.75, h * 0.25), Point::new(w * 0.25, h * 0.75)),
                    st,
                );
            }
            UiIcon::ChevronLeft => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(w * 0.64, h * 0.20));
                    b.line_to(Point::new(w * 0.34, h * 0.50));
                    b.line_to(Point::new(w * 0.64, h * 0.80));
                });
                frame.stroke(&p, round_stroke(self.color, sw));
            }
            UiIcon::ChevronRight => {
                let p = Path::new(|b| {
                    b.move_to(Point::new(w * 0.36, h * 0.20));
                    b.line_to(Point::new(w * 0.66, h * 0.50));
                    b.line_to(Point::new(w * 0.36, h * 0.80));
                });
                frame.stroke(&p, round_stroke(self.color, sw));
            }
            UiIcon::Lock => {
                let st = round_stroke(self.color, sw * 0.92);
                frame.stroke(
                    &rounded_rect_path(w * 0.20, h * 0.46, w * 0.60, h * 0.40, s * 0.10),
                    st,
                );
                frame.stroke(
                    &arc_path(w * 0.50, h * 0.44, s * 0.19, -180.0, 0.0),
                    st,
                );
            }
            UiIcon::Refresh => {
                let st = round_stroke(self.color, sw * 0.92);
                let cx = w * 0.50;
                let cy = h * 0.50;
                let r = s * 0.32;
                frame.stroke(&arc_path(cx, cy, r, -135.0, 155.0), st);
                let tip = Path::new(|b| {
                    b.move_to(Point::new(w * 0.66, h * 0.16));
                    b.line_to(Point::new(w * 0.82, h * 0.28));
                    b.line_to(Point::new(w * 0.66, h * 0.38));
                });
                frame.stroke(&tip, st);
            }
            UiIcon::Pin => {
                let st = round_stroke(self.color, sw * 0.92);
                frame.stroke(
                    &Path::line(Point::new(w * 0.50, h * 0.58), Point::new(w * 0.50, h * 0.88)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.24, h * 0.58), Point::new(w * 0.76, h * 0.58)),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.34, h * 0.16, w * 0.32, h * 0.42, s * 0.08),
                    st,
                );
            }
            UiIcon::Trash => {
                let st = round_stroke(self.color, sw * 0.92);
                frame.stroke(
                    &Path::line(Point::new(w * 0.18, h * 0.26), Point::new(w * 0.82, h * 0.26)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.38, h * 0.16), Point::new(w * 0.62, h * 0.16)),
                    st,
                );
                frame.stroke(
                    &rounded_rect_path(w * 0.26, h * 0.26, w * 0.48, h * 0.58, s * 0.08),
                    st,
                );
            }
            UiIcon::Power => {
                let st = round_stroke(self.color, sw * 0.95);
                frame.stroke(&arc_path(w * 0.50, h * 0.54, s * 0.31, -55.0, 235.0), st);
                frame.stroke(
                    &Path::line(Point::new(w * 0.50, h * 0.14), Point::new(w * 0.50, h * 0.48)),
                    st,
                );
            }
            UiIcon::Sleep => {
                let st = round_stroke(self.color, sw * 0.95);
                frame.stroke(&arc_path(w * 0.52, h * 0.50, s * 0.31, 40.0, 310.0), st);
                frame.stroke(&arc_path(w * 0.64, h * 0.42, s * 0.24, 95.0, 255.0), st);
            }
            UiIcon::Restart => {
                let st = round_stroke(self.color, sw * 0.92);
                frame.stroke(&arc_path(w * 0.50, h * 0.50, s * 0.32, -25.0, 265.0), st);
                let tip = Path::new(|b| {
                    b.move_to(Point::new(w * 0.34, h * 0.16));
                    b.line_to(Point::new(w * 0.18, h * 0.28));
                    b.line_to(Point::new(w * 0.34, h * 0.38));
                });
                frame.stroke(&tip, st);
            }
            UiIcon::Close => {
                let st = round_stroke(self.color, sw);
                frame.stroke(
                    &Path::line(Point::new(w * 0.24, h * 0.24), Point::new(w * 0.76, h * 0.76)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.76, h * 0.24), Point::new(w * 0.24, h * 0.76)),
                    st,
                );
            }
            UiIcon::ExternalLink => {
                let st = round_stroke(self.color, sw * 0.92);
                let box_p = Path::new(|b| {
                    b.move_to(Point::new(w * 0.52, h * 0.20));
                    b.line_to(Point::new(w * 0.20, h * 0.20));
                    b.line_to(Point::new(w * 0.20, h * 0.80));
                    b.line_to(Point::new(w * 0.80, h * 0.80));
                    b.line_to(Point::new(w * 0.80, h * 0.48));
                });
                frame.stroke(&box_p, st);
                frame.stroke(
                    &Path::line(Point::new(w * 0.46, h * 0.54), Point::new(w * 0.84, h * 0.16)),
                    st,
                );
                let head = Path::new(|b| {
                    b.move_to(Point::new(w * 0.62, h * 0.16));
                    b.line_to(Point::new(w * 0.84, h * 0.16));
                    b.line_to(Point::new(w * 0.84, h * 0.38));
                });
                frame.stroke(&head, st);
            }
            UiIcon::Info => {
                let st = round_stroke(self.color, sw * 0.92);
                frame.stroke(
                    &Path::circle(Point::new(w * 0.50, h * 0.50), s * 0.36),
                    st,
                );
                frame.fill(
                    &Path::circle(Point::new(w * 0.50, h * 0.32), (s * 0.065).max(1.1)),
                    self.color,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.50, h * 0.46), Point::new(w * 0.50, h * 0.68)),
                    st,
                );
            }
            UiIcon::Monitor => {
                let st = round_stroke(self.color, sw * 0.90);
                frame.stroke(
                    &rounded_rect_path(w * 0.12, h * 0.16, w * 0.76, h * 0.52, s * 0.10),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.50, h * 0.68), Point::new(w * 0.50, h * 0.84)),
                    st,
                );
                frame.stroke(
                    &Path::line(Point::new(w * 0.32, h * 0.84), Point::new(w * 0.68, h * 0.84)),
                    st,
                );
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_size_scale_matches_specification() {
        assert_eq!(IconSize::Xs.px(), 14.0);
        assert_eq!(IconSize::Sm.px(), 16.0);
        assert_eq!(IconSize::Md.px(), 20.0);
        assert_eq!(IconSize::Lg.px(), 24.0);
    }

    #[test]
    fn monochrome_default_and_accent_active_states() {
        let p = Palette::dark();
        let normal = IconState::Normal.color(&p);
        let active = IconState::Active.color(&p);
        assert_eq!(normal.r, p.text_primary.r);
        assert_eq!(active, p.accent);
        assert_ne!(normal, active);
    }
}
