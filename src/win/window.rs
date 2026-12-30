//! The windows of other programs: which of them are part of the user's work, and bringing one forward.

use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Foundation::{E_ACCESSDENIED, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOTOWNER, GUI_INMOVESIZE, GUITHREADINFO, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow, IsIconic,
    IsWindowVisible, IsZoomed, SET_WINDOW_POS_FLAGS, SHOW_WINDOW_CMD, SW_RESTORE, SW_SHOWMAXIMIZED,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPlacement, SetWindowPos, ShowWindow, ShowWindowAsync,
    WINDOW_EX_STYLE, WINDOWPLACEMENT, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, Result};

use super::embed;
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

/// Those of them that can be seen, except for the ones that are always on top. The uppermost comes first.
pub fn in_sight() -> Vec<isize> {
    let ids = open_windows().into_iter().map(|(id, _)| id);
    ids.filter(|id| !is_minimized(*id) && is_on_this_desktop(*id) && !is_topmost(*id)).collect()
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
            let owner = || unsafe { GetWindow(hwnd, GW_OWNER) }.map_or(0, |owner| owner.0 as isize);
            Some(WindowInfo {
                id: hwnd.0 as isize,
                class,
                pid: pid_of(hwnd),
                owner: embed::terminal_of(hwnd.0 as isize).unwrap_or_else(owner),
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

fn is_topmost(id: isize) -> bool {
    unsafe { GetWindowLongW(HWND(id as _), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// The one with the keyboard.
pub fn in_front() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// The window that this one belongs to in the end, or the same one.
pub fn owner_of(id: isize) -> isize {
    let owner = unsafe { GetAncestor(HWND(id as _), GA_ROOTOWNER) };
    if owner.is_invalid() { id } else { owner.0 as isize }
}

/// Something to move, resize or minimize it with. Programs that draw their frame themselves have that as well.
pub fn has_frame(id: isize) -> bool {
    let style = unsafe { GetWindowLongW(HWND(id as _), GWL_STYLE) } as u32;
    style & WS_CAPTION.0 == WS_CAPTION.0 || style & (WS_THICKFRAME | WS_MINIMIZEBOX | WS_SYSMENU).0 != 0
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
pub fn place(id: isize, area: [i32; 4], behind: Option<isize>) {
    let hwnd = HWND(id as _);
    unsafe {
        if IsHungAppWindow(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let _ = move_frame(hwnd, area, behind.map(|id| HWND(id as _)), SWP_NOACTIVATE);
}

/// Puts a window into its place, but neither in front of others nor behind them. Waits for its program, even
/// for a while if that is busy. Returns whether Windows allows that: not if only the program runs as administrator.
pub fn put(id: isize, place: &Place) -> bool {
    let hwnd = HWND(id as _);
    for _ in 0..100 {
        if !unsafe { IsHungAppWindow(hwnd) }.as_bool() {
            break;
        }
        sleep(Duration::from_millis(100));
    }
    let [x, y, width, height] = place.area;
    let show = match place.shape {
        Shape::Normal => SW_SHOWNOACTIVATE,
        Shape::Maximized => SW_SHOWMAXIMIZED,
        Shape::Minimized => SW_SHOWMINNOACTIVE,
    };
    let place_as = |show: SHOW_WINDOW_CMD| {
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: show.0 as u32,
            rcNormalPosition: RECT { left: x, top: y, right: x + width, bottom: y + height },
            ..Default::default()
        };
        unsafe { SetWindowPlacement(hwnd, &placement) }
    };
    let is_maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    if place.shape != Shape::Normal || is_maximized || is_minimized(id) {
        let is_elsewhere = || place_of(id).is_some_and(|now| now.screen != place.screen);
        // a maximized window does not change its screen
        let result = if place.shape == Shape::Maximized && is_maximized && is_elsewhere() {
            place_as(SW_SHOWNOACTIVATE).and_then(|()| place_as(show))
        } else {
            place_as(show)
        };
        if let Err(error) = result {
            return error.code() != E_ACCESSDENIED;
        }
    }
    if place.shape == Shape::Normal
        && let Err(error) = move_frame(hwnd, place.area, None, SWP_NOACTIVATE | SWP_NOZORDER)
    {
        return error.code() != E_ACCESSDENIED;
    }
    true
}

/// Puts these right behind each other, the first one on top of everything. Waits for their programs.
pub fn stack(ids: &[isize]) {
    // one that is always on top would lose that
    let is_free = |id: &isize| can_be_placed(*id) && !is_topmost(*id);
    let ids: Vec<isize> = ids.iter().copied().filter(is_free).collect();
    if let Some(first) = ids.first() {
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(HWND(*first as _), None, 0, 0, 0, 0, flags);
        }
    }
    for pair in ids.windows(2) {
        put_behind(pair[1], pair[0]);
    }
}

/// Waits for its program.
pub fn put_behind(id: isize, other: isize) {
    // "behind" a window with a bubble or a dialog would otherwise be in front of it
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    unsafe {
        let _ = SetWindowPos(HWND(id as _), Some(HWND(other as _)), 0, 0, 0, 0, flags);
    }
}

/// The window the user is moving or resizing with the mouse.
pub fn held() -> Option<isize> {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // 0: the thread that has the keyboard
    unsafe { GetGUIThreadInfo(0, &mut info) }.ok()?;
    info.flags.contains(GUI_INMOVESIZE).then_some(info.hwndMoveSize.0 as isize)
}

fn move_frame(
    hwnd: HWND,
    [x, y, width, height]: [i32; 4],
    behind: Option<HWND>,
    flags: SET_WINDOW_POS_FLAGS,
) -> Result<()> {
    unsafe {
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
            SetWindowPos(hwnd, behind, x - left, y - top, width, height, flags)?;
        }
    }
    Ok(())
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
        let extra = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        // the taskbar leaves these out too. The list of an input method is one, and has no owner any more once
        // the window it was first used in is closed
        let is_passive = extra.contains(WS_EX_NOACTIVATE) && !extra.contains(WS_EX_APPWINDOW);
        IsWindowVisible(hwnd).as_bool()
            && GetWindow(hwnd, GW_OWNER).is_err()
            && !extra.contains(WS_EX_TOOLWINDOW)
            && !is_passive
            && GetWindowTextLengthW(hwnd) > 0
            && (hidden == 0 || hidden == DWM_CLOAKED_SHELL)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_LAYERED, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn a_list_of_an_input_method_is_no_window_of_its_own() {
        let has_button = |extra: WINDOW_EX_STYLE| unsafe {
            let (class, title, style) = (w!("STATIC"), w!("CandidateWindow"), WS_POPUP | WS_VISIBLE);
            let hwnd =
                CreateWindowExW(extra, class, title, style, -9000, 0, 9, 9, None, None, None, None).unwrap();
            let has_button = has_button(hwnd.0 as isize);
            DestroyWindow(hwnd).unwrap();
            has_button
        };
        assert!(has_button(WINDOW_EX_STYLE(0)) && has_button(WS_EX_TOPMOST));
        assert!(!has_button(WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_NOACTIVATE));
        // like the keyboard on the screen
        assert!(has_button(WS_EX_NOACTIVATE | WS_EX_APPWINDOW));
    }
}
