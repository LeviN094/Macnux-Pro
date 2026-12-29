//! Native Windows 10 System Tray Reader & Click Proxy (`Shell_TrayWnd` + `NotifyIconOverflowWindow`):
//! - Reads live tray icons (Unikey/EVKey V↔E, Zalo, VPN, Bluetooth, OBS, Steam...) directly from
//!   `ToolbarWindow32` via cross-process `VirtualAllocEx` + `ReadProcessMemory` (zero DLL injection!).
//! - Extracts each icon's LIVE `HICON` via `DrawIconEx` into a crisp 32-bit RGBA bitmap so dynamic
//!   tray icons like Unikey's red `V` / blue `E` reflect real-time state.
//! - Proxies native Left-Click & Right-Click directly to the owning app's tray message loop.
//! - Gracefully falls back to `Win + B` on Windows 11 22H2+ XAML trays without ever panicking.

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, KEYEVENTF_KEYUP, VK_B, VK_LWIN, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, DrawIconEx, FindWindowExW, FindWindowW, GetWindowThreadProcessId,
    IsWindow, PostMessageW, SendMessageTimeoutW, DI_NORMAL, HICON, SMTO_ABORTIFHUNG,
    WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::icon::{extract_app_icon_rgba, normalize_icon_rgba, RgbaIcon};

const TB_GETBUTTON: u32 = 0x0417;
const TB_BUTTONCOUNT: u32 = 0x0418;
const TBSTATE_HIDDEN: u8 = 0x08;

#[derive(Debug, Clone)]
pub struct TrayIconInfo {
    pub hwnd: usize,
    pub uid: u32,
    pub callback_msg: u32,
    pub tooltip: String,
    pub icon: Option<RgbaIcon>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TbButton64 {
    i_bitmap: i32,
    id_command: i32,
    fs_state: u8,
    fs_style: u8,
    b_reserved: [u8; 6],
    dw_data: usize,
    i_string: isize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TrayData64 {
    hwnd: u64,
    uid: u32,
    callback_msg: u32,
    reserved: [u32; 2],
    hicon: u64,
}

struct RemoteAllocGuard {
    process: HANDLE,
    ptr: *mut c_void,
}

impl Drop for RemoteAllocGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = VirtualFreeEx(self.process, self.ptr, 0, MEM_RELEASE);
            }
        }
        if !self.process.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.process);
            }
        }
    }
}

/// Enumerates live notification-area icons from both the visible Windows 10 Notification Area
/// (`Shell_TrayWnd` -> `TrayNotifyWnd` -> `SysPager` -> `ToolbarWindow32`) and the Overflow Flyout
/// (`NotifyIconOverflowWindow` -> `ToolbarWindow32`).
pub fn enumerate_tray_icons() -> Vec<TrayIconInfo> {
    let mut results: Vec<TrayIconInfo> = Vec::new();
    let mut seen: HashSet<(usize, u32)> = HashSet::new();

    for toolbar in find_tray_toolbars() {
        read_toolbar_icons(toolbar, &mut results, &mut seen);
    }

    results
}

fn find_tray_toolbars() -> Vec<HWND> {
    let mut out = Vec::new();
    unsafe {
        // 1. Primary Notification Area toolbar
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !tray.0.is_null() {
                if let Ok(notify) = FindWindowExW(tray, HWND::default(), w!("TrayNotifyWnd"), None)
                {
                    if !notify.0.is_null() {
                        if let Ok(pager) =
                            FindWindowExW(notify, HWND::default(), w!("SysPager"), None)
                        {
                            if !pager.0.is_null() {
                                if let Ok(tb) = FindWindowExW(
                                    pager,
                                    HWND::default(),
                                    w!("ToolbarWindow32"),
                                    None,
                                ) {
                                    if !tb.0.is_null() {
                                        out.push(tb);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Overflow Tray Area toolbar (hidden chevron icons like Unikey/Zalo/VPN)
        if let Ok(overflow) = FindWindowW(w!("NotifyIconOverflowWindow"), None) {
            if !overflow.0.is_null() {
                if let Ok(tb) =
                    FindWindowExW(overflow, HWND::default(), w!("ToolbarWindow32"), None)
                {
                    if !tb.0.is_null() {
                        out.push(tb);
                    }
                }
            }
        }
    }
    out
}

fn read_toolbar_icons(
    toolbar: HWND,
    out: &mut Vec<TrayIconInfo>,
    seen: &mut HashSet<(usize, u32)>,
) {
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(toolbar, Some(&mut pid));
        if pid == 0 {
            return;
        }

        let mut count_res: usize = 0;
        if SendMessageTimeoutW(
            toolbar,
            TB_BUTTONCOUNT,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            200,
            Some(&mut count_res),
        )
        .0 == 0
        {
            return;
        }
        let count = count_res.min(64);
        if count == 0 {
            return;
        }

        let Ok(process) = OpenProcess(PROCESS_VM_OPERATION | PROCESS_VM_READ, false, pid) else {
            return;
        };
        let remote_ptr = VirtualAllocEx(
            process,
            None,
            std::mem::size_of::<TbButton64>(),
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote_ptr.is_null() {
            let _ = CloseHandle(process);
            return;
        }
        let _guard = RemoteAllocGuard {
            process,
            ptr: remote_ptr,
        };

        for idx in 0..count {
            let mut ok_res: usize = 0;
            if SendMessageTimeoutW(
                toolbar,
                TB_GETBUTTON,
                WPARAM(idx),
                LPARAM(remote_ptr as isize),
                SMTO_ABORTIFHUNG,
                150,
                Some(&mut ok_res),
            )
            .0 == 0
                || ok_res == 0
            {
                continue;
            }

            let mut btn = TbButton64::default();
            if ReadProcessMemory(
                process,
                remote_ptr,
                &mut btn as *mut TbButton64 as *mut c_void,
                std::mem::size_of::<TbButton64>(),
                None,
            )
            .is_err()
            {
                continue;
            }
            if (btn.fs_state & TBSTATE_HIDDEN) != 0 || btn.dw_data == 0 {
                continue;
            }

            let mut tdata = TrayData64::default();
            if ReadProcessMemory(
                process,
                btn.dw_data as *const c_void,
                &mut tdata as *mut TrayData64 as *mut c_void,
                std::mem::size_of::<TrayData64>(),
                None,
            )
            .is_err()
            {
                continue;
            }

            let owner_hwnd = tdata.hwnd as usize;
            if owner_hwnd == 0 || !IsWindow(HWND(owner_hwnd as *mut c_void)).as_bool() {
                continue;
            }
            if !seen.insert((owner_hwnd, tdata.uid)) {
                continue;
            }

            let mut tooltip = String::new();
            if btn.i_string > 0xFFFF {
                let mut tip_buf = [0u16; 128];
                if ReadProcessMemory(
                    process,
                    btn.i_string as *const c_void,
                    tip_buf.as_mut_ptr() as *mut c_void,
                    tip_buf.len() * 2,
                    None,
                )
                .is_ok()
                {
                    let end = tip_buf.iter().position(|&c| c == 0).unwrap_or(tip_buf.len());
                    tooltip = String::from_utf16_lossy(&tip_buf[..end])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string();
                }
            }

            // Skip built-in Windows shell/system tray icons (Wi-Fi, Audio, Battery, Security)
            // owned by explorer.exe or matching known Windows system flyouts
            let mut owner_pid = 0u32;
            GetWindowThreadProcessId(HWND(owner_hwnd as *mut c_void), Some(&mut owner_pid));
            if owner_pid == pid {
                continue;
            }
            let tip_low = tooltip.to_lowercase();
            if tip_low.starts_with("speakers")
                || tip_low.starts_with("headphones")
                || tip_low.contains("internet access")
                || (tip_low.contains("remaining") && tip_low.contains('%'))
                || tip_low.contains("fully charged")
                || tip_low.contains("windows security")
                || tip_low.contains("safely remove hardware")
            {
                continue;
            }

            if tooltip.is_empty() {
                tooltip = "Tray App".into();
            }

            // Dynamic IME apps (EVKey / UniKey) swap HICON live (V <-> E), so render their live HICON;
            // for all other apps (Dropbox, CloudShot, ESET, Zalo...), extract crisp 64x64 from `.exe` first!
            let is_dynamic_ime = tip_low.contains("unikey") || tip_low.contains("evkey");
            let icon = if is_dynamic_ime {
                hicon_to_rgba(HICON(tdata.hicon as *mut c_void), 24, false)
            } else {
                let id = crate::icon::resolve_app_identity(owner_hwnd, owner_pid, &tooltip);
                id.exe_path
                    .and_then(|p| extract_app_icon_rgba(&p, 64, false))
                    .or_else(|| hicon_to_rgba(HICON(tdata.hicon as *mut c_void), 32, true))
            };

            out.push(TrayIconInfo {
                hwnd: owner_hwnd,
                uid: tdata.uid,
                callback_msg: tdata.callback_msg,
                tooltip,
                icon,
            });
        }
    }
}

/// Renders a live Win32 `HICON` into a crisp 32-bit RGBA bitmap via `DrawIconEx`.
fn hicon_to_rgba(hicon: HICON, size: u32, normalize: bool) -> Option<RgbaIcon> {
    if hicon.0.is_null() {
        return None;
    }
    unsafe {
        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32), // Top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let dib_res = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0);
        let icon = if let Ok(dib) = dib_res {
            if !dib.is_invalid() && !bits_ptr.is_null() {
                let byte_len = (size * size * 4) as usize;
                std::ptr::write_bytes(bits_ptr as *mut u8, 0, byte_len);
                let old = SelectObject(mem_dc, dib);
                let drawn = DrawIconEx(
                    mem_dc,
                    0,
                    0,
                    hicon,
                    size as i32,
                    size as i32,
                    0,
                    None,
                    DI_NORMAL,
                )
                .is_ok();
                SelectObject(mem_dc, old);

                let result = if drawn {
                    let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
                    let mut rgba = Vec::with_capacity(byte_len);
                    let mut has_alpha = false;
                    let mut has_color = false;
                    for px in bgra.chunks_exact(4) {
                        if px[3] > 0 {
                            has_alpha = true;
                        }
                        if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                            has_color = true;
                        }
                        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                    }
                    if !has_alpha && has_color {
                        for px in rgba.chunks_exact_mut(4) {
                            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                                px[3] = 255;
                            }
                        }
                    }
                    if has_color || has_alpha {
                        let raw = RgbaIcon {
                            width: size,
                            height: size,
                            rgba,
                        };
                        Some(if normalize {
                            normalize_icon_rgba(raw, size, false)
                        } else {
                            raw
                        })
                    } else {
                        None
                    }
                } else {
                    None
                };

                let _ = DeleteObject(dib);
                result
            } else {
                None
            }
        } else {
            None
        };

        let _ = DeleteDC(mem_dc);
        ReleaseDC(HWND::default(), screen_dc);
        icon
    }
}

/// Proxies a native Left-Click or Right-Click directly to a tray icon's owning application
/// (e.g. Left-Click Unikey toggles V ↔ E; Left-Click Zalo opens Zalo; Right-Click opens native menu!).
pub fn invoke_tray_click(hwnd_raw: usize, uid: u32, callback_msg: u32, right_click: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || callback_msg == 0 {
            return;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        if right_click {
            let _ = PostMessageW(hwnd, callback_msg, WPARAM(uid as usize), LPARAM(WM_RBUTTONDOWN as isize));
            let _ = PostMessageW(hwnd, callback_msg, WPARAM(uid as usize), LPARAM(WM_RBUTTONUP as isize));
            let _ = PostMessageW(hwnd, callback_msg, WPARAM(uid as usize), LPARAM(WM_CONTEXTMENU as isize));
        } else {
            let _ = PostMessageW(hwnd, callback_msg, WPARAM(uid as usize), LPARAM(WM_LBUTTONDOWN as isize));
            let _ = PostMessageW(hwnd, callback_msg, WPARAM(uid as usize), LPARAM(WM_LBUTTONUP as isize));
        }
    }
}

/// Universal fallback (`Win + B` then `Enter`) for opening Windows 11's native XAML tray flyout.
pub fn open_native_tray_flyout() {
    std::thread::spawn(|| unsafe {
        keybd_event(VK_LWIN.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_B.0 as u8, 0, Default::default(), 0);
        std::thread::sleep(Duration::from_millis(25));
        keybd_event(VK_B.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        std::thread::sleep(Duration::from_millis(60));
        keybd_event(VK_RETURN.0 as u8, 0, Default::default(), 0);
        std::thread::sleep(Duration::from_millis(20));
        keybd_event(VK_RETURN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    });
}

/// Background System Tray worker: enumerates live tray icons off the UI thread on startup,
/// every 4 seconds, and immediately on demand (e.g. after clicking Unikey V↔E!).
pub fn spawn_tray_worker() -> (Sender<()>, Receiver<Vec<TrayIconInfo>>) {
    let (req_tx, req_rx) = mpsc::channel::<()>();
    let (res_tx, res_rx) = mpsc::channel::<Vec<TrayIconInfo>>();
    std::thread::Builder::new()
        .name("win10-tray-worker".into())
        .spawn(move || loop {
            let icons = enumerate_tray_icons();
            if res_tx.send(icons).is_err() {
                break;
            }
            // Wait up to 4 seconds OR wake immediately on refresh request
            match req_rx.recv_timeout(Duration::from_secs(4)) {
                Ok(()) => {
                    // Drain any coalesced requests
                    while req_rx.try_recv().is_ok() {}
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        })
        .ok();
    (req_tx, res_rx)
}

#[allow(dead_code)]
fn _assert_pcwstr_used(_: PCWSTR) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_tray_icons_safely_without_panicking() {
        let icons = enumerate_tray_icons();
        for ic in &icons {
            assert!(ic.hwnd != 0);
            assert!(!ic.tooltip.is_empty());
        }
    }
}
