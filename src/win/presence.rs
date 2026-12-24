//! Whether the user is there and may be disturbed.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetShellWindow, GetWindowLongW, GetWindowRect, WS_CAPTION,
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

/// Since the mouse or the keyboard was last used.
pub fn idle_ms() -> i64 {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        if !GetLastInputInfo(&mut last).as_bool() {
            return 0;
        }
        i64::from(GetTickCount().wrapping_sub(last.dwTime))
    }
}

/// The user is busy with a game, a film or a presentation that fills the screen.
pub fn is_fullscreen() -> bool {
    // `QUNS_BUSY` is no help: the invisible overlay of a graphics driver is enough for that
    let state = unsafe { SHQueryUserNotificationState() };
    matches!(state, Ok(QUNS_PRESENTATION_MODE | QUNS_RUNNING_D3D_FULL_SCREEN))
        || fills_the_screen(unsafe { GetForegroundWindow() })
}

/// A maximized window does not count. It has a title bar, even if that is not what it looks like.
fn fills_the_screen(hwnd: HWND) -> bool {
    let (mut window, mut monitor) = (RECT::default(), MONITORINFO::default());
    monitor.cbSize = size_of::<MONITORINFO>() as u32;
    unsafe {
        // the desktop belongs to the shell and fills the screen too
        if hwnd.is_invalid() || pid_of(hwnd) == pid_of(GetShellWindow()) {
            return false;
        }
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let has_title = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let screen = monitor.rcMonitor;
        !has_title
            && GetWindowRect(hwnd, &mut window).is_ok()
            && (window.left <= screen.left && window.top <= screen.top)
            && (window.right >= screen.right && window.bottom >= screen.bottom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_clock_counts_milliseconds() {
        let before = awake_ms();
        std::thread::sleep(Duration::from_millis(50));
        let passed = awake_ms() - before;
        assert!((40..5_000).contains(&passed), "{passed}");
        assert!(idle_ms() >= 0);
    }
}
