//! Windows of terminals living inside ours.
//!
//! When our window goes away, Windows destroys those inside it as well, while the programs in them keep running
//! out of reach. So they are put back on the desktop on every way out that leaves us the time to do it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CombineRgn, CreateRectRgn, DeleteObject, EqualRgn, GetStockObject, GetWindowRgn, HBRUSH,
    HRGN, RGN_AND, RGN_ERROR, RGN_OR, SetWindowRgn,
};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const CLASS: PCWSTR = w!("whereleft.dock");

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    /// Being changed right now; messages can come in while that goes on.
    Arriving,
    Inside,
    /// On its way back to the desktop, which takes as long as its program needs to respond.
    Leaving,
}

#[derive(Clone, Copy)]
struct Guest {
    /// An `HWND`, which is not `Send`.
    id: isize,
    dock: isize,
    stage: Stage,
    /// What it was like on the desktop.
    style: isize,
    placement: WINDOWPLACEMENT,
    outer: RECT,
    topmost: bool,
    /// Where it was put within the dock, and where it ended up.
    area: RECT,
    settled: RECT,
}

/// Not part of the application's state, because a crash can happen while that is borrowed.
static GUESTS: Mutex<Vec<Guest>> = Mutex::new(Vec::new());
/// Windows with more rights than we have cannot be moved.
static REFUSED: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The program is crashing. Its window may still be painted meanwhile, but must not take anything in again.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// Must not be held during calls that send messages.
fn list() -> MutexGuard<'static, Vec<Guest>> {
    GUESTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// For crashes: the thread that crashed may have been holding the lock.
fn list_soon() -> Option<MutexGuard<'static, Vec<Guest>>> {
    for _ in 0..100 {
        match GUESTS.try_lock() {
            Ok(list) => return Some(list),
            Err(TryLockError::Poisoned(error)) => return Some(error.into_inner()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(1)),
        }
    }
    None
}

/// A dock is a child of our window that is only there where a terminal is. The rest of the page shows, and gets
/// its clicks, through it.
pub fn create_dock(parent: HWND, instance: HINSTANCE) -> Result<HWND> {
    extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, message, w, l) }
    }
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let style = WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        let none = WINDOW_EX_STYLE(0);
        CreateWindowExW(none, CLASS, None, style, 0, 0, 0, 0, Some(parent), None, Some(instance), None)
    }
}

/// Moves the windows to these places, given in pixels of the dock's parent, and shows what lies within `body`.
/// Those still on the desktop are taken in first, but only `in_front`: nothing may disappear under the hands of
/// a user who is working somewhere else.
pub fn show(dock: HWND, body: RECT, places: &[(isize, RECT)], in_front: bool) {
    if LEAVING.load(Ordering::SeqCst) {
        return;
    }
    if in_front {
        for (id, _) in places {
            take_in(dock, *id);
        }
    }
    let inside = guests();
    let places: Vec<_> = places.iter().filter(|(id, _)| inside.contains(id)).collect();
    if places.is_empty() {
        return hide(dock);
    }
    let (width, height) = (body.right - body.left, body.bottom - body.top);
    unsafe {
        let _ = SetWindowPos(dock, None, body.left, body.top, width, height, SWP_NOACTIVATE);
        let covered = CreateRectRgn(0, 0, 0, 0);
        for (id, area) in places {
            let area = RECT {
                left: area.left - body.left,
                top: area.top - body.top,
                right: area.right - body.left,
                bottom: area.bottom - body.top,
            };
            move_to(dock, *id, area);
            add(covered, area);
        }
        let inside = CreateRectRgn(0, 0, width, height);
        CombineRgn(Some(covered), Some(covered), Some(inside), RGN_AND);
        let _ = DeleteObject(inside.into());
        let current = CreateRectRgn(0, 0, 0, 0);
        let unchanged = GetWindowRgn(dock, current) != RGN_ERROR && EqualRgn(current, covered).as_bool();
        let _ = DeleteObject(current.into());
        // Windows takes over the region it is given
        if unchanged || SetWindowRgn(dock, Some(covered), true) == 0 {
            let _ = DeleteObject(covered.into());
        }
        let _ = ShowWindow(dock, SW_SHOWNA);
    }
}

unsafe fn add(region: HRGN, area: RECT) {
    unsafe {
        let more = CreateRectRgn(area.left, area.top, area.right, area.bottom);
        CombineRgn(Some(region), Some(region), Some(more), RGN_OR);
        let _ = DeleteObject(more.into());
    }
}

fn take_in(dock: HWND, id: isize) {
    let hwnd = HWND(id as _);
    let is_known = || list().iter().any(|guest| guest.id == id);
    let is_refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner).contains(&id);
    unsafe {
        let is_child = |style: isize| style & WS_CHILD.0 as isize != 0;
        if is_known()
            || is_refused()
            || is_child(GetWindowLongPtrW(hwnd, GWL_STYLE))
            || IsHungAppWindow(hwnd).as_bool()
        {
            return;
        }
        let mut placement =
            WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut outer = RECT::default();
        if GetWindowPlacement(hwnd, &mut placement).is_err() || GetWindowRect(hwnd, &mut outer).is_err() {
            return;
        }
        let minimized = IsIconic(hwnd).as_bool();
        let maximized =
            IsZoomed(hwnd).as_bool() || minimized && placement.flags.contains(WPF_RESTORETOMAXIMIZED);
        if minimized {
            // it is somewhere outside the screen
            outer = RECT::default();
        }
        // a minimized one would seem to be gone when it comes back
        placement.showCmd = if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNOACTIVATE }.0 as u32;
        make_normal(hwnd);

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let guest = Guest {
            id,
            dock: dock.0 as isize,
            stage: Stage::Arriving,
            style,
            placement,
            outer,
            topmost: GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0,
            area: RECT::default(),
            settled: RECT::default(),
        };
        // written down before anything is changed, so that it is put back whatever happens from here on
        list().push(guest);
        let framed = (WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(framed as isize) | WS_CHILD.0 as isize);
        let moved = SetParent(hwnd, Some(dock)).is_ok();

        // everybody may have been asked to leave while this one was coming in
        let stays = moved && !LEAVING.load(Ordering::SeqCst) && {
            let mut guests = list();
            let guest = guests.iter_mut().find(|guest| guest.id == id && guest.stage == Stage::Arriving);
            guest.map(|guest| guest.stage = Stage::Inside).is_some()
        };
        if !stays {
            put_back(guest);
        }
        if !moved {
            REFUSED.lock().unwrap_or_else(PoisonError::into_inner).push(id);
        }
    }
}

/// Neither minimized nor maximized. The first step may turn one into the other.
unsafe fn make_normal(hwnd: HWND) {
    for _ in 0..2 {
        unsafe {
            if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }
}

/// Does nothing when it is there already. Its own title bar can still move, minimize and maximize it.
fn move_to(dock: HWND, id: isize, area: RECT) {
    let hwnd = HWND(id as _);
    unsafe {
        let resized = IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool();
        let now = within(dock, hwnd);
        let settled = |guest: &Guest| guest.id == id && guest.area == area && guest.settled == now;
        if !resized && list().iter().any(settled) || IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        make_normal(hwnd);
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED;
        let _ = SetWindowPos(hwnd, None, area.left, area.top, width, height, flags);
        let now = within(dock, hwnd);
        if let Some(guest) = list().iter_mut().find(|guest| guest.id == id) {
            (guest.area, guest.settled) = (area, now);
        }
    }
}

fn within(dock: HWND, hwnd: HWND) -> RECT {
    let (mut origin, mut area) = (RECT::default(), RECT::default());
    unsafe {
        let _ = GetWindowRect(dock, &mut origin);
        let _ = GetWindowRect(hwnd, &mut area);
    }
    RECT {
        left: area.left - origin.left,
        top: area.top - origin.top,
        right: area.right - origin.left,
        bottom: area.bottom - origin.top,
    }
}

/// The terminals stay inside but cannot be seen.
pub fn hide(dock: HWND) {
    unsafe {
        let _ = ShowWindow(dock, SW_HIDE);
    }
}

/// Puts every window back on the desktop, the way it was. False when a program does not respond; its window
/// follows as soon as it does, provided that we are still there.
pub fn release_all() -> bool {
    release_within(Duration::from_secs(2))
}

fn release_within(patience: Duration) -> bool {
    let Some(mut guests) = list_soon() else { return false };
    let mut leaving = Vec::new();
    for guest in guests.iter_mut() {
        if guest.stage == Stage::Inside {
            leaving.push(*guest);
        }
        // one that is just arriving is put back by `take_in`
        guest.stage = Stage::Leaving;
    }
    drop(guests);
    // each on its own, so that one that does not respond does not hold up the others
    for guest in leaving {
        if thread::Builder::new().spawn(move || put_back(guest)).is_err() {
            put_back(guest);
        }
    }
    let deadline = Instant::now() + patience;
    loop {
        let is_there = |guest: &Guest| unsafe { IsWindow(Some(HWND(guest.id as _))) }.as_bool();
        if list_soon().is_some_and(|guests| !guests.iter().any(is_there)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        // moving a window out of ours needs an answer from us
        let mut message = MSG::default();
        unsafe {
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn put_back(guest: Guest) {
    let hwnd = HWND(guest.id as _);
    unsafe {
        let _ = SetParent(hwnd, None);
        SetWindowLongPtrW(hwnd, GWL_STYLE, guest.style);
        let _ = SetWindowPlacement(hwnd, &guest.placement);
        let RECT { left, top, right, bottom } = guest.outer;
        // the placement does not know about windows snapped to an edge of the screen
        let keeps_place = guest.placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 || right == left;
        let mut flags = SWP_FRAMECHANGED | SWP_NOACTIVATE;
        if keeps_place {
            flags |= SWP_NOMOVE | SWP_NOSIZE;
        }
        if !guest.topmost {
            flags |= SWP_NOZORDER;
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), left, top, right - left, bottom - top, flags);
    }
    list().retain(|other| other.id != guest.id);
}

/// When the program crashes, on whichever thread.
fn release_for_good() {
    LEAVING.store(true, Ordering::SeqCst);
    if release_all() {
        return;
    }
    // the thread that was taking one in may be the one that has crashed
    let left: Vec<Guest> = list_soon().map(|guests| guests.clone()).unwrap_or_default();
    for guest in left {
        let _ = thread::Builder::new().spawn(move || put_back(guest));
    }
    thread::sleep(Duration::from_millis(300));
}

/// The windows inside.
pub fn guests() -> Vec<isize> {
    let mut guests = list();
    // closed, or taken out by somebody else
    guests.retain(|guest| match guest.stage {
        Stage::Inside => is_inside(guest),
        Stage::Arriving | Stage::Leaving => unsafe { IsWindow(Some(HWND(guest.id as _))) }.as_bool(),
    });
    guests.iter().filter(|guest| guest.stage == Stage::Inside).map(|guest| guest.id).collect()
}

fn is_inside(guest: &Guest) -> bool {
    unsafe { GetAncestor(HWND(guest.id as _), GA_PARENT) == HWND(guest.dock as _) }
}

/// Gives the keyboard to one of the windows inside.
pub fn focus(id: isize) {
    let hwnd = HWND(id as _);
    unsafe {
        if !IsHungAppWindow(hwnd).as_bool() {
            let _ = SetFocus(Some(hwnd));
        }
    }
}

/// The window inside that has the keyboard.
pub fn focused() -> Option<isize> {
    let focus = unsafe { GetFocus() };
    let has_focus =
        |id: &isize| focus.0 as isize == *id || unsafe { IsChild(HWND(*id as _), focus) }.as_bool();
    guests().into_iter().find(has_focus)
}

/// From now on the windows are also put back when the program crashes.
pub fn release_on_crash() {
    extern "system" fn crashed(_: *const EXCEPTION_POINTERS) -> i32 {
        const CONTINUE_SEARCH: i32 = 0;
        release_for_good();
        CONTINUE_SEARCH
    }
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_for_good();
        report(info);
    }));
    unsafe {
        SetUnhandledExceptionFilter(Some(crashed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, PtInRegion};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    /// All tests share the list of guests.
    fn turn() -> MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn instance() -> HINSTANCE {
        unsafe { GetModuleHandleW(None) }.unwrap().into()
    }

    /// Layered windows without further attributes are never drawn, so nothing flashes on the screen.
    fn window_of(class: PCWSTR, x: i32) -> HWND {
        let hidden = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        unsafe {
            CreateWindowExW(
                hidden,
                class,
                w!("guest"),
                style,
                x,
                60,
                300,
                200,
                None,
                None,
                Some(instance()),
                None,
            )
        }
        .unwrap()
    }

    fn window(x: i32) -> HWND {
        window_of(w!("STATIC"), x)
    }

    fn id(hwnd: HWND) -> isize {
        hwnd.0 as isize
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    fn state(hwnd: HWND) -> (i32, RECT, HWND) {
        let mut area = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut area).unwrap();
            (GetWindowLongW(hwnd, GWL_STYLE), area, GetAncestor(hwnd, GA_PARENT))
        }
    }

    const BODY: RECT = rect_of(10, 40, 290, 160);
    const PLACE: RECT = rect_of(20, 50, 120, 100);

    const fn rect_of(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    /// Our window and its dock, gone at the end of the test.
    struct Ours {
        owner: HWND,
        dock: HWND,
    }

    impl Ours {
        fn new() -> Self {
            let owner = window(500);
            Self { owner, dock: create_dock(owner, instance()).unwrap() }
        }
    }

    impl Drop for Ours {
        fn drop(&mut self) {
            LEAVING.store(false, Ordering::SeqCst);
            release_all();
            unsafe {
                let _ = DestroyWindow(self.owner);
            }
        }
    }

    #[test]
    fn a_window_that_was_inside_comes_back_as_it_was() {
        let _turn = turn();
        let ours = Ours::new();
        let (a, b) = (window(50), window(90));
        let before = state(a);

        // `b` hangs over the lower edge
        show(ours.dock, BODY, &[(id(a), PLACE), (id(b), rect(130, 120, 230, 190))], true);
        assert_eq!(guests(), [id(a), id(b)]);
        for hwnd in [a, b] {
            let (style, area, parent) = state(hwnd);
            assert_eq!((parent, area.right - area.left), (ours.dock, 100));
            assert!(style as u32 & WS_CHILD.0 != 0 && style as u32 & WS_THICKFRAME.0 == 0);
        }
        let (dock_area, a_area, b_area) = (state(ours.dock).1, state(a).1, state(b).1);
        assert_eq!((dock_area.right - dock_area.left, dock_area.bottom - dock_area.top), (280, 120));
        assert_eq!((a_area.left - dock_area.left, a_area.top - dock_area.top), (10, 10));
        assert_eq!((b_area.left - dock_area.left, b_area.top - dock_area.top), (120, 80));

        // only there where a window is
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            GetWindowRgn(ours.dock, region);
            let covered = [(15, 15), (112, 15), (125, 85), (15, 85)];
            let covered = covered.map(|(x, y)| PtInRegion(region, x, y).as_bool());
            assert_eq!(covered, [true, false, true, false]);
            let mut bounds = RECT::default();
            GetWindowRgnBox(ours.dock, &mut bounds);
            assert_eq!(bounds, rect(10, 10, 220, 120));
            let _ = DeleteObject(region.into());
        }

        // one that has been closed is forgotten
        unsafe { DestroyWindow(b) }.unwrap();
        assert_eq!(guests(), [id(a)]);
        assert!(release_all());
        assert_eq!((state(a), guests()), (before, vec![]));

        // hiding and showing again does not take it in twice
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        hide(ours.dock);
        show(ours.dock, BODY, &[(id(a), rect(30, 60, 130, 110))], true);
        assert!(release_all());
        assert_eq!(state(a), before);
        unsafe { DestroyWindow(a) }.unwrap();
    }

    #[test]
    fn a_dock_without_windows_covers_nothing() {
        let _turn = turn();
        let ours = Ours::new();
        let is_visible = || unsafe { IsWindowVisible(ours.dock) }.as_bool();
        show(ours.dock, BODY, &[], true);
        assert!(!is_visible());
        let a = window(50);
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        assert!(is_visible());
        unsafe { DestroyWindow(a) }.unwrap();
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        assert!(!is_visible());
    }

    #[test]
    fn nothing_is_taken_from_the_desktop_unless_the_user_is_with_us() {
        let _turn = turn();
        let ours = Ours::new();
        let (a, b) = (window(50), window(90));
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        show(ours.dock, BODY, &[(id(a), PLACE), (id(b), PLACE)], false);
        assert_eq!(guests(), [id(a)]);
        for hwnd in [a, b] {
            release_all();
            unsafe { DestroyWindow(hwnd) }.unwrap();
        }
    }

    #[test]
    fn maximized_and_minimized_windows_fit_in_and_come_back() {
        let _turn = turn();
        let ours = Ours::new();
        let windows @ [large, small, both] = [window(50), window(90), window(130)];
        let normal = state(small).1;
        let is = |hwnd| unsafe { (IsZoomed(hwnd).as_bool(), IsIconic(hwnd).as_bool()) };
        unsafe {
            let _ = ShowWindow(large, SW_SHOWMAXIMIZED);
            let _ = ShowWindow(small, SW_SHOWMINNOACTIVE);
            let _ = ShowWindow(both, SW_SHOWMAXIMIZED);
            let _ = ShowWindow(both, SW_SHOWMINNOACTIVE);
        }
        assert_eq!(windows.map(is), [(true, false), (false, true), (false, true)]);
        show(ours.dock, BODY, &windows.map(|hwnd| (id(hwnd), PLACE)), true);
        for hwnd in windows {
            let area = state(hwnd).1;
            assert_eq!((is(hwnd), area.right - area.left, area.bottom - area.top), ((false, false), 100, 50));
        }
        assert!(release_all());
        // a minimized one would seem to be gone
        assert_eq!(windows.map(is), [(true, false), (false, false), (true, false)]);
        assert_eq!(state(small).1, normal);
        for hwnd in windows {
            unsafe { DestroyWindow(hwnd) }.unwrap();
        }
    }

    #[test]
    fn a_window_that_moves_by_itself_is_put_in_its_place_again() {
        let _turn = turn();
        let ours = Ours::new();
        let a = window(50);
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        let place = state(a).1;
        unsafe { SetWindowPos(a, None, 70, 30, 60, 40, SWP_NOACTIVATE | SWP_NOZORDER) }.unwrap();
        assert_ne!(state(a).1, place);
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        assert_eq!(state(a).1, place);
        release_all();
        unsafe { DestroyWindow(a) }.unwrap();
    }

    #[test]
    fn a_window_that_lives_in_another_one_is_left_alone() {
        let _turn = turn();
        let ours = Ours::new();
        let other = window(50);
        let child = unsafe {
            let none = WINDOW_EX_STYLE(0);
            CreateWindowExW(none, w!("STATIC"), None, WS_CHILD, 0, 0, 9, 9, Some(other), None, None, None)
        };
        let child = child.unwrap();
        show(ours.dock, BODY, &[(id(child), PLACE)], true);
        assert_eq!((guests(), state(child).2), (vec![], other));
        unsafe { DestroyWindow(other) }.unwrap();
    }

    #[test]
    fn after_a_crash_the_window_does_not_take_them_in_again() {
        let _turn = turn();
        let ours = Ours::new();
        let a = window(50);
        let before = state(a);
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        release_for_good();
        assert_eq!(state(a), before);
        // our window is still being painted while another thread takes the program down
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        assert_eq!((state(a), guests()), (before, vec![]));
        unsafe { DestroyWindow(a) }.unwrap();
    }

    /// Messages arrive while the window is on its way in, and handling them asks who is inside.
    #[test]
    fn asking_while_a_window_is_on_its_way_does_not_lose_it() {
        extern "system" fn curious(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if matches!(
                message,
                WM_SHOWWINDOW | WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED | WM_STYLECHANGING
            ) {
                guests();
            }
            unsafe { DefWindowProcW(hwnd, message, w, l) }
        }
        let _turn = turn();
        let class = w!("whereleft.test.curious");
        let ours = Ours::new();
        unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(curious),
                hInstance: instance(),
                lpszClassName: class,
                ..Default::default()
            });
        }
        let a = window_of(class, 50);
        let before = state(a);
        show(ours.dock, BODY, &[(id(a), PLACE)], true);
        assert_eq!((guests(), state(a).2), (vec![id(a)], ours.dock));
        assert!(release_all());
        assert_eq!(state(a), before);
        unsafe { DestroyWindow(a) }.unwrap();
    }

    #[test]
    fn one_that_does_not_respond_does_not_hold_up_the_others() {
        let _turn = turn();
        let ours = Ours::new();
        let (stuck, ended) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (sender, created) = mpsc::channel();
        let other = {
            let (stuck, ended) = (stuck.clone(), ended.clone());
            thread::spawn(move || {
                let hwnd = window(90);
                sender.send(id(hwnd)).unwrap();
                while !ended.load(Ordering::SeqCst) {
                    let mut message = MSG::default();
                    // gives up by itself, so that a failing test ends too
                    let start = Instant::now();
                    while stuck.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(3) {
                        thread::sleep(Duration::from_millis(1));
                    }
                    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                        unsafe { DispatchMessageW(&message) };
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                unsafe { DestroyWindow(hwnd) }.unwrap();
            })
        };
        let b = HWND(created.recv().unwrap() as _);
        let a = window(50);
        let before = [state(a), state(b)];
        // the one that is stuck comes first
        show(ours.dock, BODY, &[(id(b), PLACE), (id(a), PLACE)], true);
        assert_eq!(guests(), [id(b), id(a)]);

        stuck.store(true, Ordering::SeqCst);
        let start = Instant::now();
        assert!(!release_within(Duration::from_millis(300)));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(state(a), before[0]);
        // it is on its way out: neither moved nor taken in a second time
        show(ours.dock, BODY, &[(id(b), PLACE), (id(a), PLACE)], false);
        assert!(guests().is_empty());

        stuck.store(false, Ordering::SeqCst);
        assert!(release_all());
        assert_eq!(state(b), before[1]);
        ended.store(true, Ordering::SeqCst);
        other.join().unwrap();
        unsafe { DestroyWindow(a) }.unwrap();
    }
}
