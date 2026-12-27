//! Small questions to Windows that every window here has.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use crate::panel::{Area, Screen};

pub fn track_leaving(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
    let mut event = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: flags,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe {
        let _ = TrackMouseEvent(&mut event);
    }
}

// mouse positions are signed: a second monitor may lie to the left or above
pub fn low(l: LPARAM) -> i32 {
    l.0 as i16 as i32
}

pub fn high(l: LPARAM) -> i32 {
    (l.0 >> 16) as i16 as i32
}

pub fn scale_of(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

/// Width of the invisible border the system keeps for resizing.
pub fn border(hwnd: HWND) -> i32 {
    border_at(unsafe { GetDpiForWindow(hwnd) })
}

fn border_at(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// Outer size in physical pixels of a window with the given content; `None` stands for a new window.
pub fn window_size((width, height): (f32, f32), hwnd: Option<HWND>) -> (i32, i32) {
    let dpi = unsafe { hwnd.map_or_else(|| GetDpiForSystem(), |hwnd| GetDpiForWindow(hwnd)) };
    let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
    (px(width) + 2 * border_at(dpi), px(height) + border_at(dpi))
}

/// Without their taskbars.
pub fn work_areas() -> Vec<Area> {
    screens().into_iter().map(|screen| screen.work).collect()
}

/// Every monitor, the primary one first.
pub fn screens() -> Vec<Screen> {
    extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<Screen>) };
        if let Some((screen, primary)) = screen(monitor) {
            list.insert(if primary { 0 } else { list.len() }, screen);
        }
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize));
    }
    list
}

/// And whether it is the primary monitor.
pub fn screen(monitor: HMONITOR) -> Option<(Screen, bool)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then(|| {
        let area = |r: RECT| [r.left, r.top, r.right - r.left, r.bottom - r.top];
        let (mut dpi, mut same) = (96, 96);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
        let screen = Screen { all: area(info.rcMonitor), work: area(info.rcWork), scale: dpi as f32 / 96.0 };
        (screen, info.dwFlags & MONITORINFOF_PRIMARY != 0)
    })
}

pub fn system_is_dark() -> bool {
    let (mut light, mut size) = (1u32, size_of::<u32>() as u32);
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        );
    }
    light == 0
}
