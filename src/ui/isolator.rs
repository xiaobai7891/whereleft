//! Changes to isolated environments, away from the window's thread and one after the other. Some take minutes, and
//! all of them write the same file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use super::worker::{Mailbox, News, Opening};
use crate::isolating::{Isolating, Trouble, Work};
use crate::isolation::{DirList, Isolation};
use crate::storage::{Paths, load_or_default};
use crate::terminal::{self, LaunchError, OpenMode, Terminal};
use crate::win::launch;

/// Between two reports. What takes less time than this is not mentioned at all.
const PAUSE: Duration = Duration::from_millis(150);

/// The first text is always the account of the environment.
#[derive(Debug, PartialEq)]
pub enum Order {
    /// With this name, for these folders.
    Create(String, Vec<PathBuf>),
    Remove(String),
    Open {
        account: String,
        dirs: Vec<PathBuf>,
        terminal: Terminal,
        mode: OpenMode,
    },
    Withdraw(String, PathBuf),
    Add(String, DirList, PathBuf),
    TakeAway(String, DirList, PathBuf),
    Rename(String, String),
    SetDrive(String, Option<char>),
}

pub struct Isolator {
    orders: Sender<Order>,
    stop: Arc<AtomicBool>,
}

impl Isolator {
    pub fn start(mailbox: Mailbox, paths: Paths) -> Self {
        let (orders, inbox) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        thread::spawn(move || run(&mailbox, &paths, inbox, &stopping));
        Self { orders, stop }
    }

    pub fn tell(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    /// What is being done right now is given up and undone.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(mailbox: &Mailbox, paths: &Paths, inbox: Receiver<Order>, stop: &AtomicBool) {
    let mut isolating = None;
    let known = load_or_default::<Isolation>(&paths.isolation()).value;
    if !known.environments.is_empty() {
        let isolating = isolating.insert(Isolating::load(paths));
        // otherwise Windows would ask for an administrator, and nobody would know why
        if launch::is_admin() {
            let _ = isolating.recover();
        }
        mailbox.send(News::Isolation(isolating.all.clone()));
    }
    for order in inbox {
        stop.store(false, Ordering::Relaxed);
        let isolating = isolating.get_or_insert_with(|| Isolating::load(paths));
        let done = isolating.recover().and_then(|()| carry_out(mailbox, isolating, order, stop));
        // first what there is now, then what became of it
        mailbox.send(News::Isolation(isolating.all.clone()));
        mailbox.send(News::Isolating(None));
        match done {
            Ok(Some(news)) => mailbox.send(news),
            Ok(None) | Err(Trouble::Cancelled) => {}
            Err(trouble) => mailbox.send(News::NotIsolated(trouble)),
        }
    }
}

fn carry_out(
    mailbox: &Mailbox,
    isolating: &mut Isolating,
    order: Order,
    stop: &AtomicBool,
) -> Result<Option<News>, Trouble> {
    let work = |work| mailbox.send(News::Isolating(Some(work)));
    let allowing = |dir: PathBuf| {
        let mut last = Instant::now();
        move |count| {
            let goes_on = !stop.load(Ordering::Relaxed);
            if goes_on && last.elapsed() > PAUSE {
                last = Instant::now();
                work(Work::Allowing(dir.clone(), count));
            }
            goes_on
        }
    };
    match order {
        Order::Create(name, dirs) => {
            work(Work::Creating);
            return isolating.create(&name).map(|account| Some(News::EnvironmentMade(account, dirs)));
        }
        Order::Remove(account) => {
            work(Work::Removing);
            isolating.remove(&account, &mut |_| true)?;
            return Ok(Some(News::EnvironmentGone(account)));
        }
        Order::Open { account, dirs, terminal, mode } => {
            let asked = dirs.clone();
            let (mut ready, mut error) = (vec![], None);
            for dir in dirs {
                match isolating.allow(&account, &dir, &mut allowing(dir.clone())) {
                    Ok(_) => ready.push(dir),
                    // the user knows
                    Err(Trouble::Cancelled) => {
                        (ready, error) = (vec![], None);
                        break;
                    }
                    Err(trouble) => error = error.or(Some(LaunchError::Isolation(dir, trouble))),
                }
            }
            let found = terminal::detect();
            let (dirs, failure) = launch::open_isolated(&terminal, mode, ready, &account, &found);
            let error = error.or(failure);
            return Ok(Some(News::Opened(Opening { asked, dirs, terminal, error })));
        }
        Order::Withdraw(account, dir) => {
            work(Work::TakingBack);
            isolating.withdraw(&account, &dir)?;
        }
        Order::Add(account, list, dir) => {
            isolating.add(&account, list, &dir, &mut allowing(dir.clone()))?;
        }
        Order::TakeAway(account, list, dir) => {
            work(Work::TakingBack);
            isolating.take_away(&account, list, &dir)?;
        }
        Order::Rename(account, name) => isolating.set(&account, |environment| environment.name = name)?,
        Order::SetDrive(account, drive) => {
            isolating.set(&account, |environment| environment.drive = drive)?
        }
    }
    Ok(None)
}
