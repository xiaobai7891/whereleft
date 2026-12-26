//! Browsers that an agent has started to work with web pages. Those the user has opened are none of our business.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;

use crate::agents::{Agent, Session, agent_in};
use crate::capture::{ProcId, ProcInfo, ancestors, stem};
use crate::overview::WindowInfo;
use crate::win::process::{is_running, list_processes, look_at, variables};
use crate::win::veil::is_covered;
use crate::win::window::is_on_screen;

const NAMES: [&str; 3] = ["chrome", "msedge", "chromium"];
/// Browsers and everything made from them.
pub const CLASS: &str = "Chrome_WidgetWin_";
/// Set by the agents for whatever they start.
const SESSION_IDS: [(&str, Agent); 3] = [
    ("CLAUDE_CODE_SESSION_ID", Agent::Claude),
    ("CODEX_THREAD_ID", Agent::Codex),
    ("ANTIGRAVITY_CONVERSATION_ID", Agent::Agy),
];

/// Who has started a browser.
#[derive(Clone, Debug, PartialEq)]
pub struct Origin {
    pub agent: Agent,
    /// The `Session::id` in the case of Claude Code. Empty when it is not known.
    pub session: String,
    /// The agent the user can talk to, if it could still be made out.
    pub proc: Option<ProcId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Desktop,
    /// Outside of all monitors, which is what scripts do to keep it out of the way. Windows has no picture of it
    /// that is up to date.
    OffScreen,
    /// By `hiding`.
    Hidden,
}

/// A window of such a browser.
#[derive(Clone, Debug, PartialEq)]
pub struct Web {
    pub id: isize,
    pub proc: ProcId,
    /// Of the page on display.
    pub title: String,
    pub place: Place,
    pub origin: Origin,
}

impl Web {
    /// Its session, unless that has ended or goes by another ID now.
    pub fn session_in<'a>(&self, sessions: &'a [Session]) -> Option<&'a Session> {
        let Origin { agent, session: id, proc } = &self.origin;
        let is_same = |session: &&Session| session.agent == *agent && !id.is_empty() && session.id == *id;
        let is_there = |session: &&Session| Some(session.proc) == *proc;
        sessions.iter().find(is_same).or_else(|| sessions.iter().find(is_there))
    }
}

type Origins = HashMap<ProcId, Option<Origin>>;

/// Nothing about this changes while a process is running. `None` for all other browsers.
fn known() -> MutexGuard<'static, Option<Origins>> {
    static KNOWN: Mutex<Option<Origins>> = Mutex::new(None);
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether an agent works with this browser. As a rule that does not take long.
pub fn is_from_agent(id: ProcId) -> bool {
    let remember = move || {
        let origin = origin_of(id, &list_processes(&[]).unwrap_or_default());
        let is_found = origin.is_some();
        known().get_or_insert_default().insert(id, origin);
        is_found
    };
    if origin_of(id, &[]).is_some() {
        // which agent that is can only be found out as long as everybody in between is running
        thread::spawn(remember);
        return true;
    }
    automated(id).is_some() && remember()
}

/// Always in the same order.
pub fn webs(windows: &[WindowInfo], procs: &[ProcInfo]) -> Vec<Web> {
    let mut known = known();
    let known = known.get_or_insert_default();
    known.retain(|id, _| is_running(*id));
    let mut webs: Vec<Web> = windows
        .iter()
        .filter(|window| window.class.starts_with(CLASS))
        .filter_map(|window| {
            let process = procs.iter().find(|process| process.id.pid == window.pid)?;
            let origin = known.entry(process.id).or_insert_with(|| origin_of(process.id, procs)).clone()?;
            let title = page_in(&window.title).to_string();
            let place = match is_on_screen(window.id) {
                _ if is_covered(window.id) => Place::Hidden,
                true => Place::Desktop,
                false => Place::OffScreen,
            };
            Some(Web { id: window.id, proc: process.id, title, place, origin })
        })
        .collect();
    webs.sort_by_key(|web| (web.proc.created, web.id));
    webs
}

fn origin_of(id: ProcId, procs: &[ProcInfo]) -> Option<Origin> {
    origin(&automated(id)?, variables(id.pid, &SESSION_IDS.map(|(name, _)| name)), procs)
}

fn automated(id: ProcId) -> Option<ProcInfo> {
    look_at(id.pid).filter(|process| process.id == id && is_automated(process))
}

/// Controlled by a program. Agents also show pages to the user, in the browser the user has set up in Windows.
fn is_automated(process: &ProcInfo) -> bool {
    let has = |sign: &str| process.args.iter().flatten().any(|arg| arg.starts_with(sign));
    NAMES.contains(&stem(&process.exe).as_str())
        && (has("--remote-debugging-") || has("--enable-automation"))
        // nobody can see it anyway
        && !has("--headless")
}

/// `ids` belong to `SESSION_IDS`.
fn origin(process: &ProcInfo, ids: Vec<Option<String>>, procs: &[ProcInfo]) -> Option<Origin> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.id.pid, p)).collect();
    let above = ancestors(process, &by_pid).find_map(|parent| Some((agent_in(parent)?, parent.id)));
    let proc = above.map(|(_, id)| id);
    let named = SESSION_IDS.into_iter().zip(ids).find_map(|((_, agent), id)| Some((agent, id?)));
    match (named, above) {
        (Some((agent, session)), _) => Some(Origin { agent, session, proc }),
        // servers of tools are not told
        (None, Some((agent, _))) => Some(Origin { agent, session: String::new(), proc }),
        (None, None) => None,
    }
}

/// The title of a window without the name of the browser.
fn page_in(title: &str) -> &str {
    match title.rsplit_once(" - ") {
        Some((page, name)) if ["Chrome", "Chromium", "Edge"].iter().any(|other| name.contains(other)) => page,
        _ => title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::State;

    fn process(pid: u32, parent: u32, exe: &str, args: &[&str]) -> ProcInfo {
        let args = std::iter::once(exe).chain(args.iter().copied()).map(String::from).collect();
        let id = ProcId { pid, created: pid.into() };
        ProcInfo { id, parent, exe: exe.into(), args: Some(args), cwd: None, seen: None }
    }

    #[test]
    fn only_browsers_under_control_of_a_program_count() {
        for (exe, arg, expected) in [
            (r"C:\a\chrome.exe", "--remote-debugging-port=0", true),
            (r"C:\a\chrome.exe", "--remote-debugging-pipe", true),
            (r"C:\a\msedge.exe", "--enable-automation", true),
            // a page the agent wants to show to the user
            (r"C:\a\chrome.exe", "file:///C:/plan.html", false),
            (r"C:\a\code.exe", "--remote-debugging-port=0", false),
        ] {
            assert_eq!(is_automated(&process(1, 0, exe, &[arg])), expected, "{exe} {arg}");
        }
        assert!(!is_automated(&process(1, 0, "chrome.exe", &["--headless=new", "--enable-automation"])));
    }

    #[test]
    fn the_session_is_known_by_its_id_or_from_its_process() {
        let procs = [
            process(5, 1, r"C:\bin\claude.exe", &[]),
            process(6, 5, "node.exe", &["server.js"]),
            process(7, 6, "chrome.exe", &["--remote-debugging-pipe"]),
            process(8, 99, "chrome.exe", &["--remote-debugging-pipe"]),
        ];
        let claude = Some(procs[0].id);
        let ids = |claude: Option<&str>, codex: Option<&str>| {
            vec![claude.map(String::from), codex.map(String::from), None]
        };
        let origin = |i: usize, ids| origin(&procs[i], ids, &procs);
        let from = |agent, session: &str, proc| Some(Origin { agent, session: session.into(), proc });
        assert_eq!(origin(2, ids(Some("a"), None)), from(Agent::Claude, "a", claude));
        assert_eq!(origin(2, ids(None, None)), from(Agent::Claude, "", claude));
        // whoever has started it is gone
        assert_eq!(origin(3, ids(None, Some("b"))), from(Agent::Codex, "b", None));
        // the user's own
        assert_eq!(origin(3, ids(None, None)), None);
    }

    #[test]
    fn a_window_leads_to_the_session_that_is_still_running() {
        let session = |pid, id: &str| Session {
            agent: Agent::Claude,
            proc: ProcId { pid, created: 1 },
            id: id.into(),
            name: String::new(),
            cwd: "".into(),
            state: State::Busy,
            since_ms: 0,
        };
        let sessions = [session(1, "a"), session(2, "b"), session(3, "")];
        let find = |id: &str, pid: Option<u32>| {
            let proc = pid.map(|pid| ProcId { pid, created: 1 });
            let origin = Origin { agent: Agent::Claude, session: id.into(), proc };
            let proc = ProcId { pid: 9, created: 9 };
            let web = Web { id: 1, proc, title: String::new(), place: Place::Desktop, origin };
            web.session_in(&sessions).map(|session| session.proc.pid)
        };
        assert_eq!(find("b", None), Some(2));
        assert_eq!(find("b", Some(1)), Some(2));
        // it has begun a new conversation since
        assert_eq!(find("old", Some(1)), Some(1));
        assert_eq!((find("old", None), find("", None)), (None, None));
    }

    #[test]
    fn a_title_is_that_of_the_page() {
        for (title, expected) in [
            ("Orders - Test - Google Chrome", "Orders - Test"),
            ("订单 - Google Chrome for Testing", "订单"),
            ("Orders - Work - Microsoft\u{200b} Edge", "Orders - Work"),
            ("Orders - Test", "Orders - Test"),
            ("", ""),
        ] {
            assert_eq!(page_in(title), expected);
        }
    }

    #[test]
    fn a_browser_is_recognized_by_what_it_was_started_with() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        // something harmless by the name of a browser
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("chrome.exe");
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &exe).unwrap();
        let start = |arg: &str, id: Option<&str>| {
            let mut command = Command::new(&exe);
            for (name, _) in SESSION_IDS {
                command.env_remove(name);
            }
            command.args(["/d", "/k", "rem"]).raw_arg(arg).stdin(Stdio::piped()).stdout(Stdio::null());
            command.envs(id.map(|id| ("CODEX_THREAD_ID", id))).spawn().unwrap()
        };
        let mut children = [
            start("--enable-automation", Some("支付")),
            start("--enable-automation", None),
            start("", Some("a")),
        ];
        // as if nobody above them was known
        let origins = children.each_ref().map(|child| origin_of(look_at(child.id()).unwrap().id, &[]));
        let is_from_agent = |i: usize| is_from_agent(look_at(children[i].id()).unwrap().id);
        assert!(is_from_agent(0) && !is_from_agent(2));
        for child in &mut children {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        let expected = Origin { agent: Agent::Codex, session: "支付".into(), proc: None };
        assert_eq!(origins, [Some(expected), None, None]);
    }
}
