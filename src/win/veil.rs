//! Windows of other programs that stay where they are and go on drawing, but cannot be seen or clicked.
//!
//! They are fully transparent. A window outside of the screen would do as well, if programs did not move it back
//! as soon as it is maximized or fills the screen.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

use super::presence;

const VEIL: isize = (WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0) as isize;
/// Stays with the window, so that a later run of this program can go on from there: which of the styles it had
/// before, `KNOWN`, and `COVERED` as long as it is meant to be.
const STATE: PCWSTR = w!("whereleft.veil");
const COVERED: isize = 1;
const KNOWN: isize = 2;

/// The windows that are being changed. That waits for the program of the window, which can take half a second
/// when it has just been started, so each of them has a thread of its own.
static BUSY: Mutex<Vec<isize>> = Mutex::new(Vec::new());
static SETTLED: Condvar = Condvar::new();

/// The states of windows only change while this is held. Never during calls that wait for another program.
fn busy() -> MutexGuard<'static, Vec<isize>> {
    BUSY.lock().unwrap_or_else(PoisonError::into_inner)
}

fn state_of(hwnd: HWND) -> isize {
    unsafe { GetPropW(hwnd, STATE) }.0 as isize
}

pub fn is_covered(id: isize) -> bool {
    state_of(HWND(id as _)) & COVERED != 0
}

pub fn cover(id: isize) {
    change(id, true);
}

/// Does nothing to a window that has never been covered.
pub fn lift(id: isize) {
    change(id, false);
}

fn change(id: isize, wanted: bool) {
    let hwnd = HWND(id as _);
    let mut busy = busy();
    let state = state_of(hwnd);
    if state == 0 && !wanted {
        return;
    }
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    let before = if state == 0 { style } else { state } & VEIL;
    let new = before | KNOWN | if wanted { COVERED } else { 0 };
    if state != new {
        // Windows would go on fading it in, even if it is transparent by then
        set_animated(hwnd, !wanted);
        if unsafe { SetPropW(hwnd, STATE, Some(HANDLE(new as _))) }.is_err() {
            return;
        }
    } else if wanted && style & VEIL == VEIL {
        return;
    }
    // whoever is at it already notices the new state
    if !busy.contains(&id) {
        busy.push(id);
        thread::spawn(move || settle(id));
    }
}

/// Goes on until the window is what it is meant to be.
fn settle(id: isize) {
    let hwnd = HWND(id as _);
    loop {
        let state = state_of(hwnd);
        if !apply(hwnd, state) {
            lift(id);
        }
        let mut busy = busy();
        if state_of(hwnd) == state {
            if state & COVERED == 0 {
                unsafe {
                    let _ = RemovePropW(hwnd, STATE);
                }
            }
            busy.retain(|other| *other != id);
            SETTLED.notify_all();
            return;
        }
    }
}

/// Returns whether that was possible.
fn apply(hwnd: HWND, state: isize) -> bool {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if state & COVERED != 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | VEIL);
            return SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA).is_ok();
        }
        if state != 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !VEIL);
        }
        if state & VEIL != 0 {
            // only without the styles in between does Windows forget how transparent it was
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !VEIL | state & VEIL);
        }
        true
    }
}

/// Until all windows are what they are meant to be, or this has taken too long.
pub fn wait(at_most: Duration) {
    let _ = SETTLED.wait_timeout_while(busy(), at_most, |busy| !busy.is_empty());
}

/// When it is opened and closed. Does not wait for its program.
fn set_animated(hwnd: HWND, on: bool) {
    let off = BOOL::from(!on);
    unsafe {
        let size = size_of::<BOOL>() as u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, (&raw const off).cast(), size);
    }
}

/// Hands the keyboard over from one window of another program to the next.
pub fn give_keyboard(from: isize, to: isize) {
    let (from, to) = (HWND(from as _), HWND(to as _));
    unsafe {
        if GetForegroundWindow() != from || SetForegroundWindow(to).as_bool() && GetForegroundWindow() == to {
            return;
        }
        // Windows only listens to a program in the background if the latest input was its own
        presence::pretend_input();
        let _ = SetForegroundWindow(to);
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
    /// It has another place or size.
    Moved(isize),
    Gone(isize),
}

type Listener = Box<dyn FnMut(Event)>;

thread_local! {
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
}

/// Tells about the windows of all programs for as long as it is kept, while its thread handles messages.
pub struct Events {
    all: [HWINEVENTHOOK; 2],
    /// By process.
    moves: HashMap<u32, HWINEVENTHOOK>,
}

impl Events {
    pub fn listen(listener: impl FnMut(Event) + 'static) -> Self {
        LISTENER.set(Some(Box::new(listener)));
        let all = [
            hook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, 0),
            hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0),
        ];
        Self { all, moves: HashMap::new() }
    }

    /// Moves are only reported for these processes. There are too many of them, the mouse is one of the things that move.
    pub fn follow(&mut self, processes: &HashSet<u32>) {
        self.moves.retain(|process, hook| {
            let stays = processes.contains(process);
            if !stays {
                unhook(*hook);
            }
            stays
        });
        for process in processes {
            let hook = || hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, *process);
            self.moves.entry(*process).or_insert_with(hook);
        }
    }
}

fn hook(first: u32, last: u32, process: u32) -> HWINEVENTHOOK {
    unsafe { SetWinEventHook(first, last, None, Some(on_event), process, 0, WINEVENT_OUTOFCONTEXT) }
}

fn unhook(hook: HWINEVENTHOOK) {
    unsafe {
        let _ = UnhookWinEvent(hook);
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        self.all.iter().chain(self.moves.values()).for_each(|hook| unhook(*hook));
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
        EVENT_OBJECT_LOCATIONCHANGE => Event::Moved(id),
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
    use std::time::Instant;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

    fn window(style: WINDOW_EX_STYLE) -> HWND {
        unsafe {
            // never shown
            CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, 0, 0, 50, 50, None, None, None, None)
                .unwrap()
        }
    }

    /// Other threads can only change a window while its own one handles messages.
    fn pump(until: impl Fn() -> bool) {
        let mut message = MSG::default();
        let end = Instant::now() + Duration::from_secs(5);
        while !until() {
            assert!(Instant::now() < end);
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    // a request to paint only goes away when it is handled
                    DispatchMessageW(&message);
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_window_is_the_same_as_before_once_it_is_lifted() {
        for style in [WS_EX_TOOLWINDOW, WS_EX_TOOLWINDOW | WS_EX_LAYERED] {
            let hwnd = window(style);
            let id = hwnd.0 as isize;
            let now = || unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            let is_settled = || !busy().contains(&id);
            let is_transparent = || {
                let mut alpha = 255;
                unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), None) }.is_ok()
                    && alpha == 0
            };
            let before = now();
            lift(id);
            assert!(is_settled() && !is_covered(id));

            cover(id);
            // that counts at once, even if its program has no time yet
            assert!(is_covered(id) && now() == before);
            pump(is_settled);
            assert!(is_covered(id) && now() == before | VEIL && is_transparent());
            cover(id);
            assert!(is_settled());
            // its program has changed its mind
            unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, before) };
            cover(id);
            pump(is_settled);
            assert!(now() == before | VEIL && is_transparent());

            lift(id);
            assert!(!is_covered(id));
            pump(is_settled);
            assert!(now() == before && state_of(hwnd) == 0);

            // the last word counts, however fast it follows
            for wanted in [true, false, true, false, false, true, false] {
                change(id, wanted);
            }
            pump(is_settled);
            assert!(now() == before && state_of(hwnd) == 0);
            for wanted in [true, false, true] {
                change(id, wanted);
            }
            pump(is_settled);
            assert!(now() == before | VEIL && is_transparent() && is_covered(id));

            unsafe { DestroyWindow(hwnd).unwrap() };
            assert!(!is_covered(id));
            cover(id);
            assert!(!is_covered(id) && is_settled());
        }
    }

    #[test]
    fn a_window_that_was_left_transparent_can_still_be_lifted() {
        let hwnd = window(WS_EX_TOOLWINDOW);
        let id = hwnd.0 as isize;
        let before = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        // the earlier run ended when this was decided but not done
        unsafe {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, before | VEIL);
            SetPropW(hwnd, STATE, Some(HANDLE(KNOWN as _))).unwrap();
        }
        assert!(!is_covered(id));
        lift(id);
        pump(|| !busy().contains(&id));
        assert_eq!((unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) }, state_of(hwnd)), (before, 0));
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn waiting_ends_even_if_a_program_does_not_respond() {
        let hwnd = window(WS_EX_TOOLWINDOW);
        let id = hwnd.0 as isize;
        cover(id);
        // this thread is the one that would have to
        let begin = Instant::now();
        wait(Duration::from_millis(100));
        assert!(begin.elapsed() >= Duration::from_millis(90) && begin.elapsed() < Duration::from_secs(4));
        pump(|| !busy().contains(&id));
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn moves_are_only_reported_for_the_programs_that_matter() {
        let seen = Rc::new(RefCell::new(vec![]));
        let list = seen.clone();
        let mut events = Events::listen(move |event| list.borrow_mut().push(event));
        let hwnd = window(WS_EX_TOOLWINDOW);
        let expected = Event::Moved(hwnd.0 as isize);
        let has_moved = |x| {
            seen.borrow_mut().clear();
            unsafe { SetWindowPos(hwnd, None, x, 0, 60, 60, SWP_NOACTIVATE | SWP_NOZORDER).unwrap() };
            // comes after it, however long that takes
            let last = window(WS_EX_TOOLWINDOW);
            pump(|| seen.borrow().contains(&Event::Appeared(last.0 as isize)));
            seen.borrow().contains(&expected)
        };
        let own = HashSet::from([std::process::id()]);
        assert!(!has_moved(10));
        for _ in 0..2 {
            events.follow(&own);
            assert!(has_moved(20) && has_moved(30));
            events.follow(&HashSet::new());
            assert!(!has_moved(40));
        }
        events.follow(&own);
        drop(events);
        unsafe { DestroyWindow(hwnd).unwrap() };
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
