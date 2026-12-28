//! What is written in documents of Word, Excel and PowerPoint. These are archives with XML in them. Nothing in
//! them is trusted.

use std::ops::Range;

use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// No part may be larger than this once it is unpacked, and all of them together not much larger.
const LARGEST: usize = 64 << 20;

const DOCUMENTS: [&str; 6] = ["docx", "docm", "xlsx", "xlsm", "pptx", "pptm"];

/// `extension` is in lower case.
pub fn is_document(extension: &str) -> bool {
    DOCUMENTS.contains(&extension)
}

/// Each paragraph or cell is a line. Nothing if it cannot be read, because it has a password for example.
pub fn text(extension: &str, bytes: &[u8]) -> Option<String> {
    let files = Archive::open(bytes)?;
    let mut text = String::new();
    let is_wanted = |name: &str| match extension {
        "docx" | "docm" => {
            let parts = ["document", "header", "footer", "footnotes", "endnotes", "comments"];
            let part = name.strip_prefix("word/").and_then(|name| name.strip_suffix(".xml"));
            part.is_some_and(|name| parts.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit())))
        }
        "xlsx" | "xlsm" => name == "xl/sharedStrings.xml" || name.starts_with("xl/worksheets/sheet"),
        _ => name.starts_with("ppt/slides/slide") || name.starts_with("ppt/notesSlides/notesSlide"),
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
        let part = files.unpack(entry, LARGEST.checked_sub(text.len())?)?;
        add(&String::from_utf8_lossy(&part), &mut text);
    }
    Some(text)
}

struct Entry {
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
                name: String::from_utf8_lossy(bytes.get(at + 46..at + 46 + name)?).into_owned(),
                method: method? as u16,
                place: start..start.checked_add(size)?,
            });
            at += 46 + name + extra? + comment?;
        }
        Some(Self { bytes, entries })
    }

    fn unpack(&self, entry: &Entry, limit: usize) -> Option<Vec<u8>> {
        let packed = self.bytes.get(entry.place.clone())?;
        match entry.method {
            0 => (packed.len() <= limit).then(|| packed.to_vec()),
            8 => decompress_to_vec_with_limit(packed, limit).ok(),
            _ => None,
        }
    }
}

/// Adds what is written in this part. Everything has the same few names for it.
fn add(xml: &str, text: &mut String) {
    let (mut rest, mut is_text, mut is_value) = (xml, false, false);
    let new_line = |text: &mut String| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    };
    // a cell with `t="s"` only has the place of its text in another part
    let mut is_place = false;
    while let Some(start) = rest.find('<') {
        if is_text || is_value && !is_place {
            decode(&rest[..start], text);
        }
        rest = &rest[start + 1..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..end];
        rest = &rest[end + 1..];
        let name = tag.split([' ', '\t', '\r', '\n', '/']).find(|name| !name.is_empty()).unwrap_or_default();
        let name = name.rsplit(':').next().unwrap_or_default();
        let (is_end, is_empty) = (tag.starts_with('/'), tag.ends_with('/'));
        match name {
            "t" => is_text = !is_end && !is_empty,
            "v" => {
                is_value = !is_end && !is_empty;
                if is_end && !is_place {
                    new_line(text);
                }
            }
            "c" if !is_end => is_place = tag.contains(r#" t="s""#),
            "p" | "br" | "cr" | "si" | "is" if is_end || is_empty => new_line(text),
            "tab" => text.push('\t'),
            _ => {}
        }
    }
    new_line(text);
}

/// Text with what stands for other letters in it.
fn decode(mut rest: &str, text: &mut String) {
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        rest = &rest[start..];
        let letter = rest.find(';').and_then(|end| {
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
    use super::*;
    use miniz_oxide::deflate::compress_to_vec;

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
        // it would need too much memory
        let bomb = archive(&[("word/document.xml", &"a".repeat(LARGEST + 1))]);
        assert!(bomb.len() < 1 << 20);
        assert_eq!(text("docx", &bomb), None);
        assert_eq!(text("docx", &archive(&[("other.xml", "<t>a</t>")])), None);
    }
}
