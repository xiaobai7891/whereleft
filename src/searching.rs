//! `whereleft --search`: finds files for the command line and for other programs. It reads the indexes and never
//! changes them, so it does not matter whether the window is open.

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::config::Config;
use crate::export::{Format, write};
use crate::finder::{self, Rules, Source};
use crate::history::path_key;
use crate::query::find::{Column, Query, Scope, find, problem};
use crate::searched::Searched;
use crate::storage::Paths;
use crate::text::{self, Lang, Text, t};
use crate::win::console::Printer;
use crate::win::volume::{self, Outside};
use crate::win::{error_code, shell};

pub const SEARCH: &str = "--search";

/// What the program ends with.
const FOUND: i32 = 0;
const NOTHING_FOUND: i32 = 1;
const NOT_UNDERSTOOD: i32 = 2;
const NO_INDEX: i32 = 3;
const FAILED: i32 = 4;

#[derive(Debug, PartialEq)]
struct Wanted {
    query: Query,
    count: usize,
    format: Format,
    is_utf8: bool,
}

/// `words` is everything after `--search`. Nothing if the user has to be told how to use it.
fn read(words: &[String]) -> Option<Wanted> {
    let mut wanted =
        Wanted { query: Query::default(), count: usize::MAX, format: Format::Text, is_utf8: false };
    let (mut text, mut folders) = (vec![], vec![]);
    let mut words = words.iter().map(String::as_str);
    while let Some(word) = words.next() {
        match word {
            "--json" => wanted.format = Format::Json,
            "--utf8" => wanted.is_utf8 = true,
            "--count" => wanted.count = words.next()?.parse().ok().filter(|count| *count > 0)?,
            "--sort" => {
                let sort = words.next()?;
                let column = sort.strip_suffix("-desc").unwrap_or(sort);
                let column = match column {
                    "name" => Column::Name,
                    "path" => Column::Path,
                    "size" => Column::Size,
                    "time" => Column::Time,
                    _ => return None,
                };
                wanted.query.sort = Some((column, sort.ends_with("-desc")));
            }
            "--in" => folders.push(std::path::absolute(words.next()?).ok()?),
            word if word.starts_with("--") => return None,
            word => text.push(word),
        }
    }
    wanted.query.text = text.join(" ");
    if !folders.is_empty() {
        wanted.query.scope = Scope::Folders(folders);
    }
    (!wanted.query.is_empty()).then_some(wanted)
}

pub fn run(words: &[String]) -> i32 {
    let paths = Paths::from_env();
    let config = Config::peek(&paths.config());
    let lang = Lang::pick(config.language);
    let is_utf8 = words.iter().any(|word| word == "--utf8");
    let complain = |text: &str| {
        if let Some(mut out) = Printer::errors(is_utf8) {
            let _ = io::Write::write_all(&mut out, format!("{text}\r\n").as_bytes());
        }
    };
    let Some(wanted) = read(words) else {
        complain(t(lang, Text::SearchUsage));
        return NOT_UNDERSTOOD;
    };
    if let Some(problem) = problem(&wanted.query.text) {
        complain(&text::search_problem(lang, &problem));
        return NOT_UNDERSTOOD;
    }
    let searched: Option<Searched> =
        fs::read(paths.searched()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let settings = &config.search;
    let rules =
        Rules { other: settings.other(), main: shell::shortcut_dirs(), skipped: settings.skipped.clone() };
    let drives = volume::drives().into_iter().map(|drive| (Source::Drive(drive), finder::top(drive)));
    let outside = settings.outside.iter().map(|place| {
        // nobody wants to wait for the network only to find out whether it is there
        let top = Some(place).filter(|place| place.serial != 0).and_then(Outside::locate);
        (Source::Outside(place.clone()), top.unwrap_or_else(|| place.path.clone()))
    });
    let sources = drives.chain(outside);
    let searched = searched.unwrap_or_default();
    let mut has_lost = false;
    let looked = finder::once(&paths.index(), &searched, &rules, &[], sources, |volumes| {
        let hits = find(volumes, &wanted.query, wanted.count, &|| false).ok_or(io::ErrorKind::Other)?;
        volumes.iter().for_each(|(volume, _)| volume.add_up());
        let mut out = Printer::output(wanted.is_utf8).ok_or(io::ErrorKind::NotFound)?;
        let written = write(hits.each(volumes), wanted.format, &mut out);
        has_lost = out.has_lost;
        written
    });
    let Some((written, is_complete)) = looked else {
        complain(t(lang, Text::NoIndex));
        return NO_INDEX;
    };
    if !is_complete {
        complain(t(lang, Text::IndexOutdated));
    }
    if has_lost {
        complain(t(lang, Text::LettersLost));
    }
    match written {
        Ok(0) => NOTHING_FOUND,
        Ok(_) => FOUND,
        // whoever reads it has seen enough
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => FOUND,
        Err(error) => {
            complain(&text::could_not_export(lang, error_code(&error)));
            FAILED
        }
    }
}

/// The folder a program was started for, as Windows writes it: `D:\` can arrive as `D:"`.
pub fn folder(word: &str) -> Option<PathBuf> {
    let word = word.trim_matches('"');
    let path = PathBuf::from(if word.ends_with(':') { format!("{word}\\") } else { word.into() });
    (path.is_absolute() && !path_key(&path).is_empty()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(words: &[&str]) -> Option<Wanted> {
        read(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn options_can_be_anywhere() {
        let all =
            wanted(&["ext:pdf", "--json", "订单", "--count", "5", "--sort", "size-desc", "--utf8"]).unwrap();
        assert_eq!(all.query.text, "ext:pdf 订单");
        assert_eq!((all.count, all.format, all.is_utf8), (5, Format::Json, true));
        assert_eq!(all.query.sort, Some((Column::Size, true)));
        let plain = wanted(&["a b"]).unwrap();
        assert_eq!((plain.query.text.as_str(), plain.query.sort, plain.count), ("a b", None, usize::MAX));
        assert_eq!(plain.format, Format::Text);
        let scope = wanted(&["--in", r"D:\a", "--in", r"D:\b\", "x"]).unwrap().query.scope;
        assert_eq!(scope, Scope::Folders(vec![r"D:\a".into(), r"D:\b\".into()]));
        // everything in a folder
        assert!(wanted(&["--in", r"D:\a"]).is_some());
    }

    #[test]
    fn what_is_not_an_option_is_explained() {
        for words in [
            &[][..],
            &["  "],
            &["--json"],
            &["a", "--count"],
            &["a", "--count", "0"],
            &["a", "--count", "x"],
            &["a", "--sort", "smell"],
            &["a", "--sort"],
            &["a", "--in"],
            &["a", "--help"],
        ] {
            assert_eq!(wanted(words), None, "{words:?}");
        }
    }

    #[test]
    fn a_folder_can_be_a_whole_drive() {
        let expected = [
            (r"D:\work\订单", Some(r"D:\work\订单")),
            (r"D:\", Some(r"D:\")),
            // what is left of "D:\" in quotes
            ("D:\"", Some(r"D:\")),
            ("D:", Some(r"D:\")),
            ("work", None),
            ("", None),
        ];
        for (word, path) in expected {
            assert_eq!(folder(word), path.map(PathBuf::from), "{word}");
        }
    }
}
