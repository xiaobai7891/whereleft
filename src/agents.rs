//! What the sessions of Claude Code are doing, from the records it keeps of those that are running. Its files are
//! never written to.
//!
//! The format is not documented. Whatever cannot be made out counts as working, so that nobody gets notified
//! for nothing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::capture::ProcId;
use crate::history::path_key;

/// What a session needs from the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Approval,
    Answer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Busy,
    Waiting(Wait),
    Idle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub proc: ProcId,
    pub id: String,
    /// Given by the user in Claude Code; mostly empty.
    pub name: String,
    pub cwd: PathBuf,
    pub state: State,
    /// Since when, in ms since 1970; 0 when that is not known.
    pub since_ms: i64,
}

impl Session {
    pub fn is_waiting(&self) -> bool {
        matches!(self.state, State::Waiting(_))
    }

    /// The name of the folder it works in.
    pub fn folder(&self) -> String {
        self.cwd.file_name().unwrap_or(self.cwd.as_os_str()).to_string_lossy().into_owned()
    }

    /// For how long nothing has changed.
    pub fn lasted_ms(&self, now_ms: i64) -> Option<i64> {
        (self.since_ms > 0).then(|| now_ms - self.since_ms)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    pid: u32,
    /// A `FILETIME`, written as text.
    proc_start: String,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    name: String,
    /// `derived` when nobody has chosen the name.
    name_source: Option<String>,
    #[serde(default)]
    cwd: PathBuf,
    kind: String,
    status: String,
    waiting_for: Option<String>,
    status_updated_at: Option<i64>,
    updated_at: Option<i64>,
}

/// `None` for sessions without a terminal of their own and for whatever is not such a record.
pub fn parse(record: &[u8]) -> Option<Session> {
    let record: Record = serde_json::from_slice(record).ok()?;
    if record.kind != "interactive" {
        return None;
    }
    let state = match (record.status.as_str(), record.waiting_for.as_deref()) {
        ("waiting", Some("permission prompt" | "sandbox request" | "worker request")) => {
            State::Waiting(Wait::Approval)
        }
        ("waiting", _) => State::Waiting(Wait::Answer),
        ("idle", _) => State::Idle,
        _ => State::Busy,
    };
    let is_chosen = record.name_source.is_some_and(|source| source != "derived");
    Some(Session {
        proc: ProcId { pid: record.pid, created: record.proc_start.parse().ok()? },
        id: record.session_id,
        name: if is_chosen { record.name } else { String::new() },
        cwd: record.cwd,
        state,
        since_ms: record.status_updated_at.or(record.updated_at).unwrap_or(0),
    })
}

/// The one of these processes that has been waiting longest.
pub fn waiting_in<'a>(sessions: &'a [Session], claudes: &[ProcId]) -> Option<&'a Session> {
    let waiting = sessions.iter().filter(|session| session.is_waiting() && claudes.contains(&session.proc));
    waiting.min_by_key(|session| session.since_ms)
}

/// Takes turns, beginning with the one that has been waiting longest. `last` is where the user went before.
pub fn next_waiting<'a>(
    sessions: impl IntoIterator<Item = &'a Session>,
    last: Option<ProcId>,
) -> Option<&'a Session> {
    let mut waiting: Vec<&Session> = sessions.into_iter().filter(|session| session.is_waiting()).collect();
    waiting.sort_by_key(|session| (session.since_ms, session.proc.created));
    let place = waiting.iter().position(|session| Some(session.proc) == last);
    let next = place.map_or(0, |place| (place + 1) % waiting.len());
    waiting.get(next).copied()
}

/// The `sessions` folder in every `.claud*` folder of `home`, in `config_dir`, and next to `history_files`.
pub fn record_dirs(home: &Path, config_dir: Option<&Path>, history_files: &[PathBuf]) -> Vec<PathBuf> {
    let in_home = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|dir| dir.file_name().to_string_lossy().starts_with(".claud"))
        .map(|dir| dir.path());
    let mut seen = HashSet::new();
    in_home
        .chain(config_dir.map(Path::to_path_buf))
        .chain(history_files.iter().filter_map(|file| file.parent()).map(Path::to_path_buf))
        .map(|dir| dir.join("sessions"))
        .filter(|dir| dir.is_dir() && seen.insert(path_key(dir)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn record(rest: &str) -> String {
        format!(
            r#"{{"pid":40,"sessionId":"a-b","cwd":"E:\\work\\订单系统","startedAt":1,"procStart":"134424869399393806","kind":"interactive",{rest}}}"#
        )
    }

    fn state(rest: &str) -> State {
        parse(record(rest).as_bytes()).unwrap().state
    }

    #[test]
    fn a_record_says_who_waits_for_what_and_since_when() {
        let text = record(
            r#""status":"waiting","waitingFor":"permission prompt","updatedAt":9,"statusUpdatedAt":7"#,
        );
        assert_eq!(
            parse(text.as_bytes()),
            Some(Session {
                proc: ProcId { pid: 40, created: 134424869399393806 },
                id: "a-b".into(),
                name: String::new(),
                cwd: r"E:\work\订单系统".into(),
                state: State::Waiting(Wait::Approval),
                since_ms: 7,
            })
        );
        assert_eq!(state(r#""status":"waiting","waitingFor":"input needed""#), State::Waiting(Wait::Answer));
        assert_eq!(
            state(r#""status":"waiting","waitingFor":"sandbox request""#),
            State::Waiting(Wait::Approval)
        );
        // a reason that is new to us, or none
        assert_eq!(state(r#""status":"waiting","waitingFor":"dialog open""#), State::Waiting(Wait::Answer));
        assert_eq!(state(r#""status":"waiting""#), State::Waiting(Wait::Answer));
    }

    #[test]
    fn what_is_not_known_counts_as_working() {
        assert_eq!(state(r#""status":"idle""#), State::Idle);
        for status in ["busy", "shell", "dreaming", ""] {
            assert_eq!(state(&format!(r#""status":"{status}""#)), State::Busy, "{status}");
        }
        // a reason that is left over from before
        assert_eq!(state(r#""status":"busy","waitingFor":"input needed""#), State::Busy);
    }

    #[test]
    fn only_names_that_somebody_has_chosen_count() {
        let name = |rest: &str| parse(record(&format!(r#""status":"idle"{rest}"#)).as_bytes()).unwrap().name;
        assert_eq!(name(r#","name":"kj-30","nameSource":"derived""#), "");
        assert_eq!(name(r#","name":"支付","nameSource":"user""#), "支付");
        assert_eq!((name(r#","name":"kj-30""#), name("")), (String::new(), String::new()));
    }

    #[test]
    fn the_time_may_be_missing() {
        let since = |rest: &str| parse(record(rest).as_bytes()).unwrap().since_ms;
        assert_eq!(since(r#""status":"idle","updatedAt":9"#), 9);
        assert_eq!(since(r#""status":"idle""#), 0);
        assert_eq!(parse(record(r#""status":"idle""#).as_bytes()).unwrap().folder(), "订单系统");
        assert_eq!(Session { cwd: r"E:\".into(), ..session(1, State::Idle, 0) }.folder(), r"E:\");
        assert_eq!(session(1, State::Idle, 0).lasted_ms(90), None);
        assert_eq!(session(1, State::Idle, 20).lasted_ms(90), Some(70));
    }

    #[test]
    fn other_records_and_halves_are_left_out() {
        let whole = record(r#""status":"idle""#);
        assert_eq!(parse(whole.replace("interactive", "background").as_bytes()), None);
        assert_eq!(parse(whole.replace("134424869399393806", "soon").as_bytes()), None);
        assert_eq!(parse(whole.replace("status", "mood").as_bytes()), None);
        assert_eq!(parse(&whole.as_bytes()[..whole.len() - 9]), None);
        assert_eq!(parse(b""), None);
    }

    fn session(pid: u32, state: State, since_ms: i64) -> Session {
        let proc = ProcId { pid, created: u64::from(pid) };
        Session { proc, id: String::new(), name: String::new(), cwd: PathBuf::new(), state, since_ms }
    }

    const APPROVAL: State = State::Waiting(Wait::Approval);
    const ANSWER: State = State::Waiting(Wait::Answer);

    #[test]
    fn a_terminal_shows_who_has_been_waiting_longest_in_it() {
        let sessions = [
            session(1, APPROVAL, 50),
            session(2, ANSWER, 30),
            session(3, State::Idle, 10),
            session(4, ANSWER, 20),
        ];
        let ids = |pids: &[u32]| {
            pids.iter().map(|&pid| ProcId { pid, created: u64::from(pid) }).collect::<Vec<_>>()
        };
        let found = |pids: &[u32]| waiting_in(&sessions, &ids(pids)).map(|session| session.proc.pid);
        assert_eq!(found(&[1, 2, 3]), Some(2));
        assert_eq!((found(&[3]), found(&[]), found(&[9])), (None, None, None));
        // the number of a process that has ended
        assert_eq!(waiting_in(&sessions, &[ProcId { pid: 1, created: 9 }]), None);
    }

    #[test]
    fn those_that_wait_take_turns() {
        let mut sessions = vec![
            session(1, APPROVAL, 50),
            session(2, ANSWER, 30),
            session(3, State::Busy, 10),
            session(4, ANSWER, 40),
        ];
        let next = |sessions: &[Session], last: Option<u32>| {
            let last = last.map(|pid| ProcId { pid, created: u64::from(pid) });
            next_waiting(sessions, last).map(|session| session.proc.pid)
        };
        assert_eq!(next(&sessions, None), Some(2));
        assert_eq!(next(&sessions, Some(2)), Some(4));
        assert_eq!(next(&sessions, Some(4)), Some(1));
        assert_eq!(next(&sessions, Some(1)), Some(2));
        // the last one has got its answer
        sessions[3].state = State::Busy;
        assert_eq!(next(&sessions, Some(4)), Some(2));
        // the only one
        assert_eq!(next(&sessions[..2], Some(2)), Some(1));
        assert_eq!(next(&sessions[1..3], Some(2)), Some(2));
        assert_eq!(next(&sessions[2..3], Some(2)), None);
    }

    #[test]
    fn records_are_looked_for_wherever_claude_code_keeps_its_files() {
        let home = tempfile::tempdir().unwrap();
        for dir in [".claude/sessions", ".claudr/sessions", ".claude-new", ".codex/sessions"] {
            fs::create_dir_all(home.path().join(dir)).unwrap();
        }
        let elsewhere = tempfile::tempdir().unwrap();
        fs::create_dir(elsewhere.path().join("sessions")).unwrap();

        let same = home.path().join(".claude");
        let mut found = record_dirs(home.path(), Some(&same), &[elsewhere.path().join("history.jsonl")]);
        found.sort();
        let mut expected =
            [home.path().join(".claude"), home.path().join(".claudr"), elsewhere.path().into()]
                .map(|dir| dir.join("sessions"));
        expected.sort();
        assert_eq!(found, expected);
        assert!(record_dirs(Path::new(r"Q:\nope"), None, &[]).is_empty());
    }
}
