//! Dedicated click-through Win32 `WS_POPUP` host window for zero-copy 120Hz `DwmRegisterThumbnail`.
//!
//! By hosting each live DWM thumbnail on its own lightweight owned `WS_POPUP` window
//! (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`)
//! positioned strictly above Iced's `wgpu` DXGI Flip-Model SwapChain:
//! 1. `wgpu`'s `CreateSwapChainForHwnd` surface can NEVER occlude the live DWM thumbnail.
//! 2. `WS_EX_LAYERED` + `WS_EX_TRANSPARENT` makes the thumbnail 100% mouse click-through
//!    to the underlying Iced Mission Control card button.
//! 3. `WS_EX_NOACTIVATE` ensures typing in Mission Control's search bar never loses focus.

use std::ffi::c_void;
use std::sync::Once;

use windows::core::w;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CreateWindowExW, DefWindowProcW, DeferWindowPos, DestroyWindow,
    EndDeferWindowPos, RegisterClassW, SetLayeredWindowAttributes, HICON, HMENU, HWND_TOPMOST,
    LWA_ALPHA, SWP_NOACTIVATE, SWP_SHOWWINDOW, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::monitor::Rect;
use crate::PlatformError;

static REGISTER_HOST_CLASS: Once = Once::new();

fn ensure_host_class_registered() {
    REGISTER_HOST_CLASS.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let brush: HBRUSH = CreateSolidBrush(COLORREF(0x001A1410)); // Subtle dark slate fallback
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinstance.into(),
            hbrBackground: brush,
            lpszClassName: w!("AetherDwmThumbPopup"),
            hIcon: HICON::default(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
    });
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// RAII click-through popup window hosting a live 120Hz `DwmRegisterThumbnail`.
pub struct LiveThumbnailPopup {
    popup_hwnd: HWND,
    thumb_handle: isize,
    screen_rect: Rect,
}

impl LiveThumbnailPopup {
    /// Creates an owned click-through topmost popup (initially hidden so a batch of popups
    /// can be revealed atomically in 1 VSync via `reveal_batch` with zero pop-in flicker).
    pub fn create_hidden(
        owner_hwnd_raw: Option<usize>,
        src_hwnd_raw: usize,
        screen_rect: Rect,
        src_crop: Option<Rect>,
    ) -> Result<Self, PlatformError> {
        ensure_host_class_registered();

        let width = screen_rect.width().max(1);
        let height = screen_rect.height().max(1);
        let owner = owner_hwnd_raw
            .map(|h| HWND(h as *mut c_void))
            .unwrap_or_default();
        let src_hwnd = HWND(src_hwnd_raw as *mut c_void);

        unsafe {
            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let ex_style = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE;

            let popup_hwnd = CreateWindowExW(
                ex_style,
                w!("AetherDwmThumbPopup"),
                w!(""),
                WS_POPUP,
                screen_rect.left,
                screen_rect.top,
                width,
                height,
                owner,
                HMENU::default(),
                hinstance,
                None,
            )?;

            // LWA_ALPHA = 255 keeps full crisp image fidelity while activating WS_EX_TRANSPARENT click-through
            let _ = SetLayeredWindowAttributes(popup_hwnd, COLORREF(0), 255, LWA_ALPHA);

            let thumb_handle = match DwmRegisterThumbnail(popup_hwnd, src_hwnd) {
                Ok(h) => h,
                Err(err) => {
                    let _ = DestroyWindow(popup_hwnd);
                    return Err(PlatformError::Win32(err));
                }
            };

            let mut flags = DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY;
            let rc_source = if let Some(crop) = src_crop {
                flags |= DWM_TNP_RECTSOURCE;
                RECT {
                    left: crop.left,
                    top: crop.top,
                    right: crop.right,
                    bottom: crop.bottom,
                }
            } else {
                RECT::default()
            };

            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: flags,
                rcDestination: RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                },
                rcSource: rc_source,
                opacity: 255,
                fVisible: BOOL::from(true),
                fSourceClientAreaOnly: BOOL::from(false),
            };

            if let Err(err) = DwmUpdateThumbnailProperties(thumb_handle, &props) {
                let _ = DwmUnregisterThumbnail(thumb_handle);
                let _ = DestroyWindow(popup_hwnd);
                return Err(PlatformError::Win32(err));
            }

            Ok(Self {
                popup_hwnd,
                thumb_handle,
                screen_rect,
            })
        }
    }

    /// Reveals the Mission Control backdrop `owner_hwnd` (if hidden) AND all live thumbnail popups
    /// together in ONE atomic DWM compositor transaction (`BeginDeferWindowPos` / `EndDeferWindowPos`)
    /// so every surface appears simultaneously on the exact same VSync frame with ZERO flicker.
    pub fn reveal_batch_with_owner(owner_hwnd_raw: Option<usize>, popups: &[LiveThumbnailPopup]) {
        let total = popups.len() + usize::from(owner_hwnd_raw.is_some());
        if total == 0 {
            return;
        }
        unsafe {
            if let Ok(mut hdwp) = BeginDeferWindowPos(total as i32) {
                if let Some(owner_raw) = owner_hwnd_raw {
                    let owner = HWND(owner_raw as *mut c_void);
                    let mut r = RECT::default();
                    if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(owner, &mut r).is_ok()
                    {
                        if let Ok(next) = DeferWindowPos(
                            hdwp,
                            owner,
                            HWND_TOPMOST,
                            r.left,
                            r.top,
                            (r.right - r.left).max(1),
                            (r.bottom - r.top).max(1),
                            SWP_SHOWWINDOW,
                        ) {
                            hdwp = next;
                        }
                    }
                }
                for p in popups {
                    if let Ok(next) = DeferWindowPos(
                        hdwp,
                        p.popup_hwnd,
                        HWND_TOPMOST,
                        p.screen_rect.left,
                        p.screen_rect.top,
                        p.screen_rect.width().max(1),
                        p.screen_rect.height().max(1),
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ) {
                        hdwp = next;
                    }
                }
                let _ = EndDeferWindowPos(hdwp);
            }
        }
    }
}

impl Drop for LiveThumbnailPopup {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumb_handle);
            if !self.popup_hwnd.0.is_null() {
                let _ = DestroyWindow(self.popup_hwnd);
            }
        }
    }
}
