//! Files that are there more than once.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::find::Column;
use super::parse::Same;
use crate::index::file::What;

/// The same number for everything that has all of this in common. Nothing for what does not count.
pub fn mark(same: &[Same], name: &[u8], what: What) -> Option<u64> {
    let mut mark = DefaultHasher::new();
    matches!(what, What::Folder(_)).hash(&mut mark);
    for same in same {
        match (same, what) {
            (Same::Name, _) => lower(name).hash(&mut mark),
            (Same::Stem, _) => {
                let end = name.iter().rposition(|byte| *byte == b'.').filter(|dot| *dot > 0);
                lower(&name[..end.unwrap_or(name.len())]).hash(&mut mark);
            }
            // a folder is as large as the only file in it, and empty files are all alike
            (Same::Size, What::Folder(_) | What::File { size: 0, .. }) => return None,
            (Same::Size, What::File { size, .. }) => size.hash(&mut mark),
            (Same::Time, What::File { time, .. }) => time.hash(&mut mark),
            (Same::Time, What::Folder(_)) => return None,
        }
    }
    Some(mark.finish())
}

fn lower(name: &[u8]) -> Vec<u8> {
    if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        String::from_utf8_lossy(name).to_lowercase().into_bytes()
    }
}

/// How to have them next to each other, if the user has not said how to sort them.
pub fn sort(same: &[Same]) -> Option<(Column, bool)> {
    let has = |wanted: Same| same.contains(&wanted);
    if has(Same::Size) {
        Some((Column::Size, true))
    } else if has(Same::Name) || has(Same::Stem) {
        Some((Column::Name, false))
    } else {
        has(Same::Time).then_some((Column::Time, true))
    }
}

/// The marks that more than one file has.
pub struct Twins(Vec<u64>);

impl Twins {
    pub fn new(mut marks: Vec<u64>) -> Self {
        marks.sort_unstable();
        let twins = marks.chunk_by(|a, b| a == b).filter(|same| same.len() > 1);
        Self(twins.map(|same| same[0]).collect())
    }

    pub fn have(&self, mark: u64) -> bool {
        self.0.binary_search(&mark).is_ok()
    }
}
