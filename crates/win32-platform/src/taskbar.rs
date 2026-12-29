use std::ffi::c_void;
use std::sync::Once;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS,
    ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, ABN_POSCHANGED, ABS_ALWAYSONTOP, ABS_AUTOHIDE,
    APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetClassNameW, GetForegroundWindow, GetWindowLongPtrW, IsWindowVisible, RegisterClassW,
    SendMessageTimeoutW, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW, GWLP_USERDATA,
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETWORKAREA,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOW, WM_APP, WM_SETTINGCHANGE, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

use crate::monitor::Rect;

const APPBAR_HOST_CLASS: windows::core::PCWSTR = w!("MacnuxAppBarHostWnd");
const WM_APPBAR_CALLBACK: u32 = WM_APP + 101;
static REGISTER_APPBAR_CLASS: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarEdge {
    Top,
    Bottom,
    Left,
    Right,
}

/// Queries the current primary monitor desktop work area via `SPI_GETWORKAREA`.
pub fn get_primary_work_area() -> Option<Rect> {
    let mut r = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut c_void),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    Some(r.into())
}

/// Sets the primary monitor desktop work area via `SPI_SETWORKAREA` and broadcasts
/// `WM_SETTINGCHANGE` asynchronously so the Shell UI thread NEVER stutters during preset switches!
pub fn set_primary_work_area(rect: Rect) {
    let mut r = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        );
    }
    // Broadcast WM_SETTINGCHANGE off the UI thread so hung background apps never freeze Settings
    std::thread::spawn(|| unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            80,
            None,
        );
    });
}

/// Sets the primary work area and sends a bounded synchronous `WM_SETTINGCHANGE` broadcast
/// (180ms cap per window) so Explorer and Electron/Chrome apps commit the new `rcWork` BEFORE
/// `reflow_maximized_windows` runs — preventing stale bottom/left/right gaps when moving the Dock!
pub fn set_primary_work_area_sync(rect: Rect) {
    let mut r = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some(&mut r as *mut RECT as *mut c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        );
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            180,
            None,
        );
    }
}

/// Queries whether the native Windows Taskbar (`Shell_TrayWnd`) currently has Auto-Hide enabled.
pub fn get_native_taskbar_autohide() -> bool {
    unsafe {
        let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) else {
            return false;
        };
        if tray.0.is_null() {
            return false;
        }
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: tray,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32;
        (state & ABS_AUTOHIDE) != 0
    }
}

/// Sets or clears Windows' native Taskbar Auto-Hide (`ABM_SETSTATE` + `ABS_AUTOHIDE`) on
/// `Shell_TrayWnd`. When `autohide = true`, `explorer.exe` immediately releases its 40-50px
/// bottom work-area reservation so maximized windows fill 100% down to the bottom edge while
/// our own `AppBarRegistration` reserves Top Bar & Right/Left/Bottom Dock cleanly!
pub fn set_native_taskbar_autohide(autohide: bool) {
    unsafe {
        let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) else {
            return;
        };
        if tray.0.is_null() {
            return;
        }
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: tray,
            ..Default::default()
        };
        let current = SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32;
        let always_on_top = current & ABS_ALWAYSONTOP;
        abd.lParam = LPARAM(if autohide {
            (ABS_AUTOHIDE | always_on_top) as isize
        } else {
            always_on_top as isize
        });
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

/// Returns true if the native Windows Taskbar (`Shell_TrayWnd`) is currently visible.
pub fn is_native_taskbar_visible() -> bool {
    unsafe {
        FindWindowW(w!("Shell_TrayWnd"), None)
            .map(|h| !h.0.is_null() && IsWindowVisible(h).as_bool())
            .unwrap_or(false)
    }
}

/// Returns true if a native Windows shell flyout (Wi-Fi `ms-availablenetworks:`, Calendar, Start,
/// or `Shell_TrayWnd`) currently holds foreground focus — so we don't prematurely hide the taskbar
/// while the user is actively picking a Wi-Fi network!
pub fn is_windows_flyout_focused() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut buf);
        if len <= 0 {
            return false;
        }
        let cls = String::from_utf16_lossy(&buf[..len as usize]);
        matches!(
            cls.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "NotifyIconOverflowWindow"
        )
    }
}

/// Safely hides or restores the native Windows taskbar (`Shell_TrayWnd` & `Shell_SecondaryTrayWnd`)
/// without terminating `explorer.exe`.
pub fn set_native_taskbar_visible(visible: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };
    unsafe {
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !primary.0.is_null() {
                let _ = ShowWindow(primary, cmd);
            }
        }
        if let Ok(secondary) = FindWindowW(w!("Shell_SecondaryTrayWnd"), None) {
            if !secondary.0.is_null() {
                let _ = ShowWindow(secondary, cmd);
            }
        }
    }
}

struct AppBarHostState {
    edge: BarEdge,
    rect: Rect,
}

unsafe fn apply_appbar_pos(hwnd: HWND, edge: BarEdge, rect: Rect) {
    let desired_w = rect.width().max(1);
    let desired_h = rect.height().max(1);
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APPBAR_CALLBACK,
        uEdge: match edge {
            BarEdge::Top => ABE_TOP,
            BarEdge::Bottom => ABE_BOTTOM,
            BarEdge::Left => ABE_LEFT,
            BarEdge::Right => ABE_RIGHT,
        },
        rc: RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        },
        ..Default::default()
    };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    match edge {
        BarEdge::Top => abd.rc.bottom = abd.rc.top + desired_h,
        BarEdge::Bottom => abd.rc.top = abd.rc.bottom - desired_h,
        BarEdge::Left => abd.rc.right = abd.rc.left + desired_w,
        BarEdge::Right => abd.rc.left = abd.rc.right - desired_w,
    }
    SHAppBarMessage(ABM_SETPOS, &mut abd);
}

unsafe extern "system" fn appbar_host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_APPBAR_CALLBACK && (wparam.0 as u32) == ABN_POSCHANGED {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const AppBarHostState;
        if !ptr.is_null() {
            let state = &*ptr;
            apply_appbar_pos(hwnd, state.edge, state.rect);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_appbar_host_class() {
    REGISTER_APPBAR_CLASS.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(appbar_host_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: APPBAR_HOST_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

/// Dedicated hidden Win32 `AppBarHostWnd` (`0×0`, `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) that owns
/// `SHAppBarMessage` registration and handles `ABN_POSCHANGED` cleanly without touching `winit`/`Iced`
/// UI windows! This prevents Windows 10's `xxxDesktopRecalc` from ever shifting our Top Bar down.
pub struct AppBarRegistration {
    host_hwnd: HWND,
    state_ptr: *mut AppBarHostState,
    registered: bool,
}

impl AppBarRegistration {
    pub fn register(edge: BarEdge, rect: Rect) -> Self {
        ensure_appbar_host_class();
        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let host_hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                APPBAR_HOST_CLASS,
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

            if host_hwnd.0.is_null() {
                return Self {
                    host_hwnd,
                    state_ptr: std::ptr::null_mut(),
                    registered: false,
                };
            }

            let state_ptr = Box::into_raw(Box::new(AppBarHostState { edge, rect }));
            SetWindowLongPtrW(host_hwnd, GWLP_USERDATA, state_ptr as isize);

            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: host_hwnd,
                uCallbackMessage: WM_APPBAR_CALLBACK,
                ..Default::default()
            };
            let added = SHAppBarMessage(ABM_NEW, &mut abd) != 0;
            if added {
                apply_appbar_pos(host_hwnd, edge, rect);
            }

            Self {
                host_hwnd,
                state_ptr,
                registered: added,
            }
        }
    }

    /// Atomically updates an existing AppBar's edge & reserved rectangle via `ABM_QUERYPOS` +
    /// `ABM_SETPOS` on the SAME `host_hwnd` (no `ABM_REMOVE`, no `DestroyWindow`, no 20ms gap)
    /// so Windows 10 never flashes white when moving the Dock between Bottom / Left / Right!
    pub fn update(&mut self, edge: BarEdge, rect: Rect) {
        if !self.registered || self.host_hwnd.0.is_null() || self.state_ptr.is_null() {
            return;
        }
        unsafe {
            let state = &mut *self.state_ptr;
            if state.edge == edge && state.rect == rect {
                return;
            }
            state.edge = edge;
            state.rect = rect;
            apply_appbar_pos(self.host_hwnd, edge, rect);
        }
    }
}

impl Drop for AppBarRegistration {
    fn drop(&mut self) {
        unsafe {
            if self.registered && !self.host_hwnd.0.is_null() {
                let mut abd = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: self.host_hwnd,
                    ..Default::default()
                };
                SHAppBarMessage(ABM_REMOVE, &mut abd);
                self.registered = false;
            }
            if !self.host_hwnd.0.is_null() {
                SetWindowLongPtrW(self.host_hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.host_hwnd);
                self.host_hwnd = HWND::default();
            }
            if !self.state_ptr.is_null() {
                let _ = Box::from_raw(self.state_ptr);
                self.state_ptr = std::ptr::null_mut();
            }
        }
    }
}

/// Safely toggles visibility of Windows Desktop shortcut icons (`SysListView32` inside
/// `SHELLDLL_DefView`) without modifying any shortcuts, Explorer icons, or registry keys.
/// Always call `set_desktop_icons_visible(true)` on clean exit or recovery.
pub fn set_desktop_icons_visible(visible: bool) {
    unsafe {
        let mut def_view = HWND::default();
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if !progman.0.is_null() {
                if let Ok(dv) = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None)
                {
                    if !dv.0.is_null() {
                        def_view = dv;
                    }
                }
            }
        }

        if def_view.0.is_null() {
            unsafe extern "system" fn find_worker_defview(
                hwnd: HWND,
                lparam: LPARAM,
            ) -> windows::Win32::Foundation::BOOL {
                if let Ok(dv) = FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), None) {
                    if !dv.0.is_null() {
                        let out = &mut *(lparam.0 as *mut HWND);
                        *out = dv;
                        return windows::Win32::Foundation::BOOL(0);
                    }
                }
                windows::Win32::Foundation::BOOL(1)
            }
            let _ = EnumWindows(
                Some(find_worker_defview),
                LPARAM(&mut def_view as *mut HWND as isize),
            );
        }

        if !def_view.0.is_null() {
            if let Ok(list_view) =
                FindWindowExW(def_view, HWND::default(), w!("SysListView32"), None)
            {
                if !list_view.0.is_null() {
                    let _ = ShowWindow(list_view, if visible { SW_SHOW } else { SW_HIDE });
                }
            }
        }
    }
}
