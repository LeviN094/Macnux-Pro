use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE,
    ABM_SETPOS, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SendMessageTimeoutW, ShowWindow, SystemParametersInfoW, HWND_BROADCAST,
    SMTO_ABORTIFHUNG, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_GETWORKAREA, SPI_SETWORKAREA,
    SW_HIDE, SW_SHOW, WM_SETTINGCHANGE,
};

use crate::monitor::Rect;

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
/// `WM_SETTINGCHANGE` so Electron/Chromium/Win32 apps recalculate maximize bounds.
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
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETWORKAREA.0 as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            None,
        );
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

/// RAII AppBar registration (`SHAppBarMessage`) that properly clamps bar thickness
/// BETWEEN `ABM_QUERYPOS` and `ABM_SETPOS` per Microsoft's AppBar contract.
pub struct AppBarRegistration {
    hwnd: HWND,
    registered: bool,
}

impl AppBarRegistration {
    pub fn register(hwnd_raw: usize, edge: BarEdge, rect: Rect, callback_msg: u32) -> Self {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let desired_w = rect.width().max(1);
        let desired_h = rect.height().max(1);
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: callback_msg,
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

        let registered = unsafe {
            let added = SHAppBarMessage(ABM_NEW, &mut abd) != 0;
            if added {
                SHAppBarMessage(ABM_QUERYPOS, &mut abd);
                // Re-apply exact bar thickness after ABM_QUERYPOS adjusts the anchor edge
                match edge {
                    BarEdge::Top => abd.rc.bottom = abd.rc.top + desired_h,
                    BarEdge::Bottom => abd.rc.top = abd.rc.bottom - desired_h,
                    BarEdge::Left => abd.rc.right = abd.rc.left + desired_w,
                    BarEdge::Right => abd.rc.left = abd.rc.right - desired_w,
                }
                SHAppBarMessage(ABM_SETPOS, &mut abd);
            }
            added
        };

        Self { hwnd, registered }
    }
}

impl Drop for AppBarRegistration {
    fn drop(&mut self) {
        if self.registered {
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                ..Default::default()
            };
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
            self.registered = false;
        }
    }
}
