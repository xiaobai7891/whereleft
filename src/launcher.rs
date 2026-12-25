//! What the launch page offers: programs, folders and other files, in groups.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::or_default;
use crate::history::path_key;

/// Whether a program is started as administrator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Rights {
    /// Whatever is set for all of them.
    #[default]
    Shared,
    Normal,
    Admin,
}

pub type IconSource = (PathBuf, i32);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Tells two of the same program apart. Not the same the next time.
    #[serde(skip)]
    pub id: u32,
    pub name: String,
    pub path: PathBuf,
    pub is_folder: bool,
    pub args: String,
    /// The folder it is started in; empty for the one it lies in.
    pub dir: PathBuf,
    /// From which file, and which one in it. Without it, it is the icon of `path`.
    #[serde(deserialize_with = "or_default")]
    pub icon: Option<IconSource>,
    #[serde(deserialize_with = "or_default")]
    pub rights: Rights,
    pub runs: u32,
}

impl Entry {
    /// Entries with the same key look the same.
    pub fn icon_key(&self) -> String {
        match &self.icon {
            Some((file, index)) => format!("{}|{index}|{}", path_key(file), path_key(&self.path)),
            None => path_key(&self.path),
        }
    }

    /// Windows has administrator rights only for these.
    pub fn is_program(&self) -> bool {
        !self.is_folder && has_extension(&self.path, &["exe", "com", "bat", "cmd"])
    }

    pub fn needs_admin(&self, shared: bool) -> bool {
        self.is_program()
            && match self.rights {
                Rights::Shared => shared,
                Rights::Normal => false,
                Rights::Admin => true,
            }
    }
}

pub fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    let own = path.extension().unwrap_or_default();
    wanted.iter().any(|wanted| own.eq_ignore_ascii_case(wanted))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub name: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launcher {
    /// Never empty once it is `ready`.
    pub groups: Vec<Group>,
    #[serde(skip)]
    last_id: u32,
}

impl Group {
    /// Puts those that are used most first. What is used equally often stays in its order.
    pub fn sort_by_runs(&mut self) {
        self.entries.sort_by_key(|entry| std::cmp::Reverse(entry.runs));
    }
}

impl Launcher {
    /// What has just been loaded has no IDs yet, and maybe not even a group. That gets this name.
    pub fn ready(mut self, first_group: &str) -> Self {
        if self.groups.is_empty() {
            self.groups.push(Group { name: first_group.into(), entries: vec![] });
        }
        for entry in self.groups.iter_mut().flat_map(|group| &mut group.entries) {
            self.last_id += 1;
            entry.id = self.last_id;
        }
        self
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.groups.iter().flat_map(|group| &group.entries)
    }

    pub fn entry(&self, id: u32) -> Option<&Entry> {
        self.entries().find(|entry| entry.id == id)
    }

    pub fn entry_mut(&mut self, id: u32) -> Option<&mut Entry> {
        self.groups.iter_mut().flat_map(|group| &mut group.entries).find(|entry| entry.id == id)
    }

    /// The group it is in and its place there.
    fn find(&self, id: u32) -> Option<(usize, usize)> {
        let place = |group: &Group| group.entries.iter().position(|entry| entry.id == id);
        self.groups.iter().enumerate().find_map(|(i, group)| Some((i, place(group)?)))
    }

    /// Returns the ID of the new one, or of the same one if the group has it already.
    pub fn add(&mut self, group: usize, entry: Entry) -> u32 {
        let entries = &mut self.groups[group].entries;
        let is_same =
            |other: &&Entry| path_key(&other.path) == path_key(&entry.path) && other.args == entry.args;
        if let Some(same) = entries.iter().find(is_same) {
            return same.id;
        }
        self.last_id += 1;
        entries.push(Entry { id: self.last_id, ..entry });
        self.last_id
    }

    pub fn remove(&mut self, id: u32) -> Option<Entry> {
        let (group, i) = self.find(id)?;
        Some(self.groups[group].entries.remove(i))
    }

    /// `before` is the place in that group as it is now. Returns whether anything has changed.
    pub fn move_entry(&mut self, id: u32, group: usize, before: usize) -> bool {
        let Some((from, i)) = self.find(id) else { return false };
        let to = if from == group && i < before { before - 1 } else { before };
        if (from, i) == (group, to) {
            return false;
        }
        let entry = self.groups[from].entries.remove(i);
        self.groups[group].entries.insert(to, entry);
        true
    }

    /// Adds these to a group in their order, in front of the one at this place or at the end. Returns the last.
    pub fn add_all(&mut self, group: usize, before: Option<usize>, entries: Vec<Entry>) -> Option<u32> {
        let mut before = before.map(|before| before.min(self.groups[group].entries.len()));
        let mut last = None;
        for entry in entries {
            let id = self.add(group, entry);
            if let Some(place) = before {
                self.move_entry(id, group, place);
                before = self.find(id).map(|(_, i)| i + 1);
            }
            last = Some(id);
        }
        last
    }

    /// Returns its place.
    pub fn add_group(&mut self, name: &str) -> usize {
        self.groups.push(Group { name: name.into(), entries: vec![] });
        self.groups.len() - 1
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::storage::{load_or_default, write_atomic};

    pub fn entry(path: &str) -> Entry {
        let name = Path::new(path).file_stem().unwrap().to_string_lossy().into_owned();
        Entry { name, path: path.into(), ..Entry::default() }
    }

    pub fn launcher(groups: &[(&str, &[&str])]) -> Launcher {
        let group = |(name, paths): &(&str, &[&str])| Group {
            name: name.to_string(),
            entries: paths.iter().map(|path| entry(path)).collect(),
        };
        Launcher { groups: groups.iter().map(group).collect(), last_id: 0 }.ready("常用")
    }

    #[test]
    fn everything_but_the_ids_survives_saving() {
        let mut before = launcher(&[("日常", &[r"D:\工具\录屏.exe", r"C:\b.bat"]), ("空的", &[])]);
        before.groups[0].entries[0] = Entry {
            args: r#"--profile "a b""#.into(),
            dir: r"E:\work".into(),
            rights: Rights::Admin,
            runs: 7,
            ..before.groups[0].entries[0].clone()
        };
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("launcher.json");
        write_atomic(&file, &serde_json::to_vec_pretty(&before).unwrap()).unwrap();
        let after: Launcher = load_or_default(&file).value;
        assert!(after.entries().all(|entry| entry.id == 0));
        assert_eq!(after.ready("常用"), before);
    }

    #[test]
    fn there_is_always_a_group_and_no_id_twice() {
        let empty = Launcher::default().ready("常用");
        assert_eq!((empty.groups.len(), empty.groups[0].name.as_str()), (1, "常用"));

        let mut both = launcher(&[("a", &[r"C:\x.exe"]), ("b", &[r"C:\x.exe", r"C:\y.exe"])]);
        assert_eq!(both.entries().map(|entry| entry.id).collect::<Vec<_>>(), [1, 2, 3]);
        both.entry_mut(2).unwrap().runs = 5;
        assert_eq!(both.entries().map(|entry| entry.runs).collect::<Vec<_>>(), [0, 5, 0]);
        assert!(both.entry(4).is_none());
    }

    /// The names in each group.
    fn names(launcher: &Launcher) -> Vec<String> {
        let names = |group: &Group| group.entries.iter().map(|entry| entry.name.as_str()).collect::<String>();
        launcher.groups.iter().map(names).collect()
    }

    #[test]
    fn entries_go_where_they_are_dropped() {
        let abc = launcher(&[("1", &[r"C:\a.exe", r"C:\b.exe", r"C:\c.exe"]), ("2", &[r"C:\d.exe"])]);
        // to which place, and what that leads to; the first one is `a`
        for (group, before, expected) in
            [(0, 2, ["bac", "d"]), (0, 3, ["bca", "d"]), (1, 0, ["bc", "ad"]), (1, 1, ["bc", "da"])]
        {
            let mut launcher = abc.clone();
            assert!(launcher.move_entry(1, group, before));
            assert_eq!(names(&launcher), expected);
        }
        let mut same = abc.clone();
        assert!(!same.move_entry(2, 0, 1) && !same.move_entry(2, 0, 2) && !same.move_entry(9, 0, 0));
        assert_eq!(same, abc);
        assert!(same.move_entry(3, 0, 0));
        assert_eq!(names(&same), ["cab", "d"]);
    }

    #[test]
    fn the_same_thing_is_not_added_twice_to_a_group() {
        let mut both = launcher(&[("1", &[r"C:\a.exe"]), ("2", &[])]);
        assert_eq!(both.add(0, entry(r"c:\A.EXE")), 1);
        let other = Entry { args: "--other".into(), ..entry(r"C:\a.exe") };
        assert_eq!((both.add(0, other), both.add(1, entry(r"C:\a.exe"))), (2, 3));
        assert_eq!(names(&both), ["aa", "a"]);
        assert_eq!(both.remove(1).map(|entry| entry.id), Some(1));
        assert_eq!((both.remove(1), names(&both)), (None, vec!["a".to_string(), "a".to_string()]));
        // an ID is never used again
        assert_eq!(both.add(1, entry(r"C:\b.exe")), 4);
    }

    #[test]
    fn several_go_to_the_same_place_in_their_order() {
        let abc = launcher(&[("1", &[r"C:\a.exe", r"C:\b.exe", r"C:\c.exe"])]);
        let add = |before: Option<usize>, names: &[&str]| {
            let mut launcher = abc.clone();
            let entries = names.iter().map(|name| entry(&format!(r"C:\{name}.exe"))).collect();
            let last = launcher.add_all(0, before, entries).unwrap();
            (names_of(&launcher), launcher.entry(last).unwrap().name.clone())
        };
        assert_eq!(add(Some(1), &["x", "y"]), ("axybc".into(), "y".into()));
        assert_eq!(add(None, &["x", "a"]), ("abcx".into(), "a".into()));
        // one that is there already goes to that place, too
        assert_eq!(add(Some(1), &["x", "a", "c"]).0, "xacb");
        assert_eq!(add(Some(99), &["b", "x"]).0, "acbx");
        assert_eq!(abc.clone().add_all(0, None, vec![]), None);
    }

    fn names_of(launcher: &Launcher) -> String {
        names(launcher).concat()
    }

    #[test]
    fn those_used_most_come_first() {
        let mut one = launcher(&[("1", &[r"C:\a.exe", r"C:\b.exe", r"C:\c.exe", r"C:\d.exe"])]);
        for (id, runs) in [(2, 5), (3, 9), (4, 5)] {
            one.entry_mut(id).unwrap().runs = runs;
        }
        one.groups[0].sort_by_runs();
        assert_eq!(names(&one), ["cbda"]);
    }

    #[test]
    fn what_a_newer_version_wrote_costs_nothing_else() {
        let text = r#"{"groups":[{"name":"a","entries":[{"path":"C:\\x.exe","rights":"Guest","color":1}]}]}"#;
        let read = serde_json::from_str::<Launcher>(text).unwrap().ready("");
        let entry = read.entry(1).unwrap();
        assert_eq!((entry.path.to_str(), entry.rights), (Some(r"C:\x.exe"), Rights::Shared));
    }

    #[test]
    fn only_programs_get_administrator_rights() {
        let needs = |path: &str, rights, shared| Entry { rights, ..entry(path) }.needs_admin(shared);
        assert!(needs(r"C:\x.EXE", Rights::Shared, true) && needs(r"C:\x.bat", Rights::Admin, false));
        assert!(!needs(r"C:\x.exe", Rights::Shared, false) && !needs(r"C:\x.exe", Rights::Normal, true));
        assert!(!needs(r"C:\x.txt", Rights::Admin, true) && !needs(r"C:\x.lnk", Rights::Shared, true));
        let folder = Entry { is_folder: true, rights: Rights::Admin, ..entry(r"C:\x.exe") };
        assert!(!folder.needs_admin(true));
    }
}
