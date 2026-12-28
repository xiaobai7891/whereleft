//! In which folders something has changed since the index was written. That is all that has to be remembered,
//! and it takes next to nothing.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use super::file::Stamp;
use crate::storage::write_atomic;
use crate::win::error_code;
use crate::win::volume::{Buffer, Root};

const MARK: u64 = u64::from_le_bytes(*b"wlchang1");
/// `ERROR_INVALID_PARAMETER`: the journal is another one now, or no longer goes back so far.
const ANOTHER: u32 = 87;

pub struct Changes {
    /// The numbers of the folders on the drive.
    pub dirs: HashSet<u64>,
    /// Where to go on reading the journal.
    pub usn: i64,
}

impl Changes {
    /// Nothing has changed since the index was written.
    pub fn new(stamp: &Stamp) -> Self {
        Self { dirs: HashSet::new(), usn: stamp.usn }
    }

    /// What was saved for the index with this stamp. Without it the journal tells everything again.
    pub fn load(path: &Path, stamp: &Stamp) -> Self {
        fs::read(path).ok().and_then(|bytes| Self::read(&bytes, stamp)).unwrap_or_else(|| Self::new(stamp))
    }

    fn read(bytes: &[u8], stamp: &Stamp) -> Option<Self> {
        let (words, []) = bytes.as_chunks() else { return None };
        let words: Vec<u64> = words.iter().map(|word| u64::from_le_bytes(*word)).collect();
        let (head, dirs) = words.split_first_chunk()?;
        let [mark, journal, written, usn, count] = *head;
        let is_same = (mark, journal, written) == (MARK, stamp.journal, stamp.usn as u64);
        (is_same && count == dirs.len() as u64)
            .then(|| Self { dirs: dirs.iter().copied().collect(), usn: usn as i64 })
    }

    pub fn save(&self, path: &Path, stamp: &Stamp) -> io::Result<()> {
        let head = [MARK, stamp.journal, stamp.usn as u64, self.usn as u64, self.dirs.len() as u64];
        let words = head.iter().chain(&self.dirs);
        write_atomic(path, &words.flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>())
    }

    /// Reads on in the journal of the drive. Returns the folders in which something has changed since the last
    /// time. After an error nobody knows, and the index has to be written anew.
    pub fn follow(&mut self, root: &Root, journal: u64, buffer: &mut Buffer) -> io::Result<HashSet<u64>> {
        let now = root.journal()?;
        if now.id != journal || !(now.first..=now.next).contains(&self.usn) {
            return Err(io::Error::from_raw_os_error(ANOTHER as i32));
        }
        let mut dirs = HashSet::new();
        self.usn = root.changes(&now, self.usn, buffer, |dir| {
            dirs.insert(dir);
        })?;
        self.dirs.extend(&dirs);
        Ok(dirs)
    }

    /// Forgets the others.
    pub fn keep(&mut self, is_wanted: impl Fn(u64) -> bool) {
        self.dirs.retain(|dir| is_wanted(*dir));
    }
}

/// Whether the error means that the journal does not go back far enough, or is another one.
pub fn is_lost(error: &io::Error) -> bool {
    const DELETE_IN_PROGRESS: u32 = 1178;
    const NOT_ACTIVE: u32 = 1179;
    const ENTRY_DELETED: u32 = 1181;
    matches!(error_code(error), ANOTHER | DELETE_IN_PROGRESS | NOT_ACTIVE | ENTRY_DELETED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_changed_is_kept_for_the_same_index_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("changes");
        let stamp = Stamp { serial: 1, journal: 2, usn: 3, places: 4 };
        let changes = Changes { dirs: [5, 6, 7].into(), usn: 99 };
        changes.save(&file, &stamp).unwrap();
        let load = |stamp: Stamp| {
            let changes = Changes::load(&file, &stamp);
            (changes.dirs.len(), changes.usn)
        };
        assert_eq!(load(stamp), (3, 99));
        assert_eq!(load(Stamp { usn: 4, ..stamp }), (0, 4));
        assert_eq!(load(Stamp { journal: 4, ..stamp }), (0, 3));
        let good = fs::read(&file).unwrap();
        for length in 0..good.len() {
            fs::write(&file, &good[..length]).unwrap();
            assert_eq!(load(stamp), (0, 3), "{length}");
        }
        fs::remove_file(&file).unwrap();
        assert_eq!(load(stamp), (0, 3));
    }

    #[test]
    fn it_is_noticed_when_the_journal_is_another_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::open(dir.path()).unwrap();
        let Ok(journal) = root.journal() else { return };
        let lost = |journal: u64, usn| {
            let mut changes = Changes { dirs: HashSet::new(), usn };
            changes.follow(&root, journal, &mut Buffer::default()).is_err_and(|error| is_lost(&error))
        };
        assert!(!lost(journal.id, journal.next));
        assert!(lost(journal.id + 1, journal.next));
        assert!(lost(journal.id, i64::MAX));
        // Windows takes 0 for the beginning, wherever that is now
        if journal.first > 0 {
            assert!(lost(journal.id, 0) && lost(journal.id, 1));
        }
    }
}
