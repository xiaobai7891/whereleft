//! Tells our window as soon as a window of Windows Terminal is shown anywhere, and notes where tabs are opened.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, OBJID_WINDOW, PostMessageW,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

use super::embed;
use super::window::{class_of, is_inside_another};
use crate::overview::{TAB_CLASS, WINDOWS_TERMINAL};

thread_local! {
    /// Who wants to know, and the message that says so.
    static LISTENER: Cell<(HWND, u32)> = const { Cell::new((HWND(std::ptr::null_mut()), 0)) };
}

/// Goes on for as long as this is kept. There can be one on each thread.
pub struct Arrivals(HWINEVENTHOOK);

impl Arrivals {
    /// The message comes with the window, which may also be one that was only hidden before.
    pub fn tell(window: HWND, message: u32) -> Self {
        LISTENER.set((window, message));
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let (first, last) = (EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW);
        Self(unsafe { SetWinEventHook(first, last, None, Some(on_event), 0, 0, flags) })
    }
}

impl Drop for Arrivals {
    fn drop(&mut self) {
        unsafe {
            let _ = UnhookWinEvent(self.0);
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
    if object != OBJID_WINDOW.0 || child != 0 || event == EVENT_OBJECT_DESTROY {
        return;
    }
    let id = hwnd.0 as isize;
    let class = class_of(id);
    if event == EVENT_OBJECT_CREATE && class == TAB_CLASS {
        embed::tab_opened(id);
    }
    if event == EVENT_OBJECT_SHOW && class.starts_with(WINDOWS_TERMINAL) && !is_inside_another(id) {
        let (window, message) = LISTENER.get();
        unsafe {
            let _ = PostMessageW(Some(window), message, WPARAM(id as usize), LPARAM(0));
        }
    }
}
