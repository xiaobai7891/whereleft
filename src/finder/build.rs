//! Writes the indexes of drives, one after the other.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use super::Message;
use super::disk::{Kind, Source};
use crate::index::file::{Base, Stamp};
use crate::index::places::Places;
use crate::index::visit::Visit;
use crate::index::walk::walk;
use crate::win::presence::is_fullscreen;
use crate::win::process::{in_background, step_back};
use crate::win::volume::Root;

/// More of them are hardly faster: they wait for each other inside of Windows.
const THREADS: usize = 4;

/// The index of this is to be written into the file.
pub struct Job {
    pub source: Source,
    pub top: PathBuf,
    pub places: Arc<Places>,
    pub file: PathBuf,
    /// Nobody waits for it.
    pub is_quiet: bool,
    /// The user need not hear about it. It happens all the time.
    pub is_secret: bool,
}

/// Goes on until everything is written or `stop` is set. All jobs are of the same `kind`.
pub fn start(jobs: Vec<Job>, kind: Kind, stop: Arc<AtomicBool>, sender: Sender<Message>) {
    thread::spawn(move || {
        step_back();
        for job in jobs {
            let watcher = Watcher::new(&stop, |count| {
                let progress = (!job.is_secret).then(|| (job.source.label(), count));
                let _ = sender.send(Message::Progress(kind, progress));
            });
            let start = Instant::now();
            let write = || write(&job, &|count| watcher.ask(count));
            let written = if job.is_quiet { in_background(write) } else { write() };
            if stop.load(Ordering::Relaxed) {
                // nobody is told about it
                let _ = fs::remove_file(&job.file);
                break;
            }
            let written = written.map(|()| start.elapsed());
            let _ = sender.send(Message::Written(job.source, job.file, written));
        }
        let _ = sender.send(Message::BuildOver(kind));
    });
}

fn write(job: &Job, go_on: &(dyn Fn(u64) -> bool + Sync)) -> io::Result<()> {
    let threads = thread::available_parallelism().map_or(1, |count| count.get().div_ceil(2).min(THREADS));
    let mut stamp = Stamp { serial: job.source.serial(), places: job.places.mark(), ..Stamp::default() };
    let tree = match &job.source {
        Source::Drive(_) => {
            let root = Root::open(&job.top)?;
            let journal = root.journal()?;
            // whatever happens from now on will be looked at again
            (stamp.journal, stamp.usn) = (journal.id, journal.next);
            walk(&root, &job.places, threads, job.is_quiet, go_on)?
        }
        Source::Outside(place) => {
            let tree = walk(&Visit::new(&job.top), &job.places, threads, job.is_quiet, go_on)?;
            // somebody may have put another stick in
            if place.locate().as_ref() != Some(&job.top) {
                return Err(io::ErrorKind::NotFound.into());
            }
            tree
        }
    };
    tree.map_or(Ok(()), |tree| Base::write(tree, stamp, &job.file))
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

/// Where the next index goes. The one before may still be in use.
pub fn new_file(dir: &Path, source: &Source, now_ms: i64) -> PathBuf {
    dir.join(format!("{}{now_ms:x}.idx", source.prefix()))
}
