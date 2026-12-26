//! Opening again what was open before: what to offer, what to tick, and starting it one by one.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::Duration;

use crate::capture::{Item, ItemKind, RawState, has_own_profile, terminal_dirs};
use crate::config::Config;
use crate::history::path_key;
use crate::terminal::LaunchError;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunState {
    NotRunning,
    HasWindow,
    BackgroundOnly,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Pending,
    AlreadyOpen,
    InBackground,
    Missing,
    Starting,
    Started,
    Cancelled,
    Failed(LaunchError),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: Item,
    pub checked: bool,
    pub status: Status,
}

/// What is running at one moment, by `history::path_key`.
#[derive(Default)]
pub struct Running {
    windows: HashSet<String>,
    processes: HashSet<String>,
    terminal_dirs: HashSet<String>,
    folders: HashSet<String>,
}

impl Running {
    pub fn new(raw: &RawState) -> Self {
        // an automated browser says nothing about the everyday one
        let ordinary = || raw.procs.iter().filter(|process| !has_own_profile(process));
        let with_window = ordinary().filter(|process| raw.window_pids.contains(&process.id.pid));
        Self {
            windows: with_window.map(|process| path_key(&process.exe)).collect(),
            processes: ordinary().map(|process| path_key(&process.exe)).collect(),
            terminal_dirs: terminal_dirs(raw),
            folders: raw.folders.iter().map(|dir| path_key(dir)).collect(),
        }
    }

    pub fn state(&self, item: &Item) -> RunState {
        let key = path_key(&item.path);
        let (open, background) = match item.kind {
            ItemKind::App | ItemKind::Browser | ItemKind::Tray => {
                (self.windows.contains(&key), self.processes.contains(&key))
            }
            ItemKind::ClaudeDir | ItemKind::ShellDir => (self.terminal_dirs.contains(&key), false),
            ItemKind::Folder => (self.folders.contains(&key), false),
        };
        match (open, background) {
            (true, _) => RunState::HasWindow,
            (false, true) => RunState::BackgroundOnly,
            (false, false) => RunState::NotRunning,
        }
    }
}

/// The rows to show for what was open, plus the programs the user always wants to be offered.
/// `exists` may be slow.
pub fn initial_rows(
    recorded: &[Item],
    config: &Config,
    running: &Running,
    exists: &dyn Fn(&Path) -> bool,
) -> Vec<Row> {
    let recorded = recorded.iter().filter(|item| !config.never_show.contains(&item.key()));
    let mut items: Vec<Item> = recorded.cloned().collect();
    for exe in &config.extra_apps {
        let is_program = |item: &Item| item.kind <= ItemKind::Tray;
        if !items.iter().any(|item| is_program(item) && path_key(&item.path) == path_key(exe)) {
            items.push(Item::new(ItemKind::App, exe));
        }
    }
    items.sort_by_key(|item| item.kind);

    let row = |item: Item| {
        let status = match running.state(&item) {
            RunState::HasWindow => Status::AlreadyOpen,
            RunState::BackgroundOnly if item.kind != ItemKind::Browser => Status::InBackground,
            _ if !exists(&item.path) => Status::Missing,
            _ => Status::Pending,
        };
        let wanted = config.remembered.get(&item.key()).copied();
        let usual = !matches!(item.kind, ItemKind::Tray | ItemKind::ShellDir);
        Row { checked: status == Status::Pending && wanted.unwrap_or(usual), item, status }
    };
    items.into_iter().map(row).collect()
}

/// Looking again while the list is on display: what happened to a row and what the user ticked stays.
pub fn merge(old: &[Row], new: Vec<Row>) -> Vec<Row> {
    let update = |new: Row| {
        let Some(old) = old.iter().find(|old| old.item.key() == new.item.key()) else { return new };
        let keep = match &old.status {
            Status::Started => true,
            Status::Cancelled | Status::Failed(_) => new.status != Status::AlreadyOpen,
            status => *status == new.status,
        };
        if keep { Row { item: new.item, ..old.clone() } } else { new }
    };
    new.into_iter().map(update).collect()
}

/// Whether to come forward by itself after signing in.
pub fn should_popup(tray: bool, enabled: bool, locked: bool, already_shown: bool, has_rows: bool) -> bool {
    tray && enabled && !locked && !already_shown && has_rows
}

pub trait Launcher {
    fn start(&self, item: &Item) -> Result<(), LaunchError>;
    /// Looks again right now.
    fn state(&self, item: &Item) -> RunState;
}

/// Starts things. Only one run at a time.
#[derive(Default)]
pub struct Job {
    running: AtomicBool,
}

impl Job {
    /// Starts the ticked rows in order and reports every change by row number.
    /// Returns false without doing anything while an earlier run has not finished.
    pub fn run(
        &self,
        rows: &[Row],
        launcher: &dyn Launcher,
        pause: Duration,
        cancel: &AtomicBool,
        report: &dyn Fn(usize, Status),
    ) -> bool {
        if self.running.swap(true, Ordering::Acquire) {
            return false;
        }
        let mut waiting = false;
        for (i, row) in rows.iter().enumerate().filter(|(_, row)| row.checked) {
            if waiting {
                sleep(pause);
            }
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            // it may have started by itself in the meantime
            match launcher.state(&row.item) {
                RunState::HasWindow => {
                    report(i, Status::AlreadyOpen);
                    continue;
                }
                // fine if the row said so when the user ticked it, or if only its window is missing
                RunState::BackgroundOnly
                    if row.status != Status::InBackground && row.item.kind != ItemKind::Browser =>
                {
                    report(i, Status::InBackground);
                    continue;
                }
                _ => {}
            }
            report(i, Status::Starting);
            report(
                i,
                match launcher.start(&row.item) {
                    Ok(()) => Status::Started,
                    Err(LaunchError::Cancelled) => Status::Cancelled,
                    Err(error) => Status::Failed(error),
                },
            );
            waiting = true;
        }
        self.running.store(false, Ordering::Release);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{ProcId, ProcInfo};
    use std::cell::RefCell;
    use std::path::PathBuf;

    const APP: &str = r"D:\apps\a.exe";
    const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
    const WT: &str = r"C:\Program Files\WindowsApps\Terminal\WindowsTerminal.exe";
    const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
    const CLAUDE: &str = r"C:\Users\me\.local\bin\claude.exe";

    fn item(kind: ItemKind, path: &str) -> Item {
        Item { kind, path: path.into(), name: "x".into() }
    }

    fn proc(pid: u32, parent: u32, exe: &str, args: &[&str], cwd: &str) -> ProcInfo {
        ProcInfo {
            id: ProcId { pid, created: pid as u64 },
            parent,
            exe: exe.into(),
            args: Some(args.iter().map(|arg| arg.to_string()).collect()),
            cwd: (!cwd.is_empty()).then(|| cwd.into()),
            seen: None,
        }
    }

    fn running(window_pids: &[u32], procs: Vec<ProcInfo>, folders: &[&str]) -> Running {
        let folders = folders.iter().map(PathBuf::from).collect();
        Running::new(&RawState { window_pids: window_pids.into(), procs, folders })
    }

    fn nothing() -> Running {
        running(&[], vec![], &[])
    }

    #[test]
    fn programs_are_told_apart_by_their_windows() {
        let app = item(ItemKind::App, APP);
        assert_eq!(nothing().state(&app), RunState::NotRunning);
        let background = running(&[], vec![proc(1, 0, &APP.to_uppercase(), &[], "")], &[]);
        assert_eq!(background.state(&app), RunState::BackgroundOnly);
        // one of several processes has the window
        let open = running(&[2], vec![proc(1, 0, APP, &[], ""), proc(2, 1, APP, &[], "")], &[]);
        assert_eq!(open.state(&app), RunState::HasWindow);
        assert_eq!(open.state(&item(ItemKind::Tray, APP)), RunState::HasWindow);
    }

    #[test]
    fn an_automated_browser_does_not_count_as_the_everyday_one() {
        let automated = proc(1, 0, CHROME, &["chrome.exe", "--user-data-dir=x"], "");
        let state = running(&[1], vec![automated], &[]).state(&item(ItemKind::Browser, CHROME));
        assert_eq!(state, RunState::NotRunning);
    }

    #[test]
    fn a_folder_with_an_open_terminal_is_recognized() {
        let dirs = [item(ItemKind::ClaudeDir, r"E:\a"), item(ItemKind::ShellDir, r"E:\a")];
        let check = |running: Running, expected| {
            for dir in &dirs {
                assert_eq!(running.state(dir), expected);
            }
        };
        let tab = proc(2, 1, PWSH, &[], r"E:\a\");
        check(running(&[1], vec![proc(1, 0, WT, &[], ""), tab.clone()], &[]), RunState::HasWindow);
        // a console window of its own
        check(running(&[2], vec![tab.clone()], &[]), RunState::HasWindow);
        // the shell itself stays elsewhere while claude works in the folder
        let away = proc(2, 1, PWSH, &[], r"C:\Users\me");
        let claude = proc(3, 2, CLAUDE, &[], r"E:\a");
        check(running(&[1], vec![proc(1, 0, WT, &[], ""), away, claude], &[]), RunState::HasWindow);
        // a script some program runs in the background
        check(running(&[], vec![proc(1, 0, APP, &[], ""), tab], &[]), RunState::NotRunning);
    }

    #[test]
    fn open_explorer_folders_are_recognized() {
        let folder = item(ItemKind::Folder, r"E:\合同");
        assert_eq!(running(&[], vec![], &[r"e:\合同\"]).state(&folder), RunState::HasWindow);
        assert_eq!(nothing().state(&folder), RunState::NotRunning);
    }

    const KINDS: [ItemKind; 6] = [
        ItemKind::App,
        ItemKind::Browser,
        ItemKind::Tray,
        ItemKind::ClaudeDir,
        ItemKind::ShellDir,
        ItemKind::Folder,
    ];

    fn one_of_each() -> Vec<Item> {
        KINDS.iter().map(|kind| item(*kind, &format!(r"D:\{kind:?}.exe"))).collect()
    }

    fn rows(config: &Config, running: &Running, exists: bool) -> Vec<Row> {
        initial_rows(&one_of_each(), config, running, &|_| exists)
    }

    #[test]
    fn default_ticks_match_spec() {
        let rows = rows(&Config::default(), &nothing(), true);
        let ticked: Vec<_> = rows.iter().filter(|row| row.checked).map(|row| row.item.kind).collect();
        assert_eq!(ticked, [ItemKind::App, ItemKind::Browser, ItemKind::ClaudeDir, ItemKind::Folder]);
        assert!(rows.iter().all(|row| row.status == Status::Pending));
    }

    #[test]
    fn earlier_choices_win_and_unwanted_items_are_left_out() {
        let mut config = Config::default();
        config.remembered.insert(one_of_each()[0].key(), false);
        config.remembered.insert(one_of_each()[2].key(), true);
        config.never_show.insert(one_of_each()[5].key());
        let rows = rows(&config, &nothing(), true);
        assert_eq!(rows.len(), 5);
        assert!(!rows[0].checked && rows[2].checked);
    }

    #[test]
    fn what_is_open_or_gone_is_not_ticked() {
        let mut config = Config::default();
        config.remembered.insert(one_of_each()[0].key(), true);
        assert!(rows(&config, &nothing(), false).iter().all(|r| !r.checked && r.status == Status::Missing));

        let procs = || vec![proc(1, 0, r"D:\App.exe", &[], ""), proc(2, 0, r"D:\Browser.exe", &[], "")];
        let open = rows(&config, &running(&[1, 2], procs(), &[]), true);
        assert_eq!((open[0].checked, &open[0].status), (false, &Status::AlreadyOpen));
        assert_eq!((open[1].checked, &open[1].status), (false, &Status::AlreadyOpen));
        let background = rows(&config, &running(&[], procs(), &[]), true);
        assert_eq!((background[0].checked, &background[0].status), (false, &Status::InBackground));
        // a browser in the background still needs opening
        assert_eq!((background[1].checked, &background[1].status), (true, &Status::Pending));
    }

    #[test]
    fn chosen_programs_are_always_offered_once() {
        let extra = vec![r"D:\EXTRA.exe".into(), r"d:\app.EXE".into(), r"D:\tray.exe".into()];
        let config = Config { extra_apps: extra, ..Config::default() };
        let rows = rows(&config, &nothing(), true);
        assert_eq!(rows.len(), 7);
        let extra = rows.iter().find(|row| row.item.name == "EXTRA").unwrap();
        assert!(extra.checked && extra.item.kind == ItemKind::App);
    }

    #[test]
    fn looking_again_keeps_ticks_and_results() {
        use Status::*;
        let failed = Failed(LaunchError::Os(5));
        let row = |checked, status: &Status| Row {
            checked,
            status: status.clone(),
            ..list(&[("a", true)]).remove(0)
        };
        for (old, new, expected) in [
            // the user changed the ticks
            (row(false, &Pending), row(true, &Pending), row(false, &Pending)),
            (row(true, &InBackground), row(false, &InBackground), row(true, &InBackground)),
            // it was opened or deleted elsewhere
            (row(true, &Pending), row(false, &AlreadyOpen), row(false, &AlreadyOpen)),
            (row(true, &Pending), row(false, &Missing), row(false, &Missing)),
            (row(false, &AlreadyOpen), row(true, &Pending), row(true, &Pending)),
            // it was started from here: never offer it a second time by itself
            (row(false, &Started), row(true, &Pending), row(false, &Started)),
            (row(false, &Started), row(false, &AlreadyOpen), row(false, &Started)),
            // the reason stays readable, until it runs after all
            (row(true, &failed), row(true, &Pending), row(true, &failed)),
            (row(false, &Cancelled), row(true, &Pending), row(false, &Cancelled)),
            (row(true, &failed), row(false, &AlreadyOpen), row(false, &AlreadyOpen)),
        ] {
            let (old, case) = ([old], format!("{new:?}"));
            assert_eq!(merge(&old, vec![new]), [expected], "{old:?} {case}");
        }
        let added = merge(&list(&[("a", false)]), list(&[("b", true), ("a", true)]));
        assert_eq!(added, list(&[("b", true), ("a", false)]));
    }

    #[test]
    fn pops_up_only_once_after_signing_in_with_something_to_restore() {
        assert!(should_popup(true, true, false, false, true));
        assert!(!should_popup(false, true, false, false, true));
        assert!(!should_popup(true, false, false, false, true));
        assert!(!should_popup(true, true, true, false, true));
        assert!(!should_popup(true, true, false, true, true));
        assert!(!should_popup(true, true, false, false, false));
    }

    /// Answers with prepared results and writes down what was started.
    #[derive(Default)]
    struct Fake {
        started: RefCell<Vec<String>>,
        fails: Vec<(&'static str, LaunchError)>,
        /// Open once this many things have been started.
        opens_after: Vec<(&'static str, usize)>,
        background: Vec<&'static str>,
        on_start: Option<Box<dyn Fn()>>,
    }

    impl Launcher for Fake {
        fn start(&self, item: &Item) -> Result<(), LaunchError> {
            self.started.borrow_mut().push(item.name.clone());
            if let Some(on_start) = &self.on_start {
                on_start();
            }
            let failure = self.fails.iter().find(|(name, _)| *name == item.name);
            failure.map_or(Ok(()), |(_, error)| Err(error.clone()))
        }

        fn state(&self, item: &Item) -> RunState {
            let count = self.started.borrow().len();
            if self.opens_after.iter().any(|(name, after)| *name == item.name && count >= *after) {
                RunState::HasWindow
            } else if self.background.contains(&item.name.as_str()) {
                RunState::BackgroundOnly
            } else {
                RunState::NotRunning
            }
        }
    }

    fn list(names: &[(&str, bool)]) -> Vec<Row> {
        let row = |(name, checked): &(&str, bool)| Row {
            item: Item {
                kind: ItemKind::App,
                path: format!(r"D:\{name}.exe").into(),
                name: name.to_string(),
            },
            checked: *checked,
            status: Status::Pending,
        };
        names.iter().map(row).collect()
    }

    fn run(rows: &[Row], fake: &Fake) -> Vec<(usize, Status)> {
        run_until(rows, fake, &AtomicBool::new(false))
    }

    fn run_until(rows: &[Row], fake: &Fake, cancel: &AtomicBool) -> Vec<(usize, Status)> {
        let reports = RefCell::new(vec![]);
        let done = Job::default().run(rows, fake, Duration::ZERO, cancel, &|i, status| {
            reports.borrow_mut().push((i, status));
        });
        assert!(done);
        reports.into_inner()
    }

    #[test]
    fn unchecked_is_never_started() {
        let fake = Fake::default();
        let reports = run(&list(&[("a", true), ("b", false), ("c", true)]), &fake);
        assert_eq!(*fake.started.borrow(), ["a", "c"]);
        use Status::{Started, Starting};
        assert_eq!(reports, [(0, Starting), (0, Started), (2, Starting), (2, Started)]);
    }

    #[test]
    fn rechecks_before_each_start() {
        // b starts by itself while a is being opened
        let fake = Fake { opens_after: vec![("b", 1)], ..Fake::default() };
        let reports = run(&list(&[("a", true), ("b", true)]), &fake);
        assert_eq!(*fake.started.borrow(), ["a"]);
        assert_eq!(reports.last(), Some(&(1, Status::AlreadyOpen)));
    }

    #[test]
    fn user_checked_background_app_is_started() {
        let fake = Fake { background: vec!["a"], ..Fake::default() };
        let mut rows = list(&[("a", true)]);
        rows[0].status = Status::InBackground;
        run(&rows, &fake);
        assert_eq!(*fake.started.borrow(), ["a"]);
    }

    #[test]
    fn what_came_up_in_the_background_meanwhile_is_not_started_again() {
        // it starts with Windows and has no window yet, or only an icon
        let fake = Fake { background: vec!["a"], ..Fake::default() };
        let reports = run(&list(&[("a", true), ("b", true)]), &fake);
        assert_eq!(*fake.started.borrow(), ["b"]);
        assert_eq!(reports[0], (0, Status::InBackground));
        // a browser in the background still has to be opened
        let mut browser = list(&[("a", true)]);
        browser[0].item.kind = ItemKind::Browser;
        run(&browser, &fake);
        assert_eq!(*fake.started.borrow(), ["b", "a"]);
    }

    #[test]
    fn failure_does_not_stop_the_rest() {
        let fake = Fake { fails: vec![("a", LaunchError::Os(5))], ..Fake::default() };
        let reports = run(&list(&[("a", true), ("b", true)]), &fake);
        assert_eq!(reports[1], (0, Status::Failed(LaunchError::Os(5))));
        assert_eq!(reports[3], (1, Status::Started));
    }

    #[test]
    fn uac_refusal_is_cancelled_and_continues() {
        let fake = Fake { fails: vec![("a", LaunchError::Cancelled)], ..Fake::default() };
        let reports = run(&list(&[("a", true), ("b", true)]), &fake);
        assert_eq!(reports[1], (0, Status::Cancelled));
        assert_eq!(reports[3], (1, Status::Started));
    }

    #[test]
    fn cancel_stops_remaining() {
        let cancel = std::rc::Rc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let on_start: Box<dyn Fn()> = Box::new(move || stop.store(true, Ordering::Relaxed));
        let fake = Fake { on_start: Some(on_start), ..Fake::default() };
        let reports = run_until(&list(&[("a", true), ("b", true), ("c", true)]), &fake, &cancel);
        assert_eq!(*fake.started.borrow(), ["a"]);
        // what was not reached stays as it was
        assert_eq!(reports, [(0, Status::Starting), (0, Status::Started)]);
    }

    #[test]
    fn second_run_while_running_is_ignored() {
        struct Again<'a>(&'a Job, RefCell<Vec<bool>>);
        impl Launcher for Again<'_> {
            fn start(&self, _: &Item) -> Result<(), LaunchError> {
                let rows = list(&[("x", true)]);
                let started = self.0.run(&rows, self, Duration::ZERO, &AtomicBool::new(false), &|_, _| {});
                self.1.borrow_mut().push(started);
                Ok(())
            }
            fn state(&self, _: &Item) -> RunState {
                RunState::NotRunning
            }
        }
        let job = Job::default();
        let launcher = Again(&job, RefCell::default());
        let rows = list(&[("a", true), ("b", true)]);
        let go = || job.run(&rows, &launcher, Duration::ZERO, &AtomicBool::new(false), &|_, _| {});
        assert!(go());
        assert_eq!(*launcher.1.borrow(), [false, false]);
        // afterwards it can be used again
        assert!(go());
    }
}
