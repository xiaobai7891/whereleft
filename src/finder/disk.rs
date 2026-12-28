//! A drive, its index, and what has changed on it since that was written.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Rules;
use super::build::prefix;
use crate::history::path_key;
use crate::index::Volume;
use crate::index::changes::{Changes, is_lost};
use crate::index::file::{Base, Stamp};
use crate::index::places::Places;
use crate::query::find::Known;
use crate::searched::Searched;
use crate::win::error_code;
use crate::win::time::now_ms;
use crate::win::volume::{Buffer, Drive, Root};

/// With changes in more folders than this it is better to write the index anew.
const MOST_CHANGES: usize = 20_000;
/// So many folders are looked at before others get their turn.
const AT_ONCE: usize = 300;

pub struct Disk {
    pub drive: Drive,
    pub top: PathBuf,
    rules: Rules,
    pub places: Arc<Places>,
    index: Option<Index>,
    /// Nobody knows what has changed since the index was written, or it is too much.
    is_lost: bool,
    /// The number of the error that has kept us from writing one.
    pub trouble: Option<u32>,
}

struct Index {
    file: PathBuf,
    stamp: Stamp,
    bytes: u64,
    changes: Changes,
    /// Only while it is in use.
    loaded: Option<Loaded>,
}

struct Loaded {
    volume: Volume,
    known: Known,
    /// How many folders there were when `known` was made, and when that was.
    known_for: Option<(usize, Instant)>,
    /// The folders that have to be looked at again.
    todo: Vec<u64>,
}

impl Index {
    fn open(file: PathBuf, drive: Drive) -> io::Result<Self> {
        let stamp = Base::open(&file)?.stamp;
        if stamp.serial != drive.serial {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = file.metadata()?.len();
        let changes = Changes::load(&file.with_extension("changes"), &stamp);
        Ok(Self { file, stamp, bytes, changes, loaded: None })
    }

    /// Forgets folders that the index does not know. They are found in those that it knows.
    fn tidy(&mut self) {
        match &self.loaded {
            Some(loaded) => self.changes.keep(|id| loaded.volume.is_in_file(id)),
            None => {
                let Ok(base) = Base::open(&self.file) else { return };
                self.changes.keep(|id| base.ids().binary_search(&id).is_ok());
            }
        }
    }
}

fn places(rules: &Rules, top: &Path) -> Arc<Places> {
    let is_here = |path: &Path| path_key(path).starts_with(&path_key(top));
    let number = |path: &Path| Root::open(path).and_then(|folder| folder.id()).ok();
    Arc::new(Places::new(&rules.other, &rules.main, &rules.skipped, is_here, number))
}

impl Disk {
    /// `dir` is where the indexes are. Those of this drive that are of no use any more are deleted.
    pub fn new(drive: Drive, top: PathBuf, dir: &Path, rules: &Rules) -> Self {
        let mut files: Vec<PathBuf> =
            fs::read_dir(dir).into_iter().flatten().flatten().map(|file| file.path()).collect();
        let is_ours = |file: &PathBuf| {
            file.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&prefix(drive)))
        };
        files.retain(is_ours);
        // the later one was written, the later it comes
        files.sort_unstable();
        let written = files.iter().rev().filter(|file| file.extension().is_some_and(|kind| kind == "idx"));
        let index = written.cloned().find_map(|file| Index::open(file, drive).ok());
        let kept = index.as_ref().map(|index| index.file.with_extension(""));
        for file in files.iter().filter(|file| Some(file.with_extension("")) != kept) {
            let _ = fs::remove_file(file);
        }
        let (places, rules) = (places(rules, &top), rules.clone());
        Self { drive, top, rules, places, index, is_lost: false, trouble: None }
    }

    pub fn set_rules(&mut self, rules: &Rules) {
        self.rules = rules.clone();
        self.find_places();
    }

    /// Other folders can be at the paths of the rules by now.
    pub fn find_places(&mut self) {
        self.places = places(&self.rules, &self.top);
    }

    /// The index in this file is the one that counts from now on.
    pub fn take(&mut self, file: PathBuf) {
        let is_loaded = self.loaded().is_some();
        match Index::open(file, self.drive) {
            Ok(index) => {
                // Windows does not delete a file while it is in use
                if let Some(before) = self.index.replace(index).map(|before| before.file) {
                    let _ = fs::remove_file(before.with_extension("changes"));
                    let _ = fs::remove_file(before);
                }
                (self.is_lost, self.trouble) = (false, None);
            }
            Err(error) => self.trouble = Some(error_code(&error)),
        }
        if is_loaded {
            self.load();
        }
    }

    pub fn has_index(&self) -> bool {
        self.index.is_some()
    }

    pub fn bytes(&self) -> u64 {
        self.index.as_ref().map_or(0, |index| index.bytes)
    }

    /// Whether the index has to be written, or written anew.
    pub fn is_outdated(&self) -> bool {
        let is_good = |index: &Index| !self.is_lost && index.stamp.places == self.places.mark();
        !self.index.as_ref().is_some_and(is_good)
    }

    /// The index is to be written anew, even if that did not work before.
    pub fn give_up(&mut self) {
        (self.is_lost, self.trouble) = (true, None);
    }

    pub fn contains(&self, path: &Path) -> bool {
        path_key(path).starts_with(&path_key(&self.top))
    }

    /// Makes it ready for use. Everything that has changed since it was written has to be looked at again.
    pub fn load(&mut self) {
        let Some(index) = self.index.as_mut().filter(|index| index.loaded.is_none()) else { return };
        match Base::open(&index.file) {
            Ok(base) => {
                let volume = Volume::new(self.top.clone(), base);
                let todo = index.changes.dirs.iter().copied().collect();
                index.loaded = Some(Loaded { volume, known: Known::default(), known_for: None, todo });
            }
            Err(_) => self.index = None,
        }
    }

    /// Gives the memory back.
    pub fn release(&mut self) {
        if let Some(index) = &mut self.index {
            index.loaded = None;
        }
    }

    fn loaded(&self) -> Option<&Loaded> {
        self.index.as_ref()?.loaded.as_ref()
    }

    fn loaded_mut(&mut self) -> Option<&mut Loaded> {
        self.index.as_mut()?.loaded.as_mut()
    }

    pub fn volume(&self) -> Option<(&Volume, &Known)> {
        self.loaded().map(|loaded| (&loaded.volume, &loaded.known))
    }

    /// Asks the drive where something has changed.
    pub fn look(&mut self, buffer: &mut Buffer) {
        let Some(index) = self.index.as_mut().filter(|_| !self.is_lost) else { return };
        let journal = index.stamp.journal;
        match Root::open(&self.top).and_then(|root| index.changes.follow(&root, journal, buffer)) {
            Ok(dirs) => {
                if let Some(loaded) = &mut index.loaded {
                    loaded.todo.extend(dirs);
                }
                if index.changes.dirs.len() > MOST_CHANGES {
                    index.tidy();
                    self.is_lost = index.changes.dirs.len() > MOST_CHANGES;
                }
            }
            // after any other error the drive is only out of reach for now
            Err(error) => self.is_lost = is_lost(&error),
        }
    }

    pub fn has_todo(&self) -> bool {
        self.loaded().is_some_and(|loaded| !loaded.todo.is_empty())
    }

    /// Looks into some of the folders in which something has changed.
    pub fn catch_up(&mut self) {
        self.find_places();
        let (places, top) = (self.places.clone(), self.top.clone());
        let Some(loaded) = self.loaded_mut() else { return };
        let start = loaded.todo.len().saturating_sub(AT_ONCE);
        let dirs: HashSet<u64> = loaded.todo.drain(start..).collect();
        if let Ok(root) = Root::open(&top) {
            loaded.volume.update(&root, &places, dirs);
        }
    }

    /// Finds out where the projects of the user and the files that were opened before are, if that is not known
    /// or has changed.
    pub fn learn(&mut self, projects: &[PathBuf], searched: &Searched, has_changed: bool) {
        /// Folders are added all the time.
        const OFTEN: Duration = Duration::from_secs(10);
        let Some(loaded) = self.loaded_mut() else { return };
        let folders = loaded.volume.folders();
        match loaded.known_for.filter(|_| !has_changed) {
            None => loaded.known = Known::new(&loaded.volume, projects, searched.weights(now_ms())),
            Some((before, when)) if before == folders || when.elapsed() < OFTEN => return,
            Some(_) => loaded.known.follow(&loaded.volume),
        }
        loaded.known_for = Some((folders, Instant::now()));
    }

    /// Without this the journal has to tell everything again after the next start.
    pub fn save(&mut self) {
        if let Some(index) = &mut self.index {
            index.tidy();
            let _ = index.changes.save(&index.file.with_extension("changes"), &index.stamp);
        }
    }
}
