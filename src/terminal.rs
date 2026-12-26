//! Which terminals can be used and exactly how each one is started in a folder.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::isolated;
use crate::isolating::Trouble;
use crate::isolation::Shell;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Terminal {
    /// `profile` is a profile GUID; `None` uses Windows Terminal's own default.
    WindowsTerminal {
        profile: Option<String>,
    },
    Pwsh,
    WindowsPowerShell,
    Cmd,
    GitBash,
    /// `{dir}` inside an argument is replaced by the folder.
    Custom {
        program: PathBuf,
        args: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum OpenMode {
    NewWindow,
    NewTab,
}

/// A program and its separate arguments. Never a command line and never a shell.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub new_console: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FoundTerminals {
    pub wt: Option<PathBuf>,
    pub wt_profiles: Vec<WtProfile>,
    /// The GUID of the one Windows Terminal uses by itself.
    pub wt_default: Option<String>,
    pub pwsh: Option<PathBuf>,
    pub powershell: Option<PathBuf>,
    pub cmd: Option<PathBuf>,
    pub git_bash: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WtProfile {
    pub guid: String,
    pub name: String,
    /// What runs in it, as far as that also exists in an isolated terminal.
    pub shell: Option<Shell>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LaunchError {
    TerminalMissing,
    ProfileMissing,
    DirMissing(PathBuf),
    /// The user declined the administrator prompt.
    Cancelled,
    /// There is no isolated terminal in this folder.
    Isolation(PathBuf, Trouble),
    Os(u32),
}

/// Tabs go to a window of our own. With `-w 0` Windows Terminal (1.25.3131) looks through all its windows
/// asynchronously and can crash, taking every open tab with it, if one of them closes meanwhile.
const TAB_WINDOW: &str = "whereleft";

/// Windows Terminal splits its arguments at `;` even inside quotes unless it is written `\;`.
pub fn escape_wt(value: &str) -> String {
    value.replace(';', r"\;")
}

/// Visible profiles from Windows Terminal's `settings.json`, which may contain comments, and which one it uses
/// by itself.
pub fn parse_wt_profiles(jsonc: &str) -> (Vec<WtProfile>, Option<String>) {
    let settings: Value = jsonc_parser::parse_to_serde_value(jsonc, &Default::default()).unwrap_or_default();
    let default = settings["defaultProfile"].as_str().map(String::from);
    // older versions kept the list directly under "profiles"
    let profiles = &settings["profiles"];
    let list = profiles["list"].as_array().or_else(|| profiles.as_array());
    let profiles = list
        .into_iter()
        .flatten()
        .filter(|profile| profile["hidden"] != true)
        .filter_map(|profile| {
            Some(WtProfile {
                guid: profile["guid"].as_str()?.to_string(),
                name: profile["name"].as_str()?.to_string(),
                shell: shell_of(profile),
            })
        })
        .collect();
    (profiles, default)
}

fn shell_of(profile: &Value) -> Option<Shell> {
    match profile["source"].as_str() {
        Some("Windows.Terminal.PowershellCore") => return Some(Shell::Pwsh),
        Some("Git") => return Some(Shell::GitBash),
        _ => {}
    }
    let line = profile["commandline"].as_str()?.to_lowercase();
    // the one in the folder of the system belongs to WSL
    let is_git = line.contains("git") && line.contains("bash.exe");
    let known = [("pwsh", Shell::Pwsh), ("powershell", Shell::PowerShell), ("cmd.exe", Shell::Cmd)];
    let known = known.iter().find(|(name, _)| line.contains(name)).map(|(_, shell)| *shell);
    if is_git { Some(Shell::GitBash) } else { known }
}

/// `mode` only matters to Windows Terminal; the others always open a window per folder.
pub fn build_launches(
    terminal: &Terminal,
    mode: OpenMode,
    dirs: &[PathBuf],
    found: &FoundTerminals,
) -> Result<Vec<LaunchSpec>, LaunchError> {
    let installed = |path: &Option<PathBuf>| path.clone().ok_or(LaunchError::TerminalMissing);
    let per_dir = |program: PathBuf, new_console, args: &dyn Fn(&Path) -> Vec<OsString>| {
        dirs.iter()
            .map(|dir| LaunchSpec {
                program: program.clone(),
                args: args(dir),
                cwd: Some(dir.clone()),
                new_console,
            })
            .collect()
    };
    Ok(match terminal {
        Terminal::WindowsTerminal { profile } => {
            let program = installed(&found.wt)?;
            if let Some(guid) = profile
                && !found.wt_profiles.is_empty()
                && !found.wt_profiles.iter().any(|p| p.guid == *guid)
            {
                return Err(LaunchError::ProfileMissing);
            }
            let tab = |dir: &PathBuf| wt_tab(profile.as_deref(), dir);
            let commands: Vec<Vec<OsString>> = match mode {
                OpenMode::NewWindow => dirs.iter().map(|dir| [wt_window("new"), tab(dir)].concat()).collect(),
                OpenMode::NewTab if dirs.is_empty() => vec![],
                OpenMode::NewTab => {
                    let tabs: Vec<_> = dirs.iter().map(tab).collect();
                    vec![[wt_window(TAB_WINDOW), tabs.join(&OsString::from(";"))].concat()]
                }
            };
            commands
                .into_iter()
                .map(|args| LaunchSpec { program: program.clone(), args, cwd: None, new_console: false })
                .collect()
        }
        Terminal::Pwsh => per_dir(installed(&found.pwsh)?, true, &|_| vec![]),
        Terminal::WindowsPowerShell => per_dir(installed(&found.powershell)?, true, &|_| vec![]),
        Terminal::Cmd => per_dir(installed(&found.cmd)?, true, &|_| vec![]),
        Terminal::GitBash => per_dir(installed(&found.git_bash)?, false, &|dir| {
            let mut option = OsString::from("--cd=");
            option.push(dir);
            vec![option]
        }),
        Terminal::Custom { program, args } => per_dir(program.clone(), true, &|dir| {
            args.iter().map(|arg| arg.replace("{dir}", &dir.to_string_lossy()).into()).collect()
        }),
    })
}

/// The accounts of the environments that terminals are opened in, by folder. The other folders get ordinary ones.
pub type Accounts = HashMap<PathBuf, String>;

/// Makes these isolated terminals where there is an account in `accounts`, which has one place for each of the
/// folders in `launches`. `exe` is this program, which starts the shell under the account.
pub fn isolate(
    launches: Vec<LaunchSpec>,
    terminal: &Terminal,
    accounts: &[Option<&String>],
    exe: &Path,
    found: &FoundTerminals,
) -> Vec<LaunchSpec> {
    let shell = match terminal {
        Terminal::Pwsh => Shell::Pwsh,
        Terminal::Cmd => Shell::Cmd,
        Terminal::GitBash => Shell::GitBash,
        Terminal::WindowsTerminal { profile } => {
            let guid = profile.as_ref().or(found.wt_default.as_ref());
            let profile = found.wt_profiles.iter().find(|profile| Some(&profile.guid) == guid);
            profile.and_then(|profile| profile.shell).unwrap_or_default()
        }
        Terminal::WindowsPowerShell | Terminal::Custom { .. } => Shell::PowerShell,
    };
    let mut accounts = accounts.iter().copied();
    let mut change = |launch: LaunchSpec| {
        if !has_tabs(terminal) {
            let Some(account) = accounts.next().flatten() else { return launch };
            let args = [isolated::OUTSIDE.into(), account.into(), shell.to_string().into()];
            return LaunchSpec { program: exe.into(), args: args.into(), new_console: false, ..launch };
        }
        let mut tab = |tab: &[OsString]| {
            let Some(account) = accounts.next().flatten() else { return tab.to_vec() };
            // a terminal does not wait for a program with windows, but it does for the command prompt, which in
            // turn waits for us
            let line = format!(r#""{}" {} {account} {shell}"#, exe.display(), isolated::OUTSIDE);
            let command = ["cmd.exe", "/d", "/s", "/c", &escape_wt(&line)].map(OsString::from);
            [tab, &command].concat()
        };
        let tabs: Vec<Vec<OsString>> = launch.args.split(|arg| arg == ";").map(&mut tab).collect();
        LaunchSpec { args: tabs.join(&OsString::from(";")), ..launch }
    };
    launches.into_iter().map(&mut change).collect()
}

/// A single window with a tab for every folder, right where it belongs. Terminals without tabs open one window
/// per folder wherever they like.
pub fn build_window(
    terminal: &Terminal,
    dirs: &[PathBuf],
    corner: Option<(i32, i32)>,
    found: &FoundTerminals,
) -> Result<Vec<LaunchSpec>, LaunchError> {
    let mut launches = build_launches(terminal, OpenMode::NewTab, dirs, found)?;
    if has_tabs(terminal)
        && let Some(launch) = launches.first_mut()
    {
        let mut window = wt_window("new");
        if let Some((x, y)) = corner {
            window.extend(["--pos".into(), format!("{x},{y}").into()]);
        }
        launch.args.splice(..wt_window(TAB_WINDOW).len(), window);
    }
    Ok(launches)
}

pub fn has_tabs(terminal: &Terminal) -> bool {
    matches!(terminal, Terminal::WindowsTerminal { .. })
}

fn wt_window(id: &str) -> Vec<OsString> {
    vec!["-w".into(), id.into()]
}

fn wt_tab(profile: Option<&str>, dir: &Path) -> Vec<OsString> {
    let mut args = vec!["new-tab".into()];
    if let Some(guid) = profile {
        args.extend(["-p".into(), escape_wt(guid).into()]);
    }
    args.extend(["-d".into(), escape_wt(&dir.to_string_lossy()).into()]);
    args
}

/// Everything the user can pick, in a fixed order. A custom terminal is listed while it is the current one.
pub fn choices(found: &FoundTerminals, current: &Terminal) -> Vec<(Terminal, OpenMode)> {
    let profile = match current {
        Terminal::WindowsTerminal { profile } => profile.clone(),
        _ => None,
    };
    let wt = Terminal::WindowsTerminal { profile };
    let custom = matches!(current, Terminal::Custom { .. });
    [
        (found.wt.is_some(), wt.clone(), OpenMode::NewWindow),
        (found.wt.is_some(), wt, OpenMode::NewTab),
        (found.pwsh.is_some(), Terminal::Pwsh, OpenMode::NewWindow),
        (found.powershell.is_some(), Terminal::WindowsPowerShell, OpenMode::NewWindow),
        (found.cmd.is_some(), Terminal::Cmd, OpenMode::NewWindow),
        (found.git_bash.is_some(), Terminal::GitBash, OpenMode::NewWindow),
        (custom, current.clone(), OpenMode::NewWindow),
    ]
    .into_iter()
    .filter_map(|(available, terminal, mode)| available.then_some((terminal, mode)))
    .collect()
}

pub fn detect() -> FoundTerminals {
    let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
    let (local, windows) = (var("LOCALAPPDATA"), var("SystemRoot"));
    let on_path = |exe: &str| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).map(|dir| dir.join(exe)).find(|file| exists(file))
    };
    let first = |candidates: &[PathBuf]| candidates.iter().find(|file| exists(file)).cloned();

    let settings = [
        r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json",
        r"Packages\Microsoft.WindowsTerminalPreview_8wekyb3d8bbwe\LocalState\settings.json",
        r"Microsoft\Windows Terminal\settings.json",
    ]
    .iter()
    .find_map(|file| std::fs::read_to_string(local.join(file)).ok());
    let git_beside = on_path("git.exe")
        .and_then(|git| Some(git.parent()?.parent()?.join("git-bash.exe")))
        .unwrap_or_default();

    let (wt_profiles, wt_default) = settings.map(|text| parse_wt_profiles(&text)).unwrap_or_default();
    FoundTerminals {
        wt: first(&[local.join(r"Microsoft\WindowsApps\wt.exe")]).or_else(|| on_path("wt.exe")),
        wt_profiles,
        wt_default,
        pwsh: first(&[var("ProgramFiles").join(r"PowerShell\7\pwsh.exe")]).or_else(|| on_path("pwsh.exe")),
        powershell: first(&[windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe")]),
        cmd: first(&[windows.join(r"System32\cmd.exe")]),
        git_bash: first(&[var("ProgramFiles").join(r"Git\git-bash.exe"), git_beside]),
    }
}

/// Store aliases such as `wt.exe` are links that cannot be opened, only looked at.
fn exists(file: &Path) -> bool {
    file.is_absolute() && std::fs::symlink_metadata(file).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> FoundTerminals {
        FoundTerminals {
            wt: Some(r"C:\wt.exe".into()),
            wt_profiles: vec![WtProfile { guid: "{g}".into(), name: "PowerShell".into(), shell: None }],
            wt_default: None,
            pwsh: Some(r"C:\pwsh.exe".into()),
            powershell: Some(r"C:\powershell.exe".into()),
            cmd: Some(r"C:\cmd.exe".into()),
            git_bash: Some(r"C:\git-bash.exe".into()),
        }
    }

    fn wt(profile: Option<&str>) -> Terminal {
        Terminal::WindowsTerminal { profile: profile.map(Into::into) }
    }

    fn dirs(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn args(spec: &LaunchSpec) -> Vec<&str> {
        spec.args.iter().map(|a| a.to_str().unwrap()).collect()
    }

    #[test]
    fn new_window_is_one_launch_per_dir() {
        let specs =
            build_launches(&wt(Some("{g}")), OpenMode::NewWindow, &dirs(&[r"E:\A;B", r"C:\"]), &found())
                .unwrap();
        assert_eq!(specs.len(), 2);
        assert_eq!(args(&specs[0]), ["-w", "new", "new-tab", "-p", "{g}", "-d", r"E:\A\;B"]);
        assert_eq!(args(&specs[1]), ["-w", "new", "new-tab", "-p", "{g}", "-d", r"C:\"]);
        assert_eq!(specs[0].program, PathBuf::from(r"C:\wt.exe"));
    }

    #[test]
    fn new_tab_is_one_launch_with_separators() {
        let specs =
            build_launches(&wt(None), OpenMode::NewTab, &dirs(&[r"E:\a", r"E:\b"]), &found()).unwrap();
        assert_eq!(specs.len(), 1);
        assert_eq!(
            args(&specs[0]),
            ["-w", "whereleft", "new-tab", "-d", r"E:\a", ";", "new-tab", "-d", r"E:\b"]
        );
    }

    #[test]
    fn no_folders_means_no_launches() {
        assert_eq!(build_launches(&wt(None), OpenMode::NewTab, &[], &found()), Ok(vec![]));
    }

    #[test]
    fn shells_start_in_the_folder_without_arguments() {
        for (terminal, program) in [
            (Terminal::Pwsh, r"C:\pwsh.exe"),
            (Terminal::WindowsPowerShell, r"C:\powershell.exe"),
            (Terminal::Cmd, r"C:\cmd.exe"),
        ] {
            let specs =
                build_launches(&terminal, OpenMode::NewWindow, &dirs(&[r"E:\a & b"]), &found()).unwrap();
            let expected = LaunchSpec {
                program: program.into(),
                args: vec![],
                cwd: Some(r"E:\a & b".into()),
                new_console: true,
            };
            assert_eq!(specs, [expected]);
        }
    }

    fn isolated(
        terminal: &Terminal,
        mode: OpenMode,
        dirs: &[PathBuf],
        exe: &Path,
        found: &FoundTerminals,
    ) -> Vec<LaunchSpec> {
        let account = "whereleft-1f".to_string();
        let launches = build_launches(terminal, mode, dirs, found).unwrap();
        isolate(launches, terminal, &vec![Some(&account); dirs.len()], exe, found)
    }

    #[test]
    fn a_window_can_have_isolated_and_ordinary_tabs() {
        let dirs = dirs(&[r"E:\a", r"E:\b", r"E:\c"]);
        let account = "x".to_string();
        let which = |terminal: &Terminal, launches: Vec<LaunchSpec>| -> Vec<Vec<bool>> {
            let launches =
                isolate(launches, terminal, &[None, Some(&account), None], Path::new("w.exe"), &found());
            let is_isolated =
                |args: &[OsString]| args.iter().any(|arg| arg.to_str().unwrap().contains("--isolated"));
            launches
                .iter()
                .map(|launch| launch.args.split(|arg| arg == ";").map(is_isolated).collect())
                .collect()
        };
        for terminal in [wt(None), Terminal::Cmd] {
            let build = |mode| build_launches(&terminal, mode, &dirs, &found()).unwrap();
            assert_eq!(which(&terminal, build(OpenMode::NewWindow)), [[false], [true], [false]]);
            let window = build_window(&terminal, &dirs, Some((1, 2)), &found()).unwrap();
            if has_tabs(&terminal) {
                assert_eq!(which(&terminal, build(OpenMode::NewTab)), [[false, true, false]]);
                assert_eq!(which(&terminal, window), [[false, true, false]]);
            }
        }
    }

    #[test]
    fn an_isolated_terminal_runs_what_the_profile_does() {
        let settings = r#"{"defaultProfile": "{2}", "profiles": [
            {"guid": "{1}", "name": "a", "commandline": "%SystemRoot%\\System32\\cmd.exe"},
            {"guid": "{2}", "name": "b", "source": "Windows.Terminal.PowershellCore"},
            {"guid": "{3}", "name": "c", "commandline": "\"C:\\Program Files\\Git\\bin\\bash.exe\" -i -l"},
            {"guid": "{4}", "name": "d", "source": "Git"},
            {"guid": "{5}", "name": "e", "commandline": "C:\\Windows\\System32\\bash.exe"},
            {"guid": "{6}", "name": "f", "commandline": "ssh server"}]}"#;
        let (wt_profiles, wt_default) = parse_wt_profiles(settings);
        let found = FoundTerminals { wt_profiles, wt_default, ..found() };
        let shell = |profile: Option<&str>| {
            let dirs = dirs(&[r"E:\a"]);
            let exe = Path::new("w.exe");
            let launches = isolated(&wt(profile), OpenMode::NewTab, &dirs, exe, &found);
            args(&launches[0]).last().unwrap().rsplit(' ').next().unwrap().to_string()
        };
        assert_eq!(shell(None), "pwsh");
        let each = ["{1}", "{2}", "{3}", "{4}", "{5}", "{6}"].map(|guid| shell(Some(guid)));
        assert_eq!(each, ["cmd", "pwsh", "git-bash", "git-bash", "powershell", "powershell"]);
    }

    #[test]
    fn isolated_terminals_go_through_this_program() {
        let exe = Path::new(r"C:\a (b)\whereleft.exe");
        let dirs = [PathBuf::from(r"E:\a"), r"E:\b;c".into()];
        let build = |terminal: &Terminal, mode| {
            let launches = isolated(terminal, mode, &dirs, exe, &found());
            let args = |launch: &LaunchSpec| {
                launch.args.iter().map(|arg| arg.to_str().unwrap().to_string()).collect::<Vec<_>>()
            };
            launches
                .iter()
                .map(|launch| (launch.program.clone(), args(launch), launch.cwd.clone()))
                .collect::<Vec<_>>()
        };
        let line = r#""C:\a (b)\whereleft.exe" --isolated-terminal whereleft-1f powershell"#;
        let command = ["cmd.exe", "/d", "/s", "/c", line];
        let tabs = &build(&wt(None), OpenMode::NewTab)[0].1;
        let expected = [
            ["-w", "whereleft", "new-tab", "-d", r"E:\a"].as_slice(),
            &command,
            &[";", "new-tab", "-d", r"E:\b\;c"],
            &command,
        ];
        assert_eq!(*tabs, expected.concat());
        assert_eq!(build(&wt(None), OpenMode::NewWindow).len(), 2);
        // without Windows Terminal it opens a window of its own
        let alone = &build(&Terminal::GitBash, OpenMode::NewWindow)[1];
        let args = ["--isolated-terminal", "whereleft-1f", "git-bash"].map(String::from).to_vec();
        assert_eq!(*alone, (exe.into(), args, Some(dirs[1].clone())));
    }

    #[test]
    fn git_bash_gets_the_folder_as_an_option() {
        let specs =
            build_launches(&Terminal::GitBash, OpenMode::NewTab, &dirs(&[r"E:\a b"]), &found()).unwrap();
        assert_eq!(args(&specs[0]), [r"--cd=E:\a b"]);
        assert!(!specs[0].new_console);
    }

    #[test]
    fn custom_replaces_dir_per_argument() {
        let custom = Terminal::Custom {
            program: r"C:\wezterm-gui.exe".into(),
            args: vec!["start".into(), "--cwd".into(), "{dir}".into()],
        };
        let specs = build_launches(&custom, OpenMode::NewWindow, &dirs(&[r"E:\a & b"]), &found()).unwrap();
        assert_eq!(args(&specs[0]), ["start", "--cwd", r"E:\a & b"]);
        assert_eq!(specs[0].cwd, Some(r"E:\a & b".into()));
    }

    #[test]
    fn missing_terminal_is_an_error_not_a_fallback() {
        let none = FoundTerminals::default();
        for terminal in
            [wt(None), Terminal::Pwsh, Terminal::WindowsPowerShell, Terminal::Cmd, Terminal::GitBash]
        {
            let result = build_launches(&terminal, OpenMode::NewWindow, &dirs(&[r"E:\a"]), &none);
            assert_eq!(result, Err(LaunchError::TerminalMissing));
        }
    }

    #[test]
    fn deleted_profile_is_an_error_but_unreadable_settings_are_not() {
        let open = |found: &FoundTerminals| {
            build_launches(&wt(Some("{gone}")), OpenMode::NewWindow, &dirs(&[r"E:\a"]), found)
        };
        assert_eq!(open(&found()), Err(LaunchError::ProfileMissing));
        assert!(open(&FoundTerminals { wt_profiles: vec![], ..found() }).is_ok());
    }

    #[test]
    fn every_semicolon_is_escaped() {
        assert_eq!(escape_wt("a;;b"), r"a\;\;b");
        assert_eq!(escape_wt(r"E:\;x"), r"E:\\;x");
        assert_eq!(escape_wt("plain"), "plain");
    }

    #[test]
    fn profiles_accept_comments_and_trailing_commas() {
        let text = r#"{
            // user settings
            "profiles": {
                "defaults": {},
                "list": [
                    { "guid": "{1}", "name": "PowerShell" },
                    { "guid": "{2}", "name": "旧的", "hidden": true },
                    { "name": "no guid" },
                    /* note */ { "guid": "{3}", "name": "Ubuntu", "hidden": false, },
                ],
            },
        }"#;
        let names: Vec<_> = parse_wt_profiles(text).0.into_iter().map(|p| (p.guid, p.name)).collect();
        assert_eq!(names, [("{1}".into(), "PowerShell".into()), ("{3}".into(), "Ubuntu".to_string())]);
    }

    #[test]
    fn unreadable_settings_have_no_profiles() {
        assert!(parse_wt_profiles("{ broken").0.is_empty());
        assert!(parse_wt_profiles("").0.is_empty());
        assert!(parse_wt_profiles(r#"{"profiles": 3}"#).0.is_empty());
    }

    #[test]
    fn old_settings_layout_is_understood() {
        assert_eq!(parse_wt_profiles(r#"{"profiles":[{"guid":"{1}","name":"cmd"}]}"#).0.len(), 1);
    }

    #[test]
    fn only_installed_terminals_can_be_picked() {
        let some = FoundTerminals { pwsh: None, git_bash: None, ..found() };
        let current = wt(Some("{g}"));
        assert_eq!(
            choices(&some, &current),
            [
                (current.clone(), OpenMode::NewWindow),
                (current.clone(), OpenMode::NewTab),
                (Terminal::WindowsPowerShell, OpenMode::NewWindow),
                (Terminal::Cmd, OpenMode::NewWindow),
            ]
        );
        let custom = Terminal::Custom { program: r"C:\w.exe".into(), args: vec![] };
        assert_eq!(choices(&FoundTerminals::default(), &custom), [(custom, OpenMode::NewWindow)]);
    }

    #[test]
    fn detects_the_shells_every_windows_has() {
        let found = detect();
        assert!(found.cmd.as_deref().is_some_and(Path::is_file));
        assert!(found.powershell.as_deref().is_some_and(Path::is_file));
    }
}
