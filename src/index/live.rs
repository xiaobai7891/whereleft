//! Keeps what is known about a drive up to date. Folders in which something has changed are listed again, and
//! the new lists take the place of what is in the file.

use std::collections::HashSet;

use super::file::What;
use super::places::Places;
use super::walk::{Item, Listing};
use super::{GONE, LINK, OTHER, OWN, PARTIAL, PINNED, REMOVED, REPLACED, UNREAD, Volume, flags_for};
use crate::query::scan::GAP;
use crate::win::volume::{Buffer, Root};

/// These are only used while something is worked out. The folder was listed again, and it was in such a list.
const TOUCHED: u16 = 1 << 11;
const SEEN: u16 = 1 << 12;
/// It is worked out whether it is gone, or is about to be.
const DONE: u16 = 1 << 13;
const AHEAD: u16 = 1 << 14;
/// What a folder has because of itself.
const ITS_OWN: u16 = (OWN | PINNED | LINK) as u16;
/// What a folder has because of the one it is in.
const INHERITED: u16 = GONE | OTHER as u16;

/// What is in a folder now.
#[derive(Debug, Default)]
pub struct List {
    /// The names with gaps around them, as in `Part::text`.
    text: Vec<u8>,
    /// Where each name begins, and what has it.
    items: Vec<(u32, What)>,
}

impl List {
    fn push(&mut self, name: &[u8], what: What) {
        if self.text.is_empty() {
            self.text.push(GAP);
        }
        self.items.push((self.text.len() as u32, what));
        self.text.extend_from_slice(name);
        self.text.push(GAP);
    }

    /// A name and what has it.
    pub fn get(&self, i: usize) -> Option<(&[u8], What)> {
        let (start, what) = *self.items.get(i)?;
        let end = self.items.get(i + 1).map_or(self.text.len(), |(at, _)| *at as usize);
        Some((&self.text[start as usize..end - 1], what))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&[u8], What)> {
        (0..self.items.len()).filter_map(|i| self.get(i))
    }
}

impl Volume {
    /// Something has changed in the folders with these numbers on the drive. It does not matter whether all of
    /// them come at once: after the last one everything is right.
    pub fn update(&mut self, root: &Root, places: &Places, dirs: HashSet<u64>) {
        self.old_sums = self.sums.take().or(self.old_sums.take());
        // others are left out, or will be found in the folder they are in
        let mut todo: Vec<u32> = dirs.into_iter().filter_map(|id| self.place(id)).collect();
        let (mut listing, mut buffer) = (Listing::default(), Buffer::default());
        let mut has_moved = false;
        while let Some(folder) = todo.pop() {
            if self.flags(folder) & (TOUCHED | u16::from(LINK)) != 0 {
                continue;
            }
            // if it is gone, the folder it was in says so
            if listing.read(root, self.id(folder), &mut buffer).is_ok() {
                has_moved |= self.replace(folder, &listing, places, &mut todo);
            } else if folder as usize >= self.base.ids().len() && !self.lists.contains_key(&folder) {
                self.flags[folder as usize] |= u16::from(UNREAD);
            }
        }
        if self.find_removed() || has_moved {
            self.settle();
        }
    }

    /// Returns whether a folder in it was somewhere else before, or counts as something else now.
    fn replace(&mut self, folder: u32, listing: &Listing, places: &Places, todo: &mut Vec<u32>) -> bool {
        let (has_cargo, is_top) = (listing.has_cargo(), self.parent(folder).is_none());
        let inherited = self.flags(folder) & INHERITED;
        let (mut list, mut has_moved, mut is_partial) = (List::default(), false, false);
        for item in &listing.items {
            let name = listing.name(item);
            if !item.is_dir {
                list.push(name, What::File { size: item.size, time: item.time });
                continue;
            }
            let own = places.judge(name, item.id, is_top, has_cargo);
            let Some(flags) = flags_for(own, item.is_link, inherited as u8 & OTHER) else {
                is_partial = true;
                continue;
            };
            let flags = u16::from(flags) | inherited & GONE | SEEN;
            let inner = match self.place(item.id) {
                Some(inner) => {
                    has_moved |= self.meet(inner, folder, flags);
                    inner
                }
                None => {
                    let inner = self.add(item, folder, flags);
                    todo.push(inner);
                    inner
                }
            };
            if self.folder_name(inner) != name {
                self.names.insert(inner, name.to_vec());
            }
            // the folder itself knows better, and is asked when there is any doubt
            if self.flags(inner) & TOUCHED == 0 && self.folder_time(inner) != item.time {
                self.times.insert(inner, item.time);
                todo.push(inner);
            }
            list.push(name, What::Folder(inner));
        }
        self.times.insert(folder, listing.time);
        if let Some(direct) = self.direct.get_mut() {
            direct.set(folder, &list);
        }
        self.lists.insert(folder, list);
        let flags = &mut self.flags[folder as usize];
        *flags = *flags & !u16::from(PARTIAL | UNREAD) | REPLACED | TOUCHED;
        *flags |= if is_partial { PARTIAL.into() } else { 0 };
        has_moved
    }

    /// A folder that is known already is in this one.
    fn meet(&mut self, inner: u32, folder: u32, flags: u16) -> bool {
        let (parent, before) = (&mut self.parents[inner as usize], &mut self.flags[inner as usize]);
        let is_same = *parent == folder && *before & (REMOVED | ITS_OWN) == flags & ITS_OWN;
        *parent = folder;
        *before = *before & !(REMOVED | ITS_OWN) | flags & (SEEN | ITS_OWN);
        !is_same
    }

    fn add(&mut self, item: &Item, folder: u32, flags: u16) -> u32 {
        let inner = self.parents.len() as u32;
        self.parents.push(folder);
        self.flags.push(flags);
        self.ids.push(item.id);
        self.places.insert(item.id, inner);
        inner
    }

    /// Folders that are no longer in the one they were in, nor in any other that was listed. Returns whether
    /// there are any.
    fn find_removed(&mut self) -> bool {
        let mut has_any = false;
        for inner in 0..self.flags.len() {
            let parent = self.parents[inner];
            let is_missing = self.flags[inner] & (SEEN | REMOVED) == 0
                && parent as usize != inner
                && self.flags(parent) & TOUCHED != 0;
            if is_missing {
                self.flags[inner] |= REMOVED;
                has_any = true;
            }
        }
        self.flags.iter_mut().for_each(|flags| *flags &= !(SEEN | TOUCHED));
        has_any
    }

    /// Works out again what the folders have because of those they are in.
    fn settle(&mut self) {
        let mut chain = vec![];
        for start in 0..self.flags.len() {
            let mut folder = start;
            while self.flags(folder as u32) & (DONE | AHEAD) == 0 && folder < self.flags.len() {
                self.flags[folder] |= AHEAD;
                chain.push(folder);
                folder = self.parents[folder] as usize;
            }
            let Some(last) = chain.last() else { continue };
            let mut inherited = match self.flags(folder as u32) {
                _ if folder == *last => 0,
                flags if flags & DONE != 0 => flags & INHERITED,
                // round in circles, until we hear of more changes
                _ => GONE,
            };
            for folder in chain.drain(..).rev() {
                let flags = &mut self.flags[folder];
                let gone = if *flags & REMOVED != 0 { GONE } else { inherited & GONE };
                let other = match *flags & u16::from(PINNED | OWN) {
                    0 => inherited & u16::from(OTHER),
                    own if own & u16::from(PINNED) != 0 => 0,
                    _ => OTHER.into(),
                };
                inherited = gone | other;
                *flags = *flags & !(INHERITED | AHEAD) | inherited | DONE;
            }
        }
        self.flags.iter_mut().for_each(|flags| *flags &= !DONE);
    }
}
