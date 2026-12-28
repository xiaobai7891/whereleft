//! Slow work done away from the window's thread. Results come back as `WM_NEWS`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::file_icons::Wanted;
use super::files::name_of;
use super::isolator::Isolator;
use super::launch_page::Destination;
use super::recent::check_dir;
use crate::agents::Session;
use crate::browsers::{self, Web};
use crate::capture::{Env, Item, ItemKind, ProcId};
use crate::config::{Config, Reminders};
use crate::finder::Answer;
use crate::git;
use crate::hiding::Hiding;
use crate::history::{self, DirEntry, path_key};
use crate::isolating::{Trouble, Work};
use crate::isolation::Isolation;
use crate::launcher::{Entry, Rights, has_extension};
use crate::listing::{DirState, FREQUENT_SPAN_MS, day_number};
use crate::opening::{Action, Event, Problem, Run};
use crate::overview::{self, Tile};
use crate::push::{self, Account, PushError};
use crate::restore::{Job, Launcher, Row, RunState, Running, Status, initial_rows};
use crate::snapshot::{SessionKey, Snapshot, Store};
use crate::terminal::{self, Accounts, FoundTerminals, LaunchError, OpenMode, Terminal};
use crate::watch::Watch;
use crate::win::icon::{self, Image};
use crate::win::{self, Com, error_code, files, launch, presence, shellmenu, shortcut, time, volume};
use crate::workspace::{self, Kind, Shape, Window, Workspace};

/// Something is waiting in the inbox.
pub const WM_NEWS: u32 = WM_APP + 1;

/// How long the list waits for folder checks before it is shown, so that rows do not vanish right away.
const PATIENCE: Duration = Duration::from_millis(250);

/// Between two programs, so that they do not all fight for the disk at once.
const PAUSE: Duration = Duration::from_millis(500);

pub enum News {
    Listing(Box<Listing>),
    /// A folder check that took longer than the list was willing to wait.
    Checked(String, Check),
    Opened(Opening),
    /// A folder could not be opened in File Explorer.
    NotShown(LaunchError),
    Plan(Plan),
    /// A row of the restore page, by its key.
    Progress(String, Status),
    /// Nothing more will be started.
    Restored,
    /// The terminals that are open, `None` when Windows would not say. `inside` are those that lived in the
    /// overview when it began to look: one that has moved since then may be missing.
    Overview {
        inside: Vec<isize>,
        tiles: Option<Vec<Tile>>,
        /// The browsers started by agents.
        webs: Vec<Web>,
    },
    /// Something about the sessions of Claude Code has changed. These are all that are running.
    Sessions(Vec<Session>),
    /// Browsers were hidden, or are visible again.
    Browsers,
    /// Something from the launch page was started, or not, by its ID.
    Launched(u32, Result<(), LaunchError>),
    /// Only the answer to the latest request counts, by its number.
    Icons(u32, Icons),
    /// These belong on the launch page, as in `Command::AddEntries`.
    Entries(Vec<Entry>, Destination),
    Desktop(Desktop),
    /// How far a workspace is, by its ID: how many of its items there are to wait for no longer, and all.
    WorkspaceProgress(u32, usize, usize),
    /// It is open, except for these items.
    WorkspaceOpened(Vec<(String, Problem)>),
    /// The environments for isolated terminals, as they are now.
    Isolation(Isolation),
    /// What is being done to them, `None` when that is over.
    Isolating(Option<Work>),
    /// There is one with this account, and these folders are to use it.
    EnvironmentMade(String, Vec<PathBuf>),
    EnvironmentGone(String),
    /// What an environment has made belongs to the user now.
    TakenOver,
    /// A change to an environment was not made.
    NotIsolated(Trouble),
    /// What became of a message to the phone, and which sessions it was about since when.
    Pushed(Vec<(ProcId, i64)>, Result<(), PushError>),
    /// From the thread that knows all files.
    Finding(Answer),
    /// By what `FileIcons` calls them.
    FileIcons(Vec<(String, Option<Image>)>),
    /// These files were opened, and why one of the others was not, with its name.
    FilesOpened(Vec<PathBuf>, Option<(String, LaunchError)>),
    FilesDeleted(Vec<PathBuf>),
    /// It was there, and now it is here.
    FileRenamed(PathBuf, PathBuf),
    /// Its name, and the number of the error.
    FileNotChanged(String, u32),
    /// Windows notes what changes on every drive now, or does not because of this error.
    JournalsKept(Result<(), u32>),
}

/// What a folder looks like.
pub struct Check {
    pub state: DirState,
    /// Of Git.
    pub branch: Option<String>,
    /// The repository was made in an isolated terminal. The user's own Git refuses to work with it.
    pub is_foreign: bool,
}

pub struct Listing {
    /// Only the answer to the latest request counts.
    pub round: u32,
    pub entries: Vec<DirEntry>,
    /// By `history::path_key`.
    pub states: HashMap<String, DirState>,
    /// Git branches by `history::path_key`.
    pub branches: HashMap<String, String>,
    /// `Check::is_foreign`
    pub foreign: HashSet<String>,
    /// On how many of the last 30 days each folder was used, by `history::path_key`.
    pub days: HashMap<String, usize>,
    /// The history files that were read.
    pub files: Vec<PathBuf>,
    pub found: FoundTerminals,
}

/// The answer to what can be restored.
pub struct Plan {
    pub round: u32,
    /// Newest first.
    pub records: Vec<Snapshot>,
    /// Which of them `rows` is about.
    pub chosen: usize,
    pub rows: Vec<Row>,
    /// Program icons by row key.
    pub icons: HashMap<String, Image>,
}

/// What a workspace can be made of.
#[derive(Default)]
pub struct Desktop {
    /// Only the answer to the latest request counts.
    pub round: u32,
    /// The uppermost comes first, and programs that only run in the background last.
    pub windows: Vec<Window>,
    /// By `Item::key`.
    pub icons: HashMap<String, Image>,
}

/// What the launch page shows, by `Entry::icon_key`.
#[derive(Default)]
pub struct Icons {
    pub images: HashMap<String, Image>,
    /// By `history::path_key`.
    pub gone: HashSet<String>,
}

pub struct Opening {
    /// Every folder that was wanted, and those that worked.
    pub asked: Vec<PathBuf>,
    pub dirs: Vec<PathBuf>,
    pub terminal: Terminal,
    pub error: Option<LaunchError>,
}

#[derive(Clone)]
pub struct Mailbox {
    /// An `HWND`, which is not `Send`.
    window: isize,
    sender: Sender<News>,
}

impl Mailbox {
    pub fn new(window: HWND, sender: Sender<News>) -> Self {
        Self { window: window.0 as isize, sender }
    }

    pub fn send(&self, news: News) {
        if self.sender.send(news).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.window as _)), WM_NEWS, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub struct Sources {
    pub history_files: Vec<PathBuf>,
    pub added: Vec<PathBuf>,
    pub opened: Vec<(PathBuf, i64)>,
    /// The identifiers of the accounts that isolated terminals run under.
    pub accounts: Vec<String>,
}

pub fn reload(mailbox: Mailbox, round: u32, sources: Sources) {
    thread::spawn(move || {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
        let files = history::find_history_files(&home, config_dir.as_deref(), &sources.history_files);
        let mut used: Vec<_> = files
            .iter()
            .filter_map(|file| File::open(file).ok())
            .map(|file| history::parse_history(BufReader::new(file)))
            .collect();
        used.push(sources.opened);
        let entries = history::merge(&used, &sources.added);
        let since = time::now_ms() - FREQUENT_SPAN_MS;
        let days = history::days_used(&used, since, |ms| day_number(time::local(ms)));

        // one thread per drive or share, so that a dead one only holds up itself
        let mut by_root: HashMap<PathBuf, Vec<(String, PathBuf)>> = HashMap::new();
        for entry in &entries {
            let root = entry.path.ancestors().last().unwrap_or(&entry.path);
            by_root
                .entry(path_key(root).into())
                .or_default()
                .push((path_key(&entry.path), entry.path.clone()));
        }
        let (sender, checks) = channel();
        for dirs in by_root.into_values() {
            let (sender, accounts) = (sender.clone(), sources.accounts.clone());
            thread::spawn(move || {
                for (key, path) in dirs {
                    let state = check_dir(&path);
                    let branch = (state == DirState::Exists).then(|| git::branch(&path)).flatten();
                    let owner = || win::acl::owner(&path.join(".git"));
                    let is_foreign = branch.is_some()
                        && !accounts.is_empty()
                        && owner().is_ok_and(|owner| accounts.contains(&owner));
                    let _ = sender.send((key, Check { state, branch, is_foreign }));
                }
            });
        }
        drop(sender);

        let found = terminal::detect();
        let deadline = Instant::now() + PATIENCE;
        let (mut states, mut branches, mut foreign) = (HashMap::new(), HashMap::new(), HashSet::new());
        while let Ok((key, check)) = checks.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            branches.extend(check.branch.map(|branch| (key.clone(), branch)));
            foreign.extend(check.is_foreign.then(|| key.clone()));
            states.insert(key, check.state);
        }
        let listing = Listing { round, entries, states, branches, foreign, days, files, found };
        mailbox.send(News::Listing(Box::new(listing)));
        for (key, check) in checks {
            mailbox.send(News::Checked(key, check));
        }
    });
}

/// Reports what the sessions of Claude Code are doing for as long as the answer is kept.
pub fn watch_sessions(mailbox: Mailbox, history_files: Vec<PathBuf>, accounts: Vec<String>) -> Watch {
    Watch::start(history_files, accounts, move |sessions| mailbox.send(News::Sessions(sessions)))
}

pub fn keep_hidden(mailbox: Mailbox) -> Hiding {
    Hiding::start(move || mailbox.send(News::Browsers))
}

pub fn look_for_terminals(mailbox: Mailbox) {
    let inside = win::embed::guests();
    thread::spawn(move || {
        let windows = win::window::terminal_windows(&inside);
        let procs = win::process::list_briefly().ok();
        let mut tiles = procs.as_ref().map(|procs| overview::tiles(&windows, procs));
        let webs = procs.map(|procs| browsers::webs(&windows, &procs)).unwrap_or_default();
        for tile in tiles.iter_mut().flatten() {
            let dir = tile.dirs.first().filter(|dir| win::is_on_local_disk(dir));
            tile.branch = dir.and_then(|dir| git::branch(dir));
        }
        mailbox.send(News::Overview { inside, tiles, webs });
    });
}

/// Left, top, width and height for each window.
/// For a session that is not in a terminal window: whatever program it was started from comes to the front.
pub fn show_program_of(process: ProcId) {
    thread::spawn(move || {
        let Ok(procs) = win::process::list_briefly() else { return };
        if let Some(id) = overview::program_window(process, &win::window::open_windows(), &procs) {
            win::window::bring_forward(id);
        }
    });
}

pub fn push(mailbox: Mailbox, settings: Reminders, text: String, about: Vec<(ProcId, i64)>) {
    thread::spawn(move || {
        let outcome = Account::from(&settings).and_then(|account| push::send(&account, &text));
        mailbox.send(News::Pushed(about, outcome));
    });
}

pub fn arrange(places: Vec<(isize, [i32; 4])>) {
    thread::spawn(move || {
        // the others go right behind the first one, and so in front of everything else
        let first = places.first().map(|(id, _)| *id);
        let mut in_front = None;
        for (id, place) in places {
            if in_front.is_none() {
                win::window::bring_forward(id);
            }
            win::window::place(id, place, in_front);
            in_front = Some(id);
        }
        // a window that was minimized has taken the keyboard
        if let Some(first) = first {
            win::window::bring_forward(first);
        }
    });
}

pub struct PlanRequest {
    pub round: u32,
    pub store: Store,
    /// The current session, which is not offered for restoring.
    pub session: SessionKey,
    /// `None` for the latest one.
    pub record: Option<(SessionKey, u32)>,
    pub config: Config,
    /// In physical pixels.
    pub icon_size: u32,
}

pub fn plan(mailbox: Mailbox, request: PlanRequest) {
    thread::spawn(move || {
        let _com = Com::start();
        let records = request.store.candidates(&request.session);
        let wanted = |record: &Snapshot| Some((record.session, record.seq)) == request.record;
        let chosen = records.iter().position(wanted).unwrap_or(0);
        let items = records.get(chosen).map_or(&[][..], |record| &record.items);
        let running = win::capture().map(|raw| Running::new(&raw)).unwrap_or_default();

        let paths = items.iter().map(|item| &item.path).chain(&request.config.extra_apps);
        let there = check_paths(paths.cloned().collect());
        let exists = |path: &Path| there.get(path).copied().unwrap_or(true);
        let mut rows = initial_rows(items, &request.config, &running, &exists);
        let icons = add_names_and_icons(&mut rows, request.icon_size, |path| there.get(path) == Some(&true));
        mailbox.send(News::Plan(Plan { round: request.round, records, chosen, rows, icons }));
    });
}

/// Looks at what is open on this virtual desktop. `store` and `session` know what has had a window before. There
/// are also icons for what is `saved`, which may not be open.
pub fn look_at_desktop(
    mailbox: Mailbox,
    round: u32,
    store: Store,
    session: Option<SessionKey>,
    saved: Vec<workspace::Item>,
    icon_size: u32,
) {
    let inside = win::embed::guests();
    thread::spawn(move || {
        let _com = Com::start();
        let (mut open, procs) = win::windows(&inside).unwrap_or_default();
        open.retain(|window| window.item.place.is_some() || inside.contains(&window.id));

        let is_this = |record: &Snapshot| session.is_some_and(|session| record.session.is_same(&session));
        let record = store.load_all().into_iter().find(is_this);
        let running: HashSet<String> = procs.iter().map(|process| path_key(&process.exe)).collect();
        let hidden = record.into_iter().flat_map(|record| record.items);
        let hidden =
            hidden.filter(|item| item.kind == ItemKind::Tray && running.contains(&path_key(&item.path)));

        let windows = workspace::choices(open, hidden.map(|item| item.path));
        let mut desktop = with_names_and_icons(round, windows, icon_size);
        let saved = saved.into_iter().filter(|item| !desktop.icons.contains_key(&item.key()));
        let saved = saved.map(|item| Window { id: 0, item }).collect();
        desktop.icons.extend(with_names_and_icons(round, saved, icon_size).icons);
        mailbox.send(News::Desktop(desktop));
    });
}

/// The same with what belongs to a workspace, open or not.
pub fn look_at_items(mailbox: Mailbox, round: u32, items: Vec<workspace::Item>, icon_size: u32) {
    thread::spawn(move || {
        let _com = Com::start();
        let windows = items.into_iter().map(|item| Window { id: 0, item }).collect();
        mailbox.send(News::Desktop(with_names_and_icons(round, windows, icon_size)));
    });
}

/// The calling thread needs COM.
fn with_names_and_icons(round: u32, mut windows: Vec<Window>, icon_size: u32) -> Desktop {
    // one for all of them: a drive that is gone would hold everything up
    let folder = icon::describe(&Env::current().windows, icon_size).1;
    let mut icons = HashMap::new();
    for Window { item, .. } in &mut windows {
        let icon = match item.kind {
            Kind::Terminal => None,
            Kind::Folder => folder.clone(),
            Kind::Program => {
                let (name, icon) = icon::describe(&item.paths[0], icon_size);
                item.name = name.unwrap_or_else(|| std::mem::take(&mut item.name));
                icon
            }
        };
        icons.extend(icon.map(|icon| (item.key(), icon)));
    }
    Desktop { round, windows, icons }
}

/// What a workspace is opened with.
pub struct Tools {
    pub terminal: Terminal,
    pub isolation: Chosen,
    /// Only puts back what is open already.
    pub only_open: bool,
    /// Programs that are on the launch page too are started the way it says there.
    pub entries: Vec<Entry>,
    pub run_as_admin: bool,
}

impl Tools {
    /// The calling thread needs COM.
    fn start(
        &self,
        item: &workspace::Item,
        paths: &[PathBuf],
        found: &FoundTerminals,
    ) -> Result<(), LaunchError> {
        match item.kind {
            Kind::Terminal => {
                let place = item.place.filter(|place| place.shape == Shape::Normal);
                let corner = place.map(|place| (place.area[0], place.area[1]));
                let (accounts, _, refused) = self.isolation.admit(paths.to_vec());
                refused.map_or(Ok(()), Err)?;
                launch::open_window(&self.terminal, paths, corner, &accounts, found)
            }
            Kind::Folder => launch::open_folder_again(&paths[0]),
            Kind::Program => {
                let is_same = |entry: &&Entry| path_key(&entry.path) == path_key(&paths[0]);
                match self.entries.iter().find(is_same) {
                    Some(entry) => launch::open_entry(entry, entry.needs_admin(self.run_as_admin)),
                    None => launch::open_program(&paths[0], ""),
                }
            }
        }
    }
}

/// Opens what is missing and puts everything into its place. Goes on for a while after it has reported that, for
/// programs that only show a picture at first. Once it is to `end`, it does not wait for more windows.
pub fn open_workspace(mailbox: Mailbox, workspace: Workspace, tools: Tools, end: Arc<AtomicBool>) {
    const LOOK: Duration = Duration::from_millis(100);
    /// Quick ones need no numbers.
    const QUIET_MS: i64 = 400;
    /// The others do not wait any longer for what has not shown a window by then.
    const LATE_MS: i64 = 5_000;
    /// So long a new window without any frame may be only a picture, which is not to fill the screen.
    const PICTURE_MS: i64 = 8_000;
    thread::spawn(move || {
        let _com = Com::start();
        let tools = Arc::new((tools, terminal::detect()));
        let (sender, events) = channel();
        let begin = Instant::now();
        let now = || begin.elapsed().as_millis() as i64;
        let mut hands = presence::Hands::watch();
        // without knowing what is open, everything would be opened once more
        let look = || win::windows(&win::embed::guests()).ok();
        let Some((mut open, procs)) = look() else {
            return mailbox.send(News::WorkspaceOpened(vec![]));
        };
        let running = procs.iter().map(|process| path_key(&process.exe)).collect();
        let items = workspace.items;
        let mut run = Run::new(items.clone(), &open, &running, terminal::has_tabs(&tools.0.terminal));
        if tools.0.only_open {
            run = run.without_starting();
        }
        let (mut told, mut is_open, mut in_order) = ((0, 0), false, vec![]);
        // when they were first seen, for those that were not there before
        let mut seen: HashMap<isize, i64> = open.iter().map(|window| (window.id, -PICTURE_MS)).collect();
        // the next one takes over as soon as this one is open
        while !(is_open && end.load(Ordering::Relaxed)) {
            let has_acted = hands.have_acted();
            for action in run.step(&open, win::window::held(), now()) {
                let (sender, tools) = (sender.clone(), tools.clone());
                match action {
                    Action::Start(i, paths) => {
                        let item = items[i].clone();
                        thread::spawn(move || {
                            let _com = Com::start();
                            let _ = sender.send(Event::Started(i, tools.0.start(&item, &paths, &tools.1)));
                        });
                    }
                    Action::Put(i, id) => {
                        let place = items[i].place;
                        thread::spawn(move || {
                            let in_front = win::window::in_front();
                            let is_allowed = place.is_none_or(|place| win::window::put(id, &place));
                            // a window that is maximized may take the keyboard from ours
                            if has_acted && in_front != id && win::window::in_front() == id {
                                presence::pretend_input();
                                win::window::bring_forward(in_front);
                            }
                            let event = if is_allowed { Event::Placed(i, id) } else { Event::Refused(i, id) };
                            let _ = sender.send(event);
                        });
                    }
                }
            }
            let progress = run.progress();
            let must_end = end.load(Ordering::Relaxed) && run.is_quiet();
            let is_done = progress.0 == progress.1 || must_end;
            let ids = run.visible(&open);
            if ids != in_order && run.is_quiet() && (is_done || now() > LATE_MS) {
                if in_order.is_empty() || !has_acted {
                    bring_forward(ids.clone(), has_acted);
                } else {
                    // only those that have come since then: the user may have moved the others
                    let is_new = |pair: &&[isize]| !in_order.contains(&pair[1]);
                    let new: Vec<_> = ids.windows(2).filter(is_new).map(|pair| (pair[1], pair[0])).collect();
                    thread::spawn(move || {
                        new.into_iter().for_each(|(id, other)| win::window::put_behind(id, other))
                    });
                }
                in_order = ids;
            }
            if is_done && !is_open {
                is_open = true;
                mailbox.send(News::WorkspaceOpened(run.problems()));
            } else if progress != told && !is_open && now() > QUIET_MS {
                told = progress;
                mailbox.send(News::WorkspaceProgress(workspace.id, progress.0, progress.1));
            }
            if must_end || run.is_over(now()) {
                break;
            }
            if let Ok(event) = events.recv_timeout(if is_open { 5 * LOOK } else { LOOK }) {
                run.on(event, now());
            }
            for event in events.try_iter() {
                run.on(event, now());
            }
            if let Some((now_open, _)) = look() {
                open = now_open;
                for Window { id, item } in &mut open {
                    let is_new = now() - *seen.entry(*id).or_insert_with(now) < PICTURE_MS;
                    if is_new && !win::window::has_frame(*id) {
                        item.place = None;
                    }
                }
            }
        }
    });
}

/// The first of these goes to the front. If the user has done something in the meantime, the keyboard stays where
/// it is, and the window they have gone to stays in front.
fn bring_forward(mut ids: Vec<isize>, has_acted: bool) {
    let in_front = win::window::in_front();
    if has_acted {
        // a dialog comes along with its window
        let in_front = win::window::owner_of(in_front);
        // the desktop and the taskbar are not among the windows
        if win::window::has_button(in_front) {
            ids.retain(|id| *id != in_front);
            ids.insert(0, in_front);
        }
    } else if let Some(first) = ids.first().filter(|first| **first != in_front) {
        presence::pretend_input();
        win::window::bring_forward(*first);
    }
    thread::spawn(move || win::window::stack(&ids));
}

/// Whether these exist. What takes too long to answer, like a dead network drive, is left out.
fn check_paths(paths: Vec<PathBuf>) -> HashMap<PathBuf, bool> {
    let (sender, checks) = channel();
    for path in paths {
        let sender = sender.clone();
        thread::spawn(move || {
            let exists = path.exists();
            let _ = sender.send((path, exists));
        });
    }
    drop(sender);
    let deadline = Instant::now() + Duration::from_secs(1);
    let next = || checks.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok();
    std::iter::from_fn(next).collect()
}

/// Shows programs the way File Explorer does. The calling thread needs COM.
pub fn add_names_and_icons(
    rows: &mut [Row],
    size: u32,
    exists: impl Fn(&Path) -> bool,
) -> HashMap<String, Image> {
    let mut icons = HashMap::new();
    for row in rows.iter_mut().filter(|row| row.item.kind <= ItemKind::Tray && exists(&row.item.path)) {
        let (name, icon) = icon::describe(&row.item.path, size);
        if let Some(name) = name {
            row.item.name = name;
        }
        icons.extend(icon.map(|icon| (row.item.key(), icon)));
    }
    icons
}

struct Opener {
    config: Config,
    isolation: Chosen,
    found: FoundTerminals,
}

impl Launcher for Opener {
    fn start(&self, item: &Item) -> Result<(), LaunchError> {
        match item.kind {
            ItemKind::App | ItemKind::Browser | ItemKind::Tray => {
                let args = self.config.app_args.get(&item.key()).map_or("", String::as_str);
                launch::open_program(&item.path, args)
            }
            ItemKind::ClaudeDir | ItemKind::ShellDir => {
                let (terminal, mode) = (&self.config.terminal, self.config.open_mode);
                let (accounts, dirs, refused) = self.isolation.admit(vec![item.path.clone()]);
                let (_, error) = launch::open_terminals(terminal, mode, dirs, &accounts, &self.found);
                refused.or(error).map_or(Ok(()), Err)
            }
            ItemKind::Folder => launch::open_folder(&item.path),
        }
    }

    fn state(&self, item: &Item) -> RunState {
        win::capture().map_or(RunState::NotRunning, |raw| Running::new(&raw).state(item))
    }
}

pub fn restore(
    mailbox: Mailbox,
    job: Arc<Job>,
    cancel: Arc<AtomicBool>,
    rows: Vec<Row>,
    config: Config,
    isolation: Chosen,
) {
    thread::spawn(move || {
        let _com = Com::start();
        let opener = Opener { config, isolation, found: terminal::detect() };
        job.run(&rows, &opener, PAUSE, &cancel, &|i, status| {
            mailbox.send(News::Progress(rows[i].item.key(), status));
        });
        mailbox.send(News::Restored);
    });
}

pub fn open(mailbox: Mailbox, isolation: Chosen, terminal: Terminal, mode: OpenMode, dirs: Vec<PathBuf>) {
    thread::spawn(move || {
        // from the panel this can be the first thing that happens after signing in
        let found = terminal::detect();
        let asked = dirs.clone();
        let (accounts, dirs, refused) = isolation.admit(dirs);
        let (dirs, error) = launch::open_terminals(&terminal, mode, dirs, &accounts, &found);
        mailbox.send(News::Opened(Opening { asked, dirs, terminal, error: refused.or(error) }));
    });
}

/// The environments that were chosen for folders.
#[derive(Clone)]
pub struct Chosen {
    pub isolator: Isolator,
    /// `Config::isolated`
    pub accounts: HashMap<String, String>,
}

impl Chosen {
    /// Returns the accounts for these folders, those in which a terminal can be opened, and why not in all of them.
    fn admit(&self, mut dirs: Vec<PathBuf>) -> (Accounts, Vec<PathBuf>, Option<LaunchError>) {
        let (accounts, refused) = self.isolator.admit(&dirs, &self.accounts);
        dirs.retain(|dir| !refused.iter().any(|(other, _)| other == dir));
        let error = refused.into_iter().next().map(|(dir, trouble)| match trouble {
            Trouble::Cancelled => LaunchError::Cancelled,
            trouble => LaunchError::Isolation(dir, trouble),
        });
        (accounts, dirs, error)
    }
}

/// Something from the launch page.
pub fn launch(mailbox: Mailbox, entry: Entry, as_admin: bool) {
    thread::spawn(move || {
        let _com = Com::start();
        mailbox.send(News::Launched(entry.id, launch::open_entry(&entry, as_admin)));
    });
}

/// Finds out what these are called and where shortcuts lead to.
pub fn add_entries(mailbox: Mailbox, paths: Vec<PathBuf>, to: Destination) {
    thread::spawn(move || {
        let _com = Com::start();
        mailbox.send(News::Entries(paths.into_iter().map(entry_for).collect(), to));
    });
}

/// The calling thread needs COM.
fn entry_for(path: PathBuf) -> Entry {
    let own = |name: Option<&OsStr>| name.map(|name| name.to_string_lossy().into_owned());
    if has_extension(&path, &["lnk"]) {
        let name = own(path.file_stem()).unwrap_or_default();
        let Some(shortcut) = shortcut::read(&path) else { return Entry { name, path, ..Entry::default() } };
        let is_own = shortcut.target.parent().is_some_and(|own| path_key(own) == path_key(&shortcut.dir));
        return Entry {
            name,
            is_folder: shortcut.target.is_dir(),
            path: shortcut.target,
            args: shortcut.args,
            dir: if is_own { PathBuf::new() } else { shortcut.dir },
            icon: shortcut.icon,
            rights: if shortcut.as_admin { Rights::Admin } else { Rights::Shared },
            ..Entry::default()
        };
    }
    let is_folder = path.is_dir();
    let has_plain_name = has_extension(&path, &["exe", "com", "bat", "cmd", "url"]);
    let described = if is_folder { None } else { icon::describe(&path, 16).0 };
    let name = described
        .or_else(|| own(if has_plain_name && !is_folder { path.file_stem() } else { path.file_name() }))
        // a drive
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    Entry { name, path, is_folder, ..Entry::default() }
}

/// Something that was found.
pub fn open_files(mailbox: Mailbox, paths: Vec<PathBuf>) {
    thread::spawn(move || {
        let _com = Com::start();
        let (mut opened, mut failed) = (vec![], None);
        for path in paths {
            match launch::open(&path) {
                Ok(()) => opened.push(path),
                Err(LaunchError::Cancelled) => {}
                Err(error) => failed = failed.or(Some((name_of(&path), error))),
            }
        }
        mailbox.send(News::FilesOpened(opened, failed));
    });
}

/// Into the recycle bin.
pub fn delete_files(mailbox: Mailbox, paths: Vec<PathBuf>) {
    thread::spawn(move || {
        let _com = Com::start();
        let name = paths.first().map(|path| name_of(path)).unwrap_or_default();
        mailbox.send(match files::recycle(paths) {
            Ok(gone) => News::FilesDeleted(gone),
            Err(error) => News::FileNotChanged(name, error_code(&error.into())),
        });
    });
}

pub fn rename_file(mailbox: Mailbox, path: PathBuf, name: String) {
    thread::spawn(move || {
        let _com = Com::start();
        mailbox.send(match files::rename(&path, &name) {
            Ok(to) => News::FileRenamed(path, to),
            Err(error) => News::FileNotChanged(name_of(&path), error_code(&error)),
        });
    });
}

/// The whole menu of File Explorer, or only the properties.
pub fn show_shell_menu(mailbox: Mailbox, is_menu: bool, paths: Vec<PathBuf>) {
    thread::spawn(move || {
        if let Err(error) = shellmenu::start(is_menu, &paths) {
            mailbox.send(News::NotShown(LaunchError::Os(error_code(&error))));
        }
    });
}

/// Takes an administrator.
pub fn keep_journals(mailbox: Mailbox, letters: Vec<char>) {
    thread::spawn(move || {
        const CANCELLED: u32 = 1223;
        let _com = Com::start();
        let result = volume::keep_journals(&letters).map_err(|error| error_code(&error));
        if result != Err(CANCELLED) {
            mailbox.send(News::JournalsKept(result));
        }
    });
}

/// `size` is in physical pixels. Some of them can take a while.
pub fn load_file_icons(mailbox: Mailbox, wanted: Wanted, size: u32) {
    const TOGETHER: Duration = Duration::from_millis(50);
    thread::spawn(move || {
        let _com = Com::start();
        let folder = Env::current().windows;
        let (mut icons, mut sent) = (vec![], Instant::now());
        for (key, path) in wanted {
            icons.push((key, icon::of(path.as_ref().unwrap_or(&folder), size)));
            if sent.elapsed() > TOGETHER {
                mailbox.send(News::FileIcons(std::mem::take(&mut icons)));
                sent = Instant::now();
            }
        }
        mailbox.send(News::FileIcons(icons));
    });
}

/// In File Explorer, in the folder it lies in.
pub fn reveal(mailbox: Mailbox, path: PathBuf) {
    thread::spawn(move || {
        let _com = Com::start();
        if let Err(error) = launch::reveal(&path) {
            mailbox.send(News::NotShown(error));
        }
    });
}

/// `size` is in physical pixels.
pub fn load_icons(mailbox: Mailbox, round: u32, entries: Vec<Entry>, size: u32) {
    thread::spawn(move || mailbox.send(News::Icons(round, icons_of(&entries, size))));
}

pub fn icons_of(entries: &[Entry], size: u32) -> Icons {
    let _com = Com::start();
    let paths: HashSet<PathBuf> = entries.iter().map(|entry| entry.path.clone()).collect();
    let there = check_paths(paths.into_iter().collect());
    let mut icons = Icons::default();
    for entry in entries {
        match there.get(&entry.path) {
            Some(true) if !icons.images.contains_key(&entry.icon_key()) => {
                let own = entry.icon.as_ref().and_then(|(file, index)| icon::from_file(file, *index, size));
                let image = own.or_else(|| icon::describe(&entry.path, size).1);
                icons.images.extend(image.map(|image| (entry.icon_key(), image)));
            }
            Some(false) => {
                icons.gone.insert(path_key(&entry.path));
            }
            _ => {}
        }
    }
    icons
}

/// In File Explorer. Just asking whether a network folder exists can take many seconds.
pub fn show_folder(mailbox: Mailbox, dir: PathBuf) {
    thread::spawn(move || {
        let _com = Com::start();
        if let Err(error) = launch::open_folder(&dir) {
            mailbox.send(News::NotShown(error));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_dropped_gets_the_name_the_user_knows() {
        let _com = Com::start();
        let dir = tempfile::tempdir().unwrap();
        let entry = |name: &str| {
            let path = dir.path().join(name);
            if name.ends_with("folder") {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, "").unwrap();
            }
            let entry = entry_for(path.clone());
            assert_eq!(entry.path, path);
            (entry.name, entry.is_folder)
        };
        assert_eq!(entry("合同.v2.folder"), ("合同.v2.folder".into(), true));
        assert_eq!(entry("说明.txt"), ("说明.txt".into(), false));
        assert_eq!(entry("启动 1.2.bat"), ("启动 1.2".into(), false));
        assert_eq!(entry("网页.url"), ("网页".into(), false));
        // one that nothing can be read from is still opened by Windows
        assert_eq!(entry("坏的.lnk"), ("坏的".into(), false));
        // a program says itself what it is called, and a drive has no name
        assert_ne!(entry_for(r"C:\Windows\regedit.exe".into()).name, "regedit");
        assert_eq!(entry_for(r"C:\".into()).name, r"C:\");
    }

    #[test]
    fn entries_have_their_own_icon_or_that_of_the_program() {
        let regedit = Entry { path: r"C:\Windows\regedit.exe".into(), ..Entry::default() };
        let library = r"C:\Windows\System32\shell32.dll";
        let with_icon = |index| Entry { icon: Some((library.into(), index)), ..regedit.clone() };
        let gone = Entry { path: r"C:\Nope\x.exe".into(), ..Entry::default() };
        let entries = [regedit.clone(), with_icon(3), with_icon(99_999), gone.clone()];
        let icons = icons_of(&entries, 32);
        let image = |i: usize| &icons.images[&entries[i].icon_key()];
        assert_ne!(image(0), image(1));
        assert_eq!(image(0), image(2));
        assert_eq!((icons.images.len(), icons.gone), (3, [r"c:\nope\x.exe".to_string()].into()));
    }
}
