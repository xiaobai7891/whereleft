//! What is written in documents of Word, Excel and PowerPoint. These are archives with XML in them. Nothing in
//! them is trusted.

use std::ops::Range;

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};

/// All parts together may not be larger than this once they are unpacked, and not have more text. A table can be
/// ten times as large as its file.
const LARGEST: usize = 512 << 20;
const LONGEST: usize = 64 << 20;

const DOCUMENTS: [&str; 6] = ["docx", "docm", "xlsx", "xlsm", "pptx", "pptm"];

/// `extension` is in lower case.
pub fn is_document(extension: &str) -> bool {
    DOCUMENTS.contains(&extension)
}

/// Each paragraph or cell is a line. Nothing if it cannot be read, because it has a password for example.
pub fn text(extension: &str, bytes: &[u8]) -> Option<String> {
    text_within(extension, bytes, LARGEST, LONGEST)
}

/// `left` can still be unpacked, and the text can have the length `longest`.
fn text_within(extension: &str, bytes: &[u8], mut left: usize, longest: usize) -> Option<String> {
    let files = Archive::open(bytes)?;
    let mut text = String::new();
    let is_wanted = |name: &str| match extension {
        "docx" | "docm" => {
            let parts = ["document", "header", "footer", "footnotes", "endnotes", "comments"];
            let part = name.strip_prefix("word/").and_then(|name| name.strip_suffix(".xml"));
            part.is_some_and(|name| parts.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit())))
        }
        "xlsx" | "xlsm" => name == "xl/sharedstrings.xml" || name.starts_with("xl/worksheets/sheet"),
        _ => name.starts_with("ppt/slides/slide") || name.starts_with("ppt/notesslides/notesslide"),
    };
    let mut wanted: Vec<&Entry> = files.entries.iter().filter(|entry| is_wanted(&entry.name)).collect();
    // the second slide comes before the tenth
    wanted.sort_by_key(|entry| (entry.name.len(), entry.name.clone()));
    if extension.starts_with("docx") || extension.starts_with("docm") {
        wanted.sort_by_key(|entry| entry.name != "word/document.xml");
    }
    if wanted.is_empty() {
        return None;
    }
    for entry in wanted {
        let mut part = Part::new(&mut text);
        files.unpack(entry, &mut left, |piece| part.add(piece).filter(|()| part.text.len() <= longest))?;
        part.new_line();
    }
    Some(text)
}

struct Entry {
    /// In lower case.
    name: String,
    /// 0 for stored, 8 for deflated.
    method: u16,
    /// The packed bytes.
    place: Range<usize>,
}

struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
}

fn number<const N: usize>(bytes: &[u8], at: usize) -> Option<usize> {
    let part = bytes.get(at..at.checked_add(N)?)?;
    Some(part.iter().rev().fold(0, |number, byte| number << 8 | usize::from(*byte)))
}

impl<'a> Archive<'a> {
    fn open(bytes: &'a [u8]) -> Option<Self> {
        const END: usize = 22;
        const COMMENT: usize = 65_535;
        // the list of files is at the end, with a comment after it
        let from = bytes.len().checked_sub(END)?;
        let is_end = |at: &usize| bytes[*at..].starts_with(b"PK\x05\x06");
        let end = (from.saturating_sub(COMMENT)..=from).rev().find(is_end)?;
        let (count, mut at) = (number::<2>(bytes, end + 10)?, number::<4>(bytes, end + 16)?);
        let mut entries = vec![];
        for _ in 0..count {
            const ENCRYPTED: usize = 1;
            if !bytes.get(at..)?.starts_with(b"PK\x01\x02") || number::<2>(bytes, at + 8)? & ENCRYPTED != 0 {
                return None;
            }
            let [method, name, extra, comment] = [10, 28, 30, 32].map(|field| number::<2>(bytes, at + field));
            let (name, start) = (name?, number::<4>(bytes, at + 42)?);
            let size = number::<4>(bytes, at + 20)?;
            // the lengths of these can be different where the file is
            let [own_name, own_extra] = [26, 28].map(|field| number::<2>(bytes, start.saturating_add(field)));
            let start = start + 30 + own_name? + own_extra?;
            entries.push(Entry {
                name: String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?).to_ascii_lowercase(),
                method: method? as u16,
                place: start..start.checked_add(size)?,
            });
            at += 46 + name + extra? + comment?;
        }
        Some(Self { bytes, entries })
    }

    /// Piece by piece. There is nothing `left` once too much was unpacked.
    fn unpack(
        &self,
        entry: &Entry,
        left: &mut usize,
        mut take: impl FnMut(&[u8]) -> Option<()>,
    ) -> Option<()> {
        const PIECE: usize = 64 << 10;
        let mut packed = self.bytes.get(entry.place.clone())?;
        match entry.method {
            0 => {
                *left = left.checked_sub(packed.len())?;
                packed.chunks(PIECE).try_for_each(take)
            }
            8 => {
                let mut state = InflateState::new_boxed(DataFormat::Raw);
                let mut piece = vec![0; PIECE];
                loop {
                    let done = inflate(&mut state, packed, &mut piece, MZFlush::None);
                    packed = &packed[done.bytes_consumed..];
                    *left = left.checked_sub(done.bytes_written)?;
                    take(&piece[..done.bytes_written])?;
                    match done.status {
                        Ok(MZStatus::StreamEnd) => return Some(()),
                        Ok(_) if done.bytes_consumed + done.bytes_written > 0 => {}
                        _ => return None,
                    }
                }
            }
            _ => None,
        }
    }
}

/// Adds what is written in a part to the text. Everything has the same few names for it.
struct Part<'a> {
    text: &'a mut String,
    /// The end is still to come.
    rest: Vec<u8>,
    is_text: bool,
    is_value: bool,
    /// A cell with `t="s"` only has the place of its text in another part.
    is_place: bool,
    /// How something is read, which is written above it.
    is_reading: bool,
    /// Where tabs go, not tabs.
    are_stops: bool,
}

impl<'a> Part<'a> {
    fn new(text: &'a mut String) -> Self {
        Self {
            text,
            rest: vec![],
            is_text: false,
            is_value: false,
            is_place: false,
            is_reading: false,
            are_stops: false,
        }
    }

    /// Nothing if this cannot be real.
    fn add(&mut self, piece: &[u8]) -> Option<()> {
        /// No tag is longer, and no text between two of them.
        const MOST: usize = 4 << 20;
        self.rest.extend_from_slice(piece);
        let rest = std::mem::take(&mut self.rest);
        let find = |byte: u8, from: usize| Some(from + rest[from..].iter().position(|other| *other == byte)?);
        let mut from = 0;
        while let Some(start) = find(b'<', from) {
            let Some(end) = find(b'>', start) else { break };
            if !self.is_reading && (self.is_text || self.is_value && !self.is_place) {
                decode(&String::from_utf8_lossy(&rest[from..start]), self.text);
            }
            self.meet(&String::from_utf8_lossy(&rest[start + 1..end]));
            from = end + 1;
        }
        self.rest = rest;
        self.rest.drain(..from);
        (self.rest.len() <= MOST).then_some(())
    }

    fn meet(&mut self, tag: &str) {
        let name = tag.split([' ', '\t', '\r', '\n', '/']).find(|name| !name.is_empty()).unwrap_or_default();
        let name = name.rsplit(':').next().unwrap_or_default();
        let (is_end, is_empty) = (tag.starts_with('/'), tag.ends_with('/'));
        let is_open = !is_end && !is_empty;
        match name {
            "t" => self.is_text = is_open,
            "v" => {
                self.is_value = is_open;
                if is_end && !self.is_place {
                    self.new_line();
                }
            }
            "c" if !is_end => self.is_place = tag.contains(r#" t="s""#) || tag.contains(" t='s'"),
            "rPh" => self.is_reading = is_open,
            "tabs" => self.are_stops = is_open,
            "p" | "br" | "cr" | "si" | "is" if is_end || is_empty => self.new_line(),
            "tab" if !self.are_stops => self.text.push('\t'),
            "noBreakHyphen" => self.text.push('-'),
            _ => {}
        }
    }

    fn new_line(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }
}

/// Text with what stands for other letters in it.
fn decode(mut rest: &str, text: &mut String) {
    /// `&#1114111;`
    const MOST: usize = 10;
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let letter = rest.bytes().take(MOST).position(|byte| byte == b';').and_then(|end| {
            let name = &rest[1..end];
            let letter = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let digits = name.strip_prefix('#')?;
                    let number = match digits.strip_prefix(['x', 'X']) {
                        Some(digits) => u32::from_str_radix(digits, 16),
                        None => digits.parse(),
                    };
                    char::from_u32(number.ok()?)?
                }
            };
            Some((letter, end + 1))
        });
        let (letter, length) = letter.unwrap_or(('&', 1));
        text.push(letter);
        rest = &rest[length..];
    }
    text.push_str(rest);
}

#[cfg(test)]
pub(crate) mod tests {
    use miniz_oxide::deflate::compress_to_vec;

    use super::*;

    /// An archive with these files in it.
    pub fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut bytes, mut list) = (vec![], vec![]);
        for (i, (name, content)) in files.iter().enumerate() {
            let is_packed = i % 2 == 0;
            let packed =
                if is_packed { compress_to_vec(content.as_bytes(), 6) } else { content.as_bytes().into() };
            let method: u16 = if is_packed { 8 } else { 0 };
            let start = bytes.len() as u32;
            let sizes = [packed.len() as u32, content.len() as u32].map(u32::to_le_bytes).concat();
            let length = (name.len() as u16).to_le_bytes();
            let common = [&[20, 0, 0, 0][..], &method.to_le_bytes(), &[0; 8], &sizes, &length].concat();
            bytes.extend([b"PK\x03\x04", &common[..], &[0, 0], name.as_bytes(), &packed].concat());
            let rest = [&[0; 12][..], &start.to_le_bytes(), name.as_bytes()].concat();
            list.extend([b"PK\x01\x02\x14\0", &common[..], &rest].concat());
        }
        let (count, start) = ((files.len() as u16).to_le_bytes(), bytes.len() as u32);
        let size = (list.len() as u32).to_le_bytes();
        bytes.append(&mut list);
        bytes.extend(
            [b"PK\x05\x06\0\0\0\0", &count[..], &count, &size, &start.to_le_bytes(), &[0, 0]].concat(),
        );
        bytes
    }

    #[test]
    fn the_text_of_a_letter_is_in_its_order() {
        let body = r#"<?xml version="1.0"?><w:document><w:body>
            <w:p><w:r><w:t>合同 Contract</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">split nee</w:t></w:r><w:r><w:b/><w:t>dle</w:t></w:r><w:tab/>
            <w:t>a &lt;b&gt; &amp;amp; &#x4e00;&#33; &bad; &</w:t></w:p><w:p/><w:delText>gone</w:delText>
            <w:tbl><w:tc><w:p><w:t>cell</w:t></w:p></w:tc></w:tbl></w:body></w:document>"#;
        let bytes = archive(&[
            ("word/header1.xml", "<w:hdr><w:p><w:t>top</w:t></w:p></w:hdr>"),
            ("word/styles.xml", "<w:t>style</w:t>"),
            ("word/document.xml", body),
        ]);
        let text = text("docx", &bytes).unwrap();
        assert_eq!(text, "合同 Contract\nsplit needle\ta <b> &amp; 一! &bad; &\ncell\ntop\n");
    }

    #[test]
    fn the_cells_of_a_table_are_lines() {
        let sheet = r#"<worksheet><row><c r="A1" t="s"><v>0</v></c><c r="B1"><v>12345.5</v></c>
            <c r="C1" t="inlineStr"><is><t>inline</t></is></c><c/></row></worksheet>"#;
        let bytes = archive(&[
            ("xl/worksheets/sheet1.xml", sheet),
            (
                "xl/sharedStrings.xml",
                "<sst><si><t>产品</t></si><si><r><t>two </t></r><r><t>runs</t></r></si></sst>",
            ),
        ]);
        let text = text("xlsx", &bytes).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["12345.5", "inline", "two runs", "产品"]);
    }

    #[test]
    fn slides_are_in_their_order() {
        let slide = |text: &str| format!("<p:sld><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:sld>");
        let bytes =
            archive(&[("ppt/slides/slide10.xml", &slide("ten")), ("ppt/slides/slide2.xml", &slide("two"))]);
        assert_eq!(text("pptx", &bytes).unwrap(), "two\nten\n");
    }

    #[test]
    fn nothing_fails_because_of_what_is_in_the_file() {
        let good = archive(&[("word/document.xml", "<w:p><w:t>text &#x110000; &#xd800;</w:t></w:p>")]);
        assert!(text("docx", &good).is_some());
        for length in 0..good.len() {
            let _ = text("docx", &good[..length]);
        }
        for at in 0..good.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[at] = value;
                let _ = text("docx", &bad);
            }
        }
        assert_eq!(text("docx", &archive(&[("other.xml", "<t>a</t>")])), None);
    }

    #[test]
    fn a_small_file_cannot_take_forever() {
        const MOST: usize = 16 << 20;
        let file = |body: &str| archive(&[("word/document.xml", body)]);
        let read = |body: &str| text_within("docx", &file(body), MOST, MOST / 8);
        // a tag or a text without an end
        assert_eq!(read(&"a".repeat(MOST / 2)), None);
        assert_eq!(read(&format!("<{}", "a".repeat(MOST / 2))), None);
        // more text than anybody has written
        assert_eq!(read(&"<t>a</t></p>".repeat(MOST / 8)), None);
        assert_eq!(read(&"<a/>".repeat(MOST / 4 + 1)), None);
        // nothing that ends what begins with this
        let many = "&".repeat(1 << 20);
        assert_eq!(read(&format!("<t>{many}</t>")).unwrap(), many + "\n");
        // many parts, all with nothing in them
        let blank = "<a/>".repeat(1 << 20);
        let names: Vec<String> = (0..9).map(|i| format!("word/header{i}.xml")).collect();
        let parts: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), blank.as_str())).collect();
        assert_eq!(text_within("docx", &archive(&parts), MOST, MOST), None);
        assert!(text_within("docx", &archive(&parts[..3]), MOST, MOST).is_some());
    }

    #[test]
    fn a_large_table_can_be_read() {
        // many cells, and hardly any of them is text
        let cell = r#"<c r="A1048576" s="12" t="s"><v>123456</v></c><c r="B1048576" s="12"><v>7</v></c>"#;
        let sheet = format!("<sheetData>{}</sheetData>", cell.repeat(50_000));
        let bytes = archive(&[
            ("xl/worksheets/Sheet1.xml", &sheet),
            ("xl/sharedStrings.xml", "<si><t>needle</t></si>"),
        ]);
        let text = text("xlsx", &bytes).unwrap();
        assert!(text.contains("needle") && text.lines().count() == 50_001);
    }

    #[test]
    fn what_stands_next_to_the_text_is_left_out() {
        let body = r#"<w:p><w:pPr><w:tabs><w:tab w:val="left"/></w:tabs></w:pPr><w:t>Title</w:t><w:tab/><w:t>a</w:t>
            <w:noBreakHyphen/><w:t>b</w:t></w:p>"#;
        assert_eq!(text("docx", &archive(&[("word/document.xml", body)])).unwrap(), "Title\ta-b\n");
        let strings = "<si><t>東京</t><rPh sb='0' eb='2'><t>トウキョウ</t></rPh></si>";
        let sheet = "<c r='A1' t='s'><v>0</v></c>";
        let files = archive(&[("xl/sharedStrings.xml", strings), ("xl/worksheets/sheet1.xml", sheet)]);
        assert_eq!(text("xlsx", &files).unwrap(), "東京\n");
    }
}
