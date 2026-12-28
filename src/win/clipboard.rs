//! Copying text and files.

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY};
use windows::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES};
use windows::core::Result;

use super::files::check;

pub fn copy(owner: HWND, text: &str) -> Result<()> {
    let wide = text.encode_utf16().chain([0]);
    put(owner, &[(CF_UNICODETEXT.0.into(), wide.flat_map(u16::to_le_bytes).collect())])
}

/// They can be pasted in File Explorer and other programs, and stay where they are.
pub fn copy_files(owner: HWND, paths: &[PathBuf]) -> Result<()> {
    paths.iter().try_for_each(|path| check(path))?;
    let effect = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    let effect = (effect, DROPEFFECT_COPY.0.to_le_bytes().to_vec());
    put(owner, &[(CF_HDROP.0.into(), files(paths)), effect])
}

/// A list of files in the format `CF_HDROP`: a `DROPFILES` and what follows it.
pub(super) fn files(paths: &[PathBuf]) -> Vec<u8> {
    let start = size_of::<DROPFILES>() as u32;
    // where the names begin, a point that nobody needs, and that the names are not in an old encoding
    let head = [start, 0, 0, 0, 1].map(u32::to_le_bytes);
    let names = paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0])).chain([0]);
    head.into_iter().flatten().chain(names.flat_map(u16::to_le_bytes)).collect()
}

/// For another program, which gives it back.
pub(super) fn memory(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        GlobalLock(memory).cast::<u8>().copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(memory);
        Ok(memory)
    }
}

/// Each with its format.
fn put(owner: HWND, contents: &[(u32, Vec<u8>)]) -> Result<()> {
    unsafe {
        OpenClipboard(Some(owner))?;
        let copied = EmptyClipboard().and_then(|()| {
            contents.iter().try_for_each(|(format, bytes)| {
                // the clipboard owns the memory from here on
                SetClipboardData(*format, Some(HANDLE(memory(bytes)?.0))).map(drop)
            })
        });
        let _ = CloseClipboard();
        copied
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Shell::HDROP;

    use super::*;
    use crate::win::drop::paths_of;

    #[test]
    fn windows_reads_the_files_that_were_copied() {
        let paths = [r"E:\订单 系统\a.txt", r"C:\", r"D:\b"].map(PathBuf::from);
        assert_eq!(size_of::<DROPFILES>(), 20);
        // the clipboard of whoever runs the tests is left alone
        let copied = memory(&files(&paths)).unwrap();
        assert_eq!(unsafe { paths_of(HDROP(copied.0)) }, paths);
    }
}
