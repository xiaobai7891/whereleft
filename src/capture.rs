//! Turns what is running right now into things that can be opened again later.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::history::path_key;
use crate::isolated;

/// A process ID alone is reused by Windows; together with the start time it is unique.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProcId {
    pub pid: u32,
    pub created: u64,
}

#[derive(Clone, Debug)]
pub struct ProcInfo {
    pub id: ProcId,
    pub parent: u32,
    /// Only the file name when the full path could not be read.
    pub exe: PathBuf,
    /// Read for shells, coding agents and whatever has a window; looked at and forgotten, never stored.
    pub args: Option<Vec<String>>,
    pub cwd: Option<PathBuf>,
    /// The folder as the process sees it, if it runs in an isolated terminal. `cwd` is that of the terminal then:
    /// inside it can be a drive of its own.
    pub seen: Option<PathBuf>,
}

/// This shows an isolated terminal: it is this program, or the shell that starts it. Windows Terminal, which has
/// been told to start that shell, does not count.
pub fn shows_isolated(process: &ProcInfo) -> bool {
    let args = process.args.as_deref().unwrap_or_default();
    let mut words = args.iter().flat_map(|arg| arg.split_whitespace());
    args.get(1).is_some_and(|arg| arg == isolated::OUTSIDE)
        || stem(&process.exe) == "cmd" && words.any(|word| word == isolated::OUTSIDE)
}

/// Finds out what runs in isolated terminals, and where these are.
pub fn place_isolated(procs: &mut [ProcInfo]) {
    if !procs.iter().any(shows_isolated) {
        return;
    }
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.id.pid, p)).collect();
    // the outermost one: what runs inside can call itself whatever it likes
    let terminal = |process: &ProcInfo| {
        let own = by_pid.get(&process.id.pid).copied();
        let above = own.into_iter().chain(ancestors(process, &by_pid));
        above.filter(|process| shows_isolated(process)).last()?.cwd.clone()
    };
    let places: Vec<Option<PathBuf>> = procs.iter().map(terminal).collect();
    for (process, place) in procs.iter_mut().zip(places) {
        if place.is_some() && process.cwd.is_some() {
            process.seen = std::mem::replace(&mut process.cwd, place);
        }
    }
}

#[derive(Default)]
pub struct RawState {
    /// Processes with a window the user can see or bring back from the taskbar.
    pub window_pids: Vec<u32>,
    pub procs: Vec<ProcInfo>,
    /// Folders open in File Explorer.
    pub folders: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    App,
    Browser,
    /// Had a window earlier and only runs in the background now.
    Tray,
    /// A terminal in which Claude Code is running.
    ClaudeDir,
    ShellDir,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kind: ItemKind,
    pub path: PathBuf,
    pub name: String,
}

impl Item {
    pub fn new(kind: ItemKind, path: &Path) -> Self {
        // drops a trailing backslash but keeps the one of a drive root
        let path: PathBuf = path.components().collect();
        let name = match kind {
            ItemKind::App | ItemKind::Browser | ItemKind::Tray => path.file_stem(),
            ItemKind::ClaudeDir | ItemKind::ShellDir | ItemKind::Folder => path.file_name(),
        };
        let name = name.unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        Self { kind, path, name }
    }

    /// Stays the same between sessions.
    pub fn key(&self) -> String {
        format!("{:?} {}", self.kind, path_key(&self.path))
    }
}

pub struct Env {
    pub home: PathBuf,
    pub windows: PathBuf,
    pub temp: PathBuf,
    pub self_exe: PathBuf,
}

impl Env {
    pub fn current() -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from).unwrap_or_default();
        Self {
            home: var("USERPROFILE"),
            windows: var("SystemRoot"),
            // TEMP itself may be a short 8.3 path
            temp: var("LOCALAPPDATA").join("Temp"),
            self_exe: std::env::current_exe().unwrap_or_default(),
        }
    }
}

const SHELLS: [&str; 4] = ["pwsh", "powershell", "cmd", "bash"];
pub const TERMINALS: [&str; 4] = ["windowsterminal", "wezterm-gui", "alacritty", "mintty"];
const BROWSERS: [&str; 2] = ["chrome", "msedge"];
/// Terminals are restored through their folders; an interpreter says nothing without its script.
const NOT_PROGRAMS: [&str; 16] = [
    "windowsterminal",
    "wt",
    "openconsole",
    "conhost",
    "sh",
    "mintty",
    "git-bash",
    "wezterm-gui",
    "alacritty",
    "explorer",
    "python",
    "pythonw",
    "py",
    "node",
    "java",
    "javaw",
];
/// They show the windows of others, or are nothing without their arguments.
const HOSTS: [&str; 7] =
    ["applicationframehost", "rundll32", "dllhost", "mmc", "mshta", "wscript", "cscript"];
const INSTALLERS: [&str; 4] = ["setup", "install", "unins", "updat"];

/// `seen` remembers which processes ever had a window; pass the same set every time.
pub fn classify(raw: &RawState, seen: &mut HashSet<ProcId>, env: &Env) -> Vec<Item> {
    let running: HashSet<ProcId> = raw.procs.iter().map(|p| p.id).collect();
    seen.retain(|id| running.contains(id));
    let has_window: HashSet<u32> = raw.window_pids.iter().copied().collect();
    seen.extend(raw.procs.iter().map(|p| p.id).filter(|id| has_window.contains(&id.pid)));
    let exes_with_window: HashSet<String> =
        raw.procs.iter().filter(|p| has_window.contains(&p.id.pid)).map(|p| path_key(&p.exe)).collect();

    let by_pid: HashMap<u32, &ProcInfo> = raw.procs.iter().map(|p| (p.id.pid, p)).collect();
    let claudes: Vec<&ProcInfo> = raw.procs.iter().filter(|p| is_claude(p)).collect();
    let shells_with_claude: HashSet<u32> =
        claudes.iter().flat_map(|p| ancestors(p, &by_pid)).map(|p| p.id.pid).collect();

    let mut items = Vec::new();
    for process in &raw.procs {
        let name = stem(&process.exe);
        let window = has_window.contains(&process.id.pid);
        if BROWSERS.contains(&name.as_str()) {
            if window && process.args.is_some() && !has_own_profile(process) {
                items.push(Item::new(ItemKind::Browser, &process.exe));
            }
        } else if SHELLS.contains(&name.as_str()) {
            let in_terminal = ancestors(process, &by_pid)
                .next()
                .is_some_and(|parent| stem(&parent.exe) == "windowsterminal");
            if let Some(dir) = &process.cwd
                && in_terminal
                && !shells_with_claude.contains(&process.id.pid)
                && path_key(dir) != path_key(&env.home)
                && !is_under(dir, &env.windows)
            {
                items.push(Item::new(ItemKind::ShellDir, dir));
            }
        } else if is_program(&process.exe, &name, env) && !has_own_profile(process) {
            if window {
                items.push(Item::new(ItemKind::App, &process.exe));
            } else if seen.contains(&process.id) && !exes_with_window.contains(&path_key(&process.exe)) {
                items.push(Item::new(ItemKind::Tray, &process.exe));
            }
        }
    }
    for claude in claudes {
        let nested = ancestors(claude, &by_pid).any(is_claude);
        let in_shell = ancestors(claude, &by_pid).any(|p| SHELLS.contains(&stem(&p.exe).as_str()));
        if let Some(dir) = &claude.cwd
            && in_shell
            && !nested
        {
            items.push(Item::new(ItemKind::ClaudeDir, dir));
        }
    }
    items.extend(raw.folders.iter().map(|dir| Item::new(ItemKind::Folder, dir)));

    items.sort_by_cached_key(|item| (item.kind, path_key(&item.path)));
    items.dedup_by_key(|item| item.key());
    items
}

/// The name of a program. One that updates itself while it is running renames its file, to `agy.exe.1798.old`
/// for example.
pub fn stem(exe: &Path) -> String {
    let name = exe.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    name.split_once(".exe").map_or(name.as_str(), |(stem, _)| stem).to_string()
}

/// `history::path_key` of every folder a terminal is open in, whoever opened it.
pub fn terminal_dirs(raw: &RawState) -> HashSet<String> {
    let by_pid: HashMap<u32, &ProcInfo> = raw.procs.iter().map(|p| (p.id.pid, p)).collect();
    let is_shell = |p: &ProcInfo| SHELLS.contains(&stem(&p.exe).as_str());
    let in_terminal = |process: &&ProcInfo| {
        if is_claude(process) {
            return ancestors(process, &by_pid).any(is_shell);
        }
        // a console window belongs to the shell itself
        is_shell(process)
            && (raw.window_pids.contains(&process.id.pid)
                || ancestors(process, &by_pid)
                    .find(|p| !is_shell(p))
                    .is_some_and(|p| TERMINALS.contains(&stem(&p.exe).as_str())))
    };
    raw.procs.iter().filter(in_terminal).filter_map(|p| p.cwd.as_deref()).map(path_key).collect()
}

pub fn is_under(path: &Path, dir: &Path) -> bool {
    path_key(path).starts_with(&format!("{}\\", path_key(dir)))
}

fn is_program(exe: &Path, name: &str, env: &Env) -> bool {
    !is_under(exe, &env.windows) && can_start(exe, name, env)
}

/// The window of this one belongs to a program the user can start. Unlike `classify` this includes the small
/// ones that come with Windows.
pub fn is_users_program(process: &ProcInfo, env: &Env) -> bool {
    let (exe, name) = (&process.exe, stem(&process.exe));
    let is_part_of_windows = is_under(exe, &env.windows) && {
        let dir = exe.parent().map(path_key).unwrap_or_default();
        let own_dirs = ["", "System32", "SysWOW64"].map(|dir| path_key(&env.windows.join(dir)));
        !own_dirs.contains(&dir) || HOSTS.contains(&name.as_str())
    };
    // without its arguments nobody knows who has started a browser
    let is_known = process.args.is_some() || !BROWSERS.contains(&name.as_str());
    !is_part_of_windows && is_known && can_start(exe, &name, env) && !has_own_profile(process)
}

fn can_start(exe: &Path, name: &str, env: &Env) -> bool {
    exe.is_absolute()
        && !is_under(exe, &env.temp)
        && !path_key(exe).contains(r"\windowsapps\")
        && path_key(exe) != path_key(&env.self_exe)
        && !NOT_PROGRAMS.contains(&name)
        && !INSTALLERS.iter().any(|part| name.contains(part))
}

/// Started by a script or another program for a purpose of its own. Opening it plainly would not bring the
/// same thing back.
pub fn has_own_profile(process: &ProcInfo) -> bool {
    const FLAGS: [&str; 3] = ["--remote-debugging-port", "--remote-debugging-pipe", "--user-data-dir"];
    process.args.iter().flatten().any(|arg| FLAGS.iter().any(|flag| arg.starts_with(flag)))
}

pub fn is_claude(process: &ProcInfo) -> bool {
    match stem(&process.exe).as_str() {
        "claude" => true,
        "node" => process.args.as_ref().is_some_and(|args| {
            args.iter().any(|arg| arg.replace('\\', "/").contains("@anthropic-ai/claude-code"))
        }),
        _ => false,
    }
}

/// Parent, grandparent and so on, as far as they are still running.
pub fn ancestors<'a>(
    process: &ProcInfo,
    by_pid: &HashMap<u32, &'a ProcInfo>,
) -> impl Iterator<Item = &'a ProcInfo> {
    let mut current = (process.parent, process.id);
    // reused numbers could form a circle
    (0..64).map_while(move |_| {
        let (parent, child) = current;
        // a parent that is younger than its child is a stranger with a reused number
        let found =
            by_pid.get(&parent).copied().filter(|p| p.id.created <= child.created && p.id != child)?;
        current = (found.parent, found.id);
        Some(found)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ItemKind::*;

    fn env() -> Env {
        Env {
            home: r"C:\Users\me".into(),
            windows: r"C:\Windows".into(),
            temp: r"C:\Users\me\AppData\Local\Temp".into(),
            self_exe: r"D:\tools\whereleft.exe".into(),
        }
    }

    fn proc(pid: u32, parent: u32, exe: &str) -> ProcInfo {
        let id = ProcId { pid, created: pid as u64 };
        ProcInfo { id, parent, exe: exe.into(), args: None, cwd: None, seen: None }
    }

    fn with_args(proc: ProcInfo, args: &[&str]) -> ProcInfo {
        ProcInfo { args: Some(args.iter().map(|arg| arg.to_string()).collect()), ..proc }
    }

    fn in_dir(proc: ProcInfo, dir: &str) -> ProcInfo {
        ProcInfo { cwd: Some(dir.into()), ..proc }
    }

    fn run(window_pids: &[u32], procs: Vec<ProcInfo>) -> Vec<(ItemKind, String)> {
        run_seen(window_pids, procs, &mut HashSet::new())
    }

    fn run_seen(
        window_pids: &[u32],
        procs: Vec<ProcInfo>,
        seen: &mut HashSet<ProcId>,
    ) -> Vec<(ItemKind, String)> {
        let raw = RawState { window_pids: window_pids.into(), procs, folders: vec![] };
        let items = classify(&raw, seen, &env());
        items.into_iter().map(|item| (item.kind, item.path.to_string_lossy().into_owned())).collect()
    }

    const TELEGRAM: &str = r"D:\apps\Telegram\Telegram.exe";
    const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    const WT: &str = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1\WindowsTerminal.exe";
    const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
    const CLAUDE: &str = r"C:\Users\me\.local\bin\claude.exe";

    #[test]
    fn programs_with_a_window_are_listed_once() {
        let procs =
            vec![proc(1, 0, TELEGRAM), proc(2, 0, &TELEGRAM.to_uppercase()), proc(3, 0, r"D:\apps\x.exe")];
        assert_eq!(run(&[1, 2], procs), [(App, TELEGRAM.into())]);
    }

    #[test]
    fn programs_in_an_isolated_terminal_are_where_that_is() {
        const OWN: &str = r"D:\tools\whereleft.exe";
        let cmd = r"C:\Windows\System32\cmd.exe";
        let line =
            [cmd, "/d", "/s", "/c", r"D:\tools\whereleft.exe --isolated-terminal whereleft-1f powershell"];
        // it says the same as the one that shows its terminal
        let pretender = with_args(in_dir(proc(7, 6, cmd), r"W:\src"), &["cmd", "--isolated-terminal"]);
        let mut procs = vec![
            with_args(proc(1, 0, WT), &[&[WT, "-w", "new", "new-tab"], &line[..]].concat()),
            with_args(in_dir(proc(2, 1, cmd), r"E:\a"), &line),
            with_args(
                in_dir(proc(3, 2, OWN), r"E:\a"),
                &[OWN, "--isolated-terminal", "whereleft-1f", "powershell"],
            ),
            in_dir(proc(4, 3, OWN), r"C:\"),
            in_dir(proc(5, 4, PWSH), r"W:\"),
            in_dir(proc(6, 5, CLAUDE), r"W:\src"),
            pretender,
            proc(8, 5, r"C:\Windows\System32\ping.exe"),
            in_dir(proc(9, 1, PWSH), r"E:\b"),
        ];
        place_isolated(&mut procs);
        let places: Vec<_> = procs.iter().map(|p| p.cwd.as_deref().and_then(Path::to_str)).collect();
        let a = Some(r"E:\a");
        assert_eq!(places, [None, a, a, a, a, a, a, None, Some(r"E:\b")]);
        assert_eq!(procs[5].seen.as_deref(), Some(Path::new(r"W:\src")));
        assert_eq!((&procs[7].seen, &procs[8].seen), (&None, &None));
        // and that is what gets recorded
        assert_eq!(run(&[1], procs), [(ClaudeDir, r"E:\a".into()), (ShellDir, r"E:\b".into())]);
    }

    #[test]
    fn small_programs_of_windows_belong_to_the_user_too() {
        let is_users = |exe: &str, args: &[&str]| is_users_program(&with_args(proc(1, 0, exe), args), &env());
        for exe in [r"C:\Windows\System32\notepad.exe", r"c:\windows\regedit.exe", TELEGRAM, CHROME] {
            assert!(is_users(exe, &[]), "{exe}");
        }
        for exe in [
            r"C:\Windows\explorer.exe",
            r"C:\Windows\System32\ApplicationFrameHost.exe",
            r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe",
            r"C:\Windows\SystemApps\Host_1\TextInputHost.exe",
            r"C:\Program Files\WindowsApps\Some.App_1\app.exe",
            r"D:\tools\whereleft.exe",
            WT,
        ] {
            assert!(!is_users(exe, &[]), "{exe}");
        }
        assert!(!is_users(CHROME, &["chrome.exe", "--remote-debugging-port=0"]));
        assert!(!is_users_program(&proc(1, 0, CHROME), &env()));
    }

    #[test]
    fn system_parts_installers_and_script_hosts_are_not_programs() {
        for exe in [
            r"C:\Windows\System32\notepad.exe",
            r"c:\windows\explorer.exe",
            r"C:\Users\me\AppData\Local\Temp\is-1\app.exe",
            r"C:\Program Files\WindowsApps\Some.App_1\app.exe",
            r"D:\tools\WHERELEFT.exe",
            WT,
            PWSH,
            r"C:\Program Files\Git\usr\bin\mintty.exe",
            r"D:\Downloads\Telegram-Setup.exe",
            r"D:\apps\x\Installer.exe",
            r"D:\apps\x\unins000.exe",
            r"D:\apps\x\AutoUpdate.exe",
            r"C:\Program Files\Python312\pythonw.exe",
            r"C:\Program Files\nodejs\node.exe",
            "unreadable.exe",
        ] {
            assert_eq!(run(&[1], vec![proc(1, 0, exe)]), [], "{exe}");
        }
        // similar names and folders are fine
        for exe in [r"C:\WindowsTools\app.exe", r"D:\python-ide\ide.exe"] {
            assert_eq!(run(&[1], vec![proc(1, 0, exe)]), [(App, exe.into())]);
        }
    }

    #[test]
    fn tray_app_that_had_a_window_is_listed() {
        let mut seen = HashSet::new();
        assert_eq!(run_seen(&[1], vec![proc(1, 0, TELEGRAM)], &mut seen), [(App, TELEGRAM.into())]);
        assert_eq!(run_seen(&[], vec![proc(1, 0, TELEGRAM)], &mut seen), [(Tray, TELEGRAM.into())]);
        // another process of the same program still has a window
        let both = vec![proc(1, 0, TELEGRAM), proc(2, 0, TELEGRAM)];
        assert_eq!(run_seen(&[2], both, &mut seen), [(App, TELEGRAM.into())]);
        // it was closed, and Windows gave its number to something else
        let reused = ProcInfo { id: ProcId { pid: 1, created: 99 }, ..proc(1, 0, TELEGRAM) };
        assert_eq!(run_seen(&[], vec![reused], &mut seen), []);
    }

    #[test]
    fn tray_app_never_seen_is_not_listed() {
        assert_eq!(run(&[], vec![proc(1, 0, TELEGRAM)]), []);
    }

    #[test]
    fn processes_that_ended_are_forgotten() {
        let mut seen = HashSet::new();
        run_seen(&[1], vec![proc(1, 0, TELEGRAM)], &mut seen);
        run_seen(&[], vec![], &mut seen);
        assert!(seen.is_empty());
    }

    #[test]
    fn everyday_browser_is_listed_and_automated_ones_are_not() {
        let chrome = |pid, args: &[&str]| with_args(proc(pid, 0, CHROME), args);
        assert_eq!(run(&[1], vec![chrome(1, &["chrome.exe", "--restart"])]), [(Browser, CHROME.into())]);
        for flag in ["--remote-debugging-port=0", "--remote-debugging-pipe", r"--user-data-dir=C:\x"] {
            assert_eq!(run(&[1], vec![chrome(1, &["chrome.exe", flag])]), [], "{flag}");
        }
        let both = vec![chrome(1, &["chrome.exe", "--user-data-dir=x"]), chrome(2, &["chrome.exe"])];
        assert_eq!(run(&[1, 2], both), [(Browser, CHROME.into())]);
        // no window: it only runs in the background
        assert_eq!(run(&[], vec![chrome(1, &["chrome.exe"])]), []);
    }

    #[test]
    fn browser_with_unreadable_args_is_skipped() {
        assert_eq!(run(&[1], vec![proc(1, 0, CHROME)]), []);
    }

    #[test]
    fn a_program_run_by_another_one_with_its_own_profile_is_skipped() {
        // fingerprint browsers and the like: started plainly they would open something else
        let exe = r"D:\apps\chromium-based.exe";
        let special = || vec![with_args(proc(1, 0, exe), &["x.exe", r"--user-data-dir=D:\profiles\7"])];
        let mut seen = HashSet::new();
        assert_eq!(run_seen(&[1], special(), &mut seen), []);
        assert_eq!(run_seen(&[], special(), &mut seen), []);
        assert_eq!(run(&[1], vec![with_args(proc(1, 0, exe), &["x.exe", "--tray"])]), [(App, exe.into())]);
        // arguments of a program running as administrator cannot be read
        assert_eq!(run(&[1], vec![proc(1, 0, exe)]), [(App, exe.into())]);
    }

    #[test]
    fn a_browser_never_counts_as_a_tray_app() {
        let mut seen = HashSet::new();
        let chrome = || vec![with_args(proc(1, 0, CHROME), &["chrome.exe"])];
        run_seen(&[1], chrome(), &mut seen);
        assert_eq!(run_seen(&[], chrome(), &mut seen), []);
    }

    #[test]
    fn claude_in_a_shell_gives_its_own_folder() {
        let native = vec![
            proc(1, 0, WT),
            in_dir(proc(2, 1, PWSH), r"C:\Users\me"),
            in_dir(proc(3, 2, CLAUDE), r"E:\work\订单系统\"),
        ];
        assert_eq!(run(&[1], native), [(ClaudeDir, r"E:\work\订单系统".into())]);

        let node = |args: &[&str]| {
            vec![
                in_dir(proc(2, 1, r"C:\Windows\System32\cmd.exe"), r"E:\a"),
                with_args(in_dir(proc(3, 2, r"C:\Program Files\nodejs\node.exe"), r"E:\a"), args),
            ]
        };
        let cli = r"C:\npm\node_modules\@anthropic-ai\claude-code\cli.js";
        assert_eq!(run(&[], node(&["node", cli])), [(ClaudeDir, r"E:\a".into())]);
        assert_eq!(run(&[], node(&["node", &cli.replace('\\', "/")])), [(ClaudeDir, r"E:\a".into())]);
        assert_eq!(run(&[], node(&["node", "server.js"])), []);
    }

    #[test]
    fn a_program_is_known_after_it_has_updated_itself() {
        let names =
            [r"C:\bin\Claude.EXE", "agy.exe.1798090516988418200.old", "claude.exe.bak-2.1.293", "System"];
        assert_eq!(names.map(|name| stem(Path::new(name))), ["claude", "agy", "claude", "system"]);
    }

    #[test]
    fn claude_outside_a_terminal_is_ignored() {
        // the desktop app, or one started by an editor
        assert_eq!(run(&[], vec![in_dir(proc(3, 0, CLAUDE), r"E:\a")]), []);
        let editor = vec![proc(2, 0, r"D:\apps\editor.exe"), in_dir(proc(3, 2, CLAUDE), r"E:\a")];
        assert_eq!(run(&[], editor), []);
    }

    #[test]
    fn nested_claude_is_ignored() {
        let procs = vec![
            proc(2, 0, PWSH),
            in_dir(proc(3, 2, CLAUDE), r"E:\a"),
            proc(4, 3, r"C:\Program Files\Git\usr\bin\bash.exe"),
            in_dir(proc(5, 4, CLAUDE), r"E:\sub-agent"),
        ];
        assert_eq!(run(&[], procs), [(ClaudeDir, r"E:\a".into())]);
    }

    #[test]
    fn the_same_folder_is_listed_once() {
        let procs = vec![
            proc(2, 0, PWSH),
            in_dir(proc(3, 2, CLAUDE), r"E:\a"),
            proc(4, 0, PWSH),
            in_dir(proc(5, 4, CLAUDE), r"e:\A\"),
        ];
        assert_eq!(run(&[], procs).len(), 1);
    }

    #[test]
    fn reused_parent_pid_is_not_an_ancestor() {
        // the real parent is gone and a shell that started later got its number
        let late_shell = ProcInfo { id: ProcId { pid: 2, created: 50 }, ..proc(2, 0, PWSH) };
        assert_eq!(run(&[], vec![late_shell, in_dir(proc(3, 2, CLAUDE), r"E:\a")]), []);
    }

    #[test]
    fn parents_in_a_circle_do_not_hang() {
        let same = |pid, parent, exe| ProcInfo { id: ProcId { pid, created: 1 }, ..proc(pid, parent, exe) };
        let procs = vec![same(2, 3, r"D:\a.exe"), in_dir(same(3, 2, CLAUDE), r"E:\a")];
        assert_eq!(run(&[], procs), []);
    }

    #[test]
    fn idle_shell_in_a_project_is_listed() {
        let shell = |dir: &str| vec![proc(1, 0, WT), in_dir(proc(2, 1, PWSH), dir)];
        assert_eq!(run(&[1], shell(r"E:\work\a\")), [(ShellDir, r"E:\work\a".into())]);
        assert_eq!(run(&[1], shell(r"C:\")), [(ShellDir, r"C:\".into())]);
        assert_eq!(run(&[1], shell(r"c:\users\ME\")), []);
        assert_eq!(run(&[1], shell(r"C:\Windows\System32")), []);
        // not a terminal tab, but a shell some program uses
        let helper = vec![proc(1, 0, TELEGRAM), in_dir(proc(2, 1, PWSH), r"E:\work\a")];
        assert_eq!(run(&[], helper), []);
    }

    #[test]
    fn explorer_folders_are_listed() {
        let folders = vec![r"E:\work\合同".into(), r"e:\WORK\合同".into(), r"D:\".into()];
        let raw = RawState { folders, ..RawState::default() };
        let items = classify(&raw, &mut HashSet::new(), &env());
        let names: Vec<_> = items.iter().map(|item| (item.kind, item.name.as_str())).collect();
        assert_eq!(names, [(Folder, r"D:\"), (Folder, "合同")]);
    }

    #[test]
    fn order_and_names_do_not_depend_on_the_process_list() {
        let procs = || vec![proc(1, 0, r"D:\b\Beta.exe"), proc(2, 0, r"D:\a\Alpha.exe")];
        let items = |procs| {
            classify(
                &RawState { window_pids: vec![1, 2], procs, folders: vec![] },
                &mut HashSet::new(),
                &env(),
            )
        };
        let forward = items(procs());
        assert_eq!(forward, items(procs().into_iter().rev().collect()));
        assert_eq!(forward[0].name, "Alpha");
        assert_eq!(forward[0].key(), r"App d:\a\alpha.exe");
    }
}
