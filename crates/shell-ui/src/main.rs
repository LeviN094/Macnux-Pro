#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_launcher;
mod compositor_views;
mod dynamic_island;
mod icons;
mod mission_control;
mod settings_view;
mod spring;
mod theme;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local};
use iced::font::Font;
use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named, Key};
use iced::mouse::{self, ScrollDelta};
use iced::widget::{
    button, column, container, image, mouse_area, row, stack, text, text_input, Space,
};
use iced::window;
use iced::{Alignment, Background, Border, Color, Element, Length, Point, Size, Subscription, Theme};
use tracing::{info, warn};

use crate::icons::{ui_icon, IconSize, IconState, UiIcon};
use crate::theme::{Palette, FONT_SEMIBOLD};

use app_launcher::{
    filter_launcher_apps, first_matching_quick_action, launcher_search_id, view_app_launcher,
    LauncherApp, LauncherTab, QuickActionId,
};
use compositor_views::{
    collect_dock_groups, tray_popover_height_logical, view_apple_menu_layer,
    view_battery_popover_layer, view_calendar_popover, view_control_center_layer,
    view_dock_context_menu, view_dock_tooltip, view_system_tray_popover, view_unified_dock,
    view_wifi_popover, wifi_popover_height_logical, ActivePopover, DockUtilityIcons,
    PendingPowerAction, TrayItemView, APPLE_MENU_H, APPLE_MENU_W, BATTERY_POPOVER_H,
    BATTERY_POPOVER_W, CALENDAR_POPOVER_H, CALENDAR_POPOVER_W, CONTROL_CENTER_H, CONTROL_CENTER_W,
    TRAY_POPOVER_W, WIFI_POPOVER_W,
};
use dynamic_island::{
    view_dynamic_island, IslandAmbientStats, IslandHudToast, IslandMediaView, IslandSpring,
    ISLAND_COMPACT_AMBIENT_W, ISLAND_COMPACT_MEDIA_W, ISLAND_EXPANDED_H, ISLAND_EXPANDED_W,
};
use mission_control::{
    compute_expose_layout, search_input_id, view_mission_control, ExposeLayout,
    MissionControlState, MC_STAGE_PAD_X,
};
use settings_view::{
    view_settings, SettingsMsg, SettingsTab, SettingsViewContext, SETTINGS_H, SETTINGS_W,
    SETTINGS_WINDOW_TITLE,
};
use spring::Spring;
use win32_platform::apps::{launch_installed_app, spawn_installed_apps_loader, InstalledApp};
use win32_platform::events::{
    acquire_single_instance_mutex, cursor_position, foreground_window, is_fullscreen_app_active,
    is_fullscreen_game_active, is_left_mouse_button_down, is_right_mouse_button_down,
    spawn_platform_event_listener, HotkeyAction, PlatformEvent,
};
use win32_platform::icon::{
    custom_icons_dir, extract_app_icon_rgba, extract_known_folder_icon_rgba,
    load_custom_icon_override, render_generic_fallback_app_icon, render_macos_utility_icon,
    resolve_macos_system_icon_for_app, KnownFolderIcon, MacUtilityIcon,
};
use win32_platform::monitor::{enumerate_monitors, MonitorInfo, Rect};
use win32_platform::region::{apply_multi_shape_hit_region, clear_hit_region, HitShape};
use win32_platform::smtc::{spawn_smtc_bridge, MediaCommand, SmtcBridge};
use win32_platform::snapshot::{
    capture_blurred_screen_region, spawn_snapshot_worker, SnapshotWorker,
};
use win32_platform::startup::{
    is_launch_at_startup_enabled, is_running_elevated, open_config_folder, relaunch_as_admin,
    set_launch_at_startup,
};
use win32_platform::system_status::{
    launch_or_focus_task_manager, launch_pinned_target, lock_screen, open_downloads_folder,
    open_shell_uri, query_power_mode, query_system_status, restart_system, set_master_volume,
    set_power_mode, shutdown_system, sleep_system, spawn_system_status_worker, toggle_master_mute,
    PowerMode, SystemStatus,
};
use win32_platform::taskbar::{
    get_native_taskbar_autohide, get_primary_work_area, is_native_taskbar_visible,
    is_windows_flyout_focused, set_desktop_icons_visible, set_native_taskbar_autohide,
    set_native_taskbar_visible, set_primary_work_area, AppBarRegistration, BarEdge,
};
use win32_platform::tray::{
    invoke_tray_click, open_native_tray_flyout, spawn_tray_worker, TrayIconInfo,
};
use win32_platform::wallpaper::{current_wallpaper_path, load_wallpaper_assets};
use win32_platform::wifi::{spawn_wifi_worker, WifiCommand, WifiSnapshot};
use win32_platform::window::{
    apply_rounded_window_region, bring_to_topmost_no_activate, close_window,
    ensure_window_bounds_physical, enumerate_app_windows, focus_window, is_tileable_window,
    is_window_minimized, is_window_overlapping_rect, mark_as_shell_tool_window,
    minimize_window_toward_edge, position_tiled_window, reflow_maximized_windows,
    set_window_bounds_physical, set_window_cloaked, set_window_no_activate, NativeWindowInfo,
};
use win32_platform::{enable_per_monitor_dpi, PlatformCapabilities};
use wm_core::settings::{
    DockAvoidance, DockIconStyle, DockPosition, HotCorner, PinnedApp, PresetId, ShellSettings,
};
use wm_core::tiling::{compute_master_stack_layout, TileRect};
use wm_core::{CloakDiff, LayoutMode, WorkspaceId, WorkspaceManager};

const COMPOSITOR_TITLE: &str = "Macnux Pro — Compositor";
const BAR_FLOAT_MARGIN_X: f32 = 10.0;
const BAR_FLOAT_MARGIN_TOP: f32 = 6.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Crash-Safe Watchdog Client
// ---------------------------------------------------------------------------

struct WatchdogClient {
    _child: Option<Child>,
    stdin: Option<ChildStdin>,
    cloaked: Arc<Mutex<HashSet<usize>>>,
    taskbar_hidden: Arc<Mutex<bool>>,
    orig_taskbar_autohide: bool,
    original_work_area: Arc<Mutex<Option<Rect>>>,
    primary_monitor_handle: usize,
}

impl WatchdogClient {
    fn spawn(orig_wa: Option<Rect>, primary_monitor_handle: usize) -> Self {
        let cloaked = Arc::new(Mutex::new(HashSet::new()));
        let taskbar_hidden = Arc::new(Mutex::new(false));
        let orig_taskbar_autohide = get_native_taskbar_autohide();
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
                set_native_taskbar_autohide(orig_taskbar_autohide);
                set_native_taskbar_visible(true);
            }
            if let Some(wa) = panic_wa.lock().ok().and_then(|g| *g) {
                set_primary_work_area(wa);
            }
            prev_hook(info);
        }));

        let watchdog_path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|dir| dir.join("Macnux-Pro-watchdog.exe")));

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
                        warn!(?err, "Could not spawn Macnux-Pro-watchdog.exe");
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
            orig_taskbar_autohide,
            original_work_area,
            primary_monitor_handle,
        };
        if let Some(stdin) = client.stdin.as_mut() {
            let _ = writeln!(
                stdin,
                "TASKBAR_ORIG_AUTOHIDE {}",
                if orig_taskbar_autohide { 1 } else { 0 }
            );
            let _ = stdin.flush();
        }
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
        let was_hidden = self.taskbar_hidden.lock().map(|g| *g).unwrap_or(false);
        if let Ok(mut guard) = self.taskbar_hidden.lock() {
            *guard = hidden;
        }
        if let Some(stdin) = self.stdin.as_mut() {
            let _ = writeln!(stdin, "TASKBAR_HIDDEN {}", if hidden { 1 } else { 0 });
            let _ = stdin.flush();
        }
        if hidden {
            // Enable ABS_AUTOHIDE on Shell_TrayWnd so explorer.exe natively releases the 40-50px
            // bottom work-area strip, THEN SW_HIDE it so hovering bottom never reveals Win Taskbar!
            if !was_hidden {
                set_native_taskbar_autohide(true);
            }
            set_native_taskbar_visible(false);
        } else {
            if was_hidden {
                set_native_taskbar_autohide(self.orig_taskbar_autohide);
            }
            set_native_taskbar_visible(true);
        }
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
struct DockDragState {
    app_id: String,
    app_name: String,
    is_pinned: bool,
    start_cursor: (i32, i32),
    dragging: bool,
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
    DockIconMouseDown(String, String, bool),
    DockMouseUp,
    DockMiddleClickApp(String, String),
    DockScrollApp(String, bool),
    DockRightClickApp(String, String),
    DockPinToggle(String, String),
    DockMovePinned(String, isize),
    DockMenuExpose(String, String),
    DockMenuCloseApp(String),
    DockMenuCloseAll(String),
    TopBarScrollWorkspace(isize),
    TopBarScrollVolume(i8),
    IslandHoverEnter,
    IslandHoverExit,
    MediaCmd(MediaCommand),
    OpenBatterySettings,
    OpenSoundSettings,
    OpenDownloads,
    OpenRecycleBin,
    TrayLeftClick(usize, u32, u32),
    TrayRightClick(usize, u32, u32),
    TrayRefresh,
    OpenNativeTray,
    WifiConnect(String),
    WifiDisconnect,
    WifiRefresh,
    OpenWifiSettings,
    CalendarShiftMonth(i32),
    CalendarResetToday,
    OpenDateTimeSettings,
    OpenShellUri(&'static str),
    OpenTaskManager,
    SystemSleep,
    RequestPowerAction(PendingPowerAction),
    CancelPowerAction,
    SystemRestart,
    SystemShutdown,
    SystemLock,
    Settings(SettingsMsg),
    McFilterWorkspace(Option<WorkspaceId>),
    McRemoveSpace(WorkspaceId),
    McMoveWindowToSpace(usize, WorkspaceId),
    McCloseWindow(usize),
    McHoverWindow(Option<usize>),
    McHoverSpace(Option<WorkspaceId>),
    McSearchChanged(String),
    McSearchSubmit,
    McNavigateKbd(isize),
    McSelectWindow(usize),
    LauncherSelectTab(LauncherTab),
    LauncherRefreshApps,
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
    /// Live blurred screen capture directly behind the currently open Popover + its avg luma (`0..=255`).
    popover_backdrop: Option<(image::Handle, u8)>,
    overlay_spring: Spring,
    popover_spring: Spring,
    island_spring: IslandSpring,
    dock_mag_spring: Spring,
    last_anim_frame: Option<Instant>,

    // Hit-test region cache
    last_hit_regions: Option<Vec<HitShape>>,
    hit_region_fullscreen: bool,
    fullscreen_app_active: bool,
    last_wallpaper_path: Option<std::path::PathBuf>,

    // Dock hover & drag-and-drop state
    dock_hovered_slot: Option<usize>,
    dock_hovered_label: Option<String>,
    dock_drag: Option<DockDragState>,
    dock_auto_hidden_now: bool,
    running_dock_order: Vec<String>,

    // Dynamic Island & SMTC
    island_collapse_at: Option<Instant>,
    island_media: IslandMediaView,
    island_toast: Option<(IslandHudToast, Instant)>,
    last_uipi_toast_at: Option<Instant>,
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
    status_rx: Receiver<SystemStatus>,
    tray_items: Vec<TrayItemView>,
    tray_req_tx: std::sync::mpsc::Sender<()>,
    tray_res_rx: Receiver<Vec<TrayIconInfo>>,
    wifi_snapshot: WifiSnapshot,
    wifi_scanning: bool,
    wifi_req_tx: std::sync::mpsc::Sender<WifiCommand>,
    wifi_res_rx: Receiver<WifiSnapshot>,
    cal_year: i32,
    cal_month: u32,
    popover_mouse_was_down: bool,
    tray_click_grace_until: Option<Instant>,
    pending_power_action: Option<PendingPowerAction>,
    clock_ticks: u32,
    clock_text: String,
    snapshots: HashMap<usize, image::Handle>,
    snapshot_worker: SnapshotWorker,
    pending_snapshot: Option<(usize, Instant)>,
    app_icons: HashMap<String, image::Handle>,
    apps_folder_icons: HashMap<String, image::Handle>,
    dock_utility_icons: DockUtilityIcons,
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
        if settings.hide_desktop_icons {
            set_desktop_icons_visible(false);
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

        let squircle_mode = settings.dock.icon_style == DockIconStyle::MacOsSquircle;
        let (tray_req_tx, tray_res_rx) = spawn_tray_worker();
        let (wifi_req_tx, wifi_res_rx) = spawn_wifi_worker();
        let _ = wifi_req_tx.send(WifiCommand::Scan);
        let today_now = Local::now().date_naive();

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
            popover_backdrop: None,
            overlay_spring: Spring::snappy(0.0),
            popover_spring: Spring::snappy(0.0),
            island_spring: IslandSpring::default(),
            dock_mag_spring: Spring::silk(0.0),
            last_anim_frame: None,
            last_hit_regions: None,
            hit_region_fullscreen: false,
            fullscreen_app_active: false,
            last_wallpaper_path: current_wallpaper_path(),
            dock_hovered_slot: None,
            dock_hovered_label: None,
            dock_drag: None,
            dock_auto_hidden_now: false,
            running_dock_order: Vec::new(),
            island_collapse_at: None,
            island_media: IslandMediaView::default(),
            island_toast: None,
            last_uipi_toast_at: None,
            island_eq_phase: 0,
            smtc: spawn_smtc_bridge(),
            mc_state: MissionControlState::default(),
            mc_layout: ExposeLayout::default(),
            launcher_apps: Vec::new(),
            launcher_loading: true,
            launcher_query: String::new(),
            launcher_tab: LauncherTab::Apps,
            apps_loader_rx: Some(spawn_installed_apps_loader(128, squircle_mode)),
            top_appbar: None,
            dock_appbar: None,
            last_applied_work_area: None,
            original_work_area,
            system_status: query_system_status(),
            status_rx: spawn_system_status_worker(),
            tray_items: Vec::new(),
            tray_req_tx,
            tray_res_rx,
            wifi_snapshot: WifiSnapshot::default(),
            wifi_scanning: false,
            wifi_req_tx,
            wifi_res_rx,
            cal_year: today_now.year(),
            cal_month: today_now.month(),
            popover_mouse_was_down: false,
            tray_click_grace_until: None,
            pending_power_action: None,
            clock_ticks: 0,
            clock_text,
            snapshots: HashMap::new(),
            snapshot_worker: spawn_snapshot_worker(),
            pending_snapshot: None,
            app_icons: HashMap::new(),
            apps_folder_icons: HashMap::new(),
            dock_utility_icons: build_dock_utility_icons(squircle_mode),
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
        let input_events = iced::event::listen_with(|event, _status, _window_id| match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
                Key::Named(Named::Escape) => Some(Message::CloseAllOverlays),
                Key::Named(Named::ArrowLeft) => Some(Message::McNavigateKbd(-1)),
                Key::Named(Named::ArrowRight) | Key::Named(Named::Tab) => {
                    Some(Message::McNavigateKbd(1))
                }
                _ => None,
            },
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::DockMouseUp)
            }
            _ => None,
        });
        let poll = iced::time::every(Duration::from_millis(120)).map(|_| Message::UiPollTick);
        // Unified 120Hz VSync clock: runs ONLY while at least one spring is moving -> 0% idle CPU!
        let anim = if self.any_spring_animating() {
            window::frames().map(Message::AnimFrame)
        } else {
            Subscription::none()
        };
        Subscription::batch([clock, events, input_events, poll, anim])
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

    fn dock_utility_count(&self) -> f32 {
        let mut utility_count = 2.0; // Mission Control + All Applications
        if self.settings.dock.show_downloads {
            utility_count += 1.0;
        }
        if self.settings.dock.show_trash {
            utility_count += 1.0;
        }
        if !self.settings.top_bar.enabled {
            utility_count += 1.0;
        }
        utility_count
    }

    /// Auto-Shrink Icon Size: automatically scales Dock icons down cleanly when many apps are
    /// open (especially on Left/Right vertical Docks) so icons NEVER overflow or get clipped!
    fn effective_dock_icon_size(&self) -> f32 {
        let b = self.primary_monitor.bounds;
        let scale = self.primary_monitor.scale_factor;
        let configured = self.settings.dock.icon_size as f32;
        let total_items = (self.count_grouped_apps() as f32 + self.dock_utility_count()).max(1.0);
        let gap = self.settings.dock.icon_spacing as f32;
        let max_primary = match self.settings.dock.position {
            DockPosition::Bottom => (b.width() as f32 / scale - 24.0) * 0.94,
            DockPosition::Left | DockPosition::Right => {
                let top_res = if self.settings.top_bar.enabled {
                    self.settings.top_bar.height as f32 + 10.0
                } else {
                    12.0
                };
                ((b.height() as f32 / scale) - top_res - 24.0) * 0.92
            }
        };
        let fixed_overhead = total_items * gap + 1.0 + 14.0;
        let max_cell = ((max_primary - fixed_overhead) / total_items).max(20.0);
        let btn_pad = if configured <= 28.0 { 2.0 } else { 4.0 };
        configured.min((max_cell - btn_pad).max(18.0)).floor()
    }

    fn dock_slot_thickness_logical(&self) -> f32 {
        let icon = self.effective_dock_icon_size();
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let capsule_pad = 8.0;
        let indicator_h = if self.settings.dock.show_running_indicators {
            6.0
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
        let icon = self.effective_dock_icon_size();
        let n_apps = self.count_grouped_apps() as f32;
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let cell = icon + btn_pad;
        let gap = self.settings.dock.icon_spacing as f32;
        let total_items = n_apps + self.dock_utility_count();
        let mag_extra = if self.dock_hovered_slot.is_some() && self.settings.dock.magnification > 0
        {
            let mf = self.settings.dock.magnification as f32 / 100.0;
            icon * 0.34 * mf * self.dock_mag_spring.value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let primary_len =
            (total_items * cell + total_items * gap + 7.0 + 18.0 + mag_extra).max(116.0);
        let thick = self.dock_slot_thickness_logical();
        let max_w = (b.width() as f32 / scale) - 20.0;
        let max_h = (b.height() as f32 / scale) - 48.0;
        match self.settings.dock.position {
            DockPosition::Bottom => (primary_len.min(max_w), thick),
            DockPosition::Left | DockPosition::Right => (thick, primary_len.min(max_h)),
        }
    }

    /// Exact logical `(label, width, height, left, top)` for the redesigned macOS Dock Hover Tooltip Pill.
    fn dock_tooltip_rect_logical(&self) -> Option<(String, f32, f32, f32, f32)> {
        if self.active_popover != ActivePopover::None
            || self.dock_drag.as_ref().is_some_and(|d| d.dragging)
            || !self.settings.dock.enabled
            || (self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now)
        {
            return None;
        }
        let slot_idx = self.dock_hovered_slot?;
        let label = self.dock_hovered_label.as_ref()?.clone();
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let d = self.dock_rect_physical();
        let mon_w = self.primary_monitor.logical_width();
        let mon_h = self.primary_monitor.logical_height();

        let icon = self.effective_dock_icon_size();
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let cell = icon + btn_pad;
        let gap = self.settings.dock.icon_spacing as f32;
        let n_apps = self.count_grouped_apps();
        let divider_extra = if slot_idx >= n_apps { gap + 7.0 } else { 0.0 };
        let slot_center_offset = 9.0 + (slot_idx as f32) * (cell + gap) + divider_extra + cell / 2.0;

        let pill_w = ((label.chars().count() as f32) * 7.2 + 24.0).clamp(62.0, 224.0);
        let pill_h = 26.0;
        let caret = 6.0;
        match self.settings.dock.position {
            DockPosition::Bottom => {
                let tw = pill_w;
                let th = pill_h + caret;
                let dock_left = (d.left - b.left) as f32 / scale;
                let dock_top = (d.top - b.top) as f32 / scale;
                let left = (dock_left + slot_center_offset - tw / 2.0)
                    .clamp(8.0, mon_w - tw - 8.0);
                let top = (dock_top - th - 5.0).max(34.0);
                Some((label, tw, th, left, top))
            }
            DockPosition::Left => {
                let tw = pill_w + caret;
                let th = pill_h;
                let dock_right = (d.right - b.left) as f32 / scale;
                let dock_top = (d.top - b.top) as f32 / scale;
                let left = (dock_right + 6.0).clamp(8.0, mon_w - tw - 8.0);
                let top = (dock_top + slot_center_offset - th / 2.0)
                    .clamp(34.0, mon_h - th - 8.0);
                Some((label, tw, th, left, top))
            }
            DockPosition::Right => {
                let tw = pill_w + caret;
                let th = pill_h;
                let dock_left = (d.left - b.left) as f32 / scale;
                let dock_top = (d.top - b.top) as f32 / scale;
                let left = (dock_left - tw - 6.0).clamp(8.0, mon_w - tw - 8.0);
                let top = (dock_top + slot_center_offset - th / 2.0)
                    .clamp(34.0, mon_h - th - 8.0);
                Some((label, tw, th, left, top))
            }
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
            let gap = (5.0 * scale).round() as i32;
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

        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;

        // Atomically update existing AppBars in-place (`update`) instead of `ABM_REMOVE` +
        // `DestroyWindow` + `sleep(20ms)` so moving the Dock between Bottom / Left / Right NEVER
        // causes a white flash on the taskbar area!
        if self.settings.top_bar.enabled {
            let extra = if self.settings.top_bar.floating_island {
                BAR_FLOAT_MARGIN_TOP
            } else {
                0.0
            };
            let top_h = ((self.settings.top_bar.height as f32 + extra) * scale).round() as i32;
            let top_rect = Rect {
                left: b.left,
                top: b.top,
                right: b.right,
                bottom: b.top + top_h,
            };
            if let Some(ref mut top) = self.top_appbar {
                top.update(BarEdge::Top, top_rect);
            } else {
                self.top_appbar = Some(AppBarRegistration::register(BarEdge::Top, top_rect));
            }
        } else {
            self.top_appbar = None;
        }

        let desired_dock_reg = if self.settings.dock.enabled
            && self.settings.dock.avoidance == DockAvoidance::ReserveSpace
        {
            let dock_rect = self.dock_rect_physical();
            let gap = (5.0 * scale).round() as i32;
            match self.settings.dock.position {
                DockPosition::Bottom => {
                    let bottom_anchor = if self.settings.dock.hide_native_taskbar {
                        b.bottom
                    } else {
                        self.original_work_area.bottom
                    };
                    let extra_h = bottom_anchor - (dock_rect.top - gap);
                    if extra_h > 0 {
                        Some((
                            BarEdge::Bottom,
                            Rect {
                                left: b.left,
                                top: bottom_anchor - extra_h,
                                right: b.right,
                                bottom: bottom_anchor,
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
            }
        } else {
            None
        };

        if let Some((edge, rect)) = desired_dock_reg {
            if let Some(ref mut dock) = self.dock_appbar {
                dock.update(edge, rect);
            } else {
                self.dock_appbar = Some(AppBarRegistration::register(edge, rect));
            }
        } else {
            self.dock_appbar = None;
        }

        if reflow_now {
            reflow_maximized_windows(self.primary_monitor.handle, wa);
        }
    }

    fn dock_stage_insets_logical(&self) -> (f32, f32, f32) {
        if !self.settings.dock.enabled {
            return (MC_STAGE_PAD_X, MC_STAGE_PAD_X, 34.0);
        }
        let thick = self.dock_slot_thickness_logical() + self.settings.dock.edge_margin as f32;
        let native_tb_bottom = if self.settings.dock.hide_native_taskbar {
            0.0
        } else {
            ((self.primary_monitor.bounds.bottom - self.original_work_area.bottom).max(0) as f32)
                / self.primary_monitor.scale_factor
        };
        match self.settings.dock.position {
            DockPosition::Bottom => (
                MC_STAGE_PAD_X,
                MC_STAGE_PAD_X,
                (thick + native_tb_bottom + 24.0).max(72.0),
            ),
            DockPosition::Left => ((thick + 28.0).max(MC_STAGE_PAD_X), MC_STAGE_PAD_X, 34.0),
            DockPosition::Right => (MC_STAGE_PAD_X, (thick + 28.0).max(MC_STAGE_PAD_X), 34.0),
        }
    }

    fn dock_menu_rect_logical(
        &self,
        is_pinned: bool,
        is_running: bool,
        can_move: bool,
        windows_count: usize,
        anchor_x_log: f32,
        anchor_y_log: f32,
    ) -> (f32, f32, f32, f32) {
        let scale = self.primary_monitor.scale_factor;
        let b = self.primary_monitor.bounds;
        let d = self.dock_rect_physical();
        let mon_w = self.primary_monitor.logical_width();
        let mon_h = self.primary_monitor.logical_height();
        let top_min = if self.settings.top_bar.enabled {
            self.settings.top_bar.height as f32 + 8.0
        } else {
            10.0
        };
        let menu_w = 224.0;
        let menu_h = dock_menu_height_logical(is_pinned, is_running, can_move, windows_count);
        match self.settings.dock.position {
            DockPosition::Bottom => {
                let dock_top_log = (d.top - b.top) as f32 / scale;
                let left = (anchor_x_log - menu_w / 2.0).clamp(10.0, mon_w - menu_w - 10.0);
                let top = (dock_top_log - menu_h - 8.0).clamp(top_min, mon_h - menu_h - 10.0);
                (menu_w, menu_h, left, top)
            }
            DockPosition::Left => {
                let dock_right_log = (d.right - b.left) as f32 / scale;
                let left = (dock_right_log + 8.0).clamp(10.0, mon_w - menu_w - 10.0);
                let top = (anchor_y_log - menu_h / 2.0).clamp(top_min, mon_h - menu_h - 10.0);
                (menu_w, menu_h, left, top)
            }
            DockPosition::Right => {
                let dock_left_log = (d.left - b.left) as f32 / scale;
                let left = (dock_left_log - menu_w - 8.0).clamp(10.0, mon_w - menu_w - 10.0);
                let top = (anchor_y_log - menu_h / 2.0).clamp(top_min, mon_h - menu_h - 10.0);
                (menu_w, menu_h, left, top)
            }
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

        // Auto-hide Top Bar, Dynamic Island & Dock completely when a Borderless/Exclusive
        // fullscreen video (YouTube F, VLC, Netflix) or game is active!
        if self.fullscreen_app_active {
            let empty: Vec<HitShape> = Vec::new();
            if self.last_hit_regions.as_ref() != Some(&empty) {
                self.last_hit_regions = Some(empty.clone());
                apply_multi_shape_hit_region(hwnd, &empty);
            }
            return;
        }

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

        // 2. Dynamic Island hit-region: use stable expanded bounds while animating so we NEVER
        // spam Win32 `SetWindowRgn` at 60/120Hz (which caused jagged/stuttering pill edges)!
        if self.settings.top_bar.enabled
            && self.settings.top_bar.dynamic_island_enabled
            && !is_fullscreen_game_active()
        {
            let (cw, ch) = self.island_compact_dims();
            let is_open_or_animating =
                self.island_spring.target > 0.5 || self.island_spring.value > 0.01;
            let (pw, ph, pr) = if is_open_or_animating {
                (ISLAND_EXPANDED_W + 24.0, ISLAND_EXPANDED_H + 14.0, 26.0)
            } else {
                (cw, ch, (ch / 2.0).clamp(9.0, 16.0))
            };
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

        // 3b. Liquid Glass Dock Hover Tooltip Pill exact shape
        if let Some((_, tw, th, tl, tt)) = self.dock_tooltip_rect_logical() {
            let left = (tl * scale).round() as i32;
            let top = (tt * scale).round() as i32;
            let w_p = (tw * scale).round() as i32;
            let h_p = (th * scale).round() as i32;
            shapes.push(HitShape {
                rect: Rect {
                    left: left.max(0),
                    top: top.max(0),
                    right: (left + w_p).min(mon_w),
                    bottom: (top + h_p).min(mon_h),
                },
                radius: (8.0 * scale).round() as i32,
            });
        }

        // 4. Active Instant Popover exact rounded shape (Apple Menu / Control Center / Battery / Dock Menu)
        if self.active_popover != ActivePopover::None {
            if let Some((pw, ph, left_log, top_log, rad_log)) =
                self.popover_rect_logical(&self.active_popover)
            {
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

    fn notify_uipi_blocked(&mut self, hwnd: usize) {
        let now = Instant::now();
        if self
            .last_uipi_toast_at
            .map(|t| now.duration_since(t) < Duration::from_secs(5))
            .unwrap_or(false)
        {
            return;
        }
        self.last_uipi_toast_at = Some(now);
        let app_name = self
            .window_index
            .get(&hwnd)
            .map(|w| w.app_name.as_str())
            .unwrap_or("App");
        self.trigger_island_toast(
            format!("{app_name} (Admin) · Run as Admin"),
            Color::from_rgb8(255, 159, 10),
        );
    }

    fn retile_active_workspace(&mut self) {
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

        let mut uipi_blocked_hwnd: Option<usize> = None;
        for (hwnd, r) in
            compute_master_stack_layout(area, &tileable, outer_gap, inner_gap, master_ratio)
        {
            let ok = position_tiled_window(
                hwnd,
                Rect {
                    left: r.left,
                    top: r.top,
                    right: r.right,
                    bottom: r.bottom,
                },
            );
            if !ok && uipi_blocked_hwnd.is_none() {
                uipi_blocked_hwnd = Some(hwnd);
            }
        }
        if let Some(blocked) = uipi_blocked_hwnd {
            self.notify_uipi_blocked(blocked);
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
        let squircle = self.settings.dock.icon_style == DockIconStyle::MacOsSquircle;

        // 1. Check built-in macOS Tahoe System App Icon theme + `%APPDATA%\MacnuxPro\icons\` overrides!
        if squircle {
            if let Some(icon) =
                resolve_macos_system_icon_for_app(&info.app_id, &info.app_name, 128)
            {
                self.app_icons.insert(
                    info.app_id.clone(),
                    image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                );
                return;
            }
        } else if let Some(icon) =
            load_custom_icon_override(&[&info.app_name], 128, false)
        {
            self.app_icons.insert(
                info.app_id.clone(),
                image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
            );
            return;
        }

        // 2. For real `.exe` (including WindowsApps with AppxManifest.xml unplated PNGs),
        // extract directly at 256px and process via Superellipse Squircle / Native 256px!
        if let Some(ref exe) = info.exe_path {
            if !exe.to_lowercase().ends_with("applicationframehost.exe") {
                if let Some(icon) = extract_app_icon_rgba(exe, 128, squircle) {
                    self.app_icons.insert(
                        info.app_id.clone(),
                        image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                    );
                    return;
                }
            }
        }
        // 3. Fallback to AppsFolder icon
        if let Some(handle) = self.lookup_apps_folder_icon(info) {
            self.app_icons.insert(info.app_id.clone(), handle);
            return;
        }
        // 4. Unified generic squircle fallback (ensures zero missing/raw icons on Dock or Launchpad)
        let fallback = render_generic_fallback_app_icon(&info.app_name, 128, squircle);
        self.app_icons.insert(
            info.app_id.clone(),
            image::Handle::from_rgba(fallback.width, fallback.height, fallback.rgba),
        );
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
            let squircle = self.settings.dock.icon_style == DockIconStyle::MacOsSquircle;
            if squircle {
                if let Some(icon) =
                    resolve_macos_system_icon_for_app(&p.app_id, &p.name, 128)
                {
                    self.app_icons.insert(
                        p.app_id.clone(),
                        image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                    );
                    continue;
                }
            }
            if !p.launch_target.starts_with("shell:") && !p.launch_target.is_empty() {
                if let Some(icon) = extract_app_icon_rgba(&p.launch_target, 128, squircle) {
                    self.app_icons.insert(
                        p.app_id.clone(),
                        image::Handle::from_rgba(icon.width, icon.height, icon.rgba),
                    );
                    continue;
                }
            }
            let fallback = render_generic_fallback_app_icon(&p.name, 128, squircle);
            self.app_icons.insert(
                p.app_id.clone(),
                image::Handle::from_rgba(fallback.width, fallback.height, fallback.rgba),
            );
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
            // Windows 10 automatically sets `DWM_CLOAKED_SHELL` on minimized UWP windows
            // (Terminal, Media Player, Sticky Notes, Calculator). NEVER drop minimized or
            // already-tracked windows — only filter out brand-new hidden background UWP hosts!
            if w.is_cloaked
                && !w.is_minimized
                && !cloaked_by_macnux.contains(&hwnd)
                && !self.window_index.contains_key(&hwnd)
            {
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
            // Multi-Monitor Tracking (F2): track windows across ALL monitors so dragging an app
            // to a secondary display never drops it from Dock or Mission Control!
            let target_monitor = if w.monitor_handle != 0 {
                w.monitor_handle
            } else {
                self.primary_monitor.handle
            };
            let is_cloaked = w.is_cloaked;
            if !self.running_dock_order.contains(&w.app_id) {
                self.running_dock_order.push(w.app_id.clone());
            }
            self.window_index.insert(hwnd, w);

            if !is_cloaked {
                self.wm.sync_window_monitor(target_monitor, hwnd);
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
        let mut active_hwnds: Vec<usize> = Vec::new();
        for mon in self.wm.all_monitors() {
            if let Some(ws) = mon.active() {
                active_hwnds.extend(ws.windows.iter().copied());
            }
        }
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
        let mut uipi_blocked_hwnd: Option<usize> = None;
        for hwnd in &diff.to_cloak {
            let _ = self.snapshot_worker.req_tx.send((*hwnd, 800));
            self.watchdog.record_cloak(*hwnd);
            if set_window_cloaked(*hwnd, true).is_err() && uipi_blocked_hwnd.is_none() {
                uipi_blocked_hwnd = Some(*hwnd);
            }
        }
        for hwnd in &diff.to_uncloak {
            if set_window_cloaked(*hwnd, false).is_err() && uipi_blocked_hwnd.is_none() {
                uipi_blocked_hwnd = Some(*hwnd);
            }
            self.watchdog.record_uncloak(*hwnd);
        }
        if let Some(blocked) = uipi_blocked_hwnd {
            self.notify_uipi_blocked(blocked);
        }
        if let Some(target) = diff
            .preferred_focus
            .or_else(|| diff.to_uncloak.first().copied())
        {
            let _ = focus_window(target);
            self.focused_hwnd = Some(target);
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
        if let Some((mon_id, ws_id)) = self.wm.locate_window(hwnd) {
            let active_ws = self.wm.monitor(mon_id).map(|m| m.active_workspace);
            if Some(ws_id) != active_ws {
                if mon_id == self.primary_monitor.handle {
                    self.switch_to(ws_id);
                } else {
                    let diff = self.wm.switch_workspace(mon_id, ws_id);
                    self.apply_cloak_diff(diff);
                }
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
        let insets = self.dock_stage_insets_logical();
        self.mc_layout = compute_expose_layout(
            &self.primary_monitor,
            &self.wm,
            &self.window_index,
            self.mc_state.filter_workspace,
            app_id_filter,
            &self.mc_state.search_query,
            insets,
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
        if self.settings.reduced_motion {
            self.overlay_spring.snap_to(1.0);
        } else {
            self.overlay_spring.snap_to(0.0);
            self.overlay_spring.set_target(1.0);
            self.last_anim_frame = Some(Instant::now());
        }
        self.sync_compositor_hit_region();
        if let Some(hwnd) = self.shell_hwnd {
            set_window_no_activate(hwnd, false);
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
        if self.settings.reduced_motion {
            self.overlay_spring.snap_to(1.0);
        } else {
            self.overlay_spring.snap_to(0.0);
            self.overlay_spring.set_target(1.0);
            self.last_anim_frame = Some(Instant::now());
        }
        self.sync_compositor_hit_region();
        if let Some(hwnd) = self.shell_hwnd {
            set_window_no_activate(hwnd, false);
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
        if let Some(hwnd) = self.shell_hwnd {
            set_window_no_activate(hwnd, true);
        }
        self.sync_compositor_hit_region();
        iced::Task::none()
    }

    fn popover_right_margin_logical(&self, base_right: f32) -> f32 {
        let dock_visible = self.settings.dock.enabled
            && !(self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now);
        if dock_visible && self.settings.dock.position == DockPosition::Right {
            let (dock_w_log, _) = self.dock_capsule_size_logical();
            let clearance = dock_w_log + self.settings.dock.edge_margin as f32 + 10.0;
            base_right.max(clearance)
        } else {
            base_right
        }
    }

    fn popover_left_margin_logical(&self, base_left: f32) -> f32 {
        let dock_visible = self.settings.dock.enabled
            && !(self.settings.dock.avoidance == DockAvoidance::SmartAutoHide
                && self.dock_auto_hidden_now);
        if dock_visible && self.settings.dock.position == DockPosition::Left {
            let (dock_w_log, _) = self.dock_capsule_size_logical();
            let clearance = dock_w_log + self.settings.dock.edge_margin as f32 + 10.0;
            base_left.max(clearance)
        } else {
            base_left
        }
    }

    fn popover_rect_logical(&self, popover: &ActivePopover) -> Option<(f32, f32, f32, f32, f32)> {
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
        let mon_w = self.primary_monitor.logical_width();
        match popover {
            ActivePopover::AppleMenu => Some((
                APPLE_MENU_W,
                APPLE_MENU_H,
                self.popover_left_margin_logical(8.0),
                top_offset,
                16.0,
            )),
            ActivePopover::ControlCenter => Some((
                CONTROL_CENTER_W,
                CONTROL_CENTER_H,
                mon_w - CONTROL_CENTER_W - self.popover_right_margin_logical(10.0),
                top_offset,
                20.0,
            )),
            ActivePopover::Battery => Some((
                BATTERY_POPOVER_W,
                BATTERY_POPOVER_H,
                mon_w - BATTERY_POPOVER_W - self.popover_right_margin_logical(126.0),
                top_offset,
                20.0,
            )),
            ActivePopover::Wifi => Some((
                WIFI_POPOVER_W,
                wifi_popover_height_logical(self.wifi_snapshot.networks.len()),
                mon_w - WIFI_POPOVER_W - self.popover_right_margin_logical(178.0),
                top_offset,
                20.0,
            )),
            ActivePopover::Calendar => Some((
                CALENDAR_POPOVER_W,
                CALENDAR_POPOVER_H,
                mon_w - CALENDAR_POPOVER_W - self.popover_right_margin_logical(8.0),
                top_offset,
                20.0,
            )),
            ActivePopover::SystemTray => Some((
                TRAY_POPOVER_W,
                tray_popover_height_logical(self.tray_items.len()),
                mon_w - TRAY_POPOVER_W - self.popover_right_margin_logical(196.0),
                top_offset,
                18.0,
            )),
            ActivePopover::DockMenu {
                is_pinned,
                is_running,
                can_move_left,
                can_move_right,
                windows,
                anchor_x_log,
                anchor_y_log,
                ..
            } => {
                let (mw, mh, left, top) = self.dock_menu_rect_logical(
                    *is_pinned,
                    *is_running,
                    *can_move_left || *can_move_right,
                    windows.len(),
                    *anchor_x_log,
                    *anchor_y_log,
                );
                Some((mw, mh, left, top, 16.0))
            }
            ActivePopover::None => None,
        }
    }

    fn toggle_popover(&mut self, target: ActivePopover) {
        if self.active_popover == target {
            self.active_popover = ActivePopover::None;
            self.popover_backdrop = None;
            self.popover_spring.snap_to(0.0);
        } else {
            // Collapse expanded Dynamic Island whenever any Top Bar popover opens
            if self.island_spring.target > 0.5 || self.island_spring.value > 0.01 {
                self.island_spring.set_target(false);
                self.island_collapse_at = None;
                self.last_anim_frame = Some(Instant::now());
            }
            if target == ActivePopover::Battery || target == ActivePopover::ControlCenter {
                self.system_status = query_system_status();
            } else if target == ActivePopover::SystemTray {
                let _ = self.tray_req_tx.send(());
            } else if target == ActivePopover::Wifi {
                self.wifi_scanning = true;
                let _ = self.wifi_req_tx.send(WifiCommand::Scan);
            } else if target == ActivePopover::Calendar {
                let today = Local::now().date_naive();
                self.cal_year = today.year();
                self.cal_month = today.month();
            }
            self.popover_mouse_was_down = true;
            // Capture the ACTUAL live pixels directly behind the modal (white IDE, Chrome, dark
            // Terminal, YouTube, etc.) and blur them (~2ms) for true Liquid Glass refraction!
            self.popover_backdrop = self.popover_rect_logical(&target).and_then(|(w, h, l, t, _)| {
                let scale = self.primary_monitor.scale_factor;
                let b = self.primary_monitor.bounds;
                let phys = Rect {
                    left: b.left + (l * scale).round() as i32,
                    top: b.top + (t * scale).round() as i32,
                    right: b.left + ((l + w) * scale).round() as i32,
                    bottom: b.top + ((t + h) * scale).round() as i32,
                };
                capture_blurred_screen_region(phys).map(|bd| {
                    (
                        image::Handle::from_rgba(
                            bd.snapshot.width,
                            bd.snapshot.height,
                            bd.snapshot.rgba,
                        ),
                        bd.avg_luma,
                    )
                })
            });
            self.active_popover = target;
            self.popover_spring.snap_to(1.0);
            // Always raise Compositor back to HWND_TOPMOST (fixes Windows Wi-Fi flyout burying shell_hwnd!)
            if let Some(hwnd) = self.shell_hwnd {
                bring_to_topmost_no_activate(hwnd);
            }
        }
        self.sync_compositor_hit_region();
    }

    fn dock_slot_at_cursor(&self, cx: i32, cy: i32) -> Option<usize> {
        let d = self.dock_rect_physical();
        let scale = self.primary_monitor.scale_factor;
        let icon = self.effective_dock_icon_size();
        let btn_pad = if icon <= 28.0 { 2.0 } else { 4.0 };
        let cell = icon + btn_pad;
        let gap = self.settings.dock.icon_spacing as f32;
        let n_apps = self.count_grouped_apps();
        if n_apps == 0 {
            return None;
        }
        let offset_log = match self.settings.dock.position {
            DockPosition::Bottom => (cx - d.left) as f32 / scale - 9.0,
            DockPosition::Left | DockPosition::Right => (cy - d.top) as f32 / scale - 9.0,
        };
        let step = (cell + gap).max(1.0);
        let raw_idx = (offset_log / step).floor() as isize;
        Some(raw_idx.clamp(0, n_apps as isize - 1) as usize)
    }

    fn is_cursor_far_from_dock(&self, cx: i32, cy: i32) -> bool {
        let d = self.dock_rect_physical();
        let threshold = (75.0 * self.primary_monitor.scale_factor).round() as i32;
        match self.settings.dock.position {
            DockPosition::Bottom => cy < d.top - threshold,
            DockPosition::Left => cx > d.right + threshold,
            DockPosition::Right => cx < d.left - threshold,
        }
    }

    fn perform_dock_drag_step(&mut self, target_idx: usize) {
        let Some(ref mut drag) = self.dock_drag else {
            return;
        };
        if let Some((cx, cy)) = cursor_position() {
            let dist = (cx - drag.start_cursor.0).abs() + (cy - drag.start_cursor.1).abs();
            if dist >= 8 {
                drag.dragging = true;
            }
        }
        if !drag.dragging {
            return;
        }

        let groups = collect_dock_groups(
            &self.wm,
            self.primary_monitor.handle,
            &self.window_index,
            self.focused_hwnd,
            &self.settings.dock.pinned_apps,
            &self.running_dock_order,
        );
        // Ensure every currently visible unpinned app is tracked in `running_dock_order`
        for g in &groups {
            if !g.is_pinned && !self.running_dock_order.contains(&g.app_id) {
                self.running_dock_order.push(g.app_id.clone());
            }
        }

        let Some(target_group) = groups.get(target_idx) else {
            return;
        };
        if target_group.app_id == drag.app_id {
            return;
        }

        let drag_id = drag.app_id.clone();
        let drag_name = drag.app_name.clone();
        let drag_is_pinned = drag.is_pinned;

        if drag_is_pinned && target_group.is_pinned {
            let list = &mut self.settings.dock.pinned_apps;
            if let (Some(a), Some(b)) = (
                list.iter().position(|p| p.app_id == drag_id),
                list.iter().position(|p| p.app_id == target_group.app_id),
            ) {
                let item = list.remove(a);
                list.insert(b, item);
            }
        } else if !drag_is_pinned && !target_group.is_pinned {
            let list = &mut self.running_dock_order;
            if let (Some(a), Some(b)) = (
                list.iter().position(|id| id == &drag_id),
                list.iter().position(|id| id == &target_group.app_id),
            ) {
                let item = list.remove(a);
                list.insert(b, item);
            }
        } else if !drag_is_pinned && target_group.is_pinned {
            // Authentic macOS Dock: dragging an unpinned app into the pinned zone auto-pins it there!
            let launch_target = self
                .window_index
                .values()
                .find(|w| w.app_id == drag_id)
                .and_then(|w| w.exe_path.clone())
                .or_else(|| {
                    self.launcher_apps
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(&drag_name))
                        .map(|a| format!("shell:AppsFolder\\{}", a.launch_id))
                })
                .unwrap_or_default();
            let insert_pos = self
                .settings
                .dock
                .pinned_apps
                .iter()
                .position(|p| p.app_id == target_group.app_id)
                .unwrap_or(self.settings.dock.pinned_apps.len());
            self.settings.dock.pinned_apps.insert(
                insert_pos,
                PinnedApp {
                    app_id: drag_id,
                    name: drag_name,
                    launch_target,
                },
            );
            if let Some(ref mut d) = self.dock_drag {
                d.is_pinned = true;
            }
        } else if drag_is_pinned && !target_group.is_pinned {
            // Move pinned app to the end of pinned zone when dragged rightward past pinned apps
            let list = &mut self.settings.dock.pinned_apps;
            if let Some(a) = list.iter().position(|p| p.app_id == drag_id) {
                let item = list.remove(a);
                list.push(item);
            }
        }
    }

    fn finish_dock_drag(&mut self) -> iced::Task<Message> {
        let Some(mut drag) = self.dock_drag.take() else {
            return iced::Task::none();
        };
        if let Some((cx, cy)) = cursor_position() {
            let dist = (cx - drag.start_cursor.0).abs() + (cy - drag.start_cursor.1).abs();
            if dist >= 8 {
                drag.dragging = true;
            }
            if drag.dragging {
                if drag.is_pinned && self.is_cursor_far_from_dock(cx, cy) {
                    // Authentic macOS Dock: dragging a pinned icon far off the Dock unpins it!
                    self.settings
                        .dock
                        .pinned_apps
                        .retain(|p| p.app_id != drag.app_id);
                    self.settings.save();
                    self.trigger_island_toast(
                        format!("Unpinned {}", drag.app_name),
                        Color::from_rgb8(255, 159, 10),
                    );
                } else if drag.is_pinned {
                    self.settings.save();
                }
                self.sync_compositor_hit_region();
                return iced::Task::none();
            }
        }
        // Normal click (cursor didn't drag) -> activate / launch / minimize app!
        self.update(Message::ActivateDockApp(drag.app_id))
    }

    fn toggle_settings(&mut self) -> iced::Task<Message> {
        if self.island_spring.target > 0.5 || self.island_spring.value > 0.01 {
            self.island_spring.set_target(false);
            self.island_collapse_at = None;
            self.last_anim_frame = Some(Instant::now());
        }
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
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.last_applied_work_area = None;
                self.last_hit_regions = None;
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
            SettingsMsg::DockIconStyle(style) => {
                if self.settings.dock.icon_style != style {
                    self.settings.dock.icon_style = style;
                    let squircle = style == DockIconStyle::MacOsSquircle;
                    self.app_icons.clear();
                    self.apps_folder_icons.clear();
                    self.dock_utility_icons = build_dock_utility_icons(squircle);
                    self.apps_loader_rx = Some(spawn_installed_apps_loader(128, squircle));
                    let infos: Vec<NativeWindowInfo> = self.window_index.values().cloned().collect();
                    for info in infos {
                        self.ensure_app_icon_cached(&info);
                    }
                    self.ensure_pinned_icons_cached();
                    self.settings_dirty_at = Some(Instant::now());
                }
            }
            SettingsMsg::OpenCustomIconsFolder => {
                let dir = custom_icons_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_config_folder(&dir);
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
            SettingsMsg::SetThemeMode(mode) => {
                self.settings.theme_mode = mode;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::SetReducedMotion(v) => {
                self.settings.reduced_motion = v;
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::SetHideDesktopIcons(v) => {
                self.settings.hide_desktop_icons = v;
                set_desktop_icons_visible(!v);
                self.settings_dirty_at = Some(Instant::now());
            }
            SettingsMsg::RelaunchAsAdmin => {
                if relaunch_as_admin().is_ok() {
                    self.top_appbar = None;
                    self.dock_appbar = None;
                    set_desktop_icons_visible(true);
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
                self.settings.hide_desktop_icons = false;
                set_desktop_icons_visible(true);
                self.watchdog.set_taskbar_hidden(false);
                self.last_applied_work_area = None;
                self.sync_work_area(true);
                self.sync_compositor_hit_region();
                self.settings.save();
                self.settings_dirty_at = None;
            }
            SettingsMsg::Minimize => {
                if let Some(id) = self.settings_id {
                    return window::minimize(id, true);
                }
            }
            SettingsMsg::ResetDefaults => {
                self.settings = ShellSettings::reset_all_to_factory();
                set_desktop_icons_visible(true);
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
                    set_window_no_activate(hwnd, true);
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
                // Only update Win32 SetWindowRgn ONCE when Dynamic Island finishes collapsing!
                if island_was_anim && !self.island_spring.is_animating() {
                    self.sync_compositor_hit_region();
                }
                iced::Task::none()
            }
            Message::ToggleMissionControl => {
                self.island_spring.set_target(false);
                self.island_collapse_at = None;
                self.open_mission_control(None)
            }
            Message::ToggleAppLauncher => {
                self.island_spring.set_target(false);
                self.island_collapse_at = None;
                self.open_app_launcher()
            }
            Message::ToggleSettings => self.toggle_settings(),
            Message::TogglePopover(p) => {
                self.pending_power_action = None;
                self.toggle_popover(p);
                iced::Task::none()
            }
            Message::ClosePopovers => {
                self.active_popover = ActivePopover::None;
                self.pending_power_action = None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::CloseAllOverlays => {
                self.active_popover = ActivePopover::None;
                self.pending_power_action = None;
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
                self.perform_dock_drag_step(idx);
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::DockLeave => {
                self.dock_hovered_slot = None;
                self.dock_hovered_label = None;
                self.dock_mag_spring.set_target(0.0);
                self.last_anim_frame = Some(Instant::now());
                self.sync_compositor_hit_region();
                iced::Task::none()
            }
            Message::DockIconMouseDown(app_id, app_name, is_pinned) => {
                let start_cursor = cursor_position().unwrap_or((0, 0));
                self.dock_drag = Some(DockDragState {
                    app_id,
                    app_name,
                    is_pinned,
                    start_cursor,
                    dragging: false,
                });
                iced::Task::none()
            }
            Message::DockMouseUp => self.finish_dock_drag(),
            Message::DockMiddleClickApp(app_id, app_name) => {
                // Middle-click opens a new window/instance of the app!
                let target = self
                    .settings
                    .dock
                    .pinned_apps
                    .iter()
                    .find(|p| p.app_id == app_id)
                    .map(|p| p.launch_target.clone())
                    .filter(|t| !t.is_empty())
                    .or_else(|| {
                        self.window_index
                            .values()
                            .find(|w| w.app_id == app_id)
                            .and_then(|w| w.exe_path.clone())
                    })
                    .or_else(|| {
                        self.launcher_apps
                            .iter()
                            .find(|a| a.name.eq_ignore_ascii_case(&app_name))
                            .map(|a| format!("shell:AppsFolder\\{}", a.launch_id))
                    });
                if let Some(t) = target {
                    launch_pinned_target(&t);
                    self.trigger_island_toast(
                        format!("New {app_name}"),
                        Color::from_rgb8(10, 132, 255),
                    );
                }
                iced::Task::none()
            }
            Message::DockScrollApp(app_id, next) => {
                let matching: Vec<usize> = self
                    .window_index
                    .values()
                    .filter(|w| w.app_id == app_id)
                    .map(|w| w.hwnd)
                    .collect();
                if matching.len() > 1 {
                    let cur = self
                        .focused_hwnd
                        .and_then(|f| matching.iter().position(|&h| h == f))
                        .unwrap_or(0);
                    let idx = if next {
                        (cur + 1) % matching.len()
                    } else {
                        (cur + matching.len() - 1) % matching.len()
                    };
                    self.focus_or_switch_window(matching[idx]);
                } else if let Some(&hwnd) = matching.first() {
                    if next {
                        self.focus_or_switch_window(hwnd);
                    } else if !is_window_minimized(hwnd) {
                        minimize_window_toward_edge(
                            hwnd,
                            self.settings.dock.position == DockPosition::Bottom,
                        );
                    }
                }
                iced::Task::none()
            }
            Message::DockRightClickApp(app_id, app_name) => {
                let scale = self.primary_monitor.scale_factor;
                let b = self.primary_monitor.bounds;
                let (anchor_x_log, anchor_y_log) = cursor_position()
                    .map(|(cx, cy)| ((cx - b.left) as f32 / scale, (cy - b.top) as f32 / scale))
                    .unwrap_or((
                        self.primary_monitor.logical_width() / 2.0,
                        self.primary_monitor.logical_height() / 2.0,
                    ));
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
                let windows: Vec<(usize, String)> = self
                    .window_index
                    .values()
                    .filter(|w| w.app_id == app_id || w.app_name.eq_ignore_ascii_case(&app_name))
                    .map(|w| (w.hwnd, w.title.clone()))
                    .collect();
                let is_running = !windows.is_empty();

                self.toggle_popover(ActivePopover::DockMenu {
                    app_id,
                    app_name,
                    is_pinned,
                    is_running,
                    can_move_left,
                    can_move_right,
                    windows,
                    anchor_x_log,
                    anchor_y_log,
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
            Message::DockMenuCloseAll(app_id) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                let hwnds: Vec<usize> = self
                    .window_index
                    .values()
                    .filter(|w| w.app_id == app_id)
                    .map(|w| w.hwnd)
                    .collect();
                for hwnd in hwnds {
                    close_window(hwnd);
                }
                iced::Task::none()
            }
            Message::TopBarScrollWorkspace(delta) => {
                self.sync_visible_windows();
                let diff = self.wm.cycle_workspace(self.primary_monitor.handle, delta);
                self.apply_cloak_diff(diff);
                if let Some(active) = self
                    .wm
                    .monitor(self.primary_monitor.handle)
                    .map(|m| m.active_workspace)
                {
                    self.trigger_island_toast(
                        format!("Desktop {active}"),
                        Color::from_rgb8(10, 132, 255),
                    );
                }
                iced::Task::none()
            }
            Message::TopBarScrollVolume(delta) => {
                let next = (self.system_status.volume_pct as i16 + delta as i16).clamp(0, 100) as u8;
                if let Some((v, muted)) = set_master_volume(next) {
                    self.system_status.volume_pct = v;
                    self.system_status.muted = muted;
                    self.trigger_island_toast(format!("Volume {v}%"), Color::from_rgb8(10, 132, 255));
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
            Message::OpenDownloads => {
                open_downloads_folder();
                self.close_overlay()
            }
            Message::OpenRecycleBin => {
                open_shell_uri("shell:RecycleBinFolder");
                self.close_overlay()
            }
            Message::TrayLeftClick(hwnd, uid, cb) => {
                // Grace period so toggling EVKey/UniKey (V <-> E) doesn't auto-close System Tray
                // via `WindowForeground` fired by `SetForegroundWindow(target_hwnd)`!
                self.tray_click_grace_until = Some(Instant::now() + Duration::from_millis(450));
                invoke_tray_click(hwnd, uid, cb, false);
                let _ = self.tray_req_tx.send(());
                iced::Task::none()
            }
            Message::TrayRightClick(hwnd, uid, cb) => {
                // Keep System Tray popover open cleanly while the native app's context menu appears!
                self.tray_click_grace_until = Some(Instant::now() + Duration::from_millis(650));
                self.popover_mouse_was_down = true;
                invoke_tray_click(hwnd, uid, cb, true);
                iced::Task::none()
            }
            Message::TrayRefresh => {
                let _ = self.tray_req_tx.send(());
                iced::Task::none()
            }
            Message::OpenNativeTray => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                open_native_tray_flyout();
                iced::Task::none()
            }
            Message::WifiConnect(ssid) => {
                self.wifi_scanning = true;
                let _ = self.wifi_req_tx.send(WifiCommand::Connect(ssid.clone()));
                self.trigger_island_toast(
                    format!("Connecting {ssid}..."),
                    Color::from_rgb8(10, 132, 255),
                );
                iced::Task::none()
            }
            Message::WifiDisconnect => {
                self.wifi_scanning = true;
                let _ = self.wifi_req_tx.send(WifiCommand::Disconnect);
                self.trigger_island_toast("Wi-Fi Disconnected", Color::from_rgb8(255, 159, 10));
                iced::Task::none()
            }
            Message::WifiRefresh => {
                self.wifi_scanning = true;
                let _ = self.wifi_req_tx.send(WifiCommand::Scan);
                iced::Task::none()
            }
            Message::OpenWifiSettings => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                open_shell_uri("ms-settings:network-wifi");
                iced::Task::none()
            }
            Message::CalendarShiftMonth(delta) => {
                let total = self.cal_year * 12 + (self.cal_month as i32 - 1) + delta;
                self.cal_year = total.div_euclid(12);
                self.cal_month = (total.rem_euclid(12) + 1) as u32;
                iced::Task::none()
            }
            Message::CalendarResetToday => {
                let today = Local::now().date_naive();
                self.cal_year = today.year();
                self.cal_month = today.month();
                iced::Task::none()
            }
            Message::OpenDateTimeSettings => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                self.sync_compositor_hit_region();
                open_shell_uri("ms-settings:dateandtime");
                iced::Task::none()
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
                self.pending_power_action = None;
                self.sync_compositor_hit_region();
                sleep_system();
                iced::Task::none()
            }
            Message::RequestPowerAction(action) => {
                self.pending_power_action = Some(action);
                iced::Task::none()
            }
            Message::CancelPowerAction => {
                self.pending_power_action = None;
                iced::Task::none()
            }
            Message::SystemRestart => {
                self.active_popover = ActivePopover::None;
                self.pending_power_action = None;
                self.top_appbar = None;
                self.dock_appbar = None;
                set_desktop_icons_visible(true);
                if self.settings_dirty_at.take().is_some() {
                    self.settings.save();
                }
                self.watchdog.restore_all();
                restart_system();
                iced::exit()
            }
            Message::SystemShutdown => {
                self.active_popover = ActivePopover::None;
                self.pending_power_action = None;
                self.top_appbar = None;
                self.dock_appbar = None;
                set_desktop_icons_visible(true);
                if self.settings_dirty_at.take().is_some() {
                    self.settings.save();
                }
                self.watchdog.restore_all();
                shutdown_system();
                iced::exit()
            }
            Message::SystemLock => {
                self.active_popover = ActivePopover::None;
                self.pending_power_action = None;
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
                // Drain async snapshots, background system status & SMTC updates (0.00ms UI thread!)
                self.drain_async_snapshots();
                while let Ok(st) = self.status_rx.try_recv() {
                    self.system_status = st;
                }
                let mut latest_tray = None;
                while let Ok(icons) = self.tray_res_rx.try_recv() {
                    latest_tray = Some(icons);
                }
                if let Some(raw_tray) = latest_tray {
                    let prev_len = self.tray_items.len();
                    self.tray_items = raw_tray
                        .into_iter()
                        .map(|t| TrayItemView {
                            hwnd: t.hwnd,
                            uid: t.uid,
                            callback_msg: t.callback_msg,
                            tooltip: t.tooltip,
                            icon: t
                                .icon
                                .map(|ic| image::Handle::from_rgba(ic.width, ic.height, ic.rgba)),
                        })
                        .collect();
                    if self.active_popover == ActivePopover::SystemTray
                        && self.tray_items.len() != prev_len
                    {
                        self.sync_compositor_hit_region();
                    }
                }
                if let Some((snap_hwnd, due)) = self.pending_snapshot {
                    if Instant::now() >= due {
                        self.pending_snapshot = None;
                        let _ = self.snapshot_worker.req_tx.send((snap_hwnd, 800));
                    }
                }
                // Fast 120ms guard: instantly re-hide Windows Taskbar (`Shell_TrayWnd`) if an
                // elevated app (e.g. Task Manager / UAC) causes Explorer to re-show it!
                if self.settings.dock.hide_native_taskbar
                    && !is_windows_flyout_focused()
                    && is_native_taskbar_visible()
                {
                    set_native_taskbar_visible(false);
                    if let Some(hwnd) = self.shell_hwnd {
                        bring_to_topmost_no_activate(hwnd);
                    }
                }

                // Drain background Wi-Fi scan results
                let mut latest_wifi = None;
                while let Ok(snap) = self.wifi_res_rx.try_recv() {
                    latest_wifi = Some(snap);
                }
                if let Some(snap) = latest_wifi {
                    let prev_len = self.wifi_snapshot.networks.len();
                    self.wifi_snapshot = snap;
                    self.wifi_scanning = false;
                    if self.active_popover == ActivePopover::Wifi
                        && self.wifi_snapshot.networks.len() != prev_len
                    {
                        self.sync_compositor_hit_region();
                    }
                }

                // Live physical-cursor Dock Drag-and-Drop tracking (immune to 7px gaps & edge slips!)
                if self.dock_drag.is_some() {
                    if is_left_mouse_button_down() {
                        if let Some((cx, cy)) = cursor_position() {
                            if let Some(idx) = self.dock_slot_at_cursor(cx, cy) {
                                self.perform_dock_drag_step(idx);
                            }
                        }
                    } else {
                        let _ = self.finish_dock_drag();
                    }
                }

                // Universal physical-coordinate Click-Outside dismissal for ALL Top Bar & Dock Popovers
                // (works even when clicking Desktop wallpaper or the already-focused IDE!)
                if self.active_popover != ActivePopover::None {
                    let mouse_down = is_left_mouse_button_down() || is_right_mouse_button_down();
                    if mouse_down && !self.popover_mouse_was_down {
                        if let Some((cx, cy)) = cursor_position() {
                            let scale = self.primary_monitor.scale_factor;
                            let b = self.primary_monitor.bounds;
                            let in_popover = self
                                .popover_rect_logical(&self.active_popover)
                                .is_some_and(|(w, h, l, t, _)| {
                                    let left = b.left + (l * scale).round() as i32;
                                    let top = b.top + (t * scale).round() as i32;
                                    let right = b.left + ((l + w) * scale).round() as i32;
                                    let bottom = b.top + ((t + h) * scale).round() as i32;
                                    cx >= left && cx <= right && cy >= top && cy <= bottom
                                });
                            let in_topbar = self.settings.top_bar.enabled && {
                                let extra = if self.settings.top_bar.floating_island {
                                    BAR_FLOAT_MARGIN_TOP
                                } else {
                                    0.0
                                };
                                let th = ((self.settings.top_bar.height as f32 + extra) * scale)
                                    .round() as i32;
                                cy >= b.top && cy <= b.top + th
                            };
                            let in_dock = self.settings.dock.enabled && {
                                let d = self.dock_rect_physical();
                                cx >= d.left && cx <= d.right && cy >= d.top && cy <= d.bottom
                            };
                            if !in_popover && !in_topbar && !in_dock {
                                self.active_popover = ActivePopover::None;
                                self.popover_spring.snap_to(0.0);
                                self.sync_compositor_hit_region();
                            }
                        }
                    }
                    self.popover_mouse_was_down = mouse_down;
                } else {
                    self.popover_mouse_was_down = false;
                }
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

                // Fullscreen video/game auto-hide detector (YouTube F, VLC, Borderless & Exclusive games)
                let fs_now = self.overlay_mode == OverlayMode::None
                    && is_fullscreen_app_active(self.primary_monitor.bounds, self.shell_hwnd);
                if fs_now != self.fullscreen_app_active {
                    self.fullscreen_app_active = fs_now;
                    if fs_now && self.active_popover != ActivePopover::None {
                        self.active_popover = ActivePopover::None;
                        self.popover_spring.snap_to(0.0);
                    }
                    self.sync_compositor_hit_region();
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

                    let dock_menu_open =
                        matches!(self.active_popover, ActivePopover::DockMenu { .. })
                            || self.dock_drag.is_some();
                    let should_hide = if near_edge_or_dock || dock_menu_open {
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
                if self.mc_state.hovered_hwnd == Some(hwnd) {
                    self.mc_state.hovered_hwnd = None;
                }
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McHoverWindow(hwnd_opt) => {
                self.mc_state.hovered_hwnd = hwnd_opt;
                iced::Task::none()
            }
            Message::McHoverSpace(ws_opt) => {
                self.mc_state.hovered_space = ws_opt;
                iced::Task::none()
            }
            Message::McSearchChanged(query) => {
                self.mc_state.search_query = query;
                self.mc_state.selected_idx = 0;
                self.refresh_mission_control_layout();
                iced::Task::none()
            }
            Message::McNavigateKbd(delta) => {
                if self.overlay_mode == OverlayMode::MissionControl {
                    let total = self.mc_layout.total_count();
                    if total > 0 {
                        let cur = self.mc_state.selected_idx as isize;
                        self.mc_state.selected_idx =
                            ((cur + delta).rem_euclid(total as isize)) as usize;
                    }
                }
                iced::Task::none()
            }
            Message::McSearchSubmit => {
                let chosen = self
                    .mc_layout
                    .hwnd_at(self.mc_state.selected_idx)
                    .or_else(|| self.mc_layout.first_hwnd());
                if let Some(hwnd) = chosen {
                    let t = self.close_overlay();
                    self.focus_or_switch_window(hwnd);
                    t
                } else {
                    self.close_overlay()
                }
            }
            Message::McSelectWindow(hwnd) => {
                self.active_popover = ActivePopover::None;
                self.popover_spring.snap_to(0.0);
                let t = self.close_overlay();
                self.focus_or_switch_window(hwnd);
                self.sync_compositor_hit_region();
                t
            }
            Message::LauncherSelectTab(tab) => {
                self.launcher_tab = tab;
                iced::Task::none()
            }
            Message::LauncherRefreshApps => {
                if !self.launcher_loading {
                    self.launcher_loading = true;
                    let squircle = self.settings.dock.icon_style == DockIconStyle::MacOsSquircle;
                    self.apps_loader_rx = Some(spawn_installed_apps_loader(128, squircle));
                }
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
                } else if let Some(action) = first_matching_quick_action(&self.launcher_query) {
                    self.update(Message::LauncherRunQuickAction(action))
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
                        minimize_window_toward_edge(
                            target,
                            self.settings.dock.position == DockPosition::Bottom,
                        );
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
                        if self.settings.dock.hide_native_taskbar
                            && !is_windows_flyout_focused()
                            && is_native_taskbar_visible()
                        {
                            set_native_taskbar_visible(false);
                            if let Some(sh) = self.shell_hwnd {
                                bring_to_topmost_no_activate(sh);
                            }
                        }
                        // Auto-close open popovers when switching to another app window,
                        // EXCEPT during the 450ms System Tray toggle grace period (e.g. EVKey V <-> E)!
                        let in_tray_grace = self.active_popover == ActivePopover::SystemTray
                            && self
                                .tray_click_grace_until
                                .is_some_and(|due| Instant::now() < due);
                        if self.active_popover != ActivePopover::None
                            && Some(hwnd) != self.shell_hwnd
                            && !in_tray_grace
                        {
                            self.active_popover = ActivePopover::None;
                            self.popover_spring.snap_to(0.0);
                            self.sync_compositor_hit_region();
                        }
                        if let Some(mon_id) = self
                            .window_index
                            .get(&hwnd)
                            .map(|w| if w.monitor_handle != 0 { w.monitor_handle } else { self.primary_monitor.handle })
                        {
                            self.focused_hwnd = Some(hwnd);
                            self.wm.record_focus(mon_id, hwnd);
                            // Debounce PrintWindow capture by 750ms so we NEVER cause a DWM flash
                            // during window restore / activation!
                            self.pending_snapshot =
                                Some((hwnd, Instant::now() + Duration::from_millis(750)));
                        } else {
                            self.sync_visible_windows();
                            if let Some(mon_id) = self
                                .window_index
                                .get(&hwnd)
                                .map(|w| if w.monitor_handle != 0 { w.monitor_handle } else { self.primary_monitor.handle })
                            {
                                self.focused_hwnd = Some(hwnd);
                                self.wm.record_focus(mon_id, hwnd);
                                self.pending_snapshot =
                                    Some((hwnd, Instant::now() + Duration::from_millis(750)));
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
                    PlatformEvent::ExplorerRestarted => {
                        info!("explorer.exe restarted (TaskbarCreated) — recovering AppBar & shell state");
                        if self.settings.dock.hide_native_taskbar {
                            self.watchdog.set_taskbar_hidden(true);
                        }
                        self.last_applied_work_area = None;
                        self.last_hit_regions = None;
                        self.sync_work_area(true);
                        self.sync_compositor_hit_region();
                        self.trigger_island_toast(
                            "Shell Recovered",
                            Color::from_rgb8(48, 209, 88),
                        );
                    }
                }
                iced::Task::none()
            }
            Message::TickClock => {
                self.clock_text = format_clock(self.settings.top_bar.clock_24h);
                self.clock_ticks = self.clock_ticks.wrapping_add(1);
                if self.clock_ticks % 2 == 0 {
                    // Auto re-hide Windows Taskbar & restore TopMost Z-order after native Wi-Fi / Calendar flyout closes!
                    if self.settings.dock.hide_native_taskbar
                        && !is_windows_flyout_focused()
                        && is_native_taskbar_visible()
                    {
                        set_native_taskbar_visible(false);
                        if let Some(hwnd) = self.shell_hwnd {
                            bring_to_topmost_no_activate(hwnd);
                        }
                    }
                    // Detect Display Resolution / DPI scaling changes (e.g. 125% <-> 100%, external monitor)
                    let cur_mon = primary_monitor();
                    if cur_mon.bounds != self.primary_monitor.bounds
                        || (cur_mon.scale_factor - self.primary_monitor.scale_factor).abs() > 0.01
                    {
                        info!(?cur_mon.bounds, cur_mon.scale_factor, "Display resolution/DPI changed — re-syncing shell");
                        self.primary_monitor = cur_mon;
                        let dpi_pct = (self.primary_monitor.scale_factor * 100.0).round() as u32;
                        self.os_info_display =
                            format!("{} · {}% DPI", self.caps.os_label(), dpi_pct);
                        if let Some(hwnd) = self.shell_hwnd {
                            set_window_bounds_physical(
                                hwnd,
                                self.compositor_bounds_physical(),
                                false,
                            );
                        }
                        self.last_applied_work_area = None;
                        self.last_hit_regions = None;
                        self.sync_work_area(true);
                        self.sync_compositor_hit_region();
                    }
                }
                if self.clock_ticks % 3 == 0 {
                    // Auto-reload Liquid Glass & Mission Control backdrop when user changes Windows wallpaper
                    let cur_wp = current_wallpaper_path();
                    if cur_wp != self.last_wallpaper_path {
                        self.last_wallpaper_path = cur_wp;
                        if let Some(wp) = load_wallpaper_assets() {
                            self.blurred_wallpaper = Some(image::Handle::from_rgba(
                                wp.blurred_backdrop.width,
                                wp.blurred_backdrop.height,
                                wp.blurred_backdrop.rgba,
                            ));
                            self.space_wallpaper = Some(image::Handle::from_rgba(
                                wp.space_preview.width,
                                wp.space_preview.height,
                                wp.space_preview.rgba,
                            ));
                        }
                    }
                }
                iced::Task::none()
            }
            Message::Quit => {
                self.top_appbar = None;
                self.dock_appbar = None;
                set_desktop_icons_visible(true);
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
        let stage_insets = self.dock_stage_insets_logical();
        match self.overlay_mode {
            OverlayMode::MissionControl => {
                layers.push(view_mission_control(
                    &self.wm,
                    self.primary_monitor.handle,
                    &self.mc_state,
                    &self.mc_layout,
                    self.overlay_spring.value,
                    self.settings.tiling.mc_show_card_actions,
                    stage_insets,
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
                    Message::McHoverWindow,
                    Message::McHoverSpace,
                    Message::CloseAllOverlays,
                ));
            }
            OverlayMode::AppLauncher => {
                layers.push(view_app_launcher(
                    &self.launcher_apps,
                    &self.settings.dock.pinned_apps,
                    self.launcher_loading,
                    &self.launcher_query,
                    self.launcher_tab,
                    self.overlay_spring.value,
                    stage_insets,
                    self.blurred_wallpaper.as_ref(),
                    Message::LauncherSearchChanged,
                    Message::LauncherSearchSubmit,
                    Message::LauncherSelectTab,
                    Message::LauncherRefreshApps,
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

        // Layer 1: (Click-outside dismissal is handled via exact physical hit-testing in UiPollTick
        // so clicks on modal headers/padding/gaps NEVER fall through and close the modal!)

        // Layer 2: Top Menu Bar (hidden cleanly during Mission Control / Launchpad)
        if self.settings.top_bar.enabled && self.overlay_mode == OverlayMode::None {
            layers.push(self.view_menu_bar_layer());
        }

        // Layer 3: Dynamic Island (ALWAYS above Menu Bar; auto-hidden when Top Bar is off in Dock-Only mode!)
        if self.settings.top_bar.enabled
            && self.settings.top_bar.dynamic_island_enabled
            && self.overlay_mode == OverlayMode::None
        {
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

            let (pop_bg, pop_luma) = match self.popover_backdrop.as_ref() {
                Some((h, luma)) => (Some(h), *luma),
                None => (None, 128),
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
                        self.pending_power_action,
                        self.settings.top_bar.clear_glass,
                        pop_luma,
                        pop_bg,
                        Message::OpenShellUri("ms-settings:about"),
                        Message::ToggleSettings,
                        Message::OpenShellUri("ms-settings:"),
                        Message::OpenShellUri("ms-windows-store:"),
                        Message::OpenTaskManager,
                        Message::SystemSleep,
                        Message::RequestPowerAction(PendingPowerAction::Restart),
                        Message::SystemRestart,
                        Message::RequestPowerAction(PendingPowerAction::Shutdown),
                        Message::SystemShutdown,
                        Message::CancelPowerAction,
                        Message::SystemLock,
                        Message::Quit,
                    ),
                    Alignment::Start,
                    top_offset,
                    self.popover_left_margin_logical(8.0),
                    0.0,
                ),
                ActivePopover::ControlCenter => {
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
                            self.system_status,
                            self.settings.dock.hide_native_taskbar,
                            hc_on,
                            hc_short,
                            is_tiled,
                            self.settings.top_bar.clear_glass,
                            pop_luma,
                            pop_bg,
                            Message::TogglePopover(ActivePopover::Wifi),
                            Message::ToggleAudioMute,
                            Message::SetAudioVolume,
                            Message::TopBarScrollVolume,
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
                        self.popover_right_margin_logical(10.0),
                    )
                }
                ActivePopover::Battery => (
                    view_battery_popover_layer(
                        self.system_status,
                        self.settings.top_bar.clear_glass,
                        pop_luma,
                        pop_bg,
                        Message::SetPowerMode,
                        Message::OpenBatterySettings,
                    ),
                    Alignment::End,
                    top_offset,
                    0.0,
                    self.popover_right_margin_logical(126.0),
                ),
                ActivePopover::Wifi => (
                    view_wifi_popover(
                        &self.wifi_snapshot,
                        self.wifi_scanning,
                        wifi_popover_height_logical(self.wifi_snapshot.networks.len()),
                        self.settings.top_bar.clear_glass,
                        pop_luma,
                        pop_bg,
                        Message::WifiConnect,
                        Message::WifiDisconnect,
                        Message::WifiRefresh,
                        Message::OpenWifiSettings,
                    ),
                    Alignment::End,
                    top_offset,
                    0.0,
                    self.popover_right_margin_logical(178.0),
                ),
                ActivePopover::Calendar => (
                    view_calendar_popover(
                        self.cal_year,
                        self.cal_month,
                        self.settings.top_bar.clock_24h,
                        self.settings.top_bar.clear_glass,
                        pop_luma,
                        pop_bg,
                        Message::CalendarShiftMonth,
                        Message::CalendarResetToday,
                        Message::OpenDateTimeSettings,
                    ),
                    Alignment::End,
                    top_offset,
                    0.0,
                    self.popover_right_margin_logical(8.0),
                ),
                ActivePopover::SystemTray => (
                    view_system_tray_popover(
                        &self.tray_items,
                        tray_popover_height_logical(self.tray_items.len()),
                        self.settings.top_bar.clear_glass,
                        pop_luma,
                        pop_bg,
                        Message::TrayLeftClick,
                        Message::TrayRightClick,
                        Message::TrayRefresh,
                        Message::OpenNativeTray,
                    ),
                    Alignment::End,
                    top_offset,
                    0.0,
                    self.popover_right_margin_logical(196.0),
                ),
                ActivePopover::DockMenu {
                    app_id,
                    app_name,
                    is_pinned,
                    is_running,
                    can_move_left,
                    can_move_right,
                    windows,
                    anchor_x_log,
                    anchor_y_log,
                } => {
                    let (_mw, menu_h, left, menu_top) = self.dock_menu_rect_logical(
                        *is_pinned,
                        *is_running,
                        *can_move_left || *can_move_right,
                        windows.len(),
                        *anchor_x_log,
                        *anchor_y_log,
                    );
                    (
                        view_dock_context_menu(
                            app_name,
                            *is_pinned,
                            *is_running,
                            *can_move_left,
                            *can_move_right,
                            windows,
                            menu_h,
                            self.settings.top_bar.clear_glass,
                            pop_luma,
                            pop_bg,
                            Message::DockPinToggle(app_id.clone(), app_name.clone()),
                            Message::DockMovePinned(app_id.clone(), -1),
                            Message::DockMovePinned(app_id.clone(), 1),
                            Message::McSelectWindow,
                            Message::DockMiddleClickApp(app_id.clone(), app_name.clone()),
                            Message::DockMenuExpose(app_id.clone(), app_name.clone()),
                            Message::ActivateDockApp(app_id.clone()),
                            Message::DockMenuCloseApp(app_id.clone()),
                            Message::DockMenuCloseAll(app_id.clone()),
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
            let eff_icon = self.effective_dock_icon_size();
            let dragging_id = self
                .dock_drag
                .as_ref()
                .filter(|d| d.dragging)
                .map(|d| d.app_id.as_str());
            let dock_el = view_unified_dock(
                &self.settings,
                eff_icon,
                dock_w_log,
                dock_h_log,
                groups,
                &self.app_icons,
                &self.dock_utility_icons,
                self.overlay_mode == OverlayMode::MissionControl,
                self.overlay_mode == OverlayMode::AppLauncher,
                self.settings_id.is_some(),
                self.dock_hovered_slot,
                dragging_id,
                self.dock_mag_spring.value.clamp(0.0, 1.0),
                Message::DockIconMouseDown,
                Message::DockMiddleClickApp,
                Message::DockScrollApp,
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

            let top_reserved_log = if self.settings.top_bar.enabled {
                let extra = if self.settings.top_bar.floating_island {
                    BAR_FLOAT_MARGIN_TOP
                } else {
                    0.0
                };
                self.settings.top_bar.height as f32 + extra
            } else {
                0.0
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
                        top: top_reserved_log,
                        right: 0.0,
                        bottom: native_tb_bottom,
                        left: edge_m,
                    },
                ),
                DockPosition::Right => (
                    Alignment::End,
                    Alignment::Center,
                    iced::Padding {
                        top: top_reserved_log,
                        right: edge_m,
                        bottom: native_tb_bottom,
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

            // Layer 5b: Redesigned macOS Dark Vibrancy Hover Tooltip Pill with directional pointer caret
            if let Some((tip_text, tw, th, tl, tt)) = self.dock_tooltip_rect_logical() {
                let tip_el = view_dock_tooltip(tip_text, tw, th, self.settings.dock.position);
                layers.push(
                    container(tip_el)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .padding(iced::Padding {
                            top: tt,
                            right: 0.0,
                            bottom: 0.0,
                            left: tl,
                        })
                        .align_x(Alignment::Start)
                        .align_y(Alignment::Start)
                        .into(),
                );
            }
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
            let short_app = if active_app_name.chars().count() > 18 {
                let s: String = active_app_name.chars().take(17).collect();
                format!("{s}…")
            } else {
                active_app_name
            };
            left = left.push(
                text(short_app)
                    .size(13)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            );
        }

        if self.settings.top_bar.show_workspaces {
            left = left.push(Space::with_width(Length::Fixed(10.0)));
            let mut ws_row = row![].spacing(4).align_y(Alignment::Center);
            if let Some(mon) = self.wm.monitor(self.primary_monitor.handle) {
                for ws in mon.workspaces.iter().take(6) {
                    let is_active = ws.id == mon.active_workspace;
                    ws_row = ws_row.push(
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
            left = left.push(mouse_area(ws_row).on_scroll(|delta| {
                let step = match delta {
                    ScrollDelta::Lines { y, .. } | ScrollDelta::Pixels { y, .. } => {
                        if y < 0.0 {
                            1
                        } else {
                            -1
                        }
                    }
                };
                Message::TopBarScrollWorkspace(step)
            }));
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
            // Surface live IME indicator (Unikey / EVKey V↔E) directly on Top Bar when running!
            if let Some(ime) = self.tray_items.iter().find(|t| {
                let low = t.tooltip.to_lowercase();
                low.contains("unikey") || low.contains("evkey")
            }) {
                let ime_el: Element<'_, Message> = if let Some(ref handle) = ime.icon {
                    image(handle.clone())
                        .width(Length::Fixed(14.0))
                        .height(Length::Fixed(14.0))
                        .into()
                } else {
                    text("VN").size(10).font(FONT_SEMIBOLD).color(Color::WHITE).into()
                };
                right = right.push(
                    mouse_area(
                        button(ime_el)
                            .padding([3, 5])
                            .style(menu_item_style(false))
                            .on_press(Message::TrayLeftClick(
                                ime.hwnd,
                                ime.uid,
                                ime.callback_msg,
                            )),
                    )
                    .on_right_press(Message::TrayRightClick(
                        ime.hwnd,
                        ime.uid,
                        ime.callback_msg,
                    )),
                );
            }

            right = right
                .push(
                    button(topbar_tray_glyph())
                        .padding([4, 7])
                        .style(menu_item_style(
                            self.active_popover == ActivePopover::SystemTray,
                        ))
                        .on_press(Message::TogglePopover(ActivePopover::SystemTray)),
                )
                .push(
                    button(network_signal_glyph(
                        self.system_status.network_connected
                            || self.wifi_snapshot.connected_ssid.is_some(),
                    ))
                    .padding([4, 7])
                    .style(menu_item_style(self.active_popover == ActivePopover::Wifi))
                    .on_press(Message::TogglePopover(ActivePopover::Wifi)),
                )
                .push(
                    mouse_area(
                        button(audio_volume_glyph(
                            self.system_status.volume_pct,
                            self.system_status.muted,
                        ))
                        .padding([4, 7])
                        .style(menu_item_style(self.system_status.muted))
                        .on_press(Message::TogglePopover(ActivePopover::ControlCenter)),
                    )
                    .on_scroll(|delta| {
                        let step = match delta {
                            ScrollDelta::Lines { y, .. } | ScrollDelta::Pixels { y, .. } => {
                                if y > 0.0 {
                                    5
                                } else {
                                    -5
                                }
                            }
                        };
                        Message::TopBarScrollVolume(step)
                    }),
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
                .style(menu_item_style(self.active_popover == ActivePopover::Calendar))
                .on_press(Message::TogglePopover(ActivePopover::Calendar)),
            );
        }

        let bar_h = self.settings.top_bar.height as f32;
        let alpha = self.settings.top_bar.opacity as f32 / 100.0;
        let floating = self.settings.top_bar.floating_island;
        let radius = if floating { 10.0 } else { 0.0 };

        let center_spacer: Element<'_, Message> = if self.active_popover != ActivePopover::None {
            mouse_area(Space::new(Length::Fill, Length::Fill))
                .on_press(Message::ClosePopovers)
                .into()
        } else {
            Space::with_width(Length::Fill).into()
        };

        let bar_box = container(
            row![left, center_spacer, right]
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

fn topbar_tray_glyph<'a>() -> Element<'a, Message> {
    let dot = || {
        container(Space::new(2.8, 2.8)).style(|_t: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba8(255, 255, 255, 0.90))),
            border: Border {
                radius: 1.4.into(),
                ..Default::default()
            },
            ..Default::default()
        })
    };
    row![dot(), dot(), dot()]
        .spacing(2.2)
        .align_y(Alignment::Center)
        .into()
}

fn network_signal_glyph<'a>(connected: bool) -> Element<'a, Message> {
    let icon = if connected {
        UiIcon::Wifi(100)
    } else {
        UiIcon::WifiOff
    };
    ui_icon(icon, IconSize::Xs, IconState::Normal, &Palette::dark())
}

fn audio_volume_glyph<'a>(volume_pct: u8, muted: bool) -> Element<'a, Message> {
    let icon = if muted {
        UiIcon::VolumeMute
    } else {
        UiIcon::Volume(volume_pct)
    };
    ui_icon(icon, IconSize::Xs, IconState::Normal, &Palette::dark())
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
    ui_icon(UiIcon::Search, IconSize::Xs, IconState::Normal, &Palette::dark())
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

fn build_dock_utility_icons(squircle_mode: bool) -> DockUtilityIcons {
    let to_handle = |ic: win32_platform::icon::RgbaIcon| {
        image::Handle::from_rgba(ic.width, ic.height, ic.rgba)
    };
    let mc = load_custom_icon_override(&["missioncontrol", "mission_control"], 128, squircle_mode)
        .unwrap_or_else(|| render_macos_utility_icon(MacUtilityIcon::MissionControl, 128));
    let launchpad = load_custom_icon_override(&["launchpad", "applications"], 128, squircle_mode)
        .unwrap_or_else(|| render_macos_utility_icon(MacUtilityIcon::Launchpad, 128));
    let downloads = load_custom_icon_override(&["downloads"], 128, squircle_mode).or_else(|| {
        if squircle_mode {
            Some(render_macos_utility_icon(MacUtilityIcon::Downloads, 128))
        } else {
            extract_known_folder_icon_rgba(KnownFolderIcon::Downloads, 128, false)
        }
    });
    let trash = load_custom_icon_override(&["trash", "recyclebin"], 128, squircle_mode).or_else(|| {
        if squircle_mode {
            Some(render_macos_utility_icon(MacUtilityIcon::Trash, 128))
        } else {
            extract_known_folder_icon_rgba(KnownFolderIcon::RecycleBin, 128, false)
        }
    });
    let settings = load_custom_icon_override(&["settings", "systemsettings"], 128, squircle_mode)
        .unwrap_or_else(|| render_macos_utility_icon(MacUtilityIcon::Settings, 128));

    DockUtilityIcons {
        mc: to_handle(mc),
        launchpad: to_handle(launchpad),
        downloads: downloads.map(to_handle),
        trash: trash.map(to_handle),
        settings: to_handle(settings),
    }
}

fn dock_menu_height_logical(
    is_pinned: bool,
    is_running: bool,
    can_move: bool,
    windows_count: usize,
) -> f32 {
    let mut h = 98.0; // header + Pin/Unpin + Dock Settings + separators + padding
    if is_pinned && can_move {
        h += 31.0; // Move Left / Move Right row
    }
    if windows_count > 1 {
        h += 8.0 + (windows_count.min(4) as f32) * 28.0; // individual window rows + separator
    }
    if is_running {
        h += 126.0; // New Window + Expose + Focus/Minimize + Close / Close All + separators
    }
    h
}

fn main() -> iced::Result {
    enable_per_monitor_dpi();
    tracing_subscriber::fmt::init();

    // Prevent launching duplicate instances that would fight over AppBars & global hotkeys
    let Some(_instance_guard) = acquire_single_instance_mutex() else {
        warn!("Macnux Pro is already running — exiting duplicate instance.");
        return Ok(());
    };

    iced::daemon(AetherShell::title, AetherShell::update, AetherShell::view)
        .subscription(AetherShell::subscription)
        .theme(AetherShell::theme)
        .style(|_state, _theme| iced::daemon::Appearance {
            background_color: Color::TRANSPARENT,
            text_color: Color::WHITE,
        })
        .run_with(AetherShell::boot)
}
