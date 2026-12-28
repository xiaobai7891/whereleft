//! Folders that File Explorer knows, and those that are open in it.

use std::path::PathBuf;

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonStartMenu, FOLDERID_Desktop, FOLDERID_PublicDesktop, FOLDERID_StartMenu, Folder2,
    IShellFolderViewDual, IShellWindows, IWebBrowser2, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellWindows,
};
use windows::core::{GUID, Interface, Result};

/// Where Windows and the user keep shortcuts to programs: the start menu and the desktop.
pub fn shortcut_dirs() -> Vec<PathBuf> {
    let dirs = [FOLDERID_StartMenu, FOLDERID_CommonStartMenu, FOLDERID_Desktop, FOLDERID_PublicDesktop];
    let dir = |id: &GUID| unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let dir = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast_const().cast()));
        dir.map(PathBuf::from)
    };
    dirs.iter().filter_map(dir).collect()
}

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
    let folders = (0..count).filter_map(|i| folder_of(&windows, i).ok());
    folders.filter(|(_, dir)| dir.is_absolute()).collect()
}

/// Asks the way scripts do. `IShellBrowser` would tell the same, but now and then Windows does not know how to
/// reach it in another process (`RPC_S_UNKNOWN_IF`), and goes on like that for a while.
fn folder_of(windows: &IShellWindows, index: i32) -> Result<(isize, PathBuf)> {
    unsafe {
        let browser: IWebBrowser2 = windows.Item(&VARIANT::from(index))?.cast()?;
        let view: IShellFolderViewDual = browser.Document()?.cast()?;
        let path = view.Folder()?.cast::<Folder2>()?.Self_()?.Path()?;
        Ok((browser.HWND()?.0, String::from_utf16_lossy(&path).into()))
    }
}
