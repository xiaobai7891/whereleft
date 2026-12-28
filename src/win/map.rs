//! A file that is read like memory. Only the parts that are looked at come from the disk, and Windows can take
//! them back at any time.

use std::fs::File;
use std::io;
use std::ops::Deref;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY,
    UnmapViewOfFile,
};

pub struct Map {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: usize,
    /// Nobody can write to it while this is open.
    _file: File,
}

// it never changes
unsafe impl Send for Map {}
unsafe impl Sync for Map {}

impl Map {
    /// An empty file is an error.
    pub fn open(path: &Path) -> io::Result<Self> {
        let share = FILE_SHARE_READ | FILE_SHARE_DELETE;
        let file = File::options().read(true).share_mode(share.0).open(path)?;
        let size = file.metadata()?.len() as usize;
        let view = unsafe {
            let handle = HANDLE(file.as_raw_handle());
            let mapping = CreateFileMappingW(handle, None, PAGE_READONLY, 0, 0, None)?;
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size);
            let error = io::Error::last_os_error();
            // the view keeps it
            let _ = CloseHandle(mapping);
            if view.Value.is_null() {
                return Err(error);
            }
            view
        };
        Ok(Self { view, size, _file: file })
    }
}

impl Deref for Map {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), self.size) }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_like_memory_and_nobody_can_change_it_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        std::fs::write(&path, b"12345678").unwrap();
        let map = Map::open(&path).unwrap();
        assert_eq!(&map[..], b"12345678");
        assert_eq!(map.as_ptr() as usize % 8, 0);
        assert!(std::fs::write(&path, b"").is_err());
        drop(map);
        std::fs::write(&path, b"").unwrap();
        assert!(Map::open(&path).is_err());
    }
}
