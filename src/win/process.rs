//! Running processes: where they are, who started them and, for a few of them, in which folder.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, IsWow64Process, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_BASIC_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    QueryFullProcessImageNameW,
};
use windows::core::{BOOL, PWSTR};

use super::launch::split_args;
use crate::capture::{ProcId, ProcInfo};

/// Asked for their arguments and folder even without a window.
const ASKED: [&str; 6] = ["claude.exe", "node.exe", "pwsh.exe", "powershell.exe", "cmd.exe", "bash.exe"];

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Handle> {
    unsafe { OpenProcess(access, false, pid) }.ok().map(Handle)
}

/// Arguments and folder are read for shells, Claude Code and `window_pids`; the rest is none of our business.
pub fn list_processes(window_pids: &[u32]) -> io::Result<Vec<ProcInfo>> {
    let mut list = Vec::new();
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe {
        let snapshot = Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        Process32FirstW(snapshot.0, &mut entry)?;
        loop {
            list.push(describe(&entry, window_pids));
            if Process32NextW(snapshot.0, &mut entry).is_err() {
                return Ok(list);
            }
        }
    }
}

fn describe(entry: &PROCESSENTRY32W, window_pids: &[u32]) -> ProcInfo {
    let end = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(entry.szExeFile.len());
    let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
    let pid = entry.th32ProcessID;
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
    let created = handle.as_ref().and_then(started).unwrap_or(0);
    let exe = handle.as_ref().and_then(path).unwrap_or_else(|| PathBuf::from(&name));
    let asked = window_pids.contains(&pid) || ASKED.iter().any(|asked| name.eq_ignore_ascii_case(asked));
    let (args, cwd) = asked.then(|| start_parameters(pid)).flatten().unzip();
    ProcInfo { id: ProcId { pid, created }, parent: entry.th32ParentProcessID, exe, args, cwd }
}

fn started(process: &Handle) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe { GetProcessTimes(process.0, created, exited, kernel, user).ok()? };
    Some((created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64)
}

fn path(process: &Handle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32_768];
    let mut length = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length)
            .ok()?;
    }
    Some(OsString::from_wide(&buffer[..length as usize]).into())
}

/// Arguments and current folder from the memory of a 64-bit process. The layout read here has been the same
/// since Windows Vista; whatever goes wrong only means that the process is left out.
fn start_parameters(pid: u32) -> Option<(Vec<String>, PathBuf)> {
    const PARAMETERS: usize = 0x20;
    const CURRENT_FOLDER: usize = 0x38;
    const COMMAND_LINE: usize = 0x70;
    let process = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    let mut basic = PROCESS_BASIC_INFORMATION::default();
    unsafe {
        let mut is_32_bit = BOOL(0);
        IsWow64Process(process.0, &mut is_32_bit).ok()?;
        if is_32_bit.as_bool() {
            return None;
        }
        NtQueryInformationProcess(
            process.0,
            ProcessBasicInformation,
            (&raw mut basic).cast(),
            size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
        .ok()
        .ok()?;
    }
    let parameters: usize = read(&process, basic.PebBaseAddress as usize + PARAMETERS)?;
    let folder = read_text(&process, parameters + CURRENT_FOLDER)?;
    let line = read_text(&process, parameters + COMMAND_LINE)?;
    Some((split_args(&line.to_string_lossy()), folder.into()))
}

/// `T` must be valid for any bit pattern.
fn read<T: Copy + Default>(process: &Handle, address: usize) -> Option<T> {
    let mut value = T::default();
    unsafe {
        ReadProcessMemory(process.0, address as _, (&raw mut value).cast(), size_of::<T>(), None).ok()?;
    }
    Some(value)
}

/// A `UNICODE_STRING`: length in bytes, capacity, padding, address.
fn read_text(process: &Handle, address: usize) -> Option<OsString> {
    let [length, _, _, _]: [u16; 4] = read(process, address)?;
    let text: usize = read(process, address + 8)?;
    let mut buffer = vec![0u16; length as usize / 2];
    unsafe {
        ReadProcessMemory(process.0, text as _, buffer.as_mut_ptr().cast(), length as usize, None).ok()?;
    }
    Some(OsString::from_wide(&buffer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn our_own_process_is_described_correctly() {
        let list = list_processes(&[]).unwrap();
        let me = list.iter().find(|p| p.id.pid == std::process::id()).unwrap();
        assert_eq!(me.exe, std::env::current_exe().unwrap());
        assert!(me.id.created > 0 && me.parent > 0);
        assert_eq!((&me.args, &me.cwd), (&None, &None));

        let list = list_processes(&[std::process::id()]).unwrap();
        let me = list.iter().find(|p| p.id.pid == std::process::id()).unwrap();
        assert_eq!(me.args.as_ref().unwrap()[1..], std::env::args().skip(1).collect::<Vec<_>>());
    }

    #[test]
    fn a_shell_is_asked_for_its_folder_and_arguments() {
        let dir = tempfile::Builder::new().prefix("中文 空格😀").tempdir().unwrap();
        let mut shell = Command::new("cmd")
            .args(["/d", "/k", "rem", "a b"])
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let info = list_processes(&[]).unwrap().into_iter().find(|p| p.id.pid == shell.id()).unwrap();
        shell.kill().unwrap();
        shell.wait().unwrap();
        let cwd: PathBuf = info.cwd.unwrap().components().collect();
        assert_eq!(cwd, dir.path());
        assert_eq!(info.args.unwrap()[1..], ["/d", "/k", "rem", "a b"]);
        assert_eq!(info.parent, std::process::id());
    }
}
