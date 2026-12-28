//! What was typed, made ready to be compared with millions of names.

use std::ops::Range;

use super::parse::{Atom, parse};
use super::pinyin;
use super::rank::{Class, Kind, is_shortcut};
use super::scan::{Glob, Needle};
use crate::index::Volume;
use crate::index::file::Part;

/// Something the name is tested for.
pub enum Test {
    Text {
        needle: Needle,
        /// In lower case, if it could be Chinese as it is read.
        letters: Option<Vec<u8>>,
    },
    Glob {
        glob: Glob,
        needle: Option<Needle>,
    },
}

/// `Class` as it is kept for every name; 0 for those that do not match.
fn code(class: Option<Class>) -> u8 {
    class.map_or(0, |class| class as u8 + 1)
}

pub fn decode(code: u8) -> Option<Class> {
    Class::ALL.get(usize::from(code).checked_sub(1)?).copied()
}

impl Test {
    fn text(text: &str) -> Self {
        let is_readable = text.len() > 1 && text.bytes().all(|letter| letter.is_ascii_alphanumeric());
        let letters = is_readable.then(|| text.to_ascii_lowercase().into_bytes());
        Self::Text { needle: Needle::new(text), letters }
    }

    fn glob(text: &str) -> Self {
        let glob = Glob::new(text);
        Self::Glob { needle: glob.needle(), glob }
    }

    pub fn class(&self, name: &[u8]) -> Option<Class> {
        match self {
            Self::Text { needle, .. } => {
                let found = Self::best(needle, name, 0);
                found.or_else(|| self.pinyin_class(name))
            }
            Self::Glob { glob, .. } => glob.matches(name).then_some(Class::Inside),
        }
    }

    /// How well the text matches, from this place on.
    fn best(needle: &Needle, name: &[u8], mut from: usize) -> Option<Class> {
        let mut best = None;
        while let Some(found) = needle.span(name, from) {
            let class = Class::at(name, found.start, found.end);
            best = Some(class);
            // whatever comes later is not better than the beginning of a word
            if class <= Class::Word {
                break;
            }
            from = found.start + 1;
        }
        best
    }

    fn pinyin_class(&self, name: &[u8]) -> Option<Class> {
        let found = self.pinyin(name)?;
        Some(if is_shortcut(name) { Class::at(name, found.start, found.end) } else { Class::Pinyin })
    }

    fn pinyin(&self, name: &[u8]) -> Option<Range<usize>> {
        let Self::Text { letters: Some(letters), .. } = self else { return None };
        if !pinyin::has_han(name) {
            return None;
        }
        pinyin::matches(std::str::from_utf8(name).ok()?, letters)
    }

    /// Which part of the name to point out.
    pub fn mark(&self, name: &[u8]) -> Option<Range<usize>> {
        match self {
            Self::Text { needle, .. } => needle.span(name, 0).or_else(|| self.pinyin(name)),
            Self::Glob { needle, .. } => needle.as_ref()?.span(name, 0),
        }
    }

    /// Tests all these names at once. `codes` are theirs.
    pub fn scan(&self, part: &Part, names: Range<usize>, codes: &mut [u8]) {
        let (Self::Text { needle, .. } | Self::Glob { needle: Some(needle), .. }) = self else {
            for (name, code_) in names.zip(codes) {
                *code_ = code(self.class(part.name(name)));
            }
            return;
        };
        let place = |name: usize| part.at.get(name).map_or(0, |at| *at as usize);
        let text = &part.text[..place(names.end).min(part.text.len())];
        let (mut at, mut name) = (place(names.start), names.start);
        while let Some(found) = needle.find(text, at) {
            // the names are short, so the right one is never far away
            let mut step = 1;
            while name + step < names.end && place(name + step) <= found {
                step *= 2;
            }
            let near = part.at.get(name + 1..(name + step).min(names.end)).unwrap_or_default();
            name += near.partition_point(|start| *start as usize <= found);
            if let Some(code_) = codes.get_mut(name - names.start) {
                *code_ = code(match self {
                    Self::Text { .. } => Self::best(needle, part.name(name), found - place(name)),
                    Self::Glob { .. } => self.class(part.name(name)),
                });
            }
            at = place(name + 1).max(found + 1);
        }
        if let Self::Text { letters: Some(_), .. } = self {
            let first = part.han.partition_point(|name| (*name as usize) < names.start);
            for name in part.han[first..].iter().map(|name| *name as usize) {
                let Some(code_) = codes.get_mut(name.wrapping_sub(names.start)) else { break };
                if *code_ == 0 {
                    *code_ = code(self.pinyin_class(part.name(name)));
                }
            }
        }
    }
}

/// A folder in a path that was typed.
enum Piece {
    /// Nothing was typed there.
    Any,
    Text(Needle),
    Glob(Glob),
}

impl Piece {
    fn new(text: &str) -> Self {
        match text {
            "" => Self::Any,
            text if text.contains(['*', '?']) => Self::Glob(Glob::new(text)),
            text => Self::Text(Needle::new(text)),
        }
    }

    fn is_whole(&self, name: &[u8]) -> bool {
        match self {
            Self::Any => true,
            Self::Text(needle) => needle.is_whole(name),
            Self::Glob(glob) => glob.matches(name),
        }
    }

    fn is_start(&self, name: &[u8]) -> bool {
        match self {
            Self::Text(needle) => needle.is_start(name),
            _ => self.is_whole(name),
        }
    }

    fn is_end(&self, name: &[u8]) -> bool {
        match self {
            Self::Text(needle) => needle.is_end(name),
            _ => self.is_whole(name),
        }
    }
}

/// Folders below each other, at least two of them.
pub struct Steps(Vec<Piece>);

impl Steps {
    /// Whether all but the last one end with this folder.
    fn lead_to(&self, volume: &Volume, folder: u32) -> bool {
        self.are_met(self.0.len() - 1, volume, folder)
    }

    /// Whether this folder is one of those that were typed.
    pub fn name(&self, volume: &Volume, folder: u32) -> bool {
        (1..self.0.len()).any(|count| self.are_met(count, volume, folder)) || self.end_with(volume, folder)
    }

    /// Whether the first ones end with this folder.
    fn are_met(&self, count: usize, volume: &Volume, folder: u32) -> bool {
        let mut next = Some(folder);
        self.0[..count].iter().enumerate().rev().all(|(i, piece)| {
            let Some(folder) = next else { return false };
            next = volume.parent(folder);
            let top = volume.top().as_os_str().as_encoded_bytes();
            let name = match next {
                Some(_) => volume.folder_name(folder),
                None => top.strip_suffix(b"\\").unwrap_or(top),
            };
            if i == 0 { piece.is_end(name) } else { piece.is_whole(name) }
        })
    }

    /// Whether they are all there once this folder is reached.
    pub fn end_with(&self, volume: &Volume, folder: u32) -> bool {
        match self.0.last() {
            None | Some(Piece::Any) => self.lead_to(volume, folder),
            Some(last) => volume.parent(folder).is_some_and(|parent| {
                last.is_start(volume.folder_name(folder)) && self.lead_to(volume, parent)
            }),
        }
    }

    /// For something in this folder. `is_end` is what `end_with` says about it, and `is_inside` that this or a
    /// folder above has all of them.
    pub fn class(
        &self,
        volume: &Volume,
        folder: u32,
        name: &[u8],
        is_end: bool,
        is_inside: bool,
    ) -> Option<Class> {
        match self.0.last()? {
            Piece::Any if is_end => Some(Class::Start),
            Piece::Any => is_inside.then_some(Class::Inside),
            last if last.is_start(name) && self.lead_to(volume, folder) => {
                Some(if last.is_whole(name) { Class::Whole } else { Class::Start })
            }
            _ => is_inside.then_some(Class::Inside),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Which {
    /// One of `Plan::tests`.
    Name(usize),
    /// One of `Plan::paths`.
    Path(usize),
}

/// What was typed, ready to be used.
pub struct Plan {
    pub tests: Vec<Test>,
    pub paths: Vec<Steps>,
    /// Of each group one has to be true, or not true if the first value is set.
    pub groups: Vec<Vec<(bool, Which)>>,
    /// Something has to be found in the name.
    pub has_names: bool,
    /// Something has to be in a certain folder.
    pub has_paths: bool,
}

/// More would not fit into the bits of a number, and nobody types that many.
const MOST_GROUPS: usize = 64;

impl Plan {
    pub fn new(text: &str) -> Self {
        let (mut tests, mut paths) = (vec![], vec![]);
        let mut which = |atom: &Atom| match atom {
            Atom::Path(parts) => {
                paths.push(Steps(parts.iter().map(|part| Piece::new(part)).collect()));
                Which::Path(paths.len() - 1)
            }
            Atom::Text(text) => {
                tests.push(Test::text(text));
                Which::Name(tests.len() - 1)
            }
            Atom::Glob(text) => {
                tests.push(Test::glob(text));
                Which::Name(tests.len() - 1)
            }
        };
        let mut groups: Vec<Vec<_>> = vec![];
        for group in parse(text).iter().take(MOST_GROUPS) {
            groups.push(group.iter().map(|term| (term.not, which(&term.atom))).collect());
        }
        let has_names = groups.iter().flatten().any(|term| matches!(term, (false, Which::Name(_))));
        let has_paths = groups.iter().flatten().any(|term| matches!(term, (false, Which::Path(_))));
        Self { tests, paths, groups, has_names, has_paths }
    }

    /// Whether this folder is part of a path that was typed.
    pub fn is_typed(&self, volume: &Volume, folder: u32) -> bool {
        self.groups.iter().flatten().any(|term| match term {
            (false, Which::Path(path)) => self.paths[*path].name(volume, folder),
            _ => false,
        })
    }

    /// What the name alone decides: how well it matches, and a bit for each group that depends on the folder.
    /// Nothing if it cannot match whatever folder it is in.
    pub fn judge(&self, class_of: impl Fn(usize) -> Option<Class>) -> Option<(Class, u64)> {
        let (mut worst, mut open, mut is_found) = (Class::Whole, 0, false);
        for (i, group) in self.groups.iter().enumerate() {
            let found = group.iter().filter_map(|term| match term {
                (false, Which::Name(test)) => class_of(*test),
                _ => None,
            });
            if let Some(best) = found.min() {
                worst = worst.max(best);
                is_found = true;
                continue;
            }
            let is_met = |(not, which): &(bool, Which)| match which {
                Which::Name(test) => *not && class_of(*test).is_none(),
                Which::Path(_) => false,
            };
            if !group.iter().any(is_met) {
                open |= 1 << i;
            }
        }
        (is_found || !self.has_names).then_some((worst, open))
    }
}

/// A name and what is known about it.
pub struct Name<'a> {
    pub bytes: &'a [u8],
    pub kind: Kind,
    pub class: Class,
    pub open: u64,
}

impl<'a> Name<'a> {
    pub fn new(bytes: &'a [u8], (class, open): (Class, u64)) -> Self {
        Self { bytes, kind: Kind::of(bytes), class, open }
    }

    /// The first letters as a number that has the same order.
    pub fn start(&self) -> u64 {
        let mut start = [0; 8];
        let length = self.bytes.len().min(start.len());
        start[..length].copy_from_slice(&self.bytes[..length]);
        start.make_ascii_lowercase();
        u64::from_be_bytes(start)
    }
}
