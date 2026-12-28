//! What the small search window needs from the program, and the keys that open it.

use std::path::PathBuf;
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{App, HOTKEY_TIMER, Page, act_in, show, switch_to, with};
use crate::storage;
use crate::text::{self, Text, t};
use crate::ui::draw::{Canvas, Fonts};
use crate::ui::files::FileAction;
use crate::ui::layout::{Frame, Rect};
use crate::ui::list::ListKey;
use crate::ui::page::{Command, Effect, Mouse};
use crate::ui::quick;
use crate::ui::system::scale_of;
use crate::win::{hotkey, menuentry, presence};

/// The keys were pressed.
pub(super) fn toggle_quick(hwnd: HWND) {
    if quick::is_open() {
        return close_quick(true);
    }
    if presence::is_fullscreen() {
        // from now on the program that fills the screen gets them
        with(App::give_up_hotkey);
        unsafe {
            SetTimer(Some(hwnd), HOTKEY_TIMER, 2_000, None);
        }
        return;
    }
    let Some(screen) = quick::screen_in_use() else { return };
    let Some((height, theme, hint)) = with(|app| {
        app.quick.start_over(&screen);
        (app.quick.height(&app.index), app.theme, t(app.lang, Text::FindHint))
    }) else {
        return;
    };
    let opened = quick::open(screen, height, theme, hint);
    with(|app| {
        if let Err(error) = opened {
            storage::log(&app.paths, &format!("the search window failed: {error}"));
        }
        app.follow_use();
        let question = app.quick.question();
        app.tell_finder(question);
    });
    fit_quick();
}

/// After something has changed that is shown in it.
pub(super) fn fit_quick() {
    if let Some(height) = with(|app| app.quick.height(&app.index)) {
        quick::fit(height);
    }
}

/// `goes_back`: to the program that was used before.
pub(in crate::ui) fn close_quick(goes_back: bool) {
    quick::close(goes_back);
    with(|app| {
        app.follow_use();
        if !unsafe { IsWindowVisible(app.hwnd) }.as_bool() {
            app.give_back();
        }
    });
}

pub(in crate::ui) fn paint_quick(hwnd: HWND, canvas: Option<Canvas>) -> Option<Canvas> {
    with(|app| {
        let canvas = canvas.or_else(|| Canvas::new(&app.fonts, hwnd, scale_of(hwnd)).ok())?;
        let (width, height) = canvas.size();
        let f = Frame { body: Rect::new(0.0, 0.0, width, height), ..Frame::default() };
        let painted = canvas.paint(app.theme.bg, |c| {
            app.on_page_in(Page::Quick, &f, |page, f, cx| page.draw(c, f, cx));
            c.outline(f.body, 0.0, app.theme.edge);
        });
        app.look_up_icons();
        painted.ok().map(|()| canvas)
    })
    .flatten()
}

pub(in crate::ui) fn on_quick_typed(hwnd: HWND, text: String) {
    act_in(hwnd, |app| app.quick.set_query(text));
    // in the demo the answer is there already
    fit_quick();
}

pub(in crate::ui) fn on_quick_mouse(hwnd: HWND, event: Mouse) {
    act_in(hwnd, |app| app.on_page(Page::Quick, |page, f, cx| page.mouse(event, f, cx)));
}

pub(in crate::ui) fn on_quick_key(hwnd: HWND, key: ListKey) {
    act_in(hwnd, |app| app.on_page(Page::Quick, |page, f, cx| page.key(key, f, cx)));
}

pub(in crate::ui) fn on_quick_action(hwnd: HWND, action: FileAction) {
    act_in(hwnd, |app| app.on_page(Page::Quick, |page, f, cx| page.act(action, f, cx)));
}

pub(in crate::ui) fn show_quick_in_page(hwnd: HWND) {
    act_in(hwnd, |app| Effect::Run(Command::SearchFor(app.quick.query().into())));
}

/// On the page, wherever and whatever was looked for there before.
pub(super) fn search_for(hwnd: HWND, text: String) {
    with(|app| {
        let question = app.find.start_over(text, &app.projects);
        app.tell_finder(question);
    });
    switch_to(Page::Find);
    show(hwnd);
    close_quick(false);
}

/// The same for everything in this folder.
pub(super) fn search_in(hwnd: HWND, folder: PathBuf) {
    with(|app| {
        let question = app.find.search_in(folder, &app.projects);
        app.tell_finder(question);
    });
    switch_to(Page::Find);
    show(hwnd);
}

impl App {
    /// The entry is there if the settings want it, and leads to where the program is now.
    pub(super) fn follow_menu_entry(&mut self) {
        let settings = &self.config.search;
        let wanted = (settings.on && settings.in_explorer).then(|| t(self.lang, Text::SearchHere));
        if self.demo || wanted == self.menu_entry {
            return;
        }
        match menuentry::set(wanted) {
            Ok(()) => self.menu_entry = wanted,
            Err(error) => {
                storage::log(&self.paths, &format!("the entry in File Explorer failed: {error}"));
                self.complain(error.to_string());
            }
        }
    }

    /// As the settings want it.
    pub(super) fn follow_hotkey(&mut self) {
        let settings = &self.config.search;
        let wanted = (settings.on && settings.hotkey_on).then_some(settings.hotkey);
        if wanted == self.hotkey {
            return;
        }
        self.give_up_hotkey();
        let Some(hotkey) = wanted else { return };
        let was_taken = std::mem::take(&mut self.is_hotkey_taken);
        match hotkey::register(self.hwnd, hotkey) {
            Ok(()) => self.hotkey = wanted,
            Err(error) => {
                self.is_hotkey_taken = true;
                if !was_taken {
                    storage::log(&self.paths, &format!("the keys for searching failed: {error}"));
                    self.find.message = Some(text::hotkey_taken(self.lang, hotkey));
                }
            }
        }
    }

    pub(super) fn give_up_hotkey(&mut self) {
        if self.hotkey.take().is_some() {
            hotkey::unregister(self.hwnd);
        }
    }

    /// What is only needed for drawing. Nobody is looking now.
    pub(super) fn give_back(&mut self) {
        self.file_icons.clear();
        // the old ones hold on to some 9 MB for rendering
        if let Ok(fonts) = Fonts::new() {
            self.fonts = Rc::new(fonts);
        }
    }
}
