//! The background thread that follows the sessions of Claude Code.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::agents::{Session, parse, record_dirs};
use crate::capture::ProcId;
use crate::win::process::is_running;

const INTERVAL: Duration = Duration::from_secs(1);
/// A folder for the records only appears with the first session.
const NEW_DIRS: Duration = Duration::from_secs(30);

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
            let mut records = Records::default();
            let (mut dirs, mut looked) = (vec![], None::<Instant>);
            let mut is_first = true;
            loop {
                if looked.is_none_or(|looked| looked.elapsed() > NEW_DIRS) {
                    dirs = record_dirs(&home, config_dir.as_deref(), &history_files);
                    looked = Some(Instant::now());
                }
                let is_news = records.look(&dirs, &is_running) || std::mem::take(&mut is_first);
                if alive.try_recv() == Err(TryRecvError::Disconnected) {
                    // another one has taken over
                    return;
                }
                if is_news {
                    tell(records.sessions());
                }
                if alive.recv_timeout(INTERVAL) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { _alive: sender }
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
    use crate::agents::{State, Wait};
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
