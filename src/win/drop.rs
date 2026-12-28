//! Files that are dragged onto one of our windows.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::{Ref, Result, implement};

/// Positions are pixels in the window.
pub enum Dragged {
    Over(i32, i32),
    /// They have left the window again.
    Away,
    Dropped(Vec<PathBuf>, i32, i32),
}

#[implement(IDropTarget, Agile = false)]
struct Target<F: Fn(Dragged) -> bool + Send + Sync + 'static> {
    /// An `HWND`, which is not `Send`.
    window: isize,
    /// It is about files and not about text or anything else.
    files: AtomicBool,
    tell: F,
}

/// `tell` hears about files on the window and says whether they can be dropped there. The calling thread
/// needs OLE.
pub fn accept(hwnd: HWND, tell: impl Fn(Dragged) -> bool + Send + Sync + 'static) -> Result<()> {
    let target: IDropTarget = Target { window: hwnd.0 as isize, files: AtomicBool::new(false), tell }.into();
    unsafe { RegisterDragDrop(hwnd, &target) }
}

/// To be called before the window is destroyed.
pub fn refuse(hwnd: HWND) {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
    }
}

pub(super) const FILES: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: std::ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

pub fn paths_in(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&FILES) else { return vec![] };
        if medium.tymed != FILES.tymed {
            ReleaseStgMedium(&mut medium);
            return vec![];
        }
        let paths = paths_of(HDROP(medium.u.hGlobal.0));
        ReleaseStgMedium(&mut medium);
        paths
    }
}

/// `files` is a valid list of them.
pub(super) unsafe fn paths_of(files: HDROP) -> Vec<PathBuf> {
    let path = |i| unsafe {
        let mut name = vec![0; DragQueryFileW(files, i, None) as usize + 1];
        let length = DragQueryFileW(files, i, Some(&mut name)) as usize;
        PathBuf::from(OsString::from_wide(&name[..length]))
    };
    (0..unsafe { DragQueryFileW(files, u32::MAX, None) }).map(path).collect()
}

impl<F: Fn(Dragged) -> bool + Send + Sync + 'static> Target_Impl<F> {
    fn inside(&self, at: &POINTL) -> (i32, i32) {
        let mut point = POINT { x: at.x, y: at.y };
        unsafe {
            let _ = ScreenToClient(HWND(self.window as _), &mut point);
        }
        (point.x, point.y)
    }

    /// Never "move": the files stay where they are.
    fn answer(&self, can_drop: bool, effect: *mut DROPEFFECT) {
        let Some(effect) = (unsafe { effect.as_mut() }) else { return };
        let wanted = [DROPEFFECT_LINK, DROPEFFECT_COPY].into_iter().find(|wanted| effect.0 & wanted.0 != 0);
        *effect = wanted.filter(|_| can_drop).unwrap_or(DROPEFFECT_NONE);
    }
}

impl<F: Fn(Dragged) -> bool + Send + Sync + 'static> IDropTarget_Impl for Target_Impl<F> {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let has_files = data.as_ref().is_some_and(|data| !paths_in(data).is_empty());
        self.files.store(has_files, Ordering::Relaxed);
        self.DragOver(keys, at, effect)
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let (x, y) = self.inside(at);
        self.answer(self.files.load(Ordering::Relaxed) && (self.tell)(Dragged::Over(x, y)), effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if self.files.swap(false, Ordering::Relaxed) {
            (self.tell)(Dragged::Away);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.files.store(false, Ordering::Relaxed);
        let (x, y) = self.inside(at);
        let paths = data.as_ref().map(paths_in).unwrap_or_default();
        let has_files = !paths.is_empty();
        // even without any: they are no longer over the window
        self.answer((self.tell)(Dragged::Dropped(paths, x, y)) && has_files, effect);
        Ok(())
    }
}
