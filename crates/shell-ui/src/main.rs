use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use iced::widget::{button, container, row, text, Space};
use iced::window;
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Size, Theme};
use tracing::{info, warn};

use win32_platform::monitor::{enumerate_monitors, MonitorInfo};
use win32_platform::window::{
    enumerate_app_windows, focus_window, set_window_cloaked, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::{CloakDiff, WorkspaceId, WorkspaceManager};

const BAR_HEIGHT: f32 = 34.0;
const BAR_MARGIN_X: f32 = 12.0;
const BAR_MARGIN_TOP: f32 = 6.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Two-layer crash safety: pipes live cloak state to `aether-watchdog.exe` AND
/// uncloaks everything on Drop / panic in-process.
struct WatchdogClient {
    _child: Option<Child>,
    stdin: Option<ChildStdin>,
    cloaked: Arc<Mutex<HashSet<usize>>>,
}

impl WatchdogClient {
    fn spawn() -> Self {
        let cloaked = Arc::new(Mutex::new(HashSet::new()));

        // Layer 1: In-process panic hook to uncloak everything if shell-ui panics
        let panic_cloaked = Arc::clone(&cloaked);
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(guard) = panic_cloaked.lock() {
                for &hwnd in guard.iter() {
                    let _ = set_window_cloaked(hwnd, false);
                }
            }
            prev_hook(info);
        }));

        // Layer 2: Out-of-process `aether-watchdog.exe` survives TerminateProcess / taskkill /F
        let watchdog_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("aether-watchdog.exe")));

        let (child, stdin) = match watchdog_path {
            Some(path) if path.exists() => {
                match Command::new(&path)
                    .args(["--parent-pid", &std::process::id().to_string()])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                {
                    Ok(mut c) => {
                        let stdin = c.stdin.take();
                        info!(?path, "Spawned crash-safe watchdog");
                        (Some(c), stdin)
                    }
                    Err(err) => {
                        warn!(?err, "Could not spawn aether-watchdog.exe");
                        (None, None)
                    }
                }
            }
            _ => {
                warn!("aether-watchdog.exe not found next to executable; using in-process guard only");
                (None, None)
            }
        };

        Self {
            _child: child,
            stdin,
            cloaked,
        }
    }

    fn record_cloak(&mut self, hwnd: usize) {
        if let Ok(mut guard) = self.cloaked.lock() {
            guard.insert(hwnd);
        }
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "CLOAK {hwnd}");
            let _ = stdin.flush();
        }
    }

    fn record_uncloak(&mut self, hwnd: usize) {
        if let Ok(mut guard) = self.cloaked.lock() {
            guard.remove(&hwnd);
        }
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "UNCLOAK {hwnd}");
            let _ = stdin.flush();
        }
    }

    fn uncloak_all(&mut self) {
        let hwnds: Vec<usize> = self
            .cloaked
            .lock()
            .map(|g| g.iter().copied().collect())
            .unwrap_or_default();
        for hwnd in hwnds {
            let _ = set_window_cloaked(hwnd, false);
            self.record_uncloak(hwnd);
        }
    }
}

impl Drop for WatchdogClient {
    fn drop(&mut self) {
        self.uncloak_all();
    }
}

#[derive(Debug, Clone)]
enum Message {
    SwitchWorkspace(WorkspaceId),
    CreateWorkspace,
    FocusWindow(usize),
    RefreshWindows,
    Quit,
}

struct AetherBar {
    caps: PlatformCapabilities,
    primary_monitor: MonitorInfo,
    wm: WorkspaceManager,
    window_index: HashMap<usize, NativeWindowInfo>,
    watchdog: WatchdogClient,
}

impl AetherBar {
    fn new(primary_monitor: MonitorInfo) -> Self {
        let caps = PlatformCapabilities::detect();
        let watchdog = WatchdogClient::spawn();
        let mut wm = WorkspaceManager::new();
        wm.register_monitor(primary_monitor.handle);

        let mut bar = Self {
            caps,
            primary_monitor,
            wm,
            window_index: HashMap::new(),
            watchdog,
        };
        bar.sync_visible_windows();
        bar
    }

    /// Discovers any newly opened visible windows on the primary monitor and registers them
    /// into the currently active workspace.
    fn sync_visible_windows(&mut self) {
        let discovered = enumerate_app_windows();
        for w in discovered {
            let hwnd = w.hwnd;
            let on_primary = w.monitor_handle == self.primary_monitor.handle;
            let is_cloaked = w.is_cloaked;
            self.window_index.insert(hwnd, w);

            if on_primary && !is_cloaked {
                self.wm.register_window(self.primary_monitor.handle, hwnd);
            }
        }
    }

    fn apply_cloak_diff(&mut self, diff: CloakDiff) {
        // Record to watchdog BEFORE cloaking so recovery is guaranteed even on mid-switch crash
        for hwnd in &diff.to_cloak {
            self.watchdog.record_cloak(*hwnd);
            let _ = set_window_cloaked(*hwnd, true);
        }
        for hwnd in &diff.to_uncloak {
            let _ = set_window_cloaked(*hwnd, false);
            self.watchdog.record_uncloak(*hwnd);
        }
        if let Some(&first) = diff.to_uncloak.first() {
            focus_window(first);
        }
    }

    fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::SwitchWorkspace(ws_id) => {
                // Capture any newly opened apps on the current workspace before leaving it
                self.sync_visible_windows();
                let diff = self.wm.switch_workspace(self.primary_monitor.handle, ws_id);
                self.apply_cloak_diff(diff);
                iced::Task::none()
            }
            Message::CreateWorkspace => {
                self.sync_visible_windows();
                if let Some(new_id) = self.wm.create_workspace(self.primary_monitor.handle) {
                    let diff = self
                        .wm
                        .switch_workspace(self.primary_monitor.handle, new_id);
                    self.apply_cloak_diff(diff);
                }
                iced::Task::none()
            }
            Message::FocusWindow(hwnd) => {
                focus_window(hwnd);
                iced::Task::none()
            }
            Message::RefreshWindows => {
                self.sync_visible_windows();
                iced::Task::none()
            }
            Message::Quit => {
                self.watchdog.uncloak_all();
                iced::exit()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        // Left: Workspace Pills (macOS / COSMIC style)
        let mut ws_row = row![].spacing(6).align_y(Alignment::Center);
        let active_ws_windows: Vec<usize> = self
            .wm
            .monitor(self.primary_monitor.handle)
            .and_then(|m| m.active())
            .map(|w| w.windows.clone())
            .unwrap_or_default();

        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                let is_active = ws.id == mon.active_workspace;
                let label = if ws.windows.is_empty() {
                    ws.name.clone()
                } else {
                    format!("{} ({})", ws.name, ws.windows.len())
                };
                ws_row = ws_row.push(
                    button(text(label).size(12))
                        .padding([3, 10])
                        .style(pill_style(is_active))
                        .on_press(Message::SwitchWorkspace(ws.id)),
                );
            }
        }
        ws_row = ws_row.push(
            button(text("+").size(12))
                .padding([3, 8])
                .style(pill_style(false))
                .on_press(Message::CreateWorkspace),
        );

        // Center: Windows belonging to the ACTIVE workspace
        let mut app_row = row![].spacing(6).align_y(Alignment::Center);
        if active_ws_windows.is_empty() {
            app_row = app_row.push(
                text("Empty Workspace")
                    .size(12)
                    .color(Color::from_rgb8(145, 155, 175)),
            );
        } else {
            for hwnd in active_ws_windows.iter().take(5) {
                if let Some(w) = self.window_index.get(hwnd) {
                    let short_title: String = w.title.chars().take(18).collect();
                    app_row = app_row.push(
                        button(text(short_title).size(12))
                            .padding([3, 8])
                            .style(pill_style(false))
                            .on_press(Message::FocusWindow(w.hwnd)),
                    );
                }
            }
        }

        // Right: Compact OS/DPI badge + Refresh + Quit
        let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
        let right_row = row![
            text(format!(
                "Win{} ({}%) | {} apps",
                if self.caps.build >= 22000 { "11" } else { "10" },
                dpi_pct,
                active_ws_windows.len()
            ))
            .size(12)
            .color(Color::from_rgb8(190, 200, 215)),
            button(text("Refresh").size(12))
                .padding([3, 8])
                .style(pill_style(false))
                .on_press(Message::RefreshWindows),
            button(text("Quit").size(12))
                .padding([3, 8])
                .style(danger_pill_style)
                .on_press(Message::Quit),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let bar = row![
            ws_row,
            Space::with_width(Length::Fill),
            app_row,
            Space::with_width(Length::Fill),
            right_row,
        ]
        .padding([0, 12])
        .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(18, 22, 30, 0.90))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.14),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            })
            .into()
    }
}

fn pill_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Color::from_rgba8(72, 132, 245, 0.92)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.18)
        } else {
            Color::from_rgba8(255, 255, 255, 0.08)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, if active { 0.35 } else { 0.10 }),
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

fn danger_pill_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(220, 68, 68, 0.95)
    } else {
        Color::from_rgba8(190, 55, 55, 0.80)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.15),
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

fn primary_monitor() -> MonitorInfo {
    let monitors = enumerate_monitors();
    monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .cloned()
        .unwrap_or(MonitorInfo {
            handle: 1,
            device_name: "DISPLAY1".into(),
            bounds: win32_platform::monitor::Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_area: win32_platform::monitor::Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            scale_factor: 1.0,
            is_primary: true,
        })
}

fn main() -> iced::Result {
    enable_per_monitor_dpi();
    tracing_subscriber::fmt::init();

    let primary = primary_monitor();
    // Iced window::Settings expects LOGICAL pixels (divided by monitor DPI scale factor)
    let logical_width = (primary.logical_width() - BAR_MARGIN_X * 2.0).max(640.0);
    let logical_x = primary.logical_left() + BAR_MARGIN_X;
    let logical_y = primary.logical_top() + BAR_MARGIN_TOP;

    let boot_monitor = primary.clone();
    iced::application("Aether Shell — Top Bar", AetherBar::update, AetherBar::view)
        .theme(|_| Theme::Dark)
        .window(window::Settings {
            size: Size::new(logical_width, BAR_HEIGHT),
            position: window::Position::Specific(Point::new(logical_x, logical_y)),
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        })
        .run_with(move || (AetherBar::new(boot_monitor), iced::Task::none()))
}
