//! What the pages and the thread that knows all files have to say to each other.

use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, Page};
use crate::finder::{Asker, Finder, Found, Order, Rules};
use crate::text::{Text, t};
use crate::ui::demo;
use crate::ui::page::Effect;
use crate::ui::quick;
use crate::ui::worker::{self, News};
use crate::win::shell;

impl App {
    pub(super) fn start_finder(&mut self) {
        let mailbox = self.mailbox.clone();
        let tell = move |answer| mailbox.send(News::Finding(answer));
        self.finder = Some(Finder::start(self.paths.index(), self.paths.searched(), tell));
        self.tell_search_settings();
    }

    pub(super) fn tell_search_settings(&mut self) {
        let settings = &self.config.search;
        if !settings.on {
            self.find.results.clear();
        }
        let (other, skipped) = (settings.other(), settings.skipped.clone());
        self.tell_finder(Order::Settings(
            settings.on,
            Rules { other, main: shell::shortcut_dirs(), skipped },
            settings.outside.clone(),
        ));
        // it may just have been turned on, right on this page
        if self.is_finding && self.config.search.on && self.find.results.is_waiting() {
            let question = self.find.question(&self.projects, false);
            self.tell_finder(question);
        }
    }

    pub(super) fn tell_finder(&mut self, order: Order) {
        match (&self.finder, order) {
            (Some(finder), order) => finder.tell(order),
            (None, Order::Ask(asker, round, query, count)) if self.demo => {
                let mut found = demo::found(self.lang, round, &query);
                found.rows.truncate(count);
                self.found(asker, found);
            }
            (None, _) => {}
        }
    }

    pub(super) fn found(&mut self, asker: Asker, found: Found) {
        let (page, pressed) = match asker {
            Asker::Page => (Page::Find, self.find.load(found)),
            Asker::Quick => (Page::Quick, self.quick.load(found)),
        };
        self.waiting = pressed.map(|key| (page, key)).or(self.waiting);
    }

    /// The index is only kept ready while somebody can see what comes out of it.
    pub(super) fn follow_use(&mut self) {
        let is_visible = unsafe { IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() };
        let is_finding = is_visible && self.page == Page::Find;
        let uses_finder = is_finding || quick::window().is_some();
        if std::mem::replace(&mut self.uses_finder, uses_finder) != uses_finder {
            self.tell_finder(Order::InUse(uses_finder));
        }
        if !std::mem::replace(&mut self.is_finding, is_finding) && is_finding {
            // much can have changed in the meantime
            if let Some(question) = self.find.ask_again(&self.projects) {
                self.tell_finder(question);
            }
        }
    }

    /// Asks for what was missing when the page was drawn.
    pub(super) fn look_up_more(&mut self) {
        if self.page == Page::Find {
            let f = self.frame();
            if let Some(order) = self.find.wants_more(&f) {
                self.tell_finder(order);
            }
        }
        self.look_up_icons();
    }

    pub(super) fn look_up_icons(&mut self) {
        if let Some(wanted) = self.file_icons.wanted() {
            const ICON: f32 = 16.0;
            worker::load_file_icons(self.mailbox.clone(), wanted, (ICON * self.scale).round() as u32);
        }
    }

    /// What the user has typed has led to something.
    pub(super) fn remember_search(&mut self) {
        let text = match self.page {
            _ if self.is_in_quick => self.quick.query(),
            Page::Find => self.find.query(),
            _ => return,
        };
        if self.searches.remember(text) {
            self.save_searches();
        }
    }

    /// What is in the search box on this page.
    pub(super) fn query(&self) -> &str {
        match self.page {
            Page::Find => self.find.query(),
            _ => self.recent.query(),
        }
    }

    pub(super) fn set_query(&mut self, query: String) -> Effect {
        if self.page == Page::Find {
            return self.find.set_query(query, &self.projects);
        }
        self.recent.set_query(query, &self.config);
        Effect::Redraw
    }

    /// What is in the search box as long as nothing is typed.
    pub(super) fn search_hint(&self) -> &'static str {
        t(self.lang, if self.page == Page::Find { Text::FindHint } else { Text::Search })
    }
}
