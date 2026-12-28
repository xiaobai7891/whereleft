//! What was found, the best first.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use super::find::{Column, Drives};
use super::plan::{Plan, Which};
use super::rank::Merits;
use crate::index::Volume;
use crate::index::file::What;

/// In `Hit::place`: `at` is a place in the list of the folder in the lower bits. Otherwise it is a part.
pub const LISTED: u32 = 1 << 31;
pub const DRIVE: u32 = 26;

#[derive(Clone, Copy)]
pub struct Hit {
    pub key: u64,
    /// The drive, from bit 26 on, and where on it.
    pub place: u32,
    pub at: u32,
}

/// The folder it is in, its name and what it is.
fn look_up<'a>(drives: Drives<'a>, hit: Hit) -> Option<(&'a Volume, u32, &'a [u8], What)> {
    let place = hit.place & !LISTED;
    let (volume, _) = drives.get((place >> DRIVE) as usize)?;
    let inner = place & ((1 << DRIVE) - 1);
    if hit.place & LISTED != 0 {
        let (name, what) = volume.list(inner)?.get(hit.at as usize)?;
        return Some((volume, inner, name, what));
    }
    let part = volume.parts()[(inner & 1) as usize];
    let (folder, what) = part.entry(hit.at as usize)?;
    Some((volume, folder, part.name(part.name_of(hit.at as usize)), what))
}

fn compare_names(a: &[u8], b: &[u8]) -> Ordering {
    a.iter().map(u8::to_ascii_lowercase).cmp(b.iter().map(u8::to_ascii_lowercase))
}

/// How they are put into order.
#[derive(Clone, Copy)]
pub struct Order<'a> {
    pub drives: Drives<'a>,
    /// The column and whether the largest comes first.
    pub sort: Option<(Column, bool)>,
}

impl Order<'_> {
    fn compare(&self, a: &Hit, b: &Hit) -> Ordering {
        a.key.cmp(&b.key).then_with(|| {
            let name = |hit: &Hit| look_up(self.drives, *hit).map_or(&[][..], |(_, _, name, _)| name);
            let by_name = match self.sort {
                Some((Column::Name | Column::Path, _)) => compare_names(name(a), name(b)),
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
    pub size: u64,
    /// In seconds since 2000.
    pub time: u32,
    /// The parts of the name that were looked for.
    pub marks: Vec<Range<usize>>,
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
        if let Some((Column::Path, is_descending)) = order.sort {
            found.add_folders(order.drives, is_descending);
        }
        if limit < found.hits.len() {
            found.hits.select_nth_unstable_by(limit, |a, b| order.compare(a, b));
            found.hits.truncate(limit);
        }
        found.hits.sort_unstable_by(|a, b| order.compare(a, b));
        found
    }

    /// Whether these can be shown. For those further down everything has to be found again with a higher limit.
    pub fn has(&self, count: usize) -> bool {
        self.hits.len() >= count.min(self.total)
    }

    /// The order of paths is the order of the folders first.
    fn add_folders(&mut self, drives: Drives, is_descending: bool) {
        let folder_of =
            |hit: &Hit| look_up(drives, *hit).map(|(_, folder, ..)| (hit.place >> DRIVE & 31, folder));
        let mut orders: HashMap<(u32, u32), u64> =
            self.hits.iter().filter_map(folder_of).map(|f| (f, 0)).collect();
        let path_of = |(drive, folder): (u32, u32)| {
            let path = drives[drive as usize].0.path(folder, None).unwrap_or_default();
            path.to_string_lossy().to_lowercase()
        };
        let mut paths: Vec<_> = orders.keys().map(|folder| (path_of(*folder), *folder)).collect();
        paths.sort_unstable();
        for (i, (_, folder)) in (0..).zip(paths) {
            orders.insert(folder, i);
        }
        for hit in &mut self.hits {
            let order = folder_of(hit).and_then(|folder| orders.get(&folder)).copied().unwrap_or_default();
            let name = hit.key & u64::from(u32::MAX);
            hit.key = (if is_descending { !order } else { order }) << 32 | name;
        }
    }

    /// Those from `from` on. The drives must be the same as when they were found.
    pub fn rows(&self, drives: Drives, from: usize, count: usize) -> Vec<Row> {
        let hits = self.hits.iter().skip(from).take(count);
        hits.filter_map(|hit| self.row(drives, *hit)).collect()
    }

    fn row(&self, drives: Drives, hit: Hit) -> Option<Row> {
        let (volume, folder, name, what) = look_up(drives, hit)?;
        let (size, time) = match what {
            What::File { size, time } => (size, time),
            What::Folder(folder) => (0, volume.folder_time(folder)),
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
        })
    }
}
