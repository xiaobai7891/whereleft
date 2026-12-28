//! Looks into every folder of a drive once.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use super::names::{Names, push};
use super::places::Places;
use super::{LINK, OTHER, flags_for};
use crate::win::process::{in_background, processor_time, step_back};
use crate::win::volume::{Buffer, Found, Root};

/// What is in one folder.
#[derive(Default)]
pub struct Listing {
    names: Vec<u8>,
    pub items: Vec<Item>,
    /// When the folder itself was changed.
    pub time: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    name: (u32, u32),
    pub id: u64,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub time: u32,
}

impl Listing {
    pub fn read(&mut self, root: &Root, id: u64, buffer: &mut Buffer) -> io::Result<()> {
        self.clear();
        self.time = root.list(id, buffer, |found| self.add(found))?;
        Ok(())
    }

    pub fn clear(&mut self) {
        self.names.clear();
        self.items.clear();
        self.time = 0;
    }

    pub fn add(&mut self, found: Found) {
        let start = self.names.len() as u32;
        push(found.name, &mut self.names);
        self.items.push(Item {
            name: (start, self.names.len() as u32),
            id: found.id,
            is_dir: found.is_dir,
            is_link: found.is_link,
            size: found.size,
            time: found.time,
        });
    }

    pub fn name(&self, item: &Item) -> &[u8] {
        &self.names[item.name.0 as usize..item.name.1 as usize]
    }

    /// Whether it is a project of Rust.
    pub fn has_cargo(&self) -> bool {
        self.items.iter().any(|item| self.name(item) == b"Cargo.toml")
    }
}

/// Where folders are found.
pub trait Folders: Sync {
    /// What it takes to get to a folder, besides its number.
    type Way: Send;

    /// The one that everything else is in. It has to be there.
    fn top(&self) -> io::Result<(u64, Self::Way)>;

    /// Returns whether it could be read. An error means that nothing can be read any more.
    fn look_into(
        &self,
        id: u64,
        way: &Self::Way,
        listing: &mut Listing,
        buffer: &mut Buffer,
    ) -> io::Result<bool>;

    /// To something that is in the folder with this way.
    fn way_to(&self, item: &Item, name: &[u8], way: &Self::Way) -> Self::Way;
}

impl Folders for Root {
    type Way = ();

    fn top(&self) -> io::Result<(u64, ())> {
        let id = self.id()?;
        Listing::default().read(self, id, &mut Buffer::default())?;
        Ok((id, ()))
    }

    fn look_into(&self, id: u64, (): &(), listing: &mut Listing, buffer: &mut Buffer) -> io::Result<bool> {
        let is_read = listing.read(self, id, buffer).is_ok();
        if !is_read {
            // the drive may be gone
            self.id()?;
        }
        Ok(is_read)
    }

    fn way_to(&self, _: &Item, _: &[u8], (): &()) {}
}

pub struct Dir {
    pub id: u64,
    /// The number of the folder it is in.
    pub parent: u64,
    /// In `Tree::names`.
    pub name: u32,
    pub time: u32,
    pub flags: u8,
}

pub struct File {
    pub name: u32,
    pub time: u32,
    pub size: u64,
}

/// What one of the threads has found.
#[derive(Default)]
pub struct Batch {
    pub dirs: Vec<Dir>,
    pub lists: Vec<List>,
    /// In the order of `lists`.
    pub files: Vec<File>,
}

/// A folder that has been looked into.
pub struct List {
    pub folder: u64,
    /// When it was changed. The folder it is in is told about that only later.
    pub time: u32,
    /// So many files are in it.
    pub count: u32,
    /// There are folders in it that are left out.
    pub is_partial: bool,
}

/// Everything below a folder.
pub struct Tree {
    pub root: u64,
    pub names: Names,
    pub batches: Vec<Batch>,
}

struct Todo<W> {
    id: u64,
    flags: u8,
    way: W,
}

/// What the threads share. Each keeps what it finds to itself until another one has nothing to do.
struct Work<W> {
    /// What there is to do for anybody, and how many threads may still find more.
    shared: Mutex<(Vec<Todo<W>>, usize)>,
    wake: Condvar,
    idle: AtomicUsize,
    /// So many of the threads work, and the others wait.
    active: AtomicUsize,
    has_ended: AtomicBool,
    /// Why nothing can be read any more.
    error: OnceLock<io::Error>,
}

impl<W> Work<W> {
    fn new(first: Todo<W>, active: usize, threads: usize) -> Self {
        Self {
            shared: Mutex::new((vec![first], threads)),
            wake: Condvar::new(),
            idle: AtomicUsize::new(0),
            active: AtomicUsize::new(active),
            has_ended: AtomicBool::new(false),
            error: OnceLock::new(),
        }
    }

    fn is_active(&self, thread: usize) -> bool {
        thread < self.active.load(Ordering::Relaxed)
    }

    /// For a thread that has nothing left. Waits for more, or for the end.
    fn take(&self, thread: usize) -> Option<Todo<W>> {
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        shared.1 -= 1;
        let mut is_idle = false;
        while shared.1 > 0 && (shared.0.is_empty() || !self.is_active(thread)) {
            if !is_idle && self.is_active(thread) {
                is_idle = true;
                self.idle.fetch_add(1, Ordering::Relaxed);
            }
            shared = self.wake.wait(shared).unwrap_or_else(PoisonError::into_inner);
        }
        if is_idle {
            self.idle.fetch_sub(1, Ordering::Relaxed);
        }
        let todo = shared.0.pop();
        match todo {
            Some(_) => shared.1 += 1,
            None => self.wake.notify_all(),
        }
        todo
    }

    /// Leaves some of it to others. A thread that is to wait leaves everything.
    fn share(&self, thread: usize, own: &mut Vec<Todo<W>>) {
        let count = match own.len() {
            all if !self.is_active(thread) => all,
            all if self.idle.load(Ordering::Relaxed) > 0 => all / 2,
            _ => 0,
        };
        if count > 0 {
            let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            shared.0.extend(own.drain(..count));
            self.wake.notify_all();
        }
    }

    /// `load` is how much of the time a thread has kept a processor busy. While the threads wait for the disk,
    /// more of them get more out of it. Otherwise they would only be in the way of each other.
    fn adapt(&self, load: f64, least: usize, most: usize) {
        let active = self.active.load(Ordering::Relaxed);
        let better = match load {
            ..0.5 => (active * 2).min(most),
            0.9.. => (active / 2).max(least),
            _ => active,
        };
        self.active.store(better, Ordering::Relaxed);
        if better > active {
            let _shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
            self.wake.notify_all();
        }
    }
}

/// So many times as many threads are used at most when the disk is slow.
const MORE: usize = 4;

/// `threads` is how many there are at first. If it `is_quiet`, everybody else can use the disk first. `go_on` is
/// told how much there is so far, by any of the threads, and can end it. Then there is no tree.
pub fn walk<F: Folders>(
    folders: &F,
    places: &Places,
    threads: usize,
    is_quiet: bool,
    go_on: &(dyn Fn(u64) -> bool + Sync),
) -> io::Result<Option<Tree>> {
    // a folder that cannot be read counts as empty, but not this one
    let (id, way) = folders.top()?;
    let (names, count) = (Names::default(), AtomicU64::new(0));
    let work = Work::new(Todo { id, flags: 0, way }, threads, threads * MORE);
    let search = |thread: usize| {
        let (mut batch, mut listing, mut buffer) = (Batch::default(), Listing::default(), Buffer::default());
        let (mut own, mut looked, mut used) = (vec![], Instant::now(), processor_time());
        while let Some(todo) = own.pop().or_else(|| work.take(thread)) {
            // the others have to come to an end too
            if work.has_ended.load(Ordering::Relaxed) {
                own.clear();
                continue;
            }
            match folders.look_into(todo.id, &todo.way, &mut listing, &mut buffer) {
                Ok(true) => add(&listing, &todo, todo.id == id, places, &names, &mut batch, |item, flags| {
                    let way = folders.way_to(item, listing.name(item), &todo.way);
                    own.push(Todo { id: item.id, flags, way });
                }),
                Ok(false) => {}
                Err(error) => {
                    let _ = work.error.set(error);
                    work.has_ended.store(true, Ordering::Relaxed);
                }
            }
            let more = listing.items.len() as u64;
            if !go_on(count.fetch_add(more, Ordering::Relaxed) + more) {
                work.has_ended.store(true, Ordering::Relaxed);
            }
            work.share(thread, &mut own);
            if thread == 0 && looked.elapsed() > Duration::from_millis(500) {
                let before = std::mem::replace(&mut used, processor_time());
                let load = (used - before).as_secs_f64() / looked.elapsed().as_secs_f64();
                work.adapt(load / work.active.load(Ordering::Relaxed) as f64, threads, threads * MORE);
                looked = Instant::now();
            }
        }
        batch
    };
    let batches = thread::scope(|scope| {
        let search = &search;
        let start = |thread: usize| {
            scope.spawn(move || {
                if is_quiet {
                    return in_background(|| search(thread));
                }
                step_back();
                search(thread)
            })
        };
        let threads: Vec<_> = (0..threads * MORE).map(start).collect();
        threads.into_iter().map(|thread| thread.join().unwrap_or_default()).collect()
    });
    if let Some(error) = work.error.into_inner() {
        return Err(error);
    }
    let has_ended = work.has_ended.into_inner();
    Ok((!has_ended).then_some(Tree { root: id, names, batches }))
}

/// `found` is told about every folder that has to be looked into, with its flags.
fn add<W>(
    listing: &Listing,
    parent: &Todo<W>,
    is_top: bool,
    places: &Places,
    names: &Names,
    batch: &mut Batch,
    mut found: impl FnMut(&Item, u8),
) {
    let (has_cargo, mut is_partial) = (listing.has_cargo(), false);
    let before = batch.files.len();
    for item in &listing.items {
        let (name, time) = (listing.name(item), item.time);
        if !item.is_dir {
            batch.files.push(File { name: names.add(name), time, size: item.size });
            continue;
        }
        let own = places.judge(name, item.id, is_top, has_cargo);
        let Some(flags) = flags_for(own, item.is_link, parent.flags & OTHER) else {
            is_partial = true;
            continue;
        };
        batch.dirs.push(Dir { id: item.id, parent: parent.id, name: names.add(name), time, flags });
        if flags & LINK == 0 {
            found(item, flags);
        }
    }
    let count = (batch.files.len() - before) as u32;
    batch.lists.push(List { folder: parent.id, time: listing.time, count, is_partial });
}
