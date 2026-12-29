//! Reads many files, several at a time, and tells what was found so far.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use super::{Outcome, Wanted, pdf};
use crate::query::hits::Row;
use crate::win::process::step_back;
use crate::win::volume::is_remote;

/// How often there is something to tell.
const OFTEN: Duration = Duration::from_millis(150);
const THREADS: usize = 8;
/// The network may never answer, and must not keep all of them from their work.
const THREADS_ON_NETWORK: usize = 2;

/// What has happened since the last time.
#[derive(Debug, Default)]
pub struct News {
    /// These have it, with their places among all files.
    pub found: Vec<(usize, Row)>,
    /// So many files are done, and so many of them were too large or could not be read.
    pub done: usize,
    pub skipped: usize,
}

/// Some of the files, by their places. Several threads share them.
struct Queue {
    places: Vec<usize>,
    next: AtomicUsize,
}

struct Work {
    /// Nothing is left once nobody wants to know any more, however long somebody still waits for a file.
    files: RwLock<Vec<Row>>,
    wanted: Wanted,
    /// This program, for what is not read here.
    program: PathBuf,
    /// The threads end when this is set.
    stop: Arc<AtomicBool>,
}

/// Goes on until everything is read, `most` are found or `stop` is set. The first files come first. `program` is
/// this one, for what it does not read itself.
pub fn search(
    files: Vec<Row>,
    wanted: Wanted,
    most: usize,
    program: PathBuf,
    stop: Arc<AtomicBool>,
    mut tell: impl FnMut(News),
) {
    let queues = queues(&files);
    // the threads end as well once enough is found
    let own_stop = Arc::new(AtomicBool::new(false));
    let work = Arc::new(Work { files: RwLock::new(files), wanted, program, stop: own_stop.clone() });
    let (sender, outcomes) = channel();
    let threads = thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(THREADS));
    for (queue, threads) in queues.into_iter().zip([threads, THREADS_ON_NETWORK]) {
        let queue = Arc::new(queue);
        for _ in 0..threads.min(queue.places.len()) {
            let (work, queue, sender) = (work.clone(), queue.clone(), sender.clone());
            thread::spawn(move || work.read(&queue, &sender));
        }
    }
    drop(sender);
    let (mut news, mut found, mut is_over) = (News::default(), 0, false);
    while !is_over && !stop.load(Ordering::Relaxed) {
        let end = Instant::now() + OFTEN;
        while !is_over && !stop.load(Ordering::Relaxed) {
            match outcomes.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok((place, outcome)) => {
                    found += usize::from(matches!(outcome, Outcome::Found(_)));
                    news.add(&work, place, outcome);
                    is_over = found >= most;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => is_over = true,
            }
        }
        if news.done > 0 && !stop.load(Ordering::Relaxed) {
            tell(std::mem::take(&mut news));
        }
    }
    own_stop.store(true, Ordering::Relaxed);
    *work.files.write().unwrap_or_else(PoisonError::into_inner) = vec![];
}

/// Those on this computer, and those on the network.
fn queues(files: &[Row]) -> [Queue; 2] {
    let mut drives = HashMap::new();
    let mut is_far = |path: &Path| match path.as_os_str().as_encoded_bytes() {
        [b'\\', b'\\', ..] => true,
        [letter, b':', ..] => *drives.entry(*letter).or_insert_with(|| is_remote((*letter).into())),
        _ => false,
    };
    let (far, near) = (0..files.len()).partition(|place| is_far(&files[*place].path));
    [near, far].map(|places| Queue { places, next: AtomicUsize::new(0) })
}

impl Work {
    fn file<R>(&self, place: usize, look: impl FnOnce(&Row) -> R) -> Option<R> {
        self.files.read().unwrap_or_else(PoisonError::into_inner).get(place).map(look)
    }

    fn read(&self, queue: &Queue, sender: &Sender<(usize, Outcome)>) {
        step_back();
        let mut pdf = pdf::Reader::new(self.program.clone(), self.stop.clone());
        while !self.stop.load(Ordering::Relaxed) {
            let Some(place) = queue.places.get(queue.next.fetch_add(1, Ordering::Relaxed)) else { break };
            let is_out =
                |file: &Row| file.is_offline || file.size.is_some_and(|size| size > self.wanted.limit);
            let path = self.file(*place, |file| (!is_out(file)).then(|| file.path.clone()));
            let Some(path) = path else { break };
            let outcome = path.map_or(Outcome::Skipped, |path| self.wanted.look_into(&path, &mut pdf));
            if sender.send((*place, outcome)).is_err() {
                break;
            }
        }
    }
}

impl News {
    fn add(&mut self, work: &Work, place: usize, outcome: Outcome) {
        self.done += 1;
        match outcome {
            Outcome::Found(line) => {
                let row = work.file(place, |file| Row { line, ..file.clone() });
                self.found.extend(row.map(|row| (place, row)));
            }
            Outcome::Skipped => self.skipped += 1,
            Outcome::Nothing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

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

    fn read(files: Vec<Row>, text: &str, most: usize, stop: &Arc<AtomicBool>, tell: impl FnMut(News)) {
        let wanted = Wanted::new(Plan::new(text).unwrap().contents, 1_000);
        search(files, wanted, most, "none".into(), stop.clone(), tell);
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
        files.push(Row { is_offline: true, ..row(Path::new(r"\\nas\share\0.txt"), 1) });
        let (mut found, mut done, mut skipped) = (vec![], 0, 0);
        read(files.clone(), "content:needle", usize::MAX, &Default::default(), |news| {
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
        let (stop, mut done) = (Arc::default(), 0);
        read(files.clone(), "!content:needle", usize::MAX, &stop, |news| {
            done += news.done;
            stop.store(true, Ordering::Relaxed);
        });
        assert!(done > 0 && done < files.len() / 2, "{done}");
        // and when there is more than anybody can look at
        let mut found = 0;
        read(files, "content:needle", 1_000, &Default::default(), |news| found += news.found.len());
        assert_eq!(found, 1_000);
    }

    #[test]
    fn what_is_on_the_network_has_its_own_threads() {
        let files = [r"C:\a", r"\\nas\s\b", r"C:\c", r"\\nas\s\d"].map(|path| row(Path::new(path), 1));
        assert_eq!(queues(&files).map(|queue| queue.places), [vec![0, 2], vec![1, 3]]);
    }
}
