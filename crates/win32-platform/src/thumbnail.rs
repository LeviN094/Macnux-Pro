use std::ffi::c_void;
use windows::Win32::Foundation::{BOOL, HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};

use crate::monitor::Rect;
use crate::PlatformError;

/// RAII wrapper around a live GPU-composited DWM thumbnail (`HTHUMBNAIL`)
/// for zero-copy 120Hz Mission Control previews.
pub struct LiveThumbnail {
    handle: isize,
}

impl LiveThumbnail {
    pub fn register(dest_hwnd: usize, src_hwnd: usize) -> Result<Self, PlatformError> {
        let dest = HWND(dest_hwnd as *mut c_void);
        let src = HWND(src_hwnd as *mut c_void);
        let handle = unsafe { DwmRegisterThumbnail(dest, src)? };
        Ok(Self { handle })
    }

    pub fn update(
        &self,
        dest_rect: Rect,
        src_crop: Option<Rect>,
        opacity: u8,
        visible: bool,
    ) -> Result<(), PlatformError> {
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
                left: dest_rect.left,
                top: dest_rect.top,
                right: dest_rect.right,
                bottom: dest_rect.bottom,
            },
            rcSource: rc_source,
            opacity,
            fVisible: BOOL::from(visible),
            fSourceClientAreaOnly: BOOL::from(false),
        };

        unsafe {
            DwmUpdateThumbnailProperties(self.handle, &props)?;
        }
        Ok(())
    }
}

impl Drop for LiveThumbnail {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.handle);
        }
    }
}
