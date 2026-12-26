//! A console without a window. Windows can make one itself, but the one that comes with Windows 10 swallows what
//! programs say about the mouse and about pasted text. Windows Terminal brings a newer one, and this starts it the
//! way its own library does (`winconpty.cpp` in microsoft/terminal).

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};

use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{FILE_SYNCHRONOUS_IO_NONALERT, NtOpenFile};
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, OBJ_CASE_INSENSITIVE,
    OBJ_INHERIT, OBJECT_ATTRIBUTE_FLAGS, SetHandleInformation, UNICODE_STRING,
};
use windows::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, SYNCHRONIZE,
};
use windows::Win32::Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily};
use windows::Win32::System::Console::{
    COORD, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR, ResizePseudoConsole,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW,
};
use windows::core::{HSTRING, Owned, PWSTR};

use super::confine::Attributes;
use super::launch::command_line;
use super::pipe;
use crate::relay::Size;

/// The file in the folder of Windows Terminal.
pub const HOST: &str = "OpenConsole.exe";

pub enum Pty {
    System(Owned<HPCON>),
    Own { signal: File, parts: Box<Parts> },
}

/// Windows reads the second one from here when a program is started inside.
#[repr(C)]
pub struct Parts {
    signal: HANDLE,
    reference: HANDLE,
    process: HANDLE,
}

// handles are numbers
unsafe impl Send for Parts {}
unsafe impl Sync for Parts {}

impl Drop for Parts {
    fn drop(&mut self) {
        // the first one belongs to the file
        for handle in [self.reference, self.process] {
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

impl Pty {
    /// It asks the terminal where on the screen it begins, and waits for the answer.
    pub fn new(host: Option<&Path>, size: Size, keys: &File, screen: &File) -> io::Result<Self> {
        if let Some(host) = host {
            return start(host, size, keys, screen);
        }
        let size = COORD { X: size.0, Y: size.1 };
        let console =
            unsafe { CreatePseudoConsole(size, raw(keys), raw(screen), PSEUDOCONSOLE_INHERIT_CURSOR) }?;
        Ok(Self::System(unsafe { Owned::new(console) }))
    }

    /// For the attribute of the program that is to run inside.
    pub fn as_ptr(&self) -> *const c_void {
        match self {
            Self::System(console) => console.0 as *const c_void,
            Self::Own { parts, .. } => (&raw const **parts).cast(),
        }
    }

    pub fn resize(&self, size: Size) {
        const RESIZE: u16 = 8;
        match self {
            Self::System(console) => {
                let _ = unsafe { ResizePseudoConsole(**console, COORD { X: size.0, Y: size.1 }) };
            }
            Self::Own { signal, .. } => {
                let packet = [RESIZE, size.0 as u16, size.1 as u16].map(u16::to_le_bytes).concat();
                let _ = (&*signal).write_all(&packet);
            }
        }
    }
}

fn start(host: &Path, size: Size, keys: &File, screen: &File) -> io::Result<Pty> {
    let server = open(None, r"\Device\ConDrv\Server", GENERIC_ALL.0, OBJ_INHERIT, 0)?;
    let access = GENERIC_READ.0 | GENERIC_WRITE.0 | SYNCHRONIZE.0;
    let options = FILE_SYNCHRONOUS_IO_NONALERT.0;
    let reference = open(Some(&server), r"\Reference", access, OBJECT_ATTRIBUTE_FLAGS::default(), options)?;
    let (theirs, signal) = pipe::pair()?;
    let inherited = [&server, keys, screen, &theirs].map(raw);
    for handle in inherited {
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }?;
    }

    let numbers = [("--signal", &theirs), ("--server", &server)]
        .map(|(name, file)| [name.to_string(), format!("{:#x}", file.as_raw_handle() as usize)]);
    let size = [("--width", size.0), ("--height", size.1)].map(|(name, n)| [name.to_string(), n.to_string()]);
    let start = ["--headless", "--inheritcursor"].map(String::from);
    let args = [start.to_vec(), size.concat(), numbers.concat()].concat();
    // it reads its arguments without taking quotes away
    let mut line: Vec<u16> = command_line(host.as_os_str(), &[]);
    line.pop();
    line.extend(format!(" {}\0", args.join(" ")).encode_utf16());

    let attributes = Attributes::new(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        inherited.as_ptr().cast(),
        size_of_val(&inherited),
    )?;
    let startup = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: raw(keys),
            hStdOutput: raw(screen),
            hStdError: raw(screen),
            ..Default::default()
        },
        lpAttributeList: attributes.list(),
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            &HSTRING::from(host.as_os_str()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            None,
            None,
            &startup.StartupInfo,
            &mut process,
        )?;
        let _ = CloseHandle(process.hThread);
    }
    let parts = Parts { signal: raw(&signal), reference: keep(reference), process: process.hProcess };
    Ok(Pty::Own { signal, parts: Box::new(parts) })
}

/// Something of the driver for consoles.
fn open(
    root: Option<&File>,
    path: &str,
    access: u32,
    flags: OBJECT_ATTRIBUTE_FLAGS,
    options: u32,
) -> io::Result<File> {
    let path = HSTRING::from(path);
    let size = (path.len() * size_of::<u16>()) as u16;
    let name = UNICODE_STRING { Length: size, MaximumLength: size, Buffer: PWSTR(path.as_ptr().cast_mut()) };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root.map(raw).unwrap_or_default(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | flags,
        ..Default::default()
    };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let mut handle = HANDLE::default();
    let mut status = IO_STATUS_BLOCK::default();
    unsafe {
        NtOpenFile(&mut handle, access, &attributes, &mut status, share.0, options).ok()?;
        Ok(File::from_raw_handle(handle.0))
    }
}

fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn keep(file: File) -> HANDLE {
    let handle = raw(&file);
    std::mem::forget(file);
    handle
}

/// Where Windows Terminal is, if it was installed the usual way.
pub fn terminal_dir() -> Option<PathBuf> {
    const FAMILIES: [&str; 2] =
        ["Microsoft.WindowsTerminal_8wekyb3d8bbwe", "Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe"];
    FAMILIES.iter().find_map(|family| package_dir(family))
}

fn package_dir(family: &str) -> Option<PathBuf> {
    let family = HSTRING::from(family);
    let (mut count, mut length) = (0, 0);
    unsafe {
        // the first call only tells how many there are
        let _ = GetPackagesByPackageFamily(&family, &mut count, None, &mut length, None);
        let mut names = vec![PWSTR::null(); count as usize];
        let mut text = vec![0u16; length as usize];
        let (names_out, text_out) = (names.as_mut_ptr(), PWSTR(text.as_mut_ptr()));
        let found =
            GetPackagesByPackageFamily(&family, &mut count, Some(names_out), &mut length, Some(text_out));
        found.ok().ok()?;
        let mut path = [0u16; 1024];
        let mut size = path.len() as u32;
        GetPackagePathByFullName(*names.first()?, &mut size, Some(PWSTR(path.as_mut_ptr()))).ok().ok()?;
        Some(String::from_utf16_lossy(&path[..(size as usize).checked_sub(1)?]).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_that_is_not_there_has_no_folder() {
        assert_eq!(package_dir("nope_8wekyb3d8bbwe"), None);
        // where it is installed, the console is in the same folder
        assert!(terminal_dir().is_none_or(|dir| dir.join(HOST).is_file()));
    }
}
