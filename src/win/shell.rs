//! Folders open in File Explorer.

use std::path::PathBuf;

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{Folder2, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows};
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
