//! Reads the folders Claude Code has worked in. Its files are never written to.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Lines carry pasted text and can be huge; anything longer than this is skipped unread.
const MAX_LINE: usize = 4 << 20;

#[derive(Deserialize)]
struct Line {
    project: String,
    timestamp: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DirEntry {
    pub path: PathBuf,
    pub name: String,
    pub last_used_ms: Option<i64>,
}

/// Returns `(folder, timestamp in ms)` for every readable line, skipping anything malformed.
pub fn parse_history(mut reader: impl BufRead) -> Vec<(PathBuf, i64)> {
    let mut found = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.by_ref().take(MAX_LINE as u64).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return found,
            Ok(MAX_LINE) if line.last() != Some(&b'\n') => skip_line(&mut reader),
            Ok(_) => {
                if let Ok(Line { project, timestamp }) = serde_json::from_slice(&line) {
                    found.push((PathBuf::from(project), timestamp));
                }
            }
        }
    }
}

fn skip_line(reader: &mut impl BufRead) {
    while let Ok(chunk) = reader.fill_buf() {
        if chunk.is_empty() {
            return;
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let used = end.map_or(chunk.len(), |i| i + 1);
        reader.consume(used);
        if end.is_some() {
            return;
        }
    }
}

/// Comparison key: lower case, backslashes, no trailing separator except on a drive root.
pub fn path_key(path: &Path) -> String {
    let lower = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let trimmed = lower.trim_end_matches('\\');
    if trimmed.ends_with(':') { format!("{trimmed}\\") } else { trimmed.to_string() }
}

/// One entry per folder with its latest time, newest first.
pub fn merge(sources: &[Vec<(PathBuf, i64)>], added: &[PathBuf]) -> Vec<DirEntry> {
    let used = sources.iter().flatten().map(|(path, time)| (path, Some(*time)));
    let mut newest: HashMap<String, (&PathBuf, Option<i64>)> = HashMap::new();
    for (path, time) in used.chain(added.iter().map(|path| (path, None))) {
        if !path.is_absolute() {
            continue;
        }
        let slot = newest.entry(path_key(path)).or_insert((path, time));
        if time > slot.1 {
            *slot = (path, time);
        }
    }
    let mut keyed: Vec<_> = newest.into_iter().collect();
    keyed.sort_by(|(a_key, a), (b_key, b)| b.1.cmp(&a.1).then_with(|| a_key.cmp(b_key)));
    keyed
        .into_iter()
        .map(|(_, (path, last_used_ms))| DirEntry {
            name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
            path: path.clone(),
            last_used_ms,
        })
        .collect()
}

/// On how many different days each folder has been used since `since_ms`, by `path_key`.
pub fn days_used(
    sources: &[Vec<(PathBuf, i64)>],
    since_ms: i64,
    day_of: impl Fn(i64) -> i32,
) -> HashMap<String, usize> {
    let mut days: HashMap<String, HashSet<i32>> = HashMap::new();
    for (path, time) in sources.iter().flatten().filter(|(_, time)| *time >= since_ms) {
        days.entry(path_key(path)).or_default().insert(day_of(*time));
    }
    days.into_iter().map(|(key, days)| (key, days.len())).collect()
}

/// `history.jsonl` in every `.claud*` folder of `home`, in `config_dir`, and in `extra`.
pub fn find_history_files(home: &Path, config_dir: Option<&Path>, extra: &[PathBuf]) -> Vec<PathBuf> {
    let in_home = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|dir| dir.file_name().to_string_lossy().starts_with(".claud"))
        .map(|dir| dir.path());
    let mut seen = HashSet::new();
    in_home
        .chain(config_dir.map(Path::to_path_buf))
        .map(|dir| dir.join("history.jsonl"))
        .chain(extra.iter().cloned())
        .filter(|file| file.is_file() && seen.insert(path_key(file)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_day_counts_once_however_much_was_done_on_it() {
        let sources = [
            vec![(r"E:\a".into(), 10), (r"E:\a".into(), 11), (r"E:\a".into(), 25), (r"E:\a".into(), 39)],
            // the same folder from another file, on a day that is known already and on a new one
            vec![(r"e:\A\".into(), 38), (r"e:\A\".into(), 41), (r"E:\b".into(), 9)],
        ];
        let days = days_used(&sources, 20, |ms| (ms / 10) as i32);
        assert_eq!(days.get(r"e:\a"), Some(&3));
        assert_eq!(days.get(r"e:\b"), None);
    }

    #[test]
    fn skips_bad_lines_and_half_written_tail() {
        let text = r#"{"project":"E:\\work\\a","timestamp":1}
not json
{"timestamp":2}
{"project":"\ud800","timestamp":3}
{"project":"E:\\work\\😀","timestamp":4,"display":"x"}
{"project":"E:\\wo"#;
        assert_eq!(
            parse_history(text.as_bytes()),
            vec![(PathBuf::from(r"E:\work\a"), 1), (PathBuf::from(r"E:\work\😀"), 4)]
        );
    }

    #[test]
    fn oversized_line_is_skipped_without_losing_the_next() {
        let mut text =
            format!(r#"{{"project":"E:\\big","timestamp":1,"display":"{}"}}"#, "x".repeat(5 << 20));
        text.push_str("\n{\"project\":\"E:\\\\ok\",\"timestamp\":2}\n");
        assert_eq!(parse_history(text.as_bytes()), vec![(PathBuf::from(r"E:\ok"), 2)]);
    }

    #[test]
    fn key_ignores_case_and_trailing_slash_but_keeps_root() {
        assert_eq!(path_key(Path::new(r"E:\Work\A\")), path_key(Path::new("e:/work/a")));
        assert_eq!(path_key(Path::new(r"C:\")), r"c:\");
        assert_eq!(path_key(Path::new(r"\\Server\Share\")), r"\\server\share");
    }

    #[test]
    fn merge_keeps_latest_time_and_added_dirs_have_none() {
        let merged = merge(&[vec![(r"E:\a".into(), 5)], vec![(r"e:\A\".into(), 9)]], &[r"E:\b".into()]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].last_used_ms, Some(9));
        assert!(merged[0].name.eq_ignore_ascii_case("a"));
        assert_eq!((merged[1].name.as_str(), merged[1].last_used_ms), ("b", None));
    }

    #[test]
    fn adding_a_known_dir_does_not_erase_its_time() {
        let merged = merge(&[vec![(r"E:\a".into(), 5)]], &[r"E:\A".into()]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].last_used_ms, Some(5));
    }

    #[test]
    fn merge_ignores_paths_that_are_not_windows_folders() {
        assert!(
            merge(&[vec![("/home/me/app".into(), 1), ("relative".into(), 2), ("".into(), 3)]], &[])
                .is_empty()
        );
    }

    #[test]
    fn drive_root_is_named_by_its_path() {
        assert_eq!(merge(&[vec![(r"C:\".into(), 1)]], &[])[0].name, r"C:\");
    }

    #[test]
    fn finds_claude_dirs_only() {
        let home = tempfile::tempdir().unwrap();
        for dir in [".claude", ".claudr", ".codex", ".claude-empty"] {
            fs::create_dir(home.path().join(dir)).unwrap();
            if dir != ".claude-empty" {
                fs::write(home.path().join(dir).join("history.jsonl"), "").unwrap();
            }
        }
        let elsewhere = tempfile::tempdir().unwrap();
        let extra = elsewhere.path().join("mine.jsonl");
        fs::write(&extra, "").unwrap();

        let same = home.path().join(".claude");
        let mut found = find_history_files(home.path(), Some(&same), std::slice::from_ref(&extra));
        found.sort();
        let mut expected =
            vec![same.join("history.jsonl"), home.path().join(".claudr").join("history.jsonl"), extra];
        expected.sort();
        assert_eq!(found, expected);
    }

    #[test]
    fn missing_home_finds_nothing() {
        assert!(find_history_files(Path::new(r"Q:\nope"), None, &[]).is_empty());
    }
}
