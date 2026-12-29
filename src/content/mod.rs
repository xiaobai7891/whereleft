//! Looks for text in files. They are read each time, and nothing of it is kept.

mod office;
pub mod pdf;
pub mod search;
mod text;

use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::ops::Range;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use regex::Regex;

/// Larger files are left out, unless the user has asked for files of a certain size.
pub const LARGE: u64 = 10 << 20;
pub const LARGEST: u64 = 100 << 20;

/// Where something was found.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// The first one is 1. There is none in a document.
    pub number: Option<u32>,
    /// What is written there, or the part of it that matters.
    pub text: String,
    /// What was looked for.
    pub marks: Vec<Range<usize>>,
}

/// What to look for.
pub struct Wanted {
    /// One of each has to be there, or not be there if the first value is set.
    groups: Vec<Vec<(bool, Regex)>>,
    /// Larger files are not read.
    pub limit: u64,
    /// Several large files at once would take too much memory.
    large: Mutex<()>,
}

/// How it went with one file.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Without a line if it was looked for what is not there.
    Found(Option<Line>),
    Nothing,
    /// It is too large, or cannot be read.
    Skipped,
}

impl Wanted {
    pub fn new(groups: Vec<Vec<(bool, Regex)>>, limit: u64) -> Self {
        Self { groups, limit, large: Mutex::new(()) }
    }

    pub fn look_into(&self, path: &Path, pdf: &mut pdf::Reader) -> Outcome {
        let is_large = self.limit > LARGE && fs::metadata(path).is_ok_and(|about| about.len() > LARGE);
        let _alone = is_large.then(|| self.large.lock().unwrap_or_else(PoisonError::into_inner));
        match read(path, self.limit, pdf) {
            Ok(Some((text, has_lines))) => match self.find(&text, has_lines) {
                Some(line) => Outcome::Found(line),
                None => Outcome::Nothing,
            },
            // there is no text in it
            Ok(None) => Outcome::Nothing,
            Err(_) => Outcome::Skipped,
        }
    }

    /// Nothing if it is not what the user is looking for.
    pub fn find(&self, text: &str, has_lines: bool) -> Option<Option<Line>> {
        let mut first: Option<Range<usize>> = None;
        for group in &self.groups {
            let mut is_met = false;
            for (not, regex) in group {
                match (not, regex.find(text)) {
                    (false, Some(found)) => {
                        is_met = true;
                        if first.as_ref().is_none_or(|first| found.start() < first.start) {
                            first = Some(found.range());
                        }
                    }
                    (true, None) => is_met = true,
                    _ => {}
                }
            }
            if !is_met {
                return None;
            }
        }
        Some(first.map(|found| self.line(text, found, has_lines)))
    }

    fn line(&self, text: &str, found: Range<usize>, has_lines: bool) -> Line {
        /// So much is shown at most, and so much of it before what was found.
        const LONGEST: usize = 300;
        const BEFORE: usize = 40;
        // it may begin with the end of the line before
        let blank = &text[found.clone()];
        let blank = Some(blank.len() - blank.trim_start().len()).filter(|length| *length < found.len());
        let found = found.start + blank.unwrap_or(0)..found.end;
        let start = text[..found.start].rfind('\n').map_or(0, |at| at + 1);
        let number =
            has_lines.then(|| text[..start].bytes().filter(|byte| *byte == b'\n').count() as u32 + 1);
        let end = text[found.start..].find('\n').map_or(text.len(), |at| found.start + at);
        let line = text[start..end].trim_end();
        let (indent, last) = (start + line.len() - line.trim_start().len(), start + line.len());
        let before = found.start.clamp(indent, last) - indent;
        let is_far = before > BEFORE + BEFORE / 2;
        let from = if is_far { text.floor_char_boundary(indent + before - BEFORE) } else { indent };
        let to = text.floor_char_boundary((from + LONGEST).min(last));
        let mut shown = if is_far { "…".to_string() } else { String::new() };
        let shift = |at: usize| at.clamp(from, to) - from + if is_far { "…".len() } else { 0 };
        for letter in text[from..to].chars() {
            // a tab is as wide as nobody knows. Everything keeps its place
            let blanks = if letter.is_control() { letter.len_utf8() } else { 0 };
            shown.extend((0..blanks).map(|_| ' ').chain((blanks == 0).then_some(letter)));
        }
        let mut marks: Vec<Range<usize>> = vec![];
        marks.push(shift(found.start)..shift(found.end));
        let near = &text[..text.floor_char_boundary((to + LONGEST).min(end))];
        for (_, regex) in self.groups.iter().flatten().filter(|(not, _)| !not) {
            const MOST: usize = 20;
            let mut at = if is_far { from } else { start };
            for _ in 0..MOST {
                let Some(found) = regex.find_at(near, at).filter(|found| found.start() < to) else { break };
                marks.push(shift(found.start())..shift(found.end()));
                let next = near[found.end()..].chars().next().filter(|_| found.is_empty());
                at = found.end() + next.map_or(0, char::len_utf8);
            }
        }
        marks.retain(|mark| !mark.is_empty());
        marks.sort_unstable_by_key(|mark| (mark.start, mark.end));
        marks.dedup_by(|next, mark| {
            let is_together = next.start <= mark.end;
            if is_together {
                mark.end = mark.end.max(next.end);
            }
            is_together
        });
        Line { number, text: shown, marks }
    }
}

/// What is written in the file, and whether that has lines. Nothing if it is no text.
fn read(path: &Path, limit: u64, pdf: &mut pdf::Reader) -> io::Result<Option<(String, bool)>> {
    /// It is only in the cloud, and would be fetched.
    const AWAY: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
    /// Opening it is no reason to fetch it either.
    const NO_RECALL: u32 = 0x10_0000;
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    // Word and Excel say in these that somebody has the document open
    if office::is_document(&extension)
        && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("~$"))
    {
        return Ok(None);
    }
    let mut file = OpenOptions::new().read(true).custom_flags(NO_RECALL).open(path)?;
    let about = file.metadata()?;
    if about.len() > limit || about.file_attributes() & AWAY != 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if extension == "pdf" {
        drop(file);
        return pdf
            .read(path)
            .map(|text| Some((text, false)))
            .ok_or_else(|| io::ErrorKind::InvalidData.into());
    }
    let is_document = office::is_document(&extension);
    let mut bytes = Vec::with_capacity(text::HEAD);
    (&mut file).take(text::HEAD as u64).read_to_end(&mut bytes)?;
    if !is_document && !text::is_text(&bytes) {
        return Ok(None);
    }
    bytes.reserve_exact((about.len() as usize).saturating_sub(bytes.len()));
    // it may be growing
    file.take(limit).read_to_end(&mut bytes)?;
    if is_document {
        let text = office::text(&extension, &bytes).ok_or(io::ErrorKind::InvalidData)?;
        return Ok(Some((text, false)));
    }
    Ok(text::decode(bytes).map(|text| (text, true)))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::query::plan::Plan;

    fn wanted(text: &str) -> Wanted {
        Wanted::new(Plan::new(text).unwrap().contents, LARGE)
    }

    /// The number of the line and what is in it, with brackets around the marks. `None` if it is not there.
    fn find(query: &str, text: &str) -> Option<String> {
        let Some(line) = wanted(query).find(text, true)? else { return Some(String::new()) };
        let mut shown = line.text.clone();
        for mark in line.marks.iter().rev() {
            shown.insert(mark.end, ']');
            shown.insert(mark.start, '[');
        }
        Some(format!("{} {shown}", line.number.unwrap()))
    }

    #[test]
    fn the_first_line_with_it_is_shown() {
        const TEXT: &str = "use std;\r\n\r\n\tfn Main() {}\r\n// main 主函数 main\r\n";
        for (query, expected) in [
            ("content:main", Some("3 fn [Main]() {}")),
            ("case:content:main", Some("4 // [main] 主函数 [main]")),
            ("content:主函数", Some("4 // main [主函数] main")),
            ("content:std content:函数", Some("1 use [std];")),
            ("content:missing", None),
            ("content:missing|content:fn", Some("3 [fn] Main() {}")),
            ("!content:missing", Some("")),
            ("!content:main", None),
            ("!content:missing content:use", Some("1 [use] std;")),
            (r"content:regex:^\s*fn", Some("3 [fn] Main() {}")),
            (r"content:regex:;$", Some("1 use std[;]")),
            (r"content:regex:^\s+fn", Some("3 [fn] Main() {}")),
            // the first line, not the first word
            ("content:函数|content:Main", Some("3 fn [Main]() {}")),
            ("content:函数 content:Main", Some("3 fn [Main]() {}")),
            (r"content:regex:x*", Some("1 use std;")),
            ("content:ww:mai", None),
            ("content:ww:main", Some("3 fn [Main]() {}")),
        ] {
            let expected = expected.map(String::from);
            assert_eq!(find(query, TEXT), expected, "{query}");
        }
    }

    #[test]
    fn only_the_part_of_a_long_line_that_matters_is_shown() {
        let text = format!("{}needle{}", "前".repeat(5_000), "后".repeat(5_000));
        let line = wanted("content:needle").find(&text, true).unwrap().unwrap();
        assert!(line.text.len() < 320 && line.text.starts_with("…前"));
        assert_eq!(line.marks.len(), 1);
        assert_eq!(&line.text[line.marks[0].clone()], "needle");
        assert_eq!(find(r"content:regex:a\s+b", "xa\n\nb").unwrap(), "1 x[a]");
        assert_eq!(find(r"content:a\tb", "x\ta\u{85}\tb").as_deref(), None);
        assert_eq!(find(r"content:regex:a\s+b", "x\ta\u{85}\tb\u{1}c").unwrap(), "1 x [a   b] c");
        // what is shown ends in the middle of it
        let line =
            wanted("content:regex:b+").find(&format!("a{}", "b".repeat(1_000)), true).unwrap().unwrap();
        assert_eq!((line.text.len(), line.marks.len(), line.marks[0].clone()), (300, 1, 1..300));
    }

    #[test]
    fn a_word_ends_where_chinese_begins() {
        for (query, text, is_there) in [
            ("content:ww:timeout", "连接timeout时", true),
            ("content:ww:timeout", "a_timeout timeouts", false),
            ("content:ww:订单", "新订单号", true),
            ("content:ww:café", "un café noir", true),
            ("content:ww:café", "cafés", false),
        ] {
            assert_eq!(find(query, text).is_some(), is_there, "{query} {text}");
        }
    }

    #[test]
    fn files_of_all_kinds_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let mut pdf = pdf::Reader::new("none".into(), Default::default());
        let mut look_into = |wanted: &Wanted, path: &Path| wanted.look_into(path, &mut pdf);
        let wanted = wanted("content:needle");
        let mut look = |path: &Path| match look_into(&wanted, path) {
            Outcome::Found(line) => line.unwrap().number,
            other => panic!("{other:?}"),
        };
        let long = "x\n".repeat(20_000) + "needle";
        assert_eq!(look(&write("a.txt", long.as_bytes())), Some(20_001));
        let document = office::tests::archive(&[("word/document.xml", "<w:p><w:t>needle</w:t></w:p>")]);
        assert_eq!(look(&write("a.DOCX", &document)), None);
        assert_eq!(look_into(&wanted, &write("a.exe", b"MZ\0\0\0needle")), Outcome::Nothing);
        assert_eq!(look_into(&wanted, &write("empty", b"")), Outcome::Nothing);
        assert_eq!(look_into(&wanted, &write("bad.docx", b"needle")), Outcome::Skipped);
        assert_eq!(look_into(&wanted, &write("bad.pdf", b"needle")), Outcome::Skipped);
        assert_eq!(look_into(&wanted, &write("~$a.docx", b"needle")), Outcome::Nothing);
        assert_eq!(look_into(&wanted, &dir.path().join("missing")), Outcome::Skipped);
        let small = Wanted { limit: 100, ..wanted };
        assert_eq!(look_into(&small, &dir.path().join("a.txt")), Outcome::Skipped);
        let mut large = "x\n".repeat(LARGE as usize / 2) + "needle";
        let path = write("large.txt", large.as_bytes());
        assert_eq!(look_into(&small, &path), Outcome::Skipped);
        let all = Wanted { limit: LARGEST, ..small };
        assert!(matches!(look_into(&all, &path), Outcome::Found(Some(_))));
        large.clear();
    }
}
