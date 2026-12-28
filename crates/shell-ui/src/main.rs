mod mission_control;
mod settings_view;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
use settings_view::{
    view_settings, SettingsMsg, SettingsTab, SETTINGS_H, SETTINGS_W, SETTINGS_WINDOW_TITLE,
};
use win32_platform::events::{
    cursor_position, foreground_window, is_fullscreen_game_active, spawn_platform_event_listener,
    HotkeyAction, PlatformEvent,
};
use win32_platform::icon::extract_app_icon_rgba;
use win32_platform::monitor::{enumerate_monitors, MonitorInfo, Rect};
use win32_platform::snapshot::capture_window_rgba;
use win32_platform::taskbar::{
    get_primary_work_area, set_native_taskbar_visible, set_primary_work_area, AppBarRegistration,
    BarEdge,
};
use win32_platform::wallpaper::load_wallpaper_assets;
use win32_platform::window::{
    apply_rounded_window_region, clear_window_region, enumerate_app_windows, focus_window,
    is_tileable_window, is_window_overlapping_rect, position_tiled_window,
    reflow_maximized_windows, set_shell_window_visible, set_window_bounds_physical,
    set_window_cloaked, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::settings::{DockAvoidance, DockPosition, ShellSettings};
use wm_core::tiling::{compute_master_stack_layout, TileRect};
use wm_core::{CloakDiff, LayoutMode, WorkspaceId, WorkspaceManager};

const MENU_BAR_TITLE: &str = "Macnux Pro — Menu Bar";
const DOCK_TITLE: &str = "Macnux Pro — Dock";
const CONTROL_CENTER_TITLE: &str = "Macnux Pro — Control Center";

const BAR_FLOAT_MARGIN_X: f32 = 10.0;
const BAR_FLOAT_MARGIN_TOP: f32 = 6.0;
const DOCK_EDGE_MARGIN: f32 = 8.0;
const CONTROL_CENTER_W: f32 = 256.0;
const CONTROL_CENTER_H: f32 = 232.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Two-layer crash safety: pipes live cloak, taskbar & work-area state to `aether-watchdog.exe`
/// AND restores everything on Drop / panic in-process.
struct WatchdogClient {
    _child: Option<Child>,
    stdin: Option<ChildStdin>,
    cloaked: Arc<Mutex<HashSet<usize>>>,
    taskbar_hidden: Arc<Mutex<bool>>,
    original_work_area: Arc<Mutex<Option<Rect>>>,
    primary_monitor_handle: usize,
}

impl WatchdogClient {
    fn spawn(orig_wa: Option<Rect>, primary_monitor_handle: usize) -> Self {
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
            primary_monitor_handle,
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
            reflow_maximized_windows(self.primary_monitor_handle, wa);
        }
    }
}

impl Drop for WatchdogClient {
    fn drop(&mut self) {
        self.restore_all();
    }
}

fn extract_win32_hwnd(handle: raw_window_handle::WindowHandle<'_>) -> Option<usize> {
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(h) => Some(h.hwnd.get() as usize),
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum Message {
    TopBarOpened(Option<usize>),
    DockReady,
    DockOpened(Option<usize>),
    ControlCenterOpened(Option<usize>),
    SettingsOpened(Option<usize>),
    MissionControlOpened(Option<usize>),
    ToggleMissionControl,
    ToggleSettings,
    CloseOverlays,
    ToggleControlCenter,
    Settings(SettingsMsg),
    McFilterWorkspace(Option<WorkspaceId>),
    McSearchChanged(String),
    McSearchSubmit,
    McSelectWindow(usize),
    SwitchWorkspace(WorkspaceId),
    CreateWorkspace,
    ToggleActiveTiling,
    UiPollTick,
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
    top_bar_hwnd: Option<usize>,
    dock_id: window::Id,
    dock_hwnd: Option<usize>,
    control_center_id: Option<window::Id>,
    settings_id: Option<window::Id>,
    settings_tab: SettingsTab,
    settings: ShellSettings,
    settings_dirty_at: Option<Instant>,
    mission_control_id: Option<window::Id>,
    mc_state: MissionControlState,
    mc_layout: GridLayout,
    top_appbar: Option<AppBarRegistration>,
    dock_appbar: Option<AppBarRegistration>,
    original_work_area: Rect,
    snapshots: HashMap<usize, image::Handle>,
    app_icons: HashMap<String, image::Handle>,
    blurred_wallpaper: Option<image::Handle>,
    space_wallpaper: Option<image::Handle>,
    wm: WorkspaceManager,
    window_index: HashMap<usize, NativeWindowInfo>,
    focused_hwnd: Option<usize>,
    clock_text: String,
    dock_auto_hidden_now: bool,
    hot_corner_dwell_ticks: u8,
    hot_corner_latched: bool,
    watchdog: WatchdogClient,
}

impl AetherShell {
    fn boot() -> (Self, iced::Task<Message>) {
        let caps = PlatformCapabilities::detect();
        let primary = primary_monitor();
        let original_work_area = get_primary_work_area().unwrap_or(primary.work_area);
        let settings = ShellSettings::load();
        let mut watchdog = WatchdogClient::spawn(Some(original_work_area), primary.handle);

        if settings.dock.hide_native_taskbar {
            watchdog.set_taskbar_hidden(true);
        }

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

        let (top_bar_id, open_top) = window::open(window::Settings {
            size: Size::new(primary.logical_width(), settings.top_bar.height as f32),
            position: window::Position::Specific(Point::new(
                primary.logical_left(),
                primary.logical_top(),
            )),
            visible: settings.top_bar.enabled,
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });

        let initial_dock_w = 380.0;
        let initial_dock_h = (settings.dock.icon_size as f32) + 24.0;
        let initial_dock_x =
            primary.logical_left() + (primary.logical_width() - initial_dock_w) / 2.0;
        let initial_dock_bottom = if settings.dock.hide_native_taskbar {
            primary.logical_top() + primary.logical_height()
        } else {
            original_work_area.bottom as f32 / primary.scale_factor
        };
        let initial_dock_y = initial_dock_bottom - initial_dock_h - DOCK_EDGE_MARGIN;

        let (dock_id, open_dock) = window::open(window::Settings {
            size: Size::new(initial_dock_w, initial_dock_h),
            position: window::Position::Specific(Point::new(initial_dock_x, initial_dock_y)),
            visible: settings.dock.enabled,
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });

        let mut wm = WorkspaceManager::new();
        wm.set_default_layout(settings.tiling.default_layout);
        wm.register_monitor(primary.handle);

        let mut app = Self {
            caps,
            primary_monitor: primary,
            top_bar_id,
            top_bar_hwnd: None,
            dock_id,
            dock_hwnd: None,
            control_center_id: None,
            settings_id: None,
            settings_tab: SettingsTab::Dock,
            settings,
            settings_dirty_at: None,
            mission_control_id: None,
            mc_state: MissionControlState::default(),
            mc_layout: GridLayout {
                cols: 1,
                slot_w: 320.0,
                slot_h: 200.0,
                slots: Vec::new(),
            },
            top_appbar: None,
            dock_appbar: None,
            original_work_area,
            snapshots: HashMap::new(),
            app_icons: HashMap::new(),
            blurred_wallpaper,
            space_wallpaper,
            wm,
            window_index: HashMap::new(),
            focused_hwnd: foreground_window(),
            clock_text: format_clock(),
            dock_auto_hidden_now: false,
            hot_corner_dwell_ticks: 0,
            hot_corner_latched: false,
            watchdog,
        };
        app.sync_visible_windows();

        let task = iced::Task::batch([
            open_top
                .then(|id| window::run_with_handle(id, extract_win32_hwnd))
                .map(Message::TopBarOpened),
            open_dock.map(|_| Message::DockReady),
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
        } else if self.settings_id == Some(id) {
            SETTINGS_WINDOW_TITLE.into()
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
        // Listen BEFORE/REGARDLESS of `Status::Captured` so `Esc` ALWAYS closes overlays
        // even when Spotlight `text_input` has active keyboard focus!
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
        let poll = iced::time::every(Duration::from_millis(120)).map(|_| Message::UiPollTick);
        Subscription::batch([clock, events, esc, poll])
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

    fn dock_slot_thickness_logical(&self) -> f32 {
        let icon = self.settings.dock.icon_size as f32;
        let indicator_h = if self.settings.dock.show_running_indicators {
            6.0
        } else {
            0.0
        };
        // icon + button padding (6px) + indicator + capsule padding (12px)
        icon + 6.0 + indicator_h + 12.0
    }

    fn dock_rect_physical(&self) -> Rect {
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let icon = self.settings.dock.icon_size as f32;
        let n_apps = self.count_grouped_apps() as f32;
        let cell = icon + 6.0;
        let gap = 7.0;
        let total_items = n_apps + 1.0; // apps + Mission Control icon
        let primary_len_logical =
            (total_items * cell + (total_items - 1.0) * gap + 12.0 + 24.0).max(120.0);
        let thick_logical = self.dock_slot_thickness_logical();

        let margin_phys = (DOCK_EDGE_MARGIN * scale).round() as i32;
        let active_bottom = if self.settings.dock.hide_native_taskbar {
            b.bottom
        } else {
            self.original_work_area.bottom
        };
        let top_reserved = if self.settings.top_bar.enabled {
            let extra = if self.settings.top_bar.floating_island {
                BAR_FLOAT_MARGIN_TOP
            } else {
                0.0
            };
            ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32
        } else {
            0
        };

        match self.settings.dock.position {
            DockPosition::Bottom => {
                let phys_w = ((primary_len_logical * scale).round() as i32).min(b.width() - 24);
                let phys_h = (thick_logical * scale).round() as i32;
                let left = b.left + (b.width() - phys_w) / 2;
                let top = active_bottom - phys_h - margin_phys;
                Rect {
                    left,
                    top,
                    right: left + phys_w,
                    bottom: top + phys_h,
                }
            }
            DockPosition::Left => {
                let phys_w = (thick_logical * scale).round() as i32;
                let usable_h = (active_bottom - (b.top + top_reserved)).max(200);
                let phys_h = ((primary_len_logical * scale).round() as i32).min(usable_h - 16);
                let left = b.left + margin_phys;
                let top = b.top + top_reserved + (usable_h - phys_h) / 2;
                Rect {
                    left,
                    top,
                    right: left + phys_w,
                    bottom: top + phys_h,
                }
            }
            DockPosition::Right => {
                let phys_w = (thick_logical * scale).round() as i32;
                let usable_h = (active_bottom - (b.top + top_reserved)).max(200);
                let phys_h = ((primary_len_logical * scale).round() as i32).min(usable_h - 16);
                let left = b.right - phys_w - margin_phys;
                let top = b.top + top_reserved + (usable_h - phys_h) / 2;
                Rect {
                    left,
                    top,
                    right: left + phys_w,
                    bottom: top + phys_h,
                }
            }
        }
    }

    fn effective_work_area(&self) -> Rect {
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let mut left = b.left;
        let mut top = b.top;
        let mut right = b.right;
        let mut bottom = if self.settings.dock.hide_native_taskbar {
            b.bottom
        } else {
            self.original_work_area.bottom
        };

        if self.settings.top_bar.enabled {
            let extra = if self.settings.top_bar.floating_island {
                BAR_FLOAT_MARGIN_TOP
            } else {
                0.0
            };
            top = b.top + ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32;
        }

        if self.settings.dock.enabled && self.settings.dock.avoidance == DockAvoidance::ReserveSpace
        {
            let dock_rect = self.dock_rect_physical();
            let gap = (4.0 * scale).round() as i32;
            match self.settings.dock.position {
                DockPosition::Bottom => {
                    bottom = (dock_rect.top - gap).max(top + 240);
                }
                DockPosition::Left => {
                    left = (dock_rect.right + gap).min(right - 320);
                }
                DockPosition::Right => {
                    right = (dock_rect.left - gap).max(left + 320);
                }
            }
        }

        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Registers official Win32 AppBars (`SHAppBarMessage`) for Top Bar & Reserve-Space Dock,
    /// updates `SPI_SETWORKAREA` + broadcasts `WM_SETTINGCHANGE`, and forces already-maximized
    /// Electron/Chrome windows (`SW_RESTORE -> SW_SHOWMAXIMIZED`) to snap strictly between them!
    fn sync_work_area(&mut self, reflow_now: bool) {
        // Release old AppBars first so ABM_QUERYPOS computes fresh edges
        self.top_appbar = None;
        self.dock_appbar = None;

        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;

        if self.settings.top_bar.enabled {
            if let Some(hwnd) = self.top_bar_hwnd {
                let extra = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                let top_h = ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32;
                let rect = Rect {
                    left: b.left,
                    top: b.top,
                    right: b.right,
                    bottom: b.top + top_h,
                };
                self.top_appbar =
                    Some(AppBarRegistration::register(hwnd, BarEdge::Top, rect, 0x040A));
            }
        }

        // Register official AppBar for Dock when ReserveSpace is active.
        // Because `Shell_TrayWnd` still holds `original_work_area.bottom..bounds.bottom` in Explorer's
        // AppBar stack even when hidden, request only the exact delta above `original_work_area.bottom`
        // so `ABM_SETPOS` lands `SPI_GETWORKAREA.bottom` at `dock_rect.top - gap` to the exact pixel!
        if self.settings.dock.enabled && self.settings.dock.avoidance == DockAvoidance::ReserveSpace
        {
            if let Some(hwnd) = self.dock_hwnd {
                let dock_rect = self.dock_rect_physical();
                let gap = (5.0 * scale).round() as i32;
                let reg = match self.settings.dock.position {
                    DockPosition::Bottom => {
                        let extra_h = self.original_work_area.bottom - (dock_rect.top - gap);
                        if extra_h > 0 {
                            Some((
                                BarEdge::Bottom,
                                Rect {
                                    left: b.left,
                                    top: self.original_work_area.bottom - extra_h,
                                    right: b.right,
                                    bottom: self.original_work_area.bottom,
                                },
                            ))
                        } else {
                            None
                        }
                    }
                    DockPosition::Left => Some((
                        BarEdge::Left,
                        Rect {
                            left: b.left,
                            top: b.top,
                            right: dock_rect.right + gap,
                            bottom: b.bottom,
                        },
                    )),
                    DockPosition::Right => Some((
                        BarEdge::Right,
                        Rect {
                            left: dock_rect.left - gap,
                            top: b.top,
                            right: b.right,
                            bottom: b.bottom,
                        },
                    )),
                };
                if let Some((edge, rect)) = reg {
                    self.dock_appbar = Some(AppBarRegistration::register(hwnd, edge, rect, 0x040B));
                }
            }
        }

        let wa = self.effective_work_area();
        set_primary_work_area(wa);
        if reflow_now {
            reflow_maximized_windows(self.primary_monitor.handle, wa);
        }
    }

    fn sync_top_bar_physical_bounds(&self) {
        let Some(hwnd) = self.top_bar_hwnd else {
            return;
        };
        if !self.settings.top_bar.enabled {
            set_shell_window_visible(hwnd, false);
            return;
        }
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let bar_h_phys = (self.settings.top_bar.height as f32 * scale).round() as i32;
        let (rect, radius_phys) = if self.settings.top_bar.floating_island {
            let mx = (BAR_FLOAT_MARGIN_X * scale).round() as i32;
            let mt = (BAR_FLOAT_MARGIN_TOP * scale).round() as i32;
            (
                Rect {
                    left: b.left + mx,
                    top: b.top + mt,
                    right: b.right - mx,
                    bottom: b.top + mt + bar_h_phys,
                },
                (10.0 * scale).round() as i32,
            )
        } else {
            (
                Rect {
                    left: b.left,
                    top: b.top,
                    right: b.right,
                    bottom: b.top + bar_h_phys,
                },
                0,
            )
        };

        set_window_bounds_physical(hwnd, rect, false);
        if radius_phys > 0 {
            apply_rounded_window_region(hwnd, rect.width(), rect.height(), radius_phys);
        } else {
            clear_window_region(hwnd);
        }
        set_shell_window_visible(hwnd, true);
    }

    /// Positions the Dock `HWND` to exact physical pixels AND clips it with `SetWindowRgn`
    /// (`CreateRoundRectRgn`) so Windows 10 shows ZERO dark blur wings outside the rounded pill!
    fn sync_dock_physical_bounds(&self) {
        let Some(hwnd) = self.dock_hwnd else {
            return;
        };
        if !self.settings.dock.enabled
            || (self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now)
        {
            set_shell_window_visible(hwnd, false);
            return;
        }
        let rect = self.dock_rect_physical();
        let radius_phys =
            (self.settings.dock.corner_radius as f32 * self.primary_monitor.scale_factor).round()
                as i32;
        set_window_bounds_physical(hwnd, rect, false);
        apply_rounded_window_region(hwnd, rect.width(), rect.height(), radius_phys);
        set_shell_window_visible(hwnd, true);
    }

    fn apply_settings_change(&mut self, reflow_maximized: bool) {
        self.settings = self.settings.clone().sanitized();
        self.wm.set_default_layout(self.settings.tiling.default_layout);
        self.watchdog
            .set_taskbar_hidden(self.settings.dock.hide_native_taskbar);
        if self.settings.dock.avoidance != DockAvoidance::SmartAutoHide {
            self.dock_auto_hidden_now = false;
        }
        // Always update work area FIRST, then pin Top Bar (y=0) & Dock AFTER so Windows
        // never shifts Top Bar down into the new rcWork.top!
        self.sync_work_area(reflow_maximized);
        self.sync_top_bar_physical_bounds();
        self.sync_dock_physical_bounds();
        self.retile_active_workspace();
        self.settings_dirty_at = Some(Instant::now());
    }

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
        let wa = self.effective_work_area();
        let area = TileRect {
            left: wa.left,
            top: wa.top,
            right: wa.right,
            bottom: wa.bottom,
        };
        let outer_gap = (self.settings.tiling.outer_gap as f32 * scale).round() as i32;
        let inner_gap = (self.settings.tiling.inner_gap as f32 * scale).round() as i32;
        let master_ratio = self.settings.tiling.master_ratio as f32 / 100.0;

        for (hwnd, r) in
            compute_master_stack_layout(area, &tileable, outer_gap, inner_gap, master_ratio)
        {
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
        iced::Task::batch([
            close_cc,
            open_task
                .then(|id| window::run_with_handle(id, extract_win32_hwnd))
                .map(Message::MissionControlOpened),
        ])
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
        let (cc_id, open_task) = window::open(window::Settings {
            size: Size::new(CONTROL_CENTER_W, CONTROL_CENTER_H),
            position: window::Position::Specific(Point::new(
                self.primary_monitor.logical_left() + 40.0,
                self.primary_monitor.logical_top() + 40.0,
            )),
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });
        self.control_center_id = Some(cc_id);
        open_task
            .then(|id| window::run_with_handle(id, extract_win32_hwnd))
            .map(Message::ControlCenterOpened)
    }

    fn close_control_center(&mut self) -> iced::Task<Message> {
        if let Some(cc_id) = self.control_center_id.take() {
            window::close(cc_id)
        } else {
            iced::Task::none()
        }
    }

    fn toggle_settings(&mut self) -> iced::Task<Message> {
        if self.settings_id.is_some() {
            return self.close_settings();
        }
        let close_cc = self.close_control_center();
        let (s_id, open_task) = window::open(window::Settings {
            size: Size::new(SETTINGS_W, SETTINGS_H),
            position: window::Position::Centered,
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });
        self.settings_id = Some(s_id);
        iced::Task::batch([
            close_cc,
            open_task
                .then(|id| window::run_with_handle(id, extract_win32_hwnd))
                .map(Message::SettingsOpened),
        ])
    }

    fn close_settings(&mut self) -> iced::Task<Message> {
        if self.settings_dirty_at.take().is_some() {
            self.settings.save();
        }
        if let Some(s_id) = self.settings_id.take() {
            window::close(s_id)
        } else {
            iced::Task::none()
        }
    }

    fn handle_settings_msg(&mut self, msg: SettingsMsg) -> iced::Task<Message> {
        match msg {
            SettingsMsg::SelectTab(tab) => {
                self.settings_tab = tab;
                return iced::Task::none();
            }
            SettingsMsg::Close => return self.close_settings(),
            SettingsMsg::DockEnabled(v) => {
                self.settings.dock.enabled = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockIconSize(v) => {
                self.settings.dock.icon_size = v;
                self.apply_settings_change(
                    self.settings.dock.avoidance == DockAvoidance::ReserveSpace,
                );
            }
            SettingsMsg::DockPosition(p) => {
                self.settings.dock.position = p;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockAvoidance(a) => {
                self.settings.dock.avoidance = a;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockOpacity(v) => {
                self.settings.dock.opacity = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockCornerRadius(v) => {
                self.settings.dock.corner_radius = v;
                self.sync_dock_physical_bounds();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockHideNativeTaskbar(v) => {
                self.settings.dock.hide_native_taskbar = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockShowIndicators(v) => {
                self.settings.dock.show_running_indicators = v;
                self.sync_dock_physical_bounds();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarEnabled(v) => {
                self.settings.top_bar.enabled = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::TopBarHeight(v) => {
                self.settings.top_bar.height = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::TopBarFloating(v) => {
                self.settings.top_bar.floating_island = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::TopBarOpacity(v) => {
                self.settings.top_bar.opacity = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DefaultLayout(l) => {
                self.settings.tiling.default_layout = l;
                self.apply_settings_change(false);
            }
            SettingsMsg::OuterGap(v) => {
                self.settings.tiling.outer_gap = v;
                self.apply_settings_change(false);
            }
            SettingsMsg::InnerGap(v) => {
                self.settings.tiling.inner_gap = v;
                self.apply_settings_change(false);
            }
            SettingsMsg::MasterRatio(v) => {
                self.settings.tiling.master_ratio = v;
                self.apply_settings_change(false);
            }
            SettingsMsg::HotCornerEnabled(v) => {
                self.settings.tiling.hot_corner_enabled = v;
                self.hot_corner_dwell_ticks = 0;
                self.hot_corner_latched = false;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::ApplyPresetMacOs => {
                self.settings = ShellSettings::macos_tahoe_default();
                self.apply_settings_change(true);
            }
            SettingsMsg::ApplyPresetCosmic => {
                self.settings = ShellSettings::cosmic_pro();
                self.apply_settings_change(true);
            }
            SettingsMsg::ApplyPresetDockOnly => {
                self.settings = ShellSettings::dock_only_minimal();
                self.apply_settings_change(true);
            }
        }
        iced::Task::none()
    }

    fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::TopBarOpened(hwnd_opt) => {
                self.top_bar_hwnd = hwnd_opt;
                if self.dock_hwnd.is_some() {
                    self.sync_work_area(true);
                    self.sync_top_bar_physical_bounds();
                    self.sync_dock_physical_bounds();
                } else {
                    self.sync_top_bar_physical_bounds();
                }
                iced::Task::none()
            }
            Message::DockReady => {
                window::run_with_handle(self.dock_id, extract_win32_hwnd).map(Message::DockOpened)
            }
            Message::DockOpened(hwnd_opt) => {
                self.dock_hwnd = hwnd_opt;
                self.sync_work_area(true);
                self.sync_top_bar_physical_bounds();
                self.sync_dock_physical_bounds();
                iced::Task::none()
            }
            Message::ControlCenterOpened(hwnd_opt) => {
                if let Some(hwnd) = hwnd_opt {
                    let scale = self.primary_monitor.scale_factor;
                    let b = self.primary_monitor.bounds;
                    let top_offset = if self.settings.top_bar.enabled {
                        let extra = if self.settings.top_bar.floating_island {
                            BAR_FLOAT_MARGIN_TOP
                        } else {
                            0.0
                        };
                        ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32
                    } else {
                        0
                    };
                    let cc_w = (CONTROL_CENTER_W * scale).round() as i32;
                    let cc_h = (CONTROL_CENTER_H * scale).round() as i32;
                    let margin_r = (10.0 * scale).round() as i32;
                    let gap_top = (8.0 * scale).round() as i32;
                    let left = b.right - cc_w - margin_r;
                    let top = b.top + top_offset + gap_top;
                    set_window_bounds_physical(
                        hwnd,
                        Rect {
                            left,
                            top,
                            right: left + cc_w,
                            bottom: top + cc_h,
                        },
                        true,
                    );
                    apply_rounded_window_region(hwnd, cc_w, cc_h, (16.0 * scale).round() as i32);
                }
                iced::Task::none()
            }
            Message::SettingsOpened(hwnd_opt) => {
                if let Some(hwnd) = hwnd_opt {
                    let scale = self.primary_monitor.scale_factor;
                    let b = self.primary_monitor.bounds;
                    let w = (SETTINGS_W * scale).round() as i32;
                    let h = (SETTINGS_H * scale).round() as i32;
                    let left = b.left + (b.width() - w) / 2;
                    let top = b.top + (b.height() - h) / 2;
                    set_window_bounds_physical(
                        hwnd,
                        Rect {
                            left,
                            top,
                            right: left + w,
                            bottom: top + h,
                        },
                        true,
                    );
                    apply_rounded_window_region(hwnd, w, h, (14.0 * scale).round() as i32);
                }
                iced::Task::none()
            }
            Message::MissionControlOpened(hwnd_opt) => {
                self.mc_state.overlay_hwnd = hwnd_opt;
                if let Some(mc_hwnd) = self.mc_state.overlay_hwnd {
                    set_window_bounds_physical(mc_hwnd, self.primary_monitor.bounds, true);
                }
                self.refresh_mission_control_layout();
                if self.settings.dock.enabled {
                    self.dock_auto_hidden_now = false;
                    self.sync_dock_physical_bounds();
                }
                text_input::focus(search_input_id())
            }
            Message::ToggleMissionControl => self.open_mission_control(None),
            Message::ToggleControlCenter => self.toggle_control_center(),
            Message::ToggleSettings => self.toggle_settings(),
            Message::Settings(s_msg) => self.handle_settings_msg(s_msg),
            Message::CloseOverlays => {
                let t1 = self.close_mission_control();
                let t2 = self.close_control_center();
                let t3 = self.close_settings();
                iced::Task::batch([t1, t2, t3])
            }
            Message::ToggleActiveTiling => {
                self.sync_visible_windows();
                let mode = self.wm.toggle_active_layout(self.primary_monitor.handle);
                if mode == LayoutMode::AutoTile {
                    self.retile_active_workspace();
                }
                iced::Task::none()
            }
            Message::UiPollTick => {
                // 1. Debounced auto-save for Settings sliders (300ms)
                if let Some(dirty_at) = self.settings_dirty_at {
                    if dirty_at.elapsed() >= Duration::from_millis(300) {
                        self.settings.save();
                        self.settings_dirty_at = None;
                    }
                }

                // 1b. Keep Dock locked to its exact physical rect (guards against post-open winit reposition)
                if self.settings.dock.enabled
                    && !(self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                        && self.dock_auto_hidden_now)
                {
                    self.sync_dock_physical_bounds();
                }

                let cursor = cursor_position();
                let b = self.primary_monitor.bounds;

                // 2. macOS Smart Auto-Hide Dock dodge logic
                if self.settings.dock.enabled
                    && self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                    && self.mission_control_id.is_none()
                {
                    let dock_rect = self.dock_rect_physical();
                    let near_edge_or_dock = cursor.is_some_and(|(cx, cy)| {
                        let near_edge = match self.settings.dock.position {
                            DockPosition::Bottom => {
                                let bottom_edge = if self.settings.dock.hide_native_taskbar {
                                    b.bottom
                                } else {
                                    self.original_work_area.bottom
                                };
                                cy >= bottom_edge - 6
                            }
                            DockPosition::Left => cx <= b.left + 6,
                            DockPosition::Right => cx >= b.right - 6,
                        };
                        let inside_dock = cx >= dock_rect.left - 8
                            && cx <= dock_rect.right + 8
                            && cy >= dock_rect.top - 8
                            && cy <= dock_rect.bottom + 8;
                        near_edge || (!self.dock_auto_hidden_now && inside_dock)
                    });

                    let should_hide = if near_edge_or_dock {
                        false
                    } else {
                        self.wm
                            .monitor(self.primary_monitor.handle)
                            .and_then(|m| m.active())
                            .is_some_and(|ws| {
                                ws.windows
                                    .iter()
                                    .any(|&h| is_window_overlapping_rect(h, dock_rect))
                            })
                    };

                    if should_hide != self.dock_auto_hidden_now {
                        self.dock_auto_hidden_now = should_hide;
                        self.sync_dock_physical_bounds();
                    }
                }

                // 3. macOS Safe Hot Corner (Top-Left -> Mission Control, auto-disabled in games)
                if self.settings.tiling.hot_corner_enabled {
                    if let Some((cx, cy)) = cursor {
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
                }

                iced::Task::none()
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
                self.settings.dock.hide_native_taskbar = !self.settings.dock.hide_native_taskbar;
                self.apply_settings_change(true);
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
                    PlatformEvent::Hotkey(HotkeyAction::ToggleSettings) => {
                        return self.toggle_settings();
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
                self.top_appbar = None;
                self.dock_appbar = None;
                if self.settings_dirty_at.take().is_some() {
                    self.settings.save();
                }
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
                self.blurred_wallpaper.as_ref(),
                self.space_wallpaper.as_ref(),
                Message::McFilterWorkspace,
                Message::CreateWorkspace,
                Message::McSearchChanged,
                Message::McSearchSubmit,
                Message::McSelectWindow,
            )
        } else if self.settings_id == Some(id) {
            view_settings(self.settings_tab, &self.settings, Message::Settings)
        } else if self.control_center_id == Some(id) {
            self.view_control_center()
        } else if id == self.dock_id {
            self.view_dock()
        } else {
            self.view_menu_bar()
        }
    }

    fn view_menu_bar(&self) -> Element<'_, Message> {
        let active_app_name = self
            .focused_hwnd
            .and_then(|h| self.window_index.get(&h))
            .map(|w| w.app_name.clone())
            .unwrap_or_else(|| "Finder".into());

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

        let alpha = self.settings.top_bar.opacity as f32 / 100.0;
        let radius = if self.settings.top_bar.floating_island {
            10.0
        } else {
            0.0
        };

        container(bar)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    18.0 / 255.0,
                    21.0 / 255.0,
                    30.0 / 255.0,
                    alpha,
                ))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.12),
                    width: if radius > 0.0 { 1.0 } else { 0.5 },
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn view_control_center(&self) -> Element<'_, Message> {
        let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
        let os_info = format!(
            "Win{} · {}% DPI",
            if self.caps.build >= 22000 { "11" } else { "10" },
            dpi_pct
        );

        let tb_hidden = self.settings.dock.hide_native_taskbar;
        let hc_on = self.settings.tiling.hot_corner_enabled;

        let tb_label = if tb_hidden {
            "Windows Taskbar: Hidden"
        } else {
            "Hide Windows Taskbar"
        };
        let hc_label = if hc_on {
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
            button(text("Settings...   (Alt + ,)").size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_tile_style(false))
                .on_press(Message::ToggleSettings),
            button(text(tb_label).size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_tile_style(tb_hidden))
                .on_press(Message::ToggleNativeTaskbar),
            button(text(hc_label).size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_tile_style(hc_on))
                .on_press(Message::Settings(SettingsMsg::HotCornerEnabled(!hc_on))),
            button(text("Quit Macnux Pro").size(12).color(Color::WHITE))
                .width(Length::Fill)
                .padding([8, 12])
                .style(cc_danger_tile_style)
                .on_press(Message::Quit),
        ]
        .spacing(8)
        .padding(14);

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(24, 28, 38, 0.96))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.22),
                    width: 1.0,
                    radius: 16.0.into(),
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

        let icon_sz = self.settings.dock.icon_size as f32;
        let show_dots = self.settings.dock.show_running_indicators;
        let is_vertical = matches!(
            self.settings.dock.position,
            DockPosition::Left | DockPosition::Right
        );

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

        let mut items: Vec<Element<'_, Message>> = Vec::new();

        for group in grouped.into_values().take(12) {
            let icon_widget: Element<'_, Message> =
                if let Some(handle) = self.app_icons.get(&group.app_id) {
                    image(handle.clone())
                        .width(Length::Fixed(icon_sz))
                        .height(Length::Fixed(icon_sz))
                        .into()
                } else {
                    let monogram: String = group.app_name.chars().take(2).collect();
                    container(
                        text(monogram)
                            .size((icon_sz * 0.36).max(12.0))
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .width(Length::Fixed(icon_sz))
                    .height(Length::Fixed(icon_sz))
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

            let icon_btn = button(icon_widget)
                .padding(3)
                .style(dock_icon_btn_style(group.is_focused))
                .on_press(Message::ActivateDockApp(group.app_id));

            let item_el: Element<'_, Message> = if show_dots {
                let dot_color = if group.is_focused {
                    Color::from_rgb8(10, 132, 255)
                } else if group.in_active_ws {
                    Color::from_rgba8(255, 255, 255, 0.90)
                } else {
                    Color::from_rgba8(255, 255, 255, 0.32)
                };
                let dot_len = if group.count > 1 { 10.0 } else { 4.0 };
                let (dw, dh) = if is_vertical {
                    (4.0, dot_len)
                } else {
                    (dot_len, 4.0)
                };
                let dot = container(Space::new(dw, dh)).style(move |_theme: &Theme| {
                    container::Style {
                        background: Some(Background::Color(dot_color)),
                        border: Border {
                            radius: 2.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                });
                if is_vertical {
                    row![dot, icon_btn]
                        .spacing(2)
                        .align_y(Alignment::Center)
                        .into()
                } else {
                    column![icon_btn, dot]
                        .spacing(2)
                        .align_x(Alignment::Center)
                        .into()
                }
            } else {
                icon_btn.into()
            };

            items.push(item_el);
        }

        // Divider + Mission Control vector 2x2 tile icon
        let divider: Element<'_, Message> = if is_vertical {
            container(Space::new(icon_sz * 0.72, 1.0))
                .style(|_theme: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
                    ..Default::default()
                })
                .into()
        } else {
            container(Space::new(1.0, icon_sz * 0.72))
                .style(|_theme: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.22))),
                    ..Default::default()
                })
                .into()
        };
        items.push(divider);

        let tile_w = (icon_sz * 0.26).max(8.0);
        let tile_h = (icon_sz * 0.21).max(6.5);
        let tile_sq = |alpha: f32| {
            container(Space::new(tile_w, tile_h)).style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
                border: Border {
                    radius: 2.2.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let mc_glyph = container(
            column![
                row![tile_sq(0.95), tile_sq(0.65)].spacing(2.5),
                row![tile_sq(0.65), tile_sq(0.95)].spacing(2.5),
            ]
            .spacing(2.5),
        )
        .width(Length::Fixed(icon_sz))
        .height(Length::Fixed(icon_sz))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(10, 132, 255, 0.34))),
            border: Border {
                color: Color::from_rgba8(10, 132, 255, 0.70),
                width: 1.0,
                radius: 10.0.into(),
            },
            ..Default::default()
        });

        let mc_btn = button(mc_glyph)
            .padding(3)
            .style(dock_icon_btn_style(self.mission_control_id.is_some()))
            .on_press(Message::ToggleMissionControl);

        if show_dots {
            if is_vertical {
                items.push(
                    row![Space::new(4.0, 4.0), mc_btn]
                        .spacing(2)
                        .align_y(Alignment::Center)
                        .into(),
                );
            } else {
                items.push(
                    column![mc_btn, Space::new(4.0, 4.0)]
                        .spacing(2)
                        .align_x(Alignment::Center)
                        .into(),
                );
            }
        } else {
            items.push(mc_btn.into());
        }

        let inner_layout: Element<'_, Message> = if is_vertical {
            column(items).spacing(7).align_x(Alignment::Center).into()
        } else {
            row(items).spacing(7).align_y(Alignment::Center).into()
        };

        // Fill 100% of the SetWindowRgn-clipped Dock HWND -> ZERO rectangular black wings on Windows 10!
        let alpha = self.settings.dock.opacity as f32 / 100.0;
        let radius = self.settings.dock.corner_radius as f32;
        container(inner_layout)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    22.0 / 255.0,
                    26.0 / 255.0,
                    36.0 / 255.0,
                    alpha,
                ))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.26),
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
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
            Color::from_rgba8(255, 255, 255, 0.22)
        } else if active {
            Color::from_rgba8(255, 255, 255, 0.12)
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
        Color::from_rgba8(255, 69, 58, 0.92)
    } else {
        Color::from_rgba8(255, 69, 58, 0.28)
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
