mod mission_control;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use iced::font::{Font, Weight};
use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named, Key};
use iced::widget::{button, column, container, image, row, text, text_input, Space};
use iced::window;
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Size, Subscription, Theme};
use tracing::{info, warn};

use mission_control::{
    compute_grid_layout, search_input_id, view_mission_control, GridLayout, MissionControlState,
    MC_WINDOW_TITLE,
};
use win32_platform::events::{
    cursor_position, foreground_window, is_fullscreen_game_active, spawn_platform_event_listener,
    HotkeyAction, PlatformEvent,
};
use win32_platform::icon::extract_app_icon_rgba;
use win32_platform::monitor::{enumerate_monitors, MonitorInfo, Rect};
use win32_platform::snapshot::capture_window_rgba;
use win32_platform::taskbar::{
    get_primary_work_area, set_native_taskbar_visible, set_primary_work_area,
};
use win32_platform::wallpaper::load_wallpaper_assets;
use win32_platform::window::{
    enumerate_app_windows, find_window_by_title, focus_window, is_tileable_window,
    position_tiled_window, set_window_bounds_physical, set_window_cloaked, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::tiling::{compute_master_stack_layout, TileRect};
use wm_core::{CloakDiff, LayoutMode, WorkspaceId, WorkspaceManager};

const MENU_BAR_TITLE: &str = "Macnux Pro — Menu Bar";
const DOCK_TITLE: &str = "Macnux Pro — Dock";
const CONTROL_CENTER_TITLE: &str = "Macnux Pro — Control Center";

const TOP_BAR_HEIGHT: f32 = 28.0;
const DOCK_HEIGHT: f32 = 66.0;
const DOCK_WINDOW_WIDTH: f32 = 820.0;
const DOCK_MARGIN_BOTTOM: f32 = 10.0;
const CONTROL_CENTER_W: f32 = 248.0;
const CONTROL_CENTER_H: f32 = 196.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Two-layer crash safety: pipes live cloak & taskbar state to `aether-watchdog.exe` AND
/// restores everything on Drop / panic in-process.
struct WatchdogClient {
    _child: Option<Child>,
    stdin: Option<ChildStdin>,
    cloaked: Arc<Mutex<HashSet<usize>>>,
    taskbar_hidden: Arc<Mutex<bool>>,
    original_work_area: Arc<Mutex<Option<Rect>>>,
}

impl WatchdogClient {
    fn spawn(orig_wa: Option<Rect>) -> Self {
        let cloaked = Arc::new(Mutex::new(HashSet::new()));
        let taskbar_hidden = Arc::new(Mutex::new(false));
        let original_work_area = Arc::new(Mutex::new(orig_wa));

        let panic_cloaked = Arc::clone(&cloaked);
        let panic_tb = Arc::clone(&taskbar_hidden);
        let panic_wa = Arc::clone(&original_work_area);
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
            if let Some(wa) = panic_wa.lock().ok().and_then(|g| *g) {
                set_primary_work_area(wa);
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

        let mut client = Self {
            _child: child,
            stdin,
            cloaked,
            taskbar_hidden,
            original_work_area,
        };
        if let Some(wa) = orig_wa {
            if let Some(stdin) = client.stdin.as_mut() {
                let _ = writeln!(
                    stdin,
                    "WORKAREA {},{},{},{}",
                    wa.left, wa.top, wa.right, wa.bottom
                );
                let _ = stdin.flush();
            }
        }
        client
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
        if let Some(wa) = self.original_work_area.lock().ok().and_then(|g| *g) {
            set_primary_work_area(wa);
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
    TopBarOpened,
    DockOpened,
    ControlCenterOpened,
    MissionControlOpened,
    ToggleMissionControl,
    CloseOverlays,
    ToggleControlCenter,
    McFilterWorkspace(Option<WorkspaceId>),
    McSearchChanged(String),
    McSearchSubmit,
    McSelectWindow(usize),
    SwitchWorkspace(WorkspaceId),
    CreateWorkspace,
    ToggleActiveTiling,
    ToggleHotCorner,
    HotCornerTick,
    ActivateDockApp(String),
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
    control_center_id: Option<window::Id>,
    mission_control_id: Option<window::Id>,
    mc_state: MissionControlState,
    mc_layout: GridLayout,
    original_work_area: Rect,
    snapshots: HashMap<usize, image::Handle>,
    app_icons: HashMap<String, image::Handle>,
    blurred_wallpaper: Option<image::Handle>,
    space_wallpaper: Option<image::Handle>,
    wm: WorkspaceManager,
    window_index: HashMap<usize, NativeWindowInfo>,
    focused_hwnd: Option<usize>,
    clock_text: String,
    native_taskbar_hidden: bool,
    hot_corner_enabled: bool,
    hot_corner_dwell_ticks: u8,
    hot_corner_latched: bool,
    watchdog: WatchdogClient,
}

impl AetherShell {
    fn boot() -> (Self, iced::Task<Message>) {
        let caps = PlatformCapabilities::detect();
        let primary = primary_monitor();
        let original_work_area = get_primary_work_area().unwrap_or(primary.work_area);
        let watchdog = WatchdogClient::spawn(Some(original_work_area));

        // Load real Windows desktop wallpaper once for macOS Mission Control & Spaces Strip
        let (blurred_wallpaper, space_wallpaper) = match load_wallpaper_assets() {
            Some(wp) => (
                Some(image::Handle::from_rgba(
                    wp.blurred_backdrop.width,
                    wp.blurred_backdrop.height,
                    wp.blurred_backdrop.rgba,
                )),
                Some(image::Handle::from_rgba(
                    wp.space_preview.width,
                    wp.space_preview.height,
                    wp.space_preview.rgba,
                )),
            ),
            None => (None, None),
        };

        // Edge-to-edge 28px macOS Menu Bar
        let top_width = primary.logical_width();
        let top_x = primary.logical_left();
        let top_y = primary.logical_top();

        // Centered Liquid Glass Dock window positioned cleanly above work_area bottom
        let dock_w = DOCK_WINDOW_WIDTH.min((primary.logical_width() - 32.0).max(480.0));
        let dock_x = primary.logical_left() + (primary.logical_width() - dock_w) / 2.0;
        let work_bottom_logical = primary.work_area.bottom as f32 / primary.scale_factor;
        let dock_y = work_bottom_logical - DOCK_HEIGHT - DOCK_MARGIN_BOTTOM;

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
            control_center_id: None,
            mission_control_id: None,
            mc_state: MissionControlState::default(),
            mc_layout: GridLayout {
                cols: 1,
                slot_w: 320.0,
                slot_h: 200.0,
                slots: Vec::new(),
            },
            original_work_area,
            snapshots: HashMap::new(),
            app_icons: HashMap::new(),
            blurred_wallpaper,
            space_wallpaper,
            wm,
            window_index: HashMap::new(),
            focused_hwnd: foreground_window(),
            clock_text: format_clock(),
            native_taskbar_hidden: false,
            hot_corner_enabled: true,
            hot_corner_dwell_ticks: 0,
            hot_corner_latched: false,
            watchdog,
        };
        app.sync_visible_windows();

        let task = iced::Task::batch([
            open_top.map(|_| Message::TopBarOpened),
            open_dock.map(|_| Message::DockOpened),
        ]);
        (app, task)
    }

    fn title(&self, id: window::Id) -> String {
        if id == self.top_bar_id {
            MENU_BAR_TITLE.into()
        } else if id == self.dock_id {
            DOCK_TITLE.into()
        } else if self.control_center_id == Some(id) {
            CONTROL_CENTER_TITLE.into()
        } else if self.mission_control_id == Some(id) {
            MC_WINDOW_TITLE.into()
        } else {
            "Macnux Pro".into()
        }
    }

    fn theme(&self, _id: window::Id) -> Theme {
        Theme::Dark
    }

    fn subscription(&self) -> Subscription<Message> {
        let clock = iced::time::every(Duration::from_secs(1)).map(|_| Message::TickClock);
        let events = Subscription::run(platform_event_stream).map(Message::PlatformEvent);
        // Listen BEFORE/REGARDLESS of `Status::Captured` so `Esc` ALWAYS closes Mission Control
        // even when the Spotlight `text_input` has active keyboard focus!
        let esc = iced::event::listen_with(|event, _status, _window_id| {
            if let iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            }) = event
            {
                Some(Message::CloseOverlays)
            } else {
                None
            }
        });
        if self.hot_corner_enabled {
            let hc = iced::time::every(Duration::from_millis(120)).map(|_| Message::HotCornerTick);
            Subscription::batch([clock, events, esc, hc])
        } else {
            Subscription::batch([clock, events, esc])
        }
    }

    /// Tiles all eligible windows in the active workspace if COSMIC Auto-Tiling is enabled for it.
    fn retile_active_workspace(&self) {
        if self.wm.active_layout(self.primary_monitor.handle) != LayoutMode::AutoTile {
            return;
        }
        let Some(ws) = self
            .wm
            .monitor(self.primary_monitor.handle)
            .and_then(|m| m.active())
        else {
            return;
        };

        let tileable: Vec<usize> = ws
            .windows
            .iter()
            .copied()
            .filter(|&h| is_tileable_window(h))
            .collect();
        if tileable.is_empty() {
            return;
        }

        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let bar_h_phys = (TOP_BAR_HEIGHT * scale).round() as i32;
        let dock_h_phys = ((DOCK_HEIGHT + DOCK_MARGIN_BOTTOM) * scale).round() as i32;
        let active_bottom = if self.native_taskbar_hidden {
            b.bottom
        } else {
            self.original_work_area.bottom
        };

        let area = TileRect {
            left: b.left,
            top: b.top + bar_h_phys,
            right: b.right,
            bottom: (active_bottom - dock_h_phys).max(b.top + bar_h_phys + 240),
        };
        let outer_gap = (10.0 * scale).round() as i32;
        let inner_gap = (8.0 * scale).round() as i32;

        for (hwnd, r) in compute_master_stack_layout(area, &tileable, outer_gap, inner_gap) {
            position_tiled_window(
                hwnd,
                Rect {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                },
            );
        }
    }

    fn count_grouped_apps(&self) -> usize {
        let mut ids: HashSet<&str> = HashSet::new();
        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                for &hwnd in &ws.windows {
                    if let Some(info) = self.window_index.get(&hwnd) {
                        ids.insert(info.app_id.as_str());
                    }
                }
            }
        }
        ids.len().min(12)
    }

    /// Computes and applies exact physical-pixel bounds for the Dock `HWND` so:
    /// 1. It is dead-center horizontally on the physical monitor (fixing winit 125% DPI offset).
    /// 2. Its window width hugs the grouped icons tightly (no wide invisible rectangle).
    /// 3. It drops flush to the bottom edge when Windows Taskbar is hidden.
    fn sync_dock_physical_bounds(&self) {
        let Some(hwnd) = find_window_by_title(DOCK_TITLE) else {
            return;
        };
        let scale = self.primary_monitor.scale_factor;
        let n_apps = self.count_grouped_apps();
        // Each icon slot is 46px + 8px gap; plus divider (17px) + Mission Control icon (46px) + capsule padding (32px)
        let logical_w = ((n_apps as f32 * 54.0) + 96.0).max(150.0);
        let phys_w = (logical_w * scale).round() as i32;
        let phys_h = (DOCK_HEIGHT * scale).round() as i32;

        let bounds = self.primary_monitor.bounds;
        let left = bounds.left + (bounds.width() - phys_w) / 2;
        let active_bottom = if self.native_taskbar_hidden {
            bounds.bottom
        } else {
            self.original_work_area.bottom
        };
        let margin_phys = (DOCK_MARGIN_BOTTOM * scale).round() as i32;
        let top = active_bottom - phys_h - margin_phys;

        set_window_bounds_physical(
            hwnd,
            Rect {
                left,
                top,
                right: left + phys_w,
                bottom: top + phys_h,
            },
            false,
        );
    }

    fn sync_work_area(&self) {
        let bar_h_phys = (TOP_BAR_HEIGHT * self.primary_monitor.scale_factor).round() as i32;
        let bounds = self.primary_monitor.bounds;
        let bottom = if self.native_taskbar_hidden {
            bounds.bottom
        } else {
            self.original_work_area.bottom
        };
        set_primary_work_area(Rect {
            left: bounds.left,
            top: bounds.top + bar_h_phys,
            right: bounds.right,
            bottom,
        });
    }

    fn ensure_app_icon_cached(&mut self, info: &NativeWindowInfo) {
        if self.app_icons.contains_key(&info.app_id) {
            return;
        }
        if let Some(ref exe) = info.exe_path {
            if let Some(icon) = extract_app_icon_rgba(exe, 96) {
                self.app_icons.insert(
                    info.app_id.clone(),
                    image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                );
            }
        }
    }

    fn sync_visible_windows(&mut self) {
        let discovered = enumerate_app_windows();
        let active_handles: HashSet<usize> = discovered.iter().map(|w| w.hwnd).collect();

        for w in discovered {
            self.ensure_app_icon_cached(&w);
            let hwnd = w.hwnd;
            let on_primary = w.monitor_handle == self.primary_monitor.handle;
            let is_cloaked = w.is_cloaked;
            self.window_index.insert(hwnd, w);

            if on_primary && !is_cloaked {
                self.wm.register_window(self.primary_monitor.handle, hwnd);
            }
        }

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
            self.snapshots.remove(&hwnd);
            self.wm.remove_window(hwnd);
        }
        self.sync_dock_physical_bounds();
    }

    fn cache_snapshot_for(&mut self, hwnd: usize) {
        if let Some(snap) = capture_window_rgba(hwnd, 480) {
            self.snapshots.insert(
                hwnd,
                image::Handle::from_rgba(snap.width, snap.height, snap.rgba),
            );
        }
    }

    fn apply_cloak_diff(&mut self, diff: CloakDiff) {
        for hwnd in &diff.to_cloak {
            self.cache_snapshot_for(*hwnd);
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
        self.retile_active_workspace();
    }

    fn focus_or_switch_window(&mut self, hwnd: usize) {
        if let Some(ws_id) = self.wm.workspace_of_window(self.primary_monitor.handle, hwnd) {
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
    }

    fn refresh_mission_control_layout(&mut self) {
        let app_id_filter = self.mc_state.filter_app.as_ref().map(|(id, _)| id.as_str());
        self.mc_layout = compute_grid_layout(
            &self.primary_monitor,
            &self.wm,
            &self.window_index,
            self.mc_state.filter_workspace,
            app_id_filter,
            &self.mc_state.search_query,
        );
        if self.mission_control_id.is_some() {
            self.mc_state.sync_live_thumbnails(&self.mc_layout);
        }
    }

    fn open_mission_control(&mut self, filter_app: Option<(String, String)>) -> iced::Task<Message> {
        if self.mission_control_id.is_some() {
            return self.close_mission_control();
        }
        let close_cc = self.close_control_center();
        self.sync_visible_windows();
        let active_ws = self
            .wm
            .monitor(self.primary_monitor.handle)
            .map(|m| m.active_workspace)
            .unwrap_or(1);
        self.mc_state.reset(active_ws, filter_app);
        let app_id_filter = self.mc_state.filter_app.as_ref().map(|(id, _)| id.as_str());
        self.mc_layout = compute_grid_layout(
            &self.primary_monitor,
            &self.wm,
            &self.window_index,
            self.mc_state.filter_workspace,
            app_id_filter,
            &self.mc_state.search_query,
        );

        let (mc_id, open_task) = window::open(window::Settings {
            size: Size::new(
                self.primary_monitor.logical_width(),
                self.primary_monitor.logical_height(),
            ),
            position: window::Position::Specific(Point::new(
                self.primary_monitor.logical_left(),
                self.primary_monitor.logical_top(),
            )),
            visible: false,
            decorations: false,
            transparent: false,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });
        self.mission_control_id = Some(mc_id);
        iced::Task::batch([close_cc, open_task.map(|_| Message::MissionControlOpened)])
    }

    fn close_mission_control(&mut self) -> iced::Task<Message> {
        self.mc_state.popups.clear();
        self.mc_state.overlay_hwnd = None;
        if let Some(mc_id) = self.mission_control_id.take() {
            window::close(mc_id)
        } else {
            iced::Task::none()
        }
    }

    fn toggle_control_center(&mut self) -> iced::Task<Message> {
        if self.control_center_id.is_some() {
            return self.close_control_center();
        }
        let cc_x = self.primary_monitor.logical_left() + self.primary_monitor.logical_width()
            - CONTROL_CENTER_W
            - 14.0;
        let cc_y = self.primary_monitor.logical_top() + TOP_BAR_HEIGHT + 22.0;

        let (cc_id, open_task) = window::open(window::Settings {
            size: Size::new(CONTROL_CENTER_W, CONTROL_CENTER_H),
            position: window::Position::Specific(Point::new(cc_x, cc_y)),
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });
        self.control_center_id = Some(cc_id);
        open_task.map(|_| Message::ControlCenterOpened)
    }

    fn close_control_center(&mut self) -> iced::Task<Message> {
        if let Some(cc_id) = self.control_center_id.take() {
            window::close(cc_id)
        } else {
            iced::Task::none()
        }
    }

    fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::TopBarOpened => {
                if let Some(hwnd) = find_window_by_title(MENU_BAR_TITLE) {
                    let bar_h_phys =
                        (TOP_BAR_HEIGHT * self.primary_monitor.scale_factor).round() as i32;
                    let b = self.primary_monitor.bounds;
                    set_window_bounds_physical(
                        hwnd,
                        Rect {
                            left: b.left,
                            top: b.top,
                            right: b.right,
                            bottom: b.top + bar_h_phys,
                        },
                        false,
                    );
                }
                self.sync_work_area();
                iced::Task::none()
            }
            Message::DockOpened => {
                self.sync_dock_physical_bounds();
                iced::Task::none()
            }
            Message::ControlCenterOpened => {
                if let Some(hwnd) = find_window_by_title(CONTROL_CENTER_TITLE) {
                    let scale = self.primary_monitor.scale_factor;
                    let b = self.primary_monitor.bounds;
                    let bar_h_phys = (TOP_BAR_HEIGHT * scale).round() as i32;
                    let cc_w_phys = (CONTROL_CENTER_W * scale).round() as i32;
                    let cc_h_phys = (CONTROL_CENTER_H * scale).round() as i32;
                    let margin_r = (10.0 * scale).round() as i32;
                    let gap_top = (8.0 * scale).round() as i32;
                    let left = b.right - cc_w_phys - margin_r;
                    let top = b.top + bar_h_phys + gap_top;
                    set_window_bounds_physical(
                        hwnd,
                        Rect {
                            left,
                            top,
                            right: left + cc_w_phys,
                            bottom: top + cc_h_phys,
                        },
                        true,
                    );
                }
                iced::Task::none()
            }
            Message::MissionControlOpened => {
                self.mc_state.bind_overlay_hwnd();
                if let Some(mc_hwnd) = self.mc_state.overlay_hwnd {
                    set_window_bounds_physical(mc_hwnd, self.primary_monitor.bounds, true);
                }
                self.refresh_mission_control_layout();
                text_input::focus(search_input_id())
            }
            Message::ToggleMissionControl => self.open_mission_control(None),
            Message::ToggleControlCenter => self.toggle_control_center(),
            Message::ToggleActiveTiling => {
                self.sync_visible_windows();
                let mode = self.wm.toggle_active_layout(self.primary_monitor.handle);
                if mode == LayoutMode::AutoTile {
                    self.retile_active_workspace();
                }
                iced::Task::none()
            }
            Message::ToggleHotCorner => {
                self.hot_corner_enabled = !self.hot_corner_enabled;
                self.hot_corner_dwell_ticks = 0;
                self.hot_corner_latched = false;
                iced::Task::none()
            }
            Message::HotCornerTick => {
                if let Some((cx, cy)) = cursor_position() {
                    let b = self.primary_monitor.bounds;
                    let in_corner = cx <= b.left + 4 && cy <= b.top + 4;
                    if in_corner {
                        if !self.hot_corner_latched && !is_fullscreen_game_active() {
                            self.hot_corner_dwell_ticks =
                                self.hot_corner_dwell_ticks.saturating_add(1);
                            if self.hot_corner_dwell_ticks >= 2 {
                                self.hot_corner_latched = true;
                                self.hot_corner_dwell_ticks = 0;
                                return self.open_mission_control(None);
                            }
                        }
                    } else {
                        self.hot_corner_dwell_ticks = 0;
                        if cx > b.left + 28 || cy > b.top + 28 {
                            self.hot_corner_latched = false;
                        }
                    }
                }
                iced::Task::none()
            }
            Message::CloseOverlays => {
                let t1 = self.close_mission_control();
                let t2 = self.close_control_center();
                iced::Task::batch([t1, t2])
            }
            Message::McFilterWorkspace(ws_opt) => {
                self.mc_state.filter_workspace = ws_opt;
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McSearchChanged(query) => {
                self.mc_state.search_query = query;
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McSearchSubmit => {
                if let Some(first_hwnd) = self.mc_layout.slots.first().map(|s| s.hwnd) {
                    let close_task = self.close_mission_control();
                    self.focus_or_switch_window(first_hwnd);
                    close_task
                } else {
                    self.close_mission_control()
                }
            }
            Message::McSelectWindow(hwnd) => {
                let close_task = self.close_mission_control();
                self.focus_or_switch_window(hwnd);
                close_task
            }
            Message::SwitchWorkspace(ws_id) => {
                self.switch_to(ws_id);
                if self.mission_control_id.is_some() {
                    self.mc_state.filter_workspace = Some(ws_id);
                    self.refresh_mission_control_layout();
                }
                iced::Task::none()
            }
            Message::CreateWorkspace => {
                self.sync_visible_windows();
                if let Some(new_id) = self.wm.create_workspace(self.primary_monitor.handle) {
                    let diff = self
                        .wm
                        .switch_workspace(self.primary_monitor.handle, new_id);
                    self.apply_cloak_diff(diff);
                    if self.mission_control_id.is_some() {
                        self.mc_state.filter_workspace = Some(new_id);
                        self.refresh_mission_control_layout();
                    }
                }
                iced::Task::none()
            }
            Message::ActivateDockApp(app_id) => {
                // App Grouping click behavior: collect all windows of this app; if already focused
                // on one of them, cycle to the next window of that app!
                let mut matching: Vec<usize> = Vec::new();
                if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
                    for ws in &mon.workspaces {
                        for &hwnd in &ws.windows {
                            if self
                                .window_index
                                .get(&hwnd)
                                .is_some_and(|w| w.app_id == app_id)
                            {
                                matching.push(hwnd);
                            }
                        }
                    }
                }
                if !matching.is_empty() {
                    let target = match self
                        .focused_hwnd
                        .and_then(|f| matching.iter().position(|&h| h == f))
                    {
                        Some(idx) => matching[(idx + 1) % matching.len()],
                        None => matching[0],
                    };
                    self.focus_or_switch_window(target);
                }
                iced::Task::none()
            }
            Message::ToggleNativeTaskbar => {
                self.native_taskbar_hidden = !self.native_taskbar_hidden;
                self.watchdog.set_taskbar_hidden(self.native_taskbar_hidden);
                self.sync_work_area();
                self.sync_dock_physical_bounds();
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
                    PlatformEvent::Hotkey(HotkeyAction::ToggleMissionControl) => {
                        return self.open_mission_control(None);
                    }
                    PlatformEvent::Hotkey(HotkeyAction::ToggleAppExpose) => {
                        self.sync_visible_windows();
                        let focused = foreground_window().or(self.focused_hwnd);
                        let app_filter = focused
                            .and_then(|h| self.window_index.get(&h))
                            .map(|w| (w.app_id.clone(), w.app_name.clone()));
                        return self.open_mission_control(app_filter);
                    }
                    PlatformEvent::Hotkey(HotkeyAction::ToggleTiling) => {
                        self.sync_visible_windows();
                        let mode = self.wm.toggle_active_layout(self.primary_monitor.handle);
                        if mode == LayoutMode::AutoTile {
                            self.retile_active_workspace();
                        }
                    }
                    PlatformEvent::WindowForeground(hwnd) => {
                        if self.window_index.contains_key(&hwnd) {
                            self.focused_hwnd = Some(hwnd);
                            self.cache_snapshot_for(hwnd);
                        } else {
                            self.sync_visible_windows();
                            if self.window_index.contains_key(&hwnd) {
                                self.focused_hwnd = Some(hwnd);
                                self.cache_snapshot_for(hwnd);
                            }
                        }
                    }
                    PlatformEvent::WindowShown(_) => {
                        self.sync_visible_windows();
                        self.retile_active_workspace();
                    }
                    PlatformEvent::WindowTitleChanged(_) => {
                        self.sync_visible_windows();
                    }
                    PlatformEvent::WindowDestroyed(hwnd) => {
                        self.window_index.remove(&hwnd);
                        self.snapshots.remove(&hwnd);
                        self.wm.remove_window(hwnd);
                        if self.focused_hwnd == Some(hwnd) {
                            self.focused_hwnd = None;
                        }
                        self.sync_dock_physical_bounds();
                        self.retile_active_workspace();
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
        if self.mission_control_id == Some(id) {
            view_mission_control(
                &self.wm,
                self.primary_monitor.handle,
                &self.mc_state,
                &self.mc_layout,
                &self.snapshots,
                &self.app_icons,
                self.blurred_wallpaper.as_ref(),
                self.space_wallpaper.as_ref(),
                Message::McFilterWorkspace,
                Message::CreateWorkspace,
                Message::McSearchChanged,
                Message::McSearchSubmit,
                Message::McSelectWindow,
                Message::CloseOverlays,
            )
        } else if self.control_center_id == Some(id) {
            self.view_control_center()
        } else if id == self.dock_id {
            self.view_dock()
        } else {
            self.view_menu_bar()
        }
    }

    /// Authentic macOS Sequoia / Tahoe 28px edge-to-edge Menu Bar
    fn view_menu_bar(&self) -> Element<'_, Message> {
        let active_app_name = self
            .focused_hwnd
            .and_then(|h| self.window_index.get(&h))
            .map(|w| w.app_name.clone())
            .unwrap_or_else(|| "Finder".into());

        // Left: Crisp vector brand mark + Bold Active App Name + Minimal Spaces Indicator
        let brand_mark = container(Space::new(11.0, 11.0)).style(|_theme: &Theme| {
            container::Style {
                background: Some(Background::Color(Color::WHITE)),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.45),
                    width: 1.5,
                    radius: 5.5.into(),
                },
                ..Default::default()
            }
        });

        let mut left = row![
            button(brand_mark)
                .padding([5, 8])
                .style(menu_item_style(self.control_center_id.is_some()))
                .on_press(Message::ToggleControlCenter),
            text(active_app_name)
                .size(13)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
            Space::with_width(Length::Fixed(10.0)),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                let is_active = ws.id == mon.active_workspace;
                left = left.push(
                    button(text(ws.name.clone()).size(11).font(if is_active {
                        FONT_SEMIBOLD
                    } else {
                        Font::DEFAULT
                    }))
                    .padding([1, 7])
                    .style(space_dot_style(is_active))
                    .on_press(Message::SwitchWorkspace(ws.id)),
                );
            }
        }

        // Right: COSMIC Per-Workspace Tile Toggle + Mission Control + Control Center + macOS Clock
        let is_tiled = self.wm.active_layout(self.primary_monitor.handle) == LayoutMode::AutoTile;
        let tile_label = if is_tiled { "Tile: ON" } else { "Float" };

        let right = row![
            button(text(tile_label).size(11).font(if is_tiled {
                FONT_SEMIBOLD
            } else {
                Font::DEFAULT
            }))
            .padding([2, 8])
            .style(if is_tiled {
                tile_active_style
            } else {
                tile_inactive_style
            })
            .on_press(Message::ToggleActiveTiling),
            button(text("Mission Control").size(12))
                .padding([2, 8])
                .style(menu_item_style(self.mission_control_id.is_some()))
                .on_press(Message::ToggleMissionControl),
            button(text("Controls").size(12))
                .padding([2, 8])
                .style(menu_item_style(self.control_center_id.is_some()))
                .on_press(Message::ToggleControlCenter),
            Space::with_width(Length::Fixed(4.0)),
            text(self.clock_text.clone())
                .size(12)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let bar = row![left, Space::with_width(Length::Fill), right]
            .padding([0, 14])
            .align_y(Alignment::Center);

        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(18, 20, 28, 0.78))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.10),
                    width: 0.5,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// macOS Control Center Glass Popover (tucks away settings & Quit cleanly!)
    fn view_control_center(&self) -> Element<'_, Message> {
        let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
        let os_info = format!(
            "Windows {} · {}% DPI",
            if self.caps.build >= 22000 { "11" } else { "10" },
            dpi_pct
        );

        let tb_label = if self.native_taskbar_hidden {
            "Windows Taskbar: Hidden"
        } else {
            "Hide Windows Taskbar"
        };
        let hc_label = if self.hot_corner_enabled {
            "Hot Corner (Top-Left): ON"
        } else {
            "Hot Corner (Top-Left): OFF"
        };

        let content = column![
            row![
                text("Control Center")
                    .size(13)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
                Space::with_width(Length::Fill),
                text(os_info)
                    .size(11)
                    .color(Color::from_rgba8(200, 210, 228, 0.65)),
            ]
            .align_y(Alignment::Center),
            button(text(tb_label).size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_tile_style(self.native_taskbar_hidden))
                .on_press(Message::ToggleNativeTaskbar),
            button(text(hc_label).size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_tile_style(self.hot_corner_enabled))
                .on_press(Message::ToggleHotCorner),
            button(text("Quit Macnux Pro").size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_danger_tile_style)
                .on_press(Message::Quit),
        ]
        .spacing(9)
        .padding(14);

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(24, 28, 38, 0.92))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.22),
                    width: 1.0,
                    radius: 16.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// Authentic macOS Liquid Glass Icon-Only Dock with App Grouping
    fn view_dock(&self) -> Element<'_, Message> {
        let active_ws = self
            .wm
            .monitor(self.primary_monitor.handle)
            .map(|m| m.active_workspace)
            .unwrap_or(1);

        // Group open windows by `app_id` so 3 Chrome windows = 1 crisp Chrome icon on the Dock!
        struct DockGroup<'a> {
            app_id: String,
            app_name: &'a str,
            in_active_ws: bool,
            is_focused: bool,
            count: usize,
        }
        let mut grouped: BTreeMap<String, DockGroup<'_>> = BTreeMap::new();

        if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
            for ws in &mon.workspaces {
                for &hwnd in &ws.windows {
                    if let Some(info) = self.window_index.get(&hwnd) {
                        let entry = grouped.entry(info.app_id.clone()).or_insert(DockGroup {
                            app_id: info.app_id.clone(),
                            app_name: &info.app_name,
                            in_active_ws: false,
                            is_focused: false,
                            count: 0,
                        });
                        entry.count += 1;
                        if ws.id == active_ws {
                            entry.in_active_ws = true;
                            if self.focused_hwnd == Some(hwnd) {
                                entry.is_focused = true;
                            }
                        }
                    }
                }
            }
        }

        let mut icons_row = row![].spacing(8).align_y(Alignment::Center);

        for group in grouped.into_values().take(12) {
            let icon_widget: Element<'_, Message> =
                if let Some(handle) = self.app_icons.get(&group.app_id) {
                    image(handle.clone())
                        .width(Length::Fixed(40.0))
                        .height(Length::Fixed(40.0))
                        .into()
                } else {
                    let monogram: String = group.app_name.chars().take(2).collect();
                    container(
                        text(monogram)
                            .size(15)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .width(Length::Fixed(40.0))
                    .height(Length::Fixed(40.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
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

            let dot_color = if group.is_focused {
                Color::from_rgb8(10, 132, 255)
            } else if group.in_active_ws {
                Color::from_rgba8(255, 255, 255, 0.90)
            } else {
                Color::from_rgba8(255, 255, 255, 0.30)
            };

            let dot_w = if group.count > 1 { 10.0 } else { 4.0 };
            let dot = container(Space::new(dot_w, 4.0)).style(move |_theme: &Theme| {
                container::Style {
                    background: Some(Background::Color(dot_color)),
                    border: Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            });

            let icon_btn = button(icon_widget)
                .padding(3)
                .style(dock_icon_btn_style(group.is_focused))
                .on_press(Message::ActivateDockApp(group.app_id));

            icons_row = icons_row.push(
                column![icon_btn, dot]
                    .spacing(2)
                    .align_x(Alignment::Center),
            );
        }

        // Authentic macOS Dock vertical separator + crisp 2x2 Mission Control vector icon
        let divider = container(Space::new(1.0, 34.0)).style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
            ..Default::default()
        });

        let tile_sq = |alpha: f32| {
            container(Space::new(11.0, 9.0)).style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
                border: Border {
                    radius: 2.5.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let mc_grid_glyph = container(
            column![
                row![tile_sq(0.95), tile_sq(0.65)].spacing(3),
                row![tile_sq(0.65), tile_sq(0.95)].spacing(3),
            ]
            .spacing(3),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(40.0))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(10, 132, 255, 0.30))),
            border: Border {
                color: Color::from_rgba8(10, 132, 255, 0.65),
                width: 1.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        });

        let mc_icon = button(mc_grid_glyph)
            .padding(3)
            .style(dock_icon_btn_style(self.mission_control_id.is_some()))
            .on_press(Message::ToggleMissionControl);

        icons_row = icons_row.push(divider).push(
            column![mc_icon, Space::new(4.0, 4.0)]
                .spacing(2)
                .align_x(Alignment::Center),
        );

        // Hug-content Liquid Glass capsule centered inside transparent Dock window
        let glass_capsule = container(icons_row)
            .width(Length::Shrink)
            .padding([6, 14])
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(24, 28, 38, 0.78))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.26),
                    width: 1.0,
                    radius: 20.0.into(),
                },
                ..Default::default()
            });

        container(glass_capsule)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    }
}

fn platform_event_stream() -> impl iced::futures::Stream<Item = PlatformEvent> {
    iced::stream::channel(128, |mut output| async move {
        let rx = spawn_platform_event_listener();
        let (async_tx, mut async_rx) = iced::futures::channel::mpsc::channel(128);
        std::thread::spawn(move || {
            let mut tx = async_tx;
            while let Ok(ev) = rx.recv() {
                let _ = tx.try_send(ev);
            }
        });

        use iced::futures::StreamExt;
        while let Some(ev) = async_rx.next().await {
            let _ = output.send(ev).await;
        }
    })
}

fn format_clock() -> String {
    Local::now().format("%a %b %d  %H:%M").to_string()
}

fn tile_active_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgb8(30, 148, 255)
    } else {
        Color::from_rgb8(10, 132, 255)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            radius: 5.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn tile_inactive_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 255, 255, 0.14)
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::from_rgba8(220, 228, 242, 0.80),
        border: Border {
            radius: 5.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn menu_item_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Color::from_rgba8(255, 255, 255, 0.20)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.14)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: 5.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn space_dot_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Color::from_rgba8(255, 255, 255, 0.24)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.14)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active {
                Color::WHITE
            } else {
                Color::from_rgba8(220, 226, 238, 0.65)
            },
            border: Border {
                radius: 5.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn dock_icon_btn_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if matches!(status, button::Status::Hovered) {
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
                radius: 12.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn cc_tile_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            Color::from_rgb8(10, 132, 255)
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgba8(255, 255, 255, 0.18)
        } else {
            Color::from_rgba8(255, 255, 255, 0.10)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: Color::WHITE,
            border: Border {
                radius: 10.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn cc_danger_tile_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = if matches!(status, button::Status::Hovered) {
        Color::from_rgba8(255, 69, 58, 0.90) // Apple macOS System Red
    } else {
        Color::from_rgba8(255, 69, 58, 0.25)
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::WHITE,
        border: Border {
            color: Color::from_rgba8(255, 69, 58, 0.45),
            width: 1.0,
            radius: 10.0.into(),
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
            bounds: Rect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_area: Rect {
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
        .style(|_state, _theme| iced::daemon::Appearance {
            background_color: Color::TRANSPARENT,
            text_color: Color::WHITE,
        })
        .run_with(AetherShell::boot)
}
