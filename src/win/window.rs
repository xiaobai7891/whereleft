//! Which processes have a window that is part of the user's work.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

pub fn visible_window_pids() -> Vec<u32> {
    extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
        if is_open(hwnd) {
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                (*(list.0 as *mut Vec<u32>)).push(pid);
            }
        }
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut list as isize));
    }
    list.sort_unstable();
    list.dedup();
    list
}

/// Minimized windows count, and so do those on another virtual desktop, which the shell hides.
fn is_open(hwnd: HWND) -> bool {
    unsafe {
        let mut hidden = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut hidden).cast(), size_of::<u32>() as u32);
        IsWindowVisible(hwnd).as_bool()
            && GetWindow(hwnd, GW_OWNER).is_err()
            && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            && GetWindowTextLengthW(hwnd) > 0
            && (hidden == 0 || hidden == DWM_CLOAKED_SHELL)
    }
}
