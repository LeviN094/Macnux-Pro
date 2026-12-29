//! Exact Multi-Shape `CombineRgn` Hit-Test & Visibility Mask for the Unified Shell Compositor.
//! Combines `Rect` (Top Bar) and `RoundRect` (Dynamic Island, Liquid Glass Dock, Instant Popovers)
//! via `RGN_OR` so 100% of empty desktop pixels stay completely transparent & click-through across
//! all processes even on `wgpu 0.19` opaque DX12/Vulkan swapchains on Windows 10!

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_OR,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use crate::monitor::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitShape {
    pub rect: Rect,
    /// Corner radius in physical pixels (`0` = sharp rectangle).
    pub radius: i32,
}

/// Applies the union (`RGN_OR`) of `shapes` (in window-local physical coordinates) as the
/// visible & interactive region of `hwnd_raw`.
pub fn apply_multi_shape_hit_region(hwnd_raw: usize, shapes: &[HitShape]) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        if shapes.is_empty() {
            let empty = CreateRectRgn(0, 0, 0, 0);
            if !empty.is_invalid() && SetWindowRgn(hwnd, empty, true) == 0 {
                let _ = DeleteObject(empty);
            }
            return;
        }

        let create_rgn = |s: HitShape| -> HRGN {
            if s.radius > 0 {
                let d = (s.radius * 2).min(s.rect.width().min(s.rect.height()));
                CreateRoundRectRgn(
                    s.rect.left,
                    s.rect.top,
                    s.rect.right + 1,
                    s.rect.bottom + 1,
                    d,
                    d,
                )
            } else {
                CreateRectRgn(s.rect.left, s.rect.top, s.rect.right, s.rect.bottom)
            }
        };

        let combined = create_rgn(shapes[0]);
        if combined.is_invalid() {
            return;
        }

        for &s in &shapes[1..] {
            if s.rect.width() <= 0 || s.rect.height() <= 0 {
                continue;
            }
            let part = create_rgn(s);
            if !part.is_invalid() {
                let _ = CombineRgn(combined, combined, part, RGN_OR);
                let _ = DeleteObject(part);
            }
        }

        if SetWindowRgn(hwnd, combined, true) == 0 {
            let _ = DeleteObject(combined);
        }
    }
}

/// Removes any region clip (making the entire `1920×1080` compositor surface visible & interactive
/// when Mission Control or All Applications Launchpad is open).
pub fn clear_hit_region(hwnd_raw: usize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        if IsWindow(hwnd).as_bool() {
            let _ = SetWindowRgn(hwnd, HRGN::default(), true);
        }
    }
}
