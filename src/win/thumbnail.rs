//! A live picture of another window, drawn into ours by Windows itself.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};

pub struct Thumbnail(isize);

impl Thumbnail {
    /// Not shown before `show` is called. `None` when `source` has been closed.
    pub fn new(window: HWND, source: isize) -> Option<Self> {
        unsafe { DwmRegisterThumbnail(window, HWND(source as _)) }.ok().map(Self)
    }

    /// Width and height of the other window in physical pixels.
    pub fn size(&self) -> Option<(i32, i32)> {
        let size = unsafe { DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        Some((size.cx, size.cy))
    }

    /// `from` is a part of the other window, `to` where it goes in ours; `None` hides the picture.
    pub fn show(&self, place: Option<(RECT, RECT)>) {
        let (to, from) = place.unwrap_or_default();
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE,
            rcDestination: to,
            rcSource: from,
            fVisible: place.is_some().into(),
            ..Default::default()
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(self.0, &properties);
        }
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}
