//! Fast downscaled RGBA window snapshot capture via `PrintWindow(PW_RENDERFULLCONTENT)`
//! for Tier-2 Pre-Cloak & Minimized window previews (zero yellow border on Windows 10).

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject,
    GetDC, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindow, IsWindowVisible};

#[derive(Debug, Clone)]
pub struct RgbaSnapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

const PW_RENDERFULLCONTENT_FLAG: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// Captures a downscaled RGBA bitmap (`max_width = 480`) of a visible, non-minimized window.
/// Ideal to call right BEFORE cloaking a window during workspace switch so inactive Spaces
/// display crisp real window previews in Mission Control!
pub fn capture_window_rgba(hwnd_raw: usize, max_width: u32) -> Option<RgbaSnapshot> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool()
        {
            return None;
        }

        let mut raw = windows::Win32::Foundation::RECT::default();
        if GetWindowRect(hwnd, &mut raw).is_err() {
            return None;
        }
        let src_w = (raw.right - raw.left).max(1);
        let src_h = (raw.bottom - raw.top).max(1);
        if src_w < 32 || src_h < 32 {
            return None;
        }

        let dst_w = (src_w as u32).min(max_width.max(120));
        let dst_h = ((src_h as f32 * (dst_w as f32 / src_w as f32)).round() as u32).max(80);

        let screen_dc = GetDC(HWND::default());
        if screen_dc.is_invalid() {
            return None;
        }

        let src_dc = CreateCompatibleDC(screen_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, src_w, src_h);
        let old_src = SelectObject(src_dc, src_bmp);

        // PW_RENDERFULLCONTENT captures DirectComposition/Chromium/WinUI surfaces cleanly on Win10/11
        let printed = PrintWindow(hwnd, src_dc, PW_RENDERFULLCONTENT_FLAG).as_bool();
        if !printed {
            let win_dc = GetDC(hwnd);
            if !win_dc.is_invalid() {
                let _ = BitBlt(src_dc, 0, 0, src_w, src_h, win_dc, 0, 0, SRCCOPY);
                ReleaseDC(hwnd, win_dc);
            }
        }

        // Downscale into top-down 32-bit BGRA DIB section
        let dst_dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dst_w as i32,
                biHeight: -(dst_h as i32), // Top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let dib_res = CreateDIBSection(dst_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0);

        let snapshot = if let Ok(dib) = dib_res {
            if !dib.is_invalid() && !bits_ptr.is_null() {
                let old_dst = SelectObject(dst_dc, dib);
                let _ = SetStretchBltMode(dst_dc, HALFTONE);
                let _ = StretchBlt(
                    dst_dc, 0, 0, dst_w as i32, dst_h as i32, src_dc, 0, 0, src_w, src_h, SRCCOPY,
                );

                let byte_len = (dst_w * dst_h * 4) as usize;
                let bgra = std::slice::from_raw_parts(bits_ptr as *const u8, byte_len);
                let mut rgba = Vec::with_capacity(byte_len);
                let mut non_empty = false;
                for px in bgra.chunks_exact(4) {
                    if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                        non_empty = true;
                    }
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }

                SelectObject(dst_dc, old_dst);
                let _ = DeleteObject(dib);

                if non_empty {
                    Some(RgbaSnapshot {
                        width: dst_w,
                        height: dst_h,
                        rgba,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let _ = DeleteDC(dst_dc);
        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        ReleaseDC(HWND::default(), screen_dc);

        snapshot
    }
}
