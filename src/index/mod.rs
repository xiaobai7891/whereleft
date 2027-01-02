//! Every file on a drive, kept in a file that is read like memory.

pub mod changes;
pub mod file;
pub mod live;
pub mod names;
pub mod places;
pub mod sums;
pub mod visit;
pub mod walk;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use file::{Base, Part, What};
use live::List;
use places::Own;
use sums::{Direct, Sums};

use crate::history::path_key;
use crate::win::volume::Root;

/// What is known about a folder. The first ones are kept in the file.
pub const OTHER: u8 = 1;
/// `OTHER` because of itself, whatever it is in.
const OWN: u8 = 2;
/// In a main place because of itself.
const PINNED: u8 = 4;
/// It stands for a folder somewhere else, and seems empty.
const LINK: u8 = 8;
/// It could not be looked into.
const UNREAD: u8 = 16;
/// There are folders in it that are left out.
const PARTIAL: u8 = 32;
/// What the file says about its content is outdated.
const REPLACED: u16 = 1 << 8;
/// It is no longer in the folder it was in, nor in any other one that we know.
const REMOVED: u16 = 1 << 9;
/// That, or it is in one that is gone.
const GONE: u16 = 1 << 10;

/// So many folders are in each other at most. A damaged file could have them going round in circles.
const DEEPEST: usize = 1_000;

/// Nothing for a folder that is left out. `inherited` is `OTHER` or 0, like the folder it is in.
fn flags_for(own: Own, is_link: bool, inherited: u8) -> Option<u8> {
    let link = if is_link { LINK } else { 0 };
    Some(
        link | match own {
            Own::Skipped => return None,
            Own::Main => PINNED,
            Own::Other => OWN | OTHER,
            Own::Nothing => inherited,
        },
    )
}

/// The number that a folder has, from the path of the one at the top and its own.
pub type Number = fn(&Path, &Path) -> Option<u64>;

fn on_drive(top: &Path, path: &Path) -> Option<u64> {
    let is_here = path_key(path).starts_with(&path_key(top));
    is_here.then(|| Root::open(path).ok())??.id().ok()
}

/// A drive as it is now.
pub struct Volume {
    /// `C:\`
    top: PathBuf,
    number: Number,
    /// It cannot be reached now.
    pub is_offline: bool,
    base: Base,
    /// The folder that each folder is in.
    parents: Vec<u32>,
    flags: Vec<u16>,
    /// The names of folders that the file does not know, or not by this name.
    names: HashMap<u32, Vec<u8>>,
    /// When folders were changed, where that is not what the file says.
    times: HashMap<u32, u32>,
    /// The folders that the file does not know come after those in the file. These are their numbers on the
    /// drive, and their places by these numbers.
    ids: Vec<u64>,
    places: HashMap<u64, u32>,
    /// What is in the folders that are `REPLACED`.
    lists: HashMap<u32, List>,
    /// How much is in each folder. Nobody has needed it if it is not there.
    direct: OnceLock<Direct>,
    sums: OnceLock<Sums>,
    /// As it was before the last change.
    old_sums: Option<Sums>,
}

impl Volume {
    pub fn new(top: PathBuf, base: Base) -> Self {
        let parents = base.parents().to_vec();
        let flags = base.flags().iter().map(|flags| u16::from(*flags)).collect();
        Self {
            top,
            number: on_drive,
            is_offline: false,
            base,
            parents,
            flags,
            names: HashMap::new(),
            times: HashMap::new(),
            ids: vec![],
            places: HashMap::new(),
            lists: HashMap::new(),
            direct: OnceLock::new(),
            sums: OnceLock::new(),
            old_sums: None,
        }
    }

    /// For one whose folders have other numbers than those on the drive.
    pub fn with_numbers(self, number: Number) -> Self {
        Self { number, ..self }
    }

    /// The place of the folder with this number on the drive.
    pub fn place(&self, id: u64) -> Option<u32> {
        let known = self.base.ids().binary_search(&id).ok().map(|place| place as u32);
        known.or_else(|| self.places.get(&id).copied())
    }

    /// Whether the file knows it.
    pub fn is_in_file(&self, id: u64) -> bool {
        self.base.ids().binary_search(&id).is_ok()
    }

    fn id(&self, folder: u32) -> u64 {
        let ids = self.base.ids();
        let new = || self.ids.get(folder as usize - ids.len()).copied();
        ids.get(folder as usize).copied().or_else(new).unwrap_or_default()
    }

    /// What is in this folder, if that is not what the file says.
    pub fn list(&self, folder: u32) -> Option<&List> {
        self.lists.get(&folder)
    }

    /// The folders whose content is not what the file says, and what is in them.
    pub fn lists(&self) -> impl Iterator<Item = (u32, &List)> {
        self.lists.iter().map(|(folder, list)| (*folder, list))
    }

    /// One that does not exist is gone.
    fn flags(&self, folder: u32) -> u16 {
        self.flags.get(folder as usize).copied().unwrap_or(GONE)
    }

    /// What the file knows, first in main and then in other places. Not all of it is still true.
    pub fn parts(&self) -> [Part<'_>; 2] {
        [false, true].map(|is_other| self.base.part(is_other))
    }

    /// Whether something the file knows is still there.
    pub fn is_current(&self, folder: u32, what: What) -> bool {
        self.flags(folder) & REPLACED == 0 && self.is_there(folder, what)
    }

    /// The same for something in `lists`.
    pub fn is_there(&self, folder: u32, what: What) -> bool {
        let is_in_it = match what {
            What::File { .. } => true,
            // it may have been moved
            What::Folder(inner) => {
                self.parents.get(inner as usize) == Some(&folder) && self.flags(inner) & REMOVED == 0
            }
        };
        is_in_it && self.flags(folder) & GONE == 0
    }

    pub fn folder_time(&self, folder: u32) -> u32 {
        self.times.get(&folder).copied().unwrap_or_else(|| self.base.folder_time(folder))
    }

    /// Nothing for the one at the top.
    pub fn folder_name(&self, folder: u32) -> &[u8] {
        if let Some(name) = self.names.get(&folder) {
            return name;
        }
        let name = self.base.folder_name(folder);
        name.map_or(&[], |(part, name)| self.base.part(part == 1).name(name))
    }

    /// Where the name is in `parts`, if it is there.
    pub fn name_in_file(&self, folder: u32) -> Option<(usize, usize)> {
        if self.names.contains_key(&folder) { None } else { self.base.folder_name(folder) }
    }

    /// `C:\`
    pub fn top(&self) -> &Path {
        &self.top
    }

    /// The parts of its path, the last one first.
    pub fn top_parts(&self) -> impl Iterator<Item = &[u8]> {
        let top = self.top.as_os_str().as_encoded_bytes();
        top.strip_suffix(b"\\").unwrap_or(top).rsplit(|byte| *byte == b'\\')
    }

    /// The place of the folder at this path. The drive is asked, so this is not for many of them.
    pub fn folder_at(&self, path: &Path) -> Option<u32> {
        self.place((self.number)(&self.top, path)?)
    }

    /// How many there are. Those that are gone are among them.
    pub fn folders(&self) -> usize {
        self.parents.len()
    }

    /// Whether anybody knows what is in it.
    pub fn is_known(&self, folder: u32) -> bool {
        self.flags(folder) & u16::from(LINK | UNREAD) == 0
    }

    /// Whether it is in a place where programs keep their files.
    pub fn is_other(&self, folder: u32) -> bool {
        self.flags(folder) & u16::from(OTHER) != 0
    }

    /// The folders for which `is_one` says so, and all that are in one of them.
    pub fn with_inner(&self, is_one: impl Fn(u32) -> bool) -> Vec<bool> {
        const UNKNOWN: u8 = 0;
        const AHEAD: u8 = 1;
        const NO: u8 = 2;
        const YES: u8 = 3;
        let (mut answers, mut chain) = (vec![UNKNOWN; self.parents.len()], vec![]);
        for start in 0..self.parents.len() as u32 {
            let mut next = Some(start);
            let mut answer = NO;
            while let Some(folder) = next {
                let Some(known) = answers.get_mut(folder as usize) else { break };
                if *known != UNKNOWN {
                    // round in circles if it is still ahead
                    answer = if *known == YES { YES } else { NO };
                    break;
                }
                *known = AHEAD;
                chain.push(folder);
                next = self.parent(folder);
            }
            for folder in chain.drain(..).rev() {
                answer = if answer == YES || is_one(folder) { YES } else { NO };
                answers[folder as usize] = answer;
            }
        }
        answers.into_iter().map(|answer| answer == YES).collect()
    }

    /// The folder it is in; nothing for the one at the top.
    pub fn parent(&self, folder: u32) -> Option<u32> {
        self.parents.get(folder as usize).copied().filter(|parent| *parent != folder)
    }

    /// The folder and those it is in, up to the top.
    pub fn chain(&self, folder: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(folder), |folder| self.parent(*folder)).take(DEEPEST)
    }

    /// Which of them comes first when each is followed by those that are in it.
    pub fn compare_folders(&self, a: u32, b: u32) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        // only a damaged file has folders that are not below the one at the top
        let depth = |folder| {
            let (count, last) = (0..).zip(self.chain(folder)).last()?;
            self.parent(last).is_none().then_some(count)
        };
        let (depth_a, depth_b): (Option<usize>, Option<usize>) = (depth(a), depth(b));
        let (Some(depth_a), Some(depth_b)) = (depth_a, depth_b) else {
            return (depth_a.is_none(), a).cmp(&(depth_b.is_none(), b));
        };
        let up = |folder, count| self.chain(folder).nth(count).unwrap_or(folder);
        let (mut a, mut b) = (up(a, depth_a.saturating_sub(depth_b)), up(b, depth_b.saturating_sub(depth_a)));
        if a == b {
            return depth_a.cmp(&depth_b);
        }
        while let (Some(over_a), Some(over_b)) = (self.parent(a), self.parent(b))
            && over_a != over_b
        {
            (a, b) = (over_a, over_b);
        }
        names::compare(self.folder_name(a), self.folder_name(b)).then(a.cmp(&b))
    }

    /// Of a folder, or of something with this name in it.
    pub fn path(&self, folder: u32, name: Option<&[u8]>) -> Option<PathBuf> {
        let mut chain: Vec<u32> = self.chain(folder).collect();
        // the one at the top has no name
        chain.pop().filter(|top| self.parent(*top).is_none())?;
        let mut path = self.top.clone();
        for part in chain.into_iter().rev().map(|folder| self.folder_name(folder)).chain(name) {
            path.push(OsString::from_wide(&names::wide(part)));
        }
        Some(path)
    }

    /// The path of something in this folder as text. For millions of them, `path` would take too long. `parts` are
    /// those of this drive.
    pub fn text(&self, parts: &[Part; 2], folder: u32, name: &[u8]) -> Vec<u8> {
        let (mut chain, mut length) = ([&[][..]; 64], 0);
        let mut next = Some(folder);
        while let Some(folder) = next.filter(|_| length < chain.len()) {
            chain[length] = match self.name_in_file(folder) {
                Some((part, name)) => parts[part].name(name),
                None => self.folder_name(folder),
            };
            next = self.parent(folder);
            length += 1;
        }
        // hardly anything is that deep
        if next.is_some()
            && let Some(path) = self.path(folder, Some(name))
        {
            return path.into_os_string().into_encoded_bytes();
        }
        let top = self.top.as_os_str().as_encoded_bytes();
        let mut text = Vec::with_capacity(200);
        text.extend_from_slice(top.strip_suffix(b"\\").unwrap_or(top));
        // the one at the top has no name
        for part in chain[..length.saturating_sub(1)].iter().rev().chain([&name]) {
            text.push(b'\\');
            text.extend_from_slice(part);
        }
        text
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{BTreeSet, HashSet};
    use std::fs::{self, rename};
    use std::os::windows::fs::MetadataExt;
    use std::process::Command;
    use std::sync::Once;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::changes::Changes;
    use super::file::Stamp;
    use super::places::Places;
    use super::walk::walk;
    use super::*;
    use crate::query::find::{Known, Query, find};
    use crate::win::error_code;
    use crate::win::volume::Buffer;

    /// Path, size and time, and whether it is in another place; no size for folders.
    type All = BTreeSet<(PathBuf, Option<u64>, u32, bool)>;

    fn seconds(time: u64) -> u32 {
        (time / 10_000_000).saturating_sub(12_591_158_400) as u32
    }

    /// What is really there.
    fn expected(dir: &Path) -> All {
        let mut all = All::new();
        add_expected(dir, false, &mut all);
        all
    }

    fn add_expected(dir: &Path, is_other: bool, all: &mut All) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let (path, about) = (entry.path(), entry.metadata().unwrap());
            let is_dir = about.file_attributes() & 0x10 != 0;
            // the folder itself knows best when it was changed
            let about = if is_dir && about.is_dir() { fs::metadata(&path).unwrap() } else { about };
            let time = seconds(about.last_write_time());
            all.insert((path.clone(), (!is_dir).then_some(about.len()), time, is_other));
            if about.is_dir() {
                let is_built = || entry.file_name() == "target" && dir.join("Cargo.toml").exists();
                add_expected(&path, is_other || entry.file_name() == "node_modules" || is_built(), all);
            }
        }
    }

    /// Everything the index knows. Nothing may be in it twice.
    fn found(volume: &Volume) -> All {
        let (mut all, mut folders) = (All::new(), vec![]);
        // bytes, files and folders in each
        let mut sums: HashMap<PathBuf, (u64, u64, u64)> = HashMap::new();
        let mut add = |folder, name: &[u8], what| {
            let (size, time) = match what {
                What::File { size, time } => (Some(size), time),
                What::Folder(folder) => (None, volume.folder_time(folder)),
            };
            let path = volume.path(folder, Some(name)).unwrap();
            if let Some(path) = path.to_str() {
                assert_eq!(volume.text(&volume.parts(), folder, name), path.as_bytes());
            }
            let direct = sums.entry(path.parent().unwrap().into()).or_default();
            direct.1 += u64::from(size.is_some());
            direct.2 += u64::from(size.is_none());
            for above in path.ancestors().skip(1) {
                sums.entry(above.into()).or_default().0 += size.unwrap_or_default();
            }
            if let What::Folder(folder) = what {
                folders.push((folder, path.clone()));
            }
            assert!(all.insert((path.clone(), size, time, volume.is_other(folder))), "{path:?}");
        };
        for part in volume.parts() {
            for name in 0..part.names() {
                for (folder, what) in part.entries(name).filter_map(|i| part.entry(i)) {
                    if volume.is_current(folder, what) {
                        add(folder, part.name(name), what);
                    }
                }
            }
        }
        for (folder, list) in volume.lists() {
            for (name, what) in list.iter().filter(|(_, what)| volume.is_there(folder, *what)) {
                add(folder, name, what);
            }
        }
        volume.add_up();
        let known = volume.sums().unwrap();
        for (folder, path) in folders {
            let (files, inner) = known.children(folder);
            let expected = sums.get(&path).copied().unwrap_or_default();
            assert_eq!((known.size(folder), files, inner), expected, "{path:?}");
        }
        all
    }

    pub(crate) fn index(dir: &Path, places: &Places) -> Volume {
        static CLEAN: Once = Once::new();
        static COUNT: AtomicU32 = AtomicU32::new(0);
        // a file cannot be deleted while it is in use, so the next run does that
        let kept = std::env::temp_dir().join("whereleft-tests");
        CLEAN.call_once(|| {
            fs::create_dir_all(&kept).unwrap();
            for old in fs::read_dir(&kept).unwrap().flatten() {
                let _ = fs::remove_file(old.path());
            }
        });
        let tree = walk(&Root::open(dir).unwrap(), places, 4, false, &|_| true).unwrap().unwrap();
        let name = format!("{}-{}.idx", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let file = kept.join(name);
        Base::write(tree, Stamp::default(), &file).unwrap();
        Volume::new(dir.to_path_buf(), Base::open(&file).unwrap())
    }

    pub(crate) fn write(path: PathBuf, size: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; size]).unwrap();
    }

    fn sample() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        write(at("README.md"), 10);
        write(at("订单系统/README.md"), 20);
        write(at("订单系统/src/main.rs"), 0);
        write(at("订单系统/图片 🎉.png"), 70_000);
        write(at("web/node_modules/vite/README.md"), 30);
        write(at("web/node_modules/vite/index.js"), 40);
        fs::create_dir_all(at("empty/deeper")).unwrap();
        fs::write(dir.path().join(OsString::from_wide(&[0x61, 0xd800])), "").unwrap();
        fs::hard_link(at("README.md"), at("web/linked.md")).unwrap();
        // it takes no room
        let sparse = fs::File::create(at("huge.bin")).unwrap();
        let made = Command::new("fsutil").args(["sparse", "setflag"]).arg(at("huge.bin")).output().unwrap();
        assert!(made.status.success());
        sparse.set_len(5 << 30).unwrap();
        dir
    }

    pub(crate) fn usual() -> Places {
        let rules: Vec<String> = places::USUAL.iter().map(|rule| rule.to_string()).collect();
        Places::new(&rules, &[], &[], |_| true, |_| None)
    }

    #[test]
    fn the_index_knows_everything_that_is_there() {
        let dir = sample();
        let deep = (0..70).fold(dir.path().to_path_buf(), |dir, _| dir.join("d"));
        write(deep.join("a"), 1);
        let volume = index(dir.path(), &usual());
        let expected = expected(dir.path());
        assert_eq!(expected.len(), 87);
        assert!(expected.iter().any(|(_, size, ..)| *size == Some(5 << 30)));
        assert_eq!(found(&volume), expected);
    }

    #[test]
    fn files_of_programs_are_kept_apart() {
        let dir = sample();
        let volume = index(dir.path(), &usual());
        let names = |is_other: bool| {
            let part = volume.parts()[usize::from(is_other)];
            let names = (0..part.names()).map(|i| String::from_utf8_lossy(part.name(i)).into_owned());
            names.collect::<BTreeSet<_>>()
        };
        let [main, other] = [names(false), names(true)];
        assert!(main.contains("node_modules") && main.contains("README.md") && !main.contains("vite"));
        assert_eq!(other, ["README.md", "index.js", "vite"].map(String::from).into());
        let part = volume.parts()[0];
        let chinese: Vec<_> = part.han.iter().map(|i| part.name(*i as usize)).collect();
        assert_eq!(chinese.len(), 2);
        assert!(chinese.contains(&"订单系统".as_bytes()));
    }

    #[test]
    fn a_folder_that_was_moved_meanwhile_is_there_only_once() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path().join("a/b/c.txt"), 1);
        let mut tree =
            walk(&Root::open(dir.path()).unwrap(), &usual(), 1, false, &|_| true).unwrap().unwrap();
        let again = walk(&Root::open(dir.path()).unwrap(), &usual(), 1, false, &|_| true).unwrap().unwrap();
        // both have given the same numbers to the names
        tree.batches.extend(again.batches);
        let file = dir.path().join("1.idx");
        Base::write(tree, Stamp::default(), &file).unwrap();
        let volume = Volume::new(dir.path().to_path_buf(), Base::open(&file).unwrap());
        assert_eq!(found(&volume).len(), 3);
    }

    #[test]
    fn nothing_is_left_when_it_is_cancelled() {
        let dir = sample();
        let root = Root::open(dir.path()).unwrap();
        assert!(walk(&root, &usual(), 4, false, &|count| count < 5).unwrap().is_none());
    }

    /// A folder and its index, which follows what is done to it.
    struct World {
        dir: tempfile::TempDir,
        root: Root,
        places: Places,
        stamp: Stamp,
        changes: Changes,
        volume: Volume,
        seed: u64,
    }

    impl World {
        /// `None` on a drive without a journal.
        fn new() -> Option<Self> {
            let dir = sample();
            let (root, places) = (Root::open(dir.path()).unwrap(), usual());
            let journal = match root.journal() {
                // `ERROR_JOURNAL_NOT_ACTIVE`
                Err(error) if error_code(&error) == 1179 => return None,
                journal => journal.unwrap(),
            };
            let stamp = Stamp { serial: 0, journal: journal.id, usn: journal.next, places: places.mark() };
            let volume = index(dir.path(), &places);
            Some(Self { dir, root, places, stamp, changes: Changes::new(&stamp), volume, seed: 1 })
        }

        fn at(&self, path: &str) -> PathBuf {
            self.dir.path().join(path)
        }

        fn follow(&mut self) -> HashSet<u64> {
            self.changes.follow(&self.root, self.stamp.journal, &mut Buffer::default()).unwrap()
        }

        /// The index has to notice what has been done.
        fn check(&mut self, what: &str) {
            let dirs = self.follow();
            self.volume.update(&self.root, &self.places, dirs);
            assert_eq!(found(&self.volume), expected(self.dir.path()), "{what}");
        }

        fn random(&mut self, below: usize) -> usize {
            self.seed =
                self.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.seed >> 33) as usize % below
        }
    }

    #[test]
    fn the_index_follows_what_is_done_to_files() {
        let Some(mut world) = World::new() else { return };
        world.check("nothing");
        write(world.at("订单系统/new.txt"), 5);
        world.check("a new file");
        fs::write(world.at("订单系统/new.txt"), "longer than it was").unwrap();
        world.check("a file with another content");
        rename(world.at("订单系统/new.txt"), world.at("订单系统/newer.txt")).unwrap();
        world.check("another name");
        rename(world.at("订单系统/newer.txt"), world.at("web/newer.txt")).unwrap();
        world.check("another folder");
        fs::remove_file(world.at("web/newer.txt")).unwrap();
        world.check("one file less");
        write(world.at("web/node_modules/a.js"), 1);
        world.check("something in another place");
    }

    #[test]
    fn the_index_follows_what_is_done_to_folders() {
        let Some(mut world) = World::new() else { return };
        write(world.at("a/b/c/d.txt"), 1);
        world.check("new folders in each other");
        rename(world.at("a"), world.at("empty/a")).unwrap();
        world.check("a folder with others in it was moved");
        rename(world.at("empty/a"), world.at("empty/z")).unwrap();
        write(world.at("empty/z/new.txt"), 1);
        world.check("another name, and something new in it at once");
        rename(world.at("empty/z/b"), world.at("b")).unwrap();
        fs::remove_dir_all(world.at("empty")).unwrap();
        world.check("a part was saved from a folder that is gone");
        fs::create_dir(world.at("empty")).unwrap();
        write(world.at("empty/again.txt"), 1);
        world.check("the same name again");
        rename(world.at("web"), world.at("订单系统/web")).unwrap();
        rename(world.at("订单系统"), world.at("orders")).unwrap();
        world.check("a folder known from the file in another one with another name");
        rename(world.at("orders/web/node_modules"), world.at("orders/web/kept")).unwrap();
        world.check("no longer another place");
        rename(world.at("orders"), world.at("node_modules")).unwrap();
        world.check("another place now");
    }

    #[test]
    fn a_project_of_rust_makes_a_folder_another_place() {
        let Some(mut world) = World::new() else { return };
        write(world.at("tool/target/debug/tool.exe"), 1);
        world.check("only a name");
        write(world.at("tool/Cargo.toml"), 1);
        world.check("next to a project");
        fs::remove_file(world.at("tool/Cargo.toml")).unwrap();
        world.check("only a name again");
    }

    #[test]
    fn folders_come_from_outside_and_leave() {
        let Some(mut world) = World::new() else { return };
        let outside = tempfile::tempdir().unwrap();
        write(outside.path().join("in/deep/a.txt"), 1);
        rename(outside.path().join("in"), world.at("in")).unwrap();
        world.check("something came");
        rename(world.at("订单系统"), outside.path().join("out")).unwrap();
        world.check("something left");
        write(outside.path().join("out/while away.txt"), 1);
        rename(outside.path().join("out"), world.at("back")).unwrap();
        world.check("it is back");
    }

    #[test]
    fn it_does_not_matter_in_which_order_the_changes_are_heard_of() {
        let Some(mut world) = World::new() else { return };
        rename(world.at("web/node_modules"), world.at("empty/node_modules")).unwrap();
        write(world.at("empty/node_modules/vite/new.js"), 1);
        let dirs = world.follow();
        let ids = |path: &str| Root::open(&world.at(path)).unwrap().id().unwrap();
        for from in ["web", "empty/node_modules/vite", "empty"] {
            assert!(dirs.contains(&ids(from)), "{from}");
        }
        // the folder is gone for a while, and changed meanwhile
        for dir in ["web", "empty/node_modules/vite", "empty"].map(ids) {
            world.volume.update(&world.root, &world.places, HashSet::from([dir]));
        }
        world.volume.update(&world.root, &world.places, dirs);
        assert_eq!(found(&world.volume), expected(world.dir.path()));
    }

    #[test]
    fn after_thousands_of_changes_the_index_is_still_right() {
        const NAMES: [&str; 9] =
            ["a", "b", "c.txt", "README.md", "图片.png", "node_modules", "target", "Cargo.toml", "x y"];
        let Some(mut world) = World::new() else { return };
        // how often a file was written, a folder made, something moved or renamed, a file or a folder deleted
        let mut done = [0; 5];
        for round in 0..100 {
            let (mut all, mut dirs) = (vec![], vec![]);
            for i in 0..world.random(200) {
                // this takes longer than everything else
                if i % 10 == 0 {
                    all = Vec::from_iter(expected(world.dir.path()));
                    let folders = all.iter().filter(|(_, size, ..)| size.is_none());
                    dirs = Vec::from_iter(folders.map(|(path, ..)| path.clone()));
                    dirs.push(world.dir.path().to_path_buf());
                }
                let into = dirs[world.random(dirs.len())].join(NAMES[world.random(NAMES.len())]);
                let any = all[world.random(all.len())].0.clone();
                let kind = match world.random(if all.len() < 60 { 14 } else { 20 }) {
                    0..4 => 0,
                    4..9 => 1,
                    9..13 => 2,
                    13 => 3,
                    _ => 4,
                };
                let result = match kind {
                    0 => fs::write(&into, vec![b'x'; world.random(3_000)]),
                    1 => fs::create_dir(&into),
                    2 => rename(&any, &into),
                    3 => fs::remove_file(&any),
                    // the last one is the top
                    _ if dirs.len() > 1 => fs::remove_dir_all(&dirs[world.random(dirs.len() - 1)]),
                    _ => Ok(()),
                };
                // some of this is not possible
                done[kind] += usize::from(result.is_ok());
            }
            write(world.at("never empty"), round);
            let mut dirs: Vec<u64> = world.follow().into_iter().collect();
            dirs.sort_unstable();
            // not everything is heard of at once
            let some = dirs.split_off(world.random(dirs.len()));
            for dirs in [some, dirs] {
                world.volume.update(&world.root, &world.places, dirs.into_iter().collect());
            }
            assert_eq!(found(&world.volume), expected(world.dir.path()), "round {round}");
        }
        assert!(done.iter().all(|count| *count > 100), "{done:?}");
        // it can go on from the file and the folders that have changed since then
        let known = |id| world.volume.is_in_file(id);
        world.changes.keep(known);
        let file = world.at("changes");
        world.changes.save(&file, &world.stamp).unwrap();
        world.changes = Changes::load(&file, &world.stamp);
        let base = Base::open(world.volume.base.path()).unwrap();
        world.volume = Volume::new(world.dir.path().to_path_buf(), base);
        let dirs = world.changes.dirs.clone();
        world.volume.update(&world.root, &world.places, dirs);
        world.check("begun again");
    }

    #[test]
    fn a_damaged_file_does_no_harm() {
        let dir = sample();
        let tree = walk(&Root::open(dir.path()).unwrap(), &usual(), 1, false, &|_| true).unwrap().unwrap();
        let file = dir.path().join("1.idx");
        let stamp = Stamp { serial: 1, journal: 2, usn: 3, places: 4 };
        Base::write(tree, stamp, &file).unwrap();
        assert_eq!(Base::open(&file).unwrap().stamp, stamp);
        let good = fs::read(&file).unwrap();
        let open = |bytes: &[u8]| {
            fs::write(&file, bytes).unwrap();
            Base::open(&file).map(|base| Volume::new(dir.path().to_path_buf(), base))
        };
        for length in (0..good.len()).step_by(37) {
            assert!(open(&good[..length]).is_err(), "{length}");
        }
        let mut seed: u64 = 1;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % below
        };
        let mut opened = 0;
        for _ in 0..2_000 {
            let mut bytes = good.clone();
            for _ in 0..=random(3) {
                let at = random(bytes.len());
                bytes[at] = random(256) as u8;
            }
            let Ok(volume) = open(&bytes) else { continue };
            opened += 1;
            let _ = volume.with_inner(|folder| folder == 3);
            for text in ["empty:|child:a|size:>1 !path:b", "path:regex:m|parents:3 README"] {
                let query = Query { text: text.into(), ..Query::default() };
                let drives = [(&volume, &Known::default())];
                let _ = find(&drives, &query, 9, &|| false).map(|hits| hits.rows(&drives));
            }
            for part in volume.parts() {
                for name in 0..part.names() {
                    let _ = names::wide(part.name(name));
                    for (folder, what) in part.entries(name).filter_map(|i| part.entry(i)) {
                        let _ = (volume.is_current(folder, what), volume.path(folder, None));
                        let _ = (volume.place(folder.into()), part.name_of(folder as usize));
                        if let What::Folder(folder) = what {
                            let _ = (volume.path(folder, None), volume.flags(folder));
                        }
                    }
                }
            }
        }
        // it is about the content too, not only about what is checked first
        assert!(opened > 500, "{opened}");
    }
}
