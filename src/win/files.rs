//! What File Explorer does with files: into the recycle bin, another name, and over to other programs.

use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_INVALIDARG, ERROR_ALREADY_EXISTS, ERROR_INVALID_NAME, HWND};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IDataObject};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IContextMenu,
    IFileOperation, IShellItem, IShellItemArray, SHCreateItemFromParsingName,
    SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHMultiFileProperties, SHParseDisplayName,
};
use windows::core::{HSTRING, Result};

/// The names of files in the way of the shell.
struct Ids(Vec<*const ITEMIDLIST>);

impl Drop for Ids {
    fn drop(&mut self) {
        for id in &self.0 {
            unsafe { CoTaskMemFree(Some(id.cast())) };
        }
    }
}

/// Fails for names that mean something else to Windows: "report." would be "report", and "nul" a device. Only a few
/// programs can make such files, and only they can do something with them.
pub fn check(path: &Path) -> Result<()> {
    let is_exact = std::path::absolute(path).is_ok_and(|read| read == path);
    if is_exact { Ok(()) } else { Err(ERROR_INVALID_NAME.to_hresult().into()) }
}

/// Those that are gone are left out. The calling thread needs COM.
fn items(paths: &[PathBuf]) -> Result<IShellItemArray> {
    paths.iter().try_for_each(|path| check(path))?;
    let mut ids = Ids(vec![]);
    for path in paths {
        let mut id = std::ptr::null_mut();
        let path = HSTRING::from(path.as_os_str());
        if unsafe { SHParseDisplayName(&path, None, &mut id, 0, None) }.is_ok() {
            ids.0.push(id);
        }
    }
    if ids.0.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    unsafe { SHCreateShellItemArrayFromIDLists(&ids.0) }
}

/// What other programs get when these are dropped on them.
fn data(paths: &[PathBuf]) -> Result<IDataObject> {
    unsafe { items(paths)?.BindToHandler(None, &BHID_DataObject) }
}

/// Lets the user drag these to another program, or somewhere else in this one. Returns when they are dropped.
/// The calling thread needs OLE, and must have the mouse button.
pub fn drag(hwnd: HWND, paths: &[PathBuf]) -> Result<()> {
    unsafe {
        let allowed = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
        SHDoDragDrop(Some(hwnd), &data(paths)?, None, allowed)?;
        Ok(())
    }
}

/// Whether they are all in the same folder.
pub fn are_together<'a>(mut paths: impl Iterator<Item = &'a Path>) -> bool {
    let dir = paths.next().and_then(Path::parent);
    paths.all(|path| path.parent() == dir)
}

/// The menu that File Explorer has for files that are in the same folder. The calling thread needs COM.
pub fn menu(paths: &[PathBuf]) -> Result<IContextMenu> {
    unsafe { items(paths)?.BindToHandler(None, &BHID_SFUIObject) }
}

/// Their properties, wherever they are. The window belongs to a thread of its own. The calling thread needs COM.
pub fn show_properties(paths: &[PathBuf]) -> Result<()> {
    unsafe { SHMultiFileProperties(&data(paths)?, 0) }
}

/// Can be undone in File Explorer. The user is still asked before something is gone for good.
const UNDOABLE: u32 = FOF_ALLOWUNDO.0
    | FOF_NOCONFIRMATION.0
    | FOF_WANTNUKEWARNING.0
    | FOFX_ADDUNDORECORD.0
    | FOFX_RECYCLEONDELETE.0;

fn operation(flags: u32) -> Result<IFileOperation> {
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(FILEOPERATION_FLAGS(flags))?;
        Ok(operation)
    }
}

fn item(path: &Path) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None) }
}

/// Into the recycle bin. Windows asks what to do if that is not possible, and says what goes wrong. Returns those
/// that are gone. The calling thread needs COM.
pub fn recycle(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    delete(&operation(UNDOABLE)?, paths)
}

fn delete(operation: &IFileOperation, paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    paths.iter().try_for_each(|path| check(path))?;
    let there: Vec<PathBuf> = paths.into_iter().filter(|path| path.symlink_metadata().is_ok()).collect();
    unsafe {
        for path in &there {
            operation.DeleteItem(&item(path)?, None)?;
        }
        let done = if there.is_empty() { Ok(()) } else { operation.PerformOperations() };
        let gone: Vec<PathBuf> = there.into_iter().filter(|path| path.symlink_metadata().is_err()).collect();
        // the user has cancelled it
        if gone.is_empty() && !operation.GetAnyOperationsAborted()?.as_bool() {
            done?;
        }
        Ok(gone)
    }
}

/// Returns where it is now. The calling thread needs COM.
pub fn rename(path: &Path, name: &str) -> io::Result<PathBuf> {
    rename_with(&operation(UNDOABLE)?, path, name)
}

fn rename_with(operation: &IFileOperation, path: &Path, name: &str) -> io::Result<PathBuf> {
    let to = path.with_file_name(name);
    check(path).and_then(|()| check(&to))?;
    let is_same = |other: &Path| other.as_os_str().eq_ignore_ascii_case(path.as_os_str());
    if !is_same(&to) && to.symlink_metadata().is_ok() {
        return Err(io::Error::from_raw_os_error(ERROR_ALREADY_EXISTS.0 as i32));
    }
    unsafe {
        operation.RenameItem(&item(path)?, &HSTRING::from(name), None)?;
        let done = operation.PerformOperations();
        // Windows has said why not, or the user has cancelled it, which can be an error as well. If only the case
        // changes, `to` is there either way.
        if operation.GetAnyOperationsAborted()?.as_bool() {
            return Ok(path.to_path_buf());
        }
        done?;
    }
    if to.symlink_metadata().is_ok() { Ok(to) } else { Ok(path.to_path_buf()) }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    use windows::Win32::UI::Shell::{FOF_NOERRORUI, FOF_SILENT};

    use super::*;
    use crate::win::Com;
    use crate::win::drop::paths_in;

    // for good, or every test would leave something in the recycle bin
    const QUIETLY: u32 = FOF_NOCONFIRMATION.0 | FOF_SILENT.0 | FOF_NOERRORUI.0;

    #[test]
    fn files_and_folders_are_deleted_and_it_is_known_which() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let [file, folder, kept] = ["图片.txt", "folder", "kept.txt"].map(|name| dir.path().join(name));
        fs::write(&file, "x").unwrap();
        fs::write(&kept, "x").unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.txt"), "x").unwrap();
        let gone = dir.path().join("gone.txt");
        let delete = |paths: &[&PathBuf]| {
            super::delete(&operation(QUIETLY).unwrap(), paths.iter().map(|path| path.to_path_buf()).collect())
        };
        assert_eq!(delete(&[&file, &gone, &folder]).unwrap(), [file.clone(), folder.clone()]);
        assert!(!file.exists() && !folder.exists() && kept.exists());
        assert!(delete(&[&gone]).unwrap().is_empty());
        // somebody else is using it
        let _busy = fs::File::options().read(true).share_mode(0).open(&kept).unwrap();
        assert!(delete(&[&kept]).unwrap_or_default().is_empty() && kept.exists());
    }

    #[test]
    fn something_gets_another_name_only_if_nothing_has_it() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("a.txt"), "a").unwrap();
        fs::write(at("b.txt"), "b").unwrap();
        fs::create_dir(at("folder")).unwrap();
        let taken = rename(&at("a.txt"), "B.TXT").unwrap_err();
        assert_eq!(taken.raw_os_error(), Some(183));
        assert_eq!(fs::read_to_string(at("b.txt")).unwrap(), "b");
        assert_eq!(rename(&at("a.txt"), "订单 1.txt").unwrap(), at("订单 1.txt"));
        assert_eq!(fs::read_to_string(at("订单 1.txt")).unwrap(), "a");
        assert_eq!(rename(&at("folder"), "Folder").unwrap(), at("Folder"));
        let names: Vec<_> =
            fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert!(names.contains(&"Folder".into()), "{names:?}");
        assert!(rename(&at("gone"), "x").is_err());
    }

    #[test]
    fn a_file_in_use_keeps_its_name_even_if_only_the_case_changes() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let [busy, renamed] = ["busy.md", "BUSY.md"].map(|name| dir.path().join(name));
        fs::write(&busy, "x").unwrap();
        let rename = || rename_with(&operation(QUIETLY).unwrap(), &busy, "BUSY.md");
        let names = || -> Vec<String> {
            let entries = fs::read_dir(dir.path()).unwrap();
            entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
        };
        let in_use = fs::File::options().read(true).share_mode(0).open(&busy).unwrap();
        let answer = rename();
        assert!(answer.as_ref().ok().is_none_or(|to| *to == busy), "{answer:?}");
        assert_eq!(names(), ["busy.md"]);
        drop(in_use);
        assert_eq!(rename().unwrap(), renamed);
        assert_eq!(names(), ["BUSY.md"]);
    }

    #[test]
    fn a_name_that_means_another_file_to_windows_is_left_alone() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let exactly = |name: &str| PathBuf::from(format!(r"\\?\{}\{name}", dir.path().display()));
        for (name, other) in [("report.", "report"), ("a.txt ", "a.txt")] {
            fs::write(exactly(other), "other").unwrap();
            fs::write(exactly(name), "this").unwrap();
            let odd = vec![dir.path().join(name)];
            assert!(delete(&operation(FOF_NOCONFIRMATION.0 | FOF_SILENT.0).unwrap(), odd.clone()).is_err());
            assert!(rename(&odd[0], "renamed").is_err());
            assert!(data(&odd).is_err());
            assert_eq!(fs::read_to_string(exactly(other)).unwrap(), "other");
            assert_eq!(fs::read_to_string(exactly(name)).unwrap(), "this");
            fs::remove_file(exactly(name)).unwrap();
        }
        assert!(rename(&dir.path().join("report"), "nul").is_err());
        assert!(rename(&dir.path().join("report"), "report.").is_err());
        assert!(exactly("report").exists());
    }

    #[test]
    fn other_programs_get_every_file_from_wherever_it_is() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let files =
            [dir.path().join("a.txt"), dir.path().join("订单").join("b.txt"), dir.path().join("folder")];
        fs::create_dir(&files[2]).unwrap();
        fs::create_dir(files[1].parent().unwrap()).unwrap();
        fs::write(&files[0], "x").unwrap();
        fs::write(&files[1], "x").unwrap();
        let data = data(&files).unwrap();
        let key = |path: &PathBuf| crate::history::path_key(&path.canonicalize().unwrap());
        assert_eq!(
            paths_in(&data).iter().map(key).collect::<Vec<_>>(),
            files.iter().map(key).collect::<Vec<_>>()
        );
        assert!(super::data(&[dir.path().join("gone")]).is_err());
    }
}
