//! Terminals that open while the user is working here move into the overview right away.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

use super::{App, Page, WM_ARRIVED, WM_FOCUSED, work_in};
use crate::overview::{WINDOWS_TERMINAL, has_opened_here};
use crate::win::arrivals::{Arrivals, Messages};
use crate::win::{embed, presence, window};

/// So long a terminal counts as new.
const NEW: Duration = Duration::from_secs(3);
/// So long it may take until there is a tab in it.
const START: Duration = Duration::from_secs(10);

pub(super) struct Newcomer {
    id: isize,
    since: Instant,
    /// Its first tab is there. One that opens later belongs to our own window as far as Windows is concerned, and
    /// nobody could tell any more which terminal it is in.
    is_ready: bool,
    /// It was opened by a workspace, or together with everything else after a restart, and has its place there.
    is_placed: bool,
}

impl Newcomer {
    fn is_new(&self) -> bool {
        self.since.elapsed() < if self.is_ready { NEW } else { START }
    }
}

/// It opened in front of us and has the keyboard, which it is to keep.
pub(super) fn welcome(hwnd: HWND, id: isize) {
    presence::pretend_input();
    work_in(hwnd, id);
    if !embed::guests().contains(&id) {
        // it has more rights than we have
        window::bring_forward(id);
    }
}

impl App {
    pub(super) fn follow_arrivals(&mut self) {
        let is_visible = self.is_visible();
        // other programs open tabs in those in here even while nobody can see them
        let has_use = is_visible || !embed::guests().is_empty();
        let wanted = has_use && self.config.embed_terminals && !self.demo;
        if wanted != self.arrivals.is_some() {
            let messages = Messages { shown: WM_ARRIVED, focused: WM_FOCUSED };
            self.arrivals = wanted.then(|| Arrivals::tell(self.hwnd, messages));
            self.newcomers.clear();
        }
        if !is_visible {
            self.newcomers.clear();
        }
    }

    fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    pub(super) fn has_arrived(&mut self, id: isize) {
        let is_known = self.newcomers.iter().any(|newcomer| newcomer.id == id);
        if self.arrivals.is_some() && self.is_visible() && !is_known {
            let is_placed = self.is_opening();
            self.newcomers.push(Newcomer { id, since: Instant::now(), is_ready: false, is_placed });
            self.look_for_terminals();
        }
    }

    /// The terminal to work in next, if one has just opened here.
    pub(super) fn newcomer(&mut self) -> Option<isize> {
        self.newcomers.retain(Newcomer::is_new);
        let mut next = vec![];
        for newcomer in self.newcomers.iter_mut().filter(|newcomer| !newcomer.is_ready) {
            let tile = self.overview.tiles().iter().find(|tile| tile.id == newcomer.id);
            newcomer.is_ready = tile.is_some_and(|tile| tile.embeddable && tile.has_tabs);
            next.extend((newcomer.is_ready && !newcomer.is_placed).then_some(newcomer.id));
        }
        if self.newcomers.iter().any(|newcomer| !newcomer.is_ready) {
            self.look_for_terminals();
        }
        if next.is_empty() || !self.can_go_to_overview() {
            return None;
        }
        let in_sight = window::in_sight();
        // nobody may have told us yet about the latest ones
        let is_new = |id: &isize| {
            let is_known = self.overview.tiles().iter().any(|tile| tile.id == *id);
            self.newcomers.iter().any(|newcomer| newcomer.id == *id)
                || !is_known && window::class_of(*id).starts_with(WINDOWS_TERMINAL)
        };
        let new: Vec<isize> = in_sight.iter().copied().filter(is_new).collect();
        next.into_iter().rev().find(|id| has_opened_here(*id, &new, self.hwnd.0 as isize, &in_sight))
    }

    /// It must not move in yet.
    pub(super) fn is_starting(&self, id: isize) -> bool {
        self.newcomers.iter().any(|newcomer| newcomer.id == id && !newcomer.is_ready)
    }

    /// Several things at once, each with its own place.
    fn is_opening(&self) -> bool {
        self.opening.is_some() || self.restore.is_running()
    }

    /// Without taking the user away from anything that is not finished.
    fn can_go_to_overview(&self) -> bool {
        matches!(self.page, Page::Launch | Page::Recent | Page::Find | Page::Overview)
            && !self.is_opening()
            && unsafe { IsWindowEnabled(self.hwnd) }.as_bool()
    }
}
