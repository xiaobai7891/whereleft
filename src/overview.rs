//! Which terminal windows are open, and which folders they are in.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::agents::{Agent, Session, agent_in};
use crate::capture::{ProcId, ProcInfo, TERMINALS, ancestors, shows_isolated, stem};
use crate::history::path_key;
use crate::text;

/// A window on the desktop.
#[derive(Clone, Debug, Default)]
pub struct WindowInfo {
    /// An `HWND`, which is not `Send`.
    pub id: isize,
    pub class: String,
    pub pid: u32,
    pub owner: isize,
    pub title: String,
}

/// A terminal window.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: isize,
    /// One per tab, the oldest first.
    pub dirs: Vec<PathBuf>,
    /// Those of them with an isolated terminal.
    pub isolated: Vec<PathBuf>,
    pub title: String,
    /// Claude Code and the like running in it, the oldest first. They put what they are working on into the title.
    pub agents: Vec<ProcId>,
    /// Which of them there are, without repetitions.
    pub kinds: Vec<Agent>,
    /// There are no other tabs that could be the one on display.
    pub one_tab: bool,
    /// Not so when it has only just been opened.
    pub has_tabs: bool,
    /// Works inside another window.
    pub embeddable: bool,
    /// The git branch of the first folder.
    pub branch: Option<String>,
}

/// The terminals that are open in a folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Open {
    /// Those in which a session waits for the user come first.
    pub windows: Vec<isize>,
    /// Sessions that wait.
    pub waiting: usize,
}

/// By `history::path_key`.
pub fn open_folders(tiles: &[Tile], sessions: &[Session]) -> HashMap<String, Open> {
    let mut folders: HashMap<String, Open> = HashMap::new();
    for tile in tiles {
        let here = |key: &str| {
            let waits = |session: &&Session| {
                session.is_waiting() && tile.agents.contains(&session.proc) && path_key(&session.cwd) == key
            };
            sessions.iter().filter(waits).count()
        };
        for dir in &tile.dirs {
            let key = path_key(dir);
            let waiting = here(&key);
            let open = folders.entry(key).or_default();
            open.waiting += waiting;
            open.windows.insert(if waiting > 0 { 0 } else { open.windows.len() }, tile.id);
        }
    }
    folders
}

/// Every tab of Windows Terminal has an invisible window like this. It belongs to the terminal's window and
/// names the program in the tab.
pub const TAB_CLASS: &str = "PseudoConsoleWindow";
const CONSOLE_CLASS: &str = "ConsoleWindowClass";
/// What the classes of all windows of Windows Terminal begin with.
pub const WINDOWS_TERMINAL: &str = "CASCADIA";

pub fn tiles(windows: &[WindowInfo], procs: &[ProcInfo]) -> Vec<Tile> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.id.pid, p)).collect();
    let is_terminal = |window: &&WindowInfo| {
        window.class == CONSOLE_CLASS
            || window.class != TAB_CLASS
                && by_pid.get(&window.pid).is_some_and(|p| TERMINALS.contains(&stem(&p.exe).as_str()))
    };
    let tile = |window: &WindowInfo| {
        let mut shells: Vec<&ProcInfo> = windows
            .iter()
            .filter(|tab| tab.class == TAB_CLASS && tab.owner == window.id)
            .filter_map(|tab| by_pid.get(&tab.pid).copied())
            .collect();
        shells.sort_by_key(|shell| shell.id.created);
        let is_windows_terminal = window.class.starts_with(WINDOWS_TERMINAL);
        let is_only_window = windows.iter().filter(|other| other.pid == window.pid).count() == 1;
        if shells.is_empty() && !is_windows_terminal && is_only_window {
            shells.extend(by_pid.get(&window.pid));
        }
        let agent_here = |p: &ProcInfo| {
            let agent = agent_in(p)?;
            let is_here = |parent: &ProcInfo| shells.iter().any(|shell| shell.id == parent.id);
            // the others are also called by an agent, for work of its own
            let is_helper = || ancestors(p, &by_pid).any(|parent| agent_in(parent).is_some());
            (ancestors(p, &by_pid).any(is_here) && (agent == Agent::Claude || !is_helper()))
                .then_some((p.id, agent))
        };
        let mut agents: Vec<(ProcId, Agent)> = procs.iter().filter_map(agent_here).collect();
        agents.sort_by_key(|(id, _)| id.created);
        let mut kinds = vec![];
        for (_, agent) in &agents {
            if !kinds.contains(agent) {
                kinds.push(*agent);
            }
        }
        let one_tab = window.class == CONSOLE_CLASS || is_windows_terminal && shells.len() == 1;
        let has_tabs = !shells.is_empty();
        let (mut dirs, mut isolated): (Vec<PathBuf>, Vec<PathBuf>) = Default::default();
        for shell in shells {
            let Some(dir) = folder_of(shell, procs, &by_pid) else { continue };
            let add = |list: &mut Vec<PathBuf>| {
                if !list.iter().any(|known| path_key(known) == path_key(&dir)) {
                    list.push(dir.clone());
                }
            };
            add(&mut dirs);
            if shows_isolated(shell) {
                add(&mut isolated);
            }
        }
        Tile {
            id: window.id,
            dirs,
            isolated,
            title: text::without_isolated_mark(&window.title).into(),
            agents: agents.into_iter().map(|(id, _)| id).collect(),
            kinds,
            one_tab,
            has_tabs,
            embeddable: is_windows_terminal,
            branch: None,
        }
    };
    windows.iter().filter(is_terminal).map(tile).collect()
}

/// Where an agent works that keeps no records of its own like those of Claude Code.
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub proc: ProcId,
    pub agent: Agent,
    pub cwd: PathBuf,
    /// The folder as it sees it, if it is in an isolated terminal.
    pub seen: Option<PathBuf>,
    pub window: isize,
    /// The title of the window cannot be that of another tab.
    pub one_tab: bool,
}

pub fn seats(windows: &[WindowInfo], procs: &[ProcInfo]) -> Vec<Seat> {
    let seat = |tile: &Tile, proc: ProcId| {
        let process = procs.iter().find(|process| process.id == proc)?;
        let agent = agent_in(process).filter(|agent| *agent != Agent::Claude)?;
        let cwd = process.cwd.clone().or_else(|| tile.dirs.first().cloned()).unwrap_or_default();
        Some(Seat { proc, agent, cwd, seen: process.seen.clone(), window: tile.id, one_tab: tile.one_tab })
    };
    let tiles = tiles(windows, procs);
    tiles.iter().flat_map(|tile| tile.agents.iter().filter_map(|proc| seat(tile, *proc))).collect()
}

/// Whether the user was working in our own window when `new` opened on top of it. `in_sight` are the windows that
/// can be seen, the uppermost first, and `others` those that have opened together with it.
pub fn has_opened_here(new: isize, others: &[isize], own: isize, in_sight: &[isize]) -> bool {
    let mut windows = in_sight.iter().filter(|id| **id == new || !others.contains(id));
    windows.next() == Some(&new) && windows.next() == Some(&own)
}

/// The window of the program that a process was started from, like that of an editor. `windows` are the open
/// ones with their processes, the uppermost first.
pub fn program_window(process: ProcId, windows: &[(isize, u32)], procs: &[ProcInfo]) -> Option<isize> {
    let by_pid: HashMap<u32, &ProcInfo> = procs.iter().map(|p| (p.id.pid, p)).collect();
    let process = by_pid.get(&process.pid).filter(|found| found.id == process)?;
    let window_of = |parent: &ProcInfo| windows.iter().find(|(_, pid)| *pid == parent.id.pid);
    ancestors(process, &by_pid).find_map(window_of).map(|(id, _)| *id)
}

/// The folder of the agent if one is running in this shell, otherwise that of the shell. A terminal with a
/// single shell knows none itself, but the shell in it does.
fn folder_of(shell: &ProcInfo, procs: &[ProcInfo], by_pid: &HashMap<u32, &ProcInfo>) -> Option<PathBuf> {
    let mut inside: Vec<&ProcInfo> = procs
        .iter()
        .filter(|p| p.cwd.is_some() && ancestors(p, by_pid).any(|parent| parent.id == shell.id))
        .collect();
    // the outermost comes first
    inside.sort_by_key(|p| ancestors(p, by_pid).count());
    let agent = inside.iter().copied().find(|p| agent_in(p).is_some());
    let found = agent.or(Some(shell).filter(|p| p.cwd.is_some())).or(inside.first().copied())?;
    // without a trailing backslash
    found.cwd.as_ref().map(|dir| dir.components().collect())
}

/// Where `count` windows go so that they fill the area and none is much too narrow or too flat.
/// Left, top, width and height; the last row may have fewer, wider ones.
/// `narrowest`: programs refuse to make their windows smaller than that.
pub fn grid(count: usize, area: [i32; 4], narrowest: i32) -> Vec<[i32; 4]> {
    let [left, top, width, height] = area;
    // a terminal is best at about 4 : 3
    let size = |columns: usize| {
        let rows = count.div_ceil(columns);
        let (width, height) = (width / columns as i32, height / rows as i32);
        (columns == 1 || width >= narrowest, (width * 3).min(height * 4))
    };
    let Some(columns) = (1..=count).max_by_key(|columns| (size(*columns), std::cmp::Reverse(*columns)))
    else {
        return vec![];
    };
    let rows = count.div_ceil(columns);
    let edge = |i: usize, parts: usize, length: i32| length * i as i32 / parts as i32;
    (0..count)
        .map(|i| {
            let (row, column) = (i / columns, i % columns);
            let in_row = columns.min(count - row * columns);
            let (x, right) = (edge(column, in_row, width), edge(column + 1, in_row, width));
            let (y, bottom) = (edge(row, rows, height), edge(row + 1, rows, height));
            [left + x, top + y, right - x, bottom - y]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::ProcId;

    fn process(pid: u32, parent: u32, exe: &str, cwd: Option<&str>) -> ProcInfo {
        ProcInfo {
            id: ProcId { pid, created: u64::from(pid) },
            parent,
            exe: format!(r"C:\bin\{exe}.exe").into(),
            args: None,
            cwd: cwd.map(PathBuf::from),
            seen: None,
        }
    }

    fn window(id: isize, class: &str, pid: u32, owner: isize) -> WindowInfo {
        WindowInfo { id, class: class.into(), pid, owner, title: format!("title {id}") }
    }

    fn dirs(tile: &Tile) -> Vec<&str> {
        tile.dirs.iter().map(|dir| dir.to_str().unwrap()).collect()
    }

    #[test]
    fn tabs_belong_to_the_window_they_are_in() {
        let procs = [
            process(10, 1, "WindowsTerminal", None),
            process(30, 10, "pwsh", Some(r"E:\b\")),
            process(20, 10, "pwsh", Some(r"C:\Users\me")),
            process(21, 20, "claude", Some(r"E:\a")),
            // started by Claude Code, in a folder of no interest
            process(22, 21, "bash", Some(r"E:\a\deeper")),
            process(23, 22, "claude", Some(r"E:\other")),
            process(40, 10, "cmd", Some(r"E:\c")),
        ];
        let windows = [
            window(1, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(5, TAB_CLASS, 30, 1),
            window(6, TAB_CLASS, 20, 1),
            window(2, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(7, TAB_CLASS, 40, 2),
        ];
        let tiles = tiles(&windows, &procs);
        assert_eq!(tiles.iter().map(|tile| tile.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(dirs(&tiles[0]), [r"E:\a", r"E:\b"]);
        assert_eq!((dirs(&tiles[1]), tiles[1].title.as_str()), (vec![r"E:\c"], "title 2"));
        let pids = |tile: &Tile| tile.agents.iter().map(|id| id.pid).collect::<Vec<_>>();
        assert_eq!((pids(&tiles[0]), pids(&tiles[1])), (vec![21, 23], vec![]));
        assert!(tiles.iter().all(|tile| tile.embeddable));
        assert_eq!((tiles[0].one_tab, tiles[1].one_tab), (false, true));
        assert!(tiles[0].has_tabs && tiles[1].has_tabs);
        // the first one has only just been opened
        let early = super::tiles(&windows[..1], &procs);
        assert!(!early[0].has_tabs && !early[0].one_tab);
    }

    #[test]
    fn isolated_terminals_are_told_from_the_others() {
        let mut shell = process(20, 10, "cmd", Some(r"E:\a"));
        shell.args = Some(vec!["cmd".into(), "w.exe --isolated-terminal whereleft-1f powershell".into()]);
        let inside = ProcInfo { seen: Some(r"W:\src".into()), ..process(23, 22, "codex", Some(r"E:\a")) };
        let procs = [
            process(10, 1, "WindowsTerminal", None),
            shell,
            process(21, 20, "whereleft", Some(r"E:\a")),
            process(22, 21, "powershell", Some(r"E:\a")),
            inside,
            process(30, 10, "pwsh", Some(r"E:\b")),
        ];
        let mut windows = [
            window(1, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(5, TAB_CLASS, 20, 1),
            window(6, TAB_CLASS, 30, 1),
        ];
        windows[0].title = "⠼ a（隔离）".into();
        let tile = &tiles(&windows, &procs)[0];
        assert_eq!((dirs(tile), &tile.isolated), (vec![r"E:\a", r"E:\b"], &vec![r"E:\a".into()]));
        assert_eq!(tile.title, "⠼ a");
        let seats = seats(&windows, &procs);
        assert_eq!(
            (seats[0].cwd.as_path(), seats[0].seen.as_deref()),
            (r"E:\a".as_ref(), Some(r"W:\src".as_ref()))
        );
    }

    #[test]
    fn a_folder_knows_its_windows_and_who_waits_in_them() {
        use crate::agents::{State, Wait};
        let id = |pid: u32| ProcId { pid, created: u64::from(pid) };
        let tile = |id, dirs: &[&str], agents: Vec<ProcId>| Tile {
            id,
            dirs: dirs.iter().map(PathBuf::from).collect(),
            isolated: vec![],
            title: String::new(),
            agents,
            kinds: vec![Agent::Claude],
            one_tab: true,
            has_tabs: true,
            embeddable: true,
            branch: None,
        };
        let session = |pid, cwd: &str, state| Session {
            agent: Agent::Claude,
            proc: id(pid),
            id: String::new(),
            name: String::new(),
            cwd: cwd.into(),
            state,
            since_ms: 0,
        };
        let waiting = State::Waiting(Wait::Approval);
        let tiles = [
            tile(1, &[r"E:\a"], vec![]),
            tile(2, &[r"e:\A", r"E:\b"], vec![id(20), id(21)]),
            tile(3, &[r"E:\b"], vec![]),
        ];
        let sessions = [
            session(20, r"E:\a\", waiting),
            session(21, r"E:\b", State::Busy),
            // in a terminal that is not here
            session(22, r"E:\b", waiting),
        ];
        let open = open_folders(&tiles, &sessions);
        assert_eq!(open[r"e:\a"], Open { windows: vec![2, 1], waiting: 1 });
        assert_eq!(open[r"e:\b"], Open { windows: vec![2, 3], waiting: 0 });
        assert_eq!(open.len(), 2);
    }

    #[test]
    fn other_agents_have_a_seat_unless_somebody_else_has_called_them() {
        let with_args = |process: ProcInfo, args: &[&str]| ProcInfo {
            args: Some(args.iter().map(|arg| arg.to_string()).collect()),
            ..process
        };
        let procs = [
            process(10, 1, "WindowsTerminal", None),
            process(20, 10, "pwsh", Some(r"E:\a")),
            process(21, 20, "node", None),
            process(22, 21, "codex", Some(r"E:\a\server")),
            process(30, 10, "pwsh", Some(r"E:\b")),
            process(31, 30, "claude", Some(r"E:\b")),
            process(32, 31, "codex", Some(r"E:\b")),
            // by hand, but it does not talk to anybody
            process(40, 10, "pwsh", Some(r"E:\c")),
            with_args(process(41, 40, "agy", Some(r"E:\c")), &["agy", "-p", "hello"]),
            // its folder could not be read
            process(50, 10, "pwsh", Some(r"E:\d")),
            process(51, 50, "agy", None),
        ];
        let windows = [
            window(1, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(5, TAB_CLASS, 20, 1),
            window(2, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(6, TAB_CLASS, 30, 2),
            window(7, TAB_CLASS, 40, 2),
            window(8, TAB_CLASS, 50, 2),
        ];
        let seat = |pid, agent, cwd: &str, window, one_tab| Seat {
            proc: ProcId { pid, created: u64::from(pid) },
            agent,
            cwd: cwd.into(),
            seen: None,
            window,
            one_tab,
        };
        assert_eq!(
            seats(&windows, &procs),
            [seat(22, Agent::Codex, r"E:\a\server", 1, true), seat(51, Agent::Agy, r"E:\b", 2, false)]
        );
        let tiles = tiles(&windows, &procs);
        assert_eq!((dirs(&tiles[0]), &tiles[0].kinds[..]), (vec![r"E:\a\server"], &[Agent::Codex][..]));
        assert_eq!(tiles[1].kinds, [Agent::Claude, Agent::Agy]);
    }

    #[test]
    fn a_session_in_an_editor_leads_to_its_window() {
        let procs = [
            process(5, 1, "explorer", None),
            process(10, 5, "Code", None),
            process(20, 10, "Code", None),
            process(30, 20, "pwsh", Some(r"E:\a")),
            process(40, 30, "claude", Some(r"E:\a")),
        ];
        let windows = [(7, 99), (1, 10), (2, 10), (3, 5)];
        let window = |pid, created| program_window(ProcId { pid, created }, &windows, &procs);
        assert_eq!(window(40, 40), Some(1));
        assert_eq!((window(40, 9), window(50, 50), window(5, 5)), (None, None, None));
    }

    #[test]
    fn two_tabs_in_one_folder_are_named_once() {
        let procs = [
            process(10, 1, "WindowsTerminal", None),
            process(20, 10, "cmd", Some(r"E:\a")),
            process(30, 10, "cmd", Some(r"e:\A\")),
        ];
        let windows = [
            window(1, "CASCADIA_HOSTING_WINDOW_CLASS", 10, 0),
            window(5, TAB_CLASS, 20, 1),
            window(6, TAB_CLASS, 30, 1),
        ];
        assert_eq!(dirs(&tiles(&windows, &procs)[0]), [r"E:\a"]);
    }

    #[test]
    fn other_terminals_count_and_other_programs_do_not() {
        let procs = [
            process(10, 1, "notepad", None),
            process(20, 1, "cmd", Some(r"E:\console")),
            process(30, 1, "mintty", None),
            process(31, 30, "bash", Some(r"E:\git")),
            process(40, 1, "ssh", None),
        ];
        let windows = [
            window(1, "Notepad", 10, 0),
            window(2, CONSOLE_CLASS, 20, 0),
            window(3, "mintty", 30, 0),
            window(4, CONSOLE_CLASS, 40, 0),
            // the process has ended in the meantime
            window(5, CONSOLE_CLASS, 50, 0),
        ];
        let tiles = tiles(&windows, &procs);
        assert_eq!(tiles.iter().map(|tile| tile.id).collect::<Vec<_>>(), [2, 3, 4, 5]);
        assert_eq!(dirs(&tiles[0]), [r"E:\console"]);
        assert_eq!(dirs(&tiles[1]), [r"E:\git"]);
        assert!(tiles[2].dirs.is_empty() && tiles[3].dirs.is_empty());
        assert!(!tiles.iter().any(|tile| tile.embeddable));
        // whether the others have tabs is not known
        assert_eq!(tiles.iter().map(|tile| tile.one_tab).collect::<Vec<_>>(), [true, false, true, true]);
    }

    /// It has no windows for its tabs, and one process for all of its windows.
    #[test]
    fn folders_are_not_guessed_when_they_could_be_in_either_window() {
        let procs = [
            process(10, 1, "wezterm-gui", None),
            process(20, 10, "pwsh", Some(r"E:\a")),
            process(30, 10, "claude", Some(r"E:\b")),
        ];
        let one = [window(1, "org.wezfurlong.wezterm", 10, 0)];
        assert!(!tiles(&one, &procs)[0].dirs.is_empty());
        let two = [window(1, "org.wezfurlong.wezterm", 10, 0), window(2, "org.wezfurlong.wezterm", 10, 0)];
        assert!(tiles(&two, &procs).iter().all(|tile| tile.dirs.is_empty() && tile.agents.is_empty()));
    }

    const FULL_HD: [i32; 4] = [100, 0, 1920, 1040];

    #[test]
    fn a_terminal_that_opens_on_top_of_us_belongs_here() {
        const OWN: isize = 1;
        let opens = |new, others: &[isize], in_sight: &[isize]| has_opened_here(new, others, OWN, in_sight);
        assert!(opens(7, &[], &[7, OWN, 3]));
        // the user is working somewhere else, or has gone there in the meantime
        assert!(!opens(7, &[], &[7, 3, OWN]));
        assert!(!opens(7, &[], &[3, 7, OWN]));
        assert!(!opens(7, &[], &[7]) && !opens(7, &[], &[OWN]) && !opens(7, &[], &[]));
        // several at once
        for new in [7, 8, 9] {
            assert!(opens(new, &[7, 8, 9], &[9, 8, 7, OWN, 3]));
            assert!(!opens(new, &[7, 8, 9], &[9, 8, 7, 3, OWN]));
        }
        // one that was there before is just another window
        assert!(!opens(7, &[7, 8], &[8, 7, 9, OWN]));
    }

    #[test]
    fn the_grid_suits_the_number_of_windows() {
        let shape = |count| {
            let cells = grid(count, FULL_HD, 480);
            let rows = cells.iter().map(|cell| cell[1]).collect::<std::collections::BTreeSet<_>>().len();
            (cells.iter().filter(|cell| cell[1] == 0).count(), rows)
        };
        assert_eq!([1, 2, 4, 6, 8, 10].map(shape), [(1, 1), (2, 1), (2, 2), (3, 2), (4, 2), (4, 3)]);
        assert!(grid(0, FULL_HD, 480).is_empty());
        // upright
        let cells = grid(2, [0, 0, 1080, 1880], 480);
        assert_eq!(cells, [[0, 0, 1080, 940], [0, 940, 1080, 940]]);
    }

    #[test]
    fn no_column_is_narrower_than_a_window_can_get() {
        let widths = |area: [i32; 4], narrowest| grid(6, area, narrowest).iter().map(|cell| cell[2]).max();
        assert_eq!(widths([0, 0, 1280, 760], 400), Some(427));
        assert_eq!(widths([0, 0, 1280, 760], 480), Some(640));
        // there is no way to do it here
        assert_eq!(widths([0, 0, 300, 760], 480), Some(300));
    }

    #[test]
    fn the_grid_leaves_no_gaps() {
        for count in 1..=17 {
            let cells = grid(count, FULL_HD, 100);
            assert_eq!(cells.len(), count);
            let covered: i64 = cells.iter().map(|&[_, _, w, h]| i64::from(w) * i64::from(h)).sum();
            assert_eq!(covered, 1920 * 1040, "{count}");
            assert!(cells.iter().all(|&[x, y, w, h]| x >= 100 && y >= 0 && x + w <= 2020 && y + h <= 1040));
            for (i, a) in cells.iter().enumerate() {
                for b in &cells[i + 1..] {
                    let apart = a[0] + a[2] <= b[0]
                        || b[0] + b[2] <= a[0]
                        || a[1] + a[3] <= b[1]
                        || b[1] + b[3] <= a[1];
                    assert!(apart, "{count}: {a:?} {b:?}");
                }
            }
        }
    }
}
