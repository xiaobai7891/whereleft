//! Every file on a drive, kept in a file that is read like memory.

pub mod file;
pub mod names;
pub mod places;
pub mod walk;

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use file::{Base, Part, What};
use places::Own;

/// What is known about a folder. The first ones are kept in the file.
pub const OTHER: u8 = 1;
/// `OTHER` because of itself, whatever it is in.
const OWN: u8 = 2;
/// In a main place because of itself.
const PINNED: u8 = 4;
/// It stands for a folder somewhere else, and seems empty.
const LINK: u8 = 8;
/// What the file says about its content is outdated.
pub const REPLACED: u16 = 1 << 8;
/// It has been deleted, or is in one that has been.
pub const GONE: u16 = 1 << 9;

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

/// A drive as it is now.
pub struct Volume {
    /// `C:\`
    top: PathBuf,
    base: Base,
    /// The folder that each folder is in.
    parents: Vec<u32>,
    flags: Vec<u16>,
    /// The names of folders that the file does not know, or not by this name.
    names: HashMap<u32, Vec<u8>>,
}

impl Volume {
    pub fn new(top: PathBuf, base: Base) -> Self {
        let parents = base.parents().to_vec();
        let flags = base.flags().iter().map(|flags| u16::from(*flags)).collect();
        Self { top, base, parents, flags, names: HashMap::new() }
    }

    /// One that does not exist is gone.
    pub fn flags(&self, folder: u32) -> u16 {
        self.flags.get(folder as usize).copied().unwrap_or(GONE)
    }

    /// What the file knows, first in main and then in other places. Not all of it is still true.
    pub fn parts(&self) -> [Part<'_>; 2] {
        [false, true].map(|is_other| self.base.part(is_other))
    }

    /// Whether something the file knows is still there.
    pub fn is_current(&self, folder: u32, _what: What) -> bool {
        self.flags(folder) & (REPLACED | GONE) == 0
    }

    pub fn folder_name(&self, folder: u32) -> &[u8] {
        self.names.get(&folder).map_or_else(|| self.base.folder_name(folder), Vec::as_slice)
    }

    /// The folder it is in; nothing for the one at the top.
    pub fn parent(&self, folder: u32) -> Option<u32> {
        self.parents.get(folder as usize).copied().filter(|parent| *parent != folder)
    }

    /// The folder and those it is in, up to the top.
    pub fn chain(&self, folder: u32) -> impl Iterator<Item = u32> {
        std::iter::successors(Some(folder), |folder| self.parent(*folder)).take(DEEPEST)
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
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::os::windows::fs::MetadataExt;
    use std::path::Path;
    use std::process::Command;

    use super::file::Stamp;
    use super::places::Places;
    use super::walk::walk;
    use super::*;
    use crate::win::volume::Root;

    /// Path, size and time; no size for folders.
    type All = BTreeSet<(PathBuf, Option<u64>, u32)>;

    fn seconds(time: u64) -> u32 {
        (time / 10_000_000).saturating_sub(12_591_158_400) as u32
    }

    /// What is really there.
    fn expected(dir: &Path) -> All {
        let mut all = All::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let about = entry.metadata().unwrap();
            let is_dir = about.file_attributes() & 0x10 != 0;
            let time = if is_dir { 0 } else { seconds(about.last_write_time()) };
            all.insert((entry.path(), (!is_dir).then_some(about.len()), time));
            if about.is_dir() {
                all.extend(expected(&entry.path()));
            }
        }
        all
    }

    /// Everything the index knows. Nothing may be in it twice.
    fn found(volume: &Volume) -> All {
        let mut all = All::new();
        for part in volume.parts() {
            for name in 0..part.names() {
                for (folder, what) in part.entries(name).filter_map(|i| part.entry(i)) {
                    if !volume.is_current(folder, what) {
                        continue;
                    }
                    let (size, time) = match what {
                        What::File { size, time } => (Some(size), time),
                        What::Folder(_) => (None, 0),
                    };
                    let path = volume.path(folder, Some(part.name(name))).unwrap();
                    assert!(all.insert((path, size, time)));
                }
            }
        }
        all
    }

    fn index(dir: &Path, places: &Places) -> Volume {
        let kept = tempfile::tempdir().unwrap().keep();
        let tree = walk(&Root::open(dir).unwrap(), places, 4, &|_| true).unwrap().unwrap();
        let file = kept.join("1.idx");
        Base::write(tree, Stamp::default(), &file).unwrap();
        Volume::new(dir.to_path_buf(), Base::open(&file).unwrap())
    }

    fn write(path: PathBuf, size: usize) {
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

    fn usual() -> Places {
        let rules: Vec<String> = places::USUAL.iter().map(|rule| rule.to_string()).collect();
        Places::new(&rules, &[], &[], |_| None)
    }

    #[test]
    fn the_index_knows_everything_that_is_there() {
        let dir = sample();
        let volume = index(dir.path(), &usual());
        let expected = expected(dir.path());
        assert_eq!(expected.len(), 16);
        assert!(expected.iter().any(|(_, size, _)| *size == Some(5 << 30)));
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
        let mut tree = walk(&Root::open(dir.path()).unwrap(), &usual(), 1, &|_| true).unwrap().unwrap();
        let again = walk(&Root::open(dir.path()).unwrap(), &usual(), 1, &|_| true).unwrap().unwrap();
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
        assert!(walk(&root, &usual(), 4, &|count| count < 5).unwrap().is_none());
    }

    #[test]
    fn a_damaged_file_does_no_harm() {
        let dir = sample();
        let tree = walk(&Root::open(dir.path()).unwrap(), &usual(), 1, &|_| true).unwrap().unwrap();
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
            for part in volume.parts() {
                for name in 0..part.names() {
                    let _ = names::wide(part.name(name));
                    for (folder, what) in part.entries(name).filter_map(|i| part.entry(i)) {
                        let _ = (volume.is_current(folder, what), volume.path(folder, None));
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
