//! Folders open in File Explorer.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    GPFIDL_DEFAULT, IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, SHGetPathFromIDListEx,
    SID_STopLevelBrowser, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor};
use windows::core::{Interface, Result};

/// The calling thread needs COM. Places without a path, such as "This PC", are left out.
pub fn open_folders() -> Vec<PathBuf> {
    folder_windows().into_iter().map(|(_, dir)| dir).collect()
}

/// The same with the windows they are in.
pub fn folder_windows() -> Vec<(isize, PathBuf)> {
    let Ok(windows) = (unsafe { CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) })
    else {
        return vec![];
    };
    let count = unsafe { windows.Count() }.unwrap_or(0);
    (0..count).filter_map(|i| folder_of(&windows, i).ok().flatten()).collect()
}

fn folder_of(windows: &IShellWindows, index: i32) -> Result<Option<(isize, PathBuf)>> {
    unsafe {
        let browser: IShellBrowser = windows
            .Item(&VARIANT::from(index))?
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        // what the browser calls its window is only a part of it
        let window = GetAncestor(browser.GetWindow()?, GA_ROOT);
        let folder: IPersistFolder2 = browser.QueryActiveShellView()?.cast::<IFolderView>()?.GetFolder()?;
        let id = folder.GetCurFolder()?;
        let mut path = vec![0u16; 32_768];
        let has_path = SHGetPathFromIDListEx(id, &mut path, GPFIDL_DEFAULT).as_bool();
        CoTaskMemFree(Some(id.cast_const().cast()));
        let length = path.iter().position(|unit| *unit == 0).unwrap_or(0);
        let dir = || (window.0 as isize, OsString::from_wide(&path[..length]).into());
        Ok((has_path && length > 0).then(dir))
    }
}
