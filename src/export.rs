//! Writes down what was found, for other programs.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use serde_json::json;

use crate::query::hits::Row;
use crate::win::time;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// With these titles for path, size and time.
    Csv([&'static str; 3]),
    /// Only the paths.
    Text,
    /// An object in each line, without any letter that needs an encoding.
    Json,
}

impl Format {
    fn write(self, row: &Row, out: &mut impl Write) -> io::Result<()> {
        let path = row.path.to_string_lossy();
        match self {
            // it begins with the letter of a drive, so that no program takes it for a formula
            Self::Csv(_) => {
                let size = row.size.map(|size| size.to_string()).unwrap_or_default();
                write!(out, "\"{}\",{size},{}\r\n", path.replace('"', "\"\""), written(row.time))
            }
            Self::Text => write!(out, "{path}\r\n"),
            Self::Json => {
                let kind = if row.is_dir { "folder" } else { "file" };
                let modified = written(row.time);
                let modified = (!modified.is_empty()).then_some(modified);
                let row = json!({ "path": path, "type": kind, "size": row.size, "modified": modified });
                write!(out, "{}\r\n", ascii(&row.to_string()))
            }
        }
    }
}

/// `2026-12-28 09:05`, or nothing if nobody knows.
fn written(time: u32) -> String {
    const UNTIL_2000: i64 = 946_684_800;
    if time == 0 {
        return String::new();
    }
    let at = time::local((i64::from(time) + UNTIL_2000) * 1_000);
    format!("{}-{:02}-{:02} {:02}:{:02}", at.year, at.month, at.day, at.hour, at.minute)
}

/// Everything that is not ASCII can only be in a text, where it can also be written like this.
fn ascii(json: &str) -> String {
    let mut ascii = String::with_capacity(json.len());
    for letter in json.chars() {
        if letter.is_ascii() {
            ascii.push(letter);
        } else {
            letter.encode_utf16(&mut [0; 2]).iter().for_each(|unit| ascii += &format!("\\u{unit:04x}"));
        }
    }
    ascii
}

/// Returns how many there were.
pub fn write(rows: impl Iterator<Item = Row>, format: Format, out: &mut impl Write) -> io::Result<usize> {
    if let Format::Csv(titles) = format {
        // without this mark Excel takes it for something else than UTF-8
        write!(out, "\u{feff}{}\r\n", titles.join(","))?;
    }
    let mut count = 0;
    for row in rows {
        format.write(&row, out)?;
        count += 1;
    }
    out.flush()?;
    Ok(count)
}

/// The file is only there once everything is in it. Another one with this name stays until then.
pub fn save(rows: impl Iterator<Item = Row>, format: Format, file: &Path) -> io::Result<usize> {
    let mut unfinished = file.as_os_str().to_owned();
    unfinished.push(format!(".{}.tmp", std::process::id()));
    let unfinished = Path::new(&unfinished);
    let created = File::create_new(unfinished)?;
    let write = || {
        let mut out = BufWriter::with_capacity(1 << 20, created);
        let count = write(rows, format, &mut out)?;
        out.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
        fs::rename(unfinished, file)?;
        Ok(count)
    };
    let saved = write();
    if saved.is_err() {
        let _ = fs::remove_file(unfinished);
    }
    saved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, size: Option<u64>, time: u32) -> Row {
        let is_dir = size.is_none();
        Row {
            path: path.into(),
            name: String::new(),
            is_dir,
            size,
            time,
            marks: vec![],
            is_offline: false,
            line: None,
        }
    }

    fn rows() -> impl Iterator<Item = Row> {
        [row(r"C:\订单, 新\=1+1.txt", Some(5), 1), row(r#"C:\a"b"#, None, 0)].into_iter()
    }

    fn text(format: Format) -> String {
        let mut out = vec![];
        assert_eq!(write(rows(), format, &mut out).unwrap(), 2);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_table_can_be_read_again() {
        let text = text(Format::Csv(["Path", "Size", "Modified"]));
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(lines[0], "\u{feff}Path,Size,Modified");
        // the time depends on where this runs
        assert!(lines[1].starts_with(r#""C:\订单, 新\=1+1.txt",5,"#), "{}", lines[1]);
        assert!(lines[1].len() > 40);
        assert_eq!(lines[2..], [r#""C:\a""b",,"#, ""]);
    }

    #[test]
    fn a_list_of_paths_is_nothing_else() {
        assert_eq!(text(Format::Text), "C:\\订单, 新\\=1+1.txt\r\nC:\\a\"b\r\n");
    }

    #[test]
    fn every_program_can_read_the_objects() {
        let text = text(Format::Json);
        assert!(text.is_ascii());
        let read: Vec<serde_json::Value> =
            text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!((&read[0]["path"], &read[0]["size"]), (&json!(r"C:\订单, 新\=1+1.txt"), &json!(5)));
        assert_eq!(read[1], json!({ "path": "C:\\a\"b", "type": "folder", "size": null, "modified": null }));
        assert_eq!(ascii("a\u{1f389}"), r"a\ud83c\udf89");
    }

    #[test]
    fn a_file_is_only_replaced_by_a_complete_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("found.txt");
        fs::write(&file, "before").unwrap();
        assert_eq!(save(rows(), Format::Text, &file).unwrap(), 2);
        assert!(fs::read_to_string(&file).unwrap().starts_with("C:\\"));
        // a file of the user that only looks like ours
        fs::write(dir.path().join("found.txt.tmp"), "mine").unwrap();
        save(rows(), Format::Text, &file).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("found.txt.tmp")).unwrap(), "mine");
        fs::remove_file(dir.path().join("found.txt.tmp")).unwrap();
        // a folder is in the way
        let folder = dir.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), "").unwrap();
        assert!(save(rows(), Format::Text, &folder).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
