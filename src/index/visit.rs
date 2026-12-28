//! Looks into every folder of a place that keeps no journal: a stick, or a folder on the network. There the numbers
//! of folders can be missing or change, so each gets one from the names that lead to it.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::names;
use super::walk::{Folders, Item, Listing};
use crate::history::path_key;
use crate::win::volume::{Buffer, Found, seconds};

/// The number of the folder at the top.
const TOP: u64 = 1;
/// So many folders are in each other at most. On the network they can go round in circles.
const DEEPEST: u32 = 100;

pub struct Visit(PathBuf);

impl Visit {
    pub fn new(top: &Path) -> Self {
        Self(top.into())
    }

    fn read(&self, id: u64, way: &Way, listing: &mut Listing) -> io::Result<()> {
        const DIRECTORY: u32 = 0x10;
        listing.clear();
        let mut known = HashSet::new();
        for entry in fs::read_dir(&way.path)? {
            let entry = entry?;
            // Windows has told that together with the name
            let (name, about) = (entry.file_name(), entry.metadata()?);
            let is_dir = about.file_attributes() & DIRECTORY != 0;
            let mut inner = 0;
            if is_dir {
                inner = hash(id, name.to_string_lossy().to_lowercase().as_bytes());
                // on the network there can be two that only differ in case
                if !known.insert(inner) {
                    inner = hash(!id, name.as_encoded_bytes());
                }
            }
            listing.add(Found {
                name: &name.encode_wide().collect::<Vec<_>>(),
                id: inner,
                is_dir,
                is_link: about.file_type().is_symlink(),
                size: about.len(),
                time: seconds(about.last_write_time() as i64),
            });
        }
        listing.time = way.time;
        Ok(())
    }
}

/// How to get to a folder.
pub struct Way {
    path: PathBuf,
    /// When it was changed.
    time: u32,
    depth: u32,
}

impl Folders for Visit {
    type Way = Way;

    fn top(&self) -> io::Result<(u64, Way)> {
        fs::read_dir(&self.0)?;
        Ok((TOP, Way { path: self.0.clone(), time: 0, depth: 0 }))
    }

    fn look_into(&self, id: u64, way: &Way, listing: &mut Listing, _: &mut Buffer) -> io::Result<bool> {
        if way.depth == DEEPEST {
            return Ok(false);
        }
        match self.read(id, way, listing) {
            Ok(()) => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
            Err(_) => {}
        }
        // either only this one is gone, or all of them
        fs::read_dir(&self.0)?;
        Ok(self.read(id, way, listing).is_ok())
    }

    fn way_to(&self, item: &Item, name: &[u8], way: &Way) -> Way {
        let path = way.path.join(OsString::from_wide(&names::wide(name)));
        Way { path, time: item.time, depth: way.depth + 1 }
    }
}

/// The same everywhere and always, because it is written into files.
pub fn hash(start: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x100_0000_01b3;
    let start = (start ^ 0xcbf2_9ce4_8422_2325).wrapping_mul(PRIME);
    bytes.iter().fold(start, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(PRIME))
}

/// The folders that lead from the one at the top to this one. Nothing if it is not in there. The drive is not asked.
fn steps(top: &Path, path: &Path) -> Option<String> {
    let (top, path) = (path_key(top), path_key(path));
    let rest = path.strip_prefix(top.trim_end_matches('\\'))?;
    (rest.is_empty() || rest.starts_with('\\')).then(|| rest.trim_matches('\\').to_string())
}

pub fn contains(top: &Path, path: &Path) -> bool {
    steps(top, path).is_some()
}

/// The number that the folder at this path has, if there is one.
pub fn number(top: &Path, path: &Path) -> Option<u64> {
    let steps = steps(top, path)?;
    Some(steps.split('\\').filter(|step| !step.is_empty()).fold(TOP, |id, step| hash(id, step.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Volume;
    use crate::index::file::{Base, Stamp, What};
    use crate::index::places::Places;
    use crate::index::walk::walk;

    fn write(dir: &Path, path: &str) {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "12345").unwrap();
    }

    /// Everything the index knows, by path, with the size of files.
    fn all(volume: &Volume) -> Vec<(PathBuf, Option<u64>, u32)> {
        let mut all = vec![];
        for part in volume.parts() {
            for i in 0.. {
                let Some((folder, what)) = part.entry(i) else { break };
                let path = volume.path(folder, Some(part.name(part.name_of(i)))).unwrap();
                all.push(match what {
                    What::File { size, time } => (path, Some(size), time),
                    What::Folder(folder) => (path, None, volume.folder_time(folder)),
                });
            }
        }
        all.sort_unstable();
        all
    }

    fn volume(dir: &Path, home: &Path, is_visit: bool) -> Volume {
        let places = |number: &dyn Fn(&Path) -> Option<u64>| {
            let skipped = [dir.join("private")];
            Places::new(&["node_modules".into()], &[], &skipped, |path| contains(dir, path), number)
        };
        let root = crate::win::volume::Root::open(dir).unwrap();
        let on_drive = |path: &Path| crate::win::volume::Root::open(path).ok()?.id().ok();
        let tree = if is_visit {
            walk(&Visit::new(dir), &places(&|path| number(dir, path)), 4, false, &|_| true)
        } else {
            walk(&root, &places(&on_drive), 4, false, &|_| true)
        };
        let file = home.join(format!("{is_visit}.idx"));
        Base::write(tree.unwrap().unwrap(), Stamp::default(), &file).unwrap();
        let volume = Volume::new(dir.into(), Base::open(&file).unwrap());
        if is_visit { volume.with_numbers(number) } else { volume }
    }

    #[test]
    fn it_finds_the_same_as_on_a_drive_with_a_journal() {
        let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for i in 0..40 {
            write(dir.path(), &format!("订单/{}/{i}/a😀 b.txt", i % 7));
        }
        for path in ["web/node_modules/x.js", "private/secret.txt", "top.txt"] {
            write(dir.path(), path);
        }
        fs::create_dir(dir.path().join("empty")).unwrap();
        // it must not go round in circles
        let link = dir.path().join("web/again");
        let is_linked = std::os::windows::fs::symlink_dir(dir.path(), &link).is_ok();
        let [drive, visit] = [false, true].map(|is_visit| volume(dir.path(), home.path(), is_visit));
        assert_eq!(all(&visit), all(&drive));
        assert_eq!(all(&visit).len(), 40 + 40 + 7 + 1 + 5 + usize::from(is_linked));
        for path in ["", "订单", "订单/3/10", "web/node_modules", "WEB"] {
            let folders = [&drive, &visit].map(|volume| {
                let folder = volume.folder_at(&dir.path().join(path)).unwrap();
                (volume.path(folder, None), volume.is_other(folder))
            });
            assert_eq!(folders[0], folders[1], "{path}");
        }
        assert_eq!(visit.folder_at(&dir.path().join("missing")), None);
        assert_eq!(visit.folder_at(home.path()), None);
    }

    #[test]
    fn an_index_is_only_complete_if_the_place_is_still_there() {
        let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (here, away) = (dir.path().join("stick"), home.path().join("stick"));
        (0..50).for_each(|i| write(&here, &format!("{i}/{i}/a.txt")));
        let visit = Visit::new(&here);
        let pull = |count: u64| {
            if count > 60 {
                let _ = fs::rename(&here, &away);
            }
            true
        };
        assert!(walk(&visit, &Places::default(), 1, false, &pull).is_err());
        assert!(walk(&visit, &Places::default(), 1, false, &|_| true).is_err());
        // a folder that is deleted meanwhile is no reason to give up
        let delete = |count: u64| {
            if count > 60 {
                let _ = fs::remove_dir_all(away.join("0"));
            }
            true
        };
        assert!(walk(&Visit::new(&away), &Places::default(), 1, false, &delete).unwrap().is_some());
    }

    #[test]
    fn a_folder_has_the_same_number_however_it_is_written() {
        let share = Path::new(r"\\nas\Share");
        let one = number(share, Path::new(r"\\NAS\share\Docs\a")).unwrap();
        assert_eq!(number(share, Path::new("//nas/share/docs/A/")), Some(one));
        assert_eq!(number(share, share), Some(TOP));
        assert_eq!(number(share, Path::new(r"\\nas\share2\docs")), None);
        assert_eq!(number(Path::new(r"E:\"), Path::new(r"e:\")), Some(TOP));
        assert_ne!(
            number(Path::new(r"E:\"), Path::new(r"E:\a\b")),
            number(Path::new(r"E:\"), Path::new(r"E:\ab"))
        );
        // it is in files that are already there
        assert_eq!(hash(TOP, b"docs"), 4_061_182_087_586_280_675);
    }
}
