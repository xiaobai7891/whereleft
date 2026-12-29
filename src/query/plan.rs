//! What was typed, made ready to be compared with millions of names.

use std::ops::Range;

use regex::Regex as Pattern;
use regex::bytes::{Regex, RegexBuilder};

use super::parse::{Asked, Atom, Fact, How, Look, Problem, Reach, Same, Span, parse};
use super::pinyin;
use super::rank::{Class, Kind, is_shortcut};
use super::scan::{Glob, Needle};
use super::when::Clock;
use crate::index::Volume;
use crate::index::file::Part;
use crate::win::time;

/// A regular expression may take so many bytes.
const LARGEST: usize = 1 << 20;
/// The same for what is in a file. Those are longer, and there are not so many of them.
const LARGEST_IN_TEXT: usize = 10 << 20;

/// Something the name is tested for.
pub struct Test {
    way: Way,
    pub reach: Reach,
}

enum Way {
    Text {
        needle: Needle,
        /// In lower case, if it could be Chinese as it is read.
        letters: Option<Vec<u8>>,
    },
    Glob {
        glob: Glob,
        needle: Option<Needle>,
    },
    Word(Needle),
    Whole(Needle),
    Start(Needle),
    End(Needle),
    Regex(Regex),
    Extension(Vec<String>),
    Length(Span),
    Kind(Kind),
}

/// `Class` as it is kept for every name; 0 for those that do not match.
fn code(class: Option<Class>) -> u8 {
    class.map_or(0, |class| class as u8 + 1)
}

pub fn decode(code: u8) -> Option<Class> {
    Class::ALL.get(usize::from(code).checked_sub(1)?).copied()
}

/// Whether what was found is not a part of a longer word. Each Chinese letter counts as a word.
fn is_word(name: &[u8], found: &Range<usize>) -> bool {
    let is_letter = |bytes: &[u8]| {
        let letter = std::str::from_utf8(bytes).ok().and_then(|text| text.chars().next());
        letter.is_some_and(|letter| letter.is_alphanumeric() && !pinyin::has_han(bytes))
    };
    let is_start = |at: &usize| name.get(*at).is_none_or(|byte| byte & 0xc0 != 0x80);
    let after = |at: usize| &name[at..(at + 1..).find(is_start).unwrap_or(name.len()).min(name.len())];
    let before = |at: usize| &name[(0..at).rev().find(is_start).unwrap_or(0)..at];
    let is_inside = |at: usize| at > 0 && at < name.len() && is_letter(before(at)) && is_letter(after(at));
    !is_inside(found.start) && !is_inside(found.end)
}

/// `None` for a name that has none, or only consists of one.
fn extension(name: &[u8]) -> Option<&[u8]> {
    let dot = name.iter().rposition(|byte| *byte == b'.')?;
    Some(&name[dot + 1..])
}

impl Test {
    fn new(look: &Look) -> Result<Self, Problem> {
        let needle = |text: &str| if look.is_exact { Needle::exact(text) } else { Needle::new(text) };
        let way = match &look.how {
            How::Text(text) => {
                let is_readable = text.len() > 1 && text.bytes().all(|letter| letter.is_ascii_alphanumeric());
                let letters = (is_readable && !look.is_exact).then(|| text.to_ascii_lowercase().into_bytes());
                Way::Text { needle: needle(text), letters }
            }
            How::Glob(text) => {
                let glob = if look.is_exact { Glob::exact(text) } else { Glob::new(text) };
                Way::Glob { needle: glob.needle(), glob }
            }
            How::Word(text) => Way::Word(needle(text)),
            How::Whole(text) => Way::Whole(needle(text)),
            How::Start(text) => Way::Start(needle(text)),
            How::End(text) => Way::End(needle(text)),
            How::Regex(text) => {
                let regex =
                    RegexBuilder::new(text).case_insensitive(!look.is_exact).size_limit(LARGEST).build();
                Way::Regex(regex.map_err(refused)?)
            }
            How::Extension(list) => Way::Extension(list.clone()),
            How::Length(length) => Way::Length(*length),
            How::Kind(kind) => Way::Kind(*kind),
        };
        Ok(Self { way, reach: look.reach })
    }

    pub fn class(&self, name: &[u8]) -> Option<Class> {
        let is_met = match &self.way {
            Way::Text { needle, .. } => {
                return Self::best(needle, name, 0).or_else(|| self.pinyin_class(name));
            }
            Way::Glob { glob, .. } => return glob.matches(name).then_some(Class::Inside),
            Way::Word(needle) => {
                let class = |found: Range<usize>| Class::at(name, found.start, found.end);
                return Self::words(needle, name).map(class).min();
            }
            Way::Whole(needle) => needle.is_whole(name),
            Way::Start(needle) => needle.is_start(name),
            Way::End(needle) => needle.end(name).is_some(),
            Way::Regex(regex) => regex.is_match(name),
            Way::Extension(list) => {
                let own = String::from_utf8_lossy(extension(name).unwrap_or_default());
                list.iter().any(|one| {
                    one.eq_ignore_ascii_case(&own) || !own.is_ascii() && *one == own.to_lowercase()
                })
            }
            Way::Length(length) => {
                length.has(name.iter().filter(|byte| **byte & 0xc0 != 0x80).count() as u64)
            }
            Way::Kind(kind) => Kind::of(name) == *kind,
        };
        // these do not say how well it fits
        is_met.then_some(Class::Whole)
    }

    fn words(needle: &Needle, name: &[u8]) -> impl Iterator<Item = Range<usize>> {
        let mut from = 0;
        let all = std::iter::from_fn(move || {
            let found = needle.span(name, from)?;
            from = found.start + 1;
            Some(found)
        });
        all.filter(|found| is_word(name, found))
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
        let Way::Text { letters: Some(letters), .. } = &self.way else { return None };
        if !pinyin::has_han(name) {
            return None;
        }
        pinyin::matches(std::str::from_utf8(name).ok()?, letters)
    }

    /// Which part of the name to point out.
    pub fn mark(&self, name: &[u8]) -> Option<Range<usize>> {
        match &self.way {
            Way::Text { needle, .. } => needle.span(name, 0).or_else(|| self.pinyin(name)),
            Way::Glob { needle, .. } => needle.as_ref()?.span(name, 0),
            Way::Word(needle) => Self::words(needle, name).next(),
            Way::Whole(needle) => needle.is_whole(name).then_some(0..name.len()),
            Way::Start(needle) => needle.span(name, 0).filter(|found| found.start == 0),
            Way::End(needle) => needle.end(name),
            Way::Regex(regex) => regex.find(name).map(|found| found.range()),
            Way::Extension(_) | Way::Length(_) | Way::Kind(_) => None,
        }
    }

    /// Tests all these names at once. `codes` are theirs.
    pub fn scan(&self, part: &Part, names: Range<usize>, codes: &mut [u8]) {
        let (Way::Text { needle, .. }
        | Way::Glob { needle: Some(needle), .. }
        | Way::Word(needle)
        | Way::Whole(needle)
        | Way::Start(needle)
        | Way::End(needle)) = &self.way
        else {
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
                *code_ = code(match &self.way {
                    Way::Text { .. } => Self::best(needle, part.name(name), found - place(name)),
                    _ => self.class(part.name(name)),
                });
            }
            at = place(name + 1).max(found + 1);
        }
        if let Way::Text { letters: Some(_), .. } = &self.way {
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

/// What is wrong with a regular expression, without the picture of it.
fn refused(error: regex::Error) -> Problem {
    if matches!(error, regex::Error::CompiledTooBig(_)) {
        return Problem::LargeRegex;
    }
    let text = error.to_string();
    let last = text.lines().last().unwrap_or_default();
    Problem::Regex(last.strip_prefix("error: ").unwrap_or(last).trim().to_string())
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
            Self::Text(needle) => needle.end(name).is_some(),
            _ => self.is_whole(name),
        }
    }
}

/// Folders below each other, at least two of them.
pub struct Steps(Vec<Piece>);

impl Steps {
    fn new(parts: &[String]) -> Self {
        Self(parts.iter().map(|part| Piece::new(part)).collect())
    }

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
        // the one at the top has no name, but a path
        let below = volume.chain(folder).filter(|folder| volume.parent(*folder).is_some());
        let mut names = below.map(|folder| volume.folder_name(folder)).chain(volume.top_parts());
        self.0[..count].iter().enumerate().rev().all(|(i, piece)| {
            names.next().is_some_and(|name| if i == 0 { piece.is_end(name) } else { piece.is_whole(name) })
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
    /// The same, for the path as one text.
    Whole(usize),
    /// One of `Plan::paths`.
    Path(usize),
    /// The folder is one of `Plan::paths`.
    In(usize),
    /// Something in it meets one of `Plan::tests`.
    Child(usize),
    Fact(Fact),
}

/// What was typed, ready to be used.
#[derive(Default)]
pub struct Plan {
    pub tests: Vec<Test>,
    pub paths: Vec<Steps>,
    /// Of each group one has to be true, or not true if the first value is set.
    pub groups: Vec<Vec<(bool, Which)>>,
    pub same: Vec<Same>,
    /// The same as `groups`, for what is in a file.
    pub contents: Vec<Vec<(bool, Pattern)>>,
    /// There is something that can be found in a name.
    pub has_names: bool,
    /// Nothing is found if there is nothing in its name.
    pub needs_name: bool,
    /// Something has to be in a certain folder.
    pub has_paths: bool,
    /// It has to be known how much is in each folder.
    pub needs_sums: bool,
}

fn clock() -> Clock {
    Clock { now: time::local_seconds(), is_day_first: time::is_day_first(), utc: time::utc_seconds }
}

/// Whether nothing was typed that means anything.
pub fn is_nothing(text: &str) -> bool {
    let is_nothing =
        |asked: Asked| asked.groups.is_empty() && asked.same.is_empty() && asked.contents.is_empty();
    parse(text, clock()).is_ok_and(is_nothing)
}

/// Whether files have to be read to find this.
pub fn is_about_content(text: &str) -> bool {
    parse(text, clock()).is_ok_and(|asked| !asked.contents.is_empty())
}

/// Whether both find the same.
pub fn is_same(text: &str, other: &str) -> bool {
    let clock = clock();
    text == other || parse(text, clock).is_ok_and(|asked| parse(other, clock) == Ok(asked))
}

/// For something in a file, where `^` and `$` are the ends of a line.
fn in_text(look: &Look) -> Result<Pattern, Problem> {
    let pattern = match &look.how {
        How::Regex(text) => text.clone(),
        How::Word(text) => {
            // each Chinese letter is a word of its own, and nothing but Latin letters is next to them
            let end = |letter: Option<char>| match letter {
                Some(c) if c.is_ascii_alphanumeric() || c == '_' => r"(?-u:\b)",
                Some(c) if c.is_alphanumeric() && !pinyin::has_han(c.encode_utf8(&mut [0; 4]).as_bytes()) => {
                    r"\b"
                }
                _ => "",
            };
            format!("{}{}{}", end(text.chars().next()), regex::escape(text), end(text.chars().next_back()))
        }
        How::Text(text) => regex::escape(text),
        _ => return Err(Problem::Misplaced("content".into())),
    };
    let mut builder = regex::RegexBuilder::new(&pattern);
    builder.case_insensitive(!look.is_exact).multi_line(true).crlf(true).size_limit(LARGEST_IN_TEXT);
    builder.build().map_err(refused)
}

impl Plan {
    pub fn new(text: &str) -> Result<Self, Problem> {
        let Asked { atoms, groups, same, contents } = parse(text, clock())?;
        let regex = |(not, look): &(bool, Look)| Ok((*not, in_text(look)?));
        let contents: Result<Vec<Vec<(bool, Pattern)>>, Problem> =
            contents.iter().map(|group| group.iter().map(regex).collect()).collect();
        let (mut tests, mut paths, mut whiches) = (vec![], vec![], vec![]);
        for atom in &atoms {
            whiches.push(match atom {
                Atom::Name(look) => {
                    tests.push(Test::new(look)?);
                    let is_whole = look.reach == Reach::Path && matches!(look.how, How::Regex(_));
                    if is_whole { Which::Whole(tests.len() - 1) } else { Which::Name(tests.len() - 1) }
                }
                Atom::Child(look) => {
                    tests.push(Test::new(look)?);
                    Which::Child(tests.len() - 1)
                }
                Atom::Path(parts) => {
                    paths.push(Steps::new(parts));
                    Which::Path(paths.len() - 1)
                }
                Atom::In(parts) => {
                    paths.push(Steps::new(parts));
                    Which::In(paths.len() - 1)
                }
                Atom::Fact(fact) => Which::Fact(*fact),
                // none of the groups is about it
                Atom::Content(_) => Which::Fact(Fact::File),
            });
        }
        let which = |(not, atom): &(bool, usize)| (*not, whiches[*atom]);
        let groups: Vec<Vec<_>> = groups.iter().map(|group| group.iter().map(which).collect()).collect();
        let is_name = |term: &(bool, Which)| matches!(term, (false, Which::Name(test)) if tests[*test].reach != Reach::Path);
        let is_path = |term: &(bool, Which)| matches!(term, (false, Which::Path(_) | Which::In(_)));
        let is_sum =
            |term: &(bool, Which)| matches!(term, (_, Which::Fact(Fact::Size(_) | Fact::Children(..))));
        let (has_names, has_paths, needs_sums) = (
            groups.iter().flatten().any(is_name),
            groups.iter().flatten().any(is_path),
            groups.iter().flatten().any(is_sum),
        );
        let needs_name = groups.iter().any(|group| group.iter().all(is_name));
        let contents = contents?;
        Ok(Self { tests, paths, groups, same, contents, has_names, needs_name, has_paths, needs_sums })
    }

    /// The user has typed something about where it is.
    pub fn names_a_place(&self) -> bool {
        let is_about_path = |term: &(bool, Which)| match term {
            (false, Which::Name(test) | Which::Whole(test)) => self.tests[*test].reach == Reach::Path,
            _ => false,
        };
        self.has_paths || self.groups.iter().flatten().any(is_about_path)
    }

    /// Whether this folder is part of a path that was typed.
    pub fn is_typed(&self, volume: &Volume, folder: u32) -> bool {
        self.groups.iter().flatten().any(|term| match term {
            (false, Which::Path(path) | Which::In(path)) => self.paths[*path].name(volume, folder),
            _ => false,
        })
    }

    /// What the name alone decides. Nothing if it cannot match whatever else is true.
    pub fn judge(&self, class_of: impl Fn(usize) -> Option<Class>) -> Option<Judged> {
        let mut judged = Judged { class: Class::Whole, open: 0, is_found: false };
        let reach = |test: usize| self.tests[test].reach;
        for (i, group) in self.groups.iter().enumerate() {
            let found = group.iter().filter_map(|term| match term {
                (false, Which::Name(test)) => Some((class_of(*test)?, reach(*test) != Reach::Path)),
                _ => None,
            });
            if let Some((best, _)) = found.clone().min_by_key(|(class, _)| *class) {
                judged.class = judged.class.max(best);
                judged.is_found |= found.into_iter().any(|(_, is_name)| is_name);
                continue;
            }
            let is_met = |term: &(bool, Which)| match term {
                (true, Which::Name(test)) => reach(*test) != Reach::Path && class_of(*test).is_none(),
                _ => false,
            };
            if !group.iter().any(is_met) {
                judged.open |= 1 << i;
            }
        }
        let can_be_met = |(_, group): (usize, &Vec<(bool, Which)>)| {
            group.iter().any(|(not, which)| match which {
                Which::Name(test) => match reach(*test) {
                    Reach::Name => false,
                    Reach::Folders => !not && judged.is_found,
                    Reach::Path => true,
                },
                _ => true,
            })
        };
        let mut open = self.groups.iter().enumerate().filter(|(i, _)| judged.open & 1 << i != 0);
        open.all(can_be_met).then_some(judged)
    }
}

/// What a name says about whether something is wanted.
#[derive(Clone, Copy)]
pub struct Judged {
    /// How well it matches.
    pub class: Class,
    /// A bit for each group that depends on something else.
    pub open: u64,
    /// Something was found in it.
    pub is_found: bool,
}

/// A name and what is known about it.
pub struct Name<'a> {
    pub bytes: &'a [u8],
    pub kind: Kind,
    pub judged: Judged,
}

impl<'a> Name<'a> {
    pub fn new(bytes: &'a [u8], judged: Judged) -> Self {
        Self { bytes, kind: Kind::of(bytes), judged }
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
