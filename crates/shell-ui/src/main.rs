use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use iced::futures::SinkExt;
use iced::widget::{button, column, container, row, text, Space};
use iced::window;
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Size, Subscription, Theme};
use tracing::{info, warn};

use win32_platform::events::{
    foreground_window, spawn_platform_event_listener, HotkeyAction, PlatformEvent,
};
use win32_platform::monitor::{enumerate_monitors, MonitorInfo};
use win32_platform::taskbar::set_native_taskbar_visible;
use win32_platform::window::{
    enumerate_app_windows, focus_window, set_window_cloaked, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::{CloakDiff, WorkspaceId, WorkspaceManager};

const TOP_BAR_HEIGHT: f32 = 34.0;
const DOCK_HEIGHT: f32 = 50.0;
const DOCK_WIDTH: f32 = 760.0;
const BAR_MARGIN_X: f32 = 12.0;
const BAR_MARGIN_TOP: f32 = 6.0;
const DOCK_MARGIN_BOTTOM: f32 = 10.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Two-layer crash safety: pipes live cloak & taskbar state to `aether-watchdog.exe` AND
/// restores everything on Drop / panic in-process.
struct WatchdogClient {
    _child: Option<Child>,
    stdin: Option<ChildStdin>,
    cloaked: Arc<Mutex<HashSet<usize>>>,
    taskbar_hidden: Arc<Mutex<bool>>,
}

impl WatchdogClient {
    fn spawn() -> Self {
        let cloaked = Arc::new(Mutex::new(HashSet::new()));
        let taskbar_hidden = Arc::new(Mutex::new(false));

        let panic_cloaked = Arc::clone(&cloaked);
        let panic_tb = Arc::clone(&taskbar_hidden);
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if let Ok(guard) = panic_cloaked.lock() {
                for &hwnd in guard.iter() {
                    let _ = set_window_cloaked(hwnd, false);
                }
            }
            if panic_tb.lock().map(|g| *g).unwrap_or(false) {
                set_native_taskbar_visible(true);
            }
            prev_hook(info);
        }));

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
            taskbar_hidden,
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

    fn set_taskbar_hidden(&mut self, hidden: bool) {
        if let Ok(mut guard) = self.taskbar_hidden.lock() {
            *guard = hidden;
        }
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "TASKBAR_HIDDEN {}", if hidden { 1 } else { 0 });
            let _ = stdin.flush();
        }
        set_native_taskbar_visible(!hidden);
    }

    fn restore_all(&mut self) {
        let hwnds: Vec<usize> = self
            .cloaked
            .lock()
            .map(|g| g.iter().copied().collect())
            .unwrap_or_default();
        for hwnd in hwnds {
            let _ = set_window_cloaked(hwnd, false);
            self.record_uncloak(hwnd);
        }
        if self.taskbar_hidden.lock().map(|g| *g).unwrap_or(false) {
            self.set_taskbar_hidden(false);
        }
    }
}

impl Drop for WatchdogClient {
    fn drop(&mut self) {
        self.restore_all();
    }
}

#[derive(Debug, Clone)]
enum Message {
    WindowOpened,
    SwitchWorkspace(WorkspaceId),
    CreateWorkspace,
    FocusOrSwitchWindow(usize),
    ToggleNativeTaskbar,
    PlatformEvent(PlatformEvent),
    TickClock,
    Quit,
}

struct AetherShell {
    caps: PlatformCapabilities,
    primary_monitor: MonitorInfo,
    top_bar_id: window::Id,
    dock_id: window::Id,
    wm: WorkspaceManager,
    window_index: HashMap<usize, NativeWindowInfo>,
    focused_hwnd: Option<usize>,
    clock_text: String,
    native_taskbar_hidden: bool,
    watchdog: WatchdogClient,
}

impl AetherShell {
    fn boot() -> (Self, iced::Task<Message>) {
        let caps = PlatformCapabilities::detect();
        let primary = primary_monitor();
        let watchdog = WatchdogClient::spawn();

        let top_width = (primary.logical_width() - BAR_MARGIN_X * 2.0).max(640.0);
        let top_x = primary.logical_left() + BAR_MARGIN_X;
        let top_y = primary.logical_top() + BAR_MARGIN_TOP;

        let dock_w = DOCK_WIDTH.min((primary.logical_width() - 40.0).max(480.0));
        let dock_x = primary.logical_left() + (primary.logical_width() - dock_w) / 2.0;
        let dock_y =
            primary.logical_top() + primary.logical_height() - DOCK_HEIGHT - DOCK_MARGIN_BOTTOM;

        let (top_bar_id, open_top) = window::open(window::Settings {
            size: Size::new(top_width, TOP_BAR_HEIGHT),
            position: window::Position::Specific(Point::new(top_x, top_y)),
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });

        let (dock_id, open_dock) = window::open(window::Settings {
            size: Size::new(dock_w, DOCK_HEIGHT),
            position: window::Position::Specific(Point::new(dock_x, dock_y)),
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });

        let mut wm = WorkspaceManager::new();
        wm.register_monitor(primary.handle);

        let mut app = Self {
            caps,
            primary_monitor: primary,
            top_bar_id,
            dock_id,
            wm,
            window_index: HashMap::new(),
            focused_hwnd: foreground_window(),
            clock_text: format_clock(),
            native_taskbar_hidden: false,
            watchdog,
        };
        app.sync_visible_windows();

        let task = iced::Task::batch([
            open_top.map(|_| Message::WindowOpened),
            open_dock.map(|_| Message::WindowOpened),
        ]);
        (app, task)
    }

    fn title(&self, id: window::Id) -> String {
        if id == self.top_bar_id {
            "Aether Shell — Top Bar".into()
        } else if id == self.dock_id {
            "Aether Shell — Dock".into()
        } else {
            "Aether Shell".into()
        }
    }

    fn theme(&self, _id: window::Id) -> Theme {
        Theme::Dark
    }

    fn subscription(&self) -> Subscription<Message> {
        let clock = iced::time::every(Duration::from_secs(1)).map(|_| Message::TickClock);
        let events = Subscription::run(platform_event_stream).map(Message::PlatformEvent);
        Subscription::batch([clock, events])
    }

    fn sync_visible_windows(&mut self) {
        let discovered = enumerate_app_windows();
        let active_handles: HashSet<usize> = discovered.iter().map(|w| w.hwnd).collect();

        for w in discovered {
            let hwnd = w.hwnd;
            let on_primary = w.monitor_handle == self.primary_monitor.handle;
            let is_cloaked = w.is_cloaked;
            self.window_index.insert(hwnd, w);

            if on_primary && !is_cloaked {
                self.wm.register_window(self.primary_monitor.handle, hwnd);
            }
        }

        // Prune dead windows that are neither visible nor cloaked by us
        let cloaked_copy: HashSet<usize> = self
            .watchdog
            .cloaked
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let dead: Vec<usize> = self
            .window_index
            .keys()
            .copied()
            .filter(|h| !active_handles.contains(h) && !cloaked_copy.contains(h))
            .collect();
        for hwnd in dead {
            self.window_index.remove(&hwnd);
            self.wm.remove_window(hwnd);
        }
    }

    fn apply_cloak_diff(&mut self, diff: CloakDiff) {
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
            self.focused_hwnd = Some(first);
        }
    }

    fn switch_to(&mut self, ws_id: WorkspaceId) {
        self.sync_visible_windows();
        let diff = self.wm.switch_workspace(self.primary_monitor.handle, ws_id);
        self.apply_cloak_diff(diff);
    }

    fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::WindowOpened => iced::Task::none(),
            Message::SwitchWorkspace(ws_id) => {
                self.switch_to(ws_id);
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
            Message::FocusOrSwitchWindow(hwnd) => {
                // macOS Dock behavior: if app lives on another workspace, switch there automatically!
                if let Some(ws_id) = self.wm.workspace_of_window(self.primary_monitor.handle, hwnd)
                {
                    let active_ws = self
                        .wm
                        .monitor(self.primary_monitor.handle)
                        .map(|m| m.active_workspace);
                    if Some(ws_id) != active_ws {
                        self.switch_to(ws_id);
                    }
                }
                focus_window(hwnd);
                self.focused_hwnd = Some(hwnd);
                iced::Task::none()
            }
            Message::ToggleNativeTaskbar => {
                self.native_taskbar_hidden = !self.native_taskbar_hidden;
                self.watchdog.set_taskbar_hidden(self.native_taskbar_hidden);
                iced::Task::none()
            }
            Message::PlatformEvent(ev) => {
                match ev {
                    PlatformEvent::Hotkey(HotkeyAction::SwitchWorkspace(ws_id)) => {
                        self.switch_to(ws_id);
                    }
                    PlatformEvent::Hotkey(HotkeyAction::MoveFocusedToWorkspace(target_ws)) => {
                        self.sync_visible_windows();
                        if let Some(hwnd) = foreground_window().or(self.focused_hwnd) {
                            if self.window_index.contains_key(&hwnd) {
                                let diff = self.wm.move_window_to_workspace(
                                    self.primary_monitor.handle,
                                    hwnd,
                                    target_ws,
                                );
                                self.apply_cloak_diff(diff);
                            }
                        }
                    }
                    PlatformEvent::Hotkey(HotkeyAction::CyclePrevWorkspace) => {
                        self.sync_visible_windows();
                        let diff = self.wm.cycle_workspace(self.primary_monitor.handle, -1);
                        self.apply_cloak_diff(diff);
                    }
                    PlatformEvent::Hotkey(HotkeyAction::CycleNextWorkspace) => {
                        self.sync_visible_windows();
                        let diff = self.wm.cycle_workspace(self.primary_monitor.handle, 1);
                        self.apply_cloak_diff(diff);
                    }
                    PlatformEvent::WindowForeground(hwnd) => {
                        if self.window_index.contains_key(&hwnd) {
                            self.focused_hwnd = Some(hwnd);
                        } else {
                            self.sync_visible_windows();
                            if self.window_index.contains_key(&hwnd) {
                                self.focused_hwnd = Some(hwnd);
                            }
                        }
                    }
                    PlatformEvent::WindowShown(_) | PlatformEvent::WindowTitleChanged(_) => {
                        self.sync_visible_windows();
                    }
                    PlatformEvent::WindowDestroyed(hwnd) => {
                        self.window_index.remove(&hwnd);
                        self.wm.remove_window(hwnd);
                        if self.focused_hwnd == Some(hwnd) {
                            self.focused_hwnd = None;
                        }
                    }
                }
                iced::Task::none()
            }
            Message::TickClock => {
                self.clock_text = format_clock();
                iced::Task::none()
            }
            Message::Quit => {
                self.watchdog.restore_all();
                iced::exit()
            }
        }
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if id == self.dock_id {
            self.view_dock()
        } else {
            self.view_top_bar()
        }
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        // Left: Workspace Pills
        let mut ws_row = row![].spacing(5).align_y(Alignment::Center);
        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                let is_active = ws.id == mon.active_workspace;
                let label = if ws.windows.is_empty() {
                    ws.name.clone()
                } else {
                    format!("{} · {}", ws.name, ws.windows.len())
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

        // Center: Live Clock + Active Window Title
        let active_title = self
            .focused_hwnd
            .and_then(|h| self.window_index.get(&h))
            .map(|w| w.title.chars().take(28).collect::<String>())
            .unwrap_or_else(|| "Desktop".into());

        let center_row = row![
            text(self.clock_text.clone())
                .size(12)
                .color(Color::WHITE),
            text("·").size(12).color(Color::from_rgb8(110, 125, 145)),
            text(active_title)
                .size(12)
                .color(Color::from_rgb8(185, 198, 218)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        // Right: Native Taskbar Toggle + OS/DPI Badge + Quit
        let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
        let tb_label = if self.native_taskbar_hidden {
            "Show WinBar"
        } else {
            "Hide WinBar"
        };

        let right_row = row![
            text(format!(
                "Win{} {}%",
                if self.caps.build >= 22000 { "11" } else { "10" },
                dpi_pct
            ))
            .size(11)
            .color(Color::from_rgb8(150, 165, 185)),
            button(text(tb_label).size(11))
                .padding([3, 8])
                .style(pill_style(self.native_taskbar_hidden))
                .on_press(Message::ToggleNativeTaskbar),
            button(text("Quit").size(11))
                .padding([3, 8])
                .style(danger_pill_style)
                .on_press(Message::Quit),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let bar = row![
            ws_row,
            Space::with_width(Length::Fill),
            center_row,
            Space::with_width(Length::Fill),
            right_row,
        ]
        .padding([0, 12])
        .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(16, 20, 28, 0.90))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.14),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn view_dock(&self) -> Element<'_, Message> {
        let active_ws = self
            .wm
            .monitor(self.primary_monitor.handle)
            .map(|m| m.active_workspace)
            .unwrap_or(1);

        let mut dock_items = row![].spacing(8).align_y(Alignment::Center);

        // Collect all tracked windows sorted by workspace id, active workspace first
        let mut entries: Vec<(WorkspaceId, &NativeWindowInfo)> = Vec::new();
        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                for &hwnd in &ws.windows {
                    if let Some(info) = self.window_index.get(&hwnd) {
                        entries.push((ws.id, info));
                    }
                }
            }
        }
        entries.sort_by_key(|(ws_id, _)| (*ws_id != active_ws, *ws_id));

        if entries.is_empty() {
            dock_items = dock_items.push(
                text("No open apps — press Alt+1..4 to switch workspaces")
                    .size(12)
                    .color(Color::from_rgb8(150, 160, 178)),
            );
        } else {
            for (ws_id, info) in entries.into_iter().take(7) {
                let is_focused = self.focused_hwnd == Some(info.hwnd) && ws_id == active_ws;
                let in_active_ws = ws_id == active_ws;

                let short_name: String = info.title.chars().take(13).collect();
                let label = if in_active_ws {
                    short_name
                } else {
                    format!("[{ws_id}] {short_name}")
                };

                let dot_color = if is_focused {
                    Color::from_rgb8(96, 165, 250)
                } else if in_active_ws {
                    Color::from_rgba8(255, 255, 255, 0.80)
                } else {
                    Color::from_rgba8(255, 255, 255, 0.25)
                };

                let dot = container(Space::new(if is_focused { 16.0 } else { 5.0 }, 3.0))
                    .style(move |_theme: &Theme| container::Style {
                        background: Some(Background::Color(dot_color)),
                        border: Border {
                            radius: 2.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    });

                let item = column![
                    button(text(label).size(12))
                        .padding([5, 10])
                        .style(dock_item_style(is_focused, in_active_ws))
                        .on_press(Message::FocusOrSwitchWindow(info.hwnd)),
                    dot,
                ]
                .spacing(3)
                .align_x(Alignment::Center);

                dock_items = dock_items.push(item);
            }
        }

        container(dock_items)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding([4, 14])
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(18, 22, 32, 0.88))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.16),
                    width: 1.0,
                    radius: 16.0.into(),
                },
                ..Default::default()
            })
            .into()
    }
}

fn platform_event_stream() -> impl iced::futures::Stream<Item = PlatformEvent> {
    iced::stream::channel(128, |mut output| async move {
        let rx = spawn_platform_event_listener();
        // Blocking recv on a dedicated OS thread forwarding into async mpsc -> 0% idle CPU
        let (async_tx, mut async_rx) = iced::futures::channel::mpsc::channel(128);
        std::thread::spawn(move || {
            let mut tx = async_tx;
            while let Ok(ev) = rx.recv() {
                if tx.try_send(ev).is_err() {
                    // Drop burst events if UI is busy; never block Win32 hook thread
                }
            }
        });

        use iced::futures::StreamExt;
        while let Some(ev) = async_rx.next().await {
            let _ = output.send(ev).await;
        }
    })
}

fn format_clock() -> String {
    Local::now().format("%H:%M · %a %d %b").to_string()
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

fn dock_item_style(
    focused: bool,
    in_active_ws: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if focused {
            Color::from_rgba8(72, 132, 245, 0.85)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.22)
        } else if in_active_ws {
            Color::from_rgba8(255, 255, 255, 0.11)
        } else {
            Color::from_rgba8(255, 255, 255, 0.04)
        };
        let text_color = if in_active_ws {
            Color::WHITE
        } else {
            Color::from_rgb8(165, 175, 192)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, if focused { 0.40 } else { 0.10 }),
                width: 1.0,
                radius: 10.0.into(),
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

    iced::daemon(AetherShell::title, AetherShell::update, AetherShell::view)
        .subscription(AetherShell::subscription)
        .theme(AetherShell::theme)
        .run_with(AetherShell::boot)
}
