//! Connections to a program that runs under another account.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle};

use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND, PIPE_ACCESS_OUTBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, CreatePipe, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS,
};
use windows::core::HSTRING;

use super::acl::Descriptor;
use super::error_code;

const BUFFER: u32 = 65536;

fn path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// One direction, from here or to here. Only the user and `other` can open it.
pub fn listen(name: &str, is_outgoing: bool, user: &str, other: &str) -> io::Result<File> {
    let direction = if is_outgoing { PIPE_ACCESS_OUTBOUND } else { PIPE_ACCESS_INBOUND };
    let descriptor = Descriptor::parse(&format!("D:P(A;;GRGW;;;{other})(A;;GA;;;{user})"))?;
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.as_ptr().0,
        ..Default::default()
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(path(name)),
            direction | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            Some(&security),
        )
    };
    if pipe.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(pipe.0) })
}

/// Waits until the other side is there, and makes sure that it is this process.
pub fn accept(pipe: &File, process: u32) -> io::Result<()> {
    let handle = HANDLE(pipe.as_raw_handle());
    let mut client = 0;
    unsafe {
        if let Err(error) = ConnectNamedPipe(handle, None).map_err(io::Error::from)
            && error_code(&error) != ERROR_PIPE_CONNECTED.0
        {
            return Err(error);
        }
        GetNamedPipeClientProcessId(handle, &mut client)?;
    }
    if client == process { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
}

pub fn connect(name: &str, is_outgoing: bool) -> io::Result<File> {
    OpenOptions::new().read(!is_outgoing).write(is_outgoing).open(path(name))
}

/// Within this process. What is written to the second comes out of the first.
pub fn pair() -> io::Result<(File, File)> {
    let (mut from, mut to) = (HANDLE::default(), HANDLE::default());
    unsafe {
        CreatePipe(&mut from, &mut to, None, 0)?;
        Ok((File::from_raw_handle(from.0), File::from_raw_handle(to.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::account::current_user;
    use std::io::{Read, Write};

    #[test]
    fn only_the_process_that_is_expected_is_let_in() {
        let me = current_user().unwrap();
        let name = format!("whereleft-test-{}", std::process::id());
        for (process, is_expected) in [(std::process::id(), true), (4, false)] {
            let mut pipe = listen(&name, false, &me, &me).unwrap();
            // the name is taken: nobody else can wait there
            assert!(listen(&name, false, &me, &me).is_err());
            let mut other = connect(&name, true).unwrap();
            assert_eq!(accept(&pipe, process).is_ok(), is_expected);
            other.write_all(b"hello").unwrap();
            drop(other);
            let mut text = String::new();
            // the end of the other side is the end of the text
            let _ = pipe.read_to_string(&mut text);
            assert_eq!(text, "hello");
        }
    }

    #[test]
    fn a_pair_is_connected() {
        let (mut from, mut to) = pair().unwrap();
        to.write_all(b"x").unwrap();
        drop(to);
        let mut text = String::new();
        from.read_to_string(&mut text).unwrap();
        assert_eq!(text, "x");
    }
}
