//! Event-driven Win32 Global Hotkeys (`RegisterHotKey`) and real-time window lifecycle
//! hooks (`SetWinEventHook` with `WINEVENT_OUTOFCONTEXT`).
//!
//! Runs on a dedicated Win32 message-pump thread (0% idle CPU, zero DLL injection).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::OnceLock;
use std::thread;

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT,
    MOD_SHIFT, VK_A, VK_DOWN, VK_LBUTTON, VK_LEFT, VK_OEM_COMMA, VK_RBUTTON, VK_RIGHT, VK_T, VK_UP,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible,
    RegisterClassW, RegisterWindowMessageW, TranslateMessage, EVENT_OBJECT_DESTROY,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, MSG, OBJID_WINDOW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_HOTKEY, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::monitor::Rect;
use crate::window::is_window_cloaked;

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

/// RAII guard holding a process-wide Win32 Named Mutex (`Local\MacnuxPro_SingleInstance`)
/// so launching a second copy of Macnux Pro exits cleanly instead of conflicting over AppBars & hotkeys.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Attempts to acquire the single-instance mutex. Returns `None` if another instance is already running.
pub fn acquire_single_instance_mutex() -> Option<SingleInstanceGuard> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\MacnuxPro_SingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            return None;
        }
        Some(SingleInstanceGuard { handle })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    SwitchWorkspace(u32),
    MoveFocusedToWorkspace(u32),
    CyclePrevWorkspace,
    CycleNextWorkspace,
    ToggleMissionControl,
    ToggleAppExpose,
    ToggleAppLauncher,
    ToggleTiling,
    ToggleSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent {
    Hotkey(HotkeyAction),
    WindowForeground(usize),
    WindowShown(usize),
    WindowDestroyed(usize),
    WindowTitleChanged(usize),
    /// Emitted when `explorer.exe` restarts (`TaskbarCreated` broadcast) so Macnux Pro can
    /// re-register AppBars and re-hide the native Windows taskbar automatically!
    ExplorerRestarted,
}

// Hotkey ID ranges
const HK_SWITCH_BASE: i32 = 100; // 101..=109 -> Alt + 1..9
const HK_MOVE_BASE: i32 = 200; // 201..=209 -> Alt + Shift + 1..9
const HK_CYCLE_PREV: i32 = 301; // Alt + Left
const HK_CYCLE_NEXT: i32 = 302; // Alt + Right
const HK_MISSION_CONTROL: i32 = 303; // Alt + Up
const HK_APP_EXPOSE: i32 = 304; // Alt + Down
const HK_TOGGLE_TILING: i32 = 305; // Alt + T
const HK_SETTINGS: i32 = 306; // Alt + , (macOS Cmd+, equivalent)
const HK_APP_LAUNCHER: i32 = 307; // Alt + A (Ubuntu Super+A / macOS Launchpad)

static EVENT_TX: OnceLock<Sender<PlatformEvent>> = OnceLock::new();

/// Returns true if the physical left mouse button is currently held down.
/// Used to safely clear Dock drag state if the button was released outside `shell_hwnd`'s `HitShape`.
pub fn is_left_mouse_button_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 }
}

/// Returns true if the physical right mouse button is currently held down.
pub fn is_right_mouse_button_down() -> bool {
    unsafe { (GetAsyncKeyState(VK_RBUTTON.0 as i32) as u16 & 0x8000) != 0 }
}

/// Returns current physical cursor coordinates (used by macOS Hot Corner detector).
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

/// Returns true when an exclusive DirectX/Vulkan fullscreen game is running.
pub fn is_fullscreen_game_active() -> bool {
    unsafe {
        SHQueryUserNotificationState()
            .map(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false)
    }
}

/// Returns true when EITHER an exclusive fullscreen game (`QUNS_RUNNING_D3D_FULL_SCREEN`) OR
/// a Borderless Fullscreen app/video (YouTube `F`, Netflix, VLC, PowerPoint, Borderless Games)
/// is active on `monitor_bounds` — allowing Top Bar, Dynamic Island, and Dock to auto-hide cleanly!
pub fn is_fullscreen_app_active(monitor_bounds: Rect, self_hwnd: Option<usize>) -> bool {
    if is_fullscreen_game_active() {
        return true;
    }
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null()
            || !IsWindow(fg).as_bool()
            || !IsWindowVisible(fg).as_bool()
            || IsIconic(fg).as_bool()
            || is_window_cloaked(fg)
        {
            return false;
        }
        if self_hwnd == Some(fg.0 as usize) {
            return false;
        }

        // Ignore desktop shell hosts (`Progman`, `WorkerW`, `Shell_TrayWnd`)
        let mut cls_buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut cls_buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }

        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        // Fullscreen if window spans the entire monitor bounds (within 2px tolerance)
        r.left <= monitor_bounds.left + 2
            && r.top <= monitor_bounds.top + 2
            && r.right >= monitor_bounds.right - 2
            && r.bottom >= monitor_bounds.bottom - 2
    }
}

/// Returns the currently focused top-level window handle (if any).
pub fn foreground_window() -> Option<usize> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd.0 as usize)
        }
    }
}

/// Starts a background Win32 message-loop thread that emits global hotkeys and live
/// window focus/show/destroy/title events.
pub fn spawn_platform_event_listener() -> Receiver<PlatformEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = EVENT_TX.set(tx.clone());

    thread::Builder::new()
        .name("win32-event-loop".into())
        .spawn(move || unsafe {
            let alt = MOD_ALT | MOD_NOREPEAT;
            let alt_shift = MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;

            // Register Alt + 1..9 (Switch Workspace) and Alt + Shift + 1..9 (Move Window)
            for n in 1..=9u32 {
                let vk = 0x30 + n; // '1'..'9'
                let _ = RegisterHotKey(HWND::default(), HK_SWITCH_BASE + n as i32, alt, vk);
                let _ = RegisterHotKey(HWND::default(), HK_MOVE_BASE + n as i32, alt_shift, vk);
            }
            let _ = RegisterHotKey(
                HWND::default(),
                HK_CYCLE_PREV,
                alt | HOT_KEY_MODIFIERS(0),
                VK_LEFT.0 as u32,
            );
            let _ = RegisterHotKey(HWND::default(), HK_CYCLE_NEXT, alt, VK_RIGHT.0 as u32);
            let _ = RegisterHotKey(HWND::default(), HK_MISSION_CONTROL, alt, VK_UP.0 as u32);
            let _ = RegisterHotKey(HWND::default(), HK_APP_EXPOSE, alt, VK_DOWN.0 as u32);
            let _ = RegisterHotKey(HWND::default(), HK_TOGGLE_TILING, alt, VK_T.0 as u32);
            let _ = RegisterHotKey(HWND::default(), HK_SETTINGS, alt, VK_OEM_COMMA.0 as u32);
            let _ = RegisterHotKey(HWND::default(), HK_APP_LAUNCHER, alt, VK_A.0 as u32);

            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let hook_fg = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );
            let hook_obj = SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_NAMECHANGE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            );

            // Hidden top-level listener window for `TaskbarCreated` (`explorer.exe` crash/restart recovery)
            let tb_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Relaxed);
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(shell_event_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: w!("MacnuxShellEventWnd"),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let event_hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("MacnuxShellEventWnd"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                HWND::default(),
                None,
                hinstance,
                None,
            )
            .unwrap_or_default();

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).into() {
                if msg.message == WM_HOTKEY {
                    if let Some(action) = decode_hotkey(msg.wParam) {
                        let _ = tx.send(PlatformEvent::Hotkey(action));
                    }
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if !event_hwnd.0.is_null() {
                let _ = DestroyWindow(event_hwnd);
            }

            if !hook_fg.is_invalid() {
                let _ = UnhookWinEvent(hook_fg);
            }
            if !hook_obj.is_invalid() {
                let _ = UnhookWinEvent(hook_obj);
            }
            for n in 1..=9i32 {
                let _ = UnregisterHotKey(HWND::default(), HK_SWITCH_BASE + n);
                let _ = UnregisterHotKey(HWND::default(), HK_MOVE_BASE + n);
            }
            let _ = UnregisterHotKey(HWND::default(), HK_CYCLE_PREV);
            let _ = UnregisterHotKey(HWND::default(), HK_CYCLE_NEXT);
            let _ = UnregisterHotKey(HWND::default(), HK_MISSION_CONTROL);
            let _ = UnregisterHotKey(HWND::default(), HK_APP_EXPOSE);
            let _ = UnregisterHotKey(HWND::default(), HK_TOGGLE_TILING);
            let _ = UnregisterHotKey(HWND::default(), HK_SETTINGS);
            let _ = UnregisterHotKey(HWND::default(), HK_APP_LAUNCHER);
        })
        .expect("Failed to spawn Win32 event loop thread");

    rx
}

fn decode_hotkey(wparam: WPARAM) -> Option<HotkeyAction> {
    let id = wparam.0 as i32;
    if (HK_SWITCH_BASE + 1..=HK_SWITCH_BASE + 9).contains(&id) {
        Some(HotkeyAction::SwitchWorkspace((id - HK_SWITCH_BASE) as u32))
    } else if (HK_MOVE_BASE + 1..=HK_MOVE_BASE + 9).contains(&id) {
        Some(HotkeyAction::MoveFocusedToWorkspace((id - HK_MOVE_BASE) as u32))
    } else if id == HK_CYCLE_PREV {
        Some(HotkeyAction::CyclePrevWorkspace)
    } else if id == HK_CYCLE_NEXT {
        Some(HotkeyAction::CycleNextWorkspace)
    } else if id == HK_MISSION_CONTROL {
        Some(HotkeyAction::ToggleMissionControl)
    } else if id == HK_APP_EXPOSE {
        Some(HotkeyAction::ToggleAppExpose)
    } else if id == HK_TOGGLE_TILING {
        Some(HotkeyAction::ToggleTiling)
    } else if id == HK_SETTINGS {
        Some(HotkeyAction::ToggleSettings)
    } else if id == HK_APP_LAUNCHER {
        Some(HotkeyAction::ToggleAppLauncher)
    } else {
        None
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if hwnd.0.is_null() || id_object != OBJID_WINDOW.0 || id_child != 0 {
        return;
    }
    let Some(tx) = EVENT_TX.get() else {
        return;
    };
    let raw = hwnd.0 as usize;
    let ev = match event {
        EVENT_SYSTEM_FOREGROUND => PlatformEvent::WindowForeground(raw),
        EVENT_OBJECT_SHOW => PlatformEvent::WindowShown(raw),
        EVENT_OBJECT_DESTROY => PlatformEvent::WindowDestroyed(raw),
        EVENT_OBJECT_NAMECHANGE => PlatformEvent::WindowTitleChanged(raw),
        _ => return,
    };
    let _ = tx.send(ev);
}

unsafe extern "system" fn shell_event_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if tb_msg != 0 && msg == tb_msg {
        if let Some(tx) = EVENT_TX.get() {
            let _ = tx.send(PlatformEvent::ExplorerRestarted);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[allow(dead_code)]
fn _assert_lparam_unused(_: LPARAM) {}
