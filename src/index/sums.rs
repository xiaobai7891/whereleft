//! How much is in each folder.

use super::file::What;
use super::live::List;
use super::{GONE, PARTIAL, REPLACED, Volume};

/// The files right in each folder.
#[derive(Default)]
pub struct Direct {
    sizes: Vec<u64>,
    files: Vec<u32>,
}

impl Direct {
    fn add(&mut self, folder: u32, what: What) {
        if let What::File { size, .. } = what
            && let Some(sum) = self.sizes.get_mut(folder as usize)
        {
            *sum = sum.saturating_add(size);
            self.files[folder as usize] += 1;
        }
    }

    /// This is what is in the folder now.
    pub fn set(&mut self, folder: u32, list: &List) {
        let count = self.sizes.len().max(folder as usize + 1);
        self.sizes.resize(count, 0);
        self.files.resize(count, 0);
        (self.sizes[folder as usize], self.files[folder as usize]) = (0, 0);
        list.iter().for_each(|(_, what)| self.add(folder, what));
    }
}

/// With everything that is in the folders below.
pub struct Sums {
    sizes: Vec<u64>,
    /// These are only the ones right in it.
    files: Vec<u32>,
    folders: Vec<u32>,
}

impl Sums {
    /// In bytes.
    pub fn size(&self, folder: u32) -> u64 {
        self.sizes.get(folder as usize).copied().unwrap_or_default()
    }

    /// How many files and how many folders are right in it.
    pub fn children(&self, folder: u32) -> (u64, u64) {
        let count = |list: &[u32]| list.get(folder as usize).copied().unwrap_or_default().into();
        (count(&self.files), count(&self.folders))
    }
}

impl Volume {
    /// If somebody has added it up since the last change.
    pub fn sums(&self) -> Option<&Sums> {
        self.sums.get()
    }

    /// How large a folder is, or was a moment ago.
    pub fn size(&self, folder: u32) -> Option<u64> {
        self.sums.get().or(self.old_sums.as_ref()).map(|sums| sums.size(folder))
    }

    pub fn add_up(&self) {
        self.sums.get_or_init(|| self.sum(self.direct.get_or_init(|| self.count())));
    }

    fn count(&self) -> Direct {
        let count = self.folders();
        let mut direct = Direct { sizes: vec![0; count], files: vec![0; count] };
        for part in self.parts() {
            for (folder, what) in part.all() {
                if self.flags(folder) & REPLACED == 0 {
                    direct.add(folder, what);
                }
            }
        }
        self.lists().for_each(|(folder, list)| direct.set(folder, list));
        direct
    }

    fn sum(&self, direct: &Direct) -> Sums {
        let count = self.folders();
        let (mut sizes, mut files) = (direct.sizes.clone(), direct.files.clone());
        sizes.resize(count, 0);
        files.resize(count, 0);
        let is_there = |folder: &u32| self.flags(*folder) & GONE == 0;
        let mut folders = vec![0; count];
        for parent in (0..count as u32).filter(is_there).filter_map(|folder| self.parent(folder)) {
            if let Some(count) = folders.get_mut(parent as usize) {
                *count += 1;
            }
        }
        // a folder comes after all that are in it. In a damaged file some may be in each other, and are left out
        let mut missing = folders.clone();
        // what is left out is still there
        for (folder, count) in (0..).zip(&mut folders) {
            *count += u32::from(self.flags(folder) & u16::from(PARTIAL) != 0);
        }
        let mut ready: Vec<u32> =
            (0..count as u32).filter(|folder| missing[*folder as usize] == 0 && is_there(folder)).collect();
        while let Some(folder) = ready.pop() {
            let Some(parent) = self.parent(folder).filter(|parent| (*parent as usize) < count) else {
                continue;
            };
            sizes[parent as usize] = sizes[parent as usize].saturating_add(sizes[folder as usize]);
            missing[parent as usize] -= 1;
            if missing[parent as usize] == 0 {
                ready.push(parent);
            }
        }
        Sums { sizes, files, folders }
    }
}
