//! Changes to isolated environments, away from the window's thread and one after the other. Some take minutes, and
//! all of them write the same file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use super::worker::{Mailbox, News};
use crate::history::path_key;
use crate::isolating::{Isolating, Trouble, Work};
use crate::isolation::{DirList, Environment, Isolation, Variable};
use crate::storage::{Paths, load_or_default};
use crate::terminal::Accounts;
use crate::win::{Com, launch};

/// Between two reports. What takes less time than this is not mentioned at all.
const PAUSE: Duration = Duration::from_millis(150);

/// The first text is always the account of the environment.
#[derive(Debug, PartialEq)]
pub enum Order {
    /// With this name, for these folders.
    Create(String, Vec<PathBuf>),
    Remove(String),
    /// What the environments have made in this folder belongs to the user from now on.
    TakeOver(PathBuf),
    Withdraw(String, PathBuf),
    Add(String, DirList, PathBuf),
    TakeAway(String, DirList, PathBuf),
    Set(String, Setting),
}

/// What is in no access list, and so changed at once.
#[derive(Clone, Debug, PartialEq)]
pub enum Setting {
    Name(String),
    Drive(Option<char>),
    ShowsWindows(bool),
    Locale(Option<String>),
    TimeZone(Option<String>),
    /// Takes the place of one with the same name.
    Variable(Variable),
    NoVariable(String),
}

impl Setting {
    fn apply(self, environment: &mut Environment) {
        let is_same = |one: &str, other: &Variable| other.name.eq_ignore_ascii_case(one);
        match self {
            Self::Name(name) => environment.name = name,
            Self::Drive(drive) => environment.drive = drive,
            Self::ShowsWindows(shows) => environment.shows_windows = shows,
            Self::Locale(locale) => environment.locale = locale,
            Self::TimeZone(zone) => environment.time_zone = zone,
            Self::Variable(new) => {
                match environment.variables.iter_mut().find(|other| is_same(&new.name, other)) {
                    Some(old) => *old = new,
                    None => environment.variables.push(new),
                }
            }
            Self::NoVariable(name) => environment.variables.retain(|other| !is_same(&name, other)),
        }
    }
}

enum Message {
    Order(Order),
    /// Opens the folder to the environment, and says so when that is done.
    Admit(String, PathBuf, Sender<Result<(), Trouble>>),
}

#[derive(Clone)]
pub struct Isolator {
    messages: Sender<Message>,
    stop: Arc<AtomicBool>,
}

impl Isolator {
    pub fn start(mailbox: Mailbox, paths: Paths) -> Self {
        let (messages, inbox) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        thread::spawn(move || run(&mailbox, &paths, inbox, &stopping));
        Self { messages, stop }
    }

    pub fn tell(&self, order: Order) {
        let _ = self.messages.send(Message::Order(order));
    }

    /// Opens these folders to the environments that were `chosen` for them, by `history::path_key`. That can take
    /// a while. Returns their accounts, and why some of the folders have to stay closed.
    pub fn admit(
        &self,
        dirs: &[PathBuf],
        chosen: &HashMap<String, String>,
    ) -> (Accounts, Vec<(PathBuf, Trouble)>) {
        let (mut accounts, mut refused) = (Accounts::new(), vec![]);
        let isolated = || dirs.iter().filter_map(|dir| Some((dir, chosen.get(&path_key(dir))?)));
        for (dir, account) in isolated() {
            let (sender, done) = channel();
            let _ = self.messages.send(Message::Admit(account.clone(), dir.clone(), sender));
            match done.recv().unwrap_or(Err(Trouble::Unknown)) {
                Ok(()) => {
                    accounts.insert(dir.clone(), account.clone());
                }
                Err(Trouble::Cancelled) => {
                    // the user means all of them
                    let all = isolated().map(|(dir, _)| (dir.clone(), Trouble::Cancelled));
                    return (Accounts::new(), all.collect());
                }
                Err(trouble) => refused.push((dir.clone(), trouble)),
            }
        }
        (accounts, refused)
    }

    /// What is being done right now is given up and undone.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(mailbox: &Mailbox, paths: &Paths, inbox: Receiver<Message>, stop: &AtomicBool) {
    let _com = Com::start();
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
    for message in inbox {
        stop.store(false, Ordering::Relaxed);
        let isolating = isolating.get_or_insert_with(|| Isolating::load(paths));
        let recovered = isolating.recover();
        let mut answer = None;
        let done = match message {
            Message::Order(order) => recovered.and_then(|()| carry_out(mailbox, isolating, order, stop)),
            Message::Admit(account, dir, sender) => {
                let mut progress = progress(mailbox, &dir, stop);
                let admitted = recovered.and_then(|()| isolating.allow(&account, &dir, &mut progress));
                answer = Some((sender, admitted.map(|_| ())));
                Ok(None)
            }
        };
        // first what there is now, then what became of it
        mailbox.send(News::Isolation(isolating.all.clone()));
        mailbox.send(News::Isolating(None));
        if let Some((sender, admitted)) = answer {
            let _ = sender.send(admitted);
        }
        match done {
            Ok(Some(news)) => mailbox.send(news),
            Ok(None) | Err(Trouble::Cancelled) => {}
            Err(trouble) => mailbox.send(News::NotIsolated(trouble)),
        }
    }
}

fn progress<'a>(mailbox: &'a Mailbox, dir: &'a Path, stop: &'a AtomicBool) -> impl FnMut(u64) -> bool + 'a {
    let mut last = Instant::now();
    move |count| {
        let goes_on = !stop.load(Ordering::Relaxed);
        if goes_on && last.elapsed() > PAUSE {
            last = Instant::now();
            mailbox.send(News::Isolating(Some(Work::Allowing(dir.into(), count))));
        }
        goes_on
    }
}

fn carry_out(
    mailbox: &Mailbox,
    isolating: &mut Isolating,
    order: Order,
    stop: &AtomicBool,
) -> Result<Option<News>, Trouble> {
    let work = |work| mailbox.send(News::Isolating(Some(work)));
    match order {
        Order::Create(name, dirs) => {
            work(Work::Creating);
            let account = isolating.create(&name)?;
            for dir in isolating.new_tools(&account) {
                // those that are missing can be added on the page
                let added = isolating.add(&account, DirList::Tools, &dir, &mut progress(mailbox, &dir, stop));
                if added == Err(Trouble::Cancelled) {
                    break;
                }
            }
            return Ok(Some(News::EnvironmentMade(account, dirs)));
        }
        Order::Remove(account) => {
            work(Work::Removing);
            isolating.remove(&account, &mut |_| true)?;
            return Ok(Some(News::EnvironmentGone(account)));
        }
        Order::TakeOver(dir) => {
            isolating.take_over(&dir)?;
            return Ok(Some(News::TakenOver));
        }
        Order::Withdraw(account, dir) => {
            work(Work::TakingBack);
            isolating.withdraw(&account, &dir)?;
        }
        Order::Add(account, list, dir) => {
            isolating.add(&account, list, &dir, &mut progress(mailbox, &dir, stop))?;
        }
        Order::TakeAway(account, list, dir) => {
            work(Work::TakingBack);
            isolating.take_away(&account, list, &dir)?;
        }
        Order::Set(account, setting) => isolating.set(&account, |environment| setting.apply(environment))?,
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variable_is_there_only_once() {
        let mut environment = Environment::default();
        let mut names = |setting: Setting| {
            setting.apply(&mut environment);
            let variables = environment.variables.iter();
            variables.map(|variable| format!("{}={}", variable.name, variable.value)).collect::<Vec<_>>()
        };
        let variable =
            |name: &str, value: &str| Setting::Variable(Variable { name: name.into(), value: value.into() });
        assert_eq!(names(variable("ONE", "1")), ["ONE=1"]);
        assert_eq!(names(variable("TWO", "2")), ["ONE=1", "TWO=2"]);
        assert_eq!(names(variable("one", "3")), ["one=3", "TWO=2"]);
        assert_eq!(names(Setting::NoVariable("One".into())), ["TWO=2"]);
    }
}
