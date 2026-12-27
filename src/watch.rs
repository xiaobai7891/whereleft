//! The background thread that follows the sessions of the coding agents.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

use crate::agents::{Agent, Session, parse, record_dirs};
use crate::agy::{self, Database, Talk};
use crate::capture::ProcId;
use crate::codex;
use crate::history::path_key;
use crate::overview::{Seat, seats};
use crate::text::without_isolated_mark;
use crate::win::account::profile;
use crate::win::process::{is_running, isolated_folder, list_briefly, pids_of};
use crate::win::window::{terminal_windows, title_of};
use crate::win::{embed, time};

const INTERVAL: Duration = Duration::from_secs(1);
/// A folder for the records only appears with the first session.
const NEW_DIRS: Duration = Duration::from_secs(30);
/// How often to look whether one of the other agents has been started. With many programs running, just counting
/// them takes a while.
const NEW_SEATS: Duration = Duration::from_secs(10);
/// Tabs can be moved from one window to another.
const MOVED: Duration = Duration::from_secs(30);
/// So often in a row the database of agy may be out of reach before that is taken seriously.
const MISSES: u32 = 5;

/// Where Claude Code keeps the records in the folder of an account.
pub const RECORDS: &str = r".claude\sessions";
/// They are much shorter than that.
const LONGEST: u64 = 65_536;

/// Where these are for this account. It must not send us somewhere else by a link, such as to another computer.
fn own_records(home: &Path) -> Option<PathBuf> {
    let dir = home.join(RECORDS);
    let is_own = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|data| data.is_dir());
    (is_own(dir.parent()?) && is_own(&dir)).then_some(dir)
}

/// A file of such an account, unless it has become a link or something large in the meantime.
fn read_foreign(file: &Path) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(file)?;
    let mut bytes = vec![];
    if !file.metadata()?.is_file() || file.take(LONGEST + 1).read_to_end(&mut bytes)? as u64 > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

/// Ends with the program, or when it is dropped.
pub struct Watch {
    /// Nothing is ever sent.
    _alive: Sender<()>,
}

impl Watch {
    /// `tell` gets all sessions that are running: at first, and every time something about them has changed.
    /// `accounts` are the identifiers of those that isolated terminals run under.
    pub fn start(
        history_files: Vec<PathBuf>,
        accounts: Vec<String>,
        tell: impl Fn(Vec<Session>) + Send + 'static,
    ) -> Self {
        let (sender, alive) = channel::<()>();
        thread::spawn(move || {
            let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
            let config_dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
            let (mut records, mut others) = (Records::default(), Others::default());
            let (mut dirs, mut homes) = (vec![], vec![]);
            let (mut looked, mut counted) = (None::<Instant>, None::<Instant>);
            let database = RefCell::new(Database::new(&home));
            let mut is_first = true;
            loop {
                if looked.is_none_or(|looked| looked.elapsed() > NEW_DIRS) {
                    dirs = record_dirs(&home, config_dir.as_deref(), &history_files);
                    // they only have a folder after the first terminal
                    homes = accounts.iter().filter_map(|account| profile(account)).collect();
                    looked = Some(Instant::now());
                }
                if counted.is_none_or(|counted| counted.elapsed() > NEW_SEATS) {
                    let pids = pids_of(&["codex.exe", "agy.exe"]);
                    if others.are_outdated(&pids) {
                        let seats = if pids.is_empty() { vec![] } else { find_seats() };
                        others.sit_down(seats);
                        others.pids = pids;
                    }
                    counted = Some(Instant::now());
                }
                let talks = || database.borrow_mut().talks();
                let title_of = |id| without_isolated_mark(&title_of(id)).to_string();
                let has_changed = others.look(&title_of, &talks, &is_running, time::now_ms());
                let isolated: Vec<PathBuf> = homes.iter().filter_map(|home| own_records(home)).collect();
                let is_news = records.look(&dirs, &isolated, &is_running)
                    || has_changed
                    || std::mem::take(&mut is_first);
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

/// Takes a while, compared to everything else here.
fn find_seats() -> Vec<Seat> {
    let windows = terminal_windows(&embed::guests());
    list_briefly().map(|procs| seats(&windows, &procs)).unwrap_or_default()
}

/// The agents that keep no records.
#[derive(Default)]
struct Others {
    /// All of them that were running when the seats were found.
    pids: Vec<u32>,
    looked: Option<Instant>,
    /// With what is known about each.
    seats: Vec<(Seat, Option<Session>)>,
    /// What the database of agy said when it was last read, and how often that has failed since.
    talks: Option<Vec<Talk>>,
    misses: u32,
    /// What the last look has found.
    found: Vec<Session>,
}

impl Others {
    fn are_outdated(&self, pids: &[u32]) -> bool {
        self.pids != pids || !pids.is_empty() && self.looked.is_none_or(|looked| looked.elapsed() > MOVED)
    }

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

    /// Returns whether anything is different from the last time.
    fn look(
        &mut self,
        title_of: &dyn Fn(isize) -> String,
        talks: &dyn Fn() -> Option<Vec<Talk>>,
        is_running: &dyn Fn(ProcId) -> bool,
        now_ms: i64,
    ) -> bool {
        // the database of those in isolated terminals is not that of the user
        let is_known = |seat: &&Seat| seat.agent == Agent::Agy && seat.seen.is_none();
        let agys = || self.seats.iter().map(|(seat, _)| seat).filter(is_known);
        let folders: Vec<String> = agys().map(|seat| path_key(&seat.cwd)).collect();
        if !folders.is_empty() {
            match talks() {
                Some(talks) => (self.talks, self.misses) = (Some(talks), 0),
                None => self.misses += 1,
            }
            self.talks.take_if(|_| self.misses >= MISSES);
        }
        for (seat, session) in &mut self.seats {
            let state_of = |seat: &Seat| match seat.agent {
                Agent::Codex => {
                    let cwd = seat.seen.as_ref().unwrap_or(&seat.cwd);
                    codex::state(&title_of(seat.window), cwd, seat.one_tab)
                }
                Agent::Agy => {
                    let started_s = (seat.proc.created as i64 / 10_000 - time::EPOCH_MS) / 1_000;
                    let title = title_of(seat.window);
                    let talks = self.talks.as_deref().filter(|_| seat.seen.is_none());
                    Some(agy::state(talks, &seat.cwd, started_s, &title, seat.one_tab, &folders))
                }
                Agent::Claude => None,
            };
            // nothing is known when it cannot be seen at the moment
            let state = is_running(seat.proc).then(|| state_of(seat)).flatten();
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
        let found = self.sessions();
        let has_changed = found != self.found;
        self.found = found;
        has_changed
    }

    fn sessions(&self) -> Vec<Session> {
        self.seats.iter().filter_map(|(_, session)| session.clone()).collect()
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
    fn look(&mut self, dirs: &[PathBuf], isolated: &[PathBuf], is_running: &dyn Fn(ProcId) -> bool) -> bool {
        let before = self.sessions();
        let mut there = vec![];
        for entry in dirs.iter().chain(isolated).filter_map(|dir| fs::read_dir(dir).ok()).flatten().flatten()
        {
            let file = entry.path();
            if file.extension().is_some_and(|extension| extension == "json") {
                let stamp = entry.metadata().ok().and_then(|data| Some((data.modified().ok()?, data.len())));
                let is_isolated = file.parent().is_some_and(|dir| isolated.iter().any(|other| other == dir));
                if is_isolated && !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    continue;
                }
                self.read(&file, stamp, is_isolated);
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

    fn read(&mut self, file: &Path, stamp: Option<(SystemTime, u64)>, is_isolated: bool) {
        let known = self.files.get(file);
        if known.is_some_and(|known| known.stamp.is_some() && known.stamp == stamp) {
            return;
        }
        // nobody knows who has written those of isolated terminals
        let read = if is_isolated { read_foreign(file) } else { fs::read(file) };
        let Ok(bytes) = read else { return };
        let mut session = parse(&bytes);
        if is_isolated {
            // it sees its folder as a drive, and must not speak for the sessions of the user
            session = session.and_then(|session| {
                let cwd = isolated_folder(session.proc)?;
                Some(Session { cwd, ..session })
            });
        }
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
    use crate::agents::{State, Wait};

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
            self.records.look(&[self.dir.path().into()], &[], &|id| !ended.contains(&id.pid))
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
    fn a_record_from_an_isolated_terminal_has_to_come_from_one() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = [dir.path().to_path_buf()];
        let own = crate::win::process::id_of(std::process::id()).unwrap();
        let text =
            record(own.pid, "busy").replace(&format!(r#""{}""#, own.pid), &format!(r#""{}""#, own.created));
        fs::write(dir.path().join("1.json"), text).unwrap();
        let sessions = |dirs: &[PathBuf], isolated: &[PathBuf]| {
            let mut records = Records::default();
            records.look(dirs, isolated, &|_| true);
            records.sessions().len()
        };
        assert_eq!((sessions(&dirs, &[]), sessions(&[], &dirs)), (1, 0));
    }

    #[test]
    fn an_isolated_account_cannot_send_us_somewhere_else() {
        let home = tempfile::tempdir().unwrap();
        let (dir, other) = (home.path().join(RECORDS), home.path().join("other"));
        assert_eq!(own_records(home.path()), None);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(own_records(home.path()), Some(dir.clone()));

        fs::create_dir(&other).unwrap();
        fs::remove_dir(&dir).unwrap();
        let link = [r"/c", "mklink", "/j"].map(std::ffi::OsString::from).into_iter();
        let link = link.chain([dir.clone().into(), other.into()]);
        assert!(std::process::Command::new("cmd").args(link).output().unwrap().status.success());
        assert!(dir.is_dir());
        assert_eq!(own_records(home.path()), None);

        // nor with a single file, and not with a very long one either
        let file = home.path().join("1.json");
        for (size, is_read) in [(LONGEST, true), (LONGEST + 1, false)] {
            fs::write(&file, vec![b' '; size as usize]).unwrap();
            assert_eq!(read_foreign(&file).is_ok(), is_read);
        }
        assert!(read_foreign(&dir).is_err());
    }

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
            seen: None,
            window: pid as isize,
            one_tab,
        };
        let title = RefCell::new("⠼ orders");
        let mut others = Others::default();
        others.sit_down(vec![seat(7, false)]);
        let look = |others: &mut Others, now_ms| {
            let has_changed =
                others.look(&|_| title.borrow().to_string(), &|| unreachable!(), &|_| true, now_ms);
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
        let has_changed = others.look(&|_| "orders".into(), &|| unreachable!(), &|_| false, 70);
        assert!(has_changed && others.sessions().is_empty());

        // or that was noticed when somebody has looked for new ones
        assert!(look(&mut others, 80).0);
        others.sit_down(vec![]);
        assert_eq!(look(&mut others, 90), (true, None));
        assert_eq!(look(&mut others, 100), (false, None));
    }

    #[test]
    fn agy_is_followed_in_the_background_as_well() {
        let seat = |pid, cwd: &str| Seat {
            proc: ProcId { pid, created: 116_444_736_000_000_000 + 50 * 10_000_000 },
            agent: Agent::Agy,
            cwd: cwd.into(),
            seen: None,
            window: 1,
            one_tab: false,
        };
        let mut others = Others::default();
        others.sit_down(vec![seat(7, r"E:\a"), seat(8, r"E:\b"), seat(9, r"E:\b")]);
        let talk = |state, folder: &str| Talk { state, changed_s: 50, folders: vec![folder.into()] };
        let mut look = |talks: Option<Vec<Talk>>| {
            others.look(&|_| "pwsh".into(), &|| talks.clone(), &|_| true, 90);
            others.sessions().iter().map(|session| session.state).collect::<Vec<_>>()
        };
        let approval = State::Waiting(Wait::Approval);
        // which of the two in one folder it is cannot be told
        let talks = vec![talk(approval, r"E:\a"), talk(approval, r"E:\b")];
        assert_eq!(look(Some(talks)), [approval, State::Busy, State::Busy]);
        assert_eq!(look(Some(vec![talk(State::Idle, r"E:\a")])), [State::Idle, State::Busy, State::Busy]);
        // the database may be out of reach for a moment
        for _ in 1..MISSES {
            assert_eq!(look(None), [State::Idle, State::Busy, State::Busy]);
        }
        assert_eq!(look(None), [State::Busy; 3]);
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
