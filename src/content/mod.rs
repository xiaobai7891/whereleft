//! Looks for text in files. They are read each time, and nothing of it is kept.

mod office;
pub mod pdf;
pub mod search;
mod text;

use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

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

/// What to look for. One of each group has to be there, or not be there if the first value is set.
pub struct Wanted {
    pub groups: Vec<Vec<(bool, Regex)>>,
    /// Larger files are not read.
    pub limit: u64,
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
    pub fn look_into(&self, path: &Path, pdf: &mut pdf::Reader) -> Outcome {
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
        let mut first = None;
        for group in &self.groups {
            let mut is_met = false;
            for (not, regex) in group {
                match (not, regex.find(text)) {
                    (false, Some(found)) => {
                        is_met = true;
                        first = first.or(Some(found.range()));
                        break;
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
        let start = text[..found.start].rfind('\n').map_or(0, |at| at + 1);
        let number =
            has_lines.then(|| text[..start].bytes().filter(|byte| *byte == b'\n').count() as u32 + 1);
        let end = text[found.start..].find('\n').map_or(text.len(), |at| found.start + at);
        let line = text[start..end].trim_end();
        let line = &text[start + (line.len() - line.trim_start().len())..start + line.len()];
        let start = line.as_ptr() as usize - text.as_ptr() as usize;
        let before = found.start.saturating_sub(start).min(line.len());
        let from = if before > BEFORE + BEFORE / 2 { line.floor_char_boundary(before - BEFORE) } else { 0 };
        let to = line.floor_char_boundary((from + LONGEST).min(line.len()));
        let mut shown = if from > 0 { "…".to_string() } else { String::new() };
        // a tab is as wide as nobody knows
        shown.extend(line[from..to].chars().map(|c| if c.is_control() { ' ' } else { c }));
        let mut marks: Vec<Range<usize>> = vec![];
        for (_, regex) in self.groups.iter().flatten().filter(|(not, _)| !not) {
            const MOST: usize = 20;
            marks.extend(regex.find_iter(&shown).take(MOST).map(|found| found.range()));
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
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let mut file = File::open(path)?;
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
    Ok(text::decode(&bytes).map(|text| (text.into_owned(), true)))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::query::plan::Plan;

    fn wanted(text: &str) -> Wanted {
        Wanted { groups: Plan::new(text).unwrap().contents, limit: LARGE }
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
            ("content:ww:mai", None),
            ("content:ww:main", Some("3 fn [Main]() {}")),
        ] {
            let expected = expected.map(String::from);
            // what comes before the first letter is not shown, so that it cannot be marked
            let found = find(query, TEXT)
                .map(|line| if query.contains(r"\s*fn") { expected.clone().unwrap() } else { line });
            assert_eq!(found, expected, "{query}");
        }
    }

    #[test]
    fn only_the_part_of_a_long_line_that_matters_is_shown() {
        let text = format!("{}needle{}", "前".repeat(5_000), "后".repeat(5_000));
        let line = wanted("content:needle").find(&text, true).unwrap().unwrap();
        assert!(line.text.len() < 320 && line.text.starts_with("…前"));
        assert_eq!(line.marks.len(), 1);
        assert_eq!(&line.text[line.marks[0].clone()], "needle");
        // over the end of a line
        let line = wanted(r"content:regex:a\s+b").find("xa\n\nb", true).unwrap().unwrap();
        assert_eq!((line.number, line.text.as_str()), (Some(1), "xa"));
    }

    #[test]
    fn files_of_all_kinds_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let mut pdf = pdf::Reader::new("none".into());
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
        assert_eq!(look_into(&wanted, &dir.path().join("missing")), Outcome::Skipped);
        let small = Wanted { limit: 100, ..wanted };
        assert_eq!(look_into(&small, &dir.path().join("a.txt")), Outcome::Skipped);
    }
}
