//! The names that the user gives to sessions, to tell several in one folder apart.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::agents::Session;

const LONGEST: usize = 40;
/// Sessions can be taken up again long after they were closed, but not forever.
const KEPT_MS: i64 = 90 * 24 * 3_600_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
    /// When it was given, in ms since 1970.
    pub at_ms: i64,
}

/// By `Session::id`.
pub type Names = HashMap<String, Named>;

/// The name given here, or else in Claude Code; empty when there is none.
pub fn name_of<'a>(names: &'a Names, session: &'a Session) -> &'a str {
    names.get(&session.id).map_or(session.name.as_str(), |named| &named.name)
}

/// Gives all of these sessions the same name, or takes it away when `name` is empty.
pub fn give(names: &mut Names, ids: &[String], name: &str, running: &[Session], now_ms: i64) {
    let is_running = |id: &String| running.iter().any(|session| session.id == *id);
    names.retain(|id, named| is_running(id) || now_ms - named.at_ms < KEPT_MS);
    let name: String = name.trim().chars().take(LONGEST).collect();
    for id in ids.iter().filter(|id| !id.is_empty()) {
        if name.is_empty() {
            names.remove(id);
        } else {
            names.insert(id.clone(), Named { name: name.clone(), at_ms: now_ms });
        }
    }
}

/// `/clear` begins a new session in the same process, and it is still the same work to the user. Returns whether
/// any name has moved on.
pub fn follow(names: &mut Names, before: &[Session], now: &[Session]) -> bool {
    let mut moved = false;
    for session in now.iter().filter(|session| !session.id.is_empty()) {
        let old = before.iter().find(|old| old.proc == session.proc && old.id != session.id);
        if let Some(named) = old.and_then(|old| names.get(&old.id).cloned())
            && !names.contains_key(&session.id)
        {
            names.insert(session.id.clone(), named);
            moved = true;
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{Agent, State};
    use crate::capture::ProcId;

    fn session(pid: u32, id: &str) -> Session {
        let proc = ProcId { pid, created: 1 };
        Session {
            agent: Agent::Claude,
            proc,
            id: id.into(),
            name: String::new(),
            cwd: r"E:\a".into(),
            state: State::Idle,
            since_ms: 0,
        }
    }

    #[test]
    fn a_name_belongs_to_a_session_and_not_to_its_folder() {
        let (a, b) = (session(1, "a"), session(2, "b"));
        let mut names = Names::new();
        give(&mut names, &["a".into()], "  支付模块 ", &[], 5);
        assert_eq!((name_of(&names, &a), name_of(&names, &b)), ("支付模块", ""));
        // one that was given with `claude --name`
        let b = Session { name: "memory".into(), ..b };
        assert_eq!(name_of(&names, &b), "memory");
        give(&mut names, &["a".into(), "b".into()], "both", &[], 5);
        assert_eq!((name_of(&names, &a), name_of(&names, &b)), ("both", "both"));
        give(&mut names, &["a".into(), "b".into()], " ", &[], 5);
        assert_eq!((name_of(&names, &a), name_of(&names, &b)), ("", "memory"));
        assert!(names.is_empty());
        // a record without an ID
        give(&mut names, &[String::new()], "x", &[], 5);
        assert!(names.is_empty());
        give(&mut names, &["a".into()], &"长".repeat(99), &[], 5);
        assert_eq!(name_of(&names, &a).chars().count(), LONGEST);
    }

    #[test]
    fn a_name_survives_clearing_the_conversation() {
        let mut names = Names::new();
        give(&mut names, &["a".into()], "pay", &[], 5);
        let before = [session(1, "a"), session(2, "b")];
        assert!(!follow(&mut names, &before, &before));
        let now = [session(1, "a2"), session(2, "b2")];
        assert!(follow(&mut names, &before, &now));
        assert_eq!((name_of(&names, &now[0]), name_of(&names, &now[1])), ("pay", ""));
        assert!(!follow(&mut names, &now, &now));
        // somebody else with the same number is no successor
        let mut stranger = session(1, "c");
        stranger.proc.created = 9;
        assert!(!follow(&mut names, &now, &[stranger]));
        // going back to a session that has a name of its own
        give(&mut names, &["d".into()], "other", &[], 5);
        assert!(!follow(&mut names, &now, &[session(1, "d")]));
        assert_eq!(names["d"].name, "other");
    }

    #[test]
    fn names_of_sessions_that_are_long_gone_are_forgotten() {
        let mut names = Names::new();
        give(&mut names, &["old".into(), "running".into()], "x", &[], 0);
        give(&mut names, &["new".into()], "y", &[session(1, "running")], KEPT_MS);
        let mut left: Vec<_> = names.keys().map(String::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["new", "running"]);
    }
}
