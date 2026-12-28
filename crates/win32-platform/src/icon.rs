//! High-DPI (`96x96`) application icon extraction via `IShellItemImageFactory`
//! and clean macOS-style application display name resolution.

use std::ffi::c_void;
use std::path::Path;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, SIZE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowThreadProcessId,
};

#[derive(Debug, Clone)]
pub struct AppIdentity {
    pub app_id: String,
    pub display_name: String,
    pub exe_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RgbaIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Resolves the real process executable path (unwrapping UWP `ApplicationFrameHost.exe`
/// by inspecting its `Windows.UI.Core.CoreWindow` child) and produces a clean macOS-style app name.
pub fn resolve_app_identity(hwnd_raw: usize, pid: u32, fallback_title: &str) -> AppIdentity {
    let mut exe_path = query_exe_path(pid);

    // Unwrap UWP apps hosted inside ApplicationFrameHost.exe (e.g. Sticky Notes, Settings, Calculator)
    if let Some(ref path) = exe_path {
        if path.to_lowercase().ends_with("applicationframehost.exe") {
            if let Some(real_pid) = find_uwp_child_pid(hwnd_raw, pid) {
                if let Some(uwp_path) = query_exe_path(real_pid) {
                    exe_path = Some(uwp_path);
                }
            }
        }
    }

    if let Some(ref path) = exe_path {
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fallback_title);
        let display_name = pretty_app_name(stem, fallback_title);
        AppIdentity {
            app_id: path.to_lowercase(),
            display_name,
            exe_path: Some(path.clone()),
        }
    } else {
        AppIdentity {
            app_id: format!("pid:{pid}"),
            display_name: fallback_title.chars().take(18).collect(),
            exe_path: None,
        }
    }
}

/// Extracts a crisp `size x size` RGBA icon from an `.exe` path using `IShellItemImageFactory`.
pub fn extract_app_icon_rgba(exe_path: &str, size: i32) -> Option<RgbaIcon> {
    let wide: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbmp: HBITMAP = factory
            .GetImage(
                SIZE {
                    cx: size,
                    cy: size,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;

        let icon = hbitmap_to_rgba(hbmp, size as u32, size as u32);
        let _ = DeleteObject(hbmp);
        icon
    }
}

unsafe fn hbitmap_to_rgba(hbmp: HBITMAP, width: u32, height: u32) -> Option<RgbaIcon> {
    let dc = GetDC(HWND::default());
    if dc.is_invalid() {
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // Top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut buf = vec![0u8; (width * height * 4) as usize];
    let lines = GetDIBits(
        dc,
        hbmp,
        0,
        height,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    ReleaseDC(HWND::default(), dc);

    if lines == 0 {
        return None;
    }

    let mut max_alpha = 0u8;
    for px in buf.chunks_exact(4) {
        if px[3] > max_alpha {
            max_alpha = px[3];
        }
    }

    let mut rgba = Vec::with_capacity(buf.len());
    for px in buf.chunks_exact(4) {
        let a = if max_alpha == 0 {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                255
            } else {
                0
            }
        } else {
            px[3]
        };
        rgba.extend_from_slice(&[px[2], px[1], px[0], a]);
    }

    Some(RgbaIcon {
        width,
        height,
        rgba,
    })
}

fn query_exe_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

fn find_uwp_child_pid(hwnd_raw: usize, host_pid: u32) -> Option<u32> {
    struct Search {
        host_pid: u32,
        found: Option<u32>,
    }
    unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut Search);
        let mut cls = [0u16; 128];
        let n = GetClassNameW(hwnd, &mut cls);
        let name = String::from_utf16_lossy(&cls[..n as usize]);
        if name == "Windows.UI.Core.CoreWindow" {
            let mut child_pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut child_pid));
            if child_pid != 0 && child_pid != state.host_pid {
                state.found = Some(child_pid);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let mut search = Search {
        host_pid,
        found: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            HWND(hwnd_raw as *mut c_void),
            Some(enum_child),
            LPARAM(&mut search as *mut Search as isize),
        );
    }
    search.found
}

fn pretty_app_name(stem: &str, fallback_title: &str) -> String {
    match stem.to_lowercase().as_str() {
        "applicationframehost" => fallback_title.chars().take(18).collect(),
        "chrome" => "Chrome".into(),
        "msedge" => "Edge".into(),
        "firefox" => "Firefox".into(),
        "brave" => "Brave".into(),
        "code" => "VS Code".into(),
        "antigravity" => "Antigravity".into(),
        "windowsterminal" | "pwsh" | "powershell" | "cmd" => "Terminal".into(),
        "explorer" => "Finder".into(),
        "taskmgr" => "Activity Monitor".into(),
        "notepad" => "Notes".into(),
        "microsoft.notes" => "Sticky Notes".into(),
        "discord" => "Discord".into(),
        "slack" => "Slack".into(),
        "spotify" => "Spotify".into(),
        "telegram" => "Telegram".into(),
        "zalo" => "Zalo".into(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => fallback_title.chars().take(16).collect(),
            }
        }
    }
}
