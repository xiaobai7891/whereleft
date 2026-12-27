//! A console without a window. Windows can make one itself, but the one that comes with Windows 10 swallows what
//! programs say about the mouse and about pasted text, and Windows 11 refuses to. Microsoft has a newer one for other
//! programs to bring along, and this starts it the way its own library does (`winconpty.cpp` in microsoft/terminal).

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Wdk::Storage::FileSystem::FILE_SYNCHRONOUS_IO_NONALERT;
use windows::Win32::Foundation::{
    CloseHandle, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE, HANDLE, HANDLE_FLAG_INHERIT, OBJ_CASE_INSENSITIVE,
    OBJ_INHERIT, SetHandleInformation,
};
use windows::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows::Win32::System::Console::{
    COORD, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR, ResizePseudoConsole,
};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW,
};
use windows::core::{HSTRING, Owned, PWSTR};

use super::confine::Attributes;
use super::launch::command_line;
use super::{open_in, pipe};
use crate::relay::Size;

pub const HOST: &str = "OpenConsole.exe";
/// 1.25.261109001 of the package Microsoft.Windows.Console.ConPTY. Those from 1.25.261218001 on do not let programs
/// with a restricted token write to the input of their console, which makes Git Bash hang.
pub const PROGRAM: &[u8] = include_bytes!("../../assets/OpenConsole.exe");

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
    // of the driver for consoles
    let (server, reference) = (HSTRING::from(r"\Device\ConDrv\Server"), HSTRING::from(r"\Reference"));
    let server = open_in(None, &server, GENERIC_ALL.0, OBJ_CASE_INSENSITIVE | OBJ_INHERIT, 0)?;
    let access = GENERIC_READ.0 | GENERIC_WRITE.0 | SYNCHRONIZE.0;
    let options = FILE_SYNCHRONOUS_IO_NONALERT.0;
    let reference = open_in(Some(&server), &reference, access, OBJ_CASE_INSENSITIVE, options)?;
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

fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn keep(file: File) -> HANDLE {
    let handle = raw(&file);
    std::mem::forget(file);
    handle
}
