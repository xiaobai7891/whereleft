//! Slow work done away from the window's thread. Results come back as `WM_NEWS`.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::recent::check_dir;
use crate::history::{self, DirEntry, path_key};
use crate::listing::DirState;
use crate::terminal::{self, FoundTerminals, LaunchError, OpenMode, Terminal};
use crate::win::launch;

/// Something is waiting in the inbox.
pub const WM_NEWS: u32 = WM_APP + 1;

/// How long the list waits for folder checks before it is shown, so that rows do not vanish right away.
const PATIENCE: Duration = Duration::from_millis(250);

pub enum News {
    Listing(Listing),
    /// A folder check that took longer than the list was willing to wait.
    Checked(String, DirState),
    Opened(Opening),
}

pub struct Listing {
    /// Only the answer to the latest request counts.
    pub round: u32,
    pub entries: Vec<DirEntry>,
    /// By `history::path_key`.
    pub states: HashMap<String, DirState>,
    /// The history files that were read.
    pub files: Vec<PathBuf>,
    pub found: FoundTerminals,
}

pub struct Opening {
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

    fn send(&self, news: News) {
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
            let sender = sender.clone();
            thread::spawn(move || {
                for (key, path) in dirs {
                    let _ = sender.send((key, check_dir(&path)));
                }
            });
        }
        drop(sender);

        let found = terminal::detect();
        let deadline = Instant::now() + PATIENCE;
        let mut states = HashMap::new();
        while let Ok((key, state)) = checks.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            states.insert(key, state);
        }
        mailbox.send(News::Listing(Listing { round, entries, states, files, found }));
        for (key, state) in checks {
            mailbox.send(News::Checked(key, state));
        }
    });
}

pub fn open(mailbox: Mailbox, terminal: Terminal, mode: OpenMode, dirs: Vec<PathBuf>, found: FoundTerminals) {
    thread::spawn(move || {
        let (dirs, error) = launch::open_terminals(&terminal, mode, dirs, &found);
        mailbox.send(News::Opened(Opening { dirs, terminal, error }));
    });
}
