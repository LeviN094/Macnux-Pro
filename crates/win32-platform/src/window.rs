use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, MonitorFromWindow, SetWindowRgn, HRGN,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, ShowWindowAsync, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, HWND_TOPMOST,
    LWA_ALPHA, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
    SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_THICKFRAME,
};

use crate::icon::{resolve_app_identity, AppIdentity};
use crate::monitor::Rect;
use crate::PlatformError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeWindowInfo {
    pub hwnd: usize,
    pub pid: u32,
    pub app_id: String,
    pub app_name: String,
    pub exe_path: Option<String>,
    pub title: String,
    pub class_name: String,
    pub monitor_handle: usize,
    pub visible_frame: Rect,
    pub is_minimized: bool,
    pub is_cloaked: bool,
}

/// Enumerates real top-level user application windows suitable for Taskbar & Mission Control.
pub fn enumerate_app_windows() -> Vec<NativeWindowInfo> {
    let mut list: Vec<NativeWindowInfo> = Vec::new();
    let ptr = &mut list as *mut Vec<NativeWindowInfo>;

    unsafe {
        let _ = EnumWindows(Some(enum_window_proc), LPARAM(ptr as isize));
    }

    list
}

/// Hides or reveals a window across workspaces using a 2-tier production strategy:
/// 1. Primary: Native Shell Cloak via `IApplicationView::SetCloak` (zero flicker, no Electron freeze).
/// 2. Fallback: `ShowWindowAsync(SW_HIDE / SW_SHOWNOACTIVATE)` for legacy windows without an `IApplicationView`.
pub fn set_window_cloaked(hwnd_raw: usize, hide: bool) -> Result<(), PlatformError> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return Err(PlatformError::InvalidHandle);
        }
    }

    // Tier 1: Native ImmersiveShell Cloak (Komorebi / GlazeWM production method)
    if crate::cloak::set_shell_cloak(hwnd_raw, hide).is_ok() {
        // When uncloaking, also ensure a previously SW_HIDE'd window becomes visible
        if !hide {
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindowAsync(hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        return Ok(());
    }

    // Tier 2: Automatic fallback for windows without an IApplicationView
    unsafe {
        if hide {
            let _ = ShowWindowAsync(hwnd, SW_HIDE);
        } else {
            let val = BOOL::from(false);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                &val as *const BOOL as *const c_void,
                std::mem::size_of::<BOOL>() as u32,
            );
            let cmd = if IsIconic(hwnd).as_bool() {
                SW_SHOW
            } else {
                SW_SHOWNOACTIVATE
            };
            let _ = ShowWindowAsync(hwnd, cmd);
        }
    }
    Ok(())
}

/// Returns the true visible window bounds (trimming Win10's 7px invisible resize border).
pub fn get_visible_frame(hwnd: HWND) -> Rect {
    let mut rect = RECT::default();
    unsafe {
        let res = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        );
        if res.is_err() {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
    }
    rect.into()
}

/// Brings a managed window to foreground (restoring if minimized).
pub fn focus_window(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    unsafe {
        let res = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            std::mem::size_of::<u32>() as u32,
        );
        res.is_ok() && cloaked != 0
    }
}

/// Marks our Mission Control overlay `HWND` with `WS_EX_LAYERED` + `LWA_ALPHA` so Chromium's
/// `NativeWindowOcclusionTrackerWin` treats it as a non-occluding translucent overlay and
/// keeps rendering live YouTube / hardware video frames at 60/120fps!
pub fn make_non_occluding_overlay(hwnd_raw: usize, alpha: u8) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_LAYERED.0) == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (ex | WS_EX_LAYERED.0) as isize);
        }
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// Returns true if a window is eligible for COSMIC Hybrid Auto-Tiling
/// (visible, not minimized, not cloaked, and resizable via `WS_THICKFRAME`).
pub fn is_tileable_window(hwnd_raw: usize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return false;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        (style & WS_THICKFRAME.0) != 0
    }
}

/// Positions a window into a tiled slot while compensating for Windows 10's 7px invisible
/// resize borders (`DWMWA_EXTENDED_FRAME_BOUNDS`) so visible edges align with exact uniform gaps!
pub fn position_tiled_window(hwnd_raw: usize, target_visible: Rect) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        let mut raw = RECT::default();
        let mut ext = RECT::default();
        let (pad_l, pad_t, pad_r, pad_b) = if GetWindowRect(hwnd, &mut raw).is_ok()
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut ext as *mut RECT as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
        {
            (
                (ext.left - raw.left).clamp(0, 16),
                (ext.top - raw.top).clamp(0, 16),
                (raw.right - ext.right).clamp(0, 16),
                (raw.bottom - ext.bottom).clamp(0, 16),
            )
        } else {
            (0, 0, 0, 0)
        };

        let left = target_visible.left - pad_l;
        let top = target_visible.top - pad_t;
        let width = (target_visible.width() + pad_l + pad_r).max(120);
        let height = (target_visible.height() + pad_t + pad_b).max(100);

        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Positions and resizes a window using exact physical screen coordinates (bypassing `winit`
/// pre-creation `scale_factor = 1.0` logical/physical mismatch on 125%/150% DPI displays).
pub fn set_window_bounds_physical(hwnd_raw: usize, rect: Rect, activate: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let flags = if activate {
        windows::Win32::UI::WindowsAndMessaging::SET_WINDOW_POS_FLAGS(0)
    } else {
        SWP_NOACTIVATE
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            rect.left,
            rect.top,
            rect.width().max(1),
            rect.height().max(1),
            flags,
        );
    }
}

/// Clips an `HWND` to a true rounded rectangle via `CreateRoundRectRgn` + `SetWindowRgn`.
/// Eliminates Windows 10's rectangular blur wings outside rounded Dock/Popover corners.
pub fn apply_rounded_window_region(
    hwnd_raw: usize,
    width_phys: i32,
    height_phys: i32,
    radius_phys: i32,
) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let d = (radius_phys.max(0) * 2).min(width_phys.min(height_phys));
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        // CreateRoundRectRgn excludes right/bottom pixel edge, so pass width+1, height+1
        let rgn = CreateRoundRectRgn(0, 0, width_phys + 1, height_phys + 1, d, d);
        if !rgn.is_invalid() {
            let applied = SetWindowRgn(hwnd, rgn, true);
            if applied == 0 {
                // Only free on failure; on success Windows owns the HRGN
                let _ = DeleteObject(rgn);
            }
        }
    }
}

/// Removes any custom `SetWindowRgn` clip (used when Top Bar is Edge-to-Edge).
pub fn clear_window_region(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            let _ = SetWindowRgn(hwnd, HRGN::default(), true);
        }
    }
}

/// Shows or hides one of our own shell windows (`Top Bar`, `Dock`) without stealing focus.
pub fn set_shell_window_visible(hwnd_raw: usize, visible: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let cmd = if visible {
            SW_SHOWNOACTIVATE
        } else {
            SW_HIDE
        };
        let _ = ShowWindow(hwnd, cmd);
    }
}

/// Reflows all currently maximized (`IsZoomed`) visible app windows on `monitor_handle` so
/// stubborn Electron/Chromium apps (Antigravity, Chrome, VS Code) re-query `MONITORINFO.rcWork`
/// and snap cleanly BELOW our Top Bar and ABOVE our Dock!
pub fn reflow_maximized_windows(monitor_handle: usize, _work_area: Rect) {
    let apps = enumerate_app_windows();
    for w in apps {
        if w.monitor_handle != monitor_handle || w.is_minimized || w.is_cloaked {
            continue;
        }
        let hwnd = HWND(w.hwnd as *mut c_void);
        unsafe {
            if !IsWindow(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
                continue;
            }
            // Toggling SW_RESTORE -> SW_SHOWMAXIMIZED forces Windows + Chromium OnGetMinMaxInfo
            // to recalculate against the newly updated AppBar / SPI_SETWORKAREA bounds.
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        }
    }
}

/// Checks if a window's visible frame overlaps the given physical screen rectangle
/// (used by macOS `SmartAutoHide` Dock dodge detection).
pub fn is_window_overlapping_rect(hwnd_raw: usize, rect: Rect) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || is_window_cloaked(hwnd)
        {
            return false;
        }
    }
    let frame = get_visible_frame(hwnd);
    frame.left < rect.right
        && frame.right > rect.left
        && frame.top < rect.bottom
        && frame.bottom > rect.top
}

/// Finds a top-level window by exact window title (used to bind `DwmRegisterThumbnail`
/// directly to our Mission Control overlay `HWND`).
pub fn find_window_by_title(title: &str) -> Option<usize> {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let hwnd = FindWindowW(None, PCWSTR(wide.as_ptr())).ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd.0 as usize)
        }
    }
}

/// Returns true if the window is currently visible, not minimized, and not cloaked —
/// i.e. eligible for live zero-copy `DwmRegisterThumbnail` streaming.
pub fn is_live_thumbnail_eligible(hwnd_raw: usize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        IsWindow(hwnd).as_bool()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && !is_window_cloaked(hwnd)
    }
}

/// Computes the `rcSource` crop rectangle (relative to `GetWindowRect`) that trims off
/// Windows 10's invisible resize borders using `DWMWA_EXTENDED_FRAME_BOUNDS`.
pub fn compute_thumbnail_crop(hwnd_raw: usize) -> Option<Rect> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let mut raw = RECT::default();
    let mut ext = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut raw).is_err() {
            return None;
        }
        let has_ext = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok();
        if !has_ext {
            return None;
        }
    }

    let left = (ext.left - raw.left).max(0);
    let top = (ext.top - raw.top).max(0);
    let right = (ext.right - raw.left).max(left + 1);
    let bottom = (ext.bottom - raw.top).max(top + 1);
    Some(Rect {
        left,
        top,
        right,
        bottom,
    })
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_no_activate = (ex_style & WS_EX_NOACTIVATE.0) != 0;

    if (is_tool_window && !is_app_window) || is_no_activate {
        return BOOL(1);
    }

    // Skip owned popup/helper windows unless explicitly marked WS_EX_APPWINDOW
    if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
        if !owner.0.is_null() && !is_app_window {
            return BOOL(1);
        }
    }

    let title_len = GetWindowTextLengthW(hwnd);
    if title_len <= 0 {
        return BOOL(1);
    }

    let mut title_buf = vec![0u16; (title_len + 1) as usize];
    let copied = GetWindowTextW(hwnd, &mut title_buf);
    let title = String::from_utf16_lossy(&title_buf[..copied as usize]);

    let mut class_buf = [0u16; 256];
    let class_len = GetClassNameW(hwnd, &mut class_buf);
    let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);

    // Filter out Windows shell chrome & invisible UWP suspension hosts
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    ) {
        return BOOL(1);
    }

    let cloaked = is_window_cloaked(hwnd);
    let minimized = IsIconic(hwnd).as_bool();
    let frame = get_visible_frame(hwnd);

    if !minimized && (frame.width() < 32 || frame.height() < 32) {
        return BOOL(1);
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    // Never include our own shell process windows in managed app list
    if pid == std::process::id() {
        return BOOL(1);
    }
    let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let AppIdentity {
        app_id,
        display_name,
        exe_path,
    } = resolve_app_identity(hwnd.0 as usize, pid, &title);

    let list = &mut *(lparam.0 as *mut Vec<NativeWindowInfo>);
    list.push(NativeWindowInfo {
        hwnd: hwnd.0 as usize,
        pid,
        app_id,
        app_name: display_name,
        exe_path,
        title,
        class_name,
        monitor_handle: hmon.0 as usize,
        visible_frame: frame,
        is_minimized: minimized,
        is_cloaked: cloaked,
    });

    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_windows_without_panicking() {
        let windows = enumerate_app_windows();
        // Should cleanly execute on any desktop session (even headless/CI)
        for w in &windows {
            assert!(!w.title.is_empty());
            assert!(w.hwnd != 0);
        }
    }
}
