//! Thin wrappers over Win32. No decisions are made here.

pub mod account;
pub mod acl;
pub mod arrivals;
pub mod autostart;
pub mod clipboard;
pub mod confine;
pub mod console;
pub mod desktop;
pub mod drop;
pub mod embed;
pub mod files;
pub mod filter;
pub mod hotkey;
pub mod icon;
pub mod instance;
pub mod launch;
pub mod locale;
pub mod map;
pub mod menuentry;
pub mod pick;
pub mod pipe;
pub mod presence;
pub mod process;
pub mod proxy;
pub mod pty;
pub mod secret;
pub mod session;
pub mod shell;
pub mod shellmenu;
pub mod shortcut;
pub mod sound;
pub mod sqlite;
pub mod thumbnail;
pub mod time;
pub mod veil;
pub mod volume;
pub mod wheel;
pub mod window;

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;

use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::NtOpenFile;
use windows::Win32::Foundation::{HANDLE, OBJECT_ATTRIBUTE_FLAGS, RtlNtStatusToDosError, UNICODE_STRING};
use windows::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::core::{HSTRING, PWSTR};

use crate::capture::{Env, ProcInfo, RawState};
use crate::workspace::{self, Window};

/// COM for the current thread. Declare it before anything that uses it.
pub struct Com(());

impl Com {
    pub fn start() -> Self {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        Self(())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// The number Windows gives this error, whether or not it came wrapped as a result of COM.
pub fn error_code(error: &io::Error) -> u32 {
    const WRAPPED: u32 = 0x8007;
    let code = error.raw_os_error().unwrap_or_default() as u32;
    if code >> 16 == WRAPPED { code & 0xffff } else { code }
}

/// For what has no path of its own, and for what is in `root`, wherever that is by now.
fn open_in(
    root: Option<&File>,
    name: &HSTRING,
    access: u32,
    flags: OBJECT_ATTRIBUTE_FLAGS,
    options: u32,
) -> io::Result<File> {
    let size = (name.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING { Length: size, MaximumLength: size, Buffer: PWSTR(name.as_ptr().cast_mut()) };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.map(|root| HANDLE(root.as_raw_handle())).unwrap_or_default(),
        ObjectName: &name,
        Attributes: flags,
        ..Default::default()
    };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let mut handle = HANDLE::default();
    let mut status = IO_STATUS_BLOCK::default();
    unsafe {
        let result = NtOpenFile(&mut handle, access, &attributes, &mut status, share.0, options);
        if result.is_err() {
            return Err(io::Error::from_raw_os_error(RtlNtStatusToDosError(result) as i32));
        }
        Ok(File::from_raw_handle(handle.0))
    }
}

/// Reading from it never takes long.
pub fn is_on_local_disk(path: &Path) -> bool {
    const DRIVE_FIXED: u32 = 3;
    let root = path.ancestors().last().unwrap_or(path);
    unsafe { GetDriveTypeW(&HSTRING::from(root.as_os_str())) == DRIVE_FIXED }
}

/// Letters that nothing uses, those that are free on most computers first.
pub fn free_drives() -> Vec<char> {
    let used = unsafe { GetLogicalDrives() };
    "WXYZVUTSRQP".chars().filter(|letter| used & (1 << (*letter as u32 - 'A' as u32)) == 0).collect()
}

/// Everything `capture::classify` needs. The calling thread needs COM.
pub fn capture() -> io::Result<RawState> {
    let window_pids = window::visible_window_pids();
    let procs = process::list_processes(&window_pids)?;
    Ok(RawState { window_pids, procs, folders: shell::open_folders() })
}

/// What could be part of a workspace, the uppermost window first, and everything that is running. `inside` are
/// windows that live in our own. These have no place, and those on another virtual desktop have none either.
/// The calling thread needs COM.
pub fn windows(inside: &[isize]) -> io::Result<(Vec<Window>, Vec<ProcInfo>)> {
    let all = window::terminal_windows(inside);
    let pids: Vec<u32> = all.iter().map(|window| window.pid).collect();
    let procs = process::list_processes(&pids)?;
    let mut found = workspace::windows(&all, &shell::folder_windows(), &procs, &Env::current());
    for Window { id, item } in &mut found {
        let is_here = !inside.contains(id) && window::is_on_this_desktop(*id);
        item.place = if is_here { window::place_of(*id) } else { None };
    }
    Ok((found, procs))
}
