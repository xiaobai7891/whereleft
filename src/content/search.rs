//! Reads many files, several at a time, and tells what was found so far.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use super::{Line, Outcome, Wanted, pdf};
use crate::query::hits::Row;
use crate::win::process::step_back;

/// How often there is something to tell.
const OFTEN: Duration = Duration::from_millis(150);

/// What has happened since the last time.
#[derive(Debug, Default)]
pub struct News {
    /// These have it, with their places among all files.
    pub found: Vec<(usize, Row)>,
    /// So many files are done, and so many of them were too large or could not be read.
    pub done: usize,
    pub skipped: usize,
}

/// Goes on until everything is read, at least `most` are found or `is_stale` says so. The first files come first.
/// `program` is this one, for what it does not read itself.
pub fn search(
    files: &[Row],
    wanted: &Wanted,
    most: usize,
    program: &Path,
    is_stale: &(dyn Fn() -> bool + Sync),
    mut tell: impl FnMut(News),
) {
    let (next, count) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let (sender, outcomes) = channel::<(usize, Outcome)>();
    let threads = thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(8));
    thread::scope(|scope| {
        for _ in 0..threads.min(files.len()) {
            let (sender, next, count) = (sender.clone(), &next, &count);
            scope.spawn(move || {
                step_back();
                let mut pdf = pdf::Reader::new(program.into());
                while !is_stale() && count.load(Ordering::Relaxed) < most {
                    let place = next.fetch_add(1, Ordering::Relaxed);
                    let Some(file) = files.get(place) else { break };
                    let is_out = file.is_offline || file.size.is_some_and(|size| size > wanted.limit);
                    let outcome =
                        if is_out { Outcome::Skipped } else { wanted.look_into(&file.path, &mut pdf) };
                    if matches!(outcome, Outcome::Found(_)) {
                        count.fetch_add(1, Ordering::Relaxed);
                    }
                    if sender.send((place, outcome)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let (mut news, mut is_over) = (News::default(), false);
        while !is_over {
            let end = std::time::Instant::now() + OFTEN;
            loop {
                match outcomes.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
                    Ok((place, outcome)) => news.add(files, place, outcome),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        is_over = true;
                        break;
                    }
                }
            }
            if news.done > 0 {
                tell(std::mem::take(&mut news));
            }
        }
    });
}

impl News {
    fn add(&mut self, files: &[Row], place: usize, outcome: Outcome) {
        self.done += 1;
        match outcome {
            Outcome::Found(line) => self.found.push((place, with(&files[place], line))),
            Outcome::Skipped => self.skipped += 1,
            Outcome::Nothing => {}
        }
    }
}

fn with(file: &Row, line: Option<Line>) -> Row {
    Row { line, ..file.clone() }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::query::plan::Plan;

    fn row(path: &Path, size: usize) -> Row {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let size = Some(size as u64);
        Row {
            path: path.into(),
            name,
            is_dir: false,
            size,
            time: 0,
            marks: vec![],
            is_offline: false,
            line: None,
        }
    }

    fn wanted(text: &str) -> Wanted {
        Wanted { groups: Plan::new(text).unwrap().contents, limit: 1_000 }
    }

    #[test]
    fn everything_is_read_once_and_each_knows_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = vec![];
        for i in 0..500 {
            let path = dir.path().join(format!("{i}.txt"));
            let text = if i % 10 == 0 { format!("line\nneedle {i}") } else { "nothing".into() };
            fs::write(&path, &text).unwrap();
            files.push(row(&path, text.len()));
        }
        files.push(row(&dir.path().join("missing"), 1));
        files.push(row(&dir.path().join("0.txt"), 5_000));
        files.push(Row { is_offline: true, ..row(&dir.path().join("0.txt"), 1) });
        let (mut found, mut done, mut skipped) = (vec![], 0, 0);
        search(&files, &wanted("content:needle"), usize::MAX, Path::new("none"), &|| false, |news| {
            found.extend(news.found);
            (done, skipped) = (done + news.done, skipped + news.skipped);
        });
        found.sort_by_key(|(place, _)| *place);
        assert_eq!((done, skipped, found.len()), (503, 3, 50));
        for (i, (place, row)) in found.iter().enumerate() {
            assert_eq!((*place, &row.path), (i * 10, &files[i * 10].path));
            let line = row.line.as_ref().unwrap();
            assert_eq!((line.number, line.text.clone()), (Some(2), format!("needle {}", i * 10)));
        }
    }

    #[test]
    fn it_ends_as_soon_as_nobody_wants_to_know() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "needle").unwrap();
        let files = vec![row(&path, 6); 200_000];
        let (is_stale, mut done) = (AtomicBool::new(false), 0);
        search(
            &files,
            &wanted("!content:needle"),
            usize::MAX,
            Path::new("none"),
            &|| is_stale.load(Ordering::Relaxed),
            |news| {
                done += news.done;
                is_stale.store(true, Ordering::Relaxed);
            },
        );
        assert!(done > 0 && done < files.len() / 2, "{done}");
        // and when there is more than anybody can look at
        let mut found = 0;
        search(&files, &wanted("content:needle"), 1_000, Path::new("none"), &|| false, |news| {
            found += news.found.len()
        });
        assert!((1_000..1_100).contains(&found), "{found}");
    }
}
