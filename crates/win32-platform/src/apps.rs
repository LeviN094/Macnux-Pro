//! Enumerates & launches all installed Windows applications (both Win32 desktop apps and
//! Microsoft Store / UWP apps like Sticky Notes, Calculator, Terminal, Settings) directly
//! from `FOLDERID_AppsFolder` via pure Win32 COM — powering Ubuntu `Win + A` / macOS Launchpad!

use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::mpsc;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHGetKnownFolderItem, ShellExecuteW, KF_FLAG_DEFAULT, SIGDN_DESKTOPABSOLUTEPARSING,
    SIGDN_NORMALDISPLAY, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::icon::{hbitmap_to_rgba, normalize_icon_rgba, RgbaIcon};

#[derive(Debug, Clone)]
pub struct InstalledApp {
    pub name: String,
    pub launch_id: String,
    pub icon: Option<RgbaIcon>,
}

/// Enumerates all installed Win32 & UWP/Store apps from `shell:AppsFolder` with crisp high-DPI icons.
pub fn enumerate_installed_apps(icon_size: i32, squircle_mode: bool) -> Vec<InstalledApp> {
    let mut apps: Vec<InstalledApp> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(folder): windows::core::Result<IShellItem> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return apps;
        };

        let Ok(enumerator): windows::core::Result<IEnumShellItems> =
            folder.BindToHandler(None, &BHID_EnumItems)
        else {
            return apps;
        };

        let mut item_buf: [Option<IShellItem>; 1] = [None];
        let mut fetched: u32 = 0;

        while enumerator.Next(&mut item_buf, Some(&mut fetched)).is_ok() && fetched > 0 {
            if let Some(item) = item_buf[0].take() {
                let name = read_shell_display_name(&item, SIGDN_NORMALDISPLAY);
                let parsing = read_shell_display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING);
                if let (Some(name), Some(launch_id)) = (name, parsing) {
                    let trimmed = name.trim().to_string();
                    if trimmed.is_empty()
                        || trimmed.to_lowercase().contains("uninstall")
                        || trimmed.to_lowercase().starts_with("readme")
                    {
                        continue;
                    }
                    let dedup_key = trimmed.to_lowercase();
                    if !seen_names.insert(dedup_key) {
                        continue;
                    }

                    let req_sz = 256i32;
                    let icon = item
                        .cast::<IShellItemImageFactory>()
                        .ok()
                        .and_then(|factory| {
                            let hbmp: HBITMAP = factory
                                .GetImage(
                                    windows::Win32::Foundation::SIZE {
                                        cx: req_sz,
                                        cy: req_sz,
                                    },
                                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                                )
                                .ok()?;
                            let rgba = hbitmap_to_rgba(hbmp, req_sz as u32, req_sz as u32)
                                .map(|ic| normalize_icon_rgba(ic, icon_size as u32, squircle_mode));
                            let _ = DeleteObject(hbmp);
                            rgba
                        });

                    apps.push(InstalledApp {
                        name: trimmed,
                        launch_id,
                        icon,
                    });
                }
            }
            fetched = 0;
        }
    }

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// Spawns `enumerate_installed_apps` on a background thread so UI startup never blocks.
pub fn spawn_installed_apps_loader(
    icon_size: i32,
    squircle_mode: bool,
) -> mpsc::Receiver<Vec<InstalledApp>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("apps-folder-loader".into())
        .spawn(move || {
            let apps = enumerate_installed_apps(icon_size, squircle_mode);
            let _ = tx.send(apps);
        })
        .ok();
    rx
}

/// Launches any app discovered from `FOLDERID_AppsFolder` (both Win32 `.exe`/`.lnk` and UWP AUMIDs).
pub fn launch_installed_app(launch_id: &str) {
    let target = format!("shell:AppsFolder\\{launch_id}");
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = "explorer.exe\0".encode_utf16().collect();
    let params: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(params.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

unsafe fn read_shell_display_name(
    item: &IShellItem,
    sigdn: windows::Win32::UI::Shell::SIGDN,
) -> Option<String> {
    let pwstr = item.GetDisplayName(sigdn).ok()?;
    if pwstr.is_null() {
        return None;
    }
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const c_void));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_installed_apps_from_apps_folder() {
        let apps = enumerate_installed_apps(64, true);
        assert!(
            !apps.is_empty(),
            "Expected FOLDERID_AppsFolder to return at least 1 installed app on Windows"
        );
    }
}
