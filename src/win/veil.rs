//! Windows of other programs that stay where they are and go on drawing, but cannot be seen or clicked.
//!
//! They are fully transparent. A window outside of the screen would do as well, if programs did not move it back
//! as soon as it is maximized or fills the screen.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const VEIL: isize = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
/// Stays with the window, so that a later run of this program knows it again: which of the styles it had before,
/// and `MARK`.
const BEFORE: PCWSTR = w!("whereleft.veil");
const MARK: isize = 1;

/// Waits for the program the window belongs to. Returns whether it is covered now.
pub fn cover(id: isize) -> bool {
    let hwnd = HWND(id as _);
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let is_known = is_covered(id);
        if is_known && style & VEIL == VEIL {
            return true;
        }
        if IsHungAppWindow(hwnd).as_bool() {
            return false;
        }
        if !is_known && SetPropW(hwnd, BEFORE, Some(HANDLE((style & VEIL | MARK) as _))).is_err() {
            return false;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | VEIL);
        let is_covered = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA).is_ok();
        if !is_covered {
            lift(id);
        }
        is_covered
    }
}

/// Does nothing to a window that is not covered.
pub fn lift(id: isize) {
    let hwnd = HWND(id as _);
    unsafe {
        if !is_covered(id) || IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        let before = RemovePropW(hwnd, BEFORE).map_or(0, |before| before.0 as isize) & VEIL;
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & !VEIL;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        if before != 0 {
            // only without the style in between does Windows forget how transparent it was
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | before);
        }
    }
}

pub fn is_covered(id: isize) -> bool {
    !unsafe { GetPropW(HWND(id as _), BEFORE) }.is_invalid()
}

/// Hands the keyboard over from one window of another program to the next.
pub fn give_keyboard(from: isize, to: isize) {
    unsafe {
        if GetForegroundWindow() != HWND(from as _) {
            return;
        }
        // Windows only listens to the one who has it
        let (own, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(HWND(from as _), None));
        let is_attached = AttachThreadInput(own, theirs, true).as_bool();
        let _ = SetForegroundWindow(HWND(to as _));
        if is_attached {
            let _ = AttachThreadInput(own, theirs, false);
        }
    }
}

/// The buttons in the taskbar. The calling thread needs COM.
pub struct Taskbar(Option<ITaskbarList>);

impl Taskbar {
    pub fn connect() -> Self {
        let list = unsafe { CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) };
        Self(list.ok().filter(|list| unsafe { list.HrInit() }.is_ok()))
    }

    pub fn set_button(&self, id: isize, wanted: bool) {
        let Some(list) = &self.0 else { return };
        unsafe {
            let _ = if wanted { list.AddTab(HWND(id as _)) } else { list.DeleteTab(HWND(id as _)) };
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// A window has been created, or is shown now.
    Appeared(isize),
    /// It has got the keyboard.
    InFront(isize),
    Gone(isize),
}

type Listener = Box<dyn FnMut(Event)>;

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// Tells about the windows of all programs for as long as it is kept, while its thread handles messages.
pub struct Events([HWINEVENTHOOK; 2]);

impl Events {
    pub fn listen(listener: impl FnMut(Event) + 'static) -> Self {
        LISTENER.set(Some(Box::new(listener)));
        let hook = |first, last| unsafe {
            SetWinEventHook(first, last, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT)
        };
        Self([
            hook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW),
            hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        ])
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        for hook in self.0 {
            unsafe {
                let _ = UnhookWinEvent(hook);
            }
        }
        EVENTS.take();
        // it may be the listener who does this
        let _ = LISTENER.try_with(|listener| listener.try_borrow_mut().map(|mut listener| listener.take()));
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
    if object != OBJID_WINDOW.0 || child != 0 || hwnd.is_invalid() {
        return;
    }
    let id = hwnd.0 as isize;
    let event = match event {
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => Event::Appeared(id),
        EVENT_SYSTEM_FOREGROUND => Event::InFront(id),
        EVENT_OBJECT_DESTROY => Event::Gone(id),
        _ => return,
    };
    EVENTS.with_borrow_mut(|events| events.push_back(event));
    hand_out();
}

/// More of them can come in while one is being handled. They have to wait for their turn.
fn hand_out() {
    if LISTENING.replace(true) {
        return;
    }
    while let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
        LISTENER.with_borrow_mut(|listener| {
            if let Some(listener) = listener {
                listener(event);
            }
        });
    }
    LISTENING.set(false);
}

/// Whatever happens meanwhile is reported afterwards.
pub fn undisturbed(f: impl FnOnce()) {
    let before = LISTENING.replace(true);
    f();
    LISTENING.set(before);
    hand_out();
}

/// The number of the current thread, which can be woken up from now on.
pub fn thread_to_wake() -> u32 {
    let mut message = MSG::default();
    unsafe {
        // only now there is a queue for its messages
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    }
}

pub fn wake(thread: u32) {
    unsafe {
        let _ = PostThreadMessageW(thread, WM_APP, WPARAM(0), LPARAM(0));
    }
}

/// Handles events until somebody wakes this thread. Returns whether that took too long.
pub fn sleep(at_most_ms: Option<u32>) -> bool {
    let mut message = MSG::default();
    unsafe {
        let timer = at_most_ms.map(|ms| SetTimer(None, 0, ms, None));
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if message.hwnd.is_invalid() && matches!(message.message, WM_APP | WM_TIMER) {
                break;
            }
            DispatchMessageW(&message);
        }
        if let Some(timer) = timer {
            let _ = KillTimer(None, timer);
        }
    }
    message.message == WM_TIMER
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

    fn window(style: WINDOW_EX_STYLE) -> HWND {
        unsafe {
            // never shown
            CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, 0, 0, 50, 50, None, None, None, None)
                .unwrap()
        }
    }

    #[test]
    fn a_window_is_the_same_as_before_once_it_is_lifted() {
        for style in [WS_EX_TOOLWINDOW, WS_EX_TOOLWINDOW | WS_EX_LAYERED] {
            let hwnd = window(style);
            let id = hwnd.0 as isize;
            let now = || unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            let before = now();
            assert!(!is_covered(id));
            lift(id);
            assert_eq!(now(), before);
            // twice makes no difference
            assert!(cover(id) && cover(id) && is_covered(id));
            assert_eq!(now(), before | VEIL);
            let mut alpha = 255;
            unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), None).unwrap() };
            assert_eq!(alpha, 0);
            // its program has changed its mind
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, before) };
            assert!(cover(id));
            lift(id);
            assert_eq!((now(), is_covered(id)), (before, false));
            unsafe { DestroyWindow(hwnd).unwrap() };
            assert!(!cover(id));
        }
    }

    #[test]
    fn new_windows_are_reported_one_after_the_other() {
        let seen = Rc::new(RefCell::new(vec![]));
        let (list, inner) = (seen.clone(), Cell::new(None));
        let events = Events::listen(move |event| {
            if inner.get().is_none() {
                // one that appears in the meantime must not be handled in between
                inner.set(Some(window(WS_EX_TOOLWINDOW)));
            }
            list.borrow_mut().push(event);
        });
        let first = window(WS_EX_TOOLWINDOW);
        let expected = Event::Appeared(first.0 as isize);
        let mut message = MSG::default();
        for _ in 0..200 {
            unsafe { while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {} }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(seen.borrow().contains(&expected));
        assert!(seen.borrow().len() > 1);
        drop(events);
        let count = seen.borrow().len();
        window(WS_EX_TOOLWINDOW);
        unsafe { while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {} }
        assert_eq!(seen.borrow().len(), count);
    }
}
