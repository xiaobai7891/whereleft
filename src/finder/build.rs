//! Writes the indexes of drives, one after the other.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use super::Message;
use crate::index::file::{Base, Stamp};
use crate::index::places::Places;
use crate::index::walk::walk;
use crate::win::presence::is_fullscreen;
use crate::win::process::{in_background, step_back};
use crate::win::volume::{Drive, Root};

/// More of them are hardly faster: they wait for each other inside of Windows.
const THREADS: usize = 4;

/// A drive whose index is to be written into this file.
pub struct Job {
    pub drive: Drive,
    pub top: PathBuf,
    pub places: Arc<Places>,
    pub file: PathBuf,
    /// Nobody waits for it.
    pub is_quiet: bool,
}

/// Goes on until everything is written or `stop` is set.
pub fn start(jobs: Vec<Job>, stop: Arc<AtomicBool>, sender: Sender<Message>) {
    thread::spawn(move || {
        step_back();
        for job in jobs {
            let watcher = Watcher::new(&stop, |count| {
                let _ = sender.send(Message::Progress(job.drive.letter, count));
            });
            let write = || write(&job, &|count| watcher.ask(count));
            let written = if job.is_quiet { in_background(write) } else { write() };
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let _ = sender.send(Message::Written(job.drive, job.file, written));
        }
        let _ = sender.send(Message::BuildOver);
    });
}

fn write(job: &Job, go_on: &(dyn Fn(u64) -> bool + Sync)) -> io::Result<()> {
    let root = Root::open(&job.top)?;
    let journal = root.journal()?;
    // whatever happens from now on will be looked at again
    let (serial, usn) = (job.drive.serial, journal.next);
    let stamp = Stamp { serial, journal: journal.id, usn, places: job.places.mark() };
    let threads = thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(THREADS));
    match walk(&root, &job.places, threads, job.is_quiet, go_on)? {
        Some(tree) => Base::write(tree, stamp, &job.file),
        None => Ok(()),
    }
}

/// Is asked by all threads whether to go on. A game must not notice any of this.
struct Watcher<'a, T> {
    stop: &'a AtomicBool,
    tell: T,
    start: Instant,
    /// When somebody has looked around, in milliseconds since the start.
    looked: AtomicU64,
    is_paused: AtomicBool,
}

impl<'a, T: Fn(u64)> Watcher<'a, T> {
    fn new(stop: &'a AtomicBool, tell: T) -> Self {
        let (start, looked) = (Instant::now(), AtomicU64::new(0));
        Self { stop, tell, start, looked, is_paused: AtomicBool::new(false) }
    }

    fn ask(&self, count: u64) -> bool {
        const LOOK_MS: u64 = 250;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return false;
            }
            let (now, looked) =
                (self.start.elapsed().as_millis() as u64, self.looked.load(Ordering::Relaxed));
            let is_first =
                || self.looked.compare_exchange(looked, now, Ordering::Relaxed, Ordering::Relaxed).is_ok();
            if now >= looked + LOOK_MS && is_first() {
                self.is_paused.store(is_fullscreen(), Ordering::Relaxed);
                (self.tell)(count);
            }
            if !self.is_paused.load(Ordering::Relaxed) {
                return true;
            }
            thread::sleep(Duration::from_millis(LOOK_MS));
        }
    }
}

/// Where the next index of a drive goes. The one before may still be in use.
pub fn new_file(dir: &Path, drive: Drive, now_ms: i64) -> PathBuf {
    dir.join(format!("{}{now_ms:x}.idx", prefix(drive)))
}

/// What the names of all files about this drive begin with.
pub fn prefix(drive: Drive) -> String {
    format!("{}{:08x}-", drive.letter, drive.serial)
}
