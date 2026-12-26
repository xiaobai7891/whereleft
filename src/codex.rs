//! What Codex is doing, from the title that it gives to its terminal: a sign that turns while it is working, and
//! "Action Required" while it waits for the user.

use std::ffi::OsStr;
use std::path::Path;

use crate::agents::{State, Wait};

/// The sign in front of it blinks.
const WAITING: [&str; 2] = ["[ ! ] Action Required", "[ . ] Action Required"];

/// Put in front by Windows Terminal when it runs as administrator.
const ELEVATED: [&str; 2] = ["管理员:", "Administrator:"];

/// `None` when this is the title of something else, as long as there are other tabs it could belong to. `cwd` is
/// the folder Codex is working in.
pub fn state(title: &str, cwd: &Path, one_tab: bool) -> Option<State> {
    let is_turning = |c: char| ('\u{2800}'..='\u{28ff}').contains(&c);
    // it ends with the name of the project, which may be a folder further up
    let end = title.rsplit(" | ").next().unwrap_or_default();
    let project = end.rsplit(is_turning).next().unwrap_or_default().trim_start();
    let project = ELEVATED.iter().find_map(|sign| project.strip_prefix(sign)).unwrap_or(project).trim_start();
    // a drive has no name
    let is_project = |part: &OsStr| part.to_string_lossy() == project;
    if !one_tab && !is_project(cwd.as_os_str()) && !cwd.iter().any(is_project) {
        return None;
    }
    Some(if WAITING.iter().any(|sign| title.contains(sign)) {
        State::Waiting(Wait::Approval)
    } else if title.contains(is_turning) {
        State::Busy
    } else {
        State::Idle
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPROVAL: Option<State> = Some(State::Waiting(Wait::Approval));
    const BUSY: Option<State> = Some(State::Busy);
    const IDLE: Option<State> = Some(State::Idle);

    fn state_of(title: &str, one_tab: bool) -> Option<State> {
        state(title, Path::new(r"E:\work\orders\server"), one_tab)
    }

    #[test]
    fn the_title_says_what_it_is_doing() {
        for one_tab in [true, false] {
            let state = |title| state_of(title, one_tab);
            assert_eq!(state("[ ! ] Action Required | server"), APPROVAL);
            assert_eq!(state("[ . ] Action Required | Add refunds | server"), APPROVAL);
            assert_eq!(state("⠼ server"), BUSY);
            assert_eq!(state("⠧ Add refunds | server"), BUSY);
            assert_eq!(state("server"), IDLE);
            assert_eq!(state("Add refunds | server"), IDLE);
            // the project begins further up
            assert_eq!(state("⠼ orders"), BUSY);
            assert_eq!(state("管理员: ⠼ server"), BUSY);
            assert_eq!(state("管理员: server"), IDLE);
            assert_eq!(state("Administrator: server"), IDLE);
            assert_eq!(state("管理员: [ ! ] Action Required | server"), APPROVAL);
            // working on something with these words in it
            assert_eq!(state("⠼ Explain Action Required | server"), BUSY);
        }
    }

    #[test]
    fn the_title_of_another_tab_says_nothing() {
        for title in ["✳ Add refunds", "◐ server", "pwsh", "", "⠼ website", "[ ! ] Action Required | website"]
        {
            assert_eq!(state_of(title, false), None, "{title}");
        }
        for (title, expected) in [(r"⠼ W:\", BUSY), ("⠼ W:", BUSY), ("⠼ src", None)] {
            assert_eq!(state(title, Path::new(r"W:\"), false), expected, "{title}");
        }
        // with a single tab there is no doubt, even when the user has chosen another title
        assert_eq!(state_of("gpt-6 high", true), IDLE);
        assert_eq!(state_of("⠼ gpt-6 high", true), BUSY);
        assert_eq!(state_of("", true), IDLE);
    }
}
