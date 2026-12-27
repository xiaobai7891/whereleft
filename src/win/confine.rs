//! Starting a shell that can only write where its project allows it, inside a console of its own.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Security::{
    CREATE_RESTRICTED_TOKEN_FLAGS, CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, GetTokenInformation,
    LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, LogonUserW, PSID, SID_AND_ATTRIBUTES,
    SetTokenInformation, TOKEN_ACCESS_MASK, TOKEN_ALL_ACCESS, TOKEN_DEFAULT_DACL, TOKEN_GROUPS,
    TokenDefaultDacl, TokenLogonSid, WRITE_RESTRICTED,
};
use windows::Win32::Storage::FileSystem::{DEFINE_DOS_DEVICE_FLAGS, DefineDosDeviceW, WRITE_DAC};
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
    CreateProcessWithLogonW, CreateProcessWithTokenW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, INFINITE,
    InitializeProcThreadAttributeList, LOGON_WITH_PROFILE, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, ResumeThread,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::acl::{Descriptor, protect, sid, to_text};
use super::desktop::Elsewhere;
use super::launch::{command_line, is_admin};
use super::pipe;
use super::pty::Pty;
use crate::isolation::Environment;
use crate::relay::{Setup, Size};

const EVERYONE: &str = "S-1-1-0";
/// Whoever is signed in there and not over the network. Windows starts programs for them in the name of the user.
const AT_THE_SCREEN: &str = "S-1-5-4";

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
    /// It has to be there until the program has started.
    _place: Option<Elsewhere>,
}

impl Process {
    /// One that was started without running yet. If something goes wrong with it before that, it never does.
    unsafe fn begin(
        started: PROCESS_INFORMATION,
        place: Option<Elsewhere>,
        before: impl FnOnce(HANDLE, HANDLE) -> io::Result<()>,
    ) -> io::Result<Self> {
        unsafe {
            let (handle, thread) = (own(started.hProcess), own(started.hThread));
            if let Err(error) = before(raw(&handle), raw(&thread)) {
                let _ = TerminateProcess(raw(&handle), 1);
                return Err(error);
            }
            ResumeThread(raw(&thread));
            Ok(Self { handle, id: started.dwProcessId, _place: place })
        }
    }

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

/// Another copy of this program under that account, with what belongs to the account around it. It has no limits,
/// so programs in other terminals of the account must not get at it, not even while it starts.
pub fn start_as(
    environment: &Environment,
    password: &str,
    user: &str,
    args: &[String],
) -> io::Result<Process> {
    let account = environment.account.as_str();
    let args: Vec<_> = args.iter().map(Into::into).collect();
    let line = command_line(std::env::current_exe()?.as_os_str(), &args);
    let (name, password) = (HSTRING::from(account), HSTRING::from(password));
    // the first one is only for administrators
    if is_admin() {
        start_with_token(&name, &password, &environment.user, user, line)
    } else {
        start_with_password(&name, &password, user, line)
    }
    .map_err(during(account))
}

const FOR_ANOTHER: PROCESS_CREATION_FLAGS =
    PROCESS_CREATION_FLAGS(CREATE_NO_WINDOW.0 | CREATE_UNICODE_ENVIRONMENT.0);
/// Where it is started: the folder we are in may be closed to it.
const ANYWHERE: PCWSTR = w!(r"C:\");

fn start_with_token(
    account: &HSTRING,
    password: &HSTRING,
    account_sid: &str,
    user: &str,
    mut line: Vec<u16>,
) -> io::Result<Process> {
    let mut token = HANDLE::default();
    let (kind, provider) = (LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT);
    unsafe { LogonUserW(account, w!("."), password, kind, provider, &mut token) }?;
    let token = unsafe { own(token) };
    // what is made with it is closed from the beginning
    set_default(raw(&token), &only_for(user))?;
    // the desktop is not open to it
    let place = Elsewhere::new(Some(&format!("whereleft-{}", std::process::id())), &[account_sid, user])?;
    let mut desktop = wide(&place.name);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessWithTokenW(
            raw(&token),
            LOGON_WITH_PROFILE,
            None,
            Some(PWSTR(line.as_mut_ptr())),
            FOR_ANOTHER | CREATE_SUSPENDED,
            None,
            ANYWHERE,
            &startup,
            &mut process,
        )?;
        Process::begin(process, Some(place), |process, _| {
            // it needs its own token, and nobody else gets there without getting at the process
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_ACCESS_MASK(WRITE_DAC.0), &mut token)?;
            protect(raw(&own(token)), &format!("{}(A;;GA;;;OW)", only_for(user)))
        })
    }
}

/// Between the start and the first line in here, others can still open it.
fn start_with_password(
    account: &HSTRING,
    password: &HSTRING,
    user: &str,
    mut line: Vec<u16>,
) -> io::Result<Process> {
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessWithLogonW(
            account,
            w!("."),
            password,
            LOGON_WITH_PROFILE,
            None,
            Some(PWSTR(line.as_mut_ptr())),
            FOR_ANOTHER | CREATE_SUSPENDED,
            None,
            ANYWHERE,
            &startup,
            &mut process,
        )?;
        Process::begin(process, None, |process, thread| {
            protect(process, &only_for(user))?;
            protect(thread, &only_for(user))
        })
    }
}

/// Not for the account itself, under which programs run that are not to be trusted.
fn only_for(user: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{user})(A;;RC;;;OW)")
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
    _place: Option<Elsewhere>,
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
    // Other terminals run under the same account: they must not get at us and our console, which have no limits.
    // Has been done already if we were started with a token.
    let own = only_for(&setup.user);
    set_default(raw(&token), &own)
        .and_then(|()| protect(unsafe { GetCurrentProcess() }, &own))
        .and_then(|()| protect(unsafe { GetCurrentThread() }, &own))
        .map_err(during("protecting"))?;

    // The sign-in of the user may have come along with ours. It opens the programs of the user, to look into them
    // and to end them. Whoever is at the screen may have others start programs for them.
    let session = logon_sid(raw(&token)).map_err(during("session"))?;
    let sids = [&setup.account, EVERYONE, &setup.project];
    let restricted =
        restrict(raw(&token), &[&session, AT_THE_SCREEN], &sids).map_err(during("restricting"))?;
    // The group is for the first check Windows makes, the project for the second one.
    let mine = format!("{own}(A;;GA;;;{})(A;;GA;;;{})", setup.group, setup.project);
    set_default(raw(&restricted), &mine).map_err(during("protecting"))?;

    let (keys_out, keys_in) = pipe::pair()?;
    let (screen_out, screen_in) = pipe::pair()?;
    let console =
        Pty::new(setup.console.as_deref(), setup.size, &keys_out, &screen_in).map_err(during("console"))?;
    let place = if setup.shows_windows { None } else { Some(Elsewhere::new(None, &[&setup.account])) };
    let place = place.transpose().map_err(during("windows"))?;
    let desktop = place.as_ref().map_or(r"WinSta0\Default", |place| &place.name);
    let job = job(setup.shows_windows).map_err(during("job"))?;
    let process = start_restricted(raw(&restricted), &console, raw(&job), setup, dir, desktop)
        .map_err(during("starting"))?;
    Ok((Shell { _job: job, console, process, _place: place }, keys_in, screen_out))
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
fn restrict(token: HANDLE, disabled: &[&str], sids: &[&str]) -> io::Result<OwnedHandle> {
    let all = |list: &[&str]| list.iter().map(|text| sid(text)).collect::<io::Result<Vec<_>>>();
    let (mut disabled, mut sids) = (all(disabled)?, all(sids)?);
    let entry = |sid: &mut Vec<u8>| SID_AND_ATTRIBUTES { Sid: PSID(sid.as_mut_ptr().cast()), Attributes: 0 };
    let disabled: Vec<SID_AND_ATTRIBUTES> = disabled.iter_mut().map(entry).collect();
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
            let mut list = vec![0u64; room.div_ceil(size_of::<u64>())];
            let start = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
            InitializeProcThreadAttributeList(Some(start), 1, None, &mut room)?;
            let attributes = Self(list);
            UpdateProcThreadAttribute(attributes.list(), 0, kind as usize, Some(value), size, None, None)?;
            Ok(attributes)
        }
    }

    pub fn list(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_ptr().cast_mut().cast())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

fn start_restricted(
    token: HANDLE,
    console: &Pty,
    job: HANDLE,
    setup: &Setup,
    dir: &Path,
    desktop: &str,
) -> io::Result<Process> {
    let (program, args) = setup.shell.split_first().ok_or(io::ErrorKind::InvalidInput)?;
    let args: Vec<_> = args.iter().map(Into::into).collect();
    let mut line = command_line(program.as_ref(), &args);
    let (mut title, mut desktop) = (wide(&setup.title), wide(desktop));
    let dir = HSTRING::from(dir.as_os_str());
    let variables = environment(&setup.variables);
    let attributes =
        Attributes::new(PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, console.as_ptr(), size_of::<HPCON>())?;
    unsafe {
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpTitle: PWSTR(title.as_mut_ptr()),
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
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
        Process::begin(process, None, |process, _| Ok(AssignProcessToJobObject(job, process)?))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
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

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use windows::Win32::System::Console::{INPUT_RECORD, KEY_EVENT, WriteConsoleInputW};

    use super::*;
    use crate::win::account;

    const IS_INSIDE: &str = "WHERELEFT_TEST_INSIDE";
    const COULD_WRITE: u32 = 42;

    /// Runs a second time inside the console, see below.
    #[test]
    fn writes_to_the_input_of_its_console() {
        if std::env::var_os(IS_INSIDE).is_none() {
            return;
        }
        let input = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$").unwrap();
        let mut count = 0;
        let record = INPUT_RECORD { EventType: KEY_EVENT as u16, ..Default::default() };
        let written = unsafe { WriteConsoleInputW(HANDLE(input.as_raw_handle()), &[record], &mut count) };
        std::process::exit(if written.is_ok() && count == 1 { COULD_WRITE as i32 } else { 1 });
    }

    /// Programs of Git Bash put back what they have read from it, and try forever if that is refused.
    #[test]
    fn restricted_programs_can_write_to_the_input_of_their_console() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join(crate::win::pty::HOST);
        std::fs::write(&host, crate::win::pty::PROGRAM).unwrap();
        let user = account::current_user().unwrap();
        let test = std::env::current_exe().unwrap().to_str().unwrap().to_string();
        let name = "win::confine::tests::writes_to_the_input_of_its_console".to_string();
        let setup = Setup {
            dir: dir.path().into(),
            drive: None,
            project: user.clone(),
            account: user.clone(),
            group: user.clone(),
            user,
            shows_windows: true,
            shell: vec![test, "--exact".into(), name],
            title: "test".into(),
            variables: vec![(IS_INSIDE.into(), "1".into())],
            locale: String::new(),
            speaks_it: false,
            path: vec![],
            size: (80, 25),
            console: Some(host),
        };
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) }.unwrap();
        let token = unsafe { own(token) };
        // the sign-in is for the windows that every program has something to do with
        let session = logon_sid(raw(&token)).unwrap();
        let restricted = restrict(raw(&token), &[], &[&setup.user, EVERYONE, &session]).unwrap();

        let (keys_out, mut keys_in) = pipe::pair().unwrap();
        let (mut screen_out, screen_in) = pipe::pair().unwrap();
        let console = Pty::new(setup.console.as_deref(), setup.size, &keys_out, &screen_in).unwrap();
        drop(screen_in);
        // it waits until it knows where it begins
        keys_in.write_all(b"\x1b[1;1R").unwrap();
        let screen = std::thread::spawn(move || {
            let mut text = vec![];
            let _ = screen_out.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        });
        let job = job(true).unwrap();
        let process =
            start_restricted(raw(&restricted), &console, raw(&job), &setup, dir.path(), r"WinSta0\Default");
        let code = process.unwrap().wait().unwrap();
        drop(console);
        assert_eq!(code, COULD_WRITE, "{}", screen.join().unwrap());
    }
}
