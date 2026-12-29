use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_CLOAKED,
    DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED,
};
use windows::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, MonitorFromWindow, SetWindowRgn, HRGN,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, EnumWindows,
    FindWindowW, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    PostMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ShowWindowAsync, SwitchToThisWindow, ASFW_ANY, GWLP_HWNDPARENT, GWL_EXSTYLE,
    GWL_STYLE, GW_OWNER, HWND_TOPMOST, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOCOPYBITS,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SW_SHOWNOACTIVATE, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_THICKFRAME,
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
    match crate::cloak::set_shell_cloak(hwnd_raw, hide) {
        Ok(()) => {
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
        Err(PlatformError::Win32(e)) if e.code().0 as u32 == 0x8007_0005 => {
            // E_ACCESSDENIED (UIPI): elevated Admin window cannot be cloaked from non-elevated shell
            return Err(PlatformError::Win32(e));
        }
        Err(_) => {}
    }

    // Tier 2: Automatic fallback for windows without an IApplicationView
    unsafe {
        if hide {
            let ok = ShowWindowAsync(hwnd, SW_HIDE).as_bool();
            if !ok && IsWindowVisible(hwnd).as_bool() {
                return Err(PlatformError::Win32(windows::core::Error::from_win32()));
            }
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

/// Brings a managed window to foreground (restoring cleanly if minimized).
/// Uses synchronous `ShowWindow(SW_RESTORE)` when iconic so `SetForegroundWindow` never races
/// against `ShowWindowAsync` or triggers a double-restore flash.
pub fn focus_window(hwnd_raw: usize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            return true;
        }
        if windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd {
            return true;
        }
        SwitchToThisWindow(hwnd, true);
        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd
    }
}

/// Minimizes a managed window to the Dock (Windows Taskbar click-to-minimize ergonomics).
/// When the custom Dock is on the `Left` or `Right` edge (while Windows' native Taskbar is hidden),
/// temporarily suppresses DWM's bottom-bound minimize animation for just this instant so the window
/// never flies down into an empty bottom void.
pub fn minimize_window_toward_edge(hwnd_raw: usize, dock_is_bottom: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        if dock_is_bottom {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            return;
        }
        // Temporarily disable DWM minimize transition to avoid flying to the hidden bottom Taskbar
        let disable = BOOL::from(true);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &disable as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
        let enable = BOOL::from(false);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            &enable as *const BOOL as *const c_void,
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

/// Gracefully requests a managed window to close via `PostMessageW(WM_CLOSE)` (Dock right-click -> Quit/Close).
pub fn close_window(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            let _ = PostMessageW(hwnd, WM_CLOSE, windows::Win32::Foundation::WPARAM(0), LPARAM(0));
        }
    }
}

/// Returns true if the window is currently minimized (`IsIconic`).
pub fn is_window_minimized(hwnd_raw: usize) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe { IsWindow(hwnd).as_bool() && IsIconic(hwnd).as_bool() }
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
/// (visible, not minimized, not cloaked, resizable via `WS_THICKFRAME`, not an owned dialog,
/// and NOT in the Auto-Float exclusion list of compact utility apps like Sticky Notes / Calculator / Settings).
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
        if (style & WS_THICKFRAME.0) == 0 {
            return false;
        }
        // Never tile owned dialog popups (Save As, Open File, Properties, etc.)
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            if !owner.0.is_null() {
                return false;
            }
        }
        // Auto-Float exclusion list for compact utility apps & Macnux Pro's own Settings window
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len > 0 {
            let mut buf = vec![0u16; (title_len + 1) as usize];
            let n = GetWindowTextW(hwnd, &mut buf);
            if n > 0 {
                let title = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
                if title.contains("macnux pro")
                    || title.contains("sticky notes")
                    || title == "calculator"
                    || title == "snipping tool"
                    || title == "snip & sketch"
                    || title == "picture-in-picture"
                    || title == "run"
                {
                    return false;
                }
            }
        }
        true
    }
}

/// Positions a window into a tiled slot while compensating for Windows 10's 7px invisible
/// resize borders (`DWMWA_EXTENDED_FRAME_BOUNDS`) so visible edges align with exact uniform gaps!
///
/// Returns `false` if `SetWindowPos` was rejected by Windows UIPI (`ERROR_ACCESS_DENIED` on an
/// elevated Administrator window), allowing the shell to show a helpful Dynamic Island notice.
pub fn position_tiled_window(hwnd_raw: usize, target_visible: Rect) -> bool {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return true;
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

        match SetWindowPos(
            hwnd,
            HWND::default(),
            left,
            top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        ) {
            Ok(()) => true,
            Err(e) => e.code().0 as u32 != 0x8007_0005,
        }
    }
}

/// Marks a shell window (`Menu Bar`, `Dock`, `Control Center`, `Mission Control`) as a Win32
/// ToolWindow (`WS_EX_TOOLWINDOW`, stripping `WS_EX_APPWINDOW`).
/// This keeps shell chrome out of `Alt+Tab` AND prevents Windows 10 `xxxDesktopRecalc` from
/// ever pushing our Top Bar down into `rcWork.top` after `WM_SETTINGCHANGE` or mouse clicks!
pub fn mark_as_shell_tool_window(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let desired = (ex | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// Toggles `WS_EX_NOACTIVATE` on our shell Compositor `HWND`:
/// - `true` in Desktop mode (Top Bar / Dock) so clicking a Dock icon NEVER steals foreground
///   focus from the active app window (eliminating titlebar deactivation flash!).
/// - `false` when Mission Control or All Applications opens so keyboard search & `Esc` work!
pub fn set_window_no_activate(hwnd_raw: usize, no_activate: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let desired = if no_activate {
            ex | WS_EX_NOACTIVATE.0
        } else {
            ex & !WS_EX_NOACTIVATE.0
        };
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
        }
    }
}

/// Marks a hover tooltip window as click-through, non-activating, and hidden from Alt+Tab.
pub fn mark_as_tooltip_window(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let desired =
            (ex | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)
                & !WS_EX_APPWINDOW.0;
        if desired != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired as isize);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// Applies real Windows 10/11 Acrylic Blur-Behind (`ACCENT_ENABLE_ACRYLICBLURBEHIND`) via
/// `user32.dll!SetWindowCompositionAttribute` so our borderless Dock & Menu Bar render authentic
/// Liquid Glass frosted refraction even at low/zero background opacity!
pub fn apply_acrylic_blur_behind(hwnd_raw: usize, enabled: bool, tint_abgr: u32) {
    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }
    #[repr(C)]
    struct WindowCompositionAttributeData {
        attribute: u32,
        data: *mut c_void,
        size_of_data: usize,
    }
    type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttributeData) -> i32;

    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let Ok(user32) =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(windows::core::w!("user32.dll"))
        else {
            return;
        };
        let Some(proc) = windows::Win32::System::LibraryLoader::GetProcAddress(
            user32,
            windows::core::s!("SetWindowCompositionAttribute"),
        ) else {
            return;
        };
        let set_wca: SetWcaFn = std::mem::transmute(proc as *const c_void);
        let mut policy = AccentPolicy {
            // 4 = ACCENT_ENABLE_ACRYLICBLURBEHIND, 0 = ACCENT_DISABLED
            accent_state: if enabled { 4 } else { 0 },
            accent_flags: if enabled { 2 } else { 0 },
            gradient_color: if enabled { tint_abgr } else { 0 },
            animation_id: 0,
        };
        let mut data = WindowCompositionAttributeData {
            attribute: 19, // WCA_ACCENT_POLICY
            data: &mut policy as *mut AccentPolicy as *mut c_void,
            size_of_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set_wca(hwnd, &mut data);
    }
}

/// Returns the current physical screen rectangle of an `HWND` via `GetWindowRect`.
pub fn get_window_rect_physical(hwnd_raw: usize) -> Option<Rect> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let mut r = RECT::default();
    unsafe {
        if !IsWindow(hwnd).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return None;
        }
    }
    Some(r.into())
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

/// Lightweight bounds guard: only invokes `SetWindowPos` if the `HWND` actually drifted from
/// `rect`, ensuring zero-overhead locking of Top Bar (`y = 0`) and Dock on Windows 10.
pub fn ensure_window_bounds_physical(hwnd_raw: usize, rect: Rect) -> bool {
    if get_window_rect_physical(hwnd_raw) == Some(rect) {
        return false;
    }
    set_window_bounds_physical(hwnd_raw, rect, false);
    true
}

/// Sets the Win32 owner window (`GWLP_HWNDPARENT`) so `child_hwnd` is guaranteed by `win32k`
/// to ALWAYS remain above `owner_hwnd` in Z-order — even when the user clicks `owner_hwnd`!
pub fn set_window_owner(child_hwnd: usize, owner_hwnd: Option<usize>) {
    let child = HWND(child_hwnd as *mut c_void);
    let owner = owner_hwnd.unwrap_or(0) as isize;
    unsafe {
        if IsWindow(child).as_bool() {
            SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner);
        }
    }
}

/// Clips an `HWND` to an offset rounded rectangle `(x, y, x+w, y+h)` — lets a fixed-size GPU
/// canvas animate a pill smoothly at 120fps (0 SwapChain recreations!) while keeping clicks
/// outside the pill 100% pass-through!
pub fn apply_offset_rounded_window_region(
    hwnd_raw: usize,
    x_phys: i32,
    y_phys: i32,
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
        let rgn = CreateRoundRectRgn(
            x_phys,
            y_phys,
            x_phys + width_phys + 1,
            y_phys + height_phys + 1,
            d,
            d,
        );
        if !rgn.is_invalid() {
            let applied = SetWindowRgn(hwnd, rgn, true);
            if applied == 0 {
                let _ = DeleteObject(rgn);
            }
        }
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

/// Shows or hides one of our own shell windows (`Top Bar`, `Dock`, `Mission Control`) without stealing focus.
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

/// Reveals and focuses a pre-warmed shell overlay (`Mission Control`) without resizing or
/// triggering `SWP_FRAMECHANGED` (eliminating DX12 SwapChain recreation flicker).
pub fn show_and_focus_shell_window(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Raises a shell window (e.g. `Dock`) to the top of the `HWND_TOPMOST` Z-order without moving,
/// resizing, activating, or rebuilding its `HRGN` (zero flicker over Mission Control).
pub fn bring_to_topmost_no_activate(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Reflows maximized (`IsZoomed`) visible app windows on `monitor_handle` **in-place** using
/// atomic `BeginDeferWindowPos` / `DeferWindowPos` / `EndDeferWindowPos` (keeping `WS_MAXIMIZE`
/// intact — NEVER calling `SW_RESTORE` + `SW_SHOWMAXIMIZED` which caused a 38ms un-maximize white
/// flash at the old taskbar area!).
pub fn reflow_maximized_windows(monitor_handle: usize, fallback_work_area: Rect) {
    let apps = enumerate_app_windows();
    let targets: Vec<usize> = apps
        .into_iter()
        .filter(|w| {
            if w.monitor_handle != monitor_handle || w.is_minimized || w.is_cloaked {
                return false;
            }
            let hwnd = HWND(w.hwnd as *mut c_void);
            unsafe { IsWindow(hwnd).as_bool() && IsZoomed(hwnd).as_bool() }
        })
        .map(|w| w.hwnd)
        .collect();

    if targets.is_empty() {
        return;
    }

    std::thread::spawn(move || {
        // Brief settle so Explorer finishes committing ABM_SETPOS / SPI_GETWORKAREA
        std::thread::sleep(std::time::Duration::from_millis(35));
        let wa = crate::taskbar::get_primary_work_area().unwrap_or(fallback_work_area);

        let mut needs_move: Vec<(HWND, i32, i32, i32, i32)> = Vec::new();
        for hwnd_raw in targets {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            unsafe {
                if !IsWindow(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
                    continue;
                }
                let cur = get_visible_frame(hwnd);
                if (cur.top - wa.top).abs() <= 2
                    && (cur.bottom - wa.bottom).abs() <= 2
                    && (cur.left - wa.left).abs() <= 2
                    && (cur.right - wa.right).abs() <= 2
                {
                    continue;
                }
                let mut raw = RECT::default();
                let (pad_l, pad_t, pad_r, pad_b) = if GetWindowRect(hwnd, &mut raw).is_ok() {
                    (
                        (cur.left - raw.left).clamp(0, 16),
                        (cur.top - raw.top).clamp(0, 16),
                        (raw.right - cur.right).clamp(0, 16),
                        (raw.bottom - cur.bottom).clamp(0, 16),
                    )
                } else {
                    (0, 0, 0, 0)
                };
                needs_move.push((
                    hwnd,
                    wa.left - pad_l,
                    wa.top - pad_t,
                    (wa.width() + pad_l + pad_r).max(200),
                    (wa.height() + pad_t + pad_b).max(200),
                ));
            }
        }

        if needs_move.is_empty() {
            return;
        }

        unsafe {
            if let Ok(mut hdwp) = BeginDeferWindowPos(needs_move.len() as i32) {
                for (hwnd, x, y, w, h) in &needs_move {
                    if let Ok(next) = DeferWindowPos(
                        hdwp,
                        *hwnd,
                        HWND::default(),
                        *x,
                        *y,
                        *w,
                        *h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_FRAMECHANGED,
                    ) {
                        hdwp = next;
                    }
                }
                let _ = EndDeferWindowPos(hdwp);
            } else {
                for (hwnd, x, y, w, h) in &needs_move {
                    let _ = SetWindowPos(
                        *hwnd,
                        HWND::default(),
                        *x,
                        *y,
                        *w,
                        *h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_FRAMECHANGED,
                    );
                }
            }
        }
    });
}

/// Checks if a single maximized window is still stuck on an old work area (e.g. after restoring
/// from minimized or switching back from another workspace) and reflows it in-place with zero flash.
pub fn ensure_maximized_window_fits_work_area(hwnd_raw: usize, fallback_work_area: Rect) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || IsIconic(hwnd).as_bool() || !IsZoomed(hwnd).as_bool() {
            return;
        }
    }
    let wa = crate::taskbar::get_primary_work_area().unwrap_or(fallback_work_area);
    let f = get_visible_frame(hwnd);
    if (f.top - wa.top).abs() <= 3
        && (f.bottom - wa.bottom).abs() <= 3
        && (f.left - wa.left).abs() <= 3
        && (f.right - wa.right).abs() <= 3
    {
        return;
    }
    unsafe {
        let mut raw = RECT::default();
        let (pad_l, pad_t, pad_r, pad_b) = if GetWindowRect(hwnd, &mut raw).is_ok() {
            (
                (f.left - raw.left).clamp(0, 16),
                (f.top - raw.top).clamp(0, 16),
                (raw.right - f.right).clamp(0, 16),
                (raw.bottom - f.bottom).clamp(0, 16),
            )
        } else {
            (0, 0, 0, 0)
        };
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            wa.left - pad_l,
            wa.top - pad_t,
            (wa.width() + pad_l + pad_r).max(200),
            (wa.height() + pad_t + pad_b).max(200),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_FRAMECHANGED,
        );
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
