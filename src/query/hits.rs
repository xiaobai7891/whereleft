//! What was found, the best first.

use std::cmp::Ordering;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::find::{Column, Drives, in_parallel};
use super::plan::{Plan, Which};
use super::rank::Merits;
use crate::content::Line;
use crate::index::file::What;
use crate::index::{Volume, names};

/// In `Hit::place`: `at` is a place in the list of the folder in the lower bits. Otherwise it is a part.
pub const LISTED: u32 = 1 << 31;
pub const DRIVE: u32 = 26;
/// So many drives have a place in the bits that are left.
pub const MOST_DRIVES: usize = 1 << (31 - DRIVE);

#[derive(Clone, Copy)]
pub struct Hit {
    pub key: u64,
    /// The drive, from bit 26 on, and where on it.
    pub place: u32,
    pub at: u32,
}

impl Hit {
    fn drive(&self) -> u32 {
        (self.place & !LISTED) >> DRIVE
    }
}

/// The folder it is in, its name and what it is.
fn look_up<'a>(drives: Drives<'a>, hit: Hit) -> Option<(&'a Volume, u32, &'a [u8], What)> {
    let (volume, _) = drives.get(hit.drive() as usize)?;
    let inner = hit.place & ((1 << DRIVE) - 1);
    if hit.place & LISTED != 0 {
        let (name, what) = volume.list(inner)?.get(hit.at as usize)?;
        return Some((volume, inner, name, what));
    }
    let part = volume.parts()[(inner & 1) as usize];
    let (folder, what) = part.entry(hit.at as usize)?;
    Some((volume, folder, part.name(part.name_of(hit.at as usize)), what))
}

/// How they are put into order.
#[derive(Clone, Copy)]
pub struct Order<'a> {
    pub drives: Drives<'a>,
    /// The column and whether the largest comes first.
    pub sort: Option<(Column, bool)>,
    /// Those of the same size or time are sorted by name.
    pub is_strict: bool,
}

impl Order<'_> {
    fn compare(&self, a: &Hit, b: &Hit) -> Ordering {
        a.key.cmp(&b.key).then_with(|| {
            let by_name = match self.sort {
                Some((column, _)) if self.is_strict || matches!(column, Column::Name | Column::Path) => {
                    match (look_up(self.drives, *a), look_up(self.drives, *b)) {
                        (Some((volume, folder, name, _)), Some((_, other, other_name, _))) => {
                            let by_folder = match column {
                                Column::Path => (a.drive().cmp(&b.drive()))
                                    .then_with(|| volume.compare_folders(folder, other)),
                                _ => Ordering::Equal,
                            };
                            by_folder.then_with(|| names::compare(name, other_name))
                        }
                        (a, b) => a.is_some().cmp(&b.is_some()),
                    }
                }
                _ => Ordering::Equal,
            };
            let order = by_name.then_with(|| (a.place, a.at).cmp(&(b.place, b.at)));
            // the keys are the other way round already
            if self.sort.is_some_and(|(_, is_descending)| is_descending) { order.reverse() } else { order }
        })
    }
}

/// The best ones of all that a thread comes across. There can be millions, and nobody looks at the others.
pub struct Best<'a> {
    order: Order<'a>,
    limit: usize,
    hits: Vec<Hit>,
    /// The last one that was good enough so far.
    last: Option<Hit>,
    total: usize,
    main: usize,
}

impl<'a> Best<'a> {
    pub fn new(order: Order<'a>, limit: usize) -> Self {
        Self { order, limit, hits: vec![], last: None, total: 0, main: 0 }
    }

    pub fn add(&mut self, hit: Hit) {
        self.total += 1;
        self.main += usize::from(self.order.sort.is_some() || Merits::is_main(hit.key));
        if self.last.is_some_and(|last| self.order.compare(&hit, &last).is_gt()) {
            return;
        }
        self.hits.push(hit);
        if self.hits.len() >= self.limit.saturating_mul(2) {
            let order = self.order;
            let (_, last, _) = self.hits.select_nth_unstable_by(self.limit - 1, |a, b| order.compare(a, b));
            self.last = Some(*last);
            self.hits.truncate(self.limit);
        }
    }
}

/// It belongs to the indexes as they were, and everything has to be found again when they change.
pub struct Hits {
    /// The first ones, in order.
    hits: Vec<Hit>,
    pub total: usize,
    /// So many are in main places. All of them when they are sorted by a column.
    pub main: usize,
    plan: Plan,
}

/// One of them, ready to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    /// Of a folder it may not be known yet.
    pub size: Option<u64>,
    /// In seconds since 2000.
    pub time: u32,
    /// The parts of the name that were looked for.
    pub marks: Vec<Range<usize>>,
    /// It is on a stick that is not there, for example.
    pub is_offline: bool,
    /// Where in the file something was found, if somebody has looked into it.
    pub line: Option<Line>,
}

impl Row {
    /// It has another name now.
    pub fn rename(&mut self, to: &Path) {
        self.name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.path = to.into();
        self.marks.clear();
    }

    /// The order in a column, the smallest first.
    pub fn compare(&self, other: &Self, column: Column) -> Ordering {
        let folders = |row: &Self| {
            let path = row.path.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
            path.replace('\\', "\0")
        };
        match column {
            Column::Path => {
                let by_folder = names::compare(folders(self).as_bytes(), folders(other).as_bytes());
                by_folder.then_with(|| self.compare(other, Column::Name))
            }
            Column::Name => names::compare(self.name.as_bytes(), other.name.as_bytes()),
            Column::Size => self.size.cmp(&other.size),
            Column::Time => self.time.cmp(&other.time),
        }
    }
}

impl Hits {
    /// Nothing was asked for.
    pub fn none(plan: Plan) -> Self {
        Self { hits: vec![], total: 0, main: 0, plan }
    }

    pub fn new(plan: Plan, best: Vec<Best>, order: Order, limit: usize) -> Self {
        let mut found = Self::none(plan);
        for mut best in best {
            found.hits.append(&mut best.hits);
            found.total += best.total;
            found.main += best.main;
        }
        if limit < found.hits.len() {
            found.hits.select_nth_unstable_by(limit, |a, b| order.compare(a, b));
            found.hits.truncate(limit);
        }
        found.hits.sort_unstable_by(|a, b| order.compare(a, b));
        found
    }

    /// The first ones. The drives must be the same as when they were found.
    pub fn rows(&self, drives: Drives) -> Vec<Row> {
        self.each(drives).collect()
    }

    /// The same, but there can be very many. Nothing if `is_stale` says that nobody wants to know any more.
    pub fn many_rows(&self, drives: Drives, is_stale: &(dyn Fn() -> bool + Sync)) -> Option<Vec<Row>> {
        const PIECE: usize = 2_000;
        let pieces = self.hits.chunks(PIECE).enumerate().collect();
        let mut rows = in_parallel(pieces, |(i, hits): (usize, &[Hit])| {
            let is_wanted = !is_stale();
            let hits = if is_wanted { hits } else { &[] };
            (i, hits.iter().filter_map(|hit| self.row(drives, *hit)).collect::<Vec<Row>>())
        });
        rows.sort_unstable_by_key(|(i, _)| *i);
        (!is_stale()).then(|| rows.into_iter().flat_map(|(_, rows)| rows).collect())
    }

    /// The same, one after the other.
    pub fn each(&self, drives: Drives) -> impl Iterator<Item = Row> {
        self.hits.iter().filter_map(move |hit| self.row(drives, *hit))
    }

    fn row(&self, drives: Drives, hit: Hit) -> Option<Row> {
        let (volume, folder, name, what) = look_up(drives, hit)?;
        let (size, time) = match what {
            What::File { size, time } => (Some(size), time),
            What::Folder(folder) => (volume.size(folder), volume.folder_time(folder)),
        };
        let mut marks: Vec<Range<usize>> = vec![];
        if std::str::from_utf8(name).is_ok() {
            for term in self.plan.groups.iter().flatten() {
                marks.extend(match term {
                    (false, Which::Name(test)) => self.plan.tests[*test].mark(name),
                    _ => None,
                });
            }
            marks.sort_unstable_by_key(|mark| (mark.start, mark.end));
            // one may be in another
            marks.dedup_by(|next, mark| {
                let is_together = next.start <= mark.end;
                if is_together {
                    mark.end = mark.end.max(next.end);
                }
                is_together
            });
        }
        Some(Row {
            path: volume.path(folder, Some(name))?,
            name: String::from_utf8_lossy(name).into_owned(),
            is_dir: matches!(what, What::Folder(_)),
            size,
            time,
            marks,
            is_offline: volume.is_offline,
            line: None,
        })
    }
}
