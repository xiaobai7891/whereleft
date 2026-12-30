//! Whether the user is there and may be disturbed.

use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, INPUT, INPUT_MOUSE, LASTINPUTINFO, SendInput, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetCursorPos, GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowRect, WS_CAPTION,
};

use super::window::pid_of;

/// A clock that nobody can set and that stands still while the computer sleeps.
pub fn awake_ms() -> i64 {
    let mut time = 0;
    unsafe {
        let _ = QueryUnbiasedInterruptTime(&mut time);
    }
    (time / 10_000) as i64
}

/// When `pretend_input` was last called, and when there was real input before that.
static PRETENDED: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// Since the mouse or the keyboard was last used.
pub fn idle_ms() -> i64 {
    last_input().map_or(0, |last| i64::from(unsafe { GetTickCount() }.wrapping_sub(last)))
}

fn last_input() -> Option<u32> {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if !unsafe { GetLastInputInfo(&mut last) }.as_bool() {
        return None;
    }
    let pretended = *PRETENDED.lock().unwrap_or_else(PoisonError::into_inner);
    Some(without_pretended(last.dwTime, pretended))
}

/// The two clocks differ by a tick or two.
fn without_pretended(last: u32, pretended: Option<(u32, u32)>) -> u32 {
    const TOLERANCE: u32 = 50;
    match pretended {
        Some((at, before)) if last.wrapping_sub(at.wrapping_sub(TOLERANCE)) <= 2 * TOLERANCE => before,
        _ => last,
    }
}

/// Notices when the user does something else than moving the mouse around.
pub struct Hands {
    last: Option<u32>,
    pointer: (i32, i32),
    have_acted: bool,
}

impl Hands {
    pub fn watch() -> Self {
        was_clicked();
        Self { last: last_input(), pointer: pointer(), have_acted: false }
    }

    /// Has to be asked several times a second. Once they have done something, it stays like that.
    pub fn have_acted(&mut self) -> bool {
        let (last, pointer) = (last_input(), pointer());
        self.have_acted |= last != self.last && (was_clicked() || pointer == self.pointer);
        (self.last, self.pointer) = (last, pointer);
        self.have_acted
    }
}

/// Since the last time, or right now. Asks for all buttons, so that none is left for the next time.
fn was_clicked() -> bool {
    let states = [VK_LBUTTON, VK_RBUTTON].map(|button| unsafe { GetAsyncKeyState(button.0.into()) });
    states != [0, 0]
}

fn pointer() -> (i32, i32) {
    let mut point = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut point);
    }
    (point.x, point.y)
}

/// Counts as input of this program for Windows, but does nothing. `idle_ms` is not misled by it.
pub fn pretend_input() {
    let before = last_input();
    let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
    unsafe {
        *PRETENDED.lock().unwrap_or_else(PoisonError::into_inner) =
            before.map(|before| (GetTickCount(), before));
        SendInput(&[nothing], size_of::<INPUT>() as i32);
    }
}

/// The user is busy with a game, a film or a presentation that fills the screen.
pub fn is_fullscreen() -> bool {
    // `QUNS_BUSY` is no help: the invisible overlay of a graphics driver is enough for that
    let state = unsafe { SHQueryUserNotificationState() };
    matches!(state, Ok(QUNS_PRESENTATION_MODE | QUNS_RUNNING_D3D_FULL_SCREEN))
        || screen_filled_by(unsafe { GetForegroundWindow() }).is_some()
}

/// The same for the screen at this point only.
pub fn is_fullscreen_at(x: i32, y: i32) -> bool {
    screen_filled_by(unsafe { GetForegroundWindow() })
        .is_some_and(|screen| x >= screen.left && x < screen.right && y >= screen.top && y < screen.bottom)
}

/// A maximized window does not count. It has a title bar, even if that is not what it looks like.
fn screen_filled_by(hwnd: HWND) -> Option<RECT> {
    let (mut window, mut monitor) = (RECT::default(), MONITORINFO::default());
    monitor.cbSize = size_of::<MONITORINFO>() as u32;
    unsafe {
        // the desktop belongs to the shell and fills the screen too, and so can our own overview
        if hwnd.is_invalid() || [pid_of(GetShellWindow()), std::process::id()].contains(&pid_of(hwnd)) {
            return None;
        }
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let has_title = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let screen = monitor.rcMonitor;
        let is_filled = !has_title
            && GetWindowRect(hwnd, &mut window).is_ok()
            && (window.left <= screen.left && window.top <= screen.top)
            && (window.right >= screen.right && window.bottom >= screen.bottom);
        is_filled.then_some(screen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn input_that_was_only_pretended_does_not_count() {
        assert_eq!(without_pretended(900, None), 900);
        for last in [985, 1_000, 1_016] {
            assert_eq!(without_pretended(last, Some((1_000, 300))), 300);
        }
        // the user is back
        assert_eq!(without_pretended(1_200, Some((1_000, 300))), 1_200);
        // the clock starts again after 49 days
        assert_eq!(without_pretended(5, Some((u32::MAX, 300))), 300);
    }

    #[test]
    fn the_clock_counts_milliseconds() {
        let before = awake_ms();
        std::thread::sleep(Duration::from_millis(50));
        let passed = awake_ms() - before;
        assert!((40..5_000).contains(&passed), "{passed}");
        assert!(idle_ms() >= 0);
    }
}
