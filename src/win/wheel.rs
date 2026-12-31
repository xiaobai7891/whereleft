//! Who the mouse wheel belongs to while terminals live in our window: the selected terminal while the pointer is
//! on it, otherwise the page.
//!
//! Windows gives it to whatever is under the pointer, which is another program there. Only a hook comes before
//! that. It has a thread of its own, because the mouse stands still for as long as it takes to answer, and is
//! only there while our window is in front.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{embed, veil};

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Under {
    Page,
    /// A terminal in it.
    Guest(isize),
    Other,
}

struct Turns {
    /// Our window.
    page: isize,
    /// There is more of the page than can be seen.
    is_long: bool,
    /// The terminal the user works in.
    selected: Option<isize>,
    /// Something else on the page was clicked since, so that the page can be moved wherever the pointer is.
    is_let_go: bool,
    /// When and where the wheel has last moved the page. Terminals come by under the pointer meanwhile.
    moved: Option<(u32, POINT)>,
}

static TURNS: Mutex<Turns> =
    Mutex::new(Turns { page: 0, is_long: false, selected: None, is_let_go: false, moved: None });

fn turns() -> MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Turns {
    fn clicked(&mut self, on: Under) {
        self.moved = None;
        match on {
            Under::Page => self.is_let_go = true,
            Under::Guest(id) => self.work_in(id),
            // like a menu of the terminal
            Under::Other => {}
        }
    }

    fn work_in(&mut self, id: isize) {
        (self.selected, self.is_let_go) = (Some(id), false);
    }

    /// Returns whether the page has to be told, because it would not hear of it otherwise.
    fn turned(&mut self, over: Under, time: u32, at: POINT) -> bool {
        /// Longer than there is between two turns of a finger.
        const PAUSE: u32 = 400;
        let goes_on = self.moved.is_some_and(|(last, place)| place == at && time.wrapping_sub(last) < PAUSE);
        let moves_page = match over {
            Under::Page => true,
            Under::Guest(id) if self.selected == Some(id) => self.is_long && (goes_on || self.is_let_go),
            Under::Guest(_) => true,
            Under::Other => false,
        };
        self.moved = moves_page.then_some((time, at));
        moves_page && over != Under::Page
    }
}

/// The user wants to work in this terminal.
pub fn work_in(id: isize) {
    turns().work_in(id);
}

/// The user goes to another page.
pub fn leave() {
    turns().is_let_go = false;
}

/// The click that brought our window to the front came before the hook.
pub fn clicked_at_pointer() {
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) }.is_ok() {
        let page = turns().page;
        let under = under(point, page);
        turns().clicked(under);
    }
}

pub fn set_page(window: HWND, is_long: bool, selected: Option<isize>) {
    let mut turns = turns();
    (turns.page, turns.is_long, turns.selected) = (window.0 as isize, is_long, selected);
}

/// `page` is our window.
fn under(point: POINT, page: isize) -> Under {
    unsafe {
        let hwnd = WindowFromPoint(point);
        if GetAncestor(hwnd, GA_ROOT).0 as isize != page {
            return Under::Other;
        }
        embed::guest_around(hwnd).map_or(Under::Page, Under::Guest)
    }
}

/// The wheel is looked at for as long as this is kept.
pub struct Wheel(u32);

impl Wheel {
    pub fn watch() -> Self {
        let (sender, ready) = channel();
        thread::spawn(move || run(sender));
        Self(ready.recv().unwrap_or_default())
    }
}

impl Drop for Wheel {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

fn run(ready: Sender<u32>) {
    let _ = ready.send(veil::thread_to_wake());
    unsafe {
        // others may keep the processor busy
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let instance = GetModuleHandleW(None).ok().map(Into::into);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), instance, 0);
        // without a hook as well, or the message to end could reach whoever gets the number of this thread next
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
        if let Ok(hook) = hook {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
}

extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    const DONE: LRESULT = LRESULT(1);
    if code == HC_ACTION as i32 {
        let event = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
        match w.0 as u32 {
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let page = turns().page;
                let under = under(event.pt, page);
                turns().clicked(under);
            }
            WM_MOUSEWHEEL => {
                let page = turns().page;
                let under = under(event.pt, page);
                if turns().turned(under, event.time, event.pt) {
                    let turned = WPARAM(event.mouseData as usize & 0xffff_0000);
                    let place = LPARAM((event.pt.y << 16 | event.pt.x & 0xffff) as isize);
                    let told = unsafe { PostMessageW(Some(HWND(page as _)), WM_MOUSEWHEEL, turned, place) };
                    if told.is_ok() {
                        return DONE;
                    }
                }
            }
            _ => {}
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: POINT = POINT { x: 5, y: 5 };

    fn long_page() -> Turns {
        Turns { page: 1, is_long: true, selected: None, is_let_go: false, moved: None }
    }

    #[test]
    fn only_the_selected_terminal_gets_the_wheel() {
        let mut turns = long_page();
        let mut time = 0;
        let mut turn = |turns: &mut Turns, over| {
            time += 1_000;
            turns.turned(over, time, HERE)
        };
        assert!(turn(&mut turns, Under::Guest(7)) && turn(&mut turns, Under::Guest(8)));
        turns.clicked(Under::Guest(7));
        assert!(!turn(&mut turns, Under::Guest(7)) && turn(&mut turns, Under::Guest(8)));
        // one of its menus
        turns.clicked(Under::Other);
        assert!(!turn(&mut turns, Under::Guest(7)) && !turn(&mut turns, Under::Other));
        turns.clicked(Under::Page);
        assert!(turn(&mut turns, Under::Guest(7)));
        // the page gets that anyway
        assert!(!turn(&mut turns, Under::Page));
        // one that was selected in another way, like with the keys
        turns.work_in(8);
        assert!(turn(&mut turns, Under::Guest(7)) && !turn(&mut turns, Under::Guest(8)));
    }

    #[test]
    fn it_is_the_same_when_the_page_cannot_move() {
        let mut turns = Turns { is_long: false, selected: Some(7), ..long_page() };
        assert!(turns.turned(Under::Guest(8), 1_000, HERE));
        assert!(!turns.turned(Under::Guest(7), 1_100, HERE));
        // there is nothing the page could do with it
        turns.clicked(Under::Page);
        assert!(!turns.turned(Under::Page, 1_200, HERE));
        assert!(!turns.turned(Under::Guest(7), 1_300, HERE));
    }

    #[test]
    fn a_click_ends_what_the_wheel_was_doing() {
        let mut turns = long_page();
        assert!(turns.turned(Under::Guest(7), 1_000, HERE));
        turns.clicked(Under::Guest(7));
        assert!(!turns.turned(Under::Guest(7), 1_200, HERE));
    }

    #[test]
    fn a_terminal_that_comes_by_under_the_pointer_does_not_stop_the_page() {
        let mut turns = long_page();
        turns.clicked(Under::Guest(7));
        assert!(!turns.turned(Under::Page, 1_000, HERE));
        assert!(turns.turned(Under::Guest(7), 1_200, HERE) && turns.turned(Under::Guest(7), 1_500, HERE));
        // after a pause it is meant
        assert!(!turns.turned(Under::Guest(7), 2_000, HERE) && !turns.turned(Under::Guest(7), 2_100, HERE));
        // and so it is when the pointer has moved there
        assert!(!turns.turned(Under::Page, 3_000, HERE));
        assert!(!turns.turned(Under::Guest(7), 3_100, POINT { x: 90, y: 5 }));
        // the clock starts again after 49 days
        assert!(!turns.turned(Under::Page, u32::MAX, HERE));
        assert!(turns.turned(Under::Guest(7), 100, HERE));
    }
}
