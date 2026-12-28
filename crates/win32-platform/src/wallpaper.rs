//! Loads the user's real Windows Desktop Wallpaper (`SPI_GETDESKWALLPAPER`) and generates:
//! 1. `blurred_backdrop`: Smooth Gaussian-like blurred & darkened texture for macOS Mission Control.
//! 2. `space_preview`: Crisp 16:9 miniature wallpaper for Top Spaces Strip (`Desktop 1`, `Desktop 2`, ...).

use std::ffi::c_void;
use std::path::PathBuf;

use image::imageops::FilterType;
use image::ImageReader;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

#[derive(Debug, Clone)]
pub struct WallpaperRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct WallpaperAssets {
    pub blurred_backdrop: WallpaperRgba,
    pub space_preview: WallpaperRgba,
}

/// Queries the current Windows desktop wallpaper path via `SystemParametersInfoW`.
pub fn current_wallpaper_path() -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    unsafe {
        let ok = SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok();
        if !ok {
            return None;
        }
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16_lossy(&buf[..end]);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

/// Loads and prepares the Mission Control blurred backdrop + 16:9 Space Strip preview once at startup.
/// Falls back to `%APPDATA%\Microsoft\Windows\Themes\TranscodedWallpaper` when the original file
/// returned by `SPI_GETDESKWALLPAPER` was moved/deleted, using magic-byte format detection.
pub fn load_wallpaper_assets() -> Option<WallpaperAssets> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = current_wallpaper_path() {
        candidates.push(p);
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Themes")
                .join("TranscodedWallpaper"),
        );
    }

    let img = candidates.into_iter().find_map(|path| {
        ImageReader::open(&path)
            .ok()?
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()
    })?;

    // Crisp 16:9 miniature for macOS Spaces Strip (`Desktop 1`, `Desktop 2`, ...)
    let mini = img
        .resize_to_fill(224, 126, FilterType::Triangle)
        .to_rgba8();
    let space_preview = WallpaperRgba {
        width: mini.width(),
        height: mini.height(),
        rgba: mini.into_raw(),
    };

    // Fast downscaled + multi-pass blurred & darkened backdrop for Mission Control
    let small = img
        .resize_to_fill(384, 216, FilterType::Triangle)
        .to_rgba8();
    let w = small.width() as usize;
    let h = small.height() as usize;
    let mut buf = small.into_raw();
    box_blur_rgba(&mut buf, w, h, 8);
    box_blur_rgba(&mut buf, w, h, 8);
    box_blur_rgba(&mut buf, w, h, 6);

    // Apply subtle macOS Mission Control dark tint (45% darken) for crisp foreground contrast
    for px in buf.chunks_exact_mut(4) {
        px[0] = ((px[0] as u16 * 135) / 255) as u8;
        px[1] = ((px[1] as u16 * 138) / 255) as u8;
        px[2] = ((px[2] as u16 * 148) / 255) as u8;
        px[3] = 255;
    }

    let blurred_backdrop = WallpaperRgba {
        width: w as u32,
        height: h as u32,
        rgba: buf,
    };

    Some(WallpaperAssets {
        blurred_backdrop,
        space_preview,
    })
}

fn box_blur_rgba(data: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let mut temp = vec![0u8; data.len()];
    let div = (radius * 2 + 1) as u32;

    // Horizontal pass
    for y in 0..h {
        let row_off = y * w * 4;
        for x in 0..w {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for k in -(radius as isize)..=(radius as isize) {
                let sx = (x as isize + k).clamp(0, (w - 1) as isize) as usize;
                let idx = row_off + sx * 4;
                r += data[idx] as u32;
                g += data[idx + 1] as u32;
                b += data[idx + 2] as u32;
            }
            let dst = row_off + x * 4;
            temp[dst] = (r / div) as u8;
            temp[dst + 1] = (g / div) as u8;
            temp[dst + 2] = (b / div) as u8;
            temp[dst + 3] = 255;
        }
    }

    // Vertical pass
    for x in 0..w {
        for y in 0..h {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for k in -(radius as isize)..=(radius as isize) {
                let sy = (y as isize + k).clamp(0, (h - 1) as isize) as usize;
                let idx = (sy * w + x) * 4;
                r += temp[idx] as u32;
                g += temp[idx + 1] as u32;
                b += temp[idx + 2] as u32;
            }
            let dst = (y * w + x) * 4;
            data[dst] = (r / div) as u8;
            data[dst + 1] = (g / div) as u8;
            data[dst + 2] = (b / div) as u8;
            data[dst + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_current_windows_wallpaper() {
        let wp = load_wallpaper_assets();
        assert!(
            wp.is_some(),
            "Expected to decode Windows desktop wallpaper (including extensionless TranscodedWallpaper)"
        );
    }
}
