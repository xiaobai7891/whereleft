//! How a drive is written down. Everything is in long rows of numbers, which are used right where they are in the
//! file. Names come only once, and each knows the files that have it.
//!
//! The content is not trusted: whatever is in the file, nothing here or in what uses it may fail because of it.

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::names::Names;
use super::walk::{Batch, Dir, Tree};
use super::{OTHER, PARTIAL, UNREAD};
use crate::query::pinyin::has_han;
use crate::query::scan::GAP;
use crate::win::map::Map;

const MARK: u64 = u64::from_le_bytes(*b"wlindex1");

/// Folders, in the order of their numbers on the drive.
const IDS: usize = 0;
const PARENTS: usize = 1;
const NAMES: usize = 2;
const TIMES: usize = 3;
const FLAGS: usize = 4;
/// Then the same rows for the files in main places and for those in others.
const PARTS: [usize; 2] = [5, 5 + ROWS];
/// The names with gaps around them, where each of them begins, and the first file that has it.
const TEXT: usize = 0;
const AT: usize = 1;
const FIRST: usize = 2;
/// Files and folders.
const FOLDER: usize = 3;
const SIZE: usize = 4;
const TIME: usize = 5;
/// The sizes that are too large for `SIZE`.
const BIG: usize = 6;
/// The names with Chinese in them.
const HAN: usize = 7;
const ROWS: usize = 8;
const SECTIONS: usize = 5 + 2 * ROWS;

/// The mark, the stamp and the top folder, where each section is and how long, and a sum of all that.
const HEAD: usize = 6 + 2 * SECTIONS + 1;
/// In `FOLDER`: this is a folder itself, `SIZE` is its place in the rows of folders. In `NAMES`: the name is in
/// the second part.
const BIT: u32 = 1 << 31;
/// From here on `SIZE` is a place in `BIG`.
const TOO_BIG: u32 = 3 << 30;
const NONE: u32 = u32::MAX;

/// What the file belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stamp {
    pub serial: u32,
    /// The journal of the drive, and what of it was already known.
    pub journal: u64,
    pub usn: i64,
    /// `Places::mark`
    pub places: u64,
}

/// Something that can be found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    File {
        size: u64,
        time: u32,
    },
    /// Its place among the folders.
    Folder(u32),
}

pub struct Base {
    path: PathBuf,
    map: Map,
    pub stamp: Stamp,
    /// The number of the top folder.
    pub root: u64,
    sections: [Range<usize>; SECTIONS],
}

/// The names in main or in other places, and who has them.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub text: &'a [u8],
    pub at: &'a [u32],
    first: &'a [u32],
    folder: &'a [u32],
    size: &'a [u32],
    time: &'a [u32],
    big: &'a [u64],
    pub han: &'a [u32],
}

impl<'a> Part<'a> {
    pub fn names(&self) -> usize {
        self.at.len().saturating_sub(1)
    }

    pub fn name(&self, i: usize) -> &'a [u8] {
        let place = |i: usize| self.at.get(i).map_or(0, |at| *at as usize);
        // without the gap
        self.text.get(place(i)..place(i + 1).saturating_sub(1)).unwrap_or_default()
    }

    /// Everything that has this name.
    pub fn entries(&self, name: usize) -> Range<usize> {
        let place = |i: usize| self.first.get(i).map_or(0, |at| (*at as usize).min(self.folder.len()));
        place(name)..place(name + 1)
    }

    /// The name that this entry has.
    pub fn name_of(&self, entry: usize) -> usize {
        self.first.partition_point(|first| *first as usize <= entry).saturating_sub(1)
    }

    pub fn all(&self) -> impl Iterator<Item = (u32, What)> {
        (0..self.folder.len()).filter_map(|i| self.entry(i))
    }

    /// The folder it is in, and what it is.
    pub fn entry(&self, i: usize) -> Option<(u32, What)> {
        let (folder, size, time) = (*self.folder.get(i)?, *self.size.get(i)?, *self.time.get(i)?);
        let what = if folder & BIT != 0 {
            What::Folder(size)
        } else if size < TOO_BIG {
            What::File { size: size.into(), time }
        } else {
            What::File { size: self.big.get((size - TOO_BIG) as usize).copied().unwrap_or_default(), time }
        };
        Some((folder & !BIT, what))
    }
}

fn sum(numbers: &[u64]) -> u64 {
    numbers.iter().fold(MARK, |sum, number| (sum ^ number).wrapping_mul(0x0100_0000_01b3).rotate_left(23))
}

/// The bytes behind numbers, which this processor keeps with the lowest one first.
fn bytes<T: Copy>(numbers: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(numbers.as_ptr().cast(), size_of_val(numbers)) }
}

struct Writer {
    out: BufWriter<File>,
    at: usize,
    sections: Vec<u64>,
}

impl Writer {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.at += bytes.len();
        self.out.write_all(bytes)
    }

    fn section(&mut self, write: impl FnOnce(&mut Self) -> io::Result<()>) -> io::Result<()> {
        let start = self.at;
        write(self)?;
        self.sections.extend([start as u64, (self.at - start) as u64]);
        self.put(&[0; 8][..self.at.next_multiple_of(8) - self.at])
    }

    fn row<T: Copy>(&mut self, numbers: &[T]) -> io::Result<()> {
        self.section(|writer| writer.put(bytes(numbers)))
    }
}

impl Base {
    /// There is no file with this name afterwards unless all of it is on the disk.
    pub fn write(tree: Tree, stamp: Stamp, path: &Path) -> io::Result<()> {
        let unfinished = path.with_extension("tmp");
        let written = Self::write_to(tree, stamp, &unfinished).and_then(|()| fs::rename(&unfinished, path));
        if written.is_err() {
            let _ = fs::remove_file(&unfinished);
        }
        written
    }

    fn write_to(mut tree: Tree, stamp: Stamp, path: &Path) -> io::Result<()> {
        let head = [0u64; HEAD];
        let out = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let mut writer = Writer { out, at: 0, sections: vec![] };
        writer.put(bytes(&head))?;

        let top = Dir { id: tree.root, parent: tree.root, name: NONE, time: 0, flags: 0 };
        let mut dirs = vec![top];
        tree.batches.iter_mut().for_each(|batch| dirs.append(&mut batch.dirs));
        dirs.sort_unstable_by_key(|dir| dir.id);
        // one that was moved while we were looking can be found twice
        dirs.dedup_by_key(|dir| dir.id);
        let found = Found { parents: vec![], dirs, batches: tree.batches };
        let parents = found.dirs.iter().map(|dir| found.place(dir.parent)).collect();
        let mut found = Found { parents, ..found };
        found.dirs.iter_mut().for_each(|dir| dir.flags |= UNREAD);
        for list in found.batches.iter().flat_map(|batch| &batch.lists) {
            let place = found.place(list.folder) as usize;
            found.dirs[place].time = list.time;
            found.dirs[place].flags &= !UNREAD;
            found.dirs[place].flags |= if list.is_partial { PARTIAL } else { 0 };
        }
        writer.row(&found.dirs.iter().map(|dir| dir.id).collect::<Vec<_>>())?;
        writer.row(&found.parents)?;

        // the names in each part, by their numbers in the tree, and the other way round
        let mut numbers = [vec![NONE; tree.names.end()], vec![NONE; tree.names.end()]];
        let mut lists = [vec![], vec![]];
        found.each(|folder, name, _| {
            let part = usize::from(found.is_other(folder));
            let number = &mut numbers[part][name as usize];
            if *number == NONE {
                *number = lists[part].len() as u32;
                lists[part].push(name);
            }
        });
        let own_names = found.dirs.iter().zip(&found.parents).map(|(dir, parent)| match dir.name {
            NONE => NONE,
            name if found.is_other(*parent) => numbers[1][name as usize] | BIT,
            name => numbers[0][name as usize],
        });
        writer.row(&own_names.collect::<Vec<_>>())?;
        writer.row(&found.dirs.iter().map(|dir| dir.time).collect::<Vec<_>>())?;
        writer.row(&found.dirs.iter().map(|dir| dir.flags).collect::<Vec<_>>())?;

        for (is_other, (numbers, list)) in [false, true].into_iter().zip(numbers.iter().zip(&lists)) {
            write_names(&mut writer, &mut tree.names, list)?;
            found.write_part(&mut writer, is_other, numbers, list.len())?;
            let han = (0..).zip(list).filter(|(_, name)| has_han(tree.names.get(**name)));
            writer.row(&han.map(|(i, _)| i).collect::<Vec<u32>>())?;
        }

        writer.put(bytes(&[MARK]))?;
        let Stamp { serial, journal, usn, places } = stamp;
        let mut head = vec![MARK, serial.into(), journal, usn as u64, places, tree.root];
        head.append(&mut writer.sections);
        head.push(sum(&head));
        writer.out.rewind()?;
        writer.out.write_all(bytes(&head))?;
        writer.out.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let map = Map::open(path)?;
        let (stamp, root, sections) = Self::check(&map)?;
        Ok(Self { path: path.to_path_buf(), map, stamp, root, sections })
    }

    fn check(map: &[u8]) -> io::Result<(Stamp, u64, [Range<usize>; SECTIONS])> {
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let words = |bytes: &[u8]| -> Vec<u64> {
            bytes.as_chunks().0.iter().map(|word| u64::from_le_bytes(*word)).collect()
        };
        let head = words(map.get(..HEAD * 8).ok_or_else(bad)?);
        let end = map.len() - 8;
        if head[0] != MARK || sum(&head[..HEAD - 1]) != head[HEAD - 1] || words(&map[end..]) != [MARK] {
            return Err(bad());
        }
        let mut sections = [const { 0..0 }; SECTIONS];
        for (section, place) in sections.iter_mut().zip(head[6..].as_chunks().0) {
            let [start, length] = place.map(|number| number as usize);
            *section = start..start.checked_add(length).ok_or_else(bad)?;
            if start % 8 != 0 || section.end > end {
                return Err(bad());
            }
        }
        let count = sections[PARENTS].len();
        if sections[IDS].len() != 2 * count || sections[FLAGS].len() * 4 != count {
            return Err(bad());
        }
        let stamp = Stamp { serial: head[1] as u32, journal: head[2], usn: head[3] as i64, places: head[4] };
        Ok((stamp, head[5], sections))
    }

    /// The file it is in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn row<T: Copy>(&self, section: usize) -> &[T] {
        let bytes = &self.map[self.sections[section].clone()];
        // every section begins where a number of 8 bytes may be, and any bits are a number
        unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast(), bytes.len() / size_of::<T>()) }
    }

    pub fn part(&self, is_other: bool) -> Part<'_> {
        let part = PARTS[usize::from(is_other)];
        Part {
            text: self.row(part + TEXT),
            at: self.row(part + AT),
            first: self.row(part + FIRST),
            folder: self.row(part + FOLDER),
            size: self.row(part + SIZE),
            time: self.row(part + TIME),
            big: self.row(part + BIG),
            han: self.row(part + HAN),
        }
    }

    /// The numbers of the folders on the drive, the smallest first.
    pub fn ids(&self) -> &[u64] {
        self.row(IDS)
    }

    /// The place of the folder that each folder is in.
    pub fn parents(&self) -> &[u32] {
        self.row(PARENTS)
    }

    pub fn flags(&self) -> &[u8] {
        self.row(FLAGS)
    }

    pub fn folder_time(&self, folder: u32) -> u32 {
        self.row(TIMES).get(folder as usize).copied().unwrap_or_default()
    }

    /// In which part the name of a folder is, and where. The one at the top has none.
    pub fn folder_name(&self, folder: u32) -> Option<(usize, usize)> {
        let name: u32 = *self.row(NAMES).get(folder as usize).filter(|name| **name != NONE)?;
        Some((usize::from(name & BIT != 0), (name & !BIT) as usize))
    }
}

/// A tree with its folders in order.
struct Found {
    dirs: Vec<Dir>,
    /// Where the folder is that each of them is in.
    parents: Vec<u32>,
    batches: Vec<Batch>,
}

impl Found {
    fn place(&self, id: u64) -> u32 {
        self.dirs.binary_search_by_key(&id, |dir| dir.id).unwrap_or(0) as u32
    }

    fn is_other(&self, folder: u32) -> bool {
        self.dirs[folder as usize].flags & OTHER != 0
    }

    /// Tells everything there is: the folder it is in, its name and what it is.
    fn each(&self, mut tell: impl FnMut(u32, u32, What)) {
        for (i, (dir, parent)) in self.dirs.iter().zip(&self.parents).enumerate() {
            if dir.name != NONE {
                tell(*parent, dir.name, What::Folder(i as u32));
            }
        }
        let mut is_done = vec![false; self.dirs.len()];
        for batch in &self.batches {
            let mut files = batch.files.iter();
            for list in &batch.lists {
                let folder = self.place(list.folder);
                let files = files.by_ref().take(list.count as usize);
                // see above
                if std::mem::replace(&mut is_done[folder as usize], true) {
                    files.for_each(drop);
                    continue;
                }
                for file in files {
                    tell(folder, file.name, What::File { size: file.size, time: file.time });
                }
            }
        }
    }

    /// `numbers` are those of the names, of which there are `count`.
    fn write_part(
        &self,
        writer: &mut Writer,
        is_other: bool,
        numbers: &[u32],
        count: usize,
    ) -> io::Result<()> {
        let mut first = vec![0u32; count + 1];
        self.each(|folder, name, _| {
            if self.is_other(folder) == is_other {
                first[numbers[name as usize] as usize] += 1;
            }
        });
        let mut total = 0;
        for first in &mut first {
            total += std::mem::replace(first, total);
        }
        writer.row(&first)?;
        let mut rows = [(); 3].map(|()| vec![0u32; total as usize]);
        let mut big: Vec<u64> = vec![];
        self.each(|folder, name, what| {
            if self.is_other(folder) != is_other {
                return;
            }
            let entry = match what {
                What::Folder(place) => [folder | BIT, place, 0],
                What::File { size, time } if size < TOO_BIG.into() => [folder, size as u32, time],
                What::File { size, time } => {
                    big.push(size);
                    [folder, TOO_BIG + big.len() as u32 - 1, time]
                }
            };
            let next = &mut first[numbers[name as usize] as usize];
            rows.iter_mut().zip(entry).for_each(|(row, value)| row[*next as usize] = value);
            *next += 1;
        });
        for row in &rows {
            writer.row(row)?;
        }
        writer.row(&big)
    }
}

/// The names, and where each of them begins.
fn write_names(writer: &mut Writer, names: &mut Names, list: &[u32]) -> io::Result<()> {
    let mut at = Vec::with_capacity(list.len() + 1);
    writer.section(|writer| {
        writer.put(&[GAP])?;
        let mut next = 1;
        for name in list {
            let name = names.get(*name);
            at.push(next);
            next += name.len() as u32 + 1;
            writer.put(name)?;
            writer.put(&[GAP])?;
        }
        at.push(next);
        Ok(())
    })?;
    writer.row(&at)
}
