//! Starting a shell that can only write where its project allows it, inside a console of its own.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    CREATE_RESTRICTED_TOKEN_FLAGS, CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, GetTokenInformation, PSID,
    SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ALL_ACCESS, TOKEN_DEFAULT_DACL, TOKEN_GROUPS,
    TokenDefaultDacl, TokenLogonSid, WRITE_RESTRICTED,
};
use windows::Win32::Storage::FileSystem::{DEFINE_DOS_DEVICE_FLAGS, DefineDosDeviceW};
use windows::Win32::System::Console::{HPCON, SetConsoleCtrlHandler};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
    CreateProcessWithLogonW, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetCurrentThread,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LOGON_WITH_PROFILE,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
    PROCESS_INFORMATION, PROCESS_WRITE_DAC, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{HSTRING, PWSTR, w};

use super::acl::{Descriptor, protect, sid, to_text};
use super::launch::command_line;
use super::pty::Pty;
use super::{pipe, process};
use crate::relay::{Setup, Size};

const EVERYONE: &str = "S-1-1-0";

/// Closed when it is no longer needed.
unsafe fn own(handle: HANDLE) -> OwnedHandle {
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// A program that runs under another account.
pub struct Process {
    handle: OwnedHandle,
    pub id: u32,
}

impl Process {
    /// Returns its exit code.
    pub fn wait(&self) -> io::Result<u32> {
        let mut code = 0;
        unsafe {
            WaitForSingleObject(raw(&self.handle), INFINITE);
            GetExitCodeProcess(raw(&self.handle), &mut code)
                .map_err(|error| during("ending")(error.into()))?;
        }
        Ok(code)
    }
}

/// Another copy of this program under that account, with what belongs to the account around it.
pub fn start_as(account: &str, password: &str, args: &[String]) -> io::Result<Process> {
    let args: Vec<_> = args.iter().map(Into::into).collect();
    let mut line = command_line(std::env::current_exe()?.as_os_str(), &args);
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessWithLogonW(
            &HSTRING::from(account),
            w!("."),
            &HSTRING::from(password),
            LOGON_WITH_PROFILE,
            None,
            Some(PWSTR(line.as_mut_ptr())),
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            None,
            // the one we are in may be closed to it
            w!(r"C:\"),
            &startup,
            &mut process,
        )
        .map_err(|error| during(account)(error.into()))?;
        let _ = CloseHandle(process.hThread);
        Ok(Process { handle: own(process.hProcess), id: process.dwProcessId })
    }
}

/// What everything started here takes over from us. A program that cannot start says so in the terminal and not in
/// a window, and Ctrl+C ends programs: the service of Windows that started us has switched that off.
pub fn prepare() {
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS);
        let _ = SetConsoleCtrlHandler(None, false);
    }
}

/// Makes the folder a drive for everything that is started under this sign-in, and for nothing else.
pub fn map_drive(letter: char, dir: &Path) -> io::Result<()> {
    let name = HSTRING::from(format!("{letter}:"));
    Ok(unsafe { DefineDosDeviceW(DEFINE_DOS_DEVICE_FLAGS(0), &name, &HSTRING::from(dir.as_os_str())) }?)
}

/// Ends together with everything it has started when this is dropped.
pub struct Shell {
    // in this order: what is still running is ended before its console is taken away
    _job: OwnedHandle,
    console: Pty,
    process: Process,
}

impl Shell {
    pub fn wait(&self) -> io::Result<u32> {
        self.process.wait()
    }

    pub fn resize(&self, size: Size) {
        self.console.resize(size);
    }
}

/// Returns the shell, where its keys go in and where its screen comes out.
pub fn start(setup: &Setup, dir: &Path) -> io::Result<(Shell, File, File)> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) }
        .map_err(|error| during("token")(error.into()))?;
    let token = unsafe { own(token) };
    // The sign-in of the user came along with ours. It opens the programs of the user, to look into them and to
    // end them.
    let session = logon_sid(raw(&token)).map_err(during("session"))?;
    let restricted = restrict(raw(&token), &session, &[&setup.account, EVERYONE, &setup.project])
        .map_err(during("restricting"))?;

    let (keys_out, keys_in) = pipe::pair()?;
    let (screen_out, screen_in) = pipe::pair()?;
    let console =
        Pty::new(setup.console.as_deref(), setup.size, &keys_out, &screen_in).map_err(during("console"))?;

    // Other terminals run under the same account: they must not get at the programs of this one, and least of
    // all at us and our console, which have no limits. Pipes cannot be made any more after this.
    let others = format!("(A;;GA;;;SY)(A;;GA;;;{})(A;;RC;;;OW)", setup.user);
    let own = format!("D:P{others}");
    // The group is for the first check Windows makes, the project for the second one.
    let mine = format!("D:(A;;GA;;;{})(A;;GA;;;{}){others}", setup.group, setup.project);
    set_default(raw(&restricted), &mine)
        .and_then(|()| process::children().into_iter().try_for_each(|id| protect_process(id, &own)))
        .and_then(|()| set_default(raw(&token), &own))
        .and_then(|()| protect(unsafe { GetCurrentProcess() }, &own))
        .and_then(|()| protect(unsafe { GetCurrentThread() }, &own))
        .map_err(during("protecting"))?;

    let job = job(setup.shows_windows).map_err(during("job"))?;
    let process =
        start_restricted(raw(&restricted), &console, raw(&job), setup, dir).map_err(during("starting"))?;
    Ok((Shell { _job: job, console, process }, keys_in, screen_out))
}

fn protect_process(id: u32, text: &str) -> io::Result<()> {
    let process = unsafe { self::own(OpenProcess(PROCESS_WRITE_DAC, false, id)?) };
    protect(raw(&process), text)
}

/// Says what did not work. The number alone does not help anybody.
fn during(what: &str) -> impl Fn(io::Error) -> io::Error {
    move |error| io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// The identifier of the sign-in.
fn logon_sid(token: HANDLE) -> io::Result<String> {
    let mut buffer = [0u64; 32];
    let mut size = 0;
    unsafe {
        let room = size_of_val(&buffer) as u32;
        GetTokenInformation(token, TokenLogonSid, Some(buffer.as_mut_ptr().cast()), room, &mut size)?;
        to_text((*buffer.as_ptr().cast::<TOKEN_GROUPS>()).Groups[0].Sid)
    }
}

/// Without `disabled`. Reading is as before otherwise, writing has to be allowed to one of `sids` as well.
fn restrict(token: HANDLE, disabled: &str, sids: &[&str]) -> io::Result<OwnedHandle> {
    let mut disabled = sid(disabled)?;
    let mut sids = sids.iter().map(|text| sid(text)).collect::<io::Result<Vec<_>>>()?;
    let entry = |sid: &mut Vec<u8>| SID_AND_ATTRIBUTES { Sid: PSID(sid.as_mut_ptr().cast()), Attributes: 0 };
    let disabled = [entry(&mut disabled)];
    let list: Vec<SID_AND_ATTRIBUTES> = sids.iter_mut().map(entry).collect();
    let flags = CREATE_RESTRICTED_TOKEN_FLAGS(DISABLE_MAX_PRIVILEGE.0 | WRITE_RESTRICTED.0);
    let mut restricted = HANDLE::default();
    unsafe {
        CreateRestrictedToken(token, flags, Some(&disabled), None, Some(&list), &mut restricted)?;
        Ok(own(restricted))
    }
}

/// Who can get at the programs that are started with this token.
fn set_default(token: HANDLE, text: &str) -> io::Result<()> {
    let descriptor = Descriptor::parse(text)?;
    let default = TOKEN_DEFAULT_DACL { DefaultDacl: descriptor.acl()? };
    let size = size_of::<TOKEN_DEFAULT_DACL>() as u32;
    Ok(unsafe { SetTokenInformation(token, TokenDefaultDacl, (&raw const default).cast(), size) }?)
}

/// `shows_windows`: Node.js puts what it starts into a job of its own. After that the processes of a browser cannot
/// draw in each other's windows, unless all windows are within reach.
fn job(shows_windows: bool) -> io::Result<OwnedHandle> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let mut limits_of_windows = JOB_OBJECT_UILIMIT_READCLIPBOARD
        | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
        | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
        | JOB_OBJECT_UILIMIT_DESKTOP
        | JOB_OBJECT_UILIMIT_EXITWINDOWS;
    if !shows_windows {
        limits_of_windows |= JOB_OBJECT_UILIMIT_HANDLES;
    }
    let windows = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: limits_of_windows };
    unsafe {
        let job = own(CreateJobObjectW(None, None)?);
        SetInformationJobObject(
            raw(&job),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )?;
        SetInformationJobObject(
            raw(&job),
            JobObjectBasicUIRestrictions,
            (&raw const windows).cast(),
            size_of_val(&windows) as u32,
        )?;
        Ok(job)
    }
}

/// One more thing to say about a program that is started.
pub(super) struct Attributes(Vec<u64>);

impl Attributes {
    /// What `value` points to has to live as long as this.
    pub fn new(kind: u32, value: *const c_void, size: usize) -> io::Result<Self> {
        let mut room = 0;
        unsafe {
            // the first call only tells the size
            let _ = InitializeProcThreadAttributeList(None, 1, None, &mut room);
            let attributes = Self(vec![0; room.div_ceil(size_of::<u64>())]);
            InitializeProcThreadAttributeList(Some(attributes.list()), 1, None, &mut room)?;
            UpdateProcThreadAttribute(attributes.list(), 0, kind as usize, Some(value), size, None, None)?;
            Ok(attributes)
        }
    }

    pub fn list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_ptr().cast_mut().cast())
    }
}

fn start_restricted(
    token: HANDLE,
    console: &Pty,
    job: HANDLE,
    setup: &Setup,
    dir: &Path,
) -> io::Result<Process> {
    let (program, args) = setup.shell.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let args: Vec<_> = args.iter().map(Into::into).collect();
    let mut line = command_line(program.as_ref(), &args);
    let mut title: Vec<u16> = setup.title.encode_utf16().chain([0]).collect();
    let dir = HSTRING::from(dir.as_os_str());
    let variables = environment(&setup.variables);
    let attributes =
        Attributes::new(PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, console.as_ptr(), size_of::<HPCON>())?;
    unsafe {
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpTitle: PWSTR(title.as_mut_ptr()),
                // or it would use ours
                dwFlags: STARTF_USESTDHANDLES,
                ..Default::default()
            },
            lpAttributeList: attributes.list(),
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessAsUserW(
            Some(token),
            None,
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            Some(variables.as_ptr().cast()),
            &dir,
            &startup.StartupInfo,
            &mut process,
        )?;
        let thread = own(process.hThread);
        let process = Process { handle: own(process.hProcess), id: process.dwProcessId };
        // if this fails, nothing of it has run yet
        if let Err(error) = AssignProcessToJobObject(job, raw(&process.handle)) {
            let _ = TerminateProcess(raw(&process.handle), 1);
            return Err(error.into());
        }
        ResumeThread(raw(&thread));
        Ok(process)
    }
}

/// Ours, with these added or replaced.
fn environment(variables: &[(String, String)]) -> Vec<u16> {
    let is_same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let own = std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value)));
    let own = own.map(|(name, value)| (name, value.to_string_lossy().into_owned()));
    let mut all: Vec<(String, String)> = vec![];
    for (name, value) in own.chain(variables.iter().cloned()) {
        all.retain(|(other, _)| !is_same(other, &name));
        all.push((name, value));
    }
    // Windows expects them in this order
    all.sort_by_key(|(name, _)| name.to_uppercase());
    let lines =
        all.iter().flat_map(|(name, value)| format!("{name}={value}\0").encode_utf16().collect::<Vec<_>>());
    lines.chain([0]).collect()
}
