//! Running processes: where they are, who started them and, for a few of them, in which folder.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, UNICODE_STRING, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, IsWow64Process, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_BASIC_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_VM_READ, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::{BOOL, PWSTR};

use super::launch::split_args;
use crate::capture::{ProcId, ProcInfo, place_isolated, shows_isolated};

/// Asked for their arguments even without a window, and the only ones asked for their folder.
const IN_FOLDER: [&str; 9] = [
    "claude.exe",
    "codex.exe",
    "agy.exe",
    "node.exe",
    "pwsh.exe",
    "powershell.exe",
    "cmd.exe",
    "bash.exe",
    // isolated terminals
    "whereleft.exe",
];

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

/// Arguments are read for shells, coding agents and `window_pids`, folders for the first two only. The rest is
/// none of our business.
pub fn list_processes(window_pids: &[u32]) -> io::Result<Vec<ProcInfo>> {
    let mut list = Vec::new();
    for_each(|entry| list.push(describe(entry, window_pids)))?;
    place_isolated(&mut list);
    Ok(list)
}

/// A single process with its arguments, but without its folder. Much cheaper than the full list.
pub fn look_at(pid: u32) -> Option<ProcInfo> {
    let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let id = ProcId { pid, created: started(&process)? };
    let parent = basic(&process)?.InheritedFromUniqueProcessId as u32;
    Some(ProcInfo { id, parent, exe: path(&process)?, args: arguments(&process), cwd: None, seen: None })
}

/// Where the isolated terminal is that this process runs in.
pub fn isolated_folder(id: ProcId) -> Option<PathBuf> {
    let mut process = look_at(id.pid).filter(|process| process.id == id)?;
    let mut terminal = None;
    for _ in 0..64 {
        if shows_isolated(&process) {
            terminal = Some(process.id.pid);
        }
        let is_older = |parent: &ProcInfo| parent.id.created <= process.id.created;
        let Some(parent) = look_at(process.parent).filter(is_older) else { break };
        process = parent;
    }
    current_folder(terminal?)
}

/// The values of these environment variables, as they were when the process was started. The others are not
/// kept.
pub fn variables(pid: u32, names: &[&str]) -> Vec<Option<String>> {
    const ENVIRONMENT: usize = 0x80;
    const SIZE: usize = 0x3f0;
    /// Windows has no limit of its own, but nobody has that many.
    const MOST: usize = 1 << 20;
    let read_all = || {
        let (process, parameters) = parameters(pid)?;
        let address: usize = read(&process, parameters + ENVIRONMENT)?;
        let size: usize = read(&process, parameters + SIZE)?;
        read_units(&process, address, size.min(MOST) / 2)
    };
    let all = read_all().unwrap_or_default();
    let entries: Vec<String> = all.split(|unit| *unit == 0).map(String::from_utf16_lossy).collect();
    let value = |name: &&str| {
        entries.iter().find_map(|entry| {
            let (other, value) = entry.split_once('=')?;
            other.eq_ignore_ascii_case(name).then(|| value.to_string())
        })
    };
    names.iter().map(value).collect()
}

/// The processes with one of these file names. Much cheaper than the full list.
pub fn pids_of(names: &[&str]) -> Vec<u32> {
    let mut pids = vec![];
    let _ = for_each(|entry| {
        if names.iter().any(|name| name_of(entry).eq_ignore_ascii_case(name)) {
            pids.push(entry.th32ProcessID);
        }
    });
    pids
}

/// What this process has started and is still running.
pub fn children() -> Vec<u32> {
    let mut pids = vec![];
    let _ = for_each(|entry| {
        if entry.th32ParentProcessID == std::process::id() {
            pids.push(entry.th32ProcessID);
        }
    });
    pids
}

fn for_each(mut f: impl FnMut(&PROCESSENTRY32W)) -> io::Result<()> {
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe {
        let snapshot = Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        Process32FirstW(snapshot.0, &mut entry)?;
        loop {
            f(&entry);
            if Process32NextW(snapshot.0, &mut entry).is_err() {
                return Ok(());
            }
        }
    }
}

fn name_of(entry: &PROCESSENTRY32W) -> String {
    let end = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..end])
}

fn describe(entry: &PROCESSENTRY32W, window_pids: &[u32]) -> ProcInfo {
    let name = name_of(entry);
    let pid = entry.th32ProcessID;
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION);
    let created = handle.as_ref().and_then(started).unwrap_or(0);
    let exe = handle.as_ref().and_then(path).unwrap_or_else(|| PathBuf::from(&name));
    let in_folder = IN_FOLDER.iter().any(|other| name.eq_ignore_ascii_case(other));
    let asked = in_folder || window_pids.contains(&pid);
    let args = handle.as_ref().filter(|_| asked).and_then(arguments);
    let cwd = in_folder.then(|| current_folder(pid)).flatten();
    ProcInfo { id: ProcId { pid, created }, parent: entry.th32ParentProcessID, exe, args, cwd, seen: None }
}

pub fn id_of(pid: u32) -> Option<ProcId> {
    let created = started(&open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?)?;
    Some(ProcId { pid, created })
}

pub fn is_running(id: ProcId) -> bool {
    let process = open(id.pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE);
    // one that has ended can still be opened while somebody else holds on to it
    process.is_some_and(|process| {
        started(&process) == Some(id.created) && unsafe { WaitForSingleObject(process.0, 0) } == WAIT_TIMEOUT
    })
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

/// Windows hands these out itself, without access to the memory of the process.
fn arguments(process: &Handle) -> Option<Vec<String>> {
    let mut size = 0;
    unsafe {
        // fails, but says how much room it needs
        let _ = NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut size,
        );
        // a UNICODE_STRING followed by its text, hence the alignment
        let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(2)];
        NtQueryInformationProcess(
            process.0,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer[..]) as u32,
            &mut size,
        )
        .ok()
        .ok()?;
        let text = buffer.as_ptr().cast::<UNICODE_STRING>().read();
        if text.Buffer.is_null() {
            return None;
        }
        let line = std::slice::from_raw_parts(text.Buffer.0, text.Length as usize / 2);
        Some(split_args(&String::from_utf16_lossy(line)))
    }
}

/// From the memory of a 64-bit process, there is no other way. The layout read here has been the same since
/// Windows Vista; whatever goes wrong only means that the process is left out.
fn current_folder(pid: u32) -> Option<PathBuf> {
    const CURRENT_FOLDER: usize = 0x38;
    let (process, parameters) = parameters(pid)?;
    read_text(&process, parameters + CURRENT_FOLDER).map(PathBuf::from)
}

/// Where a process keeps what it was started with.
fn parameters(pid: u32) -> Option<(Handle, usize)> {
    const PARAMETERS: usize = 0x20;
    let process = open(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    let mut is_32_bit = BOOL(0);
    unsafe { IsWow64Process(process.0, &mut is_32_bit) }.ok()?;
    if is_32_bit.as_bool() {
        return None;
    }
    let address = read(&process, basic(&process)?.PebBaseAddress as usize + PARAMETERS)?;
    Some((process, address))
}

fn basic(process: &Handle) -> Option<PROCESS_BASIC_INFORMATION> {
    let mut basic = PROCESS_BASIC_INFORMATION::default();
    unsafe {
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
    Some(basic)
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
    // the length is up to the other process and may be odd
    read_units(process, text, length as usize / 2).map(|units| OsString::from_wide(&units))
}

fn read_units(process: &Handle, address: usize, count: usize) -> Option<Vec<u16>> {
    let mut buffer = vec![0u16; count];
    let size = size_of_val(&buffer[..]);
    unsafe {
        ReadProcessMemory(process.0, address as _, buffer.as_mut_ptr().cast(), size, None).ok()?;
    }
    Some(buffer)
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
        // the folder is only worth reading the memory of shells and coding agents
        assert_eq!(me.cwd, None);
    }

    #[test]
    fn a_process_that_has_ended_is_not_taken_for_a_running_one() {
        let mut shell = Command::new("cmd").args(["/d", "/k"]).stdin(Stdio::piped()).spawn().unwrap();
        let id = list_processes(&[]).unwrap().into_iter().find(|p| p.id.pid == shell.id()).unwrap().id;
        assert!(is_running(id) && id_of(id.pid) == Some(id));
        assert!(pids_of(&["nobody.exe", "CMD.exe"]).contains(&id.pid) && pids_of(&["nobody.exe"]).is_empty());
        // the number went to another process
        assert!(!is_running(ProcId { created: id.created + 1, ..id }));
        shell.kill().unwrap();
        shell.wait().unwrap();
        // `shell` still has it open
        assert!(!is_running(id));
    }

    #[test]
    fn arguments_of_a_32_bit_program_are_read_too() {
        let mut shell = Command::new(r"C:\Windows\SysWOW64\cmd.exe")
            .args(["/d", "/k", "rem", "a b"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let info = list_processes(&[]).unwrap().into_iter().find(|p| p.id.pid == shell.id()).unwrap();
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert_eq!(info.args.unwrap()[1..], ["/d", "/k", "rem", "a b"]);
    }

    /// The length comes from the other process and may be nonsense. Here an odd one ends on a page that
    /// must not be touched, so asking for a byte too many fails instead of writing behind the buffer.
    #[test]
    fn an_odd_length_does_not_read_half_a_character() {
        use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        const PAGE: usize = 4096;
        let process = open(std::process::id(), PROCESS_VM_READ).unwrap();
        unsafe {
            let area = VirtualAlloc(None, 2 * PAGE, MEM_RESERVE, PAGE_READWRITE);
            assert!(!VirtualAlloc(Some(area), PAGE, MEM_COMMIT, PAGE_READWRITE).is_null());
            let text = area.byte_add(PAGE - 6).cast::<u16>();
            for (i, unit) in "abc".encode_utf16().enumerate() {
                text.add(i).write(unit);
            }
            let header = area.cast::<u16>();
            header.write(7);
            header.add(4).cast::<usize>().write(text as usize);
            assert_eq!(read_text(&process, area as usize), Some("abc".into()));
        }
    }

    #[test]
    fn a_single_process_is_asked_what_it_was_started_with() {
        let mut shell = Command::new("cmd")
            .args(["/d", "/k", "rem", "a b"])
            .envs([("WHERELEFT_A", "支付=1"), ("WHERELEFT_B", "")])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let info = look_at(shell.id()).unwrap();
        let values = variables(shell.id(), &["whereleft_a", "WHERELEFT_B", "WHERELEFT"]);
        let list = list_processes(&[]).unwrap();
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert_eq!(values, [Some("支付=1".into()), Some("".into()), None]);
        assert_eq!(info.args.as_ref().unwrap()[1..], ["/d", "/k", "rem", "a b"]);
        let listed = list.into_iter().find(|process| process.id == info.id).unwrap();
        assert_eq!((info.parent, info.exe), (listed.parent, listed.exe));
        assert_eq!(variables(0, &["PATH"]), [None]);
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
