//! What the launch page offers: programs, folders and other files, in groups.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::or_default;

/// Whether a program is started as administrator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Rights {
    /// Whatever is set for all of them.
    #[default]
    Shared,
    Normal,
    Admin,
}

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
    #[serde(deserialize_with = "or_default")]
    pub rights: Rights,
    pub runs: u32,
}

impl Entry {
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
