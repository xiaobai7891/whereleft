//! The overview without anything around it, all over the screen.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MonitorFromRect, MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::with;
use crate::ui::system::screen;

/// What the window was like in its frame.
#[derive(Clone, Copy)]
pub(super) struct Before {
    placement: WINDOWPLACEMENT,
    /// The placement does not know about windows snapped to an edge of the screen.
    outer: RECT,
}

const FRAME: isize = WS_OVERLAPPEDWINDOW.0 as isize;

pub(super) fn toggle_full(hwnd: HWND) {
    if with(|app| app.full.is_some()) == Some(true) { leave_full(hwnd) } else { enter_full(hwnd) }
}

fn enter_full(hwnd: HWND) {
    let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut outer = RECT::default();
    unsafe {
        if GetWindowPlacement(hwnd, &mut placement).is_err() || GetWindowRect(hwnd, &mut outer).is_err() {
            return;
        }
    }
    with(|app| {
        app.save_position();
        app.full = Some(Before { placement, outer });
    });
    // Windows would keep one that is still maximized off the taskbar
    set_style(hwnd, |style| style & !(FRAME | WS_MAXIMIZE.0 as isize));
    fill_screen(hwnd);
}

/// Does nothing unless it is meant to fill the screen, but does not any more.
pub(super) fn fit_full(hwnd: HWND) {
    let is_full = with(|app| app.full.is_some()) == Some(true) && !unsafe { IsIconic(hwnd) }.as_bool();
    let mut now = RECT::default();
    if is_full && unsafe { GetWindowRect(hwnd, &mut now) }.is_ok() && Some(now) != screen_around(hwnd) {
        fill_screen(hwnd);
    }
}

fn fill_screen(hwnd: HWND) {
    if let Some(RECT { left, top, right, bottom }) = screen_around(hwnd) {
        let flags = SWP_FRAMECHANGED | SWP_NOZORDER;
        unsafe {
            let _ = SetWindowPos(hwnd, None, left, top, right - left, bottom - top, flags);
        }
        with(|app| app.redraw());
    }
}

/// With its taskbar.
fn screen_around(hwnd: HWND) -> Option<RECT> {
    let (screen, _) = screen(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let [left, top, width, height] = screen.all;
    Some(RECT { left, top, right: left + width, bottom: top + height })
}

/// Back into its frame, where it was before.
pub(super) fn leave_full(hwnd: HWND) {
    let Some(Before { placement, outer }) = with(|app| app.full.take()).flatten() else { return };
    set_style(hwnd, |style| style | FRAME);
    let RECT { left, top, right, bottom } = outer;
    unsafe {
        let _ = SetWindowPlacement(hwnd, &placement);
        let mut flags = SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE;
        // its screen may be gone by now
        let is_there = !MonitorFromRect(&outer, MONITOR_DEFAULTTONULL).is_invalid();
        if IsZoomed(hwnd).as_bool() || !is_there {
            flags |= SWP_NOMOVE | SWP_NOSIZE;
        }
        let _ = SetWindowPos(hwnd, None, left, top, right - left, bottom - top, flags);
    }
    with(|app| app.redraw());
}

fn set_style(hwnd: HWND, change: impl FnOnce(isize) -> isize) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_STYLE, change(GetWindowLongPtrW(hwnd, GWL_STYLE)));
    }
}
