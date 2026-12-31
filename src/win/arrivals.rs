//! Tells our window as soon as a window of Windows Terminal is shown anywhere or one in here gets the keyboard, and
//! notes where tabs are opened.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_FOCUS, EVENT_OBJECT_SHOW, OBJID_WINDOW,
    PostMessageW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use super::embed;
use super::window::{class_of, is_inside_another};
use crate::overview::{TAB_CLASS, WINDOWS_TERMINAL};

thread_local! {
    /// Who wants to know, and the messages that say so.
    static LISTENER: Cell<(HWND, Messages)> =
        const { Cell::new((HWND(std::ptr::null_mut()), Messages { shown: 0, focused: 0 })) };
}

#[derive(Clone, Copy)]
pub struct Messages {
    /// Comes with the window, which may also be one that was only hidden before.
    pub shown: u32,
    /// The keyboard went to a terminal in here.
    pub focused: u32,
}

/// Goes on for as long as this is kept. There can be one on each thread.
pub struct Arrivals([HWINEVENTHOOK; 2]);

impl Arrivals {
    pub fn tell(window: HWND, messages: Messages) -> Self {
        LISTENER.set((window, messages));
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let events = [(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW), (EVENT_OBJECT_FOCUS, EVENT_OBJECT_FOCUS)];
        Self(
            events.map(|(first, last)| unsafe {
                SetWinEventHook(first, last, None, Some(on_event), 0, 0, flags)
            }),
        )
    }
}

impl Drop for Arrivals {
    fn drop(&mut self) {
        for hook in self.0 {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
    }
}

extern "system" fn on_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    let (window, messages) = LISTENER.get();
    if event == EVENT_OBJECT_FOCUS {
        if embed::guest_around(hwnd).is_some() {
            unsafe {
                let _ = PostMessageW(Some(window), messages.focused, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    if object != OBJID_WINDOW.0 || child != 0 || event == EVENT_OBJECT_DESTROY {
        return;
    }
    let id = hwnd.0 as isize;
    let class = class_of(id);
    if event == EVENT_OBJECT_CREATE && class == TAB_CLASS {
        embed::tab_opened(id);
    }
    if event == EVENT_OBJECT_SHOW && class.starts_with(WINDOWS_TERMINAL) && !is_inside_another(id) {
        unsafe {
            let _ = PostMessageW(Some(window), messages.shown, WPARAM(id as usize), LPARAM(0));
        }
    }
}
