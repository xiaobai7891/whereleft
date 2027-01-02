//! The thread that owns the indexes. It has them written, keeps them up to date and answers what the window asks.

mod build;
mod disk;

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use build::Job;
pub use disk::Source;
use disk::{Disk, Kind, files_of};

use crate::content::search::{News, search};
use crate::content::{LARGE, LARGEST, Wanted};
use crate::export::{Format, save};
use crate::query::find::{Drives, Query, Scope, find};
use crate::query::hits::{MOST_DRIVES, Row};
use crate::query::parse::Fact;
use crate::query::plan::{Plan, Which, is_about_content};
use crate::searched::Searched;
use crate::storage::{load_or_default, write_atomic};
use crate::win::error_code;
use crate::win::presence::is_fullscreen;
use crate::win::session::is_locked;
use crate::win::time::now_ms;
use crate::win::volume::{Buffer, Drive, Outside, drives, seconds};

/// Who wants to know something. Each only gets the answer to the last question.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asker {
    Page,
    Quick,
}

/// What belongs where, as in `index::places`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub other: Vec<String>,
    pub main: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
}

pub enum Order {
    /// Nothing is indexed before this has come with `true`. The last part is what else to look into.
    Settings(bool, Rules, Vec<Outside>),
    /// The folders the user works in.
    Projects(Vec<PathBuf>),
    /// Somebody wants to search, or nobody any longer.
    InUse(bool),
    /// The number tells the answer from those to earlier questions. So many rows are wanted at most.
    Ask(Asker, u32, Query, usize),
    /// So many for the last question.
    More(Asker, usize),
    /// Everything that is found with this is to be written into a file.
    Export(Query, Format, PathBuf),
    /// The user has opened this.
    Opened(PathBuf),
    /// It is somewhere else now, or was deleted.
    Moved(PathBuf, Option<PathBuf>),
    /// Everything is to be indexed anew.
    Build,
    /// Only the places without a journal.
    Visit,
    /// Drives have come or gone.
    Drives,
    /// Only those drives with which something has gone wrong.
    Retry,
    Cancel,
    /// The indexes are to be deleted. After that it takes `Settings` to have them written again.
    Remove,
}

pub enum Answer {
    State(IndexState),
    Found(Asker, Found),
    /// How much is in the file, or the number of the error.
    Exported(Result<usize, u32>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub round: u32,
    pub total: usize,
    /// So many of these are in main places.
    pub main: usize,
    /// The first ones.
    pub rows: Vec<Row>,
    /// How far it has come, if files have to be read for this.
    pub reading: Option<Reading>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// So many files of all are done.
    pub done: usize,
    pub all: usize,
    /// So many of them were too large, or could not be read.
    pub skipped: usize,
    /// Only the folders that the user works in are searched.
    pub is_in_projects: bool,
    /// Not all files are known yet, because an index is still being written.
    pub is_partial: bool,
    /// Nothing more will be found.
    pub is_over: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexState {
    /// The drives that can be searched.
    pub ready: Vec<char>,
    /// What is being indexed, and how much was found there so far.
    pub building: Option<(String, u64)>,
    /// Some of what has changed is not known.
    pub is_outdated: bool,
    /// Windows does not keep track of changes there.
    pub without_journal: Vec<char>,
    /// Drives where it cannot be read what has changed, with the number of the error.
    pub unread: Vec<(char, u32)>,
    /// Much has changed, and it is not all in the index yet.
    pub is_catching_up: bool,
    /// What could not be indexed, with the number of the error.
    pub failed: Vec<(String, u32)>,
    /// All indexes of drives.
    pub bytes: u64,
    /// The places that the user has added.
    pub outside: Vec<OutsideState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutsideState {
    /// As it was added.
    pub place: Outside,
    /// Where it is now, or was the last time.
    pub top: PathBuf,
    pub is_offline: bool,
    /// Of the index; nothing if there is none.
    pub bytes: Option<u64>,
}

enum Message {
    Order(Order),
    /// So much was found there so far, unless the user need not know.
    Progress(Kind, Option<(String, u64)>),
    /// The index was written into this file in so much time, or not.
    Written(Source, PathBuf, io::Result<Duration>),
    BuildOver(Kind),
    /// Where the place is now, if it is there.
    Located(Outside, Option<PathBuf>),
    Exported(io::Result<usize>),
    /// From files that were read for the question with this number. Nothing more will come without any.
    Read(Asker, u32, Option<News>),
    Quit,
}

/// How long everything takes. The tests are in a hurry.
#[derive(Clone, Copy)]
struct Pace {
    /// Between two looks at what has changed, while somebody is searching.
    look: Duration,
    /// The same while nobody is.
    idle_look: Duration,
    /// So long after the last use the memory is given back.
    release: Duration,
    /// Right after it was started, the computer has enough to do.
    rest: Duration,
    /// An index that nobody has asked for is not written again before that.
    again: Duration,
    /// How often the sizes of folders are added up while something changes.
    sizes: Duration,
    /// While somebody is searching, places without a journal are looked through so often at most.
    visit: Duration,
    /// How often it is checked whether they are still there.
    locate: Duration,
    /// No files are read before the user has stopped typing for so long.
    typing: Duration,
    /// So long it is worth to wait for a place that is looked through again.
    patience: Duration,
}

const PACE: Pace = Pace {
    look: Duration::from_secs(1),
    idle_look: Duration::from_secs(300),
    release: Duration::from_secs(60),
    rest: Duration::from_secs(120),
    again: Duration::from_secs(1_800),
    sizes: Duration::from_secs(5),
    visit: Duration::from_secs(300),
    locate: Duration::from_secs(60),
    typing: Duration::from_millis(300),
    patience: Duration::from_secs(10),
};

/// What there is to know about the computer.
struct Computer {
    /// The drives and where they are.
    drives: Box<dyn Fn() -> Vec<(Drive, PathBuf)> + Send>,
    /// Nobody can see us now, because of a game for example.
    is_busy: Box<dyn Fn() -> bool + Send>,
}

/// `C:\`
pub fn top(drive: Drive) -> PathBuf {
    PathBuf::from(format!(r"{}:\", drive.letter))
}

/// Lets somebody search once, without keeping or changing anything. Nothing if there is no index. Otherwise the
/// second value is whether everything that has changed since then is known.
pub fn once<R>(
    dir: &Path,
    searched: &Searched,
    rules: &Rules,
    projects: &[PathBuf],
    sources: impl Iterator<Item = (Source, PathBuf)>,
    look: impl FnOnce(Drives) -> R,
) -> Option<(R, bool)> {
    let mut buffer = Buffer::default();
    let mut disks: Vec<Disk> = sources.map(|(source, top)| Disk::peek(source, top, dir, rules)).collect();
    disks.retain(Disk::has_index);
    disks.truncate(MOST_DRIVES);
    for disk in &mut disks {
        disk.load();
        disk.look(&mut buffer);
        while disk.has_todo() {
            disk.catch_up();
        }
        disk.learn(projects, searched, false);
    }
    let volumes: Vec<_> = disks.iter().filter_map(Disk::volume).collect();
    let is_complete = disks.iter().all(|disk| disk.unread.is_none() && !disk.is_outdated());
    (!volumes.is_empty()).then(|| (look(&volumes), is_complete))
}

/// The thread ends when this is dropped.
pub struct Finder {
    sender: Sender<Message>,
    /// The numbers of the last questions.
    latest: Arc<[AtomicU32; 2]>,
}

impl Finder {
    /// The indexes are kept in `dir`, and what was opened in the file `searched`.
    pub fn start(dir: PathBuf, searched: PathBuf, tell: impl Fn(Answer) + Send + 'static) -> Self {
        let computer = Computer {
            drives: Box::new(|| drives().into_iter().map(|drive| (drive, top(drive))).collect()),
            is_busy: Box::new(|| is_fullscreen() || is_locked()),
        };
        Self::start_with(dir, searched, computer, PACE, tell)
    }

    fn start_with(
        dir: PathBuf,
        searched_file: PathBuf,
        computer: Computer,
        pace: Pace,
        tell: impl Fn(Answer) + Send + 'static,
    ) -> Self {
        let (sender, messages) = channel();
        let latest = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
        let (own_sender, own_latest) = (sender.clone(), latest.clone());
        thread::spawn(move || {
            let rest_until = Instant::now() + pace.rest;
            let keeper = Keeper {
                dir,
                searched: load_or_default(&searched_file).value,
                searched_file,
                computer,
                pace,
                tell: Box::new(tell),
                messages,
                sender: own_sender,
                latest: own_latest,
                rules: Rules::default(),
                outside: vec![],
                locating: vec![],
                locate_at: rest_until,
                projects: vec![],
                disks: vec![],
                questions: [None, None],
                builds: [None, None],
                asked: None,
                visit_from: Instant::now(),
                buffer: Buffer::default(),
                told: IndexState::default(),
                is_on: false,
                is_in_use: false,
                is_cancelled: false,
                is_removed: false,
                has_news: false,
                next_look: rest_until,
                looked: Instant::now(),
                release_at: None,
                sizes_at: None,
                rest_until,
            };
            keeper.run();
        });
        Self { sender, latest }
    }

    pub fn tell(&self, order: Order) {
        if let Order::Ask(asker, round, ..) = &order {
            self.latest[*asker as usize].store(*round, Ordering::Relaxed);
        }
        let _ = self.sender.send(Message::Order(order));
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Quit);
    }
}

struct Question {
    round: u32,
    query: Query,
    count: usize,
    /// What was told last.
    told: Option<Found>,
    /// The answer may be another one now.
    is_outdated: bool,
    /// When it may be looked for again. What takes long is not done all the time.
    again: Instant,
    /// Files are being read for it, or were. That happens only once.
    read: Option<Read>,
    /// Before that, places without a journal are looked through, but nobody waits longer than until then.
    patience: Option<Instant>,
}

struct Read {
    /// The number of the question for which it was begun.
    id: u32,
    /// By their places among all files.
    found: BTreeMap<usize, Row>,
    /// So many of all files are in main places.
    main: usize,
    reading: Reading,
    _stop: Stop,
}

/// Whoever reads files stops when this is dropped.
struct Stop(Arc<AtomicBool>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Question {
    /// What there is so far, in the order that the user wants to see.
    fn rows(&self, count: usize) -> Option<Vec<Row>> {
        let mut rows: Vec<&Row> = self.read.as_ref()?.found.values().collect();
        if let Some((column, is_descending)) = self.query.sort {
            rows.sort_by(|a, b| {
                let order = a.compare(b, column);
                if is_descending { order.reverse() } else { order }
            });
        }
        Some(rows.into_iter().take(count).cloned().collect())
    }

    fn found(&self) -> Option<Found> {
        let read = self.read.as_ref()?;
        let total = read.found.len();
        // the others only have their own place if nothing is sorted
        let main = if self.query.sort.is_some() { total } else { read.found.range(..read.main).count() };
        let (rows, reading) = (self.rows(self.count)?, Some(read.reading.clone()));
        Some(Found { round: self.round, total, main, rows, reading })
    }

    /// Whether files that were read for this one can be used for `query`.
    fn is_like(&self, query: &Query) -> bool {
        let is_resorted = self.query.sort != query.sort;
        is_resorted && self.query == Query { sort: self.query.sort, ..query.clone() }
    }

    /// One of the files has another name now, or is gone.
    fn moved(&mut self, from: &Path, to: Option<&Path>) {
        let Some(read) = &mut self.read else { return };
        match to {
            Some(to) => read.found.values_mut().filter(|row| row.path == from).for_each(|row| row.rename(to)),
            None => read.found.retain(|_, row| row.path != from),
        }
    }
}

struct Build {
    stop: Arc<AtomicBool>,
    sources: Vec<Source>,
    progress: Option<(String, u64)>,
}

struct Keeper {
    dir: PathBuf,
    searched: Searched,
    searched_file: PathBuf,
    computer: Computer,
    pace: Pace,
    tell: Box<dyn Fn(Answer) + Send>,
    messages: Receiver<Message>,
    /// For the thread that writes the indexes.
    sender: Sender<Message>,
    latest: Arc<[AtomicU32; 2]>,
    rules: Rules,
    /// What else to look into besides the drives.
    outside: Vec<Outside>,
    /// Somebody is finding out whether these are there.
    locating: Vec<Outside>,
    locate_at: Instant,
    projects: Vec<PathBuf>,
    disks: Vec<Disk>,
    /// By `Asker`.
    questions: [Option<Question>; 2],
    /// By `Kind`.
    builds: [Option<Build>; 2],
    /// When somebody has searched for something the last time, while the page is still there.
    asked: Option<Instant>,
    /// Places without a journal are not looked through before.
    visit_from: Instant,
    buffer: Buffer,
    /// The state that was told last.
    told: IndexState,
    is_on: bool,
    is_in_use: bool,
    /// The user does not want an index to be written now.
    is_cancelled: bool,
    is_removed: bool,
    /// The projects are other ones, or something was opened.
    has_news: bool,
    next_look: Instant,
    /// When somebody has looked the last time.
    looked: Instant,
    release_at: Option<Instant>,
    /// When to add up the sizes of folders. They are shown, but are missing or not up to date.
    sizes_at: Option<Instant>,
    rest_until: Instant,
}

impl Keeper {
    fn run(mut self) {
        loop {
            let next = self.next();
            let waiting: Vec<Message> = next.into_iter().chain(self.messages.try_iter()).collect();
            for message in waiting {
                match message {
                    Message::Quit => return self.quit(),
                    Message::Order(order) => self.obey(order),
                    Message::Progress(kind, progress) => {
                        if let Some(build) = &mut self.builds[kind as usize] {
                            build.progress = progress;
                        }
                    }
                    Message::Read(asker, id, news) => self.hear(asker, id, news),
                    Message::Exported(result) => {
                        (self.tell)(Answer::Exported(result.map_err(|error| error_code(&error))));
                    }
                    Message::Written(source, file, result) => self.take(&source, file, result),
                    Message::Located(place, top) => {
                        self.locating.retain(|other| *other != place);
                        let source = Source::Outside(place);
                        let disk = self.disks.iter_mut().find(|disk| disk.source == source);
                        if disk.is_some_and(|disk| disk.locate(top)) {
                            self.outdate_answers();
                        }
                    }
                    Message::BuildOver(kind) => {
                        self.builds[kind as usize] = None;
                        if self.is_removed {
                            self.remove();
                        }
                    }
                }
            }
            if self.is_on {
                self.work();
            }
            self.tell_state();
        }
    }

    /// Waits for a message, but not longer than until there is something to do.
    fn next(&self) -> Option<Message> {
        match self.due() {
            // it cannot fail, because we could always send one ourselves
            None => self.messages.recv().ok(),
            Some(due) => self.messages.recv_timeout(due.saturating_duration_since(Instant::now())).ok(),
        }
    }

    /// When there is something to do. Never while everything is off.
    fn due(&self) -> Option<Instant> {
        if !self.is_on {
            return None;
        }
        let now = Instant::now();
        let outdated = self.questions.iter().flatten().filter(|question| question.is_outdated);
        let has_todo = self.is_in_use && self.disks.iter().any(Disk::has_todo);
        let others = [
            outdated.map(|question| question.again).min(),
            has_todo.then_some(now),
            self.build_at(Kind::Drive),
            self.build_at(Kind::Outside),
            self.release_at,
            self.sizes_at.filter(|_| self.is_in_use),
            (self.is_in_use && !self.outside.is_empty()).then_some(self.locate_at),
        ];
        others.into_iter().flatten().chain([self.next_look]).min()
    }

    fn obey(&mut self, order: Order) {
        let now = Instant::now();
        match order {
            Order::Settings(is_on, rules, outside) => {
                let is_other = outside != self.outside;
                if is_other {
                    self.set_outside(outside);
                }
                if rules != self.rules {
                    self.rules = rules;
                    self.disks.iter_mut().for_each(|disk| disk.set_rules(&self.rules));
                    // what is being written would be outdated right away
                    self.stop_all();
                }
                if is_on && !self.is_on {
                    (self.is_on, self.is_cancelled, self.is_removed) = (true, false, false);
                    self.find_disks();
                    if self.is_in_use {
                        self.next_look = now;
                    }
                } else if !is_on && self.is_on {
                    self.turn_off();
                } else if self.is_on && is_other {
                    self.find_disks();
                }
            }
            Order::Projects(mut projects) => {
                // the one that was used last comes first, which does not matter here
                projects.sort_unstable();
                self.has_news |= projects != self.projects;
                self.projects = projects;
            }
            Order::InUse(true) => self.begin(),
            Order::InUse(false) => {
                (self.is_in_use, self.asked) = (false, None);
                // files that were read for it are not read again
                for question in &mut self.questions {
                    question.take_if(|question| question.read.is_none());
                }
                self.release_at = Some(now + self.pace.release);
                self.next_look = now + self.pace.idle_look;
            }
            Order::Ask(asker, round, query, count) => {
                self.begin();
                if !query.is_empty() {
                    self.asked = Some(now);
                }
                let before = self.questions[asker as usize].take().filter(|before| before.is_like(&query));
                let read = before.and_then(|before| before.read);
                let again = if is_about_content(&query.text) { now + self.pace.typing } else { now };
                let (told, patience, is_outdated) = (None, None, read.is_none());
                let question = Question { round, query, count, told, is_outdated, again, read, patience };
                if let Some(found) = question.found() {
                    (self.tell)(Answer::Found(asker, found));
                }
                self.questions[asker as usize] = Some(question);
            }
            Order::More(asker, count) => {
                if let Some(question) = &mut self.questions[asker as usize] {
                    question.count = count;
                    match question.found() {
                        Some(found) => (self.tell)(Answer::Found(asker, found)),
                        None => (question.is_outdated, question.again) = (true, now),
                    }
                }
            }
            Order::Export(query, format, file) => self.export(query, format, file),
            Order::Opened(path) => {
                self.searched.opened(&path, now_ms());
                self.save_searched();
            }
            Order::Moved(from, to) => {
                self.searched.moved(&from, to.as_deref());
                for (asker, question) in [Asker::Page, Asker::Quick].into_iter().zip(&mut self.questions) {
                    let Some(question) = question else { continue };
                    question.moved(&from, to.as_deref());
                    // what was told a moment ago still had it
                    if let Some(found) = question.found() {
                        (self.tell)(Answer::Found(asker, found));
                    }
                }
                self.save_searched();
                // whoever did that wants to see it
                self.next_look = now;
            }
            Order::Build => {
                self.is_cancelled = false;
                self.find_disks();
                self.disks.iter_mut().for_each(Disk::give_up);
            }
            Order::Visit => {
                self.is_cancelled = false;
                // it has been in some of the folders already
                self.stop(Kind::Outside);
                self.visit_from = now;
                self.disks.iter_mut().filter(|disk| disk.is_outside()).for_each(Disk::give_up);
                self.locate();
                // files are only read again when the user wants that
                for question in self.questions.iter_mut().flatten().filter(|question| question.read.is_some())
                {
                    (question.read, question.is_outdated, question.again) = (None, true, now);
                    question.patience = Some(now + self.pace.patience);
                }
            }
            Order::Drives => {
                if self.is_on && self.is_in_use {
                    self.find_disks();
                    self.outdate_answers();
                } else if self.is_on {
                    self.locate();
                }
            }
            Order::Retry => {
                self.is_cancelled = false;
                self.find_disks();
                self.disks.iter_mut().filter(|disk| disk.trouble.is_some()).for_each(Disk::give_up);
            }
            Order::Cancel => {
                self.is_cancelled = true;
                self.stop_all();
            }
            Order::Remove => {
                self.turn_off();
                self.is_removed = true;
                self.remove();
            }
        }
    }

    /// There can be millions, and others want to search meanwhile.
    fn export(&self, query: Query, format: Format, file: PathBuf) {
        if is_about_content(&query.text) {
            let question = self.questions[Asker::Page as usize].as_ref();
            let question = question.filter(|question| question.query.text == query.text);
            let rows = question.and_then(|question| question.rows(usize::MAX));
            let sender = self.sender.clone();
            thread::spawn(move || {
                let missing = || Err(io::ErrorKind::NotFound.into());
                let result = rows.map_or_else(missing, |rows| save(rows.into_iter(), format, &file));
                let _ = sender.send(Message::Exported(result));
            });
            return;
        }
        let sources: Vec<_> = self.disks.iter().map(|disk| (disk.source.clone(), disk.top.clone())).collect();
        let (dir, searched, sender) = (self.dir.clone(), self.searched.clone(), self.sender.clone());
        let (rules, projects) = (self.rules.clone(), self.projects.clone());
        thread::spawn(move || {
            let saved = once(&dir, &searched, &rules, &projects, sources.into_iter(), |volumes| {
                volumes.iter().for_each(|(volume, _)| volume.add_up());
                let hits = find(volumes, &query, usize::MAX, &|| false).ok_or(io::ErrorKind::Interrupted)?;
                save(hits.each(volumes), format, &file)
            });
            let result = saved.map_or_else(|| Err(io::ErrorKind::NotFound.into()), |(result, _)| result);
            let _ = sender.send(Message::Exported(result));
        });
    }

    fn save_searched(&mut self) {
        self.has_news = true;
        self.outdate_answers();
        if let Ok(json) = serde_json::to_vec_pretty(&self.searched) {
            let _ = write_atomic(&self.searched_file, &json);
        }
    }

    fn outdate_answers(&mut self) {
        let questions = self.questions.iter_mut().flatten().filter(|question| question.read.is_none());
        questions.for_each(|question| question.is_outdated = true);
    }

    /// Somebody wants to search.
    fn begin(&mut self) {
        self.release_at = None;
        if std::mem::replace(&mut self.is_in_use, true) {
            return;
        }
        // files may have been read while nobody could see it
        for (asker, question) in [Asker::Page, Asker::Quick].into_iter().zip(&self.questions) {
            if let Some(found) = question.as_ref().and_then(Question::found) {
                (self.tell)(Answer::Found(asker, found));
            }
        }
        if self.is_on {
            self.find_disks();
            self.next_look = Instant::now();
        }
    }

    /// Drives can come and go.
    fn find_disks(&mut self) {
        let mut before = std::mem::take(&mut self.disks);
        let drives = (self.computer.drives)().into_iter().map(|(drive, top)| (Source::Drive(drive), top));
        let outside = self.outside.iter().map(|place| (Source::Outside(place.clone()), place.path.clone()));
        for (source, top) in drives.chain(outside).take(MOST_DRIVES) {
            let known = before.iter().position(|disk| disk.source == source).map(|i| before.swap_remove(i));
            self.disks.push(known.unwrap_or_else(|| Disk::new(source, top, &self.dir, &self.rules)));
        }
        self.locate();
    }

    /// Finds out which of the added places are there. That can take long, so nobody here waits for it.
    fn locate(&mut self) {
        self.locate_at = Instant::now() + self.pace.locate;
        for place in &self.outside {
            if self.locating.contains(place) {
                continue;
            }
            self.locating.push(place.clone());
            let (place, sender) = (place.clone(), self.sender.clone());
            thread::spawn(move || {
                let top = place.locate();
                let _ = sender.send(Message::Located(place, top));
            });
        }
    }

    fn set_outside(&mut self, outside: Vec<Outside>) {
        let before = std::mem::replace(&mut self.outside, outside);
        for place in before.into_iter().filter(|place| !self.outside.contains(place)).collect::<Vec<_>>() {
            let source = Source::Outside(place);
            let build = &self.builds[Kind::Outside as usize];
            if build.as_ref().is_some_and(|build| build.sources.contains(&source)) {
                self.stop(Kind::Outside);
            }
            // Windows does not delete a file while it is in use
            self.disks.retain(|disk| disk.source != source);
            for file in files_of(&source, &self.dir) {
                let _ = fs::remove_file(file);
            }
        }
        self.outdate_answers();
    }

    fn turn_off(&mut self) {
        self.stop_all();
        self.asked = None;
        self.save();
        self.is_on = false;
        self.disks.clear();
        self.questions = [None, None];
    }

    /// As far as that is possible while somebody is still writing.
    fn remove(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        let _ = fs::remove_file(&self.searched_file);
        self.searched = Searched::default();
    }

    fn save(&mut self) {
        self.disks.iter_mut().for_each(Disk::save);
    }

    fn quit(mut self) {
        self.stop_all();
        self.save();
    }

    fn work(&mut self) {
        if self.is_in_use {
            // an answer that is not up to date is better than none
            self.disks.iter_mut().for_each(Disk::load);
            self.answer(Asker::Page);
            self.answer(Asker::Quick);
        }
        if Instant::now() >= self.next_look {
            // the journal must not get too far ahead of us even then
            let can_wait = self.is_in_use && self.looked.elapsed() < self.pace.idle_look;
            if !(can_wait && (self.computer.is_busy)()) {
                self.disks.iter_mut().for_each(|disk| disk.look(&mut self.buffer));
                self.looked = Instant::now();
            }
            if !self.is_in_use {
                self.save();
            }
            let pause = if self.is_in_use { self.pace.look } else { self.pace.idle_look };
            self.next_look = Instant::now() + pause;
        }
        if self.is_in_use && self.disks.iter().any(Disk::has_todo) {
            self.disks.iter_mut().filter(|disk| disk.has_todo()).for_each(Disk::catch_up);
            self.outdate_answers();
        }
        if self.is_in_use && !self.outside.is_empty() && Instant::now() >= self.locate_at {
            self.locate();
        }
        if self.is_in_use && self.sizes_at.take_if(|at| Instant::now() >= *at).is_some() {
            let volumes = self.disks.iter().filter_map(Disk::volume);
            thread::scope(|scope| volumes.for_each(|(volume, _)| drop(scope.spawn(|| volume.add_up()))));
            self.outdate_answers();
            self.questions.iter_mut().flatten().for_each(|question| question.again = Instant::now());
        }
        if self.release_at.is_some_and(|release_at| Instant::now() >= release_at) {
            self.release_at = None;
            self.save();
            self.disks.iter_mut().for_each(Disk::release);
        }
        let is_due = |at: Option<Instant>| at.is_some_and(|at| Instant::now() >= at);
        if is_due(self.build_at(Kind::Drive)) {
            self.start_build(Kind::Drive);
        }
        if is_due(self.build_at(Kind::Outside)) {
            if (self.computer.is_busy)() {
                self.visit_from = Instant::now() + self.pace.locate;
            } else {
                self.start_build(Kind::Outside);
            }
        }
    }

    fn answer(&mut self, asker: Asker) {
        let is_due = |question: &mut Question| question.is_outdated && Instant::now() >= question.again;
        let Some(mut question) = self.questions[asker as usize].take_if(is_due) else { return };
        let has_news = std::mem::take(&mut self.has_news);
        self.disks.iter_mut().for_each(|disk| disk.learn(&self.projects, &self.searched, has_news));
        if is_about_content(&question.query.text) {
            let is_waiting = self.disks.iter().any(Disk::has_todo) || self.is_visiting(&question);
            if is_waiting {
                // files that are not known yet would be missing
                question.again = Instant::now() + self.pace.look / 10;
            } else {
                self.read(asker, &mut question);
                question.is_outdated = false;
            }
            let nothing =
                Found { round: question.round, reading: Some(Reading::default()), ..Found::default() };
            let found =
                question.found().or_else(|| (is_waiting && question.told.is_none()).then_some(nothing));
            if let Some(found) = found {
                (self.tell)(Answer::Found(asker, found.clone()));
                question.told = Some(Found { rows: vec![], ..found });
            }
            self.questions[asker as usize] = Some(question);
            return;
        }
        let start = Instant::now();
        // if there is none, the next question has come already
        if let Some(found) = self.look_for(asker, &question)
            && question.told.as_ref() != Some(&found)
        {
            (self.tell)(Answer::Found(asker, found.clone()));
            question.told = Some(found);
        }
        let shown = question.told.iter().flat_map(|found| &found.rows);
        let mut sizes = shown.filter(|row| row.is_dir).map(|row| row.size);
        let is_current = |disk: &Disk| disk.volume().is_none_or(|(volume, _)| volume.sums().is_some());
        if let Some(first) = sizes.next()
            && self.sizes_at.is_none()
            && !self.disks.iter().all(is_current)
        {
            let is_missing = first.is_none() || sizes.any(|size| size.is_none());
            self.sizes_at = Some(Instant::now() + if is_missing { Duration::ZERO } else { self.pace.sizes });
        }
        question.is_outdated = false;
        question.again = Instant::now() + 20 * start.elapsed();
        self.questions[asker as usize] = Some(question);
    }

    /// Whether the user has just asked to look through a place again in which this is to be found.
    fn is_visiting(&self, question: &Question) -> bool {
        let dirs = match &question.query.scope {
            Scope::Folders(dirs) => dirs,
            _ => &self.projects,
        };
        let is_in = |disk: &Disk| dirs.iter().any(|dir| disk.contains(dir));
        question.patience.is_some_and(|until| Instant::now() < until)
            && self.disks.iter().any(|disk| disk.is_outside() && disk.is_incomplete() && is_in(disk))
    }

    /// Has the files read in which something is to be found.
    fn read(&self, asker: Asker, question: &mut Question) {
        let volumes: Vec<_> = self.disks.iter().filter_map(Disk::volume).collect();
        let (round, latest) = (question.round, &self.latest[asker as usize]);
        let is_stale = || latest.load(Ordering::Relaxed) != round;
        let files = files(&volumes, &question.query, &self.projects, &is_stale);
        // it is asked again as soon as there is an index
        let Some(Files { files, wanted, main, mut reading }) = files.filter(|_| !volumes.is_empty()) else {
            return;
        };
        reading.is_partial = self.disks.iter().any(Disk::is_incomplete);
        let stop = Arc::new(AtomicBool::new(false));
        let found = BTreeMap::new();
        question.read = Some(Read { id: round, found, main, reading, _stop: Stop(stop.clone()) });
        let sender = self.sender.clone();
        thread::spawn(move || {
            let program = std::env::current_exe().unwrap_or_default();
            search(files, wanted, MOST_READ, program, stop, |news| {
                let _ = sender.send(Message::Read(asker, round, Some(news)));
            });
            let _ = sender.send(Message::Read(asker, round, None));
        });
    }

    /// `id` is the number of the question for which that was begun.
    fn hear(&mut self, asker: Asker, id: u32, news: Option<News>) {
        let Some(question) = &mut self.questions[asker as usize] else { return };
        let Some(read) = question.read.as_mut().filter(|read| read.id == id) else { return };
        match news {
            Some(news) => {
                read.found.extend(news.found);
                read.reading.done += news.done;
                read.reading.skipped += news.skipped;
            }
            None => read.reading.is_over = true,
        }
        // `begin` tells it once somebody can see it
        if self.is_in_use
            && let Some(found) = question.found()
        {
            (self.tell)(Answer::Found(asker, found));
        }
    }

    fn look_for(&self, asker: Asker, question: &Question) -> Option<Found> {
        let Question { round, query, count, .. } = question;
        if query.is_empty() {
            let row = |path: PathBuf| {
                let disk = self.disks.iter().find(|disk| disk.contains(&path))?;
                let volume = disk.volume().map(|(volume, _)| volume);
                if disk.is_on_network() {
                    let is_dir = volume?.folder_at(&path).is_some();
                    return (!disk.is_offline()).then(|| unknown(path, is_dir));
                }
                row(&path, |path| volume?.size(volume?.folder_at(path)?))
            };
            let rows: Vec<Row> = self.searched.recent(*count).into_iter().filter_map(row).collect();
            return Some(Found { round: *round, total: rows.len(), main: rows.len(), rows, reading: None });
        }
        let latest = &self.latest[asker as usize];
        let is_stale = || latest.load(Ordering::Relaxed) != *round;
        let volumes: Vec<_> = self.disks.iter().filter_map(Disk::volume).collect();
        let hits = find(&volumes, query, *count, &is_stale)?;
        let (total, main, rows) = (hits.total, hits.main, hits.rows(&volumes));
        Some(Found { round: *round, total, main, rows, reading: None })
    }

    /// When the next index of this kind is to be written.
    fn build_at(&self, kind: Kind) -> Option<Instant> {
        if self.builds[kind as usize].is_some() || self.is_cancelled {
            return None;
        }
        let disks = self.disks.iter().filter(|disk| disk.source.kind() == kind);
        let mut first = disks.filter_map(|disk| disk.build_at(&self.pace, self.asked)).min()?;
        if kind == Kind::Outside {
            first = first.max(self.visit_from);
        }
        Some(if self.is_in_use { first } else { first.max(self.rest_until) })
    }

    fn start_build(&mut self, kind: Kind) {
        let _ = fs::create_dir_all(&self.dir);
        self.disks.iter_mut().for_each(Disk::find_places);
        let is_due = |disk: &&Disk| {
            let at = disk.build_at(&self.pace, self.asked).filter(|_| disk.source.kind() == kind);
            at.is_some_and(|at| at <= Instant::now())
        };
        let mut disks: Vec<&Disk> = self.disks.iter().filter(is_due).collect();
        // the others can be searched meanwhile
        disks.sort_by_key(|disk| disk.has_index());
        let job = |disk: &Disk| Job {
            source: disk.source.clone(),
            top: disk.top.clone(),
            places: disk.places.clone(),
            file: build::new_file(&self.dir, &disk.source, now_ms()),
            // somebody who is searching wants to have all results soon
            is_quiet: disk.is_quiet() && (disk.is_outside() || !self.is_in_use),
            is_secret: disk.is_quiet() && disk.is_outside(),
        };
        let jobs: Vec<Job> = disks.into_iter().map(job).collect();
        let progress = jobs.first().filter(|job| !job.is_secret).map(|job| (job.source.label(), 0));
        let sources = jobs.iter().map(|job| job.source.clone()).collect();
        let stop = Arc::new(AtomicBool::new(false));
        build::start(jobs, kind, stop.clone(), self.sender.clone());
        self.builds[kind as usize] = Some(Build { stop, sources, progress });
    }

    fn stop(&mut self, kind: Kind) {
        if let Some(build) = &self.builds[kind as usize] {
            build.stop.store(true, Ordering::Relaxed);
        }
    }

    fn stop_all(&mut self) {
        self.stop(Kind::Drive);
        self.stop(Kind::Outside);
    }

    fn take(&mut self, source: &Source, file: PathBuf, result: io::Result<Duration>) {
        let Some(disk) = self.disks.iter_mut().find(|disk| disk.source == *source) else {
            if matches!(source, Source::Outside(place) if !self.outside.contains(place)) {
                // nobody would ever look for it again
                let _ = fs::remove_file(file);
            }
            return;
        };
        match result {
            Ok(took) => disk.take(file, took),
            Err(error) => {
                disk.trouble = Some(error_code(&error));
                // it may only have been taken away
                self.locate();
            }
        }
        // much can have changed in the meantime
        self.next_look = Instant::now();
        self.outdate_answers();
    }

    fn tell_state(&mut self) {
        const JOURNAL_NOT_ACTIVE: u32 = 1179;
        let drives = || {
            self.disks.iter().filter_map(|disk| match &disk.source {
                Source::Drive(drive) => Some((drive.letter, disk)),
                Source::Outside(_) => None,
            })
        };
        let letters = |is_one: fn(&Disk) -> bool| {
            drives().filter(|(_, disk)| is_one(disk)).map(|(letter, _)| letter).collect()
        };
        let troubles = self.disks.iter().filter_map(|disk| Some((disk.source.label(), disk.trouble?)));
        let is_outdated = |disk: &Disk| disk.has_index() && disk.is_outdated() && !disk.is_offline();
        let outside = self.disks.iter().filter_map(|disk| match &disk.source {
            Source::Drive(_) => None,
            Source::Outside(place) => Some(OutsideState {
                place: place.clone(),
                top: disk.top.clone(),
                is_offline: disk.is_offline(),
                bytes: disk.has_index().then(|| disk.bytes()),
            }),
        });
        let state = IndexState {
            ready: letters(Disk::has_index),
            building: self.builds.iter().flatten().find_map(|build| build.progress.clone()),
            is_outdated: self.disks.iter().any(is_outdated),
            without_journal: letters(|disk| disk.trouble == Some(JOURNAL_NOT_ACTIVE)),
            unread: drives().filter_map(|(letter, disk)| Some((letter, disk.unread?))).collect(),
            is_catching_up: self.disks.iter().any(Disk::has_todo),
            failed: troubles.filter(|(_, code)| *code != JOURNAL_NOT_ACTIVE).collect(),
            bytes: drives().map(|(_, disk)| disk.bytes()).sum(),
            outside: outside.collect(),
        };
        if self.told != state {
            (self.tell)(Answer::State(state.clone()));
            self.told = state;
        }
    }
}

/// Nobody looks at more files than this.
const MOST_READ: usize = 10_000;

/// What has to be read to find something in files.
pub struct Files {
    /// The best first.
    pub files: Vec<Row>,
    pub wanted: Wanted,
    /// So many of them are in main places.
    main: usize,
    /// Nothing is done yet.
    pub reading: Reading,
}

/// Which files have to be read for this.
///
/// There are too many files on a whole drive. Without a folder it is about those projects, and what programs keep in
/// them is left out.
pub fn files(
    drives: Drives,
    query: &Query,
    projects: &[PathBuf],
    is_stale: &(dyn Fn() -> bool + Sync),
) -> Option<Files> {
    const MOST: usize = 500_000;
    let plan = Plan::new(&query.text).ok()?;
    let is_in_projects = !plan.names_a_place() && query.scope == Scope::Everywhere;
    // they are read in the order of how well they fit, whatever the user wants to see first
    let mut query = Query { sort: None, skips_other: true, ..query.clone() };
    if is_in_projects {
        query.scope = Scope::Folders(projects.into());
    }
    // whoever says how large they are knows what that means
    let has_size = plan.groups.iter().flatten().any(|(_, which)| matches!(which, Which::Fact(Fact::Size(_))));
    let mut hits = find(drives, &query, MOST, is_stale)?;
    if hits.total == 0 {
        // then the user can only mean those
        query.skips_other = false;
        hits = find(drives, &query, MOST, is_stale)?;
    }
    let (all, main, files) = (hits.total, hits.main, hits.many_rows(drives, is_stale)?);
    let wanted = Wanted::new(plan.contents, if has_size { LARGEST } else { LARGE });
    let reading = Reading { all, is_in_projects, ..Reading::default() };
    Some(Files { files, wanted, main, reading })
}

/// Something that was opened before, as it is now. `size` knows that of folders.
fn row(path: &Path, size: impl Fn(&Path) -> Option<u64>) -> Option<Row> {
    let about = fs::metadata(path).ok()?;
    Some(Row {
        name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        path: path.to_path_buf(),
        is_dir: about.is_dir(),
        size: if about.is_dir() { size(path) } else { Some(about.len()) },
        time: seconds(about.last_write_time() as i64),
        marks: vec![],
        is_offline: false,
        line: None,
    })
}

/// The same without asking for it.
fn unknown(path: PathBuf, is_dir: bool) -> Row {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    Row { path, name, is_dir, size: None, time: 0, marks: vec![], is_offline: false, line: None }
}

#[cfg(test)]
mod tests;
