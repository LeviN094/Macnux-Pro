mod app_launcher;
mod compositor_views;
mod dynamic_island;
mod mission_control;
mod settings_view;
mod spring;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Local;
use iced::font::{Font, Weight};
use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named, Key};
use iced::widget::{button, column, container, image, mouse_area, row, stack, text, text_input, Space};
use iced::window;
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Size, Subscription, Theme};
use tracing::{info, warn};

use app_launcher::{
    filter_launcher_apps, launcher_search_id, view_app_launcher, LauncherApp, LauncherTab,
    QuickActionId,
};
use compositor_views::{
    collect_dock_groups, view_apple_menu_layer, view_battery_popover_layer,
    view_control_center_layer, view_dock_context_menu, view_unified_dock, ActivePopover,
    APPLE_MENU_H, APPLE_MENU_W, BATTERY_POPOVER_H, BATTERY_POPOVER_W, CONTROL_CENTER_H,
    CONTROL_CENTER_W,
};
use dynamic_island::{
    view_dynamic_island, IslandAmbientStats, IslandHudToast, IslandMediaView, IslandSpring,
    ISLAND_COMPACT_AMBIENT_W, ISLAND_COMPACT_MEDIA_W,
};
use mission_control::{
    compute_expose_layout, search_input_id, view_mission_control, ExposeLayout, MissionControlState,
};
use settings_view::{
    view_settings, SettingsMsg, SettingsTab, SettingsViewContext, SETTINGS_H, SETTINGS_W,
    SETTINGS_WINDOW_TITLE,
};
use spring::Spring;
use win32_platform::apps::{launch_installed_app, spawn_installed_apps_loader, InstalledApp};
use win32_platform::events::{
    cursor_position, foreground_window, is_fullscreen_game_active, spawn_platform_event_listener,
    HotkeyAction, PlatformEvent,
};
use win32_platform::icon::extract_app_icon_rgba;
use win32_platform::monitor::{enumerate_monitors, MonitorInfo, Rect};
use win32_platform::region::{apply_multi_shape_hit_region, clear_hit_region, HitShape};
use win32_platform::smtc::{spawn_smtc_bridge, MediaCommand, SmtcBridge};
use win32_platform::snapshot::{spawn_snapshot_worker, SnapshotWorker};
use win32_platform::startup::{
    is_launch_at_startup_enabled, is_running_elevated, open_config_folder, relaunch_as_admin,
    set_launch_at_startup,
};
use win32_platform::system_status::{
    launch_or_focus_task_manager, launch_pinned_target, lock_screen, open_downloads_folder,
    open_native_calendar_flyout, open_native_network_flyout, open_shell_uri, query_power_mode,
    query_system_status, restart_system, set_master_volume, set_power_mode, shutdown_system,
    sleep_system, toggle_master_mute, PowerMode, SystemStatus,
};
use win32_platform::taskbar::{
    get_primary_work_area, set_native_taskbar_visible, set_primary_work_area, AppBarRegistration,
    BarEdge,
};
use win32_platform::wallpaper::load_wallpaper_assets;
use win32_platform::window::{
    apply_rounded_window_region, close_window, ensure_window_bounds_physical,
    enumerate_app_windows, focus_window, is_tileable_window, is_window_minimized,
    is_window_overlapping_rect, mark_as_shell_tool_window, minimize_window, position_tiled_window,
    reflow_maximized_windows, set_window_bounds_physical, set_window_cloaked, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::settings::{DockAvoidance, DockPosition, HotCorner, PinnedApp, PresetId, ShellSettings};
use wm_core::tiling::{compute_master_stack_layout, TileRect};
use wm_core::{CloakDiff, LayoutMode, WorkspaceId, WorkspaceManager};

const COMPOSITOR_TITLE: &str = "Macnux Pro — Compositor";
const BAR_FLOAT_MARGIN_X: f32 = 10.0;
const BAR_FLOAT_MARGIN_TOP: f32 = 6.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const FONT_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

// ---------------------------------------------------------------------------
// Crash-Safe Watchdog Client
// ---------------------------------------------------------------------------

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
            _ => (None, None),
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

// ---------------------------------------------------------------------------
// Application State & Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayMode {
    None,
    MissionControl,
    AppLauncher,
}

#[derive(Debug, Clone)]
enum Message {
    CompositorOpened(Option<usize>),
    SettingsOpened(Option<usize>),
    AnimFrame(Instant),
    ToggleMissionControl,
    ToggleAppLauncher,
    ToggleSettings,
    CloseAllOverlays,
    ClosePopovers,
    TogglePopover(ActivePopover),
    SetPowerMode(PowerMode),
    DockHoverSlot(usize, String),
    DockLeave,
    DockRightClickApp(String, String),
    DockPinToggle(String, String),
    DockMovePinned(String, isize),
    DockMenuExpose(String, String),
    DockMenuCloseApp(String),
    IslandHoverEnter,
    IslandHoverExit,
    MediaCmd(MediaCommand),
    OpenNetworkFlyout,
    OpenBatterySettings,
    OpenSoundSettings,
    OpenCalendarFlyout,
    OpenDownloads,
    OpenRecycleBin,
    OpenShellUri(&'static str),
    OpenTaskManager,
    SystemSleep,
    SystemRestart,
    SystemShutdown,
    SystemLock,
    Settings(SettingsMsg),
    McFilterWorkspace(Option<WorkspaceId>),
    McRemoveSpace(WorkspaceId),
    McMoveWindowToSpace(usize, WorkspaceId),
    McCloseWindow(usize),
    McSearchChanged(String),
    McSearchSubmit,
    McSelectWindow(usize),
    LauncherSelectTab(LauncherTab),
    LauncherSearchChanged(String),
    LauncherSearchSubmit,
    LaunchInstalledApp(String),
    LauncherPinApp(String, String),
    LauncherRunQuickAction(QuickActionId),
    SwitchWorkspace(WorkspaceId),
    CreateWorkspace,
    ToggleActiveTiling,
    UiPollTick,
    ActivateDockApp(String),
    ToggleNativeTaskbar,
    ToggleAudioMute,
    SetAudioVolume(u8),
    PlatformEvent(PlatformEvent),
    TickClock,
    Quit,
}

struct AetherShell {
    caps: PlatformCapabilities,
    primary_monitor: MonitorInfo,
    shell_id: window::Id,
    shell_hwnd: Option<usize>,
    settings_id: Option<window::Id>,
    settings_tab: SettingsTab,
    settings: ShellSettings,
    settings_dirty_at: Option<Instant>,
    launch_at_startup: bool,
    is_elevated: bool,
    config_path_display: String,
    os_info_display: String,

    // Unified Compositor Layers & Springs
    overlay_mode: OverlayMode,
    active_popover: ActivePopover,
    overlay_spring: Spring,
    popover_spring: Spring,
    island_spring: IslandSpring,
    dock_mag_spring: Spring,
    last_anim_frame: Option<Instant>,

    // Hit-test region cache
    last_hit_regions: Option<Vec<HitShape>>,
    hit_region_fullscreen: bool,

    // Dock hover state (for Fish-Eye Magnification + inline tooltip)
    dock_hovered_slot: Option<usize>,
    dock_hovered_label: Option<String>,
    dock_auto_hidden_now: bool,
    running_dock_order: Vec<String>,

    // Dynamic Island & SMTC
    island_collapse_at: Option<Instant>,
    island_media: IslandMediaView,
    island_toast: Option<(IslandHudToast, Instant)>,
    island_eq_phase: u8,
    smtc: SmtcBridge,

    // Mission Control & App Launcher
    mc_state: MissionControlState,
    mc_layout: ExposeLayout,
    launcher_apps: Vec<LauncherApp>,
    launcher_loading: bool,
    launcher_query: String,
    launcher_tab: LauncherTab,
    apps_loader_rx: Option<Receiver<Vec<InstalledApp>>>,

    // AppBar, Snapshots, Icons, System Status
    top_appbar: Option<AppBarRegistration>,
    dock_appbar: Option<AppBarRegistration>,
    last_applied_work_area: Option<Rect>,
    original_work_area: Rect,
    system_status: SystemStatus,
    clock_ticks: u32,
    clock_text: String,
    snapshots: HashMap<usize, image::Handle>,
    snapshot_worker: SnapshotWorker,
    app_icons: HashMap<String, image::Handle>,
    apps_folder_icons: HashMap<String, image::Handle>,
    blurred_wallpaper: Option<image::Handle>,
    space_wallpaper: Option<image::Handle>,
    brand_emblem: image::Handle,

    // Window Management & Safety
    wm: WorkspaceManager,
    window_index: HashMap<usize, NativeWindowInfo>,
    /// Remembers canonical `(app_id, app_name, exe_path)` per `HWND` so UWP apps (e.g. Media Player)
    /// NEVER change `app_id` or spawn a duplicate Dock icon when minimized (`CoreWindow` detached)!
    hwnd_identity_cache: HashMap<usize, (String, String, Option<String>)>,
    focused_hwnd: Option<usize>,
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

        // ONE single unified per-pixel-alpha fullscreen compositor surface!
        let (shell_id, open_shell) = window::open(window::Settings {
            size: Size::new(primary.logical_width(), primary.logical_height()),
            position: window::Position::Specific(Point::new(
                primary.logical_left(),
                primary.logical_top(),
            )),
            visible: true,
            decorations: false,
            transparent: true,
            resizable: false,
            level: window::Level::AlwaysOnTop,
            ..Default::default()
        });

        let mut wm = WorkspaceManager::new();
        wm.set_default_layout(settings.tiling.default_layout);
        wm.register_monitor(primary.handle);

        let clock_text = format_clock(settings.top_bar.clock_24h);
        let launch_at_startup = is_launch_at_startup_enabled();
        let is_elevated = is_running_elevated();
        let config_path_display = ShellSettings::default_path().display().to_string();
        let dpi_pct = (primary.scale_factor * 100.0).round() as u32;
        let os_info_display = format!("{} · {}% DPI", caps.os_label(), dpi_pct);

        let mut app = Self {
            caps,
            primary_monitor: primary,
            shell_id,
            shell_hwnd: None,
            settings_id: None,
            settings_tab: SettingsTab::Dock,
            settings,
            settings_dirty_at: None,
            launch_at_startup,
            is_elevated,
            config_path_display,
            os_info_display,
            overlay_mode: OverlayMode::None,
            active_popover: ActivePopover::None,
            overlay_spring: Spring::snappy(0.0),
            popover_spring: Spring::snappy(0.0),
            island_spring: IslandSpring::default(),
            dock_mag_spring: Spring::silk(0.0),
            last_anim_frame: None,
            last_hit_regions: None,
            hit_region_fullscreen: false,
            dock_hovered_slot: None,
            dock_hovered_label: None,
            dock_auto_hidden_now: false,
            running_dock_order: Vec::new(),
            island_collapse_at: None,
            island_media: IslandMediaView::default(),
            island_toast: None,
            island_eq_phase: 0,
            smtc: spawn_smtc_bridge(),
            mc_state: MissionControlState::default(),
            mc_layout: ExposeLayout::default(),
            launcher_apps: Vec::new(),
            launcher_loading: true,
            launcher_query: String::new(),
            launcher_tab: LauncherTab::Apps,
            apps_loader_rx: Some(spawn_installed_apps_loader(64)),
            top_appbar: None,
            dock_appbar: None,
            last_applied_work_area: None,
            original_work_area,
            system_status: query_system_status(),
            clock_ticks: 0,
            clock_text,
            snapshots: HashMap::new(),
            snapshot_worker: spawn_snapshot_worker(),
            app_icons: HashMap::new(),
            apps_folder_icons: HashMap::new(),
            blurred_wallpaper,
            space_wallpaper,
            brand_emblem: build_macos_brand_emblem(),
            wm,
            window_index: HashMap::new(),
            hwnd_identity_cache: HashMap::new(),
            focused_hwnd: foreground_window(),
            hot_corner_dwell_ticks: 0,
            hot_corner_latched: false,
            watchdog,
        };
        app.sync_visible_windows();
        app.request_active_workspace_snapshots_async();

        let task = open_shell
            .then(|id| window::run_with_handle(id, extract_win32_hwnd))
            .map(Message::CompositorOpened);
        (app, task)
    }

    fn title(&self, id: window::Id) -> String {
        if id == self.shell_id {
            COMPOSITOR_TITLE.into()
        } else if self.settings_id == Some(id) {
            SETTINGS_WINDOW_TITLE.into()
        } else {
            "Macnux Pro".into()
        }
    }

    fn theme(&self, _id: window::Id) -> Theme {
        Theme::Dark
    }

    fn any_spring_animating(&self) -> bool {
        self.overlay_spring.is_animating()
            || self.popover_spring.is_animating()
            || self.island_spring.is_animating()
            || self.dock_mag_spring.is_animating()
    }

    fn subscription(&self) -> Subscription<Message> {
        let clock = iced::time::every(Duration::from_secs(1)).map(|_| Message::TickClock);
        let events = Subscription::run(platform_event_stream).map(Message::PlatformEvent);
        let esc = iced::event::listen_with(|event, _status, _window_id| {
            if let iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            }) = event
            {
                Some(Message::CloseAllOverlays)
            } else {
                None
            }
        });
        let poll = iced::time::every(Duration::from_millis(120)).map(|_| Message::UiPollTick);
        // Unified 120Hz VSync clock: runs ONLY while at least one spring is moving -> 0% idle CPU!
        let anim = if self.any_spring_animating() {
            window::frames().map(Message::AnimFrame)
        } else {
            Subscription::none()
        };
        Subscription::batch([clock, events, esc, poll, anim])
    }

    // -----------------------------------------------------------------------
    // Geometry, AppBar Work Area & Multi-Rect Hit-Test Pass-Through
    // -----------------------------------------------------------------------

    fn count_grouped_apps(&self) -> usize {
        collect_dock_groups(
            &self.wm,
            self.primary_monitor.handle,
            &self.window_index,
            self.focused_hwnd,
            &self.settings.dock.pinned_apps,
            &self.running_dock_order,
        )
        .len()
    }

    fn dock_slot_thickness_logical(&self) -> f32 {
        let icon = self.settings.dock.icon_size as f32;
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let capsule_pad = 4.0;
        let indicator_h = if self.settings.dock.show_running_indicators {
            4.0
        } else {
            0.0
        };
        icon + btn_pad + indicator_h + capsule_pad
    }

    /// Exact logical `(width, height)` of the Dock capsule — shared 1:1 between `view_unified_dock`
    /// and `dock_rect_physical` / `HitShape` so there is ZERO black border or misalignment!
    fn dock_capsule_size_logical(&self) -> (f32, f32) {
        let b = self.primary_monitor.bounds;
        let scale = self.primary_monitor.scale_factor;
        let icon = self.settings.dock.icon_size as f32;
        let n_apps = self.count_grouped_apps() as f32;
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let cell = icon + btn_pad;
        let gap = self.settings.dock.icon_spacing as f32;
        // Utility icons: Mission Control + All Apps + optional Downloads + optional Trash (+ Settings when Dock-Only)
        let mut utility_count = 2.0;
        if self.settings.dock.show_downloads {
            utility_count += 1.0;
        }
        if self.settings.dock.show_trash {
            utility_count += 1.0;
        }
        if !self.settings.top_bar.enabled {
            utility_count += 1.0;
        }
        let total_items = n_apps + utility_count;
        // items + divider (1px) + spacing between every item & divider + sleek end padding (14px)
        let primary_len = (total_items * cell + total_items * gap + 1.0 + 14.0).max(110.0);
        let thick = self.dock_slot_thickness_logical();
        let max_w = (b.width() as f32 / scale) - 24.0;
        let max_h = (b.height() as f32 / scale) - 96.0;
        match self.settings.dock.position {
            DockPosition::Bottom => (primary_len.min(max_w), thick),
            DockPosition::Left | DockPosition::Right => (thick, primary_len.min(max_h)),
        }
    }

    fn dock_rect_physical(&self) -> Rect {
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let (w_log, h_log) = self.dock_capsule_size_logical();
        let phys_w = (w_log * scale).round() as i32;
        let phys_h = (h_log * scale).round() as i32;
        let margin_phys = (self.settings.dock.edge_margin as f32 * scale).round() as i32;
        let active_bottom = if self.settings.dock.hide_native_taskbar {
            b.bottom - 1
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
                let usable_h = (active_bottom - (b.top + top_reserved)).max(200);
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
                let usable_h = (active_bottom - (b.top + top_reserved)).max(200);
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
                DockPosition::Bottom => bottom = (dock_rect.top - gap).max(top + 240),
                DockPosition::Left => left = (dock_rect.right + gap).min(right - 320),
                DockPosition::Right => right = (dock_rect.left - gap).max(left + 320),
            }
        }

        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    fn sync_work_area(&mut self, reflow_now: bool) {
        let wa = self.effective_work_area();
        if self.last_applied_work_area == Some(wa) {
            return;
        }
        self.last_applied_work_area = Some(wa);

        self.top_appbar = None;
        self.dock_appbar = None;

        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;

        if self.settings.top_bar.enabled {
            let extra = if self.settings.top_bar.floating_island {
                BAR_FLOAT_MARGIN_TOP
            } else {
                0.0
            };
            let top_h = ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32;
            self.top_appbar = Some(AppBarRegistration::register(
                BarEdge::Top,
                Rect {
                    left: b.left,
                    top: b.top,
                    right: b.right,
                    bottom: b.top + top_h,
                },
            ));
        }

        if self.settings.dock.enabled && self.settings.dock.avoidance == DockAvoidance::ReserveSpace
        {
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
                self.dock_appbar = Some(AppBarRegistration::register(edge, rect));
            }
        }

        set_primary_work_area(wa);
        if reflow_now {
            reflow_maximized_windows(self.primary_monitor.handle, wa);
        }
    }

    fn island_compact_dims(&self) -> (f32, f32) {
        let compact_h = if self.settings.top_bar.enabled {
            (self.settings.top_bar.height as f32 - 4.0).clamp(20.0, 34.0)
        } else {
            28.0
        };
        let has_toast = self
            .island_toast
            .as_ref()
            .is_some_and(|(_, exp)| Instant::now() < *exp);
        let compact_w = if self.island_media.has_session || has_toast {
            ISLAND_COMPACT_MEDIA_W
        } else {
            ISLAND_COMPACT_AMBIENT_W
        };
        (compact_w, compact_h)
    }

    /// Physical bounds for the Unified Compositor `HWND`:
    /// Permanently locked to `height - 1` (`1920×1079`) in ALL modes so:
    /// 1. Windows 10 DWM NEVER promotes the swapchain to Direct Flip (0% black middle screen!)
    /// 2. Opening/closing Mission Control & All Applications NEVER resizes the `HWND` ->
    ///    ZERO DX12 SwapChain recreation flicker!
    fn compositor_bounds_physical(&self) -> Rect {
        let mut b = self.primary_monitor.bounds;
        b.bottom = (b.bottom - 1).max(b.top + 100);
        b
    }

    /// Updates the exact multi-shape region (`Top Bar`, `Dynamic Island`, `Dock`, `Active Popover`)
    /// on the Unified Compositor `HWND` so 100% of empty desktop space is crystal-clear & click-through!
    fn sync_compositor_hit_region(&mut self) {
        let Some(hwnd) = self.shell_hwnd else {
            return;
        };

        ensure_window_bounds_physical(hwnd, self.compositor_bounds_physical());

        // Fullscreen visible only when Mission Control or All Applications Launchpad is open
        if self.overlay_mode != OverlayMode::None {
            if !self.hit_region_fullscreen {
                self.hit_region_fullscreen = true;
                self.last_hit_regions = None;
                clear_hit_region(hwnd);
            }
            return;
        }
        self.hit_region_fullscreen = false;

        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let mon_w = b.width();
        let mon_h = b.height() - 1;
        let mut shapes: Vec<HitShape> = Vec::with_capacity(4);

        // 1. Top Menu Bar exact shape
        if self.settings.top_bar.enabled {
            let h_p = (self.settings.top_bar.height as f32 * scale).round() as i32;
            if self.settings.top_bar.floating_island {
                let mx = (BAR_FLOAT_MARGIN_X * scale).round() as i32;
                let mt = (BAR_FLOAT_MARGIN_TOP * scale).round() as i32;
                shapes.push(HitShape {
                    rect: Rect {
                        left: mx,
                        top: mt,
                        right: (mon_w - mx).max(mx + 10),
                        bottom: (mt + h_p).min(mon_h),
                    },
                    radius: (10.0 * scale).round() as i32,
                });
            } else {
                shapes.push(HitShape {
                    rect: Rect {
                        left: 0,
                        top: 0,
                        right: mon_w,
                        bottom: h_p.min(mon_h),
                    },
                    radius: 0,
                });
            }
        }

        // 2. Dynamic Island exact animated pill shape
        if self.settings.top_bar.dynamic_island_enabled && !is_fullscreen_game_active() {
            let (cw, ch) = self.island_compact_dims();
            let (pw, ph, pr) = self.island_spring.current_pill_size(cw, ch);
            let top_pad = if self.settings.top_bar.enabled {
                let base = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                base + ((self.settings.top_bar.height as f32 - ch) / 2.0).max(1.0)
            } else {
                4.0
            };
            let w_p = (pw * scale).round() as i32;
            let h_p = (ph * scale).round() as i32;
            let r_p = (pr * scale).round() as i32;
            let left = (mon_w - w_p) / 2;
            let top = (top_pad * scale).round() as i32;
            shapes.push(HitShape {
                rect: Rect {
                    left: left.max(0),
                    top: top.max(0),
                    right: (left + w_p).min(mon_w),
                    bottom: (top + h_p).min(mon_h),
                },
                radius: r_p,
            });
        }

        // 3. Liquid Glass Dock exact rounded capsule shape
        if self.settings.dock.enabled
            && !(self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now)
        {
            let d = self.dock_rect_physical();
            let r_p = (self.settings.dock.corner_radius as f32 * scale).round() as i32;
            shapes.push(HitShape {
                rect: Rect {
                    left: (d.left - b.left).max(0),
                    top: (d.top - b.top).max(0),
                    right: (d.right - b.left).min(mon_w),
                    bottom: (d.bottom - b.top).min(mon_h),
                },
                radius: r_p,
            });
        }

        // 4. Active Instant Popover exact rounded shape (Apple Menu / Control Center / Battery / Dock Menu)
        if self.active_popover != ActivePopover::None {
            let top_offset = if self.settings.top_bar.enabled {
                let extra = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                self.settings.top_bar.height as f32 + extra + 6.0
            } else {
                10.0
            };
            let (pw, ph, left_log, top_log, rad_log) = match &self.active_popover {
                ActivePopover::AppleMenu => (APPLE_MENU_W, APPLE_MENU_H, 8.0, top_offset, 16.0),
                ActivePopover::ControlCenter => (
                    CONTROL_CENTER_W,
                    CONTROL_CENTER_H,
                    self.primary_monitor.logical_width() - CONTROL_CENTER_W - 10.0,
                    top_offset,
                    22.0,
                ),
                ActivePopover::Battery => (
                    BATTERY_POPOVER_W,
                    BATTERY_POPOVER_H,
                    self.primary_monitor.logical_width() - BATTERY_POPOVER_W - 126.0,
                    top_offset,
                    20.0,
                ),
                ActivePopover::DockMenu {
                    is_pinned,
                    is_running,
                    can_move_left,
                    can_move_right,
                    anchor_x_log,
                    ..
                } => {
                    let d = self.dock_rect_physical();
                    let dock_top_log = (d.top - b.top) as f32 / scale;
                    let menu_h = dock_menu_height_logical(
                        *is_pinned,
                        *is_running,
                        *can_move_left || *can_move_right,
                    );
                    let left = (*anchor_x_log - 109.0)
                        .clamp(10.0, self.primary_monitor.logical_width() - 228.0);
                    (
                        218.0,
                        menu_h,
                        left,
                        (dock_top_log - menu_h - 8.0).max(40.0),
                        16.0,
                    )
                }
                ActivePopover::None => (0.0, 0.0, 0.0, 0.0, 14.0),
            };
            if pw > 0.0 {
                let left = (left_log * scale).round() as i32;
                let top = (top_log * scale).round() as i32;
                let w_p = (pw * scale).round() as i32;
                let h_p = (ph * scale).round() as i32;
                shapes.push(HitShape {
                    rect: Rect {
                        left: left.max(0),
                        top: top.max(0),
                        right: (left + w_p).min(mon_w),
                        bottom: (top + h_p).min(mon_h),
                    },
                    radius: (rad_log * scale).round() as i32,
                });
            }
        }

        if self.last_hit_regions.as_ref() != Some(&shapes) {
            self.last_hit_regions = Some(shapes.clone());
            apply_multi_shape_hit_region(hwnd, &shapes);
        }
    }

    // -----------------------------------------------------------------------
    // Window Management, Async Snapshots & Icons
    // -----------------------------------------------------------------------

    fn apply_settings_change(&mut self, reflow_maximized: bool) {
        self.settings = self.settings.clone().sanitized();
        self.wm.set_default_layout(self.settings.tiling.default_layout);
        self.watchdog
            .set_taskbar_hidden(self.settings.dock.hide_native_taskbar);
        if self.settings.dock.avoidance != DockAvoidance::SmartAutoHide {
            self.dock_auto_hidden_now = false;
        }
        self.sync_work_area(reflow_maximized);
        self.sync_compositor_hit_region();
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

    fn lookup_apps_folder_icon(&self, info: &NativeWindowInfo) -> Option<image::Handle> {
        let name_key = info.app_name.trim().to_lowercase();
        if let Some(h) = self.apps_folder_icons.get(&name_key) {
            return Some(h.clone());
        }
        let title_key = info.title.trim().to_lowercase();
        if let Some(h) = self.apps_folder_icons.get(&title_key) {
            return Some(h.clone());
        }
        if info.app_id.contains("microsoft.notes") || title_key.contains("sticky notes") {
            if let Some(h) = self.apps_folder_icons.get("sticky notes") {
                return Some(h.clone());
            }
        }
        None
    }

    fn ensure_app_icon_cached(&mut self, info: &NativeWindowInfo) {
        if self.app_icons.contains_key(&info.app_id) {
            return;
        }
        // 1. For real `.exe` (including WindowsApps with AppxManifest.xml unplated PNGs like Terminal),
        // extract directly from `.exe` / AppxManifest FIRST (crispest & no Windows 10 blue tile plate!).
        if let Some(ref exe) = info.exe_path {
            if !exe.to_lowercase().ends_with("applicationframehost.exe") {
                if let Some(icon) = extract_app_icon_rgba(exe, 96) {
                    self.app_icons.insert(
                        info.app_id.clone(),
                        image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                    );
                    return;
                }
            }
        }
        // 2. Fallback to AppsFolder icon (already tile-plate stripped & normalized!)
        if let Some(handle) = self.lookup_apps_folder_icon(info) {
            self.app_icons.insert(info.app_id.clone(), handle);
        }
    }

    fn refresh_uwp_icons_from_apps_folder(&mut self) {
        let infos: Vec<NativeWindowInfo> = self.window_index.values().cloned().collect();
        for info in infos {
            let is_host_uwp = info.app_id.starts_with("uwp:")
                || info.app_id.contains("applicationframehost");
            if is_host_uwp || !self.app_icons.contains_key(&info.app_id) {
                if let Some(handle) = self.lookup_apps_folder_icon(&info) {
                    self.app_icons.insert(info.app_id.clone(), handle);
                }
            }
        }
        // Self-heal any pinned UWP apps whose launch_target was ApplicationFrameHost.exe or empty
        let mut healed = false;
        for p in &mut self.settings.dock.pinned_apps {
            let bad_target = p.launch_target.is_empty()
                || p.launch_target
                    .to_lowercase()
                    .ends_with("applicationframehost.exe");
            if bad_target {
                if let Some(la) = self
                    .launcher_apps
                    .iter()
                    .find(|a| a.name.eq_ignore_ascii_case(&p.name))
                {
                    p.launch_target = format!("shell:AppsFolder\\{}", la.launch_id);
                    healed = true;
                }
            }
        }
        if healed {
            self.settings.save();
        }
        self.ensure_pinned_icons_cached();
    }

    fn ensure_pinned_icons_cached(&mut self) {
        let pinned = self.settings.dock.pinned_apps.clone();
        for p in pinned {
            if self.app_icons.contains_key(&p.app_id) {
                continue;
            }
            if let Some(h) = self.apps_folder_icons.get(&p.name.trim().to_lowercase()) {
                self.app_icons.insert(p.app_id.clone(), h.clone());
                continue;
            }
            if !p.launch_target.starts_with("shell:") && !p.launch_target.is_empty() {
                if let Some(icon) = extract_app_icon_rgba(&p.launch_target, 96) {
                    self.app_icons.insert(
                        p.app_id.clone(),
                        image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                    );
                }
            }
        }
    }

    fn sync_visible_windows(&mut self) {
        let cloaked_by_macnux: HashSet<usize> = self
            .watchdog
            .cloaked
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        let discovered = enumerate_app_windows();
        let mut active_handles: HashSet<usize> = HashSet::new();

        for mut w in discovered {
            let hwnd = w.hwnd;
            if w.is_cloaked && !cloaked_by_macnux.contains(&hwnd) {
                continue;
            }
            // Stabilize UWP window identity across Minimize/Restore (`CoreWindow` detachment):
            if !w.app_id.starts_with("uwp:") {
                self.hwnd_identity_cache.insert(
                    hwnd,
                    (w.app_id.clone(), w.app_name.clone(), w.exe_path.clone()),
                );
            } else if let Some((cached_id, cached_name, cached_exe)) =
                self.hwnd_identity_cache.get(&hwnd)
            {
                w.app_id = cached_id.clone();
                w.app_name = cached_name.clone();
                if cached_exe.is_some() {
                    w.exe_path = cached_exe.clone();
                }
            }
            active_handles.insert(hwnd);
            self.ensure_app_icon_cached(&w);
            let on_primary = w.monitor_handle == self.primary_monitor.handle;
            let is_cloaked = w.is_cloaked;
            if on_primary && !self.running_dock_order.contains(&w.app_id) {
                self.running_dock_order.push(w.app_id.clone());
            }
            self.window_index.insert(hwnd, w);

            if on_primary && !is_cloaked {
                self.wm.register_window(self.primary_monitor.handle, hwnd);
            }
        }

        let dead: Vec<usize> = self
            .window_index
            .keys()
            .copied()
            .filter(|h| !active_handles.contains(h) && !cloaked_by_macnux.contains(h))
            .collect();
        for hwnd in dead {
            self.window_index.remove(&hwnd);
            self.hwnd_identity_cache.remove(&hwnd);
            self.snapshots.remove(&hwnd);
            self.wm.remove_window(hwnd);
        }

        // Prune app_ids from `running_dock_order` ONLY when 0 windows of that app remain open
        let still_running: HashSet<&str> = self
            .window_index
            .values()
            .map(|w| w.app_id.as_str())
            .collect();
        self.running_dock_order
            .retain(|id| still_running.contains(id.as_str()));

        self.ensure_pinned_icons_cached();
        self.sync_compositor_hit_region();
    }

    fn request_active_workspace_snapshots_async(&self) {
        let active_hwnds: Vec<usize> = self
            .wm
            .monitor(self.primary_monitor.handle)
            .and_then(|m| m.active())
            .map(|ws| ws.windows.clone())
            .unwrap_or_default();
        for hwnd in active_hwnds {
            let _ = self.snapshot_worker.req_tx.send((hwnd, 960));
        }
    }

    fn drain_async_snapshots(&mut self) {
        while let Ok((hwnd, snap)) = self.snapshot_worker.res_rx.try_recv() {
            self.snapshots.insert(
                hwnd,
                image::Handle::from_rgba(snap.width, snap.height, snap.rgba),
            );
        }
    }

    fn apply_cloak_diff(&mut self, diff: CloakDiff) {
        for hwnd in &diff.to_cloak {
            let _ = self.snapshot_worker.req_tx.send((*hwnd, 800));
            self.watchdog.record_cloak(*hwnd);
            let _ = set_window_cloaked(*hwnd, true);
        }
        for hwnd in &diff.to_uncloak {
            let _ = set_window_cloaked(*hwnd, false);
            self.watchdog.record_uncloak(*hwnd);
        }
        if let Some(&first) = diff.to_uncloak.first() {
            let _ = focus_window(first);
            self.focused_hwnd = Some(first);
        }
    }

    fn switch_to(&mut self, ws_id: WorkspaceId) {
        self.sync_visible_windows();
        let diff = self.wm.switch_workspace(self.primary_monitor.handle, ws_id);
        self.apply_cloak_diff(diff);
        self.retile_active_workspace();
        self.trigger_island_toast(format!("Desktop {ws_id}"), Color::from_rgb8(10, 132, 255));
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
        let focused = focus_window(hwnd);
        if !focused {
            if let Some(info) = self.window_index.get(&hwnd) {
                let is_taskmgr = info.app_id.contains("taskmgr")
                    || info.app_name == "Activity Monitor"
                    || info.title.to_lowercase().contains("task manager");
                if is_taskmgr {
                    launch_or_focus_task_manager();
                }
            }
        }
        self.focused_hwnd = Some(hwnd);
    }

    // -----------------------------------------------------------------------
    // Overlays, Instant Popovers & Settings
    // -----------------------------------------------------------------------

    fn trigger_island_toast(&mut self, label: impl Into<String>, accent: Color) {
        if !self.settings.top_bar.dynamic_island_enabled {
            return;
        }
        self.island_toast = Some((
            IslandHudToast {
                label: label.into(),
                accent,
            },
            Instant::now() + Duration::from_millis(1800),
        ));
        self.sync_compositor_hit_region();
    }

    fn refresh_mission_control_layout(&mut self) {
        let app_id_filter = self.mc_state.filter_app.as_ref().map(|(id, _)| id.as_str());
        self.mc_layout = compute_expose_layout(
            &self.primary_monitor,
            &self.wm,
            &self.window_index,
            self.mc_state.filter_workspace,
            app_id_filter,
            &self.mc_state.search_query,
        );
    }

    fn open_mission_control(&mut self, filter_app: Option<(String, String)>) -> iced::Task<Message> {
        if self.overlay_mode == OverlayMode::MissionControl {
            return self.close_overlay();
        }
        self.active_popover = ActivePopover::None;
        self.popover_spring.snap_to(0.0);
        self.sync_visible_windows();
        // Zero-hitch: open immediately using cached snapshots & refresh asynchronously in background!
        self.request_active_workspace_snapshots_async();

        let active_ws = self
            .wm
            .monitor(self.primary_monitor.handle)
            .map(|m| m.active_workspace)
            .unwrap_or(1);
        self.mc_state.reset(active_ws, filter_app);
        self.refresh_mission_control_layout();
        self.overlay_mode = OverlayMode::MissionControl;
        self.overlay_spring.snap_to(0.0);
        self.overlay_spring.set_target(1.0);
        self.last_anim_frame = Some(Instant::now());
        self.sync_compositor_hit_region();
        if let Some(hwnd) = self.shell_hwnd {
            let _ = focus_window(hwnd);
        }
        text_input::focus(search_input_id())
    }

    fn open_app_launcher(&mut self) -> iced::Task<Message> {
        if self.overlay_mode == OverlayMode::AppLauncher {
            return self.close_overlay();
        }
        self.active_popover = ActivePopover::None;
        self.popover_spring.snap_to(0.0);
        self.launcher_query.clear();
        self.overlay_mode = OverlayMode::AppLauncher;
        self.overlay_spring.snap_to(0.0);
        self.overlay_spring.set_target(1.0);
        self.last_anim_frame = Some(Instant::now());
        self.sync_compositor_hit_region();
        if let Some(hwnd) = self.shell_hwnd {
            let _ = focus_window(hwnd);
        }
        text_input::focus(launcher_search_id())
    }

    fn close_overlay(&mut self) -> iced::Task<Message> {
        if self.overlay_mode == OverlayMode::None {
            return iced::Task::none();
        }
        self.overlay_mode = OverlayMode::None;
        self.overlay_spring.snap_to(0.0);
        self.sync_compositor_hit_region();
        iced::Task::none()
    }

    fn toggle_popover(&mut self, target: ActivePopover) {
        if self.active_popover == target {
            self.active_popover = ActivePopover::None;
            self.popover_spring.snap_to(0.0);
        } else {
            if target == ActivePopover::Battery || target == ActivePopover::ControlCenter {
                self.system_status = query_system_status();
            }
            self.active_popover = target;
            self.popover_spring.snap_to(1.0);
        }
        self.sync_compositor_hit_region();
    }

    fn toggle_settings(&mut self) -> iced::Task<Message> {
        self.active_popover = ActivePopover::None;
        self.popover_spring.snap_to(0.0);
        self.sync_compositor_hit_region();
        if self.settings_id.is_some() {
            return self.close_settings();
        }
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
        open_task
            .then(|id| window::run_with_handle(id, extract_win32_hwnd))
            .map(Message::SettingsOpened)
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
            SettingsMsg::DragWindow => {
                if let Some(s_id) = self.settings_id {
                    return window::drag(s_id);
                }
                return iced::Task::none();
            }
            SettingsMsg::CommitWorkArea => {
                self.sync_work_area(true);
                self.sync_compositor_hit_region();
                self.retile_active_workspace();
                return iced::Task::none();
            }
            SettingsMsg::Close => return self.close_settings(),
            SettingsMsg::DockEnabled(v) => {
                self.settings.dock.enabled = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockIconSize(v) => {
                self.settings.dock.icon_size = v.clamp(20, 64);
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockIconSpacing(v) => {
                self.settings.dock.icon_spacing = v.clamp(4, 16);
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockEdgeMargin(v) => {
                self.settings.dock.edge_margin = v.clamp(0, 20);
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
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
                self.settings.dock.opacity = v.clamp(0, 100);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockGlassBlur(v) => {
                self.settings.dock.glass_blur = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockShowBorder(v) => {
                self.settings.dock.show_border = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockCornerRadius(v) => {
                self.settings.dock.corner_radius = v.clamp(8, 28);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockHideNativeTaskbar(v) => {
                self.settings.dock.hide_native_taskbar = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::DockShowIndicators(v) => {
                self.settings.dock.show_running_indicators = v;
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockMagnification(v) => {
                self.settings.dock.magnification = v.clamp(0, 100);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockShowDownloads(v) => {
                self.settings.dock.show_downloads = v;
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockShowTrash(v) => {
                self.settings.dock.show_trash = v;
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DockUnpinApp(app_id) => {
                self.settings.dock.pinned_apps.retain(|p| p.app_id != app_id);
                self.sync_compositor_hit_region();
                self.settings.save();
            }
            SettingsMsg::DockMovePinned(app_id, delta) => {
                let list = &mut self.settings.dock.pinned_apps;
                if let Some(pos) = list.iter().position(|p| p.app_id == app_id) {
                    let target = (pos as isize + delta)
                        .clamp(0, list.len().saturating_sub(1) as isize)
                        as usize;
                    if target != pos {
                        list.swap(pos, target);
                        self.settings.save();
                    }
                }
            }
            SettingsMsg::TopBarEnabled(v) => {
                self.settings.top_bar.enabled = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::TopBarHeight(v) => {
                self.settings.top_bar.height = v.clamp(24, 40);
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarFloating(v) => {
                self.settings.top_bar.floating_island = v;
                self.apply_settings_change(true);
            }
            SettingsMsg::TopBarOpacity(v) => {
                self.settings.top_bar.opacity = v.clamp(0, 100);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarGlassBlur(v) => {
                self.settings.top_bar.glass_blur = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarClearGlass(v) => {
                self.settings.top_bar.clear_glass = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarShowAppName(v) => {
                self.settings.top_bar.show_app_name = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarShowWorkspaces(v) => {
                self.settings.top_bar.show_workspaces = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarShowTilingBadge(v) => {
                self.settings.top_bar.show_tiling_badge = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarShowSystemIcons(v) => {
                self.settings.top_bar.show_system_icons = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarShowClock(v) => {
                self.settings.top_bar.show_clock = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarDynamicIsland(v) => {
                self.settings.top_bar.dynamic_island_enabled = v;
                self.sync_compositor_hit_region();
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::TopBarClock24h(v) => {
                self.settings.top_bar.clock_24h = v;
                self.clock_text = format_clock(v);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::DefaultLayout(l) => {
                self.settings.tiling.default_layout = l;
                self.apply_settings_change(false);
            }
            SettingsMsg::OuterGap(v) => {
                self.settings.tiling.outer_gap = v.clamp(0, 24);
                self.apply_settings_change(false);
            }
            SettingsMsg::InnerGap(v) => {
                self.settings.tiling.inner_gap = v.clamp(0, 24);
                self.apply_settings_change(false);
            }
            SettingsMsg::MasterRatio(v) => {
                self.settings.tiling.master_ratio = v.clamp(45, 70);
                self.apply_settings_change(false);
            }
            SettingsMsg::HotCorner(corner) => {
                self.settings.tiling.hot_corner = corner;
                self.hot_corner_dwell_ticks = 0;
                self.hot_corner_latched = false;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::McShowCardActions(v) => {
                self.settings.tiling.mc_show_card_actions = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::ApplyPresetMacOs => {
                self.settings.switch_preset(PresetId::MacOs);
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.apply_settings_change(true);
                self.settings.save();
                self.settings_dirty_at = None;
            }
            SettingsMsg::ApplyPresetCosmic => {
                self.settings.switch_preset(PresetId::Cosmic);
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.apply_settings_change(true);
                self.settings.save();
                self.settings_dirty_at = None;
            }
            SettingsMsg::ApplyPresetDockOnly => {
                self.settings.switch_preset(PresetId::DockOnly);
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.apply_settings_change(true);
                self.settings.save();
                self.settings_dirty_at = None;
            }
            SettingsMsg::ToggleLaunchAtStartup(v) => {
                if set_launch_at_startup(v).is_ok() {
                    self.launch_at_startup = is_launch_at_startup_enabled();
                }
            }
            SettingsMsg::RelaunchAsAdmin => {
                if relaunch_as_admin().is_ok() {
                    self.top_appbar = None;
                    self.dock_appbar = None;
                    self.settings.save();
                    self.watchdog.restore_all();
                    return iced::exit();
                }
            }
            SettingsMsg::OpenConfigFolder => {
                self.settings.save();
                open_config_folder(&ShellSettings::default_path());
            }
            SettingsMsg::RestoreNativeDesktop => {
                self.settings.dock.hide_native_taskbar = false;
                self.watchdog.set_taskbar_hidden(false);
                self.last_applied_work_area = None;
                self.sync_work_area(true);
                self.sync_compositor_hit_region();
                self.settings.save();
                self.settings_dirty_at = None;
            }
            SettingsMsg::ResetDefaults => {
                self.settings = ShellSettings::reset_all_to_factory();
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.last_applied_work_area = None;
                self.apply_settings_change(true);
                self.settings.save();
                self.settings_dirty_at = None;
            }
        }
        iced::Task::none()
    }

    // -----------------------------------------------------------------------
    // Main Update Loop
    // -----------------------------------------------------------------------

    fn update(&mut self, message: Message) -> iced::Task<Message> {
        match message {
            Message::CompositorOpened(hwnd_opt) => {
                self.shell_hwnd = hwnd_opt;
                if let Some(hwnd) = hwnd_opt {
                    mark_as_shell_tool_window(hwnd);
                    set_window_bounds_physical(hwnd, self.compositor_bounds_physical(), false);
                }
                self.sync_work_area(true);
                self.sync_compositor_hit_region();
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
            Message::AnimFrame(now) => {
                let dt = self
                    .last_anim_frame
                    .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
                    .unwrap_or(0.016);
                self.last_anim_frame = Some(now);

                let island_was_anim = self.island_spring.is_animating();
                self.overlay_spring.step(dt);
                self.popover_spring.step(dt);
                self.island_spring.step(dt);
                self.dock_mag_spring.step(dt);
                self.drain_async_snapshots();

                if !self.any_spring_animating() {
                    self.last_anim_frame = None;
                }
                if island_was_anim || self.island_spring.is_animating() {
                    self.sync_compositor_hit_region();
                }
                iced::Task::none()
            }
            Message::ToggleMissionControl => self.open_mission_control(None),
            Message::ToggleAppLauncher => self.open_app_launcher(),
            Message::ToggleSettings => self.toggle_settings(),
            Message::TogglePopover(p) => {
                self.toggle_popover(p);
                iced::Task::none()
            }
            Message::ClosePopovers => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::CloseAllOverlays => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                let t1 = self.close_overlay();
                let t2 = self.close_settings();
                self.sync_compositor_hit_region();
                iced::Task::batch([t1, t2])
            }
            Message::DockHoverSlot(idx, label) => {
                self.dock_hovered_slot = Some(idx);
                self.dock_hovered_label = Some(label);
                self.dock_mag_spring.set_target(1.0);
                self.last_anim_frame = Some(Instant::now());
                iced::Task::none()
            }
            Message::DockLeave => {
                self.dock_hovered_slot = None;
                self.dock_hovered_label = None;
                self.dock_mag_spring.set_target(0.0);
                self.last_anim_frame = Some(Instant::now());
                iced::Task::none()
            }
            Message::DockRightClickApp(app_id, app_name) => {
                let scale = self.primary_monitor.scale_factor;
                let b = self.primary_monitor.bounds;
                let anchor_x_log = cursor_position()
                    .map(|(cx, _)| (cx - b.left) as f32 / scale)
                    .unwrap_or(self.primary_monitor.logical_width() / 2.0);
                let pin_idx = self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .position(|p| p.app_id == app_id);
                let is_pinned = pin_idx.is_some();
                let pinned_len = self.settings.dock.pinned_apps.len();
                let can_move_left = pin_idx.is_some_and(|i| i > 0);
                let can_move_right = pin_idx.is_some_and(|i| i + 1 < pinned_len);
                let is_running = self.window_index.values().any(|w| w.app_id == app_id);

                self.toggle_popover(ActivePopover::DockMenu {
                    app_id,
                    app_name,
                    is_pinned,
                    is_running,
                    can_move_left,
                    can_move_right,
                    anchor_x_log,
                });
                iced::Task::none()
            }
            Message::DockPinToggle(app_id, app_name) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                if let Some(pos) = self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .position(|p| p.app_id == app_id)
                {
                    self.settings.dock.pinned_apps.remove(pos);
                    self.trigger_island_toast(
                        format!("Unpinned {app_name}"),
                        Color::from_rgb8(160, 175, 200),
                    );
                } else {
                    let exe_target = self
                        .window_index
                        .values()
                        .find(|w| w.app_id == app_id)
                        .and_then(|w| w.exe_path.clone())
                        .filter(|p| !p.to_lowercase().ends_with("applicationframehost.exe"));
                    let uwp_target = self
                        .launcher_apps
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(&app_name))
                        .map(|a| format!("shell:AppsFolder\\{}", a.launch_id));
                    let launch_target = if app_id.starts_with("uwp:") {
                        uwp_target.or(exe_target).unwrap_or_default()
                    } else {
                        exe_target.or(uwp_target).unwrap_or_default()
                    };
                    self.settings.dock.pinned_apps.push(PinnedApp {
                        app_id,
                        name: app_name.clone(),
                        launch_target,
                    });
                    self.ensure_pinned_icons_cached();
                    self.trigger_island_toast(
                        format!("Pinned {app_name} to Dock"),
                        Color::from_rgb8(10, 132, 255),
                    );
                }
                self.settings.save();
                self.sync_work_area(false);
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::DockMovePinned(app_id, delta) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                let list = &mut self.settings.dock.pinned_apps;
                if let Some(pos) = list.iter().position(|p| p.app_id == app_id) {
                    let target = (pos as isize + delta).clamp(0, list.len().saturating_sub(1) as isize)
                        as usize;
                    if target != pos {
                        list.swap(pos, target);
                        self.settings.save();
                    }
                }
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::DockMenuExpose(app_id, app_name) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.open_mission_control(Some((app_id, app_name)))
            }
            Message::DockMenuCloseApp(app_id) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                let target_hwnd = self
                    .window_index
                    .values()
                    .find(|w| w.app_id == app_id)
                    .map(|w| w.hwnd);
                if let Some(hwnd) = target_hwnd {
                    close_window(hwnd);
                }
                iced::Task::none()
            }
            Message::IslandHoverEnter => {
                self.island_collapse_at = None;
                self.island_spring.set_target(true);
                self.last_anim_frame = Some(Instant::now());
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::IslandHoverExit => {
                if self.island_spring.target > 0.5 {
                    self.island_collapse_at = Some(Instant::now() + Duration::from_millis(450));
                }
                iced::Task::none()
            }
            Message::MediaCmd(cmd) => {
                let _ = self.smtc.cmd_tx.send(cmd);
                iced::Task::none()
            }
            Message::SetPowerMode(mode) => {
                if set_power_mode(mode) {
                    self.system_status.power_mode = query_power_mode();
                    let label = match mode {
                        PowerMode::PowerSaver => "Power Saver",
                        PowerMode::Balanced => "Balanced Power",
                        PowerMode::HighPerformance => "High Performance",
                    };
                    self.trigger_island_toast(label, Color::from_rgb8(48, 209, 88));
                }
                iced::Task::none()
            }
            Message::OpenNetworkFlyout => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                open_native_network_flyout();
                iced::Task::none()
            }
            Message::OpenBatterySettings => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                open_shell_uri("ms-settings:powersleep");
                iced::Task::none()
            }
            Message::OpenSoundSettings => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                open_shell_uri("ms-settings:sound");
                iced::Task::none()
            }
            Message::OpenCalendarFlyout => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                open_native_calendar_flyout();
                iced::Task::none()
            }
            Message::OpenDownloads => {
                open_downloads_folder();
                self.close_overlay()
            }
            Message::OpenRecycleBin => {
                open_shell_uri("shell:RecycleBinFolder");
                self.close_overlay()
            }
            Message::OpenShellUri(uri) => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                open_shell_uri(uri);
                iced::Task::none()
            }
            Message::OpenTaskManager => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                launch_or_focus_task_manager();
                iced::Task::none()
            }
            Message::SystemSleep => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                sleep_system();
                iced::Task::none()
            }
            Message::SystemRestart => {
                restart_system();
                iced::Task::none()
            }
            Message::SystemShutdown => {
                shutdown_system();
                iced::Task::none()
            }
            Message::SystemLock => {
                self.active_popover = ActivePopover::None;
                self.sync_compositor_hit_region();
                lock_screen();
                iced::Task::none()
            }
            Message::Settings(s_msg) => self.handle_settings_msg(s_msg),
            Message::ToggleActiveTiling => {
                self.sync_visible_windows();
                let mode = self.wm.toggle_active_layout(self.primary_monitor.handle);
                if mode == LayoutMode::AutoTile {
                    self.retile_active_workspace();
                    self.trigger_island_toast("Auto-Tile: ON", Color::from_rgb8(10, 132, 255));
                } else {
                    self.trigger_island_toast("Floating Mode", Color::from_rgb8(160, 175, 200));
                }
                iced::Task::none()
            }
            Message::UiPollTick => {
                // Drain async snapshots & SMTC updates
                self.drain_async_snapshots();
                let mut latest_media = None;
                while let Ok(snap) = self.smtc.state_rx.try_recv() {
                    latest_media = Some(snap);
                }
                if let Some(snap) = latest_media {
                    self.island_media = IslandMediaView {
                        has_session: snap.has_session,
                        is_playing: snap.is_playing,
                        title: snap.title,
                        artist: snap.artist,
                        album_art: snap
                            .album_art
                            .map(|ic| image::Handle::from_rgba(ic.width, ic.height, ic.rgba)),
                    };
                    self.sync_compositor_hit_region();
                }
                if self.island_media.is_playing {
                    self.island_eq_phase = self.island_eq_phase.wrapping_add(1);
                }
                if let Some(collapse_at) = self.island_collapse_at {
                    if Instant::now() >= collapse_at {
                        self.island_spring.set_target(false);
                        self.last_anim_frame = Some(Instant::now());
                        self.island_collapse_at = None;
                    }
                }
                if let Some((_, exp)) = self.island_toast {
                    if Instant::now() >= exp {
                        self.island_toast = None;
                        self.sync_compositor_hit_region();
                    }
                }

                // Receive pre-loaded AppsFolder apps
                if let Some(rx) = self.apps_loader_rx.as_ref() {
                    if let Ok(raw_apps) = rx.try_recv() {
                        let mut folder_icons = HashMap::new();
                        self.launcher_apps = raw_apps
                            .into_iter()
                            .map(|a| {
                                let icon_handle = a.icon.map(|ic| {
                                    image::Handle::from_rgba(ic.width, ic.height, ic.rgba)
                                });
                                if let Some(ref h) = icon_handle {
                                    folder_icons.insert(a.name.trim().to_lowercase(), h.clone());
                                }
                                LauncherApp {
                                    name: a.name,
                                    launch_id: a.launch_id,
                                    icon: icon_handle,
                                }
                            })
                            .collect();
                        self.apps_folder_icons = folder_icons;
                        self.launcher_loading = false;
                        self.apps_loader_rx = None;
                        self.refresh_uwp_icons_from_apps_folder();
                    }
                }

                // Debounced auto-save for Settings sliders
                if let Some(dirty_at) = self.settings_dirty_at {
                    if dirty_at.elapsed() >= Duration::from_millis(300) {
                        self.settings.save();
                        self.settings_dirty_at = None;
                    }
                }

                // Zero-overhead bounds guard for Unified Compositor HWND (1920x1079 in desktop mode -> 0 Direct Flip!)
                if let Some(hwnd) = self.shell_hwnd {
                    ensure_window_bounds_physical(hwnd, self.compositor_bounds_physical());
                }

                let cursor = cursor_position();
                let b = self.primary_monitor.bounds;

                // Smart Auto-Hide Dock dodge logic
                if self.settings.dock.enabled
                    && self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                    && self.overlay_mode == OverlayMode::None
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
                        self.sync_compositor_hit_region();
                    }
                }

                // 4-Corner macOS Safe Hot Corners
                let hc = self.settings.tiling.hot_corner;
                if hc != HotCorner::Off {
                    if let Some((cx, cy)) = cursor {
                        let (in_corner, outside_reset) = match hc {
                            HotCorner::TopLeft => (
                                cx <= b.left + 4 && cy <= b.top + 4,
                                cx > b.left + 28 || cy > b.top + 28,
                            ),
                            HotCorner::TopRight => (
                                cx >= b.right - 5 && cy <= b.top + 4,
                                cx < b.right - 29 || cy > b.top + 28,
                            ),
                            HotCorner::BottomLeft => (
                                cx <= b.left + 4 && cy >= b.bottom - 5,
                                cx > b.left + 28 || cy < b.bottom - 29,
                            ),
                            HotCorner::BottomRight => (
                                cx >= b.right - 5 && cy >= b.bottom - 5,
                                cx < b.right - 29 || cy < b.bottom - 29,
                            ),
                            HotCorner::Off => (false, true),
                        };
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
                            if outside_reset {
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
            Message::McRemoveSpace(ws_id) => {
                self.sync_visible_windows();
                if let Some(diff) = self
                    .wm
                    .remove_workspace(self.primary_monitor.handle, ws_id)
                {
                    self.apply_cloak_diff(diff);
                    let fallback = self
                        .wm
                        .monitor(self.primary_monitor.handle)
                        .map(|m| m.active_workspace);
                    if self.mc_state.filter_workspace == Some(ws_id) {
                        self.mc_state.filter_workspace = fallback;
                    }
                    self.refresh_mission_control_layout();
                    self.trigger_island_toast(
                        format!("Removed Desktop {ws_id}"),
                        Color::from_rgb8(160, 175, 200),
                    );
                }
                iced::Task::none()
            }
            Message::McMoveWindowToSpace(hwnd, target_ws) => {
                let diff = self.wm.move_window_to_workspace(
                    self.primary_monitor.handle,
                    hwnd,
                    target_ws,
                );
                self.apply_cloak_diff(diff);
                self.refresh_mission_control_layout();
                self.trigger_island_toast(
                    format!("Moved to Desktop {target_ws}"),
                    Color::from_rgb8(10, 132, 255),
                );
                iced::Task::none()
            }
            Message::McCloseWindow(hwnd) => {
                close_window(hwnd);
                self.window_index.remove(&hwnd);
                self.snapshots.remove(&hwnd);
                self.wm.remove_window(hwnd);
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McSearchChanged(query) => {
                self.mc_state.search_query = query;
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McSearchSubmit => {
                if let Some(first_hwnd) = self.mc_layout.first_hwnd() {
                    let t = self.close_overlay();
                    self.focus_or_switch_window(first_hwnd);
                    t
                } else {
                    self.close_overlay()
                }
            }
            Message::McSelectWindow(hwnd) => {
                let t = self.close_overlay();
                self.focus_or_switch_window(hwnd);
                t
            }
            Message::LauncherSelectTab(tab) => {
                self.launcher_tab = tab;
                iced::Task::none()
            }
            Message::LauncherSearchChanged(q) => {
                self.launcher_query = q;
                iced::Task::none()
            }
            Message::LauncherSearchSubmit => {
                if self.launcher_tab == LauncherTab::Apps {
                    let target = filter_launcher_apps(&self.launcher_apps, &self.launcher_query)
                        .first()
                        .map(|a| a.launch_id.clone());
                    let t = self.close_overlay();
                    if let Some(launch_id) = target {
                        launch_installed_app(&launch_id);
                    }
                    t
                } else {
                    iced::Task::none()
                }
            }
            Message::LaunchInstalledApp(launch_id) => {
                let t = self.close_overlay();
                launch_installed_app(&launch_id);
                t
            }
            Message::LauncherPinApp(name, launch_id) => {
                let app_id = name.trim().to_lowercase();
                if !self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .any(|p| p.app_id == app_id || p.name.eq_ignore_ascii_case(&name))
                {
                    if let Some(h) = self.apps_folder_icons.get(&app_id) {
                        self.app_icons.insert(app_id.clone(), h.clone());
                    }
                    self.settings.dock.pinned_apps.push(PinnedApp {
                        app_id,
                        name: name.clone(),
                        launch_target: format!("shell:AppsFolder\\{launch_id}"),
                    });
                    self.settings.save();
                    self.sync_work_area(false);
                    self.sync_compositor_hit_region();
                    self.trigger_island_toast(
                        format!("Pinned {name} to Dock"),
                        Color::from_rgb8(10, 132, 255),
                    );
                } else {
                    self.trigger_island_toast(
                        format!("{name} already in Dock"),
                        Color::from_rgb8(160, 175, 200),
                    );
                }
                iced::Task::none()
            }
            Message::LauncherRunQuickAction(action) => {
                let close_ov = self.close_overlay();
                match action {
                    QuickActionId::OpenSettings => {
                        let t = self.toggle_settings();
                        return iced::Task::batch([close_ov, t]);
                    }
                    QuickActionId::TaskManager => launch_or_focus_task_manager(),
                    QuickActionId::ToggleTiling => {
                        self.sync_visible_windows();
                        let mode = self.wm.toggle_active_layout(self.primary_monitor.handle);
                        if mode == LayoutMode::AutoTile {
                            self.retile_active_workspace();
                        }
                    }
                    QuickActionId::ToggleWinTaskbar => {
                        self.settings.dock.hide_native_taskbar =
                            !self.settings.dock.hide_native_taskbar;
                        self.apply_settings_change(true);
                        self.settings.save();
                    }
                    QuickActionId::OpenDownloads => open_downloads_folder(),
                    QuickActionId::OpenRecycleBin => open_shell_uri("shell:RecycleBinFolder"),
                    QuickActionId::LockScreen => lock_screen(),
                    QuickActionId::Sleep => sleep_system(),
                }
                close_ov
            }
            Message::SwitchWorkspace(ws_id) => {
                self.switch_to(ws_id);
                if self.overlay_mode == OverlayMode::MissionControl {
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
                    if self.overlay_mode == OverlayMode::MissionControl {
                        self.mc_state.filter_workspace = Some(new_id);
                        self.refresh_mission_control_layout();
                    }
                }
                iced::Task::none()
            }
            Message::ActivateDockApp(app_id) => {
                self.active_popover = ActivePopover::None;
                let close_ov = self.close_overlay();
                let pinned_name = self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .find(|p| p.app_id == app_id)
                    .map(|p| p.name.clone());
                let mut matching: Vec<usize> = Vec::new();
                if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
                    for ws in &mon.workspaces {
                        for &hwnd in &ws.windows {
                            if self.window_index.get(&hwnd).is_some_and(|w| {
                                w.app_id == app_id
                                    || pinned_name
                                        .as_ref()
                                        .is_some_and(|n| w.app_name.eq_ignore_ascii_case(n))
                            }) {
                                matching.push(hwnd);
                            }
                        }
                    }
                }
                if matching.len() == 1 {
                    let target = matching[0];
                    if self.focused_hwnd == Some(target) && !is_window_minimized(target) {
                        minimize_window(target);
                        self.focused_hwnd = None;
                    } else {
                        self.focus_or_switch_window(target);
                    }
                } else if !matching.is_empty() {
                    let target = match self
                        .focused_hwnd
                        .and_then(|f| matching.iter().position(|&h| h == f))
                    {
                        Some(idx) => matching[(idx + 1) % matching.len()],
                        None => matching[0],
                    };
                    self.focus_or_switch_window(target);
                } else if let Some(pinned) = self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .find(|p| p.app_id == app_id)
                    .cloned()
                {
                    if !pinned.launch_target.is_empty() {
                        launch_pinned_target(&pinned.launch_target);
                        self.trigger_island_toast(
                            format!("Opening {}...", pinned.name),
                            Color::from_rgb8(10, 132, 255),
                        );
                    }
                }
                close_ov
            }
            Message::ToggleNativeTaskbar => {
                self.settings.dock.hide_native_taskbar = !self.settings.dock.hide_native_taskbar;
                self.apply_settings_change(true);
                self.settings.save();
                self.settings_dirty_at = None;
                iced::Task::none()
            }
            Message::ToggleAudioMute => {
                if let Some((vol, muted)) = toggle_master_mute() {
                    self.system_status.volume_pct = vol;
                    self.system_status.muted = muted;
                    let msg = if muted {
                        "Sound Muted".to_string()
                    } else {
                        format!("Volume {vol}%")
                    };
                    self.trigger_island_toast(
                        msg,
                        if muted {
                            Color::from_rgb8(255, 69, 58)
                        } else {
                            Color::from_rgb8(10, 132, 255)
                        },
                    );
                }
                iced::Task::none()
            }
            Message::SetAudioVolume(vol) => {
                if let Some((v, muted)) = set_master_volume(vol) {
                    self.system_status.volume_pct = v;
                    self.system_status.muted = muted;
                    self.trigger_island_toast(format!("Volume {v}%"), Color::from_rgb8(10, 132, 255));
                }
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
                    PlatformEvent::Hotkey(HotkeyAction::ToggleAppLauncher) => {
                        return self.open_app_launcher();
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
                        // Auto-close any open Top Bar popover when user clicks another app window!
                        if self.active_popover != ActivePopover::None && Some(hwnd) != self.shell_hwnd
                        {
                            self.active_popover = ActivePopover::None;
                            self.popover_spring.snap_to(0.0);
                            self.sync_compositor_hit_region();
                        }
                        if self.window_index.contains_key(&hwnd) {
                            self.focused_hwnd = Some(hwnd);
                            let _ = self.snapshot_worker.req_tx.send((hwnd, 800));
                        } else {
                            self.sync_visible_windows();
                            if self.window_index.contains_key(&hwnd) {
                                self.focused_hwnd = Some(hwnd);
                                let _ = self.snapshot_worker.req_tx.send((hwnd, 800));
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
                        self.hwnd_identity_cache.remove(&hwnd);
                        self.snapshots.remove(&hwnd);
                        self.wm.remove_window(hwnd);
                        if self.focused_hwnd == Some(hwnd) {
                            self.focused_hwnd = None;
                        }
                        self.sync_compositor_hit_region();
                        self.retile_active_workspace();
                    }
                }
                iced::Task::none()
            }
            Message::TickClock => {
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.clock_ticks = self.clock_ticks.wrapping_add(1);
                if self.clock_ticks % 2 == 0 {
                    self.system_status = query_system_status();
                }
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

    // -----------------------------------------------------------------------
    // Unified GPU Scene Graph View (1 SwapChain = Locked 120Hz VSync!)
    // -----------------------------------------------------------------------

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if self.settings_id == Some(id) {
            return view_settings(
                SettingsViewContext {
                    tab: self.settings_tab,
                    settings: &self.settings,
                    blurred_wallpaper: self.blurred_wallpaper.as_ref(),
                    launch_at_startup: self.launch_at_startup,
                    is_elevated: self.is_elevated,
                    os_info: &self.os_info_display,
                    config_path: &self.config_path_display,
                },
                Message::Settings,
            );
        }
        self.view_compositor()
    }

    fn view_compositor(&self) -> Element<'_, Message> {
        let mut layers: Vec<Element<'_, Message>> = Vec::with_capacity(6);

        // Layer 0: Mission Control / All Applications Fullscreen Overlay (0.0ms Spring Zoom!)
        match self.overlay_mode {
            OverlayMode::MissionControl => {
                layers.push(view_mission_control(
                    &self.wm,
                    self.primary_monitor.handle,
                    &self.mc_state,
                    &self.mc_layout,
                    self.overlay_spring.value,
                    self.settings.tiling.mc_show_card_actions,
                    &self.snapshots,
                    &self.app_icons,
                    self.blurred_wallpaper.as_ref(),
                    self.space_wallpaper.as_ref(),
                    Message::McFilterWorkspace,
                    Message::CreateWorkspace,
                    Message::McRemoveSpace,
                    Message::McSearchChanged,
                    Message::McSearchSubmit,
                    Message::McSelectWindow,
                    Message::McMoveWindowToSpace,
                    Message::McCloseWindow,
                    Message::CloseAllOverlays,
                ));
            }
            OverlayMode::AppLauncher => {
                layers.push(view_app_launcher(
                    &self.launcher_apps,
                    self.launcher_loading,
                    &self.launcher_query,
                    self.launcher_tab,
                    self.overlay_spring.value,
                    self.blurred_wallpaper.as_ref(),
                    Message::LauncherSearchChanged,
                    Message::LauncherSearchSubmit,
                    Message::LauncherSelectTab,
                    Message::LaunchInstalledApp,
                    Message::LauncherPinApp,
                    Message::LauncherRunQuickAction,
                    Message::CloseAllOverlays,
                ));
            }
            OverlayMode::None => {
                layers.push(Space::new(Length::Fill, Length::Fill).into());
            }
        }

        // Layer 1: Click-outside dismiss backdrop when any Popover is open
        if self.active_popover != ActivePopover::None {
            layers.push(
                mouse_area(Space::new(Length::Fill, Length::Fill))
                    .on_press(Message::ClosePopovers)
                    .into(),
            );
        }

        // Layer 2: Top Menu Bar (hidden cleanly during Mission Control / Launchpad)
        if self.settings.top_bar.enabled && self.overlay_mode == OverlayMode::None {
            layers.push(self.view_menu_bar_layer());
        }

        // Layer 3: Dynamic Island (ALWAYS above Menu Bar — zero Z-order fight, 120fps Apple Spring!)
        if self.settings.top_bar.dynamic_island_enabled && self.overlay_mode == OverlayMode::None {
            let (compact_w, compact_h) = self.island_compact_dims();
            let top_pad = if self.settings.top_bar.enabled {
                let base = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                base + ((self.settings.top_bar.height as f32 - compact_h) / 2.0).max(1.0)
            } else {
                4.0
            };
            let active_ws = self
                .wm
                .monitor(self.primary_monitor.handle)
                .map(|m| m.active_workspace)
                .unwrap_or(1);

            let island = view_dynamic_island(
                self.island_spring,
                compact_w,
                compact_h,
                &self.island_media,
                IslandAmbientStats {
                    cpu_pct: self.system_status.cpu_pct,
                    ram_pct: self.system_status.ram_pct,
                    workspace_id: active_ws,
                    date_label: &self.clock_text,
                },
                self.island_toast.as_ref().map(|(t, _)| t),
                self.island_eq_phase,
                Message::IslandHoverEnter,
                Message::IslandHoverExit,
                Message::MediaCmd(MediaCommand::Previous),
                Message::MediaCmd(MediaCommand::TogglePlayPause),
                Message::MediaCmd(MediaCommand::Next),
                Message::ToggleMissionControl,
                Message::ToggleAppLauncher,
                Message::ToggleSettings,
            );

            layers.push(
                container(island)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(iced::Padding {
                        top: top_pad,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .align_x(Alignment::Center)
                    .align_y(Alignment::Start)
                    .into(),
            );
        }

        // Layer 4: Instant 0.0ms macOS Popovers (100% Opaque Rich Vibrancy, 1:1 HitShape -> ZERO Black Flash!)
        if self.active_popover != ActivePopover::None {
            let top_offset = if self.settings.top_bar.enabled {
                let extra = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                self.settings.top_bar.height as f32 + extra + 6.0
            } else {
                10.0
            };

            let (popover_el, align_x, pad_top, pad_left, pad_right): (
                Element<'_, Message>,
                Alignment,
                f32,
                f32,
                f32,
            ) = match &self.active_popover {
                ActivePopover::AppleMenu => (
                    view_apple_menu_layer(
                        self.settings.top_bar.clear_glass,
                        self.blurred_wallpaper.as_ref(),
                        Message::OpenShellUri("ms-settings:about"),
                        Message::ToggleSettings,
                        Message::OpenShellUri("ms-settings:"),
                        Message::OpenShellUri("ms-windows-store:"),
                        Message::OpenTaskManager,
                        Message::SystemSleep,
                        Message::SystemRestart,
                        Message::SystemShutdown,
                        Message::SystemLock,
                        Message::Quit,
                    ),
                    Alignment::Start,
                    top_offset,
                    8.0,
                    0.0,
                ),
                ActivePopover::ControlCenter => {
                    let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
                    let os_info = format!(
                        "Win{} · {}% DPI",
                        if self.caps.build >= 22000 { "11" } else { "10" },
                        dpi_pct
                    );
                    let hc_on = self.settings.tiling.hot_corner != HotCorner::Off;
                    let hc_short = match self.settings.tiling.hot_corner {
                        HotCorner::Off => "Off",
                        HotCorner::TopLeft => "Top-Left",
                        HotCorner::TopRight => "Top-Right",
                        HotCorner::BottomLeft => "Bottom-Left",
                        HotCorner::BottomRight => "Bottom-Right",
                    };
                    let next_hc = if hc_on {
                        HotCorner::Off
                    } else {
                        HotCorner::TopLeft
                    };
                    let is_tiled =
                        self.wm.active_layout(self.primary_monitor.handle) == LayoutMode::AutoTile;
                    (
                        view_control_center_layer(
                            os_info,
                            self.system_status,
                            self.settings.dock.hide_native_taskbar,
                            hc_on,
                            hc_short,
                            is_tiled,
                            self.settings.top_bar.clear_glass,
                            self.blurred_wallpaper.as_ref(),
                            Message::OpenNetworkFlyout,
                            Message::ToggleAudioMute,
                            Message::SetAudioVolume,
                            Message::OpenSoundSettings,
                            Message::ToggleSettings,
                            Message::ToggleNativeTaskbar,
                            Message::Settings(SettingsMsg::HotCorner(next_hc)),
                            Message::ToggleActiveTiling,
                            Message::Quit,
                        ),
                        Alignment::End,
                        top_offset,
                        0.0,
                        10.0,
                    )
                }
                ActivePopover::Battery => (
                    view_battery_popover_layer(
                        self.system_status,
                        self.settings.top_bar.clear_glass,
                        self.blurred_wallpaper.as_ref(),
                        Message::SetPowerMode,
                        Message::OpenBatterySettings,
                    ),
                    Alignment::End,
                    top_offset,
                    0.0,
                    126.0,
                ),
                ActivePopover::DockMenu {
                    app_id,
                    app_name,
                    is_pinned,
                    is_running,
                    can_move_left,
                    can_move_right,
                    anchor_x_log,
                } => {
                    let scale = self.primary_monitor.scale_factor;
                    let d = self.dock_rect_physical();
                    let dock_top_log =
                        (d.top - self.primary_monitor.bounds.top) as f32 / scale;
                    let menu_h = dock_menu_height_logical(
                        *is_pinned,
                        *is_running,
                        *can_move_left || *can_move_right,
                    );
                    let menu_top = (dock_top_log - menu_h - 8.0).max(40.0);
                    let left = (*anchor_x_log - 109.0)
                        .clamp(10.0, self.primary_monitor.logical_width() - 228.0);
                    (
                        view_dock_context_menu(
                            app_name,
                            *is_pinned,
                            *is_running,
                            *can_move_left,
                            *can_move_right,
                            menu_h,
                            self.settings.top_bar.clear_glass,
                            self.blurred_wallpaper.as_ref(),
                            Message::DockPinToggle(app_id.clone(), app_name.clone()),
                            Message::DockMovePinned(app_id.clone(), -1),
                            Message::DockMovePinned(app_id.clone(), 1),
                            Message::DockMenuExpose(app_id.clone(), app_name.clone()),
                            Message::ActivateDockApp(app_id.clone()),
                            Message::DockMenuCloseApp(app_id.clone()),
                            Message::ToggleSettings,
                        ),
                        Alignment::Start,
                        menu_top,
                        left,
                        0.0,
                    )
                }
                ActivePopover::None => (
                    Space::new(0.0, 0.0).into(),
                    Alignment::Start,
                    0.0,
                    0.0,
                    0.0,
                ),
            };

            layers.push(
                container(popover_el)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(iced::Padding {
                        top: pad_top,
                        right: pad_right,
                        bottom: 0.0,
                        left: pad_left,
                    })
                    .align_x(align_x)
                    .align_y(Alignment::Start)
                    .into(),
            );
        }

        // Layer 5: Liquid Glass Dock V2 (Fish-Eye Magnification + Inline Tooltip + Soft GPU Shadow!)
        if self.settings.dock.enabled
            && !(self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now
                && self.overlay_mode == OverlayMode::None)
        {
            let groups = collect_dock_groups(
                &self.wm,
                self.primary_monitor.handle,
                &self.window_index,
                self.focused_hwnd,
                &self.settings.dock.pinned_apps,
                &self.running_dock_order,
            );
            let (dock_w_log, dock_h_log) = self.dock_capsule_size_logical();
            let dock_el = view_unified_dock(
                &self.settings,
                dock_w_log,
                dock_h_log,
                groups,
                &self.app_icons,
                self.overlay_mode == OverlayMode::MissionControl,
                self.overlay_mode == OverlayMode::AppLauncher,
                self.settings_id.is_some(),
                self.dock_hovered_slot,
                self.dock_mag_spring.value.clamp(0.0, 1.0),
                Message::ActivateDockApp,
                Message::DockRightClickApp,
                Message::DockHoverSlot,
                Message::DockLeave,
                Message::ToggleMissionControl,
                Message::ToggleAppLauncher,
                Message::OpenDownloads,
                Message::OpenRecycleBin,
                Message::ToggleSettings,
            );

            let edge_m = self.settings.dock.edge_margin as f32;
            let native_tb_bottom = if self.settings.dock.hide_native_taskbar {
                0.0
            } else {
                ((self.primary_monitor.bounds.bottom - self.original_work_area.bottom).max(0) as f32)
                    / self.primary_monitor.scale_factor
            };

            let (align_x, align_y, pad) = match self.settings.dock.position {
                DockPosition::Bottom => (
                    Alignment::Center,
                    Alignment::End,
                    iced::Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: edge_m + native_tb_bottom,
                        left: 0.0,
                    },
                ),
                DockPosition::Left => (
                    Alignment::Start,
                    Alignment::Center,
                    iced::Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: edge_m,
                    },
                ),
                DockPosition::Right => (
                    Alignment::End,
                    Alignment::Center,
                    iced::Padding {
                        top: 0.0,
                        right: edge_m,
                        bottom: 0.0,
                        left: 0.0,
                    },
                ),
            };

            layers.push(
                container(dock_el)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(pad)
                    .align_x(align_x)
                    .align_y(align_y)
                    .into(),
            );
        }

        stack(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_menu_bar_layer(&self) -> Element<'_, Message> {
        let active_app_name = self
            .focused_hwnd
            .and_then(|h| self.window_index.get(&h))
            .map(|w| w.app_name.clone())
            .unwrap_or_else(|| "Finder".into());

        let brand_mark = image(self.brand_emblem.clone())
            .width(Length::Fixed(14.0))
            .height(Length::Fixed(14.0));

        let mut left = row![button(brand_mark)
            .padding([3, 7])
            .style(menu_item_style(self.active_popover == ActivePopover::AppleMenu))
            .on_press(Message::TogglePopover(ActivePopover::AppleMenu)),]
        .spacing(4)
        .align_y(Alignment::Center);

        if self.settings.top_bar.show_app_name {
            left = left.push(
                text(active_app_name)
                    .size(13)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            );
        }

        if self.settings.top_bar.show_workspaces {
            left = left.push(Space::with_width(Length::Fixed(10.0)));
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
        }

        let is_tiled = self.wm.active_layout(self.primary_monitor.handle) == LayoutMode::AutoTile;
        let tile_label = if is_tiled { "Tile: ON" } else { "Float" };

        let mut right = row![].spacing(4).align_y(Alignment::Center);
        if self.settings.top_bar.show_tiling_badge {
            right = right.push(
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
            );
        }

        if self.settings.top_bar.show_system_icons {
            right = right
                .push(
                    button(network_signal_glyph(self.system_status.network_connected))
                        .padding([4, 7])
                        .style(menu_item_style(false))
                        .on_press(Message::OpenNetworkFlyout),
                )
                .push(
                    button(audio_volume_glyph(
                        self.system_status.volume_pct,
                        self.system_status.muted,
                    ))
                    .padding([4, 7])
                    .style(menu_item_style(self.system_status.muted))
                    .on_press(Message::TogglePopover(ActivePopover::ControlCenter)),
                );

            if let Some((pct, charging, _)) = self.system_status.battery {
                right = right.push(
                    button(battery_glyph(pct, charging))
                        .padding([3, 7])
                        .style(menu_item_style(self.active_popover == ActivePopover::Battery))
                        .on_press(Message::TogglePopover(ActivePopover::Battery)),
                );
            }
        }

        right = right
            .push(
                button(topbar_search_glyph())
                    .padding([4, 7])
                    .style(menu_item_style(self.overlay_mode == OverlayMode::AppLauncher))
                    .on_press(Message::ToggleAppLauncher),
            )
            .push(
                button(topbar_mc_glyph())
                    .padding([4, 7])
                    .style(menu_item_style(
                        self.overlay_mode == OverlayMode::MissionControl,
                    ))
                    .on_press(Message::ToggleMissionControl),
            )
            .push(
                button(topbar_control_center_glyph())
                    .padding([4, 7])
                    .style(menu_item_style(
                        self.active_popover == ActivePopover::ControlCenter,
                    ))
                    .on_press(Message::TogglePopover(ActivePopover::ControlCenter)),
            );

        if self.settings.top_bar.show_clock {
            right = right.push(
                button(
                    text(self.clock_text.clone())
                        .size(12)
                        .font(FONT_SEMIBOLD)
                        .color(Color::WHITE),
                )
                .padding([2, 8])
                .style(menu_item_style(false))
                .on_press(Message::OpenCalendarFlyout),
            );
        }

        let bar_h = self.settings.top_bar.height as f32;
        let alpha = self.settings.top_bar.opacity as f32 / 100.0;
        let floating = self.settings.top_bar.floating_island;
        let radius = if floating { 10.0 } else { 0.0 };

        let bar_box = container(
            row![left, Space::with_width(Length::Fill), right]
                .padding([0, 14])
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(bar_h))
        .align_y(Alignment::Center)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(
                18.0 / 255.0,
                21.0 / 255.0,
                30.0 / 255.0,
                alpha,
            ))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, if alpha > 0.05 { 0.10 } else { 0.0 }),
                width: if radius > 0.0 { 0.8 } else { 0.5 },
                radius: radius.into(),
            },
            ..Default::default()
        });

        let pad = if floating {
            iced::Padding {
                top: BAR_FLOAT_MARGIN_TOP,
                right: BAR_FLOAT_MARGIN_X,
                bottom: 0.0,
                left: BAR_FLOAT_MARGIN_X,
            }
        } else {
            iced::Padding::ZERO
        };

        container(bar_box)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(pad)
            .align_y(Alignment::Start)
            .into()
    }
}

// ---------------------------------------------------------------------------
// Helpers, Vector Glyphs & Entry Point
// ---------------------------------------------------------------------------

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

fn format_clock(clock_24h: bool) -> String {
    if clock_24h {
        Local::now().format("%a %b %d  %H:%M").to_string()
    } else {
        Local::now().format("%a %b %d  %I:%M %p").to_string()
    }
}

/// Procedurally renders a crisp 32×32 supersampled anti-aliased macOS-style Apple/Leaf crest
/// emblem for the top-left Menu Bar (zero missing-glyph boxes on Windows 10!).
fn build_macos_brand_emblem() -> image::Handle {
    const S: usize = 32;
    let mut rgba = vec![0u8; S * S * 4];
    for py in 0..S {
        for px in 0..S {
            let mut hits = 0u32;
            // 4x4 subpixel supersampling for razor-sharp anti-aliased edges
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (px as f32 + (sx as f32 + 0.5) * 0.25) / S as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) * 0.25) / S as f32;

                    // Classic twin-lobe apple body + right bite + tilted top leaf
                    let left_lobe = ((x - 0.37) / 0.27).powi(2) + ((y - 0.60) / 0.30).powi(2) <= 1.0;
                    let right_lobe =
                        ((x - 0.63) / 0.27).powi(2) + ((y - 0.60) / 0.30).powi(2) <= 1.0;
                    let bottom_taper =
                        ((x - 0.50) / 0.34).powi(2) + ((y - 0.68) / 0.25).powi(2) <= 1.0;
                    let bite = ((x - 0.89) / 0.16).powi(2) + ((y - 0.55) / 0.18).powi(2) <= 1.0;
                    let top_notch =
                        ((x - 0.50) / 0.10).powi(2) + ((y - 0.29) / 0.08).powi(2) <= 1.0;

                    // Tilted leaf at top-right
                    let lx = x - 0.56;
                    let ly = y - 0.18;
                    let rx = lx * 0.78 - ly * 0.62;
                    let ry = lx * 0.62 + ly * 0.78;
                    let leaf = (rx / 0.13).powi(2) + (ry / 0.065).powi(2) <= 1.0;

                    let inside_body = (left_lobe || right_lobe || bottom_taper) && !bite && !top_notch;
                    if inside_body || leaf {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let a = ((hits as f32 / 16.0) * 255.0).round() as u8;
                let idx = (py * S + px) * 4;
                rgba[idx] = 255;
                rgba[idx + 1] = 255;
                rgba[idx + 2] = 255;
                rgba[idx + 3] = a;
            }
        }
    }
    image::Handle::from_rgba(S as u32, S as u32, rgba)
}

fn network_signal_glyph<'a>(connected: bool) -> Element<'a, Message> {
    let col = if connected {
        Color::from_rgba8(255, 255, 255, 0.92)
    } else {
        Color::from_rgba8(255, 159, 10, 0.75)
    };
    let bar = |h: f32, active: bool| {
        let c = if active {
            col
        } else {
            Color::from_rgba8(255, 255, 255, 0.25)
        };
        container(Space::new(2.5, h)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border {
                radius: 1.2.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![bar(4.5, true), bar(8.0, connected), bar(11.5, connected)]
        .spacing(2)
        .align_y(Alignment::End)
        .into()
}

fn audio_volume_glyph<'a>(volume_pct: u8, muted: bool) -> Element<'a, Message> {
    let base = container(Space::new(5.0, 7.0)).style(move |_t: &Theme| container::Style {
        background: Some(Background::Color(if muted {
            Color::from_rgba8(255, 110, 100, 0.92)
        } else {
            Color::from_rgba8(255, 255, 255, 0.92)
        })),
        border: Border {
            radius: 1.5.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    if muted {
        let x_dot = container(Space::new(4.5, 4.5)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgb8(255, 69, 58))),
            border: Border {
                radius: 2.25.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        return row![base, x_dot]
            .spacing(3)
            .align_y(Alignment::Center)
            .into();
    }
    let wave = |h: f32, on: bool| {
        let c = if on {
            Color::from_rgba8(255, 255, 255, 0.90)
        } else {
            Color::from_rgba8(255, 255, 255, 0.22)
        };
        container(Space::new(2.0, h)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(c)),
            border: Border {
                radius: 1.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![
        base,
        wave(6.0, volume_pct >= 1),
        wave(9.5, volume_pct >= 35),
        wave(12.5, volume_pct >= 70),
    ]
    .spacing(1.5)
    .align_y(Alignment::Center)
    .into()
}

fn battery_glyph<'a>(pct: u8, charging: bool) -> Element<'a, Message> {
    let fill_color = if charging {
        Color::from_rgb8(48, 209, 88)
    } else if pct <= 20 {
        Color::from_rgb8(255, 159, 10)
    } else {
        Color::from_rgba8(255, 255, 255, 0.92)
    };
    let fill_w = ((pct as f32 / 100.0) * 16.0).clamp(2.0, 16.0);
    let body = container(
        container(Space::new(fill_w, 7.0)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(fill_color)),
            border: Border {
                radius: 1.5.into(),
                ..Default::default()
            },
            ..Default::default()
        }),
    )
    .width(Length::Fixed(20.0))
    .height(Length::Fixed(11.0))
    .padding(2)
    .align_y(Alignment::Center)
    .style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.72),
            width: 1.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    });
    let cap = container(Space::new(2.0, 5.0)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.72))),
        border: Border {
            radius: 1.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    row![
        text(format!("{pct}%"))
            .size(11)
            .color(Color::from_rgba8(235, 240, 250, 0.85)),
        row![body, cap].spacing(1).align_y(Alignment::Center),
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into()
}

fn topbar_search_glyph<'a>() -> Element<'a, Message> {
    let lens = container(Space::new(9.5, 9.5)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border {
            color: Color::from_rgba8(255, 255, 255, 0.92),
            width: 1.6,
            radius: 5.0.into(),
        },
        ..Default::default()
    });
    let handle = container(Space::new(3.5, 2.0)).style(|_t: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.88))),
        border: Border {
            radius: 1.0.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    row![lens, handle].spacing(1).align_y(Alignment::End).into()
}

fn topbar_mc_glyph<'a>() -> Element<'a, Message> {
    let sq = |alpha: f32| {
        container(Space::new(5.5, 4.5)).style(move |_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
            border: Border {
                radius: 1.2.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    column![
        row![sq(0.95), sq(0.65)].spacing(1.5),
        row![sq(0.65), sq(0.95)].spacing(1.5),
    ]
    .spacing(1.5)
    .into()
}

fn topbar_control_center_glyph<'a>() -> Element<'a, Message> {
    let pill = |knob_right: bool| {
        let knob = container(Space::new(4.0, 4.0)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::WHITE)),
            border: Border {
                radius: 2.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let content = if knob_right {
            row![Space::with_width(Length::Fixed(5.0)), knob]
        } else {
            row![knob, Space::with_width(Length::Fixed(5.0))]
        };
        container(content)
            .padding(1)
            .style(|_t: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.28))),
                border: Border {
                    color: Color::from_rgba8(255, 255, 255, 0.72),
                    width: 0.8,
                    radius: 3.5.into(),
                },
                ..Default::default()
            })
    };
    column![pill(false), pill(true)].spacing(2).into()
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

fn dock_menu_height_logical(is_pinned: bool, is_running: bool, can_move: bool) -> f32 {
    let mut h = 98.0; // header + Pin/Unpin + Dock Settings + separators + padding
    if is_pinned && can_move {
        h += 31.0; // Move Left / Move Right row
    }
    if is_running {
        h += 98.0; // Expose + Focus/Minimize + Close Window + separators
    }
    h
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
