//! The background thread that follows the sessions of the coding agents.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::agents::{Agent, Session, State, parse, record_dirs};
use crate::capture::ProcId;
use crate::codex;
use crate::overview::{Seat, seats};
use crate::win::process::{is_any_running, is_running, list_processes};
use crate::win::window::{terminal_windows, title_of};
use crate::win::{embed, time};

const INTERVAL: Duration = Duration::from_secs(1);
/// A folder for the records only appears with the first session.
const NEW_DIRS: Duration = Duration::from_secs(30);
/// How often to look whether one of the other agents has been started.
const NEW_SEATS: Duration = Duration::from_secs(5);

/// Ends with the program, or when it is dropped.
pub struct Watch {
    /// Nothing is ever sent.
    _alive: Sender<()>,
}

impl Watch {
    /// `tell` gets all sessions that are running: at first, and every time something about them has changed.
    pub fn start(history_files: Vec<PathBuf>, tell: impl Fn(Vec<Session>) + Send + 'static) -> Self {
        let (sender, alive) = channel::<()>();
        thread::spawn(move || {
            let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
            let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
            let (mut records, mut others) = (Records::default(), Others::default());
            let (mut dirs, mut looked) = (vec![], None::<Instant>);
            let mut is_first = true;
            loop {
                if looked.is_none_or(|looked| looked.elapsed() > NEW_DIRS) {
                    dirs = record_dirs(&home, config_dir.as_deref(), &history_files);
                    looked = Some(Instant::now());
                }
                if others.looked.is_none_or(|looked| looked.elapsed() > NEW_SEATS) {
                    others.sit_down(find_seats());
                }
                let has_changed = others.look(&title_of, &is_running, time::now_ms());
                let is_news =
                    records.look(&dirs, &is_running) || has_changed || std::mem::take(&mut is_first);
                if alive.try_recv() == Err(TryRecvError::Disconnected) {
                    // another one has taken over
                    return;
                }
                if is_news {
                    tell(records.sessions().into_iter().chain(others.sessions()).collect());
                }
                if alive.recv_timeout(INTERVAL) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { _alive: sender }
    }
}

fn find_seats() -> Vec<Seat> {
    if !is_any_running(&["codex.exe"]) {
        return vec![];
    }
    let windows = terminal_windows(&embed::guests());
    list_processes(&[]).map(|procs| seats(&windows, &procs)).unwrap_or_default()
}

/// The agents that keep no records.
#[derive(Default)]
struct Others {
    looked: Option<Instant>,
    /// With what is known about each.
    seats: Vec<(Seat, Option<Session>)>,
}

impl Others {
    fn sit_down(&mut self, seats: Vec<Seat>) {
        self.looked = Some(Instant::now());
        let mut known = std::mem::take(&mut self.seats);
        let session_of = |seat: &Seat| {
            let place = known.iter().position(|(other, _)| other.proc == seat.proc)?;
            known.swap_remove(place).1
        };
        let sessions: Vec<_> = seats.iter().map(session_of).collect();
        self.seats = seats.into_iter().zip(sessions).collect();
    }

    /// Returns whether anything is different now.
    fn look(
        &mut self,
        title_of: &dyn Fn(isize) -> String,
        is_running: &dyn Fn(ProcId) -> bool,
        now_ms: i64,
    ) -> bool {
        let before = self.sessions();
        for (seat, session) in &mut self.seats {
            let state = is_running(seat.proc).then(|| state_of(seat, title_of)).flatten();
            let known = session.take();
            *session = state.map(|state| match known {
                Some(known) if known.state == state => known,
                _ => Session {
                    agent: seat.agent,
                    proc: seat.proc,
                    // good for as long as it is running
                    id: format!("{}-{}", seat.proc.pid, seat.proc.created),
                    name: String::new(),
                    cwd: seat.cwd.clone(),
                    state,
                    since_ms: now_ms,
                },
            });
        }
        self.sessions() != before
    }

    fn sessions(&self) -> Vec<Session> {
        self.seats.iter().filter_map(|(_, session)| session.clone()).collect()
    }
}

/// `None` when that cannot be seen at the moment.
fn state_of(seat: &Seat, title_of: &dyn Fn(isize) -> String) -> Option<State> {
    match seat.agent {
        Agent::Codex => codex::state(&title_of(seat.window), &seat.cwd, seat.one_tab),
        Agent::Agy | Agent::Claude => None,
    }
}

/// What the files said when they were last read.
#[derive(Default)]
struct Records {
    files: HashMap<PathBuf, Known>,
}

struct Known {
    stamp: Option<(SystemTime, u64)>,
    session: Option<Session>,
}

impl Records {
    /// Returns whether anything is different now. Only files that have changed are read.
    fn look(&mut self, dirs: &[PathBuf], is_running: &dyn Fn(ProcId) -> bool) -> bool {
        let before = self.sessions();
        let mut there = vec![];
        for entry in dirs.iter().filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten() {
            let file = entry.path();
            if file.extension().is_some_and(|extension| extension == "json") {
                let stamp = entry.metadata().ok().and_then(|data| Some((data.modified().ok()?, data.len())));
                self.read(&file, stamp);
                there.push(file);
            }
        }
        self.files.retain(|file, _| there.contains(file));
        for known in self.files.values_mut() {
            // left behind by a session that was ended by force
            known.session.take_if(|session| !is_running(session.proc));
        }
        self.sessions() != before
    }

    fn read(&mut self, file: &Path, stamp: Option<(SystemTime, u64)>) {
        let known = self.files.get(file);
        if known.is_some_and(|known| known.stamp.is_some() && known.stamp == stamp) {
            return;
        }
        let Ok(bytes) = fs::read(file) else { return };
        let session = parse(&bytes);
        let is_whole = serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok();
        if is_whole {
            self.files.insert(file.into(), Known { stamp, session });
        }
        // being written right now: what was known before still holds, and it is read again next time
    }

    /// Always in the same order.
    fn sessions(&self) -> Vec<Session> {
        let mut list: Vec<Session> = self.files.values().filter_map(|known| known.session.clone()).collect();
        list.sort_by_key(|session| (session.proc.created, session.proc.pid));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Wait;
    use std::cell::RefCell;

    struct Folder {
        dir: tempfile::TempDir,
        records: Records,
        ended: RefCell<Vec<u32>>,
        writes: u64,
    }

    impl Folder {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self { dir, records: Records::default(), ended: RefCell::default(), writes: 0 }
        }

        fn file(&self, pid: u32) -> PathBuf {
            self.dir.path().join(format!("{pid}.json"))
        }

        /// Every write has a time of its own, however fast the test is.
        fn put(&mut self, pid: u32, text: &str) {
            self.writes += 1;
            fs::write(self.file(pid), text).unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + self.writes);
            fs::File::options().write(true).open(self.file(pid)).unwrap().set_modified(time).unwrap();
        }

        fn look(&mut self) -> bool {
            let ended = self.ended.borrow();
            self.records.look(&[self.dir.path().into()], &|id| !ended.contains(&id.pid))
        }

        fn states(&self) -> Vec<(u32, State)> {
            self.records.sessions().iter().map(|session| (session.proc.pid, session.state)).collect()
        }
    }

    fn record(pid: u32, status: &str) -> String {
        format!(
            r#"{{"pid":{pid},"procStart":"{pid}","kind":"interactive","cwd":"E:\\a","status":"{status}","statusUpdatedAt":5}}"#
        )
    }

    const WAITING: State = State::Waiting(Wait::Answer);

    #[test]
    fn only_changes_are_reported() {
        let mut folder = Folder::new();
        assert!(!folder.look());
        folder.put(7, &record(7, "busy"));
        folder.put(3, &record(3, "idle"));
        fs::write(folder.dir.path().join("7.abc.key"), "secret").unwrap();
        assert!(folder.look());
        assert_eq!(folder.states(), [(3, State::Idle), (7, State::Busy)]);
        assert!(!folder.look());

        folder.put(7, &record(7, "waiting"));
        assert!(folder.look());
        assert_eq!(folder.states(), [(3, State::Idle), (7, WAITING)]);
        // written again with nothing new in it
        folder.put(7, &record(7, "waiting"));
        assert!(!folder.look());

        fs::remove_file(folder.file(3)).unwrap();
        assert!(folder.look());
        assert_eq!(folder.states(), [(7, WAITING)]);
    }

    #[test]
    fn a_file_that_is_being_written_changes_nothing_until_it_is_whole() {
        let mut folder = Folder::new();
        folder.put(7, &record(7, "waiting"));
        assert!(folder.look());
        let next = record(7, "busy");
        for half in ["", &next[..next.len() / 2]] {
            folder.put(7, half);
            assert!(!folder.look());
            assert_eq!(folder.states(), [(7, WAITING)]);
        }
        folder.put(7, &next);
        assert!(folder.look());
        assert_eq!(folder.states(), [(7, State::Busy)]);
    }

    #[test]
    fn a_session_that_was_ended_by_force_is_gone_although_its_file_is_still_there() {
        let mut folder = Folder::new();
        folder.put(7, &record(7, "waiting"));
        assert!(folder.look());
        folder.ended.borrow_mut().push(7);
        assert!(folder.look());
        assert!(folder.states().is_empty());
        assert!(!folder.look());
    }

    #[test]
    fn the_title_of_codex_is_followed_for_as_long_as_it_can_be_seen() {
        let seat = |pid, one_tab| Seat {
            proc: ProcId { pid, created: 1 },
            agent: Agent::Codex,
            cwd: r"E:\orders".into(),
            window: pid as isize,
            one_tab,
        };
        let title = RefCell::new("⠼ orders");
        let mut others = Others::default();
        others.sit_down(vec![seat(7, false)]);
        let look = |others: &mut Others, now_ms| {
            let has_changed = others.look(&|_| title.borrow().to_string(), &|_| true, now_ms);
            let known = others.sessions().first().map(|session| (session.state, session.since_ms));
            (has_changed, known)
        };
        assert_eq!(look(&mut others, 10), (true, Some((State::Busy, 10))));
        title.replace("⠧ orders");
        assert_eq!(look(&mut others, 20), (false, Some((State::Busy, 10))));
        title.replace("[ ! ] Action Required | orders");
        let waiting = Some((State::Waiting(Wait::Approval), 30));
        assert_eq!(look(&mut others, 30), (true, waiting));
        // the sign blinks, and somebody has looked for new ones
        title.replace("[ . ] Action Required | orders");
        others.sit_down(vec![seat(6, true), seat(7, false)]);
        assert!(look(&mut others, 40).0);
        assert_eq!(others.sessions().iter().map(|session| session.since_ms).collect::<Vec<_>>(), [40, 30]);
        // another tab is on display
        others.sit_down(vec![seat(7, false)]);
        title.replace("✳ Add refunds");
        assert_eq!(look(&mut others, 50), (true, None));
        title.replace("orders");
        assert_eq!(look(&mut others, 60), (true, Some((State::Idle, 60))));
        // it has ended
        assert!(others.look(&|_| "orders".into(), &|_| false, 70) && others.sessions().is_empty());
    }

    #[test]
    fn unchanged_files_are_not_read_again() {
        let mut folder = Folder::new();
        folder.put(7, &record(7, "busy"));
        assert!(folder.look());
        // the same size and time, so there is no way to tell
        let time = fs::metadata(folder.file(7)).unwrap().modified().unwrap();
        fs::write(folder.file(7), record(7, "idle")).unwrap();
        fs::File::options().write(true).open(folder.file(7)).unwrap().set_modified(time).unwrap();
        assert!(!folder.look());
        assert_eq!(folder.states(), [(7, State::Busy)]);
    }
}
