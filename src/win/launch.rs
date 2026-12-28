//! Starting programs, terminals and folder windows.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetCurrentProcess, GetExitCodeProcess,
    INFINITE, OpenProcessToken, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
    WaitForSingleObject,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CommandLineToArgvW, IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST, SEE_MASK_NOASYNC,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHOpenFolderAndSelectItems, SHParseDisplayName,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::files;
use crate::launcher::Entry;
use crate::terminal::{
    Accounts, FoundTerminals, LaunchError, LaunchSpec, OpenMode, Terminal, build_launches, build_window,
    isolate,
};

/// Opens a terminal in every folder. Returns the folders that worked and the first thing that did not.
pub fn open_terminals(
    terminal: &Terminal,
    mode: OpenMode,
    dirs: Vec<PathBuf>,
    accounts: &Accounts,
    found: &FoundTerminals,
) -> (Vec<PathBuf>, Option<LaunchError>) {
    let (dirs, missing): (Vec<_>, Vec<_>) = dirs.into_iter().partition(|dir| dir.is_dir());
    let mut error = missing.into_iter().next().map(LaunchError::DirMissing);
    let launches = match build_launches(terminal, mode, &dirs, found) {
        Ok(launches) => isolated(launches, terminal, &dirs, accounts, found),
        Err(error) => return (vec![], Some(error)),
    };
    // one launch per folder, or a single one with a tab for each
    let dirs_per_launch = dirs.len() / launches.len().max(1);
    let mut opened = Vec::new();
    for (launch, dirs) in launches.iter().zip(dirs.chunks(dirs_per_launch.max(1))) {
        match spawn(launch) {
            Ok(()) => opened.extend_from_slice(dirs),
            Err(failure) => error = error.or(Some(failure)),
        }
    }
    (opened, error)
}

/// The folders have to be open to their environments.
fn isolated(
    launches: Vec<LaunchSpec>,
    terminal: &Terminal,
    dirs: &[PathBuf],
    accounts: &Accounts,
    found: &FoundTerminals,
) -> Vec<LaunchSpec> {
    let accounts: Vec<Option<&String>> = dirs.iter().map(|dir| accounts.get(dir)).collect();
    isolate(launches, terminal, &accounts, &std::env::current_exe().unwrap_or_default(), found)
}

/// Opens a terminal of its own for these folders, with its upper left corner there.
pub fn open_window(
    terminal: &Terminal,
    dirs: &[PathBuf],
    corner: Option<(i32, i32)>,
    accounts: &Accounts,
    found: &FoundTerminals,
) -> Result<(), LaunchError> {
    if let Some(missing) = dirs.iter().find(|dir| !dir.is_dir()) {
        return Err(LaunchError::DirMissing(missing.clone()));
    }
    let launches = build_window(terminal, dirs, corner, found)?;
    isolated(launches, terminal, dirs, accounts, found).iter().try_for_each(spawn)
}

/// Starts a terminal with a fresh copy of the user's environment and no inherited handles.
pub fn spawn(spec: &LaunchSpec) -> Result<(), LaunchError> {
    if let Some(dir) = spec.cwd.as_ref().filter(|dir| !dir.is_dir()) {
        return Err(LaunchError::DirMissing(dir.clone()));
    }
    let program = wide(spec.program.as_os_str());
    let mut line = command_line(spec.program.as_os_str(), &spec.args);
    let dir = spec.cwd.as_ref().map(|dir| wide(dir.as_os_str()));
    let environment = Environment::fresh();
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let console = if spec.new_console { CREATE_NEW_CONSOLE } else { PROCESS_CREATION_FLAGS(0) };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT | console,
            environment.as_ref().map(|e| e.0.cast_const()),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            &startup,
            &mut process,
        )
        .map_err(os_error)?;
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
    }
    Ok(())
}

/// The user's environment as it is now, not as it was when this long-running process started.
struct Environment(*mut core::ffi::c_void);

impl Environment {
    fn fresh() -> Option<Self> {
        let mut token = HANDLE::default();
        let mut block = std::ptr::null_mut();
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).ok()?;
            let created = CreateEnvironmentBlock(&mut block, Some(token), false);
            let _ = CloseHandle(token);
            created.ok()?;
        }
        Some(Self(block))
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyEnvironmentBlock(self.0);
        }
    }
}

/// Opens a program the way a double click does, including the administrator prompt it may need.
pub fn open_program(exe: &Path, args: &str) -> Result<(), LaunchError> {
    execute(exe, None, args, exe.parent(), PCWSTR::null())
}

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// Another copy of this program, after a question from Windows. Waits for it and returns its exit code. The
/// calling thread needs COM.
pub fn run_as_admin(args: &[String]) -> io::Result<u32> {
    let file = HSTRING::from(std::env::current_exe()?.as_os_str());
    let args = HSTRING::from(join_args(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        ShellExecuteExW(&mut info)?;
        let mut code = 0;
        WaitForSingleObject(info.hProcess, INFINITE);
        let asked = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        asked?;
        Ok(code)
    }
}

/// Any file or folder, with the program that Windows knows for it. Asks the user which one that is if there is
/// none. The calling thread needs COM.
pub fn open(path: &Path) -> Result<(), LaunchError> {
    const NO_PROGRAM: u32 = 1155;
    files::check(path).map_err(os_error)?;
    if path.is_dir() {
        return open_folder(path);
    }
    let id = Id::of(path)?;
    let open = |verb| execute(path, Some(&id), "", path.parent(), verb);
    match open(PCWSTR::null()) {
        Err(LaunchError::Os(NO_PROGRAM)) => open(w!("openas")),
        opened => opened,
    }
}

/// Something from the launch page. The calling thread needs COM.
pub fn open_entry(entry: &Entry, as_admin: bool) -> Result<(), LaunchError> {
    if entry.is_folder {
        return open_folder(&entry.path);
    }
    // a folder that is gone would keep the program from starting
    let dir = Some(entry.dir.as_path()).filter(|dir| dir.is_dir()).or(entry.path.parent());
    let is_ambiguous = entry.path.extension().is_none() && entry.path.is_file();
    let id = is_ambiguous.then(|| Id::of(&entry.path)).transpose()?;
    let verb = if as_admin { w!("runas") } else { PCWSTR::null() };
    execute(&entry.path, id.as_ref(), &entry.args, dir, verb)
}

/// What Windows calls a file or folder that exists. Given the path "x\build" instead, it would rather run an
/// "x\build.bat".
struct Id(*mut ITEMIDLIST);

impl Id {
    fn of(path: &Path) -> Result<Self, LaunchError> {
        let (path, mut id) = (wide(path.as_os_str()), std::ptr::null_mut());
        unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut id, 0, None) }.map_err(os_error)?;
        Ok(Self(id))
    }
}

impl Drop for Id {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast_const().cast())) };
    }
}

/// With an `id` the path does not matter.
fn execute(
    file: &Path,
    id: Option<&Id>,
    args: &str,
    dir: Option<&Path>,
    verb: PCWSTR,
) -> Result<(), LaunchError> {
    let file = wide(file.as_os_str());
    let args = wide(OsStr::new(args));
    let dir = dir.map(|dir| wide(dir.as_os_str()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | if id.is_some() { SEE_MASK_IDLIST } else { 0 },
        lpVerb: verb,
        lpFile: if id.is_some() { PCWSTR::null() } else { PCWSTR(file.as_ptr()) },
        lpIDList: id.map_or(std::ptr::null_mut(), |id| id.0.cast()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(os_error)
}

/// The calling thread needs COM.
pub fn open_folder(dir: &Path) -> Result<(), LaunchError> {
    open_folder_by(PCWSTR::null(), dir)
}

/// Even if there is a window with it already. The calling thread needs COM.
pub fn open_folder_again(dir: &Path) -> Result<(), LaunchError> {
    open_folder_by(w!("opennewwindow"), dir)
}

fn open_folder_by(verb: PCWSTR, dir: &Path) -> Result<(), LaunchError> {
    if !dir.is_dir() {
        return Err(LaunchError::DirMissing(dir.to_path_buf()));
    }
    execute(dir, Some(&Id::of(dir)?), "", None, verb)
}

/// Shows it in the folder it lies in. The calling thread needs COM.
pub fn reveal(path: &Path) -> Result<(), LaunchError> {
    let id = Id::of(path)?;
    unsafe { SHOpenFolderAndSelectItems(id.0, None, 0) }.map_err(os_error)
}

fn os_error(error: windows::core::Error) -> LaunchError {
    match error.code().0 as u32 & 0xffff {
        code if code == ERROR_CANCELLED.0 => LaunchError::Cancelled,
        code => LaunchError::Os(code),
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Takes a typed argument line apart the way Windows does.
pub fn split_args(line: &str) -> Vec<String> {
    // the first word is treated as the program and follows other rules
    let line: Vec<u16> = "x ".encode_utf16().chain(line.encode_utf16()).chain([0]).collect();
    let mut count = 0;
    unsafe {
        let parts = CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count);
        if parts.is_null() {
            return vec![];
        }
        let args = (1..count as usize).map(|i| String::from_utf16_lossy((*parts.add(i)).as_wide())).collect();
        LocalFree(Some(HLOCAL(parts.cast())));
        args
    }
}

/// The reverse of `split_args`, with quotes only where they are needed.
pub fn join_args(args: &[String]) -> String {
    let words = args.iter().map(|arg| {
        if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
            return arg.clone();
        }
        let mut quoted = vec![];
        quote(&mut quoted, OsStr::new(arg));
        String::from_utf16_lossy(&quoted)
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Joins arguments so that `CommandLineToArgvW` splits them back unchanged.
pub(super) fn command_line(program: &OsStr, args: &[OsString]) -> Vec<u16> {
    let mut line = vec![QUOTE];
    line.extend(program.encode_wide());
    line.push(QUOTE);
    for arg in args {
        line.push(b' ' as u16);
        quote(&mut line, arg);
    }
    line.push(0);
    line
}

const QUOTE: u16 = b'"' as u16;

fn quote(line: &mut Vec<u16>, arg: &OsStr) {
    const BACKSLASH: u16 = b'\\' as u16;
    line.push(QUOTE);
    let mut backslashes = 0;
    for unit in arg.encode_wide() {
        if unit == QUOTE {
            // double the backslashes before a quote, plus one to escape the quote itself
            line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
        }
        backslashes = if unit == BACKSLASH { backslashes + 1 } else { 0 };
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    line.push(QUOTE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStringExt;

    const NOWHERE: &str = r"C:\nope\none.exe";

    fn round_trip(args: &[&str]) -> Vec<String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let line = command_line(OsStr::new(r"C:\Program Files\x.exe"), &args);
        assert_eq!(line.last(), Some(&0));
        let mut count = 0;
        unsafe {
            let parts = CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count);
            (1..count as usize)
                .map(|i| OsString::from_wide((*parts.add(i)).as_wide()).into_string().unwrap())
                .collect()
        }
    }

    #[test]
    fn arguments_survive_windows_parsing() {
        let hard =
            [r"C:\", r"E:\a b\", r#"say "hi""#, r#"tail\"#, r#"a\\"b"#, "", "中文 😀", "a&b|c%PATH%", ";"];
        assert_eq!(round_trip(&hard), hard);
    }

    #[test]
    fn typed_arguments_survive_editing() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(split_args(""), args(&[]));
        assert_eq!(split_args(r#"  start --cwd "{dir}"  "a b" "#), args(&["start", "--cwd", "{dir}", "a b"]));
        assert_eq!(join_args(&args(&["start", "--cwd", "{dir}"])), "start --cwd {dir}");
        let hard = args(&["a b", "", r#"say "hi""#, r"C:\x y\", "中文"]);
        assert_eq!(split_args(&join_args(&hard)), hard);
    }

    #[test]
    fn missing_program_reports_the_system_error() {
        let spec = LaunchSpec { program: NOWHERE.into(), args: vec![], cwd: None, new_console: false };
        assert!(matches!(spawn(&spec), Err(LaunchError::Os(2 | 3))));
        let opened = open_program(Path::new(NOWHERE), "");
        assert!(matches!(opened, Err(LaunchError::Os(2 | 3))));
    }

    #[test]
    fn an_entry_gets_its_arguments_and_its_folder() {
        // it has no window
        let script_host = PathBuf::from(r"C:\Windows\System32\wscript.exe");
        let dir = tempfile::tempdir().unwrap();
        let (script, own) = (dir.path().join("say.vbs"), dir.path().join("own folder"));
        std::fs::create_dir(&own).unwrap();
        let say = "Set f = CreateObject(\"Scripting.FileSystemObject\").CreateTextFile(WScript.Arguments(0))\r\n\
                   f.Write CreateObject(\"WScript.Shell\").CurrentDirectory & \"|\" & WScript.Arguments(1)";
        std::fs::write(&script, say).unwrap();
        let _com = crate::win::Com::start();
        let run = |start_in: &Path| {
            let answer = tempfile::Builder::new().tempdir().unwrap();
            let file = answer.path().join("answer.txt");
            let args = format!(r#"//B "{}" "{}" "a b""#, script.display(), file.display());
            let entry = Entry { path: script_host.clone(), args, dir: start_in.into(), ..Entry::default() };
            open_entry(&entry, false).unwrap();
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                if text.ends_with("|a b") {
                    return text.to_lowercase();
                }
                assert!(std::time::Instant::now() < end, "{text}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        assert_eq!(run(&own), format!("{}|a b", own.display()).to_lowercase());
        let beside = r"c:\windows\system32|a b";
        assert_eq!((run(Path::new("")), run(&dir.path().join("gone"))), (beside.into(), beside.into()));

        let gone = Entry { path: NOWHERE.into(), ..Entry::default() };
        assert!(matches!(open_entry(&gone, false), Err(LaunchError::Os(2 | 3))));
        let gone = Entry { is_folder: true, path: r"C:\nope".into(), ..Entry::default() };
        assert_eq!(open_entry(&gone, true), Err(LaunchError::DirMissing(r"C:\nope".into())));
    }

    #[test]
    fn folders_that_open_are_told_apart_from_the_one_that_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let (good, gone) = (dir.path().to_path_buf(), PathBuf::from(r"C:\nope"));
        let quiet = Terminal::Custom {
            program: r"C:\Windows\System32\whoami.exe".into(),
            args: vec!["/user".into()],
        };
        let open = |terminal: &Terminal, dirs: &[&PathBuf]| {
            let dirs = dirs.iter().map(|dir| dir.to_path_buf()).collect();
            open_terminals(terminal, OpenMode::NewWindow, dirs, &Accounts::new(), &FoundTerminals::default())
        };
        assert_eq!(open(&quiet, &[&gone, &good]), (vec![good.clone()], Some(LaunchError::DirMissing(gone))));
        assert_eq!(open(&Terminal::Cmd, &[&good]), (vec![], Some(LaunchError::TerminalMissing)));
        let broken = Terminal::Custom { program: NOWHERE.into(), args: vec![] };
        let (opened, error) = open(&broken, &[&good]);
        assert!(opened.is_empty() && matches!(error, Some(LaunchError::Os(_))));
    }

    #[test]
    fn missing_folder_is_reported() {
        let dir = PathBuf::from(r"C:\nope");
        assert_eq!(open_folder(&dir), Err(LaunchError::DirMissing(dir.clone())));
        let spec = LaunchSpec {
            program: r"C:\Windows\System32\cmd.exe".into(),
            args: vec!["/c".into(), "exit".into()],
            cwd: Some(dir.clone()),
            new_console: true,
        };
        assert_eq!(spawn(&spec), Err(LaunchError::DirMissing(dir)));
    }
}
