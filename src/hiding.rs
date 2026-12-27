//! The background thread that keeps browsers of agents out of the user's sight and off the keyboard.
//!
//! It is a thread of its own because changing a window waits for its program, and because a new window must be
//! hidden before anybody has seen it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use crate::browsers::{CLASS, is_from_agent};
use crate::capture::ProcId;
use crate::win::process::is_running;
use crate::win::veil::{self, Event, Events, Taskbar};
use crate::win::{Com, time, window};

/// How long the end of the program waits for browsers that take their time to respond.
const PATIENCE: Duration = Duration::from_secs(3);
/// The taskbar gets its buttons a little later than the windows appear.
const TIDY_MS: u32 = 400;
const TIDY_TIMES: u32 = 4;

pub enum Order {
    /// All windows of a browser, now and later.
    Hide(ProcId),
    /// All of them come back, and this one to the front.
    Show(ProcId, isize),
    /// From now on, whatever browsers agents start.
    Auto(bool),
    /// Everything comes back.
    Finish(Sender<()>),
}

pub struct Hiding {
    thread: u32,
    orders: Sender<Order>,
}

impl Hiding {
    /// What an earlier run has left hidden stays that way. `tell` is called when that is different for any window.
    pub fn start(tell: impl Fn() + Send + 'static) -> Self {
        let (orders, inbox) = channel();
        let (sender, ready) = channel();
        thread::spawn(move || {
            let _com = Com::start();
            let _ = sender.send(veil::thread_to_wake());
            run(inbox, tell);
        });
        Self { thread: ready.recv().unwrap_or_default(), orders }
    }

    pub fn tell(&self, order: Order) {
        if self.orders.send(order).is_ok() {
            veil::wake(self.thread);
        }
    }

    pub fn finish(&self) {
        let (sender, done) = channel();
        self.tell(Order::Finish(sender));
        let _ = done.recv_timeout(PATIENCE);
    }
}

fn run(inbox: Receiver<Order>, tell: impl Fn()) {
    let keeper = Rc::new(RefCell::new(Keeper::new(Windows { taskbar: Taskbar::connect() })));
    keeper.borrow_mut().adopt();
    let own = veil::thread_to_wake();
    let mut events: Option<Events> = None;
    let mut tidy_left = 0;
    loop {
        for order in inbox.try_iter() {
            match order {
                Order::Hide(proc) => veil::undisturbed(|| keeper.borrow_mut().hide(proc)),
                Order::Show(proc, id) => veil::undisturbed(|| keeper.borrow_mut().show(proc, id)),
                Order::Auto(on) => keeper.borrow_mut().set_auto(on),
                Order::Finish(done) => {
                    drop(events);
                    keeper.borrow_mut().show_all();
                    veil::wait(PATIENCE);
                    let _ = done.send(());
                    return;
                }
            }
        }
        if std::mem::take(&mut keeper.borrow_mut().has_changed) {
            tell();
            tidy_left = TIDY_TIMES;
        }
        let has_work = keeper.borrow().has_work();
        if has_work != events.is_some() {
            events = has_work.then(|| {
                let keeper = keeper.clone();
                Events::listen(move |event| {
                    let mut keeper = keeper.borrow_mut();
                    keeper.on(event);
                    if keeper.has_changed {
                        veil::wake(own);
                    }
                })
            });
        }
        if let Some(events) = &mut events {
            let browsers = keeper.borrow().hidden_browsers();
            events.follow(&browsers);
        }
        if veil::sleep((tidy_left > 0).then_some(TIDY_MS)) {
            tidy_left -= 1;
            veil::undisturbed(|| keeper.borrow_mut().tidy());
        }
    }
}

/// The windows on the desktop, as far as they matter here.
trait Desk {
    /// The process of a browser's window. `None` for those of all other programs.
    fn browser_of(&self, id: isize) -> Option<ProcId>;
    fn is_from_agent(&self, proc: ProcId) -> bool;
    fn is_running(&self, proc: ProcId) -> bool;
    /// In the unit of `ProcId::created`.
    fn now(&self) -> u64;
    /// Those of browsers that are visible or covered.
    fn windows(&self) -> Vec<(isize, ProcId)>;
    fn in_front(&self) -> isize;
    fn is_visible(&self, id: isize) -> bool;
    fn is_on_screen(&self, id: isize) -> bool;
    fn is_covered(&self, id: isize) -> bool;
    fn cover(&self, id: isize);
    fn lift(&self, id: isize);
    fn open_quietly(&self, id: isize);
    /// In the taskbar.
    fn set_button(&self, id: isize, wanted: bool);
    /// Takes the keyboard from one window. The other one gets it, if that is still possible.
    fn give_back(&self, from: isize, to: isize);
    /// To the desktop and to the front.
    fn bring(&self, id: isize);
}

struct Keeper<D> {
    desk: D,
    /// Browsers that agents have started since then are hidden without being told to.
    since: Option<u64>,
    /// The browsers that have been decided about, and whether they are hidden.
    hidden: HashMap<ProcId, bool>,
    covered: HashSet<isize>,
    /// Windows of hidden browsers that a script has put outside of the screen. They are left alone.
    outside: HashSet<isize>,
    /// The last window with the keyboard that is not hidden.
    user: isize,
    has_changed: bool,
}

impl<D: Desk> Keeper<D> {
    fn new(desk: D) -> Self {
        let user = desk.in_front();
        Self {
            desk,
            since: None,
            hidden: HashMap::new(),
            covered: HashSet::new(),
            outside: HashSet::new(),
            user,
            has_changed: false,
        }
    }

    fn adopt(&mut self) {
        for (id, proc) in self.desk.windows() {
            if self.desk.is_covered(id) {
                self.hidden.insert(proc, true);
                self.covered.insert(id);
                self.has_changed = true;
            } else {
                // there may have been no time for that at the end
                self.desk.lift(id);
            }
        }
    }

    fn set_auto(&mut self, on: bool) {
        if !on {
            self.since = None;
        } else if self.since.is_none() {
            // the user knows those that are running already
            self.since = Some(self.desk.now());
            self.user = self.desk.in_front();
        }
    }

    fn has_work(&self) -> bool {
        self.since.is_some() || self.hidden.values().any(|hidden| *hidden)
    }

    /// The numbers of their processes.
    fn hidden_browsers(&self) -> HashSet<u32> {
        self.hidden.iter().filter(|(_, hidden)| **hidden).map(|(proc, _)| proc.pid).collect()
    }

    /// The browser of this window, if it is one that is hidden.
    fn hidden_browser_of(&mut self, id: isize) -> Option<ProcId> {
        let proc = self.desk.browser_of(id)?;
        let is_hidden = match (self.hidden.get(&proc), self.since) {
            (Some(hidden), _) => *hidden,
            (None, None) => false,
            (None, Some(since)) => {
                let is_wanted = proc.created >= since && self.desk.is_from_agent(proc);
                *self.hidden.entry(proc).or_insert(is_wanted)
            }
        };
        is_hidden.then_some(proc)
    }

    fn on(&mut self, event: Event) {
        match event {
            Event::Appeared(id) => {
                if let Some(proc) = self.hidden_browser_of(id) {
                    self.appeared(id, proc);
                }
            }
            Event::InFront(id) => {
                if let Some(proc) = self.hidden_browser_of(id) {
                    // the news that it is there may still be on its way
                    self.appeared(id, proc);
                }
                if self.desk.is_covered(id) {
                    self.desk.give_back(id, self.user);
                    // the taskbar shows a button for it again
                    self.has_changed = true;
                } else {
                    self.user = id;
                }
            }
            Event::Moved(id) => {
                // Chrome goes back to the styles from before it was full screen, and may have been hidden since then
                if self.desk.is_covered(id) {
                    self.desk.cover(id);
                }
            }
            Event::Gone(id) => {
                self.outside.remove(&id);
                self.has_changed |= self.covered.remove(&id);
            }
        }
    }

    fn appeared(&mut self, id: isize, proc: ProcId) {
        if self.desk.is_visible(id) && !self.desk.is_on_screen(id) {
            self.lift(id);
            self.outside.insert(id);
            return;
        }
        // when a script has moved one of them to the desktop, the user is meant to see this browser
        let is_wanted = |other: &isize| {
            self.desk.browser_of(*other) == Some(proc)
                && self.desk.is_visible(*other)
                && self.desk.is_on_screen(*other)
        };
        if !self.outside.iter().any(is_wanted) {
            self.cover(id);
        }
    }

    fn cover(&mut self, id: isize) {
        self.desk.cover(id);
        if self.desk.is_covered(id) {
            self.has_changed |= self.covered.insert(id);
        }
    }

    fn lift(&mut self, id: isize) {
        if self.desk.is_covered(id) {
            self.desk.lift(id);
            self.has_changed = true;
        }
        self.covered.remove(&id);
    }

    fn hide(&mut self, proc: ProcId) {
        self.hidden.insert(proc, true);
        self.user = self.desk.in_front();
        self.has_changed = true;
        for id in self.windows_of(proc) {
            self.outside.remove(&id);
            self.cover(id);
            // nothing is drawn while it is minimized
            self.desk.open_quietly(id);
        }
    }

    fn show(&mut self, proc: ProcId, front: isize) {
        self.uncover(proc);
        // it may have been closed since the user saw it
        if self.desk.browser_of(front) == Some(proc) {
            self.desk.bring(front);
        }
    }

    fn uncover(&mut self, proc: ProcId) {
        self.hidden.insert(proc, false);
        self.has_changed = true;
        for id in self.windows_of(proc) {
            self.outside.remove(&id);
            self.desk.set_button(id, true);
            self.lift(id);
        }
    }

    fn show_all(&mut self) {
        let hidden = self.hidden.iter().filter(|(_, hidden)| **hidden);
        for proc in hidden.map(|(proc, _)| *proc).collect::<Vec<_>>() {
            self.uncover(proc);
        }
    }

    fn windows_of(&self, proc: ProcId) -> Vec<isize> {
        let own = self.desk.windows().into_iter().filter(|(_, other)| *other == proc);
        own.map(|(id, _)| id).collect()
    }

    /// Hidden windows need no button in the taskbar, and browsers that have ended no attention.
    fn tidy(&mut self) {
        // whoever gets the number of a window that is gone must not be taken for it
        self.covered.retain(|id| self.desk.is_covered(*id));
        self.outside.retain(|id| self.desk.browser_of(*id).is_some());
        for id in &self.covered {
            self.desk.set_button(*id, false);
        }
        let front = self.desk.in_front();
        if self.covered.contains(&front) {
            // the first time was in vain
            self.desk.give_back(front, self.user);
        }
        self.hidden.retain(|proc, _| self.desk.is_running(*proc));
    }
}

struct Windows {
    taskbar: Taskbar,
}

impl Desk for Windows {
    fn browser_of(&self, id: isize) -> Option<ProcId> {
        let is_browser = window::class_of(id).starts_with(CLASS) && !window::is_inside_another(id);
        is_browser.then(|| window::process_of(id)).flatten()
    }

    fn is_from_agent(&self, proc: ProcId) -> bool {
        is_from_agent(proc)
    }

    fn is_running(&self, proc: ProcId) -> bool {
        is_running(proc)
    }

    fn now(&self) -> u64 {
        ((time::now_ms() + time::EPOCH_MS) * 10_000) as u64
    }

    fn windows(&self) -> Vec<(isize, ProcId)> {
        let ids = window::all().into_iter().filter(|id| window::is_visible(*id) || veil::is_covered(*id));
        ids.filter_map(|id| Some((id, self.browser_of(id)?))).collect()
    }

    fn in_front(&self) -> isize {
        window::in_front()
    }

    fn is_visible(&self, id: isize) -> bool {
        window::is_visible(id)
    }

    fn is_on_screen(&self, id: isize) -> bool {
        window::is_on_screen(id)
    }

    fn is_covered(&self, id: isize) -> bool {
        veil::is_covered(id)
    }

    fn cover(&self, id: isize) {
        veil::cover(id);
    }

    fn lift(&self, id: isize) {
        veil::lift(id);
    }

    fn open_quietly(&self, id: isize) {
        window::open_quietly(id);
    }

    fn set_button(&self, id: isize, wanted: bool) {
        // lists that fold out and the like never have one
        if window::has_button(id) {
            self.taskbar.set_button(id, wanted);
        }
    }

    fn give_back(&self, from: isize, to: isize) {
        let can_have_it = |id: &isize| {
            window::is_visible(*id)
                && !window::is_minimized(*id)
                && !veil::is_covered(*id)
                && window::is_on_screen(*id)
                && window::can_be_placed(*id)
        };
        let others = || window::open_windows().into_iter().map(|(id, _)| id).find(can_have_it);
        if let Some(to) = Some(to).filter(can_have_it).or_else(others) {
            veil::give_keyboard(from, to);
        }
    }

    fn bring(&self, id: isize) {
        window::move_onto_screen(id);
        window::bring_forward(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Fake {
        browser: Option<u32>,
        visible: bool,
        on_screen: bool,
        covered: bool,
        /// Its program has undone that.
        slipped: bool,
        button: bool,
    }

    #[derive(Default)]
    struct FakeDesk {
        windows: RefCell<HashMap<isize, Fake>>,
        front: RefCell<isize>,
        ended: RefCell<Vec<u32>>,
    }

    impl FakeDesk {
        fn change(&self, id: isize, f: impl FnOnce(&mut Fake)) {
            f(self.windows.borrow_mut().get_mut(&id).unwrap());
        }

        fn get(&self, id: isize) -> Fake {
            self.windows.borrow()[&id]
        }
    }

    impl Desk for FakeDesk {
        fn browser_of(&self, id: isize) -> Option<ProcId> {
            Some(browser(self.windows.borrow().get(&id)?.browser?))
        }
        fn is_from_agent(&self, proc: ProcId) -> bool {
            proc.pid < 9
        }
        fn now(&self) -> u64 {
            7
        }
        fn is_running(&self, proc: ProcId) -> bool {
            !self.ended.borrow().contains(&proc.pid)
        }
        fn windows(&self) -> Vec<(isize, ProcId)> {
            let windows = self.windows.borrow();
            let seen = windows.iter().filter(|(_, window)| window.visible || window.covered);
            seen.filter_map(|(id, window)| Some((*id, browser(window.browser?)))).collect()
        }
        fn in_front(&self) -> isize {
            *self.front.borrow()
        }
        fn is_visible(&self, id: isize) -> bool {
            self.get(id).visible
        }
        fn is_on_screen(&self, id: isize) -> bool {
            self.get(id).on_screen
        }
        fn is_covered(&self, id: isize) -> bool {
            self.windows.borrow().get(&id).is_some_and(|window| window.covered)
        }
        fn cover(&self, id: isize) {
            self.change(id, |window| (window.covered, window.slipped) = (true, false));
        }
        fn lift(&self, id: isize) {
            self.change(id, |window| window.covered = false);
        }
        fn open_quietly(&self, _: isize) {}
        fn set_button(&self, id: isize, wanted: bool) {
            self.change(id, |window| window.button = wanted);
        }
        fn give_back(&self, _: isize, to: isize) {
            *self.front.borrow_mut() = to;
        }
        fn bring(&self, id: isize) {
            self.change(id, |window| window.on_screen = true);
            *self.front.borrow_mut() = id;
        }
    }

    fn browser(pid: u32) -> ProcId {
        ProcId { pid, created: pid.into() }
    }

    /// The user works in window 1. Browser 7 has window 70, and browser 8 has window 80.
    fn keeper() -> Keeper<FakeDesk> {
        let desk = FakeDesk::default();
        *desk.front.borrow_mut() = 1;
        let mut keeper = Keeper::new(desk);
        for (id, browser) in [(1, None), (70, Some(7)), (80, Some(8))] {
            add(&mut keeper, id, browser, true);
        }
        keeper
    }

    fn add(keeper: &mut Keeper<FakeDesk>, id: isize, browser: Option<u32>, on_screen: bool) {
        let window =
            Fake { browser, visible: false, on_screen, covered: false, slipped: false, button: false };
        keeper.desk.windows.borrow_mut().insert(id, window);
        keeper.on(Event::Appeared(id));
        keeper.desk.change(id, |window| (window.visible, window.button) = (true, true));
        keeper.on(Event::Appeared(id));
    }

    fn goes_to_front(keeper: &mut Keeper<FakeDesk>, id: isize) -> isize {
        *keeper.desk.front.borrow_mut() = id;
        keeper.on(Event::InFront(id));
        *keeper.desk.front.borrow()
    }

    #[test]
    fn a_hidden_browser_stays_hidden_with_everything_it_opens() {
        let mut keeper = keeper();
        assert!(!keeper.has_work());
        keeper.hide(browser(7));
        assert!(keeper.has_work() && keeper.has_changed);
        add(&mut keeper, 71, Some(7), true);
        add(&mut keeper, 81, Some(8), true);
        keeper.tidy();
        for (id, expected) in [(1, false), (70, true), (71, true), (80, false), (81, false)] {
            let window = keeper.desk.get(id);
            assert_eq!((window.covered, window.button), (expected, !expected), "{id}");
        }

        keeper.show(browser(7), 71);
        add(&mut keeper, 72, Some(7), true);
        for id in [70, 71, 72] {
            let window = keeper.desk.get(id);
            assert!(!window.covered && window.button, "{id}");
        }
        assert_eq!(keeper.desk.in_front(), 71);
        assert!(!keeper.has_work());
        // that one is not there any more
        for gone in [79, 80] {
            keeper.show(browser(7), gone);
            assert_eq!(keeper.desk.in_front(), 71);
        }
    }

    #[test]
    fn a_hidden_window_whose_program_makes_it_visible_is_hidden_again() {
        let mut keeper = keeper();
        assert!(keeper.hidden_browsers().is_empty());
        keeper.hide(browser(7));
        assert_eq!(keeper.hidden_browsers(), HashSet::from([7]));
        // Chrome does that when it is no longer full screen
        keeper.desk.change(70, |window| window.slipped = true);
        for id in [1, 70, 80] {
            keeper.on(Event::Moved(id));
        }
        assert!(!keeper.desk.get(70).slipped);
        assert!([1, 80].iter().all(|id| !keeper.desk.get(*id).covered));
        keeper.show(browser(7), 70);
        keeper.on(Event::Moved(70));
        assert!(!keeper.desk.get(70).covered && keeper.hidden_browsers().is_empty());
    }

    #[test]
    fn browsers_of_agents_are_hidden_from_the_start_if_that_is_wanted() {
        let mut keeper = keeper();
        // 6 has been started before, 8 by an agent, and 9 by the user
        keeper.set_auto(true);
        for (id, pid) in [(60, 6), (81, 8), (90, 9)] {
            add(&mut keeper, id, Some(pid), true);
        }
        let covered = |keeper: &Keeper<FakeDesk>| [60, 81, 90].map(|id| keeper.desk.get(id).covered);
        assert_eq!(covered(&keeper), [false, true, false]);
        // the user wants to see this one, whatever it opens
        keeper.show(browser(8), 81);
        add(&mut keeper, 82, Some(8), true);
        assert!(!keeper.desk.get(82).covered);
        // turning it off does not bring anything back
        keeper.hide(browser(8));
        keeper.set_auto(false);
        assert!(keeper.has_work() && keeper.desk.get(82).covered);
        keeper.show_all();
        assert!(!keeper.has_work());
    }

    #[test]
    fn the_keyboard_goes_back_to_where_the_user_was() {
        let mut keeper = keeper();
        keeper.hide(browser(7));
        assert_eq!(goes_to_front(&mut keeper, 70), 1);
        // the user has gone to another window, a browser even
        assert_eq!(goes_to_front(&mut keeper, 80), 80);
        assert_eq!(goes_to_front(&mut keeper, 70), 80);
        // so new that nobody has told us about it yet
        let window = Fake { visible: true, ..keeper.desk.get(70) };
        keeper.desk.windows.borrow_mut().insert(71, Fake { covered: false, ..window });
        assert_eq!(goes_to_front(&mut keeper, 71), 80);
        assert!(keeper.desk.get(71).covered);
    }

    #[test]
    fn windows_outside_of_the_screen_belong_to_the_script() {
        let mut keeper = keeper();
        keeper.hide(browser(7));
        add(&mut keeper, 71, Some(7), false);
        assert!(!keeper.desk.get(71).covered);
        // others can still come to the desktop
        add(&mut keeper, 72, Some(7), true);
        assert!(keeper.desk.get(72).covered);
        // the script shows it to the user
        keeper.desk.change(71, |window| window.on_screen = true);
        add(&mut keeper, 73, Some(7), true);
        assert!(!keeper.desk.get(73).covered);
        keeper.desk.change(71, |window| window.on_screen = false);
        add(&mut keeper, 74, Some(7), true);
        assert!(keeper.desk.get(74).covered);
        // the user has the last word
        keeper.desk.change(71, |window| window.on_screen = true);
        keeper.hide(browser(7));
        assert!(keeper.desk.get(71).covered && keeper.outside.is_empty());
    }

    #[test]
    fn what_an_earlier_run_has_hidden_is_known() {
        let mut keeper = keeper();
        keeper.desk.change(80, |window| window.covered = true);
        keeper.adopt();
        assert!(keeper.has_work() && keeper.has_changed);
        add(&mut keeper, 81, Some(8), true);
        assert!(keeper.desk.get(81).covered && !keeper.desk.get(70).covered);
        keeper.show_all();
        assert!([80, 81].iter().all(|id| !keeper.desk.get(*id).covered));
        assert!(!keeper.has_work());
    }

    #[test]
    fn browsers_that_have_ended_are_forgotten() {
        let mut keeper = keeper();
        keeper.hide(browser(7));
        keeper.has_changed = false;
        keeper.desk.windows.borrow_mut().remove(&70);
        keeper.on(Event::Gone(1));
        assert!(!keeper.has_changed);
        keeper.on(Event::Gone(70));
        assert!(keeper.has_changed);
        keeper.desk.ended.borrow_mut().push(7);
        keeper.tidy();
        assert!(!keeper.has_work());
    }

    #[test]
    fn the_number_of_a_window_can_go_to_another_one() {
        let mut keeper = keeper();
        keeper.hide(browser(7));
        add(&mut keeper, 71, Some(7), false);
        // everything has ended without a word, and the user opens something else
        keeper.desk.ended.borrow_mut().push(7);
        keeper.desk.windows.borrow_mut().remove(&70);
        keeper.desk.windows.borrow_mut().remove(&71);
        keeper.tidy();
        assert!(keeper.covered.is_empty() && keeper.outside.is_empty());
        add(&mut keeper, 70, None, true);
        assert_eq!(goes_to_front(&mut keeper, 70), 70);
        keeper.tidy();
        assert!(keeper.desk.get(70).button);
    }
}
