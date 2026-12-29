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
    FOLDERID_Downloads, FOLDERID_RecycleBinFolder, IShellItem, IShellItemImageFactory,
    SHCreateItemFromParsingName, SHGetKnownFolderItem, KF_FLAG_DEFAULT, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY,
};
use windows::core::Interface;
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
        let lower_path = path.to_lowercase();
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fallback_title);
        let display_name = pretty_app_name(stem, fallback_title);
        // Never let multiple UWP apps collide under `applicationframehost.exe`!
        let app_id = if lower_path.ends_with("applicationframehost.exe") {
            format!("uwp:{}", display_name.trim().to_lowercase())
        } else {
            lower_path
        };
        AppIdentity {
            app_id,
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

/// Extracts a crisp high-DPI (`256×256` source downsampled with Lanczos3) RGBA icon from an `.exe` path:
/// 1. For Microsoft Store / UWP packages (`WindowsApps`), parses `AppxManifest.xml` to load
///    the highest-resolution unplated PNG logo (`targetsize-256` / `scale-200`).
/// 2. Falls back to `IShellItemImageFactory` at `256×256` (`SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK`).
/// 3. Processes through either the **macOS Tahoe Superellipse Squircle Engine** (`squircle_mode = true`)
///    or **Windows Native Crisp** (`squircle_mode = false`).
pub fn extract_app_icon_rgba(exe_path: &str, size: i32, squircle_mode: bool) -> Option<RgbaIcon> {
    if exe_path.to_lowercase().contains("windowsapps") {
        if let Some(uwp_icon) = extract_uwp_manifest_icon_rgba(exe_path, size as u32, squircle_mode)
        {
            return Some(uwp_icon);
        }
    }

    let req_sz = 256i32;
    let wide: Vec<u16> = exe_path.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
        let hbmp: HBITMAP = factory
            .GetImage(
                SIZE {
                    cx: req_sz,
                    cy: req_sz,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;

        let icon = hbitmap_to_rgba(hbmp, req_sz as u32, req_sz as u32)
            .map(|ic| normalize_icon_rgba(ic, size as u32, squircle_mode));
        let _ = DeleteObject(hbmp);
        icon
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownFolderIcon {
    Downloads,
    RecycleBin,
}

/// Extracts the authentic 256×256 Windows Shell icon for `Downloads` or `Recycle Bin`,
/// styled cleanly through either `MacOsSquircle` or `WindowsNative`.
pub fn extract_known_folder_icon_rgba(
    kind: KnownFolderIcon,
    size: u32,
    squircle_mode: bool,
) -> Option<RgbaIcon> {
    let fid = match kind {
        KnownFolderIcon::Downloads => &FOLDERID_Downloads,
        KnownFolderIcon::RecycleBin => &FOLDERID_RecycleBinFolder,
    };
    let req_sz = 256i32;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let item: IShellItem = SHGetKnownFolderItem(fid, KF_FLAG_DEFAULT, None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hbmp: HBITMAP = factory
            .GetImage(
                SIZE {
                    cx: req_sz,
                    cy: req_sz,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .ok()?;
        let icon = hbitmap_to_rgba(hbmp, req_sz as u32, req_sz as u32)
            .map(|ic| normalize_icon_rgba(ic, size, squircle_mode));
        let _ = DeleteObject(hbmp);
        icon
    }
}

/// Returns the user-customizable macOS Icon Pack directory: `%APPDATA%\MacnuxPro\icons\`.
/// Users can drop any PNG/ICO/WEBP icon (e.g. `finder.png`, `chrome.png`, `terminal.png`,
/// `trash.png`, `downloads.png`) from macosicons.com and Macnux Pro loads it automatically!
pub fn custom_icons_dir() -> std::path::PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        std::path::PathBuf::from(appdata)
            .join("MacnuxPro")
            .join("icons")
    } else {
        std::path::PathBuf::from("icons")
    }
}

/// Checks `%APPDATA%\MacnuxPro\icons\` for a matching custom user icon override (`.png` / `.webp` / `.ico`).
pub fn load_custom_icon_override(keys: &[&str], size: u32, squircle_mode: bool) -> Option<RgbaIcon> {
    let dir = custom_icons_dir();
    if !dir.is_dir() {
        return None;
    }
    for raw_key in keys {
        let key: String = raw_key
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if key.is_empty() {
            continue;
        }
        for ext in ["png", "webp", "ico"] {
            let p = dir.join(format!("{key}.{ext}"));
            if p.is_file() {
                if let Ok(img) = image::open(&p) {
                    let rgba = img.to_rgba8();
                    // Custom macOS PNGs from macosicons.com are already shaped; only normalize gently
                    return Some(if squircle_mode {
                        let resized = image::imageops::resize(
                            &rgba,
                            size,
                            size,
                            image::imageops::FilterType::Lanczos3,
                        );
                        RgbaIcon {
                            width: size,
                            height: size,
                            rgba: resized.into_raw(),
                        }
                    } else {
                        let raw = RgbaIcon {
                            width: rgba.width(),
                            height: rgba.height(),
                            rgba: rgba.into_raw(),
                        };
                        normalize_icon_rgba(raw, size, false)
                    });
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacUtilityIcon {
    MissionControl,
    Launchpad,
    Settings,
    Finder,
    Terminal,
    ActivityMonitor,
    Notes,
    Music,
    Calculator,
    Downloads,
    Trash,
}

/// Resolves a built-in macOS Tahoe system icon for well-known Windows built-in apps
/// (`Explorer -> Finder`, `Terminal/PowerShell/CMD -> macOS Terminal`, `Task Manager -> Activity Monitor`,
/// `Sticky Notes/Notepad -> macOS Notes`, `Media Player -> macOS Music`, `Calculator -> macOS Calculator`,
/// `Settings -> System Settings`) when running in `MacOsSquircle` mode.
pub fn resolve_macos_system_icon_for_app(
    app_id: &str,
    app_name: &str,
    size: u32,
) -> Option<RgbaIcon> {
    let id = app_id.to_lowercase();
    let name = app_name.trim().to_lowercase();
    let stem = Path::new(&id)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    // 1. Always check user's Custom Icon Pack folder first (`%APPDATA%\MacnuxPro\icons\`)
    if let Some(custom) = load_custom_icon_override(&[&name, stem], size, true) {
        return Some(custom);
    }

    // 2. Built-in macOS Tahoe System App Icon mappings
    let kind = if stem == "explorer" || name == "finder" || name == "file explorer" {
        MacUtilityIcon::Finder
    } else if matches!(stem, "windowsterminal" | "pwsh" | "powershell" | "cmd")
        || name == "terminal"
        || name == "windows terminal"
    {
        MacUtilityIcon::Terminal
    } else if stem == "taskmgr" || name == "activity monitor" || name == "task manager" {
        MacUtilityIcon::ActivityMonitor
    } else if id.contains("microsoft.notes")
        || stem == "notepad"
        || name == "sticky notes"
        || name == "notes"
        || name == "notepad"
    {
        MacUtilityIcon::Notes
    } else if id.contains("microsoft.media.player")
        || id.contains("zune")
        || name == "media player"
        || name == "music"
    {
        MacUtilityIcon::Music
    } else if stem == "calculator"
        || id.contains("windowscalculator")
        || name == "calculator"
    {
        MacUtilityIcon::Calculator
    } else if stem == "systemsettings" || name == "settings" {
        MacUtilityIcon::Settings
    } else {
        return None;
    };

    Some(render_macos_utility_icon(kind, size))
}

/// Helper to draw an anti-aliased line segment with round caps onto `canvas`.
fn draw_aa_segment(
    canvas: &mut image::RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    rgba: [u8; 4],
) {
    let half_t = thickness * 0.5;
    let min_x = (x0.min(x1) - half_t - 2.0).max(0.0) as u32;
    let max_x = ((x0.max(x1) + half_t + 2.0).ceil() as u32).min(canvas.width());
    let min_y = (y0.min(y1) - half_t - 2.0).max(0.0) as u32;
    let max_y = ((y0.max(y1) + half_t + 2.0).ceil() as u32).min(canvas.height());
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len2 = (vx * vx + vy * vy).max(1e-5);

    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let t = (((px - x0) * vx + (py - y0) * vy) / len2).clamp(0.0, 1.0);
            let cx = x0 + vx * t;
            let cy = y0 + vy * t;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - half_t;
            if d < 1.0 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                let a = (rgba[3] as f32 * cov).round() as u8;
                blend_pixel(canvas, x, y, [rgba[0], rgba[1], rgba[2], a]);
            }
        }
    }
}

/// Helper to draw an anti-aliased filled circle onto `canvas`.
fn draw_aa_circle(
    canvas: &mut image::RgbaImage,
    cx: f32,
    cy: f32,
    r: f32,
    rgba: [u8; 4],
) {
    let min_x = (cx - r - 2.0).max(0.0) as u32;
    let max_x = ((cx + r + 2.0).ceil() as u32).min(canvas.width());
    let min_y = (cy - r - 2.0).max(0.0) as u32;
    let max_y = ((cy + r + 2.0).ceil() as u32).min(canvas.height());
    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - r;
            if d < 1.0 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                let a = (rgba[3] as f32 * cov).round() as u8;
                blend_pixel(canvas, x, y, [rgba[0], rgba[1], rgba[2], a]);
            }
        }
    }
}

/// Pre-bakes a crisp `size × size` supersampled (`2×` Lanczos3) Apple macOS Tahoe Squircle
/// icon for built-in shell utilities & core system apps — cached once as GPU textures!
pub fn render_macos_utility_icon(kind: MacUtilityIcon, size: u32) -> RgbaIcon {
    let hi = (size * 2).max(192);
    let mut canvas = image::RgbaImage::new(hi, hi);
    let s = hi as f32;

    match kind {
        MacUtilityIcon::MissionControl => {
            draw_squircle_plate(
                &mut canvas,
                [56, 174, 255],
                [0, 82, 204],
                true,
            );
            // Soft shadows + 3 layered crisp Exposé windows
            draw_rounded_card(&mut canvas, s * 0.17, s * 0.25, s * 0.31, s * 0.21, s * 0.045, [0, 20, 60, 58]);
            draw_rounded_card(&mut canvas, s * 0.17, s * 0.23, s * 0.31, s * 0.21, s * 0.045, [255, 255, 255, 242]);

            draw_rounded_card(&mut canvas, s * 0.53, s * 0.25, s * 0.30, s * 0.21, s * 0.045, [0, 20, 60, 52]);
            draw_rounded_card(&mut canvas, s * 0.53, s * 0.23, s * 0.30, s * 0.21, s * 0.045, [232, 244, 255, 218]);

            draw_rounded_card(&mut canvas, s * 0.24, s * 0.53, s * 0.52, s * 0.26, s * 0.052, [0, 18, 56, 72]);
            draw_rounded_card(&mut canvas, s * 0.24, s * 0.50, s * 0.52, s * 0.26, s * 0.052, [255, 255, 255, 250]);
            draw_rounded_card(&mut canvas, s * 0.24, s * 0.50, s * 0.52, s * 0.068, s * 0.04, [206, 228, 255, 175]);
        }
        MacUtilityIcon::Launchpad => {
            draw_squircle_plate(&mut canvas, [68, 74, 90], [28, 32, 42], true);
            let palette: [[u8; 3]; 9] = [
                [255, 69, 58],   // Apple Red
                [255, 159, 10],  // Apple Orange
                [255, 214, 10],  // Apple Yellow
                [48, 209, 88],   // Apple Green
                [100, 210, 255], // Apple Cyan
                [10, 132, 255],  // Apple Blue
                [191, 90, 242],  // Apple Purple
                [255, 55, 95],   // Apple Pink
                [235, 238, 245], // Apple Silver
            ];
            let tile = s * 0.168;
            let gap = s * 0.064;
            let grid = tile * 3.0 + gap * 2.0;
            let ox = (s - grid) * 0.5;
            let oy = (s - grid) * 0.5 - s * 0.01;
            for r in 0..3 {
                for c in 0..3 {
                    let x = ox + c as f32 * (tile + gap);
                    let y = oy + r as f32 * (tile + gap);
                    let col = palette[r * 3 + c];
                    draw_rounded_card(&mut canvas, x, y + s * 0.014, tile, tile, tile * 0.28, [0, 0, 0, 68]);
                    draw_rounded_card(&mut canvas, x, y, tile, tile, tile * 0.28, [col[0], col[1], col[2], 255]);
                }
            }
        }
        MacUtilityIcon::Settings => {
            draw_squircle_plate(&mut canvas, [142, 146, 156], [62, 66, 74], true);
            let cx = s * 0.5;
            let cy = s * 0.49;
            for y in 0..hi {
                for x in 0..hi {
                    let dx = x as f32 + 0.5 - cx;
                    let dy = y as f32 + 0.5 - cy;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let angle = dy.atan2(dx);
                    // Smooth 8-tooth precision gear contour
                    let tooth_wave = ((angle * 8.0).cos() * 0.5 + 0.5).powf(0.55);
                    let outer_r = s * (0.245 + 0.072 * tooth_wave);
                    let inner_r = s * 0.115;
                    let ring_r = s * 0.175;
                    if dist <= outer_r + 1.0 && dist >= inner_r - 1.0 {
                        let cov_out = (outer_r + 0.75 - dist).clamp(0.0, 1.0);
                        let cov_in = (dist - (inner_r - 0.75)).clamp(0.0, 1.0);
                        let cov = (cov_out * cov_in).clamp(0.0, 1.0);
                        if cov > 0.01 {
                            let shade = ((1.0 - (dy / outer_r) * 0.25).clamp(0.75, 1.05))
                                * if (dist - ring_r).abs() < s * 0.022 {
                                    0.86
                                } else {
                                    1.0
                                };
                            let v = (232.0 * shade).clamp(0.0, 255.0) as u8;
                            blend_pixel(&mut canvas, x, y, [v, v, (v as u16 + 4).min(255) as u8, (cov * 250.0) as u8]);
                        }
                    }
                }
            }
        }
        MacUtilityIcon::Finder => {
            // Iconic macOS Finder: two-tone blue smiling face Squircle
            draw_squircle_plate(&mut canvas, [58, 178, 255], [14, 108, 232], true);
            let cx = s * 0.5;
            let cy = s * 0.485;
            let half = s * 0.435;
            // Right-half porcelain white face split along a gentle S-curve
            for y in 0..hi {
                let fy = y as f32 + 0.5;
                let ny = (fy - cy) / half;
                let split_x = cx + s * (0.025 * (ny * 2.2).sin() - 0.015 * ny);
                let grad_t = ((fy - (cy - half)) / (half * 2.0)).clamp(0.0, 1.0);
                for x in 0..hi {
                    let fx = x as f32 + 0.5;
                    let d = superellipse_sdf(fx, fy, cx, cy, half);
                    if d < 0.8 && fx > split_x {
                        let cov_edge = (0.75 - d).clamp(0.0, 1.0);
                        let cov_split = (fx - split_x).clamp(0.0, 1.0);
                        let v = (248.0 - 16.0 * grad_t) as u8;
                        blend_pixel(
                            &mut canvas,
                            x,
                            y,
                            [
                                v,
                                (v as u16 + 2).min(255) as u8,
                                255,
                                (cov_edge * cov_split * 255.0) as u8,
                            ],
                        );
                    }
                }
            }
            // Eyes
            draw_aa_segment(
                &mut canvas,
                s * 0.31,
                s * 0.34,
                s * 0.31,
                s * 0.44,
                s * 0.048,
                [18, 42, 86, 245],
            );
            draw_aa_segment(
                &mut canvas,
                s * 0.69,
                s * 0.34,
                s * 0.69,
                s * 0.44,
                s * 0.048,
                [18, 42, 86, 245],
            );
            // Nose contour
            draw_aa_segment(
                &mut canvas,
                s * 0.51,
                s * 0.25,
                s * 0.46,
                s * 0.54,
                s * 0.028,
                [16, 48, 108, 170],
            );
            draw_aa_segment(
                &mut canvas,
                s * 0.46,
                s * 0.54,
                s * 0.53,
                s * 0.54,
                s * 0.028,
                [16, 48, 108, 170],
            );
            // Iconic curved smile
            for i in 0..24 {
                let t0 = i as f32 / 24.0;
                let t1 = (i + 1) as f32 / 24.0;
                let a0 = 0.22 * std::f32::consts::PI + t0 * 0.56 * std::f32::consts::PI;
                let a1 = 0.22 * std::f32::consts::PI + t1 * 0.56 * std::f32::consts::PI;
                let r = s * 0.26;
                let sx0 = cx - a0.cos() * r;
                let sy0 = s * 0.45 + a0.sin() * r;
                let sx1 = cx - a1.cos() * r;
                let sy1 = s * 0.45 + a1.sin() * r;
                draw_aa_segment(&mut canvas, sx0, sy0, sx1, sy1, s * 0.046, [18, 42, 86, 245]);
            }
        }
        MacUtilityIcon::Terminal => {
            // Iconic macOS Terminal: metallic silver bezel + obsidian black console + crisp `>_`
            draw_squircle_plate(&mut canvas, [216, 220, 228], [136, 142, 152], true);
            draw_rounded_card(&mut canvas, s * 0.13, s * 0.125, s * 0.74, s * 0.72, s * 0.13, [22, 24, 30, 255]);
            // Prompt chevron `>`
            draw_aa_segment(&mut canvas, s * 0.24, s * 0.30, s * 0.41, s * 0.43, s * 0.064, [242, 246, 255, 250]);
            draw_aa_segment(&mut canvas, s * 0.41, s * 0.43, s * 0.24, s * 0.56, s * 0.064, [242, 246, 255, 250]);
            // Underscore cursor `_`
            draw_aa_segment(&mut canvas, s * 0.48, s * 0.57, s * 0.71, s * 0.57, s * 0.062, [242, 246, 255, 240]);
        }
        MacUtilityIcon::ActivityMonitor => {
            // Iconic macOS Activity Monitor: graphite Squircle + glowing green ECG heartbeat
            draw_squircle_plate(&mut canvas, [62, 68, 78], [26, 30, 38], true);
            // Subtle oscilloscope grid
            for i in 1..4 {
                let p = s * (0.16 + i as f32 * 0.165);
                draw_aa_segment(&mut canvas, s * 0.14, p, s * 0.86, p, s * 0.008, [255, 255, 255, 26]);
                draw_aa_segment(&mut canvas, p, s * 0.14, p, s * 0.84, s * 0.008, [255, 255, 255, 26]);
            }
            let pts: [(f32, f32); 8] = [
                (0.14, 0.52),
                (0.32, 0.52),
                (0.40, 0.42),
                (0.46, 0.68),
                (0.54, 0.24),
                (0.62, 0.62),
                (0.69, 0.52),
                (0.86, 0.52),
            ];
            for w in pts.windows(2) {
                draw_aa_segment(
                    &mut canvas,
                    s * w[0].0,
                    s * w[0].1,
                    s * w[1].0,
                    s * w[1].1,
                    s * 0.078,
                    [48, 209, 88, 72],
                );
                draw_aa_segment(
                    &mut canvas,
                    s * w[0].0,
                    s * w[0].1,
                    s * w[1].0,
                    s * w[1].1,
                    s * 0.044,
                    [72, 245, 118, 255],
                );
            }
        }
        MacUtilityIcon::Notes => {
            // Iconic macOS Notes: golden amber header + cream ruled paper
            draw_squircle_plate(&mut canvas, [252, 250, 244], [234, 230, 220], true);
            let cx = s * 0.5;
            let cy = s * 0.485;
            let half = s * 0.435;
            let header_bot = s * 0.30;
            for y in 0..hi {
                let fy = y as f32 + 0.5;
                if fy > header_bot {
                    break;
                }
                let t = ((fy - (cy - half)) / (header_bot - (cy - half))).clamp(0.0, 1.0);
                let g = (212.0 - 34.0 * t) as u8;
                for x in 0..hi {
                    let fx = x as f32 + 0.5;
                    let d = superellipse_sdf(fx, fy, cx, cy, half);
                    if d < 0.8 {
                        let cov = (0.75 - d).clamp(0.0, 1.0);
                        blend_pixel(&mut canvas, x, y, [255, g, 16, (cov * 255.0) as u8]);
                    }
                }
            }
            // Ruled notebook lines
            for i in 0..4 {
                let ly = s * (0.42 + i as f32 * 0.125);
                draw_aa_segment(&mut canvas, s * 0.15, ly, s * 0.85, ly, s * 0.015, [196, 190, 178, 170]);
            }
        }
        MacUtilityIcon::Music => {
            // Iconic macOS Apple Music: vibrant coral-red gradient Squircle + white beamed note
            draw_squircle_plate(&mut canvas, [255, 92, 118], [248, 36, 72], true);
            // Twin note heads
            draw_aa_circle(&mut canvas, s * 0.35, s * 0.67, s * 0.088, [255, 255, 255, 250]);
            draw_aa_circle(&mut canvas, s * 0.65, s * 0.61, s * 0.088, [255, 255, 255, 250]);
            // Stems
            draw_aa_segment(&mut canvas, s * 0.415, s * 0.65, s * 0.415, s * 0.31, s * 0.056, [255, 255, 255, 250]);
            draw_aa_segment(&mut canvas, s * 0.715, s * 0.59, s * 0.715, s * 0.25, s * 0.056, [255, 255, 255, 250]);
            // Slanted top beam
            draw_aa_segment(&mut canvas, s * 0.415, s * 0.31, s * 0.715, s * 0.25, s * 0.095, [255, 255, 255, 252]);
        }
        MacUtilityIcon::Calculator => {
            // Iconic macOS Calculator: dark charcoal Squircle + display + grey/orange keys
            draw_squircle_plate(&mut canvas, [74, 78, 86], [36, 38, 44], true);
            draw_rounded_card(&mut canvas, s * 0.16, s * 0.16, s * 0.68, s * 0.20, s * 0.05, [24, 26, 32, 235]);
            let cols = [0.22, 0.41, 0.60, 0.77];
            let rows = [0.46, 0.62, 0.78];
            for (ri, &ry) in rows.iter().enumerate() {
                for (ci, &cx_f) in cols.iter().enumerate() {
                    let color = if ci == 3 {
                        [255, 159, 10, 255]
                    } else if ri == 0 {
                        [150, 154, 164, 235]
                    } else {
                        [102, 106, 116, 235]
                    };
                    draw_aa_circle(&mut canvas, s * cx_f, s * ry, s * 0.068, color);
                }
            }
        }
        MacUtilityIcon::Downloads => {
            // Iconic macOS Aqua Blue Folder + embossed circular down-arrow
            draw_rounded_card(&mut canvas, s * 0.09, s * 0.19, s * 0.38, s * 0.20, s * 0.06, [34, 140, 236, 255]);
            draw_rounded_card(&mut canvas, s * 0.09, s * 0.24, s * 0.82, s * 0.58, s * 0.09, [34, 140, 236, 255]);
            // Soft bottom shadow
            draw_rounded_card(&mut canvas, s * 0.10, s * 0.34, s * 0.80, s * 0.54, s * 0.095, [0, 0, 0, 74]);
            // Front gradient Aqua body
            let fy0 = s * 0.30;
            let fh = s * 0.54;
            let fx0 = s * 0.09;
            let fw = s * 0.82;
            let r = s * 0.095;
            for y in (fy0 as u32)..((fy0 + fh) as u32).min(hi) {
                let fy = y as f32 + 0.5;
                let t = ((fy - fy0) / fh).clamp(0.0, 1.0);
                let rr = (122.0 - 98.0 * t) as u8;
                let gg = (214.0 - 84.0 * t) as u8;
                let bb = (255.0 - 20.0 * t) as u8;
                let dy = if fy < fy0 + r {
                    (fy0 + r) - fy
                } else if fy > fy0 + fh - r {
                    fy - (fy0 + fh - r)
                } else {
                    0.0
                };
                for x in (fx0 as u32)..((fx0 + fw) as u32).min(hi) {
                    let fx = x as f32 + 0.5;
                    let dx = if fx < fx0 + r {
                        (fx0 + r) - fx
                    } else if fx > fx0 + fw - r {
                        fx - (fx0 + fw - r)
                    } else {
                        0.0
                    };
                    let dist = (dx * dx + dy * dy).sqrt() - r;
                    if dist < 1.0 {
                        let cov = (0.75 - dist).clamp(0.0, 1.0);
                        let highlight = if fy < fy0 + s * 0.025 { 36.0 } else { 0.0 };
                        blend_pixel(
                            &mut canvas,
                            x,
                            y,
                            [
                                (rr as f32 + highlight).min(255.0) as u8,
                                (gg as f32 + highlight).min(255.0) as u8,
                                bb,
                                (cov * 255.0) as u8,
                            ],
                        );
                    }
                }
            }
            // Embossed macOS Downloads circular arrow
            let acx = s * 0.50;
            let acy = fy0 + fh * 0.52;
            draw_aa_circle(&mut canvas, acx, acy, s * 0.165, [12, 92, 186, 86]);
            draw_aa_segment(&mut canvas, acx, acy - s * 0.085, acx, acy + s * 0.075, s * 0.048, [242, 250, 255, 245]);
            draw_aa_segment(&mut canvas, acx - s * 0.068, acy + s * 0.015, acx, acy + s * 0.082, s * 0.048, [242, 250, 255, 245]);
            draw_aa_segment(&mut canvas, acx + s * 0.068, acy + s * 0.015, acx, acy + s * 0.082, s * 0.048, [242, 250, 255, 245]);
        }
        MacUtilityIcon::Trash => {
            // Iconic macOS Silver Frosted Mesh Trash Can
            let top_y = s * 0.17;
            let bot_y = s * 0.87;
            for y in (top_y as u32)..(bot_y as u32).min(hi) {
                let fy = y as f32 + 0.5;
                let t = ((fy - top_y) / (bot_y - top_y)).clamp(0.0, 1.0);
                let left = s * (0.17 + 0.08 * t);
                let right = s * (0.83 - 0.08 * t);
                let w = (right - left).max(1.0);
                for x in (left as u32).saturating_sub(2)..((right as u32) + 2).min(hi) {
                    let fx = x as f32 + 0.5;
                    if fx >= left && fx <= right {
                        let u = (fx - left) / w;
                        // Metallic cylindrical shading
                        let shine = (1.0 - (u - 0.36).abs() * 1.45).clamp(0.0, 1.0);
                        let base = 152.0 + 96.0 * shine - 22.0 * t;
                        let v = base.clamp(0.0, 255.0) as u8;
                        blend_pixel(&mut canvas, x, y, [v, (v as u16 + 4).min(255) as u8, (v as u16 + 12).min(255) as u8, 242]);
                    }
                }
            }
            // Subtle vertical mesh ribs
            for i in 1..=4 {
                let frac = i as f32 / 5.0;
                let xt = s * (0.17 + 0.66 * frac);
                let xb = s * (0.25 + 0.50 * frac);
                draw_aa_segment(&mut canvas, xt, top_y + s * 0.08, xb, bot_y - s * 0.06, s * 0.022, [68, 76, 90, 96]);
            }
            // Bright metallic oval rim & dark inner mouth
            draw_rounded_card(&mut canvas, s * 0.14, s * 0.12, s * 0.72, s * 0.11, s * 0.055, [238, 242, 248, 255]);
            draw_rounded_card(&mut canvas, s * 0.19, s * 0.145, s * 0.62, s * 0.055, s * 0.028, [74, 82, 96, 150]);
        }
    }

    let resized = image::imageops::resize(&canvas, size, size, image::imageops::FilterType::Lanczos3);
    RgbaIcon {
        width: size,
        height: size,
        rgba: resized.into_raw(),
    }
}

/// Evaluates Apple continuous-curvature Superellipse signed distance (`<= 0` inside, `> 0` outside)
/// using exponent `n = 4.5` (`|x/a|^4.5 + |y/b|^4.5 = 1`).
#[inline]
fn superellipse_sdf(px: f32, py: f32, cx: f32, cy: f32, half: f32) -> f32 {
    let nx = ((px - cx).abs() / half).max(1e-6);
    let ny = ((py - cy).abs() / half).max(1e-6);
    let n = 4.5_f32;
    let val = (nx.powf(n) + ny.powf(n)).powf(1.0 / n);
    (val - 1.0) * half
}

#[inline]
fn blend_pixel(img: &mut image::RgbaImage, x: u32, y: u32, src: [u8; 4]) {
    if x >= img.width() || y >= img.height() || src[3] == 0 {
        return;
    }
    let dst = img.get_pixel(x, y).0;
    let sa = src[3] as f32 / 255.0;
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-4 {
        return;
    }
    let blend_c = |sc: u8, dc: u8| -> u8 {
        ((sc as f32 * sa + dc as f32 * da * (1.0 - sa)) / out_a)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    img.put_pixel(
        x,
        y,
        image::Rgba([
            blend_c(src[0], dst[0]),
            blend_c(src[1], dst[1]),
            blend_c(src[2], dst[2]),
            (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
        ]),
    );
}

fn draw_squircle_plate(
    canvas: &mut image::RgbaImage,
    top_rgb: [u8; 3],
    bot_rgb: [u8; 3],
    with_shadow: bool,
) {
    let w = canvas.width();
    let h = canvas.height();
    let s = w.min(h) as f32;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.485;
    let half = s * 0.435;

    for y in 0..h {
        let fy = y as f32 + 0.5;
        let grad_t = ((fy - (cy - half)) / (half * 2.0)).clamp(0.0, 1.0);
        let r_base = top_rgb[0] as f32 + (bot_rgb[0] as f32 - top_rgb[0] as f32) * grad_t;
        let g_base = top_rgb[1] as f32 + (bot_rgb[1] as f32 - top_rgb[1] as f32) * grad_t;
        let b_base = top_rgb[2] as f32 + (bot_rgb[2] as f32 - top_rgb[2] as f32) * grad_t;

        for x in 0..w {
            let fx = x as f32 + 0.5;
            if with_shadow {
                let d_sh = superellipse_sdf(fx, fy, cx, cy + s * 0.032, half * 0.99);
                if d_sh < s * 0.055 {
                    let sh_cov = (1.0 - (d_sh / (s * 0.055)).clamp(0.0, 1.0)).powi(2);
                    let sh_a = (sh_cov * 96.0).round() as u8;
                    blend_pixel(canvas, x, y, [0, 0, 0, sh_a]);
                }
            }
            let d = superellipse_sdf(fx, fy, cx, cy, half);
            if d < 1.2 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                // Specular hairline rim highlight at top edge of the squircle
                let rim = if d > -s * 0.016 && d < 0.6 {
                    let top_weight = (1.0 - grad_t * 1.15).clamp(0.18, 1.0);
                    0.26 * top_weight
                } else {
                    0.0
                };
                let rr = (r_base + 255.0 * rim).clamp(0.0, 255.0) as u8;
                let gg = (g_base + 255.0 * rim).clamp(0.0, 255.0) as u8;
                let bb = (b_base + 255.0 * rim).clamp(0.0, 255.0) as u8;
                blend_pixel(canvas, x, y, [rr, gg, bb, (cov * 255.0).round() as u8]);
            }
        }
    }
}

fn draw_rounded_card(
    canvas: &mut image::RgbaImage,
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    r: f32,
    rgba: [u8; 4],
) {
    let min_x = (x0 - 2.0).max(0.0) as u32;
    let min_y = (y0 - 2.0).max(0.0) as u32;
    let max_x = ((x0 + w + 2.0).ceil() as u32).min(canvas.width());
    let max_y = ((y0 + h + 2.0).ceil() as u32).min(canvas.height());
    let r = r.min(w * 0.5).min(h * 0.5);
    for y in min_y..max_y {
        let fy = y as f32 + 0.5;
        let dy = if fy < y0 + r {
            (y0 + r) - fy
        } else if fy > y0 + h - r {
            fy - (y0 + h - r)
        } else {
            0.0
        };
        for x in min_x..max_x {
            let fx = x as f32 + 0.5;
            let dx = if fx < x0 + r {
                (x0 + r) - fx
            } else if fx > x0 + w - r {
                fx - (x0 + w - r)
            } else {
                0.0
            };
            let dist = (dx * dx + dy * dy).sqrt() - r;
            if dist < 1.0 {
                let cov = (0.65 - dist).clamp(0.0, 1.0);
                let a = (rgba[3] as f32 * cov).round() as u8;
                blend_pixel(canvas, x, y, [rgba[0], rgba[1], rgba[2], a]);
            }
        }
    }
}

/// Unified High-DPI Icon Normalization Engine:
/// - `squircle_mode = true` (**macOS Tahoe Squircle**):
///   1. Full-bleed square icons are masked directly into a continuous Apple Superellipse (`n = 4.5`)
///      with specular top rim and soft ambient drop shadow.
///   2. Free-form transparent icons (Chrome, Terminal, Sticky Notes, Explorer, etc.) are centered
///      crisply (`66%` optical box) on an adaptive Apple Squircle Glass Tile (porcelain white for
///      dark glyphs, deep accent-tinted obsidian glass for bright/colorful glyphs).
/// - `squircle_mode = false` (**Windows Native Crisp 256px**):
///   Cleanly trims excessive transparent padding without destructive flood-fill or excessive upscale,
///   preserving 100% authentic Windows icon geometry at crisp Lanczos3 fidelity.
pub fn normalize_icon_rgba(icon: RgbaIcon, target_size: u32, squircle_mode: bool) -> RgbaIcon {
    let w = icon.width;
    let h = icon.height;
    if w < 16 || h < 16 || icon.rgba.len() < (w * h * 4) as usize {
        return icon;
    }

    let dst_sz = target_size.max(32);

    // Compute tight non-transparent bounding box & luminance / accent stats
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut luma_sum = 0.0_f64;
    let mut r_sum = 0.0_f64;
    let mut g_sum = 0.0_f64;
    let mut b_sum = 0.0_f64;
    let mut opaque_count = 0u64;

    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let a = icon.rgba[i + 3];
            if a > 20 {
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
                if a > 120 {
                    let r = icon.rgba[i] as f64;
                    let g = icon.rgba[i + 1] as f64;
                    let b = icon.rgba[i + 2] as f64;
                    luma_sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    r_sum += r;
                    g_sum += g;
                    b_sum += b;
                    opaque_count += 1;
                }
            }
        }
    }

    if min_x >= max_x || min_y >= max_y || opaque_count == 0 {
        return icon;
    }

    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let Some(src_img) = image::RgbaImage::from_raw(w, h, icon.rgba) else {
        return RgbaIcon {
            width: dst_sz,
            height: dst_sz,
            rgba: vec![0; (dst_sz * dst_sz * 4) as usize],
        };
    };
    let cropped = image::imageops::crop_imm(&src_img, min_x, min_y, bw, bh).to_image();

    if !squircle_mode {
        // Pure Windows Native 256px Crisp mode (gentle trim, capped upscale to prevent blur)
        let inner_max = (dst_sz as f32 * 0.88).round().max(16.0);
        let scale = (inner_max / bw.max(bh) as f32).min(1.45);
        let new_w = ((bw as f32 * scale).round() as u32).clamp(1, dst_sz);
        let new_h = ((bh as f32 * scale).round() as u32).clamp(1, dst_sz);
        let resized =
            image::imageops::resize(&cropped, new_w, new_h, image::imageops::FilterType::Lanczos3);
        let mut canvas = image::RgbaImage::new(dst_sz, dst_sz);
        image::imageops::overlay(
            &mut canvas,
            &resized,
            ((dst_sz - new_w) / 2) as i64,
            ((dst_sz - new_h) / 2) as i64,
        );
        return RgbaIcon {
            width: dst_sz,
            height: dst_sz,
            rgba: canvas.into_raw(),
        };
    }

    // macOS Tahoe Continuous Superellipse Squircle Mode
    let hi = (dst_sz * 2).max(192);
    let corner_opaque = |x: u32, y: u32| cropped.get_pixel(x, y).0[3] >= 220;
    let is_full_square = bw >= 24
        && bh >= 24
        && (bw as f32 / bh as f32 - 1.0).abs() <= 0.14
        && corner_opaque(1, 1)
        && corner_opaque(bw - 2, 1)
        && corner_opaque(1, bh - 2)
        && corner_opaque(bw - 2, bh - 2);

    let mut canvas = image::RgbaImage::new(hi, hi);
    let cx = hi as f32 * 0.5;
    let cy = hi as f32 * 0.485;
    let half = hi as f32 * 0.435;

    if is_full_square {
        // Full-bleed square app icon -> direct Superellipse n=4.5 mask + ambient drop shadow + glass rim
        let sq_px = (half * 2.0).round() as u32;
        let scaled =
            image::imageops::resize(&cropped, sq_px, sq_px, image::imageops::FilterType::Lanczos3);
        let ox = (cx - half).round() as i32;
        let oy = (cy - half).round() as i32;

        for y in 0..hi {
            let fy = y as f32 + 0.5;
            let grad_t = ((fy - (cy - half)) / (half * 2.0)).clamp(0.0, 1.0);
            for x in 0..hi {
                let fx = x as f32 + 0.5;
                let d_sh = superellipse_sdf(fx, fy, cx, cy + hi as f32 * 0.032, half * 0.99);
                if d_sh < hi as f32 * 0.055 {
                    let sh_cov = (1.0 - (d_sh / (hi as f32 * 0.055)).clamp(0.0, 1.0)).powi(2);
                    blend_pixel(&mut canvas, x, y, [0, 0, 0, (sh_cov * 96.0).round() as u8]);
                }
                let d = superellipse_sdf(fx, fy, cx, cy, half);
                if d < 1.2 {
                    let cov = (0.75 - d).clamp(0.0, 1.0);
                    let sx = (x as i32 - ox).clamp(0, sq_px as i32 - 1) as u32;
                    let sy = (y as i32 - oy).clamp(0, sq_px as i32 - 1) as u32;
                    let mut px = scaled.get_pixel(sx, sy).0;
                    let rim = if d > -(hi as f32 * 0.015) && d < 0.6 {
                        0.24 * (1.0 - grad_t * 1.1).clamp(0.15, 1.0)
                    } else {
                        0.0
                    };
                    px[0] = (px[0] as f32 + 255.0 * rim).clamp(0.0, 255.0) as u8;
                    px[1] = (px[1] as f32 + 255.0 * rim).clamp(0.0, 255.0) as u8;
                    px[2] = (px[2] as f32 + 255.0 * rim).clamp(0.0, 255.0) as u8;
                    px[3] = (px[3] as f32 * cov).round() as u8;
                    blend_pixel(&mut canvas, x, y, px);
                }
            }
        }
    } else {
        // Free-form transparent icon -> adaptive macOS Tahoe Squircle App Tile
        let avg_luma = (luma_sum / opaque_count as f64) as f32;
        let avg_r = (r_sum / opaque_count as f64) as f32;
        let avg_g = (g_sum / opaque_count as f64) as f32;
        let avg_b = (b_sum / opaque_count as f64) as f32;

        let (top_rgb, bot_rgb) = if avg_luma < 92.0 {
            // Dark glyph -> Apple Porcelain White Squircle
            ([246, 248, 252], [218, 224, 234])
        } else {
            // Colorful/bright glyph -> Apple Obsidian Dark-Glass Squircle with subtle 16% app tint
            let mix = |base: f32, acc: f32| -> u8 {
                (base * 0.84 + acc * 0.16).round().clamp(0.0, 255.0) as u8
            };
            (
                [mix(48.0, avg_r), mix(52.0, avg_g), mix(64.0, avg_b)],
                [mix(26.0, avg_r), mix(29.0, avg_g), mix(38.0, avg_b)],
            )
        };

        draw_squircle_plate(&mut canvas, top_rgb, bot_rgb, true);

        let glyph_max = (hi as f32 * 0.60).round().max(24.0);
        let scale = (glyph_max / bw.max(bh) as f32).min(2.2);
        let nw = ((bw as f32 * scale).round() as u32).clamp(1, hi);
        let nh = ((bh as f32 * scale).round() as u32).clamp(1, hi);
        let glyph_img =
            image::imageops::resize(&cropped, nw, nh, image::imageops::FilterType::Lanczos3);
        let gx = ((hi - nw) / 2) as i64;
        let gy = ((cy - nh as f32 * 0.5).round() as i64).max(0);
        image::imageops::overlay(&mut canvas, &glyph_img, gx, gy);
    }

    let final_img =
        image::imageops::resize(&canvas, dst_sz, dst_sz, image::imageops::FilterType::Lanczos3);
    RgbaIcon {
        width: dst_sz,
        height: dst_sz,
        rgba: final_img.into_raw(),
    }
}

/// Resolves the crisp PNG icon for a Microsoft Store / UWP package from its `AppxManifest.xml`.
fn extract_uwp_manifest_icon_rgba(exe_path: &str, size: u32, squircle_mode: bool) -> Option<RgbaIcon> {
    let mut dir = Path::new(exe_path).parent()?;
    // Walk up at most 2 levels (some UWP apps keep their exe inside a subfolder like `app/`)
    let manifest_path = (0..3).find_map(|_| {
        let candidate = dir.join("AppxManifest.xml");
        if candidate.exists() {
            Some(candidate)
        } else {
            dir = dir.parent()?;
            None
        }
    })?;
    let pkg_root = manifest_path.parent()?;
    let xml = std::fs::read_to_string(&manifest_path).ok()?;

    // Look for Square44x44Logo first (taskbar icon), then Square150x150Logo, then Logo
    let rel_asset = extract_xml_attr(&xml, "Square44x44Logo")
        .or_else(|| extract_xml_attr(&xml, "Square150x150Logo"))
        .or_else(|| extract_xml_tag_text(&xml, "Logo"))?;

    let asset_path = pkg_root.join(rel_asset.replace('/', "\\"));
    let resolved_png = resolve_scaled_uwp_asset(&asset_path)?;

    let img = image::open(&resolved_png).ok()?.to_rgba8();
    Some(normalize_icon_rgba(
        RgbaIcon {
            width: img.width(),
            height: img.height(),
            rgba: img.into_raw(),
        },
        size,
        squircle_mode,
    ))
}

/// Resolves the `PackageFamilyName!AppId` (AUMID) for any Microsoft Store / UWP `.exe`
/// inside `C:\Program Files\WindowsApps\<PackageFullName>\...` by reading its `AppxManifest.xml`.
/// Windows 10/11 requires UWP apps to be launched via `explorer.exe shell:AppsFolder\<AUMID>`.
pub fn resolve_uwp_aumid_from_exe(exe_path: &str) -> Option<String> {
    let mut dir = Path::new(exe_path).parent()?;
    let manifest_path = (0..3).find_map(|_| {
        let candidate = dir.join("AppxManifest.xml");
        if candidate.exists() {
            Some(candidate)
        } else {
            dir = dir.parent()?;
            None
        }
    })?;
    let pkg_root = manifest_path.parent()?;
    let folder_name = pkg_root.file_name()?.to_str()?;
    // PackageFullName format: `<Name>_<Version>_<Arch>_<ResourceId>_<PublisherId>`
    // PackageFamilyName format: `<Name>_<PublisherId>`
    let first_underscore = folder_name.find('_')?;
    let last_underscore = folder_name.rfind('_')?;
    if last_underscore <= first_underscore {
        return None;
    }
    let pkg_name = &folder_name[..first_underscore];
    let publisher_id = &folder_name[last_underscore + 1..];
    if pkg_name.is_empty() || publisher_id.is_empty() {
        return None;
    }

    let xml = std::fs::read_to_string(&manifest_path).ok()?;
    let apps_section = xml.find("<Applications>").map(|i| &xml[i..]).unwrap_or(&xml);
    let app_tag = apps_section.find("<Application ").map(|i| &apps_section[i..])?;
    let app_id = extract_xml_attr(app_tag, "Id")?;
    Some(format!("{pkg_name}_{publisher_id}!{app_id}"))
}

fn extract_xml_attr(xml: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = xml.find(&needle)? + needle.len();
    let end = xml[start..].find('"')?;
    Some(xml[start..start + end].to_string())
}

fn extract_xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)?;
    Some(xml[start..start + end].trim().to_string())
}

fn resolve_scaled_uwp_asset(base_path: &Path) -> Option<std::path::PathBuf> {
    if base_path.exists() {
        return Some(base_path.to_path_buf());
    }
    let parent = base_path.parent()?;
    let stem = base_path.file_stem()?.to_str()?.to_lowercase();
    let entries = std::fs::read_dir(parent).ok()?;

    let mut best: Option<(u32, std::path::PathBuf)> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("png")) != Some(true)
        {
            continue;
        }
        let fname = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !fname.starts_with(&stem) || fname.contains("contrast") || fname.contains("lightunplated")
        {
            continue;
        }
        // Prefer highest-resolution unplated targetsize-256 / 96 / 64 / 48 / scale-400 / scale-200 PNGs
        let score = if fname.contains("targetsize-256") && fname.contains("unplated") {
            130
        } else if fname.contains("targetsize-96") && fname.contains("unplated") {
            120
        } else if fname.contains("targetsize-64") && fname.contains("unplated") {
            110
        } else if fname.contains("targetsize-48") && fname.contains("unplated") {
            100
        } else if fname.contains("scale-400") {
            95
        } else if fname.contains("scale-200") {
            88
        } else if fname.contains("targetsize-256") {
            85
        } else if fname.contains("scale-150") {
            80
        } else if fname.contains("scale-100") {
            70
        } else {
            50
        };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, p));
        }
    }
    best.map(|(_, p)| p)
}

pub(crate) unsafe fn hbitmap_to_rgba(hbmp: HBITMAP, width: u32, height: u32) -> Option<RgbaIcon> {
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
        "microsoft.media.player" => "Media Player".into(),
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

/// Renders an original, restrained-gradient 256px-supersampled fallback application icon
/// when an executable or UWP app provides no usable icon asset.
/// Uses the exact same Superellipse (`n = 4.5`, `half = s * 0.435`), top-down specular rim,
/// and ambient shadow as all Macnux Pro system icons so missing icons never look out of place.
pub fn render_generic_fallback_app_icon(
    app_name: &str,
    size: u32,
    squircle_mode: bool,
) -> RgbaIcon {
    let hi = (size * 2).max(256);
    let mut canvas = image::RgbaImage::new(hi, hi);
    let s = hi as f32;

    // Deterministic restrained studio palette based on app name hash
    let hash = app_name
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    let palettes: [([u8; 3], [u8; 3]); 5] = [
        ([78, 122, 188], [38, 66, 120]),  // Slate Blue
        ([74, 148, 162], [34, 86, 102]),  // Deep Teal
        ([112, 104, 178], [58, 52, 114]), // Muted Indigo
        ([94, 112, 134], [46, 56, 72]),   // Titanium Slate
        ([88, 146, 124], [42, 86, 70]),   // Forest Sage
    ];
    let (top_rgb, bot_rgb) = palettes[(hash as usize) % palettes.len()];

    if squircle_mode {
        draw_squircle_plate(&mut canvas, top_rgb, bot_rgb, true);
    } else {
        draw_rounded_card(
            &mut canvas,
            s * 0.10,
            s * 0.10,
            s * 0.80,
            s * 0.80,
            s * 0.14,
            [top_rgb[0], top_rgb[1], top_rgb[2], 255],
        );
    }

    // Minimalist layered application window glyph (centered, consistent internal padding)
    draw_rounded_card(
        &mut canvas,
        s * 0.23,
        s * 0.27,
        s * 0.54,
        s * 0.45,
        s * 0.06,
        [0, 10, 28, 52],
    );
    draw_rounded_card(
        &mut canvas,
        s * 0.23,
        s * 0.25,
        s * 0.54,
        s * 0.45,
        s * 0.06,
        [244, 248, 255, 240],
    );
    draw_rounded_card(
        &mut canvas,
        s * 0.23,
        s * 0.25,
        s * 0.54,
        s * 0.11,
        s * 0.05,
        [204, 220, 244, 210],
    );
    // Subtle window control dots
    draw_aa_circle(&mut canvas, s * 0.30, s * 0.305, s * 0.022, [255, 95, 86, 220]);
    draw_aa_circle(&mut canvas, s * 0.365, s * 0.305, s * 0.022, [255, 189, 46, 220]);
    draw_aa_circle(&mut canvas, s * 0.43, s * 0.305, s * 0.022, [39, 201, 63, 220]);

    let resized =
        image::imageops::resize(&canvas, size, size, image::imageops::FilterType::Lanczos3);
    RgbaIcon {
        width: size,
        height: size,
        rgba: resized.into_raw(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utility_icons_render_exact_dimensions() {
        for kind in [
            MacUtilityIcon::Finder,
            MacUtilityIcon::Terminal,
            MacUtilityIcon::Settings,
            MacUtilityIcon::Launchpad,
            MacUtilityIcon::MissionControl,
        ] {
            let icon = render_macos_utility_icon(kind, 128);
            assert_eq!(icon.width, 128);
            assert_eq!(icon.height, 128);
            assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        }
    }

    #[test]
    fn generic_fallback_app_icon_renders_squircle_and_native() {
        let sq = render_generic_fallback_app_icon("CustomApp", 128, true);
        assert_eq!(sq.width, 128);
        assert_eq!(sq.rgba.len(), 128 * 128 * 4);

        let nat = render_generic_fallback_app_icon("CustomApp", 256, false);
        assert_eq!(nat.width, 256);
        assert_eq!(nat.rgba.len(), 256 * 256 * 4);
    }
}
