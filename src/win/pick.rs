//! The system's dialogs for choosing files and folders.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS,
    FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR, Result};

/// `None` when the user cancels.
pub fn folder(owner: HWND) -> Option<PathBuf> {
    pick(owner, FOS_PICKFOLDERS, None).ok()
}

/// `pattern` is something like `*.exe`. Only with `*.lnk` in it does a shortcut stand for itself.
pub fn file(owner: HWND, pattern: &str) -> Option<PathBuf> {
    let links = if pattern.contains("*.lnk") { FOS_NODEREFERENCELINKS } else { FILEOPENDIALOGOPTIONS(0) };
    pick(owner, FOS_FILEMUSTEXIST | links, Some(&HSTRING::from(pattern))).ok()
}

fn pick(owner: HWND, options: FILEOPENDIALOGOPTIONS, pattern: Option<&HSTRING>) -> Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | options | FOS_FORCEFILESYSTEM)?;
        if let Some(pattern) = pattern {
            let pattern = PCWSTR(pattern.as_ptr());
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: pattern, pszSpec: pattern }])?;
        }
        dialog.Show(Some(owner))?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast_const().cast()));
        Ok(path?)
    }
}
