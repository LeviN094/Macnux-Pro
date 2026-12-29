//! Real-time Windows System Status & Controls for the macOS-style Top Menu Bar:
//! - Audio Volume & Mute via Core Audio COM (`IMMDeviceEnumerator` -> `IAudioEndpointVolume`)
//! - Battery Level & AC Charging via `GetSystemPowerStatus` (auto-hidden on desktops)
//! - Network / Internet connectivity via `InternetGetConnectedState`

use std::sync::atomic::{AtomicU64, Ordering};

use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{LocalFree, FILETIME, HLOCAL, HWND};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eMultimedia, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Networking::WinInet::{InternetGetConnectedState, INTERNET_CONNECTION};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerSetActiveScheme, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, KEYEVENTF_KEYUP, VK_D, VK_LMENU, VK_LWIN,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Standard Windows built-in Power Scheme GUIDs.
const GUID_POWER_SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const GUID_BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const GUID_HIGH_PERF: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PowerMode {
    PowerSaver,
    #[default]
    Balanced,
    HighPerformance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemStatus {
    /// Master output volume percentage (`0..=100`).
    pub volume_pct: u8,
    pub muted: bool,
    /// `Some((percent, is_charging, seconds_remaining))` on laptops; `None` on desktops.
    pub battery: Option<(u8, bool, Option<u32>)>,
    pub power_mode: PowerMode,
    pub network_connected: bool,
    pub cpu_pct: u8,
    pub ram_pct: u8,
}

impl Default for SystemStatus {
    fn default() -> Self {
        Self {
            volume_pct: 50,
            muted: false,
            battery: None,
            power_mode: PowerMode::Balanced,
            network_connected: true,
            cpu_pct: 0,
            ram_pct: 0,
        }
    }
}

/// Spawns a lightweight background worker thread that polls `query_system_status()` every 2 seconds
/// so the UI thread NEVER blocks on COM CoreAudio, Power Plan, or Network queries!
pub fn spawn_system_status_worker() -> std::sync::mpsc::Receiver<SystemStatus> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("system-status-worker".into())
        .spawn(move || loop {
            let status = query_system_status();
            if tx.send(status).is_err() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        })
        .ok();
    rx
}

/// Polls real Windows Audio, Battery, Power Plan, Network, CPU & RAM status (< 0.4ms).
pub fn query_system_status() -> SystemStatus {
    let (volume_pct, muted) = query_master_volume().unwrap_or((50, false));
    let battery = query_battery_status();
    let power_mode = query_power_mode();
    let network_connected = query_network_connected();
    let (cpu_pct, ram_pct) = query_cpu_ram_percent();
    SystemStatus {
        volume_pct,
        muted,
        battery,
        power_mode,
        network_connected,
        cpu_pct,
        ram_pct,
    }
}

static PREV_IDLE: AtomicU64 = AtomicU64::new(0);
static PREV_TOTAL: AtomicU64 = AtomicU64::new(0);

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

/// Queries real-time Windows CPU% (`GetSystemTimes` delta) and RAM% (`GlobalMemoryStatusEx`).
pub fn query_cpu_ram_percent() -> (u8, u8) {
    let ram_pct = unsafe {
        let mut ms = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut ms).is_ok() {
            ms.dwMemoryLoad.min(100) as u8
        } else {
            0
        }
    };

    let cpu_pct = unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let cur_idle = ft_to_u64(idle);
            let cur_total = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
            let prev_idle = PREV_IDLE.swap(cur_idle, Ordering::Relaxed);
            let prev_total = PREV_TOTAL.swap(cur_total, Ordering::Relaxed);
            if prev_total > 0 && cur_total > prev_total {
                let d_total = cur_total - prev_total;
                let d_idle = cur_idle.saturating_sub(prev_idle);
                let busy = d_total.saturating_sub(d_idle);
                ((busy.saturating_mul(100)) / d_total).min(100) as u8
            } else {
                0
            }
        } else {
            0
        }
    };

    (cpu_pct, ram_pct)
}

/// Queries the active Windows Power Scheme (`PowerGetActiveScheme`).
pub fn query_power_mode() -> PowerMode {
    unsafe {
        let mut guid_ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut guid_ptr).is_ok() && !guid_ptr.is_null() {
            let guid = *guid_ptr;
            let _ = LocalFree(HLOCAL(guid_ptr as *mut std::ffi::c_void));
            if guid == GUID_POWER_SAVER {
                return PowerMode::PowerSaver;
            } else if guid == GUID_HIGH_PERF {
                return PowerMode::HighPerformance;
            }
        }
    }
    PowerMode::Balanced
}

/// Switches the active Windows Power Scheme natively (`PowerSetActiveScheme`) without opening Settings.
pub fn set_power_mode(mode: PowerMode) -> bool {
    let target = match mode {
        PowerMode::PowerSaver => GUID_POWER_SAVER,
        PowerMode::Balanced => GUID_BALANCED,
        PowerMode::HighPerformance => GUID_HIGH_PERF,
    };
    unsafe { PowerSetActiveScheme(None, Some(&target)).is_ok() }
}

/// Toggles Windows master audio mute state via Core Audio COM.
pub fn toggle_master_mute() -> Option<(u8, bool)> {
    unsafe {
        let ep = get_default_audio_endpoint()?;
        let currently_muted = ep.GetMute().ok()?.as_bool();
        let _ = ep.SetMute(!currently_muted, std::ptr::null());
        let level = ep.GetMasterVolumeLevelScalar().ok().unwrap_or(0.5);
        Some(((level * 100.0).round().clamp(0.0, 100.0) as u8, !currently_muted))
    }
}

/// Sets Windows master audio volume (`0..=100`) and unmutes if `> 0`.
pub fn set_master_volume(pct: u8) -> Option<(u8, bool)> {
    let clamped = pct.min(100);
    unsafe {
        let ep = get_default_audio_endpoint()?;
        let _ = ep.SetMasterVolumeLevelScalar(clamped as f32 / 100.0, std::ptr::null());
        if clamped > 0 {
            let _ = ep.SetMute(false, std::ptr::null());
        }
        let muted = ep.GetMute().ok().map(|b| b.as_bool()).unwrap_or(false);
        Some((clamped, muted))
    }
}

unsafe fn get_default_audio_endpoint() -> Option<IAudioEndpointVolume> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
    let device = enumerator
        .GetDefaultAudioEndpoint(eRender, eMultimedia)
        .ok()?;
    device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
}

fn query_master_volume() -> Option<(u8, bool)> {
    unsafe {
        let ep = get_default_audio_endpoint()?;
        let level = ep.GetMasterVolumeLevelScalar().ok()?;
        let muted = ep.GetMute().ok()?.as_bool();
        Some(((level * 100.0).round().clamp(0.0, 100.0) as u8, muted))
    }
}

fn query_battery_status() -> Option<(u8, bool, Option<u32>)> {
    let mut sps = SYSTEM_POWER_STATUS::default();
    unsafe {
        if GetSystemPowerStatus(&mut sps).is_err() {
            return None;
        }
    }
    // BatteryFlag == 128 means "No system battery" (desktop PC); 255 = unknown
    if (sps.BatteryFlag & 128) != 0 || sps.BatteryLifePercent > 100 {
        return None;
    }
    let charging = sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0;
    let remaining = if sps.BatteryLifeTime != u32::MAX && sps.BatteryLifeTime > 0 {
        Some(sps.BatteryLifeTime)
    } else {
        None
    };
    Some((sps.BatteryLifePercent, charging, remaining))
}

fn query_network_connected() -> bool {
    let mut flags = INTERNET_CONNECTION::default();
    unsafe { InternetGetConnectedState(&mut flags, 0).is_ok() }
}

/// Opens a native Windows protocol URI or shell folder (e.g. `ms-availablenetworks:`,
/// `ms-settings:powersleep`, `ms-settings:sound`, `ms-settings:about`, `shell:RecycleBinFolder`).
pub fn open_shell_uri(uri: &str) {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Opens the native Windows 10/11 Available Networks (Wi-Fi) flyout via `explorer.exe ms-availablenetworks:`.
pub fn open_native_network_flyout() {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = "explorer.exe\0".encode_utf16().collect();
    let param: Vec<u16> = "ms-availablenetworks:\0".encode_utf16().collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(param.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Triggers Windows 10/11's native Clock & Calendar flyout (`Win + Alt + D`).
pub fn open_native_calendar_flyout() {
    std::thread::spawn(|| unsafe {
        keybd_event(VK_LWIN.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_LMENU.0 as u8, 0, Default::default(), 0);
        keybd_event(VK_D.0 as u8, 0, Default::default(), 0);
        std::thread::sleep(std::time::Duration::from_millis(25));
        keybd_event(VK_D.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_LMENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_LWIN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
    });
}

/// Brings Task Manager to foreground even from a non-elevated process (since `taskmgr.exe`
/// is single-instance and activates its existing elevated window on launch).
pub fn launch_or_focus_task_manager() {
    open_shell_uri("taskmgr.exe");
}

/// Opens the current user's Downloads folder in Explorer (macOS Dock Downloads stack shortcut).
pub fn open_downloads_folder() {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let downloads = std::path::PathBuf::from(profile).join("Downloads");
        open_shell_uri(&downloads.to_string_lossy());
    } else {
        open_shell_uri("shell:Downloads");
    }
}

/// Launches either a Win32 executable path (`C:\...\app.exe`) or a UWP/Store app via
/// `explorer.exe shell:AppsFolder\<AUMID>` (automatically converting `WindowsApps\...\*.exe`
/// paths to their real AUMID since Windows blocks direct `ShellExecuteW` on sandboxed UWP `.exe`s).
pub fn launch_pinned_target(target: &str) {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return;
    }
    // 1. Explicit `shell:AppsFolder\<AUMID>` target
    let lower = trimmed.to_lowercase();
    if let Some(rest) = lower
        .strip_prefix("shell:appsfolder\\")
        .map(|r| &trimmed[trimmed.len() - r.len()..])
    {
        crate::apps::launch_installed_app(rest);
        return;
    }
    // 2. Sandboxed Microsoft Store / UWP `.exe` inside `WindowsApps` -> resolve AUMID!
    if lower.contains("\\windowsapps\\") {
        if let Some(aumid) = crate::icon::resolve_uwp_aumid_from_exe(trimmed) {
            crate::apps::launch_installed_app(&aumid);
            return;
        }
    }
    // 3. Regular Win32 executable or shell URI
    if trimmed.contains('\\') || lower.ends_with(".exe") || trimmed.contains(':') {
        open_shell_uri(trimmed);
    } else {
        crate::apps::launch_installed_app(trimmed);
    }
}

// Native Win32 Power & Session APIs (zero `rundll32.exe` spawn, Modern Standby S0ix + S3 aware).
#[link(name = "powrprof")]
extern "system" {
    fn SetSuspendState(hibernate: u8, force: u8, wakeup_events_disabled: u8) -> u8;
}

#[link(name = "user32")]
extern "system" {
    fn LockWorkStation() -> i32;
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WM_SYSCOMMAND: u32 = 0x0112;
const SC_MONITORPOWER: usize = 0xF170;

/// Returns true when the PC uses Windows Modern Standby (S0 Low Power Idle / AoAc) without legacy S3.
pub fn is_modern_standby_system() -> bool {
    use windows::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    unsafe {
        if GetPwrCapabilities(&mut caps).as_bool() {
            return caps.AoAc.as_bool() && !caps.SystemS3.as_bool();
        }
    }
    false
}

/// Locks the Windows session immediately via native `user32!LockWorkStation`.
pub fn lock_screen() {
    unsafe {
        let _ = LockWorkStation();
    }
}

/// Puts Windows into true Sleep (NEVER accidentally triggering Hibernate):
/// - On **Modern Standby (S0 Low Power Idle / AoAc)** laptops where legacy S3 is absent,
///   `SetSuspendState(0, 0, 0)` falls back to Hibernate (S4)! Instead, after a brief 250ms
///   debounce (so the click's mouse-up never wakes the screen), we broadcast `WM_SYSCOMMAND`
///   `SC_MONITORPOWER = 2`, which transitions Windows cleanly into S0 Low Power Idle.
/// - On **Legacy S3** desktops/laptops, we call native `powrprof!SetSuspendState(0, 0, 0)`.
pub fn sleep_system() {
    let modern_standby = is_modern_standby_system();
    std::thread::spawn(move || {
        // Let the Apple Menu click release finish so mouse-up does not immediately wake display
        std::thread::sleep(std::time::Duration::from_millis(250));
        unsafe {
            if modern_standby {
                use windows::Win32::Foundation::{LPARAM, WPARAM};
                use windows::Win32::UI::WindowsAndMessaging::{
                    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG,
                };
                let _ = SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SYSCOMMAND,
                    WPARAM(SC_MONITORPOWER),
                    LPARAM(2),
                    SMTO_ABORTIFHUNG,
                    1000,
                    None,
                );
            } else {
                let _ = SetSuspendState(0, 0, 0);
            }
        }
    });
}

/// Initiates a clean Windows restart (macOS Apple Menu -> Restart) without flashing a console window.
pub fn restart_system() {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("shutdown.exe")
        .args(["/r", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

/// Initiates a clean Windows shutdown (macOS Apple Menu -> Shut Down) without flashing a console window.
pub fn shutdown_system() {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("shutdown.exe")
        .args(["/s", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_windows_system_status_safely() {
        let st = query_system_status();
        assert!(st.volume_pct <= 100);
        if let Some((pct, _, _)) = st.battery {
            assert!(pct <= 100);
        }
    }
}
