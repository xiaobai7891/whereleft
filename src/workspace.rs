//! Workspaces: terminals, programs and folders that belong together, and where their windows are.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::capture::{Env, ProcInfo, is_under, is_users_program};
use crate::history::path_key;
use crate::overview::{TAB_CLASS, WindowInfo, tiles};
use crate::panel::{Area, overlap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Kind {
    Terminal,
    Program,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Shape {
    Normal,
    Maximized,
    Minimized,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub shape: Shape,
    /// The part that can be seen. For a window that is maximized or minimized it is what Windows remembers about
    /// where it goes when it is restored, border and all.
    pub area: Area,
    /// Of the screen it is on, without the taskbar.
    pub screen: Area,
}

impl Place {
    /// In which third of the screen its middle is, from the left and from the top.
    pub fn thirds(&self) -> (usize, usize) {
        let third = |i: usize| {
            let middle = self.area[i] + self.area[i + 2] / 2 - self.screen[i];
            (middle * 3 / self.screen[i + 2].max(1)).clamp(0, 2) as usize
        };
        (third(0), third(1))
    }

    /// The same on the screens there are now, given without their taskbars, the primary one first.
    pub fn on(self, screens: &[Area]) -> Self {
        let old = self.screen;
        let shares = |screen: &Area| overlap(*screen, old) * 2;
        // the same one with another taskbar or resolution, one that has moved, or what is there instead
        let find = || {
            let is_same = |screen: &&Area| shares(screen) > area_of(old).max(area_of(**screen));
            let has_its_size = |screen: &&Area| screen[2..] == old[2..];
            let covers = |screen: &&Area| shares(screen) > area_of(old).min(area_of(**screen));
            let screens = || screens.iter();
            screens()
                .find(is_same)
                .or_else(|| screens().find(has_its_size))
                .or_else(|| screens().find(covers))
        };
        let area = |screen: Area| {
            // from the corner of one screen to that of the other, in proportion
            let along = |i: usize, length: i32| {
                (i64::from(length) * i64::from(screen[i % 2 + 2]) / i64::from(old[i % 2 + 2].max(1))) as i32
            };
            let [x, y, w, h] = self.area;
            [screen[0] + along(0, x - old[0]), screen[1] + along(1, y - old[1]), along(0, w), along(1, h)]
        };
        let (screen, area) = if screens.contains(&old) {
            (old, self.area)
        } else if let Some(screen) = find() {
            (*screen, area(*screen))
        } else if let Some(primary) = screens.first() {
            // its own screen is gone: there it is as large as it was
            let [x, y, ..] = area(*primary);
            (*primary, inside([x, y, self.area[2], self.area[3]], *primary))
        } else {
            return self;
        };
        // Windows maximizes it on the screen on which it would be otherwise
        let is_elsewhere = self.shape == Shape::Maximized && overlap(area, screen) * 2 < area_of(area);
        Self { area: if is_elsewhere { inside(area, screen) } else { area }, screen, ..self }
    }
}

fn area_of([_, _, w, h]: Area) -> i64 {
    i64::from(w) * i64::from(h)
}

/// Moved so that all of it is on the screen, and not larger than that.
fn inside([x, y, w, h]: Area, screen: Area) -> Area {
    let (w, h) = (w.min(screen[2]), h.min(screen[3]));
    let x = x.clamp(screen[0], screen[0] + screen[2] - w);
    let y = y.clamp(screen[1], screen[1] + screen[3] - h);
    [x, y, w, h]
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kind: Kind,
    /// The folders of a terminal, one per tab. A single path for everything else.
    pub paths: Vec<PathBuf>,
    pub name: String,
    /// Missing without a window of its own: programs in the background, terminals inside the overview.
    pub place: Option<Place>,
}

impl Item {
    /// `place` is still missing.
    pub fn new(kind: Kind, paths: Vec<PathBuf>) -> Self {
        let name = |path: &PathBuf| {
            let name = if kind == Kind::Program { path.file_stem() } else { path.file_name() };
            // a drive has no name
            name.unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
        };
        let name = paths.iter().map(name).collect::<Vec<_>>().join(" + ");
        Self { kind, paths, name, place: None }
    }

    /// What has the same key can stand in for it. The tabs of a terminal may be in any order.
    pub fn key(&self) -> String {
        let mut paths: Vec<String> = self.paths.iter().map(|path| path_key(path)).collect();
        paths.sort();
        format!("{:?} {}", self.kind, paths.join("|"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// Not the same the next time.
    #[serde(skip)]
    pub id: u32,
    pub name: String,
    /// The uppermost window comes first.
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub list: Vec<Workspace>,
    #[serde(skip)]
    last_id: u32,
}

impl Workspaces {
    /// What has just been loaded has no IDs yet.
    pub fn ready(mut self) -> Self {
        for workspace in &mut self.list {
            self.last_id += 1;
            workspace.id = self.last_id;
            workspace.items.retain(|item| !item.paths.is_empty());
        }
        self
    }

    pub fn get(&self, id: u32) -> Option<&Workspace> {
        self.list.iter().find(|workspace| workspace.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Workspace> {
        self.list.iter_mut().find(|workspace| workspace.id == id)
    }

    pub fn place_of(&self, id: u32) -> Option<usize> {
        self.list.iter().position(|workspace| workspace.id == id)
    }

    /// Takes the place of the one with the same ID, or comes last if there is none any more.
    pub fn put(&mut self, workspace: Workspace) {
        match self.get_mut(workspace.id) {
            Some(old) => *old = workspace,
            None => {
                self.last_id += 1;
                self.list.push(Workspace { id: self.last_id, ..workspace });
            }
        }
    }

    /// "Workspace 2", or whatever is the first of these that is not taken.
    pub fn free_name(&self, base: &str) -> String {
        let is_taken = |name: &String| self.list.iter().any(|workspace| workspace.name == *name);
        (1..).map(|i| format!("{base} {i}")).find(|name| !is_taken(name)).unwrap_or_default()
    }
}

/// A window that could be part of a workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: isize,
    pub item: Item,
}

/// All of them, the uppermost first. `folders` are those of File Explorer.
pub fn windows(
    all: &[WindowInfo],
    folders: &[(isize, PathBuf)],
    procs: &[ProcInfo],
    env: &Env,
) -> Vec<Window> {
    let tiles = tiles(all, procs);
    let item = |window: &WindowInfo| {
        if let Some(tile) = tiles.iter().find(|tile| tile.id == window.id) {
            // a terminal somebody else opened for a moment, or as administrator
            let is_own = |dir: &&PathBuf| !is_under(dir, &env.windows);
            let dirs: Vec<PathBuf> = tile.dirs.iter().filter(is_own).cloned().collect();
            return (!dirs.is_empty()).then(|| Item::new(Kind::Terminal, dirs));
        }
        if let Some((_, dir)) = folders.iter().find(|(id, _)| *id == window.id) {
            return Some(Item::new(Kind::Folder, vec![dir.clone()]));
        }
        let process = procs.iter().find(|process| process.id.pid == window.pid)?;
        is_users_program(process, env).then(|| Item::new(Kind::Program, vec![process.exe.clone()]))
    };
    let visible = all.iter().filter(|window| window.class != TAB_CLASS);
    visible.filter_map(|window| Some(Window { id: window.id, item: item(window)? })).collect()
}

/// What a new workspace can be made of: a program only once, with its uppermost window. After the windows come
/// those of the programs in `background` that have none.
pub fn choices(windows: Vec<Window>, background: impl IntoIterator<Item = PathBuf>) -> Vec<Window> {
    let mut programs = HashSet::new();
    let mut is_new = |path: &Path| programs.insert(path_key(path));
    let mut choices = windows;
    choices.retain(|window| window.item.kind != Kind::Program || is_new(&window.item.paths[0]));
    let hidden = background.into_iter().filter(|exe| is_new(exe));
    choices.extend(hidden.map(|exe| Window { id: 0, item: Item::new(Kind::Program, vec![exe]) }));
    choices
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::capture::ProcId;
    use crate::storage::{load_or_default, write_atomic};

    const WT: &str = r"C:\Program Files\WindowsApps\Terminal\WindowsTerminal.exe";
    const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
    const EDITOR: &str = r"D:\apps\editor.exe";
    const SCREEN: Area = [0, 0, 1920, 1040];

    fn env() -> Env {
        Env {
            home: r"C:\Users\me".into(),
            windows: r"C:\Windows".into(),
            temp: r"C:\Users\me\AppData\Local\Temp".into(),
            self_exe: r"D:\tools\whereleft.exe".into(),
        }
    }

    fn proc(pid: u32, exe: &str, dir: &str) -> ProcInfo {
        ProcInfo {
            id: ProcId { pid, created: pid as u64 },
            parent: 0,
            exe: exe.into(),
            args: Some(vec![]),
            cwd: (!dir.is_empty()).then(|| dir.into()),
            seen: None,
        }
    }

    fn window(id: isize, class: &str, pid: u32, owner: isize) -> WindowInfo {
        WindowInfo { id, class: class.into(), pid, owner, title: "secret".into() }
    }

    fn terminal(dirs: &[&str]) -> Item {
        Item::new(Kind::Terminal, dirs.iter().map(PathBuf::from).collect())
    }

    fn at(area: Area) -> Place {
        Place { shape: Shape::Normal, area, screen: SCREEN }
    }

    #[test]
    fn windows_are_recognized_in_their_order() {
        let procs = [
            proc(1, WT, ""),
            proc(2, PWSH, r"E:\a"),
            proc(3, PWSH, r"E:\b"),
            proc(4, PWSH, r"C:\Windows\System32"),
            proc(5, EDITOR, ""),
            proc(6, r"C:\Windows\explorer.exe", ""),
            proc(7, r"C:\Windows\System32\ApplicationFrameHost.exe", ""),
        ];
        let all = [
            window(50, "Editor", 5, 0),
            window(10, "CASCADIA_HOSTING_WINDOW_CLASS", 1, 0),
            window(12, TAB_CLASS, 2, 10),
            window(13, TAB_CLASS, 3, 10),
            window(60, "CabinetWClass", 6, 0),
            // "This PC", which has no path
            window(61, "CabinetWClass", 6, 0),
            window(70, "ApplicationFrameWindow", 7, 0),
            window(20, "CASCADIA_HOSTING_WINDOW_CLASS", 1, 0),
            window(24, TAB_CLASS, 4, 20),
        ];
        let found = windows(&all, &[(60, r"E:\docs".into())], &procs, &env());
        let expected = [
            (50, Item::new(Kind::Program, vec![EDITOR.into()])),
            (10, terminal(&[r"E:\a", r"E:\b"])),
            (60, Item::new(Kind::Folder, vec![r"E:\docs".into()])),
        ];
        assert_eq!(found, expected.map(|(id, item)| Window { id, item }));
        assert_eq!(
            found.iter().map(|window| window.item.name.as_str()).collect::<Vec<_>>(),
            ["editor", "a + b", "docs"]
        );
    }

    #[test]
    fn a_program_is_offered_once_and_a_terminal_as_often_as_it_is_open() {
        let program = |id, exe: &str| Window { id, item: Item::new(Kind::Program, vec![exe.into()]) };
        let same = |id| Window { id, item: terminal(&[r"E:\a"]) };
        let open = vec![program(1, EDITOR), same(2), program(3, &EDITOR.to_uppercase()), same(4)];
        let background = [EDITOR, r"D:\apps\chat.exe"].map(PathBuf::from);
        let ids: Vec<_> = choices(open, background).iter().map(|window| window.id).collect();
        assert_eq!(ids, [1, 2, 4, 0]);
    }

    #[test]
    fn the_order_of_the_tabs_does_not_matter() {
        assert_eq!(terminal(&[r"E:\a", r"E:\b"]).key(), terminal(&[r"e:\B\", r"E:\a"]).key());
        assert_ne!(terminal(&[r"E:\a", r"E:\b"]).key(), terminal(&[r"E:\a"]).key());
        assert_ne!(terminal(&[r"E:\a"]).key(), Item::new(Kind::Folder, vec![r"E:\a".into()]).key());
        assert_eq!(terminal(&[r"E:\"]).name, r"E:\");
    }

    #[test]
    fn a_place_is_named_after_its_middle() {
        assert_eq!(at([0, 0, 960, 520]).thirds(), (0, 0));
        assert_eq!(at([960, 520, 960, 520]).thirds(), (2, 2));
        assert_eq!(at([480, 0, 960, 1040]).thirds(), (1, 1));
        // partly out of sight
        assert_eq!(at([-900, 900, 960, 520]).thirds(), (0, 2));
        let right_screen = Place { screen: [1920, 0, 1280, 1000], ..at([1920, 0, 640, 500]) };
        assert_eq!(right_screen.thirds(), (0, 0));
    }

    #[test]
    fn places_follow_the_screens() {
        let on = |place: Place, screens: &[Area]| {
            let now = place.on(screens);
            (now.area, now.screen)
        };
        let corner = at([960, 520, 960, 520]);
        let right: Area = [1920, 0, 1280, 1000];
        assert_eq!(on(corner, &[right, SCREEN]), ([960, 520, 960, 520], SCREEN));
        // another resolution, or a larger taskbar: what lay side by side still does
        let large: Area = [0, 0, 2560, 1400];
        assert_eq!(on(corner, &[large]), ([1280, 700, 1280, 700], large));
        let less: Area = [0, 0, 1920, 1000];
        assert_eq!(on(corner, &[less]), ([960, 500, 960, 500], less));
        // the same with a second screen that is as large as this one was
        let twin: Area = [1920, 0, 1920, 1040];
        assert_eq!(on(corner, &[less, twin]), ([960, 500, 960, 500], less));
        // the first screen is much larger now, so the second one has moved
        let (huge, moved): (Area, Area) = ([0, 0, 3840, 2120], [3840, 0, 1920, 1040]);
        let second = Place { screen: twin, ..at([2000, 100, 640, 500]) };
        assert_eq!(on(second, &[huge, moved]), ([3920, 100, 640, 500], moved));
        // the screen is on the other side now
        let left: Area = [-1280, 40, 1280, 1000];
        let there = Place { screen: right, ..at([1920, 500, 640, 500]) };
        assert_eq!(on(there, &[SCREEN, left]), ([-1280, 540, 640, 500], left));
        // it is gone
        assert_eq!(on(there, &[large]), ([0, 700, 640, 500], large));
        let huge = Place { screen: right, ..at([1920, 0, 1280, 1000]) };
        assert_eq!(on(huge, &[[0, 0, 800, 600]]), ([0, 0, 800, 600], [0, 0, 800, 600]));
        assert_eq!(on(corner, &[]), (corner.area, SCREEN));
    }

    #[test]
    fn a_maximized_window_stays_on_its_screen() {
        // when it is restored it goes to the first screen, but it is maximized on the second one
        let right: Area = [1920, 0, 1280, 1000];
        let place = Place { shape: Shape::Maximized, area: [100, 100, 800, 600], screen: right };
        assert_eq!(place.on(&[SCREEN, right]).area, [1920, 100, 800, 600]);
        let normal = Place { area: [2000, 100, 800, 600], ..place };
        assert_eq!(normal.on(&[SCREEN, right]).area, [2000, 100, 800, 600]);
    }

    #[test]
    fn names_that_are_taken_are_left_out() {
        let mut all = Workspaces::default();
        assert_eq!(all.free_name("Workspace"), "Workspace 1");
        for name in ["Workspace 1", "Workspace 3"] {
            all.put(Workspace { name: name.into(), ..Workspace::default() });
        }
        assert_eq!(all.free_name("Workspace"), "Workspace 2");
        let ids = |all: &Workspaces| all.list.iter().map(|workspace| workspace.id).collect::<Vec<_>>();
        assert_eq!(ids(&all), [1, 2]);
        all.put(Workspace { id: 1, name: "Daily".into(), items: vec![] });
        assert_eq!((ids(&all), all.get(1).unwrap().name.as_str()), (vec![1, 2], "Daily"));
        // it has been deleted while it was being edited
        all.list.remove(0);
        all.put(Workspace { id: 1, name: "Daily".into(), items: vec![] });
        assert_eq!((ids(&all), all.place_of(3)), (vec![2, 3], Some(1)));
    }

    #[test]
    fn what_is_saved_comes_back() {
        let dir = std::env::temp_dir().join(format!("whereleft-workspaces-{}", std::process::id()));
        let file = dir.join("workspaces.json");
        let mut all = Workspaces::default();
        let maximized = Place { shape: Shape::Maximized, ..at([0, 0, 960, 520]) };
        let items = vec![
            Item { place: Some(maximized), ..terminal(&[r"E:\订单系统", r"E:\b"]) },
            Item::new(Kind::Program, vec![EDITOR.into()]),
        ];
        all.put(Workspace { name: "日常开发".into(), items, ..Workspace::default() });
        write_atomic(&file, &serde_json::to_vec_pretty(&all).unwrap()).unwrap();
        let loaded = load_or_default::<Workspaces>(&file);
        assert!(!loaded.recovered);
        assert_eq!(loaded.value.ready(), all);
        // somebody has changed the file: what is without a path cannot be opened
        all.list[0].items[1].paths.clear();
        assert_eq!(all.ready().list[0].items.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
