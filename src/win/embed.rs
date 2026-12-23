//! Windows of terminals living inside ours.
//!
//! When our window goes away, Windows destroys those inside it as well, while the programs in them keep running
//! out of reach. So they are put back on the desktop on every way out that leaves us the time to do it.

use std::sync::Mutex;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CombineRgn, CreateRectRgn, DeleteObject, EqualRgn, GetStockObject, GetWindowRgn, HBRUSH,
    HRGN, RGN_AND, RGN_OR, SetWindowRgn,
};
use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const CLASS: PCWSTR = w!("whereleft.dock");

#[derive(Clone, Copy)]
struct Guest {
    /// An `HWND`, which is not `Send`.
    id: isize,
    dock: isize,
    style: isize,
    placement: WINDOWPLACEMENT,
    /// Within the dock.
    area: RECT,
}

/// Not part of the application's state, because a crash can happen while that is borrowed.
static GUESTS: Mutex<Vec<Guest>> = Mutex::new(Vec::new());
/// Windows with more rights than we have cannot be moved.
static REFUSED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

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
/// Those that are still on the desktop are taken in first.
pub fn show(dock: HWND, body: RECT, places: &[(isize, RECT)]) {
    let known = guests();
    for (id, _) in places.iter().filter(|(id, _)| !known.contains(id)) {
        take_in(dock, *id);
    }
    let (width, height) = (body.right - body.left, body.bottom - body.top);
    unsafe {
        let _ = SetWindowPos(dock, None, body.left, body.top, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let known = guests();
        let covered = CreateRectRgn(0, 0, 0, 0);
        for (id, area) in places.iter().filter(|(id, _)| known.contains(id)) {
            let area = RECT {
                left: area.left - body.left,
                top: area.top - body.top,
                right: area.right - body.left,
                bottom: area.bottom - body.top,
            };
            move_to(*id, area);
            add(covered, area);
        }
        let inside = CreateRectRgn(0, 0, width, height);
        CombineRgn(Some(covered), Some(covered), Some(inside), RGN_AND);
        let _ = DeleteObject(inside.into());
        let current = CreateRectRgn(0, 0, 0, 0);
        GetWindowRgn(dock, current);
        // Windows takes over the region it is given
        if EqualRgn(current, covered).as_bool() || SetWindowRgn(dock, Some(covered), true) == 0 {
            let _ = DeleteObject(covered.into());
        }
        let _ = DeleteObject(current.into());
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
    unsafe {
        if REFUSED.lock().unwrap().contains(&id) || IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        let mut placement =
            WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        if GetWindowPlacement(hwnd, &mut placement).is_err() {
            return;
        }
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        if placement.showCmd != SW_SHOWMAXIMIZED.0 as u32 {
            // also those that were minimized, or they would seem to be gone
            placement.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let framed = (WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(framed as isize) | WS_CHILD.0 as isize);
        // written down first, so that it is put back whatever happens from here on
        let guest = Guest { id, dock: dock.0 as isize, style, placement, area: RECT::default() };
        GUESTS.lock().unwrap().push(guest);
        if SetParent(hwnd, Some(dock)).is_err() {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style);
            GUESTS.lock().unwrap().retain(|guest| guest.id != id);
            REFUSED.lock().unwrap().push(id);
        }
    }
}

/// Does nothing when it is there already, unless its own buttons have minimized or maximized it.
fn move_to(id: isize, area: RECT) {
    let hwnd = HWND(id as _);
    unsafe {
        let resized = IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool();
        let known = GUESTS.lock().unwrap().iter().any(|guest| guest.id == id && guest.area == area);
        if known && !resized || IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        if resized {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED;
        if SetWindowPos(hwnd, None, area.left, area.top, width, height, flags).is_ok()
            && let Some(guest) = GUESTS.lock().unwrap().iter_mut().find(|guest| guest.id == id)
        {
            guest.area = area;
        }
    }
}

/// The terminals stay inside but cannot be seen.
pub fn hide(dock: HWND) {
    unsafe {
        let _ = ShowWindow(dock, SW_HIDE);
    }
}

/// Puts every window back on the desktop, the way it was.
pub fn release_all() {
    // the lock is only taken when a crash happened in one of the few lines that hold it
    let Ok(guests) = GUESTS.try_lock().map(|mut guests| std::mem::take(&mut *guests)) else { return };
    for guest in guests.iter().filter(|guest| is_inside(guest)) {
        let hwnd = HWND(guest.id as _);
        let unmoved = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe {
            let _ = SetParent(hwnd, None);
            SetWindowLongPtrW(hwnd, GWL_STYLE, guest.style);
            let _ = SetWindowPlacement(hwnd, &guest.placement);
            let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | unmoved);
        }
    }
}

/// The windows inside.
pub fn guests() -> Vec<isize> {
    let mut guests = GUESTS.lock().unwrap();
    guests.retain(is_inside);
    guests.iter().map(|guest| guest.id).collect()
}

/// False once it has been closed.
fn is_inside(guest: &Guest) -> bool {
    unsafe { GetAncestor(HWND(guest.id as _), GA_PARENT) == HWND(guest.dock as _) }
}

/// Gives the keyboard to one of the windows inside.
pub fn focus(id: isize) {
    unsafe {
        let _ = SetFocus(Some(HWND(id as _)));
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
        release_all();
        CONTINUE_SEARCH
    }
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        release_all();
        report(info);
    }));
    unsafe {
        SetUnhandledExceptionFilter(Some(crashed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, PtInRegion};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;

    /// Layered windows without further attributes are never drawn, so nothing flashes on the screen.
    fn window(instance: HINSTANCE, x: i32) -> HWND {
        unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("guest"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                x,
                60,
                300,
                200,
                None,
                None,
                Some(instance),
                None,
            )
            .unwrap()
        }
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

    #[test]
    fn a_window_that_was_inside_comes_back_as_it_was() {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.unwrap().into();
        let owner = window(instance, 500);
        let dock = create_dock(owner, instance).unwrap();
        let (a, b) = (window(instance, 50), window(instance, 90));
        let before = [state(a), state(b)];
        let (id_a, id_b) = (a.0 as isize, b.0 as isize);

        // `b` hangs over the lower edge
        let body = rect(10, 40, 290, 160);
        show(dock, body, &[(id_a, rect(20, 50, 120, 100)), (id_b, rect(130, 120, 230, 190))]);
        assert_eq!(guests(), [id_a, id_b]);
        for hwnd in [a, b] {
            let (style, area, parent) = state(hwnd);
            assert_eq!((parent, area.right - area.left), (dock, 100));
            assert!(style as u32 & WS_CHILD.0 != 0 && style as u32 & WS_THICKFRAME.0 == 0);
        }
        let (dock_area, a_area, b_area) = (state(dock).1, state(a).1, state(b).1);
        assert_eq!((dock_area.right - dock_area.left, dock_area.bottom - dock_area.top), (280, 120));
        assert_eq!((a_area.left - dock_area.left, a_area.top - dock_area.top), (10, 10));
        assert_eq!((b_area.left - dock_area.left, b_area.top - dock_area.top), (120, 80));

        // only there where a window is
        unsafe {
            let region = windows::Win32::Graphics::Gdi::CreateRectRgn(0, 0, 0, 0);
            windows::Win32::Graphics::Gdi::GetWindowRgn(dock, region);
            let covered = [(15, 15), (112, 15), (125, 85), (15, 85)];
            let covered = covered.map(|(x, y)| PtInRegion(region, x, y).as_bool());
            assert_eq!(covered, [true, false, true, false]);
            let mut bounds = RECT::default();
            GetWindowRgnBox(dock, &mut bounds);
            assert_eq!(bounds, rect(10, 10, 220, 120));
        }

        // one that has been closed is forgotten
        unsafe { DestroyWindow(b) }.unwrap();
        assert_eq!(guests(), [id_a]);
        release_all();
        assert_eq!((state(a), guests()), (before[0], vec![]));

        // hiding and showing again does not take it in twice
        show(dock, body, &[(id_a, rect(20, 50, 120, 100))]);
        hide(dock);
        show(dock, body, &[(id_a, rect(30, 60, 130, 110))]);
        release_all();
        assert_eq!(state(a), before[0]);
        unsafe {
            DestroyWindow(a).unwrap();
            DestroyWindow(owner).unwrap();
        }
    }
}
