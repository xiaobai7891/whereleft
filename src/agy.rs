//! What the Antigravity CLI is doing, from the database in which it keeps a line about every conversation. Of
//! that only the state, the folder and the time are read.
//!
//! The format is not documented. When it changes, the title of the terminal still tells who waits for the user.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::agents::{State, Wait};
use crate::history::path_key;
use crate::win::sqlite;

#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    pub state: State,
    /// In seconds since 1970.
    pub changed_s: i64,
    pub folders: Vec<PathBuf>,
}

/// Read again after that long, even if its files look the same.
const TRUSTED: Duration = Duration::from_secs(5);

/// The one of this user, and what was in it when it was last read.
pub struct Database {
    file: PathBuf,
    /// When its files were changed, and how long they were.
    stamps: [Option<(SystemTime, u64)>; 2],
    read: Option<Instant>,
    talks: Option<Vec<Talk>>,
}

impl Database {
    pub fn new(home: &Path) -> Self {
        let file = home.join(".gemini").join("antigravity-cli").join("conversation_summaries.db");
        Self { file, stamps: [None; 2], read: None, talks: None }
    }

    /// Reading takes much longer than looking whether anything has changed.
    pub fn talks(&mut self) -> Option<Vec<Talk>> {
        // new lines come into the second one at first
        let stamps = [self.file.clone(), self.file.with_extension("db-wal")].map(|file| {
            let data = fs::metadata(file).ok()?;
            Some((data.modified().ok()?, data.len()))
        });
        let is_fresh = self.read.is_some_and(|read| read.elapsed() < TRUSTED);
        if self.talks.is_none() || !is_fresh || stamps != self.stamps {
            self.talks = talks(&self.file);
            (self.stamps, self.read) = (stamps, Some(Instant::now()));
        }
        self.talks.clone()
    }
}

/// The latest conversations, except those without a user. `None` when they cannot be made out.
fn talks(database: &Path) -> Option<Vec<Talk>> {
    let rows = sqlite::query(
        database,
        c"select status, not_fully_idle, has_waiting_steps, strftime('%s', last_modified_time), workspace_uris
          from conversation_summaries where killed = 0 and non_top_level = 0
          order by last_modified_time desc limit 100",
    )?;
    rows.iter()
        .map(|row| {
            let [status, is_active, waits, changed, folders] = &row[..] else { return None };
            Some(Talk {
                state: match (status.as_str(), is_active.as_str(), waits.as_str()) {
                    (_, _, "1") => State::Waiting(Wait::Approval),
                    ("CASCADE_RUN_STATUS_IDLE", "0", _) => State::Idle,
                    _ => State::Busy,
                },
                changed_s: changed.parse().ok()?,
                folders: folders_in(folders),
            })
        })
        .collect()
}

/// `["file:///E:/work/a%20b"]`
fn folders_in(uris: &str) -> Vec<PathBuf> {
    let uris: Vec<String> = serde_json::from_str(uris).unwrap_or_default();
    uris.iter().filter_map(|uri| Some(decode(uri.strip_prefix("file:///")?)?.into())).collect()
}

fn decode(uri: &str) -> Option<String> {
    let mut parts = uri.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        bytes.extend(&part.as_bytes()[2..]);
    }
    Some(String::from_utf8(bytes).ok()?.replace('/', r"\"))
}

/// What the one in this folder is doing that was started then. Its title is only of use when it `is_seen`.
///
/// `folders`: the `history::path_key` of where each of those that are running was started, this one included.
/// When there are several in the same folder, nobody can tell which conversation is whose.
pub fn state(
    talks: Option<&[Talk]>,
    cwd: &Path,
    started_s: i64,
    title: &str,
    is_seen: bool,
    folders: &[String],
) -> State {
    let cwd = path_key(cwd);
    let is_alone = folders.iter().filter(|folder| **folder == cwd).count() < 2;
    let Some(talks) = talks.filter(|_| is_alone) else {
        let is_waiting = is_seen && title.contains("⚑ ") && title.contains(" needs you");
        return if is_waiting { State::Waiting(Wait::Approval) } else { State::Busy };
    };
    let is_here = |folder: &PathBuf| {
        let folder = path_key(folder);
        let is_above = cwd.starts_with(&format!("{}\\", folder.trim_end_matches('\\')));
        // unless there is one up there that it belongs to
        cwd == folder || is_above && !folders.contains(&folder)
    };
    let own = || talks.iter().filter(|talk| talk.changed_s >= started_s && talk.folders.iter().any(is_here));
    let waiting = own().find(|talk| matches!(talk.state, State::Waiting(_)));
    let busy = || own().find(|talk| talk.state == State::Busy);
    waiting.or_else(busy).map_or(State::Idle, |talk| talk.state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_is_read_again_only_when_it_has_changed() {
        let home = tempfile::tempdir().unwrap();
        let mut database = Database::new(home.path());
        assert_eq!(database.talks(), None);
        fs::create_dir_all(database.file.parent().unwrap()).unwrap();
        let owner = create(&database.file);
        assert_eq!(database.talks(), Some(vec![]));
        add(&owner, 1, "IDLE", [0, 0, 0, 0], "E:/a");
        assert_eq!(database.talks().unwrap().len(), 1);
        // nobody looks into it now
        database.talks = Some(vec![]);
        assert_eq!(database.talks(), Some(vec![]));
        add(&owner, 2, "IDLE", [0, 0, 0, 0], "E:/a");
        assert_eq!(database.talks().unwrap().len(), 2);
        // but not for long
        database.talks = Some(vec![]);
        database.read = Instant::now().checked_sub(TRUSTED);
        assert_eq!(database.talks().unwrap().len(), 2);
        // when it cannot be read any more, that is no reason to believe what it said before
        drop(owner);
        fs::remove_file(&database.file).unwrap();
        assert_eq!(database.talks(), None);
    }
    use crate::win::sqlite::tests::Owner;

    const APPROVAL: State = State::Waiting(Wait::Approval);

    /// The columns of version 1.6.4 that matter here.
    fn create(file: &Path) -> Owner {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let owner = Owner::new(file);
        owner.run(
            "create table conversation_summaries (conversation_id text, title text, status text, \
             last_modified_time datetime, workspace_uris text, not_fully_idle numeric, killed numeric, \
             non_top_level numeric, has_waiting_steps numeric)",
        );
        owner
    }

    fn add(owner: &Owner, second: u32, status: &str, rest: [u8; 4], folder: &str) {
        let [active, killed, helper, waits] = rest;
        owner.run(&format!(
            "insert into conversation_summaries values ('id', 'secret', 'CASCADE_RUN_STATUS_{status}', \
             '2026-12-24 10:57:{second:02}.7915093+00:00', '[\"file:///{folder}\"]', {active}, {killed}, {helper}, {waits})"
        ));
    }

    #[test]
    fn a_line_says_what_the_conversation_is_doing_and_where() {
        let home = tempfile::tempdir().unwrap();
        let file = Database::new(home.path()).file;
        assert_eq!(talks(&file), None);
        let owner = create(&file);
        assert_eq!(talks(&file), Some(vec![]));

        add(&owner, 1, "IDLE", [0, 0, 0, 0], "E:/work/%E8%AE%A2%E5%8D%95%20x");
        add(&owner, 2, "RUNNING", [1, 0, 0, 0], "E:/b");
        add(&owner, 3, "RUNNING", [1, 0, 0, 1], "E:/b");
        // something in the background, and a word that is new to us
        add(&owner, 4, "IDLE", [1, 0, 0, 0], "E:/b");
        add(&owner, 5, "DREAMING", [0, 0, 0, 0], "E:/b");
        // ended, and called by a program
        add(&owner, 6, "RUNNING", [1, 1, 0, 1], "E:/b");
        add(&owner, 7, "RUNNING", [1, 0, 1, 1], "E:/b");
        let talks = talks(&file).unwrap();
        let states: Vec<State> = talks.iter().map(|talk| talk.state).collect();
        assert_eq!(states, [State::Busy, State::Busy, APPROVAL, State::Busy, State::Idle]);
        assert_eq!(talks[4].folders, [PathBuf::from(r"E:\work\订单 x")]);
        assert_eq!((talks[4].changed_s, talks[0].changed_s), (1_798_109_821, 1_798_109_825));
    }

    #[test]
    fn a_database_that_has_changed_is_not_guessed_at() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.db");
        let owner = Owner::new(&file);
        owner.run("create table conversation_summaries (status text, workspace_uris text)");
        assert_eq!(talks(&file), None);
    }

    #[test]
    fn folders_that_cannot_be_read_are_left_out() {
        assert_eq!(
            folders_in(r#"["file:///C:/a","file:///D:/b%20c"]"#),
            [r"C:\a", r"D:\b c"].map(PathBuf::from)
        );
        for uris in [
            "",
            "[]",
            r#"["https://a/b"]"#,
            r#"["file:///C:/%"]"#,
            r#"["file:///C:/%zz"]"#,
            r#"["file:///%ff"]"#,
        ] {
            assert!(folders_in(uris).is_empty(), "{uris}");
        }
    }

    fn talk(state: State, changed_s: i64, folder: &str) -> Talk {
        Talk { state, changed_s, folders: vec![folder.into()] }
    }

    #[test]
    fn only_its_own_conversations_count() {
        let own = Path::new(r"e:\Work\a");
        let state = |talks: &[Talk]| state(Some(talks), own, 100, "", true, &[path_key(own)]);
        // nothing has been said yet
        assert_eq!(state(&[]), State::Idle);
        assert_eq!(
            state(&[talk(APPROVAL, 99, r"E:\work\a"), talk(State::Busy, 200, r"E:\work\ab")]),
            State::Idle
        );
        assert_eq!(state(&[talk(State::Busy, 100, r"E:\work\a")]), State::Busy);
        // it was started further down in the project
        assert_eq!(state(&[talk(APPROVAL, 100, r"E:\work")]), APPROVAL);
        assert_eq!(state(&[talk(State::Busy, 100, r"E:\")]), State::Busy);
        // one that waits while the user is reading another
        let both = [talk(State::Idle, 300, r"E:\work\a"), talk(APPROVAL, 200, r"E:\work\a")];
        assert_eq!(state(&both), APPROVAL);
    }

    #[test]
    fn a_conversation_further_up_belongs_to_the_one_there() {
        let folders = [r"E:\work", r"E:\work\a"].map(|folder| path_key(folder.as_ref()));
        let talks = [talk(APPROVAL, 100, r"E:\work"), talk(State::Idle, 100, r"E:\work\a")];
        let state = |cwd: &str| state(Some(&talks), Path::new(cwd), 100, "", true, &folders);
        assert_eq!((state(r"E:\work"), state(r"E:\work\a")), (APPROVAL, State::Idle));
    }

    #[test]
    fn without_the_database_the_title_tells_who_waits() {
        const TITLE: &str = "管理员:⚑ 1 needs you · Antigravity CLI · Add refunds";
        let waiting = [talk(APPROVAL, 100, r"E:\a")];
        let state = |talks, title, is_seen, count| {
            let folders = vec![path_key(r"E:\a".as_ref()); count];
            state(talks, Path::new(r"E:\a"), 0, title, is_seen, &folders)
        };
        assert_eq!(state(None, TITLE, true, 1), APPROVAL);
        assert_eq!(state(None, "Antigravity CLI · Add refunds", true, 1), State::Busy);
        assert_eq!(state(None, TITLE, false, 1), State::Busy);
        assert_eq!(state(Some(&waiting), TITLE, true, 2), APPROVAL);
        assert_eq!(state(Some(&waiting), "Antigravity CLI", true, 2), State::Busy);
    }
}
