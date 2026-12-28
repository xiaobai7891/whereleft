//! The system's dialogs for choosing files and folders.

use std::path::PathBuf;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FILEOPENDIALOGOPTIONS, FOLDERID_Documents, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, Interface, PCWSTR, Result};

/// `None` when the user cancels.
pub fn folder(owner: HWND) -> Option<PathBuf> {
    pick(owner, FOS_PICKFOLDERS, None).ok()
}

/// `pattern` is something like `*.exe`. Only with `*.lnk` in it does a shortcut stand for itself.
pub fn file(owner: HWND, pattern: &str) -> Option<PathBuf> {
    let links = if pattern.contains("*.lnk") { FOS_NODEREFERENCELINKS } else { FILEOPENDIALOGOPTIONS(0) };
    pick(owner, FOS_FILEMUSTEXIST | links, Some(&HSTRING::from(pattern))).ok()
}

/// Where to save something: the suggested name without its end, and the ends to choose from, the usual one first.
pub fn save(owner: HWND, name: &str, ends: &[&str]) -> Option<PathBuf> {
    let patterns: Vec<HSTRING> = ends.iter().map(|end| HSTRING::from(format!("*.{end}"))).collect();
    let types: Vec<COMDLG_FILTERSPEC> = patterns
        .iter()
        .map(|pattern| COMDLG_FILTERSPEC {
            pszName: PCWSTR(pattern.as_ptr()),
            pszSpec: PCWSTR(pattern.as_ptr()),
        })
        .collect();
    let ask = || unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM)?;
        dialog.SetFileTypes(&types)?;
        // it follows the type that the user chooses
        dialog.SetDefaultExtension(&HSTRING::from(*ends.first().unwrap_or(&"")))?;
        dialog.SetFileName(&HSTRING::from(name))?;
        // the first time it would begin where the program was started, which is a folder of Windows
        if let Ok(documents) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Documents, KF_FLAG_DEFAULT, None)
        {
            let _ = dialog.SetDefaultFolder(&documents);
        }
        chosen(owner, &dialog.cast()?)
    };
    ask().ok()
}

fn chosen(owner: HWND, dialog: &IFileDialog) -> Result<PathBuf> {
    unsafe {
        dialog.Show(Some(owner))?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = name.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast_const().cast()));
        Ok(path?)
    }
}

fn pick(owner: HWND, options: FILEOPENDIALOGOPTIONS, pattern: Option<&HSTRING>) -> Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | options | FOS_FORCEFILESYSTEM)?;
        if let Some(pattern) = pattern {
            let pattern = PCWSTR(pattern.as_ptr());
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: pattern, pszSpec: pattern }])?;
        }
        chosen(owner, &dialog.cast()?)
    }
}
