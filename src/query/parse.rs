//! What the user has typed, taken apart. The words before a colon are those of Everything.

use super::rank::Kind;
use super::when::{Clock, when};

/// From the first value to the last one. There is none if the first one is larger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: u64,
    pub to: u64,
}

impl Span {
    const fn only(value: u64) -> Self {
        Self { from: value, to: value }
    }

    pub fn has(self, value: u64) -> bool {
        self.from <= value && value <= self.to
    }
}

/// How a name is compared with what was typed.
#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// Anywhere in the name.
    Text(String),
    /// The same, but not as a part of a longer word.
    Word(String),
    Whole(String),
    /// The whole name, with `*` and `?` in it.
    Glob(String),
    Start(String),
    End(String),
    Regex(String),
    /// One of these, in lower case. An empty one stands for a name without any.
    Extension(Vec<String>),
    /// So many letters.
    Length(Span),
    Kind(Kind),
}

/// Where it may be found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// Only in the name.
    Name,
    /// In the name of a folder that it is in as well, if there is something else in the name.
    Folders,
    /// Anywhere in the path.
    Path,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub how: How,
    /// Upper and lower case are different.
    pub is_exact: bool,
    pub reach: Reach,
}

impl Look {
    const fn at_name(how: How) -> Self {
        Self { how, is_exact: false, reach: Reach::Name }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Count {
    All,
    Files,
    Folders,
}

/// What a name says nothing about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fact {
    File,
    Folder,
    /// In bytes.
    Size(Span),
    /// In seconds since 2000.
    Time(Span),
    /// How many folders it is in.
    Depth(Span),
    /// What is right in it.
    Children(Count, Span),
}

/// Something to look for.
#[derive(Clone, Debug, PartialEq)]
pub enum Atom {
    Name(Look),
    /// Folders below each other. The first one can be the end of a name, the last one the beginning.
    Path(Vec<String>),
    /// It is right in the folder with this path.
    In(Vec<String>),
    /// Something like that is right in it.
    Child(Look),
    Fact(Fact),
    /// It is in the file itself.
    Content(Look),
}

/// What files have in common that are there more than once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Same {
    Name,
    /// The name without the extension.
    Stem,
    Size,
    Time,
}

impl Same {
    fn word(self) -> &'static str {
        match self {
            Self::Name => "dupe",
            Self::Stem => "namepartdupe",
            Self::Size => "sizedupe",
            Self::Time => "dmdupe",
        }
    }
}

/// Why something that was typed cannot be used.
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// There is no such word.
    Unknown(String),
    /// Everything has it, but not this program.
    Unsupported(String),
    /// The word and what follows it.
    Value(String, String),
    /// It only works for the whole search.
    Misplaced(String),
    /// It would need too much memory.
    LargeRegex,
    /// Why it cannot be read.
    Regex(String),
    TooMuch,
}

#[derive(Debug, Default, PartialEq)]
pub struct Asked {
    pub atoms: Vec<Atom>,
    /// Every group has to be met, and one of them is enough for that. They are places in `atoms`, and whether it
    /// must not be there.
    pub groups: Vec<Vec<(bool, usize)>>,
    /// Only what is there more than once, with all of this in common.
    pub same: Vec<Same>,
    /// Like `groups`, for what is in the files. To find that out takes much longer than everything else.
    pub contents: Vec<Vec<(bool, Look)>>,
}

/// More groups would not fit into the bits of a number, and more names would need too much memory.
const MOST: usize = 64;
/// Groups in each other.
const DEEPEST: usize = 40;

pub fn parse(input: &str, clock: Clock) -> Result<Asked, Problem> {
    let mut parser = Parser { rest: input, depth: 0, clock, asked: Asked::default() };
    let all = parser.all(&Style::default())?;
    let mut asked = parser.asked;
    for group in groups(&all, false).ok_or(Problem::TooMuch)? {
        let look = |(not, atom): &(bool, usize)| match &asked.atoms[*atom] {
            Atom::Content(look) => Some((*not, look.clone())),
            _ => None,
        };
        let contents: Vec<(bool, Look)> = group.iter().filter_map(look).collect();
        match contents.len() {
            0 => asked.groups.push(group),
            all if all == group.len() => asked.contents.push(contents),
            // the names would have to be looked at again after the files
            _ => return Err(Problem::Misplaced("content".into())),
        }
    }
    Ok(asked)
}

/// What was typed, as it was typed.
enum Expr {
    /// Its place in `Asked::atoms`.
    One(usize),
    Not(Box<Self>),
    All(Vec<Self>),
    Any(Vec<Self>),
}

impl Expr {
    fn is_nothing(&self) -> bool {
        match self {
            Self::One(_) => false,
            Self::Not(inner) => inner.is_nothing(),
            Self::All(all) | Self::Any(all) => all.iter().all(Self::is_nothing),
        }
    }
}

/// The same as groups of which every one has to be met. Nothing if there are too many.
fn groups(expr: &Expr, is_not: bool) -> Option<Vec<Vec<(bool, usize)>>> {
    let mut met = vec![];
    match (expr, is_not) {
        (Expr::One(atom), _) => met.push(vec![(is_not, *atom)]),
        (Expr::Not(inner), _) => met = groups(inner, !is_not)?,
        (Expr::All(all), false) | (Expr::Any(all), true) => {
            for expr in all {
                met.append(&mut groups(expr, is_not)?);
                if met.len() > MOST {
                    return None;
                }
            }
        }
        (Expr::Any(all), false) | (Expr::All(all), true) => {
            met.push(vec![]);
            for expr in all {
                let choices = groups(expr, is_not)?;
                if met.len() * choices.len() > MOST {
                    return None;
                }
                let mut both = vec![];
                for (group, choice) in
                    met.iter().flat_map(|met| choices.iter().map(move |choice| (met, choice)))
                {
                    let mut group: Vec<(bool, usize)> = group.clone();
                    group.extend(choice);
                    group.sort_unstable_by_key(|(_, atom)| *atom);
                    group.dedup();
                    both.push(group);
                }
                met = both;
            }
        }
    }
    Some(met)
}

/// How the next word is to be read.
#[derive(Clone)]
struct Style {
    is_exact: bool,
    is_word: bool,
    /// The user has said whether it has to be the whole name.
    is_whole: Option<bool>,
    is_regex: bool,
    has_wildcards: bool,
    is_path: bool,
    /// It is about what is in a folder.
    is_child: bool,
    /// It is about what is in a file.
    is_content: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            is_exact: false,
            is_word: false,
            is_whole: None,
            is_regex: false,
            has_wildcards: true,
            is_path: false,
            is_child: false,
            is_content: false,
        }
    }
}

/// What a word before a colon stands for.
enum Meaning {
    /// Another way to read what follows.
    Style(fn(&mut Style)),
    /// Something by itself. A word that follows has to be met as well.
    Atom(Atom),
    Same(Same),
    /// The first part of a name.
    Letter(char),
    /// These have a value.
    Value(fn(&str, Clock) -> Value),
    Text(fn(String) -> How),
    Content,
    Extension,
    Folder,
}

/// What a value stands for; nothing if it is not there yet, and an error if it makes no sense.
type Value = Result<Option<Atom>, ()>;

fn meaning(word: &str) -> Result<Meaning, Problem> {
    use Meaning::{Letter, Text};
    let style = |change: fn(&mut Style)| Meaning::Style(change);
    let value = |read: fn(&str, Clock) -> Value| Meaning::Value(read);
    let fact = |fact| Meaning::Atom(Atom::Fact(fact));
    let kind = |kind| Meaning::Atom(Atom::Name(Look::at_name(How::Kind(kind))));
    Ok(match word {
        "case" => style(|style| style.is_exact = true),
        "nocase" => style(|style| style.is_exact = false),
        "ww" | "wholeword" => style(|style| style.is_word = true),
        "noww" | "nowholeword" => style(|style| style.is_word = false),
        "wfn" | "wholefilename" => style(|style| style.is_whole = Some(true)),
        "nowfn" | "nowholefilename" => style(|style| style.is_whole = Some(false)),
        "regex" => style(|style| style.is_regex = true),
        "noregex" => style(|style| style.is_regex = false),
        "wildcards" => style(|style| style.has_wildcards = true),
        "nowildcards" => style(|style| style.has_wildcards = false),
        "path" => style(|style| style.is_path = true),
        "nopath" => style(|style| style.is_path = false),
        "child" => style(|style| style.is_child = true),
        // these make no difference here
        "ascii" | "noascii" | "utf8" | "diacritics" | "nodiacritics" | "nofileonly" | "nofolderonly" => {
            style(|_| {})
        }
        "file" => fact(Fact::File),
        "folder" => fact(Fact::Folder),
        "empty" => fact(Fact::Children(Count::All, Span::only(0))),
        "root" => fact(Fact::Depth(Span::only(1))),
        "audio" => kind(Kind::Audio),
        "zip" => kind(Kind::Archive),
        "doc" => kind(Kind::Document),
        "exe" => kind(Kind::Program),
        "pic" | "image" => kind(Kind::Picture),
        "video" => kind(Kind::Video),
        "dupe" => Meaning::Same(Same::Name),
        "namepartdupe" => Meaning::Same(Same::Stem),
        "sizedupe" => Meaning::Same(Same::Size),
        "dmdupe" => Meaning::Same(Same::Time),
        "quot" => Letter('"'),
        "apos" => Letter('\''),
        "amp" => Letter('&'),
        "lt" => Letter('<'),
        "gt" => Letter('>'),
        "content" => Meaning::Content,
        "startwith" => Text(How::Start),
        "endwith" => Text(How::End),
        "ext" => Meaning::Extension,
        "parent" | "infolder" => Meaning::Folder,
        "size" => value(|text, _| Ok(spans(text, true, size)?.map(|size| Atom::Fact(Fact::Size(size))))),
        "dm" | "datemodified" | "date-modified" => value(|text, clock| {
            let time = |text: &str| when(text, clock).map(|span| (span, span));
            Ok(spans(text, false, time)?.map(|time| Atom::Fact(Fact::Time(time))))
        }),
        "len" => value(|text, _| {
            let length = spans(text, true, number)?;
            Ok(length.map(|length| Atom::Name(Look::at_name(How::Length(length)))))
        }),
        "parents" => {
            value(|text, _| Ok(spans(text, true, number)?.map(|depth| Atom::Fact(Fact::Depth(depth)))))
        }
        "childcount" => value(|text, _| children(text, Count::All)),
        "childfilecount" => value(|text, _| children(text, Count::Files)),
        "childfoldercount" => value(|text, _| children(text, Count::Folders)),
        "album" | "ansicontent" | "artist" | "attrib" | "attribdupe" | "attributes" | "bitdepth"
        | "comment" | "count" | "da" | "dadupe" | "dateaccessed" | "datecreated" | "daterun" | "dc"
        | "dcdupe" | "dimensions" | "dr" | "filelist" | "filelistfilename" | "frn" | "fsi" | "genre"
        | "height" | "orientation" | "rc" | "recentchange" | "runcount" | "shell" | "title" | "track"
        | "type" | "utf16becontent" | "utf16content" | "utf8content" | "width" => {
            return Err(Problem::Unsupported(word.into()));
        }
        _ => {
            let digits = word.strip_prefix('#').map(|digits| match digits.strip_prefix('x') {
                Some(digits) => u32::from_str_radix(digits, 16),
                None => digits.parse(),
            });
            let letter = digits.and_then(Result::ok).and_then(char::from_u32);
            Letter(letter.ok_or_else(|| Problem::Unknown(word.into()))?)
        }
    })
}

fn children(text: &str, count: Count) -> Value {
    Ok(spans(text, true, number)?.map(|span| Atom::Fact(Fact::Children(count, span))))
}

/// What a value stands for alone, and next to something like `>`.
type Meant = (Span, Span);

fn number(text: &str) -> Option<Meant> {
    text.parse().ok().map(|number| (Span::only(number), Span::only(number)))
}

/// `1.5mb`, or a word for some sizes.
fn size(text: &str) -> Option<Meant> {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    let (from, to) = match text {
        "empty" => (0, 0),
        "tiny" => (1, 10 * KB),
        "small" => (10 * KB + 1, 100 * KB),
        "medium" => (100 * KB + 1, MB),
        "large" => (MB + 1, 16 * MB),
        "huge" => (16 * MB + 1, 128 * MB),
        "gigantic" => (128 * MB + 1, u64::MAX),
        _ => {
            let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
            let (digits, unit) = text.split_at(end);
            let unit = match unit {
                "" | "b" => 1,
                "k" | "kb" => KB,
                "m" | "mb" => MB,
                "g" | "gb" => KB * MB,
                "t" | "tb" => MB * MB,
                _ => return None,
            };
            let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
            let step = unit / 10_u64.checked_pow(part.len() as u32)?;
            let more: f64 = if part.is_empty() { 0.0 } else { format!("0.{part}").parse().ok()? };
            let from =
                whole.parse::<u64>().ok()?.checked_mul(unit)?.checked_add((more * unit as f64) as u64)?;
            // `5mb` is anything that would be written like that
            return Some((Span { from, to: from.checked_add(step.max(1) - 1)? }, Span::only(from)));
        }
    };
    Some((Span { from, to }, Span { from, to }))
}

/// A value, everything above or below one, or from one to another. Nothing if there is no value yet.
fn spans(text: &str, has_dash: bool, one: impl Fn(&str) -> Option<Meant>) -> Result<Option<Span>, ()> {
    const NONE: Span = Span { from: 1, to: 0 };
    let text = text.to_lowercase();
    let compared = |value: &str| one(value).map(|(_, span)| span).ok_or(());
    for sign in ["<=", ">=", "==", "<", ">", "="] {
        let Some(value) = text.strip_prefix(sign) else { continue };
        if value.is_empty() {
            return Ok(None);
        }
        let Span { from, to } = compared(value)?;
        return Ok(Some(match sign {
            "<=" => Span { from: 0, to },
            ">=" => Span { from, to: u64::MAX },
            "<" => from.checked_sub(1).map_or(NONE, |to| Span { from: 0, to }),
            ">" => to.checked_add(1).map_or(NONE, |from| Span { from, to: u64::MAX }),
            _ => Span { from, to },
        }));
    }
    if text.is_empty() || text == ".." {
        return Ok(None);
    }
    let dash =
        || text.split_once('-').filter(|(first, last)| has_dash && !first.is_empty() && !last.is_empty());
    let Some((first, last)) = text.split_once("..").or_else(dash) else {
        return one(&text).map(|(span, _)| Some(span)).ok_or(());
    };
    let from = if first.is_empty() { 0 } else { compared(first)?.from };
    let to = if last.is_empty() { u64::MAX } else { compared(last)?.to };
    Ok(Some(Span { from, to }))
}

struct Parser<'a> {
    rest: &'a str,
    /// So many groups are open.
    depth: usize,
    clock: Clock,
    asked: Asked,
}

impl Parser<'_> {
    fn next_if(&mut self, wanted: char) -> bool {
        let rest = self.rest.strip_prefix(wanted);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn one(&mut self, atom: Atom) -> Expr {
        let atoms = &mut self.asked.atoms;
        let known = atoms.iter().position(|other| *other == atom);
        Expr::One(known.unwrap_or_else(|| {
            atoms.push(atom);
            atoms.len() - 1
        }))
    }

    /// What a `word` stands for that comes with its own meaning.
    fn about(&mut self, atom: Atom, style: &Style, word: String) -> Result<Expr, Problem> {
        match atom {
            Atom::Name(look) if style.is_child => Ok(self.one(Atom::Child(look))),
            _ if style.is_child => Err(Problem::Misplaced(word)),
            atom => Ok(self.one(atom)),
        }
    }

    /// Up to the end of the group.
    fn all(&mut self, style: &Style) -> Result<Expr, Problem> {
        let mut all: Vec<Vec<Expr>> = vec![];
        let mut has_bar = false;
        loop {
            self.rest = self.rest.trim_start();
            if self.next_if('|') {
                has_bar = true;
                continue;
            }
            if self.rest.is_empty() || self.depth > 0 && self.rest.starts_with('>') {
                break;
            }
            if self.next_if('>') {
                continue;
            }
            let same = self.asked.same.len();
            let expr = self.item(style)?;
            if self.asked.atoms.len() > MOST {
                return Err(Problem::TooMuch);
            }
            if let Some(same) = self.asked.same.get(same)
                && (has_bar || self.rest.trim_start().starts_with('|'))
            {
                return Err(Problem::Misplaced(same.word().into()));
            }
            if expr.is_nothing() {
                continue;
            }
            match all.last_mut() {
                Some(any) if has_bar => any.push(expr),
                _ => all.push(vec![expr]),
            }
            has_bar = false;
        }
        Ok(Expr::All(all.into_iter().map(Expr::Any).collect()))
    }

    /// A word or a group, and everything that is said about it.
    fn item(&mut self, style: &Style) -> Result<Expr, Problem> {
        let mut is_not = false;
        while self.next_if('!') {
            is_not = !is_not;
        }
        let mut all = vec![];
        self.conditions(style.clone(), is_not, &mut all)?;
        let all = Expr::All(all);
        Ok(if is_not && !all.is_nothing() { Expr::Not(Box::new(all)) } else { all })
    }

    fn conditions(&mut self, mut style: Style, is_not: bool, all: &mut Vec<Expr>) -> Result<(), Problem> {
        if style.is_content {
            return self.content(style, all);
        }
        let mut start = String::new();
        while let Some((word, rest)) = condition(self.rest) {
            let meaning = meaning(&word)?;
            self.rest = rest;
            match meaning {
                Meaning::Style(change) => change(&mut style),
                Meaning::Atom(atom) => all.push(self.about(atom, &style, word)?),
                Meaning::Same(_) if is_not || style.is_child || self.depth > 0 => {
                    return Err(Problem::Misplaced(word));
                }
                Meaning::Same(same) => {
                    if !self.asked.same.contains(&same) {
                        self.asked.same.push(same);
                    }
                }
                Meaning::Letter(letter) => {
                    start.push(letter);
                    break;
                }
                Meaning::Value(read) => {
                    let value = self.value();
                    match read(&value, self.clock) {
                        Ok(Some(atom)) => all.push(self.about(atom, &style, word)?),
                        Ok(None) => {}
                        Err(()) => return Err(Problem::Value(word, value)),
                    }
                    return Ok(());
                }
                Meaning::Text(how) => {
                    let text = self.word();
                    if !text.is_empty() {
                        all.push(self.look(how(text), Reach::Name, &style));
                    }
                    return Ok(());
                }
                Meaning::Content if style.is_child => return Err(Problem::Misplaced(word)),
                Meaning::Content => {
                    style.is_content = true;
                    return self.content(style, all);
                }
                Meaning::Extension => {
                    let one = |part: &str| part.trim().trim_start_matches('.').to_lowercase();
                    let list = self.word().split([';', ',']).map(one).collect();
                    all.push(self.look(How::Extension(list), Reach::Name, &style));
                    // a folder has none, whatever its name is
                    if !style.is_child {
                        all.push(self.one(Atom::Fact(Fact::File)));
                    }
                    return Ok(());
                }
                Meaning::Folder if style.is_child => return Err(Problem::Misplaced(word)),
                Meaning::Folder => {
                    let path = self.word();
                    let parts: Vec<&str> = path.split(SLASHES).filter(|part| !part.is_empty()).collect();
                    if let Some(first) = parts.first() {
                        // only a drive has nothing before it
                        let before = (!is_drive(first)).then_some("");
                        let parts = before.into_iter().chain(parts).chain([""]).map(String::from).collect();
                        all.push(self.one(Atom::In(parts)));
                    }
                    return Ok(());
                }
            }
        }
        if start.is_empty() && self.next_if('<') {
            all.push(self.group(&style)?);
            return Ok(());
        }
        let word = start + &if style.is_regex { self.regex() } else { self.word() };
        if !word.is_empty() {
            all.extend(self.plain(word, &style));
        }
        Ok(())
    }

    /// Everything until the `>`.
    fn group(&mut self, style: &Style) -> Result<Expr, Problem> {
        if self.depth == DEEPEST {
            return Err(Problem::TooMuch);
        }
        self.depth += 1;
        let all = self.all(style)?;
        self.depth -= 1;
        self.next_if('>');
        Ok(all)
    }

    /// Something in a file. How to look for it can be said before or after the colon.
    fn content(&mut self, mut style: Style, all: &mut Vec<Expr>) -> Result<(), Problem> {
        while let Some((word, rest)) = condition(self.rest) {
            match meaning(&word) {
                Ok(Meaning::Style(change)) => change(&mut style),
                Ok(Meaning::Content) => {}
                _ => break,
            }
            self.rest = rest;
        }
        if self.next_if('<') {
            all.push(self.group(&style)?);
            return Ok(());
        }
        let text = if style.is_regex { self.regex() } else { self.code() };
        if !text.is_empty() {
            let how = match style {
                Style { is_regex: true, .. } => How::Regex(text),
                Style { is_word: true, .. } => How::Word(text),
                _ => How::Text(text),
            };
            let look = Look { how, is_exact: style.is_exact, reach: Reach::Name };
            all.push(self.one(Atom::Content(look)));
        }
        Ok(())
    }

    fn look(&mut self, how: How, reach: Reach, style: &Style) -> Expr {
        let look = Look { how, is_exact: style.is_exact, reach };
        self.one(if style.is_child {
            Atom::Child(Look { reach: Reach::Name, ..look })
        } else {
            Atom::Name(look)
        })
    }

    fn plain(&mut self, word: String, style: &Style) -> Option<Expr> {
        if !style.is_regex && !style.is_child {
            if word.contains(SLASHES) {
                let last = word.split(SLASHES).count() - 1;
                let parts = word.split(SLASHES).enumerate();
                let parts = parts.filter(|(i, part)| !part.is_empty() || *i == 0 || *i == last);
                let parts: Vec<String> = parts.map(|(_, part)| part.to_string()).collect();
                return parts.iter().any(|part| !part.is_empty()).then(|| self.one(Atom::Path(parts)));
            }
            if is_drive(&word) {
                return Some(self.one(Atom::Path(vec![word, String::new()])));
            }
        }
        let is_glob = style.has_wildcards && word.contains(['*', '?']);
        let (how, reach) = match style.is_whole {
            _ if style.is_regex => (How::Regex(word), Reach::Name),
            Some(false) if is_glob => (How::Glob(format!("*{word}*")), Reach::Folders),
            _ if is_glob => (How::Glob(word), Reach::Folders),
            Some(true) => (How::Whole(word), Reach::Name),
            _ if style.is_word => (How::Word(word), Reach::Folders),
            _ => (How::Text(word), Reach::Folders),
        };
        Some(self.look(how, if style.is_path { Reach::Path } else { reach }, style))
    }

    /// Up to a space or something with a meaning. Quotes keep everything together.
    fn take(&mut self, mut is_end: impl FnMut(char) -> bool) -> String {
        let (rest, mut text, mut is_quoted) = (self.rest, String::new(), false);
        let mut letters = rest.char_indices();
        let end = loop {
            match letters.next() {
                None => break rest.len(),
                Some((_, '"')) => is_quoted = !is_quoted,
                Some((at, letter)) if !is_quoted && (letter.is_whitespace() || is_end(letter)) => break at,
                Some((_, letter)) => text.push(letter),
            }
        };
        self.rest = &rest[end..];
        text
    }

    fn word(&mut self) -> String {
        self.take(|letter| matches!(letter, '|' | '<' | '>'))
    }

    /// The same, but `Vec<u8>` and `a->b` stay together.
    fn code(&mut self) -> String {
        let (is_inside, mut depth) = (self.depth > 0, 0);
        self.take(|letter| {
            match letter {
                '|' => return true,
                '<' => depth += 1,
                '>' if depth > 0 => depth -= 1,
                '>' => return is_inside,
                _ => {}
            }
            false
        })
    }

    /// The same, but something like `>` can come first.
    fn value(&mut self) -> String {
        let rest = self.rest.trim_start_matches(['<', '>', '=']);
        let operator = &self.rest[..self.rest.len() - rest.len()];
        self.rest = rest;
        operator.to_string() + &self.word()
    }

    /// `|`, `<` and `>` belong to it, but not one that ends a group.
    fn regex(&mut self) -> String {
        let (is_inside, mut depth, mut is_escaped) = (self.depth > 0, 0, false);
        self.take(|letter| {
            match letter {
                _ if is_escaped => {}
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            is_escaped = letter == '\\' && !is_escaped;
            is_inside && depth <= 0 && letter == '>'
        })
    }
}

/// A word with a colon after it, in lower case, and what follows. A single letter is a drive.
fn condition(text: &str) -> Option<(String, &str)> {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '#';
    let (word, rest) = text.split_at(text.find(|c| !is_part(c))?);
    let rest = rest.strip_prefix(':')?;
    let is_word = word.len() > 1
        && word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '#')
        && !word[1..].contains('#');
    is_word.then(|| (word.to_ascii_lowercase(), rest))
}

const SLASHES: [char; 2] = ['\\', '/'];

fn is_drive(text: &str) -> bool {
    matches!(text.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::super::when::tests::CLOCK;
    use super::*;

    /// `(a or b) and c` as `a|b & c`.
    fn shown(input: &str) -> String {
        let asked = match parse(input, CLOCK) {
            Ok(asked) => asked,
            Err(problem) => return format!("{problem:?}"),
        };
        let span = |span: Span| match span {
            Span { from, to: u64::MAX } => format!("{from}.."),
            Span { from, to } if from == to => from.to_string(),
            Span { from, to } => format!("{from}..{to}"),
        };
        let look = |look: &Look| {
            let how = match &look.how {
                How::Text(text) => text.clone(),
                How::Word(text) => format!("word({text})"),
                How::Whole(text) => format!("whole({text})"),
                How::Glob(text) => format!("glob({text})"),
                How::Start(text) => format!("start({text})"),
                How::End(text) => format!("end({text})"),
                How::Regex(text) => format!("regex({text})"),
                How::Extension(list) => format!("ext({})", list.join(",")),
                How::Length(length) => format!("len({})", span(*length)),
                How::Kind(kind) => format!("{kind:?}"),
            };
            let exact = if look.is_exact { "exact " } else { "" };
            let path = if look.reach == Reach::Path { "path " } else { "" };
            format!("{exact}{path}{how}")
        };
        let atom = |atom: &Atom| match atom {
            Atom::Name(name) => look(name),
            Atom::Path(parts) => format!("[{}]", parts.join("/")),
            Atom::In(parts) => format!("in[{}]", parts.join("/")),
            Atom::Child(child) => format!("child({})", look(child)),
            Atom::Fact(Fact::Size(size)) => format!("size({})", span(*size)),
            Atom::Fact(Fact::Time(time)) => format!("time({})", span(*time)),
            Atom::Fact(Fact::Depth(depth)) => format!("depth({})", span(*depth)),
            Atom::Fact(Fact::Children(count, children)) => format!("{count:?}({})", span(*children)),
            Atom::Fact(fact) => format!("{fact:?}").to_lowercase(),
            Atom::Content(content) => format!("content({})", look(content)),
        };
        let term = |(not, place): &(bool, usize)| {
            format!("{}{}", if *not { "!" } else { "" }, atom(&asked.atoms[*place]))
        };
        let group = |group: &Vec<(bool, usize)>| group.iter().map(term).collect::<Vec<_>>().join("|");
        let same = asked.same.iter().map(|same| format!("same {same:?}"));
        asked.groups.iter().map(group).chain(same).collect::<Vec<_>>().join(" & ")
    }

    fn check(list: &[(&str, &str)]) {
        for (input, expected) in list {
            assert_eq!(shown(input), *expected, "{input:?}");
        }
    }

    #[test]
    fn words_are_all_wanted_and_a_bar_leaves_the_choice() {
        check(&[
            ("a b", "a & b"),
            ("a b|c", "a & b|c"),
            ("  a |  b ", "a|b"),
            ("!a !b|c", "!a & !b|c"),
            ("!!a", "a"),
            ("wow!", "wow!"),
            ("a a|b a", "a & a|b & a"),
        ]);
    }

    #[test]
    fn quotes_keep_things_together() {
        check(&[
            (r#""x y" z"#, "x y & z"),
            (r#"!"x | !y""#, "!x | !y"),
            (r#"my" "file"#, "my file"),
            (r#"  "a b"#, "a b"),
            (r#""size:1""#, "size:1"),
            (r#"case:"A B""#, "exact A B"),
        ]);
    }

    #[test]
    fn wildcards_and_paths_are_recognized() {
        check(&[
            ("*.pdf", "glob(*.pdf)"),
            ("a?c", "glob(a?c)"),
            (r"docs\read", "[docs/read]"),
            (r"!\appdata\", "![/appdata/]"),
            ("src/main.rs", "[src/main.rs]"),
            (r#""c:\program files\""#, "[c:/program files/]"),
            (r"docs\\*.md", "[docs/*.md]"),
            ("d:", "[d:/]"),
            (r"C:\x|d:", r"[C:/x]|[d:/]"),
        ]);
    }

    #[test]
    fn what_is_not_finished_yet_does_no_harm() {
        for nothing in [
            "",
            "   ",
            "|",
            "!",
            "! |",
            "\"",
            "\"\"",
            " | | ",
            r"\",
            "/",
            "!\"",
            "<",
            ">",
            "<>",
            "!<",
            "< | >",
            "size:",
            "size:>",
            "size:<=",
            "dm:",
            "dm:>",
            "dm:..",
            "len:",
            "regex:",
            "case:",
            "!case:",
            "startwith:",
            "parent:",
            r"parent:\",
            "child:",
            "path:|",
        ] {
            assert_eq!(shown(nothing), "", "{nothing:?}");
        }
        check(&[
            ("a |", "a"),
            ("| a", "a"),
            ("a | | b", "a|b"),
            ("a !", "a"),
            ("a size:> b", "a & b"),
            ("<a|b", "a|b"),
            ("a> b", "a & b"),
        ]);
    }

    #[test]
    fn groups_can_be_chosen_and_left_out() {
        check(&[
            ("<a b>|c", "a|c & b|c"),
            ("<a b>|<c d>", "a|c & a|d & b|c & b|d"),
            ("!<a|b>", "!a & !b"),
            ("!<a b>", "!a|!b"),
            ("x !<a !<b|c>>", "x & !a|b|c"),
            ("<<a>>b", "a & b"),
            ("file:<a|b>", "file & a|b"),
            ("!file:a", "!file|!a"),
            ("case:<A b>|c", "exact A|c & exact b|c"),
            ("<a|b>|a", "a|b"),
        ]);
    }

    #[test]
    fn a_word_can_be_read_in_other_ways() {
        check(&[
            ("case:README", "exact README"),
            ("CASE:nocase:a", "a"),
            ("ww:app wholeword:noww:x", "word(app) & x"),
            ("wfn:a.txt nowfn:*.t", "whole(a.txt) & glob(**.t*)"),
            ("wfn:*.t", "glob(*.t)"),
            ("nowildcards:a*b", "a*b"),
            ("path:src", "path src"),
            (r"path:src\a", "[src/a]"),
            ("child:*.mp3", "child(glob(*.mp3))"),
            ("child:<a|b>", "child(a)|child(b)"),
            ("child:ext:mp3", "child(ext(mp3))"),
            ("ascii:diacritics:a", "a"),
        ]);
    }

    #[test]
    fn what_is_in_files_is_kept_apart() {
        let contents = |input: &str| {
            let asked = parse(input, CLOCK).unwrap();
            let look = |(not, look): &(bool, Look)| {
                let exact = if look.is_exact { "exact " } else { "" };
                format!("{}{exact}{:?}", if *not { "!" } else { "" }, look.how)
            };
            let groups: Vec<String> = asked
                .contents
                .iter()
                .map(|group| group.iter().map(look).collect::<Vec<_>>().join("|"))
                .collect();
            (groups.join(" & "), asked.groups.len())
        };
        for (input, expected, others) in [
            ("content:foo", r#"Text("foo")"#, 0),
            ("a content:\"b c\" d", r#"Text("b c")"#, 2),
            ("!content:foo ext:rs", r#"!Text("foo")"#, 2),
            ("content:a|content:b", r#"Text("a")|Text("b")"#, 0),
            ("!<content:a|content:b>", r#"!Text("a") & !Text("b")"#, 0),
            ("content:a content:b", r#"Text("a") & Text("b")"#, 0),
            ("case:content:Foo", r#"exact Text("Foo")"#, 0),
            ("content:case:ww:Foo", r#"exact Word("Foo")"#, 0),
            (r"regex:content:^use\s", r#"Regex("^use\\s")"#, 0),
            (r"content:regex:(a|b)>c x", r#"Regex("(a|b)>c")"#, 1),
            ("content:http://a", r#"Text("http://a")"#, 0),
            (r"content:C:\a", r#"Text("C:\\a")"#, 0),
            ("content:<a|b>", r#"Text("a")|Text("b")"#, 0),
            ("!content:<a b>", r#"!Text("a")|!Text("b")"#, 0),
            ("content:case:<a regex:^b>", r#"exact Text("a") & exact Regex("^b")"#, 0),
            ("content:Vec<u8> x", r#"Text("Vec<u8>")"#, 1),
            ("content:a->b", r#"Text("a->b")"#, 0),
            ("<content:Vec<u8>|content:b> x", r#"Text("Vec<u8>")|Text("b")"#, 1),
            ("content:https://a content:size:x", r#"Text("https://a") & Text("size:x")"#, 0),
            ("content: a", "", 1),
            ("content:", "", 0),
        ] {
            assert_eq!(contents(input), (expected.to_string(), others), "{input}");
        }
    }

    #[test]
    fn a_regular_expression_is_left_as_it_is() {
        check(&[
            (r"regex:^IMG_\d+(a|b)|c$ x", r"regex(^IMG_\d+(a|b)|c$) & x"),
            (r#"regex:"\d \d""#, r"regex(\d \d)"),
            (r"case:regex:A\\B", r"exact regex(A\\B)"),
            ("<regex:(?<n>a)>|b", "regex((?<n>a))|b"),
            (r"<regex:\(a>|b", r"regex(\(a)|b"),
            ("regex:a>b", "regex(a>b)"),
            ("path:regex:a", "path regex(a)"),
        ]);
    }

    #[test]
    fn conditions_have_values() {
        check(&[
            ("ext:JPG;.png", "ext(jpg,png) & file"),
            ("ext:", "ext() & file"),
            ("!ext:a", "!ext(a)|!file"),
            ("startwith:a endwith:\"b c\"", "start(a) & end(b c)"),
            ("len:>10", "len(11..)"),
            ("parents:2..3", "depth(2..3)"),
            (r"parent:c:\windows\", "in[c:/windows/]"),
            ("parent:src", "in[/src/]"),
            ("empty:|childcount:5", "All(0)|All(5)"),
            ("childfilecount:0 childfoldercount:<3", "Files(0) & Folders(0..2)"),
            ("audio:|pic:x", "Audio|Picture & Audio|x"),
            ("file: folder:a", "file & folder & a"),
            ("root:", "depth(1)"),
            ("dm:today", "time(851731200..851817599)"),
            ("dm:<2026-12-28", "time(0..851731199)"),
        ]);
    }

    #[test]
    fn sizes_have_units_and_names() {
        check(&[
            ("size:5", "size(5)"),
            ("size:1kb", "size(1024..2047)"),
            ("size:=1KB", "size(1024)"),
            ("size:1.5kb", "size(1536..1637)"),
            ("size:>1mb", "size(1048577..)"),
            ("size:>=1mb", "size(1048576..)"),
            ("size:<1k", "size(0..1023)"),
            ("size:<=1k", "size(0..1024)"),
            ("size:1kb..2kb", "size(1024..2048)"),
            ("size:1kb-2kb", "size(1024..2048)"),
            ("size:1kb..", "size(1024..)"),
            ("size:<0", "size(1..0)"),
            ("size:tiny", "size(1..10240)"),
            ("size:>medium", "size(1048577..)"),
            ("<size:>1kb>|a", "size(1025..)|a"),
            ("size:>99999999999tb", r#"Value("size", ">99999999999tb")"#),
        ]);
    }

    #[test]
    fn letters_that_have_a_meaning_can_be_written_as_words() {
        check(&[("lt:a", "<a"), ("#x4e2d:国", "中国"), ("#65:", "A"), ("amp:", "&")]);
    }

    #[test]
    fn what_cannot_be_used_is_reported() {
        check(&[
            ("foo:1", r#"Unknown("foo")"#),
            ("ab:", r#"Unknown("ab")"#),
            ("#xzz:", r##"Unknown("#xzz")"##),
            ("a dc:today", r#"Unsupported("dc")"#),
            ("utf8content:x", r#"Unsupported("utf8content")"#),
            ("content:x|a", r#"Misplaced("content")"#),
            ("!<content:x a>", r#"Misplaced("content")"#),
            ("child:content:x", r#"Misplaced("content")"#),
            ("child:size:>1", r#"Misplaced("size")"#),
            ("child:folder:", r#"Misplaced("folder")"#),
            ("child:dupe:", r#"Misplaced("dupe")"#),
            (r"child:parent:x", r#"Misplaced("parent")"#),
            ("child:pic:", "child(Picture)"),
            ("a|dupe:", r#"Misplaced("dupe")"#),
            ("sizedupe: | a", r#"Misplaced("sizedupe")"#),
            ("a|b dupe: c|d", "a|b & c|d & same Name"),
            ("size:big", r#"Value("size", "big")"#),
            ("size:1.2.3kb", r#"Value("size", "1.2.3kb")"#),
            ("dm:soon", r#"Value("dm", "soon")"#),
            ("!dupe:", r#"Misplaced("dupe")"#),
            ("<sizedupe:>|a", r#"Misplaced("sizedupe")"#),
            ("dupe: sizedupe:*.jpg", "glob(*.jpg) & same Name & same Size"),
        ]);
        let many =
            |count: usize, between: &str| (0..count).map(|i| i.to_string()).collect::<Vec<_>>().join(between);
        assert_ne!(shown(&many(64, " ")), "TooMuch");
        assert_ne!(shown(&many(64, "|")), "TooMuch");
        assert_eq!(shown(&many(65, " ")), "TooMuch");
        assert_eq!(shown(&many(65, "|")), "TooMuch");
        assert_eq!(shown("<a b c d>|<e f g h>|<i j k l>|<m n>"), "TooMuch");
        assert_eq!(shown(&"<".repeat(100_000)), "TooMuch");
        assert_eq!(shown(&"!".repeat(100_000)), "");
    }

    #[test]
    fn nothing_that_can_be_typed_does_harm() {
        const PARTS: [&str; 26] = [
            "a", " ", "|", "!", "<", ">", "\"", "size:", "dm:", "regex:", "ext:", "child:", "case:", "1",
            "2024-", "..", "=", "\\", "*", "(", ")", "中", "#x", ":", "dupe:", "-",
        ];
        let mut seed: u64 = 5;
        for _ in 0..100_000 {
            let mut text = String::new();
            for _ in 0..12 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                text += PARTS[(seed >> 33) as usize % PARTS.len()];
            }
            if let Ok(asked) = parse(&text, CLOCK) {
                assert!(asked.groups.len() <= MOST, "{text}");
                assert!(asked.groups.iter().flatten().all(|(_, atom)| *atom < asked.atoms.len()), "{text}");
            }
        }
    }
}
