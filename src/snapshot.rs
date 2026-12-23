//! What was open and when: deciding what is worth keeping, and keeping it safely.

use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::capture::Item;
use crate::storage::write_atomic;

/// Files written by a newer version are left alone.
const VERSION: u32 = 1;
const SESSIONS_KEPT: usize = 3;
const PER_SESSION: usize = 10;

/// One signing in. Locking and sleeping do not begin a new one. Every kind of shutdown does, with fast startup
/// too, and so does signing out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionKey {
    pub logon_ms: i64,
}

impl SessionKey {
    /// A program run as administrator sees a time that is a few milliseconds off.
    pub fn is_same(&self, other: &Self) -> bool {
        self.logon_ms.abs_diff(other.logon_ms) < 5_000
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub version: u32,
    pub session: SessionKey,
    pub seq: u32,
    pub taken_ms: i64,
    pub items: Vec<Item>,
}

pub enum Event {
    /// `shutting_down`: Windows was going down before or after looking.
    Captured {
        items: Vec<Item>,
        shutting_down: bool,
    },
    CaptureFailed,
    Locked,
    Unlocked,
    Paused(bool),
}

pub struct Recorder {
    session: SessionKey,
    next_seq: u32,
    last: Vec<Item>,
    locked: bool,
    paused: bool,
}

impl Recorder {
    pub fn new(session: SessionKey, next_seq: u32) -> Self {
        Self { session, next_seq, last: vec![], locked: false, paused: false }
    }

    pub fn wants_capture(&self) -> bool {
        !self.locked && !self.paused
    }

    /// The last snapshot did not make it to the disk.
    pub fn save_failed(&mut self) {
        self.last.clear();
    }

    /// Returns what has to be saved now.
    pub fn on(&mut self, event: Event, now_ms: i64) -> Option<Snapshot> {
        match event {
            Event::Locked => self.locked = true,
            Event::Unlocked => self.locked = false,
            Event::Paused(paused) => self.paused = paused,
            // a program may be missing only because Windows has closed it already
            Event::CaptureFailed | Event::Captured { shutting_down: true, .. } => {}
            Event::Captured { items, .. } if self.wants_capture() && items != self.last => {
                self.last.clone_from(&items);
                let seq = self.next_seq;
                self.next_seq += 1;
                return Some(Snapshot {
                    version: VERSION,
                    session: self.session,
                    seq,
                    taken_ms: now_ms,
                    items,
                });
            }
            Event::Captured { .. } => {}
        }
        None
    }
}

pub struct Store {
    pub dir: PathBuf,
}

struct Found {
    logon_ms: i64,
    seq: u32,
    path: PathBuf,
    /// A write that never finished.
    leftover: bool,
}

impl Store {
    pub fn save(&self, snapshot: &Snapshot) -> io::Result<()> {
        let name = format!("{}-{}.json", snapshot.session.logon_ms, snapshot.seq);
        write_atomic(&self.dir.join(name), &serde_json::to_vec(snapshot)?)
    }

    /// Our own files, newest first. Anything else in the folder is not ours to touch.
    fn files(&self) -> Vec<Found> {
        let parse = |path: PathBuf| {
            let name = path.file_name()?.to_str()?;
            let (name, leftover) = name.strip_suffix(".tmp").map_or((name, false), |name| (name, true));
            let (logon, seq) = name.strip_suffix(".json")?.split_once('-')?;
            Some(Found { logon_ms: logon.parse().ok()?, seq: seq.parse().ok()?, path, leftover })
        };
        let entries = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let mut files: Vec<Found> = entries.filter_map(|entry| parse(entry.path())).collect();
        files.sort_by_key(|file| Reverse((file.logon_ms, file.seq)));
        files
    }

    /// Every readable snapshot, newest first.
    pub fn load_all(&self) -> Vec<Snapshot> {
        let files = self.files().into_iter().filter(|file| !file.leftover);
        files
            .filter_map(|file| serde_json::from_slice::<Snapshot>(&fs::read(file.path).ok()?).ok())
            .filter(|snapshot| snapshot.version <= VERSION)
            .collect()
    }

    /// Keeps the last few sessions and the last few states of each.
    pub fn prune(&self) -> io::Result<()> {
        // with the number of files found so far
        let mut sessions: Vec<(SessionKey, usize)> = Vec::new();
        for file in self.files() {
            if file.leftover {
                fs::remove_file(file.path)?;
                continue;
            }
            if is_newer(&file.path) {
                continue;
            }
            let session = SessionKey { logon_ms: file.logon_ms };
            let known = sessions.iter().position(|(other, _)| other.is_same(&session));
            let index = known.unwrap_or(sessions.len());
            if known.is_none() {
                sessions.push((session, 0));
            }
            sessions[index].1 += 1;
            if index >= SESSIONS_KEPT || sessions[index].1 > PER_SESSION {
                fs::remove_file(file.path)?;
            }
        }
        Ok(())
    }

    /// What can be restored: everything from earlier sessions that is not empty, newest first.
    pub fn candidates(&self, current: &SessionKey) -> Vec<Snapshot> {
        let mut all = self.load_all();
        all.retain(|snapshot| !snapshot.session.is_same(current) && !snapshot.items.is_empty());
        all
    }

    pub fn clear(&self) -> io::Result<()> {
        self.files().into_iter().try_for_each(|file| fs::remove_file(file.path))
    }
}

fn is_newer(file: &Path) -> bool {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Header>(&bytes).ok())
        .is_some_and(|header| header.version > VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::ItemKind;

    const NOW: SessionKey = SessionKey { logon_ms: 1_000_000 };

    fn items(names: &[&str]) -> Vec<Item> {
        let item = |name: &&str| Item {
            kind: ItemKind::App,
            path: format!(r"D:\{name}.exe").into(),
            name: name.to_string(),
        };
        names.iter().map(item).collect()
    }

    fn captured(names: &[&str]) -> Event {
        Event::Captured { items: items(names), shutting_down: false }
    }

    #[test]
    fn unchanged_items_are_not_saved_again() {
        let mut r = Recorder::new(NOW, 4);
        let first = r.on(captured(&["a"]), 10).unwrap();
        assert_eq!((first.seq, first.taken_ms, first.session, first.version), (4, 10, NOW, VERSION));
        assert_eq!(first.items, items(&["a"]));
        assert_eq!(r.on(captured(&["a"]), 20), None);
        let second = r.on(captured(&["a", "b"]), 30).unwrap();
        assert_eq!((second.seq, second.taken_ms), (5, 30));
        // going back to an earlier state is a change too
        assert_eq!(r.on(captured(&["a"]), 40).unwrap().seq, 6);
    }

    #[test]
    fn capture_overlapping_shutdown_is_dropped() {
        let mut r = Recorder::new(NOW, 0);
        r.on(captured(&["a", "b"]), 1).unwrap();
        let half = Event::Captured { items: items(&["a"]), shutting_down: true };
        assert_eq!(r.on(half, 2), None);
    }

    #[test]
    fn recording_resumes_after_cancel() {
        let mut r = Recorder::new(NOW, 0);
        r.on(captured(&["a", "b"]), 1).unwrap();
        r.on(Event::Captured { items: items(&["a"]), shutting_down: true }, 2);
        // the shutdown was cancelled after one program had been closed
        assert!(r.wants_capture());
        assert_eq!(r.on(captured(&["a"]), 3).unwrap().items, items(&["a"]));
    }

    #[test]
    fn locked_or_paused_records_nothing() {
        for (stop, go) in [(Event::Locked, Event::Unlocked), (Event::Paused(true), Event::Paused(false))] {
            let mut r = Recorder::new(NOW, 0);
            assert!(r.wants_capture());
            r.on(stop, 1);
            assert!(!r.wants_capture());
            // one that was already under way
            assert_eq!(r.on(captured(&["a"]), 2), None);
            r.on(go, 3);
            assert!(r.wants_capture() && r.on(captured(&["a"]), 4).is_some());
        }
        let mut both = Recorder::new(NOW, 0);
        both.on(Event::Paused(true), 1);
        both.on(Event::Locked, 2);
        both.on(Event::Unlocked, 3);
        assert!(!both.wants_capture());
    }

    #[test]
    fn capture_failure_saves_nothing() {
        let mut r = Recorder::new(NOW, 0);
        r.on(captured(&["a"]), 1).unwrap();
        assert_eq!(r.on(Event::CaptureFailed, 2), None);
        assert_eq!(r.on(captured(&["a"]), 3), None);
    }

    #[test]
    fn a_failed_save_is_tried_again() {
        let mut r = Recorder::new(NOW, 0);
        r.on(captured(&["a"]), 1).unwrap();
        r.save_failed();
        assert_eq!(r.on(captured(&["a"]), 2).unwrap().items, items(&["a"]));
    }

    #[test]
    fn empty_state_right_after_login_is_not_saved() {
        let mut r = Recorder::new(NOW, 0);
        assert_eq!(r.on(captured(&[]), 1), None);
        assert_eq!(r.on(captured(&["a"]), 2).unwrap().seq, 0);
        // everything was closed by hand: that is the state before the shutdown
        assert!(r.on(captured(&[]), 3).unwrap().items.is_empty());
    }

    fn store() -> (tempfile::TempDir, Store) {
        let root = tempfile::tempdir().unwrap();
        let store = Store { dir: root.path().join("snapshots") };
        (root, store)
    }

    fn snapshot(logon_ms: i64, seq: u32) -> Snapshot {
        Snapshot {
            version: VERSION,
            session: SessionKey { logon_ms },
            seq,
            taken_ms: logon_ms + seq as i64,
            items: items(&["a"]),
        }
    }

    fn ids(list: &[Snapshot]) -> Vec<(i64, u32)> {
        list.iter().map(|s| (s.session.logon_ms, s.seq)).collect()
    }

    #[test]
    fn saved_snapshots_come_back_newest_first() {
        let (_root, store) = store();
        assert!(store.load_all().is_empty());
        for (logon, seq) in [(900, 9), (900, 10), (1_000_000, 0)] {
            store.save(&snapshot(logon, seq)).unwrap();
        }
        let all = store.load_all();
        assert_eq!(ids(&all), [(1_000_000, 0), (900, 10), (900, 9)]);
        assert_eq!(all[0], snapshot(1_000_000, 0));
    }

    #[test]
    fn prune_keeps_3_sessions_and_10_each() {
        let (_root, store) = store();
        for logon in [10_000, 20_000, 30_000, 40_000] {
            for seq in 0..12 {
                store.save(&snapshot(logon, seq)).unwrap();
            }
        }
        store.prune().unwrap();
        let left = ids(&store.load_all());
        assert_eq!(left.len(), 30);
        assert_eq!((left[0], left[9], left[29]), ((40_000, 11), (40_000, 2), (20_000, 2)));
    }

    #[test]
    fn candidates_exclude_current_session_newest_first() {
        let (_root, store) = store();
        store.save(&snapshot(10_000, 0)).unwrap();
        store.save(&snapshot(20_000, 1)).unwrap();
        store.save(&snapshot(20_000, 0)).unwrap();
        store.save(&Snapshot { items: vec![], ..snapshot(20_000, 2) }).unwrap();
        store.save(&snapshot(1_000_000, 0)).unwrap();
        // seen by a copy that runs as administrator
        let current = SessionKey { logon_ms: 1_000_003 };
        assert_eq!(ids(&store.candidates(&current)), [(20_000, 1), (20_000, 0), (10_000, 0)]);
    }

    #[test]
    fn corrupt_file_is_skipped() {
        let (_root, store) = store();
        store.save(&snapshot(10_000, 0)).unwrap();
        fs::write(store.dir.join("10000-1.json"), "{\"version\":1,").unwrap();
        fs::write(store.dir.join("10000-2.json.tmp"), "half").unwrap();
        fs::write(store.dir.join("notes.txt"), "mine").unwrap();
        assert_eq!(ids(&store.load_all()), [(10_000, 0)]);
        store.prune().unwrap();
        assert!(store.dir.join("notes.txt").exists());
    }

    #[test]
    fn newer_version_file_is_skipped_not_deleted() {
        let (_root, store) = store();
        fs::create_dir_all(&store.dir).unwrap();
        let newer = store.dir.join("1-0.json");
        fs::write(&newer, r#"{"version":2,"something":"else"}"#).unwrap();
        for logon in [10_000, 20_000, 30_000, 40_000] {
            store.save(&snapshot(logon, 0)).unwrap();
        }
        store.prune().unwrap();
        assert!(newer.exists());
        assert_eq!(ids(&store.load_all()), [(40_000, 0), (30_000, 0), (20_000, 0)]);
    }

    #[test]
    fn clear_removes_only_our_files() {
        let (_root, store) = store();
        store.clear().unwrap();
        store.save(&snapshot(10_000, 0)).unwrap();
        fs::write(store.dir.join("10000-1.json"), "broken").unwrap();
        fs::write(store.dir.join("notes.txt"), "mine").unwrap();
        store.clear().unwrap();
        let left: Vec<_> = fs::read_dir(&store.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["notes.txt"]);
    }
}
