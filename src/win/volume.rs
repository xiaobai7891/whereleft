//! What is in the folders of a drive, and in which of them something has changed. Windows gives an administrator
//! more than this, and faster ways to it, but nobody has to be one here.

use std::fs::{self, File};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_ID_DESCRIPTOR,
    FILE_ID_DESCRIPTOR_0, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdBothDirectoryInfo, FileIdType, GetDriveTypeW, GetFileInformationByHandle,
    GetFileInformationByHandleEx, GetLogicalDrives, GetVolumeInformationW, OpenFileById, QueryDosDeviceW,
    SYNCHRONIZE,
};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    CREATE_USN_JOURNAL_DATA, FSCTL_CREATE_USN_JOURNAL, FSCTL_QUERY_USN_JOURNAL,
    FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
    USN_REASON_BASIC_INFO_CHANGE, USN_REASON_DATA_EXTEND, USN_REASON_DATA_OVERWRITE,
    USN_REASON_DATA_TRUNCATION, USN_REASON_FILE_CREATE, USN_REASON_FILE_DELETE, USN_REASON_HARD_LINK_CHANGE,
    USN_REASON_RENAME_NEW_NAME, USN_REASON_RENAME_OLD_NAME, USN_REASON_REPARSE_POINT_CHANGE,
    USN_REASON_SECURITY_CHANGE, USN_RECORD_V2,
};
use windows::core::HSTRING;

use super::{error_code, is_on_local_disk, launch};

/// Everything that can change what a folder lists.
const REASONS: u32 = USN_REASON_BASIC_INFO_CHANGE
    | USN_REASON_DATA_EXTEND
    | USN_REASON_DATA_OVERWRITE
    | USN_REASON_DATA_TRUNCATION
    | USN_REASON_FILE_CREATE
    | USN_REASON_FILE_DELETE
    | USN_REASON_HARD_LINK_CHANGE
    | USN_REASON_RENAME_NEW_NAME
    | USN_REASON_RENAME_OLD_NAME
    | USN_REASON_REPARSE_POINT_CHANGE
    | USN_REASON_SECURITY_CHANGE;
/// In a reparse tag: it stands for something that is somewhere else.
const NAME_SURROGATE: u32 = 0x2000_0000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drive {
    pub letter: char,
    /// Of the file system on it.
    pub serial: u32,
}

/// Those that are built in and keep a journal of their changes.
pub fn drives() -> Vec<Drive> {
    letters().filter_map(drive).collect()
}

fn letters() -> impl Iterator<Item = char> {
    let used = unsafe { GetLogicalDrives() };
    ('A'..='Z').filter(move |letter| used & 1 << (*letter as u32 - 'A' as u32) != 0)
}

fn drive(letter: char) -> Option<Drive> {
    let root = HSTRING::from(format!(r"{letter}:\"));
    let (mut serial, mut system) = (0, [0; 16]);
    if !is_on_local_disk(Path::new(&root.to_os_string())) || is_substitute(letter) {
        return None;
    }
    unsafe { GetVolumeInformationW(&root, None, Some(&mut serial), None, None, Some(&mut system)).ok()? };
    let system = String::from_utf16_lossy(&system);
    (system.trim_end_matches('\0') == "NTFS").then_some(Drive { letter, serial })
}

/// A place that keeps no journal, and that the user has added: a stick, or a folder on the network.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outside {
    pub path: PathBuf,
    /// Of the file system it is on, which can have another letter the next time. 0 on the network.
    pub serial: u32,
}

impl Outside {
    pub fn new(path: PathBuf) -> Self {
        let serial = letter_of(&path).and_then(serial_of).unwrap_or(0);
        Self { path, serial }
    }

    /// Where it is now, if it is there. On the network it can take long to find out.
    pub fn locate(&self) -> Option<PathBuf> {
        // no questions about drives without a disk
        let _ = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, None) };
        let mut path = self.path.clone();
        if let Some(letter) = letter_of(&path).filter(|_| self.serial != 0) {
            let others = letters().filter(|other| *other != letter);
            let is_it = |letter: &char| serial_of(*letter) == Some(self.serial);
            let now = [letter].into_iter().chain(others).find(is_it)?;
            path = format!(r"{now}:\").into();
            path.extend(self.path.components().skip(2));
        }
        fs::read_dir(&path).is_ok().then_some(path)
    }
}

/// Whether everything there is found without being added.
pub fn has_journal(path: &Path) -> bool {
    letter_of(path).and_then(drive).is_some()
}

fn letter_of(path: &Path) -> Option<char> {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return None };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => Some(letter.to_ascii_uppercase().into()),
        _ => None,
    }
}

/// Whether this letter stands for something on the network.
pub fn is_remote(letter: char) -> bool {
    const DRIVE_REMOTE: u32 = 4;
    unsafe { GetDriveTypeW(&HSTRING::from(format!(r"{letter}:\"))) == DRIVE_REMOTE }
}

/// Of the file system on a drive that is not on the network.
fn serial_of(letter: char) -> Option<u32> {
    let (root, mut serial) = (HSTRING::from(format!(r"{letter}:\")), 0);
    if is_remote(letter) {
        return None;
    }
    unsafe { GetVolumeInformationW(&root, None, Some(&mut serial), None, None, None).ok()? };
    Some(serial)
}

/// Followed by the letters, for the copy of the program that is started as administrator.
pub const TASK: &str = "--keep-journals";

/// Has Windows note what changes on these drives from now on, for every program. Takes an administrator, so the
/// user may be asked. The calling thread needs COM.
pub fn keep_journals(letters: &[char]) -> io::Result<()> {
    if launch::is_admin() {
        return letters.iter().try_for_each(|letter| keep_journal(*letter));
    }
    match launch::run_as_admin(&[TASK.into(), letters.iter().collect()])? {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

/// The exit code of the copy that was started as administrator.
pub fn run_task(letters: &str) -> i32 {
    let letters: Vec<char> = letters.chars().filter(char::is_ascii_uppercase).collect();
    let kept = launch::is_admin().then(|| keep_journals(&letters));
    match kept {
        Some(Ok(())) => 0,
        Some(Err(error)) => error_code(&error) as i32,
        None => ERROR_ACCESS_DENIED.0 as i32,
    }
}

fn keep_journal(letter: char) -> io::Result<()> {
    // what Windows uses for its own drive
    let size = CREATE_USN_JOURNAL_DATA { MaximumSize: 32 << 20, AllocationDelta: 8 << 20 };
    let share = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;
    let drive = File::options().read(true).write(true).share_mode(share).open(format!(r"\\.\{letter}:"))?;
    unsafe { ask(&drive, FSCTL_CREATE_USN_JOURNAL, Some(&size), std::ptr::null_mut(), 0)? };
    Ok(())
}

/// It only stands for a folder on another drive.
fn is_substitute(letter: char) -> bool {
    let mut target = [0; 260];
    unsafe { QueryDosDeviceW(&HSTRING::from(format!("{letter}:")), Some(&mut target)) };
    String::from_utf16_lossy(&target).starts_with(r"\??\")
}

/// `out` has room for `size` bytes. Returns how many of them have been written.
unsafe fn ask<T>(
    file: &File,
    code: u32,
    question: Option<&T>,
    out: *mut u8,
    size: usize,
) -> io::Result<usize> {
    let mut written = 0;
    let length = question.map_or(0, |question| size_of_val(question) as u32);
    let question = question.map(|question| (&raw const *question).cast());
    unsafe {
        let out = Some(out.cast());
        DeviceIoControl(handle(file), code, question, length, out, size as u32, Some(&mut written), None)?;
    }
    Ok(written as usize)
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

/// Something in a folder.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    pub name: &'a [u16],
    /// Nothing else on the drive has it, not even later.
    pub id: u64,
    pub is_dir: bool,
    /// It stands for something that is somewhere else.
    pub is_link: bool,
    pub size: u64,
    /// When it was changed, in seconds since 2000.
    pub time: u32,
}

/// Room for a part of what is in a folder.
pub struct Buffer(Vec<u64>);

impl Default for Buffer {
    fn default() -> Self {
        Self(vec![0; 8 << 10])
    }
}

impl Buffer {
    fn size(&self) -> usize {
        self.0.len() * size_of::<u64>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Journal {
    /// Another one means that it was started anew.
    pub id: u64,
    /// Everything before this is forgotten.
    pub first: i64,
    pub next: i64,
    /// So much is remembered at least.
    pub size: u64,
}

/// Any folder, through which every other one on its drive can be reached.
pub struct Root(File);

impl Root {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let access = FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0;
        let folder = File::options()
            .access_mode(access)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(dir)?;
        Ok(Self(folder))
    }

    pub fn id(&self) -> io::Result<u64> {
        let mut about = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle(&self.0), &mut about)? };
        Ok(u64::from(about.nFileIndexHigh) << 32 | u64::from(about.nFileIndexLow))
    }

    /// Returns when the folder itself was changed, as in `Found::time`; 0 for the one at the top of a drive.
    /// Nothing is fetched from the cloud for this.
    pub fn list(&self, id: u64, buffer: &mut Buffer, mut each: impl FnMut(Found)) -> io::Result<u32> {
        let wanted = FILE_ID_DESCRIPTOR {
            dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
        };
        let folder = unsafe {
            let access = FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0;
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
            File::from_raw_handle(OpenFileById(handle(&self.0), &wanted, access, share, None, flags)?.0)
        };
        let mut own = 0;
        loop {
            let (out, size) = (buffer.0.as_mut_ptr(), buffer.size());
            let read = unsafe {
                GetFileInformationByHandleEx(
                    handle(&folder),
                    FileIdBothDirectoryInfo,
                    out.cast(),
                    size as u32,
                )
            };
            match read {
                Ok(()) => {}
                Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(own),
                Err(error) => return Err(error.into()),
            }
            let mut at = 0;
            loop {
                // Windows keeps each of them inside of the buffer and where a number of 8 bytes may be
                let info = unsafe { &*out.cast::<u8>().add(at).cast::<FILE_ID_BOTH_DIR_INFO>() };
                let name = unsafe {
                    std::slice::from_raw_parts(info.FileName.as_ptr(), info.FileNameLength as usize / 2)
                };
                const DOT: u16 = b'.' as u16;
                match name {
                    [DOT] => own = seconds(info.LastWriteTime),
                    [DOT, DOT] => {}
                    _ => {
                        let has = |attribute: u32| info.FileAttributes & attribute != 0;
                        // for these the field holds the tag
                        let is_link =
                            has(FILE_ATTRIBUTE_REPARSE_POINT.0) && info.EaSize & NAME_SURROGATE != 0;
                        each(Found {
                            name,
                            id: info.FileId as u64,
                            is_dir: has(FILE_ATTRIBUTE_DIRECTORY.0),
                            is_link,
                            size: info.EndOfFile as u64,
                            time: seconds(info.LastWriteTime),
                        });
                    }
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                at += info.NextEntryOffset as usize;
            }
        }
    }

    pub fn journal(&self) -> io::Result<Journal> {
        let mut data = USN_JOURNAL_DATA_V0::default();
        let size = size_of_val(&data);
        unsafe { ask(&self.0, FSCTL_QUERY_USN_JOURNAL, None::<&()>, (&raw mut data).cast(), size)? };
        let USN_JOURNAL_DATA_V0 {
            UsnJournalID: id, FirstUsn: first, NextUsn: next, MaximumSize: size, ..
        } = data;
        Ok(Journal { id, first, next, size })
    }

    /// Tells the number of every folder in which something was changed since `from`, some of them many times.
    /// Returns where to go on the next time. An error means that nobody knows what has changed.
    pub fn changes(
        &self,
        journal: &Journal,
        from: i64,
        buffer: &mut Buffer,
        mut each: impl FnMut(u64),
    ) -> io::Result<i64> {
        let mut question = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: from,
            ReasonMask: REASONS,
            UsnJournalID: journal.id,
            ..Default::default()
        };
        while question.StartUsn < journal.next {
            const NEXT: usize = size_of::<i64>();
            let (out, size) = (buffer.0.as_mut_ptr().cast::<u8>(), buffer.size());
            let end =
                unsafe { ask(&self.0, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, Some(&question), out, size)? };
            let next = buffer.0[0] as i64;
            if end < NEXT || next <= question.StartUsn {
                break;
            }
            question.StartUsn = next;
            let mut at = NEXT;
            while at + size_of::<USN_RECORD_V2>() <= end {
                let record = unsafe { &*out.add(at).cast::<USN_RECORD_V2>() };
                each(record.ParentFileReferenceNumber);
                at += (record.RecordLength as usize).max(8);
            }
        }
        Ok(question.StartUsn)
    }
}

/// From the 100 nanoseconds since 1601 that Windows counts to seconds since 2000.
pub fn seconds(time: i64) -> u32 {
    const UNTIL_2000: i64 = 12_591_158_400;
    (time / 10_000_000 - UNTIL_2000).clamp(0, u32::MAX.into()) as u32
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::MetadataExt;
    use std::process::Command;

    use windows::Win32::Foundation::{ERROR_JOURNAL_ENTRY_DELETED, ERROR_JOURNAL_NOT_ACTIVE};

    use super::*;
    use crate::win::error_code;

    fn listed(dir: &Path) -> BTreeMap<OsString, (bool, bool, u64, u32)> {
        let root = Root::open(dir).unwrap();
        let mut found = BTreeMap::new();
        root.list(root.id().unwrap(), &mut Buffer::default(), |f| {
            found.insert(OsString::from_wide(f.name), (f.is_dir, f.is_link, f.size, f.time));
        })
        .unwrap();
        found
    }

    fn expected(dir: &Path) -> BTreeMap<OsString, (bool, bool, u64, u32)> {
        let entries = fs::read_dir(dir).unwrap().map(|entry| {
            let entry = entry.unwrap();
            let about = entry.metadata().unwrap();
            let time = seconds(about.last_write_time() as i64);
            (entry.file_name(), (about.is_dir(), false, about.len(), time))
        });
        entries.collect()
    }

    #[test]
    fn a_folder_lists_what_is_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let unpaired = OsString::from_wide(&[0x61, 0xd800, 0x62]);
        fs::create_dir(dir.path().join("订单系统")).unwrap();
        for (name, size) in [("a.txt".into(), 3), ("图片 🎉.png".into(), 70_000), (unpaired, 0)] {
            fs::write(dir.path().join::<OsString>(name), vec![b'x'; size]).unwrap();
        }
        let found = listed(dir.path());
        assert_eq!(found, expected(dir.path()));
        assert_eq!(found.len(), 4);
    }

    #[test]
    fn a_folder_with_more_than_fits_into_the_buffer_is_listed_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..3_000 {
            fs::write(dir.path().join(format!("a file with a rather long name {i:05}")), "").unwrap();
        }
        assert_eq!(listed(dir.path()).len(), 3_000);
    }

    #[test]
    fn a_folder_knows_when_it_was_changed() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join("a"), "").unwrap();
        let root = Root::open(&inner).unwrap();
        let time = root.list(root.id().unwrap(), &mut Buffer::default(), |_| {}).unwrap();
        assert_eq!(time, seconds(fs::metadata(&inner).unwrap().last_write_time() as i64));
    }

    #[test]
    fn links_to_other_folders_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let (target, link) = (dir.path().join("target"), dir.path().join("link"));
        fs::create_dir(&target).unwrap();
        let made = Command::new("cmd").args(["/c", "mklink", "/J"]).args([&link, &target]).output().unwrap();
        assert!(made.status.success());
        let found = listed(dir.path());
        assert_eq!((found[&OsString::from("target")].1, found[&OsString::from("link")].1), (false, true));
        // it is not followed either when it is asked for itself
        fs::write(target.join("a"), "").unwrap();
        let root = Root::open(dir.path()).unwrap();
        let mut id = 0;
        let mut buffer = Buffer::default();
        root.list(root.id().unwrap(), &mut buffer, |f| {
            if f.is_link {
                id = f.id;
            }
        })
        .unwrap();
        let mut inside = 0;
        let _ = root.list(id, &mut buffer, |_| inside += 1);
        assert_eq!(inside, 0);
    }

    #[test]
    fn a_folder_that_is_gone_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        fs::create_dir(&inner).unwrap();
        let id = Root::open(&inner).unwrap().id().unwrap();
        let root = Root::open(dir.path()).unwrap();
        let mut buffer = Buffer::default();
        assert!(root.list(id, &mut buffer, |_| {}).is_ok());
        fs::remove_dir(&inner).unwrap();
        assert!(root.list(id, &mut buffer, |_| {}).is_err());
    }

    /// `None` on a drive that does not keep one.
    fn journal(root: &Root) -> Option<Journal> {
        match root.journal() {
            Err(error) if error_code(&error) == ERROR_JOURNAL_NOT_ACTIVE.0 => None,
            journal => Some(journal.unwrap()),
        }
    }

    #[test]
    fn the_journal_says_in_which_folder_something_was_changed() {
        let dir = tempfile::tempdir().unwrap();
        let [one, two] = ["one", "two"].map(|name| dir.path().join(name));
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        fs::write(one.join("a"), "a").unwrap();
        let [one_id, two_id] = [&one, &two].map(|dir| Root::open(dir).unwrap().id().unwrap());
        let root = Root::open(dir.path()).unwrap();
        let mut buffer = Buffer::default();
        let Some(start) = journal(&root) else { return };
        let mut from = start.next;
        let mut changed = |act: &dyn Fn()| {
            act();
            let mut found = vec![];
            let now = root.journal().unwrap();
            from = root.changes(&now, from, &mut buffer, |id| found.push(id)).unwrap();
            [one_id, two_id].map(|id| found.contains(&id))
        };
        assert_eq!(changed(&|| {}), [false, false]);
        assert_eq!(changed(&|| fs::write(one.join("a"), "longer").unwrap()), [true, false]);
        assert_eq!(changed(&|| fs::write(two.join("b"), "").unwrap()), [false, true]);
        assert_eq!(changed(&|| fs::rename(one.join("a"), two.join("a")).unwrap()), [true, true]);
        assert_eq!(changed(&|| fs::remove_file(two.join("a")).unwrap()), [false, true]);
        assert_eq!(changed(&|| fs::create_dir(one.join("new")).unwrap()), [true, false]);
    }

    #[test]
    fn what_the_journal_has_forgotten_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::open(dir.path()).unwrap();
        let mut buffer = Buffer::default();
        let Some(journal) = journal(&root) else { return };
        let another = Journal { id: journal.id ^ 1, ..journal };
        assert!(root.changes(&another, journal.first, &mut buffer, |_| {}).is_err());
        if journal.first > 0 {
            let error = root.changes(&journal, 1, &mut buffer, |_| {}).unwrap_err();
            assert_eq!(error_code(&error), ERROR_JOURNAL_ENTRY_DELETED.0);
        }
    }

    #[test]
    fn the_drive_with_windows_on_it_is_found() {
        let system = std::env::var("SystemDrive").unwrap();
        let drives = drives();
        assert!(drives.iter().any(|drive| system.starts_with(drive.letter)), "{drives:?}");
        assert!(drives.iter().all(|drive| drive.serial != 0));
    }

    #[test]
    fn times_are_counted_from_the_year_2000() {
        assert_eq!(seconds(125_911_584_000_000_000), 0);
        assert_eq!(seconds(125_911_584_010_000_000), 1);
        assert_eq!((seconds(0), seconds(-1), seconds(i64::MAX)), (0, 0, u32::MAX));
    }
}
