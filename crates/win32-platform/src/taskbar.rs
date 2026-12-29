use std::ffi::c_void;
use std::sync::Once;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, ABN_POSCHANGED, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GetWindowLongPtrW,
    RegisterClassW, SendMessageTimeoutW, SetWindowLongPtrW, ShowWindow, SystemParametersInfoW,
    GWLP_USERDATA, HWND_BROADCAST, SMTO_ABORTIFHUNG, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SPI_GETWORKAREA, SPI_SETWORKAREA, SW_HIDE, SW_SHOW, WM_APP, WM_SETTINGCHANGE, WNDCLASSW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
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
