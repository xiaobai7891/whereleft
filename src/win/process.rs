//! Running processes: where they are, who started them and, for a few of them, in which folder.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::Child;
use std::time::Duration;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Wdk::System::Threading::{
    NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
};
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING, WAIT_TIMEOUT,
};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, IsWow64Process, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_BASIC_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_READ, QueryFullProcessImageNameW,
    SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
    THREAD_PRIORITY_BELOW_NORMAL, WaitForSingleObject,
};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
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
    list(|pid, _| Some(window_pids.contains(&pid)))
}

/// The same when nobody but the shells and the coding agents matters. The others are not even opened, and their
/// `exe` is only the name of the file. Much cheaper than the full list.
pub fn list_briefly() -> io::Result<Vec<ProcInfo>> {
    list(|_, _| None)
}

/// `look`: whether the arguments of this process are wanted as well, or `None` when its name is enough.
fn list(look: impl Fn(u32, &str) -> Option<bool>) -> io::Result<Vec<ProcInfo>> {
    let describe = |entry: Entry| {
        let in_folder = IN_FOLDER.iter().any(|other| entry.name.eq_ignore_ascii_case(other));
        let look = look(entry.pid, &entry.name).map(|asked| asked || in_folder).or(in_folder.then_some(true));
        let handle = look.and_then(|_| open(entry.pid, PROCESS_QUERY_LIMITED_INFORMATION));
        ProcInfo {
            id: ProcId { pid: entry.pid, created: entry.created },
            parent: entry.parent,
            exe: handle.as_ref().and_then(path).unwrap_or_else(|| PathBuf::from(&entry.name)),
            args: handle.as_ref().filter(|_| look == Some(true)).and_then(arguments),
            cwd: in_folder.then(|| current_folder(entry.pid)).flatten(),
            seen: None,
        }
    };
    let mut list: Vec<ProcInfo> = entries()?.into_iter().map(describe).collect();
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
    let is_wanted = |entry: &Entry| names.iter().any(|name| entry.name.eq_ignore_ascii_case(name));
    entries().unwrap_or_default().into_iter().filter(is_wanted).map(|entry| entry.pid).collect()
}

/// What this process has started and is still running.
pub fn children() -> Vec<u32> {
    let is_ours = |entry: &Entry| entry.parent == std::process::id();
    entries().unwrap_or_default().into_iter().filter(is_ours).map(|entry| entry.pid).collect()
}

struct Entry {
    pid: u32,
    parent: u32,
    created: u64,
    /// Of the file, as it was when the process was started.
    name: String,
}

/// Everything that is running. Windows tells about all of them at once, with none of them being opened.
fn entries() -> io::Result<Vec<Entry>> {
    /// In `Reserved1`. Like the parent in `Reserved2` it has been there since Windows Vista.
    const CREATED: usize = 24;
    let mut buffer = vec![0u64; 1 << 17];
    unsafe {
        loop {
            let room = size_of_val(&buffer[..]) as u32;
            let mut size = 0;
            let result = NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                room,
                &mut size,
            );
            if result != STATUS_INFO_LENGTH_MISMATCH {
                result.ok()?;
                break;
            }
            // others may be started before it is asked again
            buffer = vec![0u64; size.max(room) as usize / 8 + (1 << 13)];
        }
        let mut list = vec![];
        let mut next = buffer.as_ptr().cast::<u8>();
        loop {
            let info = &*next.cast::<SYSTEM_PROCESS_INFORMATION>();
            let name = info.ImageName;
            let name = if name.Buffer.is_null() {
                String::new()
            } else {
                let units = std::slice::from_raw_parts(name.Buffer.0, name.Length as usize / 2);
                String::from_utf16_lossy(units)
            };
            let created =
                info.Reserved1[CREATED..].first_chunk().map_or(0, |bytes| u64::from_ne_bytes(*bytes));
            list.push(Entry {
                pid: info.UniqueProcessId.0 as usize as u32,
                parent: info.Reserved2 as usize as u32,
                created,
                name,
            });
            if info.NextEntryOffset == 0 {
                return Ok(list);
            }
            next = next.add(info.NextEntryOffset as usize);
        }
    }
}

/// How long the processors have worked for this program, all of them together.
pub fn processor_time() -> Duration {
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user);
    }
    let ticks = |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos((ticks(times[2]) + ticks(times[3])) * 100)
}

/// Whatever is tied to it ends together with it, and cannot use more memory than it may.
pub struct Leash(OwnedHandle);

impl Leash {
    pub fn new(memory: usize) -> io::Result<Self> {
        let mut limits =
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION { ProcessMemoryLimit: memory, ..Default::default() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let size = size_of_val(&limits) as u32;
            let own = Self(OwnedHandle::from_raw_handle(job.0));
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )?;
            Ok(own)
        }
    }

    pub fn add(&self, child: &Child) -> io::Result<()> {
        let (job, child) = (HANDLE(self.0.as_raw_handle()), HANDLE(child.as_raw_handle()));
        Ok(unsafe { AssignProcessToJobObject(job, child) }?)
    }
}

/// This thread lets others go first.
pub fn step_back() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// All others go first, also those that want to use a disk.
pub fn in_background<R>(work: impl FnOnce() -> R) -> R {
    unsafe {
        let has_begun = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok();
        let done = work();
        if has_begun {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
        }
        done
    }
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
        assert_eq!(id_of(me.id.pid), Some(me.id));

        let list = list_processes(&[std::process::id()]).unwrap();
        let me = list.iter().find(|p| p.id.pid == std::process::id()).unwrap();
        assert_eq!(me.args.as_ref().unwrap()[1..], std::env::args().skip(1).collect::<Vec<_>>());
        // the folder is only worth reading the memory of shells and coding agents
        assert_eq!(me.cwd, None);
    }

    #[test]
    fn the_brief_list_has_everybody_but_opens_only_shells_and_agents() {
        let mut shell = Command::new("cmd").args(["/d", "/k"]).stdin(Stdio::piped()).spawn().unwrap();
        let (full, brief) = (list_processes(&[]).unwrap(), list_briefly().unwrap());
        shell.kill().unwrap();
        shell.wait().unwrap();
        let find =
            |list: &[ProcInfo], pid| list.iter().find(|process| process.id.pid == pid).cloned().unwrap();
        let [one, other] = [&brief, &full].map(|list| find(list, shell.id()));
        assert_eq!((one.id, one.parent, one.exe), (other.id, other.parent, other.exe));
        assert_eq!((one.args, one.cwd), (other.args, other.cwd));
        let (long, short) = (find(&full, std::process::id()), find(&brief, std::process::id()));
        assert_eq!((short.id, short.parent), (long.id, long.parent));
        assert_eq!(Some(short.exe.as_os_str()), long.exe.file_name());
        let ids = |list: &[ProcInfo]| list.iter().map(|process| process.id).collect::<Vec<_>>();
        let (full, brief) = (ids(&full), ids(&brief));
        let known = brief.iter().filter(|id| full.contains(id)).count();
        assert!(known > 20 && known * 10 > full.len() * 9, "{known} of {}", full.len());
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
