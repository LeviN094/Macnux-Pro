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

/// Extracts a crisp `size x size` RGBA icon from an `.exe` path:
/// 1. For Microsoft Store / UWP packages (`WindowsApps`), parses `AppxManifest.xml` to load
///    the real high-DPI PNG logo (fixes Sticky Notes, Calculator, Settings, Terminal, etc.!).
/// 2. Falls back to `IShellItemImageFactory` (`SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK`).
pub fn extract_app_icon_rgba(exe_path: &str, size: i32) -> Option<RgbaIcon> {
    if exe_path.to_lowercase().contains("windowsapps") {
        if let Some(uwp_icon) = extract_uwp_manifest_icon_rgba(exe_path, size as u32) {
            return Some(uwp_icon);
        }
    }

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

        let icon = hbitmap_to_rgba(hbmp, size as u32, size as u32)
            .map(|ic| normalize_icon_rgba(ic, size as u32));
        let _ = DeleteObject(hbmp);
        icon
    }
}

/// Auto UWP Tile-Plate Stripper + Alpha-Trim + macOS Squircle Normalization:
/// 1. Strips Windows 10 opaque solid-color UWP tile plates (e.g. blue square around tiny Terminal
///    or dark grey square around tiny Sticky Notes / Media Player) via border flood-fill when the
///    inner glyph occupies <= 60% of the tile, then scales the glyph cleanly to 86% of `target_size`.
/// 2. Crops excessive transparent padding (> 18% margin) so all icons share uniform visual weight.
/// 3. Applies a subtle anti-aliased macOS squircle corner mask to full-bleed sharp square icons.
pub fn normalize_icon_rgba(icon: RgbaIcon, target_size: u32) -> RgbaIcon {
    let w = icon.width;
    let h = icon.height;
    if w < 16 || h < 16 || icon.rgba.len() < (w * h * 4) as usize {
        return icon;
    }

    let mut rgba = icon.rgba;
    let dst_sz = target_size.max(32);

    // Step 1: Detect & strip Windows 10 UWP solid-color tile plate (opaque uniform border + tiny center glyph)
    let stripped_plate = try_strip_uwp_solid_tile_plate(&mut rgba, w, h);

    // Step 2: Compute tight non-transparent bounding box
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..h {
        for x in 0..w {
            let a = rgba[((y * w + x) * 4 + 3) as usize];
            if a > 18 {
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
            }
        }
    }

    if min_x >= max_x || min_y >= max_y {
        return RgbaIcon { width: w, height: h, rgba };
    }

    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    let needs_crop = stripped_plate
        || (bw as f32) < (w as f32) * 0.82
        || (bh as f32) < (h as f32) * 0.82;

    let mut out_rgba = if needs_crop {
        let Some(src_img) = image::RgbaImage::from_raw(w, h, rgba.clone()) else {
            return RgbaIcon { width: w, height: h, rgba };
        };
        let cropped = image::imageops::crop_imm(&src_img, min_x, min_y, bw, bh).to_image();
        let inner_max = ((dst_sz as f32) * 0.86).round().max(16.0);
        let scale = (inner_max / bw.max(bh) as f32).min(5.0);
        let new_w = ((bw as f32 * scale).round() as u32).clamp(1, dst_sz);
        let new_h = ((bh as f32 * scale).round() as u32).clamp(1, dst_sz);
        let resized =
            image::imageops::resize(&cropped, new_w, new_h, image::imageops::FilterType::Lanczos3);

        let mut canvas = image::RgbaImage::new(dst_sz, dst_sz);
        let off_x = (dst_sz - new_w) / 2;
        let off_y = (dst_sz - new_h) / 2;
        image::imageops::overlay(&mut canvas, &resized, off_x as i64, off_y as i64);
        canvas.into_raw()
    } else if w != dst_sz || h != dst_sz {
        if let Some(src_img) = image::RgbaImage::from_raw(w, h, rgba.clone()) {
            image::imageops::resize(&src_img, dst_sz, dst_sz, image::imageops::FilterType::Lanczos3)
                .into_raw()
        } else {
            return RgbaIcon { width: w, height: h, rgba };
        }
    } else {
        rgba
    };

    // Step 3: If the resulting icon is a full-bleed opaque sharp square (e.g. IDE icons),
    // apply a crisp macOS 22% rounded-corner mask so it matches macOS Dock aesthetics.
    apply_squircle_mask_if_square(&mut out_rgba, dst_sz, dst_sz);

    RgbaIcon {
        width: dst_sz,
        height: dst_sz,
        rgba: out_rgba,
    }
}

fn try_strip_uwp_solid_tile_plate(rgba: &mut [u8], w: u32, h: u32) -> bool {
    let px = |x: u32, y: u32| -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };

    let c0 = px(0, 0);
    let c1 = px(w - 1, 0);
    let c2 = px(0, h - 1);
    let c3 = px(w - 1, h - 1);

    // All 4 corners must be opaque and nearly identical color
    if c0[3] < 235 || c1[3] < 235 || c2[3] < 235 || c3[3] < 235 {
        return false;
    }
    let color_dist = |a: [u8; 4], b: [u8; 4]| -> u32 {
        a[0].abs_diff(b[0]) as u32 + a[1].abs_diff(b[1]) as u32 + a[2].abs_diff(b[2]) as u32
    };
    if color_dist(c0, c1) > 20 || color_dist(c0, c2) > 20 || color_dist(c0, c3) > 20 {
        return false;
    }

    // Verify >= 85% of outer perimeter matches the plate color
    let mut border_total = 0u32;
    let mut border_match = 0u32;
    for x in 0..w {
        border_total += 2;
        if color_dist(px(x, 0), c0) <= 24 {
            border_match += 1;
        }
        if color_dist(px(x, h - 1), c0) <= 24 {
            border_match += 1;
        }
    }
    for y in 1..h.saturating_sub(1) {
        border_total += 2;
        if color_dist(px(0, y), c0) <= 24 {
            border_match += 1;
        }
        if color_dist(px(w - 1, y), c0) <= 24 {
            border_match += 1;
        }
    }
    if border_match * 100 < border_total * 85 {
        return false;
    }

    // Measure inner foreground glyph bounding box (pixels differing from plate color)
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..h {
        for x in 0..w {
            if color_dist(px(x, y), c0) > 30 {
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
            }
        }
    }
    if min_x >= max_x || min_y >= max_y {
        return false;
    }
    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    // Only strip the plate if the inner glyph is clearly small (Windows 10 UWP tile padding!)
    if bw * 100 > w * 62 || bh * 100 > h * 62 {
        return false;
    }

    // Border flood-fill to erase ONLY the exterior tile plate (preserving any interior matching pixels)
    let mut visited = vec![false; (w * h) as usize];
    let mut stack: Vec<(u32, u32)> = Vec::with_capacity((w + h) as usize * 2);
    for x in 0..w {
        stack.push((x, 0));
        stack.push((x, h - 1));
    }
    for y in 1..h.saturating_sub(1) {
        stack.push((0, y));
        stack.push((w - 1, y));
    }

    while let Some((x, y)) = stack.pop() {
        let idx = (y * w + x) as usize;
        if visited[idx] {
            continue;
        }
        visited[idx] = true;
        let i = idx * 4;
        let cur = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
        if color_dist(cur, c0) <= 32 {
            rgba[i + 3] = 0;
            if x > 0 {
                stack.push((x - 1, y));
            }
            if x + 1 < w {
                stack.push((x + 1, y));
            }
            if y > 0 {
                stack.push((x, y - 1));
            }
            if y + 1 < h {
                stack.push((x, y + 1));
            }
        }
    }
    true
}

fn apply_squircle_mask_if_square(rgba: &mut [u8], w: u32, h: u32) {
    if w < 24 || h < 24 {
        return;
    }
    let a = |x: u32, y: u32| rgba[((y * w + x) * 4 + 3) as usize];
    // Only mask icons whose 4 outer corners are fully opaque (sharp square icons)
    if a(1, 1) < 220 || a(w - 2, 1) < 220 || a(1, h - 2) < 220 || a(w - 2, h - 2) < 220 {
        return;
    }
    let r = (w.min(h) as f32) * 0.22;
    let wf = w as f32;
    let hf = h as f32;
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dx = if fx < r {
                r - fx
            } else if fx > wf - r {
                fx - (wf - r)
            } else {
                0.0
            };
            let dy = if fy < r {
                r - fy
            } else if fy > hf - r {
                fy - (hf - r)
            } else {
                0.0
            };
            if dx > 0.0 && dy > 0.0 {
                let dist = (dx * dx + dy * dy).sqrt();
                if dist > r + 0.5 {
                    rgba[((y * w + x) * 4 + 3) as usize] = 0;
                } else if dist > r - 0.5 {
                    let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                    let idx = ((y * w + x) * 4 + 3) as usize;
                    rgba[idx] = (rgba[idx] as f32 * cov).round() as u8;
                }
            }
        }
    }
}

/// Resolves the crisp PNG icon for a Microsoft Store / UWP package from its `AppxManifest.xml`.
fn extract_uwp_manifest_icon_rgba(exe_path: &str, size: u32) -> Option<RgbaIcon> {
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

    let img = image::open(&resolved_png).ok()?;
    let resized = img
        .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
        .to_rgba8();
    Some(normalize_icon_rgba(
        RgbaIcon {
            width: resized.width(),
            height: resized.height(),
            rgba: resized.into_raw(),
        },
        size,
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
        // Prefer clean unplated targetsize-48 / targetsize-64 / scale-200 PNGs
        let score = if fname.contains("targetsize-48") && fname.contains("unplated") {
            100
        } else if fname.contains("targetsize-64") && fname.contains("unplated") {
            95
        } else if fname.contains("targetsize-48") {
            90
        } else if fname.contains("scale-200") {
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
