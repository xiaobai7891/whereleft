//! The windows of other programs: which of them are part of the user's work, and bringing one forward.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, IsZoomed, SW_RESTORE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync,
    WINDOWPLACEMENT, WS_CHILD, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use super::process::id_of;
use crate::capture::ProcId;
use crate::overview::{TAB_CLASS, WindowInfo};
use crate::workspace::{Place, Shape};

pub fn visible_window_pids() -> Vec<u32> {
    let mut list: Vec<u32> = open_windows().into_iter().map(|(_, pid)| pid).collect();
    list.sort_unstable();
    list.dedup();
    list
}

/// The open windows with their processes, the uppermost first.
pub fn open_windows() -> Vec<(isize, u32)> {
    let open = all_windows().into_iter().filter(|hwnd| is_open(*hwnd));
    open.map(|hwnd| (hwnd.0 as isize, pid_of(hwnd))).collect()
}

/// What `overview::tiles` needs: open windows and the invisible ones of terminal tabs. `inside` are those that
/// are not on the desktop because they live in our own window.
pub fn terminal_windows(inside: &[isize]) -> Vec<WindowInfo> {
    let is_inside = |hwnd: HWND| inside.contains(&(hwnd.0 as isize));
    all_windows()
        .into_iter()
        .chain(inside.iter().map(|id| HWND(*id as _)))
        .filter_map(|hwnd| {
            let class = class_of(hwnd.0 as isize);
            if class != TAB_CLASS && !is_inside(hwnd) && !is_open(hwnd) {
                return None;
            }
            Some(WindowInfo {
                id: hwnd.0 as isize,
                class,
                pid: pid_of(hwnd),
                owner: unsafe { GetWindow(hwnd, GW_OWNER) }.map_or(0, |owner| owner.0 as isize),
                title: title_of(hwnd.0 as isize),
            })
        })
        .collect()
}

/// All windows that are not inside another one, whether they can be seen or not.
pub fn all() -> Vec<isize> {
    all_windows().into_iter().map(|hwnd| hwnd.0 as isize).collect()
}

pub fn class_of(id: isize) -> String {
    text(|buffer| unsafe { GetClassNameW(HWND(id as _), buffer) })
}

pub fn process_of(id: isize) -> Option<ProcId> {
    id_of(pid_of(HWND(id as _)))
}

pub fn is_inside_another(id: isize) -> bool {
    unsafe { GetWindowLongW(HWND(id as _), GWL_STYLE) as u32 & WS_CHILD.0 != 0 }
}

pub fn is_visible(id: isize) -> bool {
    unsafe { IsWindowVisible(HWND(id as _)) }.as_bool()
}

pub fn is_minimized(id: isize) -> bool {
    unsafe { IsIconic(HWND(id as _)) }.as_bool()
}

/// The one with the keyboard.
pub fn in_front() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// One that the taskbar has a button for.
pub fn has_button(id: isize) -> bool {
    is_open(HWND(id as _))
}

/// For windows of other programs this does not ask the program.
pub fn title_of(id: isize) -> String {
    text(|buffer| unsafe { GetWindowTextW(HWND(id as _), buffer) })
}

fn text(read: impl FnOnce(&mut [u16]) -> i32) -> String {
    let mut buffer = [0u16; 1024];
    let length = read(&mut buffer) as usize;
    String::from_utf16_lossy(&buffer[..length])
}

/// At least a part of it is on one of the monitors. A minimized one counts as if it was open.
pub fn is_on_screen(id: isize) -> bool {
    !unsafe { MonitorFromWindow(HWND(id as _), MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// Where it is and on which screen. `None` once it has been closed.
pub fn place_of(id: isize) -> Option<Place> {
    let hwnd = HWND(id as _);
    let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        GetWindowPlacement(hwnd, &mut placement).ok()?;
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).ok().ok()?;
    }
    let shape = match () {
        () if is_minimized(id) => Shape::Minimized,
        () if unsafe { IsZoomed(hwnd) }.as_bool() => Shape::Maximized,
        () => Shape::Normal,
    };
    let area = |r: RECT| [r.left, r.top, r.right - r.left, r.bottom - r.top];
    let shown = if shape == Shape::Normal { bounds(hwnd).1 } else { placement.rcNormalPosition };
    Some(Place { shape, area: area(shown), screen: area(info.rcWork) })
}

pub fn is_on_this_desktop(id: isize) -> bool {
    cloaked(HWND(id as _)) == 0
}

/// On the current virtual desktop and able to follow when it is moved.
pub fn can_be_placed(id: isize) -> bool {
    let hwnd = HWND(id as _);
    !unsafe { IsHungAppWindow(hwnd) }.as_bool() && cloaked(hwnd) == 0
}

fn cloaked(hwnd: HWND) -> u32 {
    let mut hidden = 0u32;
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut hidden).cast(), size_of::<u32>() as u32);
    }
    hidden
}

/// A minimized window is opened again without going to the front.
pub fn open_quietly(id: isize) {
    if is_minimized(id) {
        unsafe {
            let _ = ShowWindowAsync(HWND(id as _), SW_SHOWNOACTIVATE);
        }
    }
}

/// From outside of all monitors to the middle of the one the user is working on. Waits for its program.
pub fn move_onto_screen(id: isize) {
    if is_on_screen(id) {
        return;
    }
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let _ = GetMonitorInfoW(monitor, &mut info);
    }
    let (screen, (_, frame)) = (info.rcWork, bounds(HWND(id as _)));
    let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
    let size = ((frame.right - frame.left).min(width), (frame.bottom - frame.top).min(height));
    let corner = (screen.left + (width - size.0) / 2, screen.top + (height - size.1) / 2);
    place(id, [corner.0, corner.1, size.0, size.1], None);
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

/// The whole window and the part of it that can be seen, without the border for resizing.
pub fn bounds(hwnd: HWND) -> (RECT, RECT) {
    let (mut outer, mut frame) = (RECT::default(), RECT::default());
    let size = size_of::<RECT>() as u32;
    unsafe {
        let _ = GetWindowRect(hwnd, &mut outer);
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), size).is_err() {
            frame = outer;
        }
    }
    (outer, frame)
}

/// Puts the visible frame of a window there, and the window itself right behind another one or on top. Waits
/// for its program, so this must not be called on the window's thread.
pub fn place(id: isize, [x, y, width, height]: [i32; 4], behind: Option<isize>) {
    let hwnd = HWND(id as _);
    let behind = behind.map(|id| HWND(id as _));
    unsafe {
        if IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        // moving to a screen with another scaling makes programs choose a size of their own
        for again in [false, true] {
            let (outer, frame) = bounds(hwnd);
            if again && (frame.left, frame.top, frame.right, frame.bottom) == (x, y, x + width, y + height) {
                break;
            }
            // the invisible border for resizing
            let (left, top) = (frame.left - outer.left, frame.top - outer.top);
            let (right, bottom) = (outer.right - frame.right, outer.bottom - frame.bottom);
            let (width, height) = (width + left + right, height + top + bottom);
            let _ = SetWindowPos(hwnd, behind, x - left, y - top, width, height, SWP_NOACTIVATE);
        }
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

pub fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

/// Minimized windows count, and so do those on another virtual desktop, which the shell hides.
fn is_open(hwnd: HWND) -> bool {
    unsafe {
        let hidden = cloaked(hwnd);
        IsWindowVisible(hwnd).as_bool()
            && GetWindow(hwnd, GW_OWNER).is_err()
            && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
            && GetWindowTextLengthW(hwnd) > 0
            && (hidden == 0 || hidden == DWM_CLOAKED_SHELL)
    }
}
