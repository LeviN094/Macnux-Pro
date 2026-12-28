use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, ShowWindow, SystemParametersInfoW, SPIF_SENDCHANGE, SPI_GETWORKAREA,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOW,
};

use crate::monitor::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarEdge {
    Top,
    Bottom,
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

/// Sets the primary monitor desktop work area via `SPI_SETWORKAREA` so maximized windows
/// cleanly stop below our 28px Menu Bar and expand to the bottom when native Taskbar is hidden.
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
            SPIF_SENDCHANGE,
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

/// RAII AppBar registration that reserves desktop work area so maximized windows
/// never overlap our custom Top Slim Bar or Floating Dock.
pub struct AppBarRegistration {
    hwnd: HWND,
    registered: bool,
}

impl AppBarRegistration {
    pub fn register(hwnd_raw: usize, edge: BarEdge, rect: Rect, callback_msg: u32) -> Self {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            uCallbackMessage: callback_msg,
            uEdge: match edge {
                BarEdge::Top => ABE_TOP,
                BarEdge::Bottom => ABE_BOTTOM,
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
