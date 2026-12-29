pub mod apps;
pub mod cloak;
pub mod events;
pub mod icon;
pub mod monitor;
pub mod region;
pub mod smtc;
pub mod snapshot;
pub mod startup;
pub mod system_status;
pub mod taskbar;
pub mod thumbnail;
pub mod tray;
pub mod wallpaper;
pub mod wifi;
pub mod window;

use std::ffi::c_void;
use thiserror::Error;
use windows::core::w;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Win32 API call failed: {0}")]
    Win32(#[from] windows::core::Error),
    #[error("Invalid window handle")]
    InvalidHandle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsGeneration {
    Windows10,
    Windows11,
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub generation: WindowsGeneration,
    /// Native DWMWA_WINDOW_CORNER_PREFERENCE support (Windows 11 22000+)
    pub native_rounded_corners: bool,
    /// Native DWMWA_SYSTEMBACKDROP_TYPE Mica/Acrylic support (Windows 11 22621+)
    pub native_mica_backdrop: bool,
    /// Windows.Graphics.Capture support (Windows 10 1903 / build 18362+)
    pub graphics_capture_supported: bool,
    /// True when app windows carry Win10 invisible resize borders that must be trimmed via DWMWA_EXTENDED_FRAME_BOUNDS
    pub needs_extended_frame_trim: bool,
}

impl PlatformCapabilities {
    /// Detects the true Windows build via `ntdll!RtlGetVersion` (unaffected by manifest shims).
    pub fn detect() -> Self {
        let (major, minor, build) = query_rtl_os_version().unwrap_or((10, 0, 19041));
        let generation = if major >= 10 && build >= 22000 {
            WindowsGeneration::Windows11
        } else if major >= 10 {
            WindowsGeneration::Windows10
        } else {
            WindowsGeneration::Legacy
        };

        Self {
            major,
            minor,
            build,
            generation,
            native_rounded_corners: build >= 22000,
            native_mica_backdrop: build >= 22621,
            graphics_capture_supported: build >= 18362,
            needs_extended_frame_trim: generation == WindowsGeneration::Windows10,
        }
    }

    pub fn os_label(&self) -> String {
        match self.generation {
            WindowsGeneration::Windows11 => format!("Windows 11 (Build {})", self.build),
            WindowsGeneration::Windows10 => format!("Windows 10 (Build {})", self.build),
            WindowsGeneration::Legacy => format!("Windows {}.{} (Build {})", self.major, self.minor, self.build),
        }
    }
}

/// Enables Per-Monitor DPI Awareness v2 for crisp multi-DPI coordinates across Win10 & Win11.
pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn query_rtl_os_version() -> Option<(u32, u32, u32)> {
    type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;

    unsafe {
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
        let proc = GetProcAddress(ntdll, windows::core::s!("RtlGetVersion"))?;
        let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc as *const c_void);

        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if rtl_get_version(&mut info) == 0 {
            Some((info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_real_windows_capabilities() {
        let caps = PlatformCapabilities::detect();
        assert!(caps.major >= 10);
        assert!(caps.build >= 18362);
        assert!(caps.graphics_capture_supported);
    }
}
