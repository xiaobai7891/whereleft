//! The windows of other programs: which of them are part of the user's work, and bringing one forward.

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SetForegroundWindow,
    ShowWindowAsync, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::overview::{TAB_CLASS, WindowInfo};

pub fn visible_window_pids() -> Vec<u32> {
    let mut list: Vec<u32> = all_windows().into_iter().filter(|hwnd| is_open(*hwnd)).map(pid_of).collect();
    list.sort_unstable();
    list.dedup();
    list
}

/// What `overview::tiles` needs: open windows and the invisible ones of terminal tabs.
pub fn terminal_windows() -> Vec<WindowInfo> {
    let text = |read: &dyn Fn(&mut [u16]) -> i32| {
        let mut buffer = [0u16; 256];
        let length = read(&mut buffer) as usize;
        String::from_utf16_lossy(&buffer[..length])
    };
    all_windows()
        .into_iter()
        .filter_map(|hwnd| {
            let class = text(&|buffer| unsafe { GetClassNameW(hwnd, buffer) });
            if class != TAB_CLASS && !is_open(hwnd) {
                return None;
            }
            Some(WindowInfo {
                id: hwnd.0 as isize,
                class,
                pid: pid_of(hwnd),
                owner: unsafe { GetWindow(hwnd, GW_OWNER) }.map_or(0, |owner| owner.0 as isize),
                // for windows of other programs this does not ask the program
                title: text(&|buffer| unsafe { GetWindowTextW(hwnd, buffer) }),
            })
        })
        .collect()
}

/// Only works while one of our own windows is in front.
pub fn bring_forward(id: isize) {
    let hwnd = HWND(id as _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            // does not wait for a program that has stopped responding
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn all_windows() -> Vec<HWND> {
    extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut list as isize));
    }
    list
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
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
