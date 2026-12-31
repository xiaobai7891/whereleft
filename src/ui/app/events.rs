//! Messages from Windows.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, HDC, PAINTSTRUCT, ScreenToClient, UpdateWindow};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F, VK_F11, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{NIN_SELECT, NINF_KEY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::commands::tray_menu;
use super::drawing::load_logo;
use super::full::{fit_full, leave_full, toggle_full};
use super::newcomers::welcome;
use super::quick_window::{search_in, toggle_quick};
use super::reminders::{add_to_tray, remind};
use super::{
    App, Chrome, ENTRIES_TIMER, FIND_IN, HOTKEY_TIMER, Page, REMINDER_TIMER, SAVE_TIMER, TASKBAR_CREATED,
    TERMINALS_TIMER, WM_ARRIVED, WM_FOCUSED, WM_WAKE, act, act_in, apply_look, finish_note, fit_quick, focus,
    go_to_session, hide, place_guests, place_note, place_search, refresh_look, show, switch_to, with,
};
use crate::finder;
use crate::recording::Order;
use crate::searching::folder;
use crate::snap;
use crate::ui::list::{ListKey, ROW};
use crate::ui::note::WM_NOTE_DONE;
use crate::ui::page::{Mouse, Pointer};
use crate::ui::system::{border, high, low, scale_of, track_leaving, window_size, work_areas};
use crate::ui::toast::WM_TOAST;
use crate::ui::tray::{self, WM_TRAY};
use crate::ui::worker::WM_NEWS;
use crate::ui::{files, layout, quick, search};
use crate::win::{drop, embed, instance, presence, wheel, window};

/// So close to the edge of the screen the window goes there by itself.
const SNAP: f32 = 16.0;
/// `MK_LBUTTON`: the left button is down while the mouse moves.
const LEFT_BUTTON: usize = 1;
/// The tray icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

pub(super) extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(App::paint);
                let _ = EndPaint(hwnd, &ps);
                place_guests();
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE if w.0 == SIZE_MINIMIZED as usize => {
                with(App::follow_use);
            }
            WM_SIZE => {
                with(|app| {
                    app.resized();
                    app.follow_use();
                });
                place_search();
                fit_full(hwnd);
            }
            // Windows has keys that take it to another screen
            WM_MOVE => fit_full(hwnd),
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                fit_full(hwnd);
                with(|app| {
                    app.resized();
                    app.logo = load_logo(app.scale);
                    // they are needed in another size
                    app.icons_loaded = None;
                    app.refresh();
                });
                apply_look();
            }
            WM_DISPLAYCHANGE => fit_full(hwnd),
            WM_GETMINMAXINFO => {
                let (width, height) = window_size(layout::MIN_SIZE, Some(hwnd));
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: width, y: height };
            }
            WM_MOVING => {
                with(|app| app.snap(&mut *(l.0 as *mut RECT)));
                return LRESULT(1);
            }
            WM_EXITSIZEMOVE => {
                with(|app| {
                    app.grip = None;
                    app.save_position();
                });
            }
            WM_SETTINGCHANGE => {
                refresh_look();
            }
            WM_ACTIVATE => {
                let result = DefWindowProcW(hwnd, message, w, l);
                let how = w.0 as u16 as u32;
                with(|app| app.follow_wheel(how != WA_INACTIVE));
                if how == WA_CLICKACTIVE {
                    wheel::clicked_at_pointer();
                }
                if how != WA_INACTIVE {
                    with(App::refresh);
                    focus(hwnd);
                } else if let Some(id) = embed::focused() {
                    // it gets the keyboard back next time
                    with(|app| app.overview.select(id));
                }
                return result;
            }
            WM_QUERYENDSESSION => {
                // Windows only asks windows on the desktop whether they are ready
                with(|app| {
                    app.ending = true;
                    app.save_entries_now();
                });
                embed::release_all();
                return DefWindowProcW(hwnd, message, w, l);
            }
            WM_ENDSESSION if w.0 == 0 => {
                with(|app| {
                    app.ending = false;
                    app.redraw();
                });
            }
            WM_TIMER if w.0 == TERMINALS_TIMER => {
                let wanted = with(|app| {
                    let in_sight = match app.page {
                        Page::Overview => !IsIconic(hwnd).as_bool(),
                        // it is looked at again whenever the window comes to the front
                        _ => GetForegroundWindow() == hwnd,
                    };
                    let wanted = matches!(app.page, Page::Overview | Page::Recent);
                    if wanted && in_sight {
                        app.look_for_terminals();
                    }
                    wanted
                });
                if wanted == Some(false) {
                    let _ = KillTimer(Some(hwnd), TERMINALS_TIMER);
                }
            }
            WM_TIMER if w.0 == REMINDER_TIMER => remind(hwnd),
            WM_TIMER if w.0 == HOTKEY_TIMER => {
                if !presence::is_fullscreen() {
                    let _ = KillTimer(Some(hwnd), HOTKEY_TIMER);
                    with(App::follow_hotkey);
                }
            }
            WM_HOTKEY => toggle_quick(hwnd),
            WM_TIMER if w.0 == ENTRIES_TIMER => {
                let _ = KillTimer(Some(hwnd), ENTRIES_TIMER);
                with(App::save_entries_now);
            }
            WM_TIMER if w.0 == SAVE_TIMER => {
                let _ = KillTimer(Some(hwnd), SAVE_TIMER);
                with(|app| {
                    // it may have worked in the meantime
                    if app.unsaved {
                        app.save_config();
                    }
                });
            }
            WM_TIMER => {
                with(|app| {
                    if app.page == Page::Restore {
                        app.plan();
                    }
                    app.redraw();
                });
            }
            WM_NEWS => {
                if with(App::receive) == Some(true) {
                    switch_to(Page::Restore);
                    show(hwnd);
                }
                // its row may have moved
                place_note();
                remind(hwnd);
                fit_quick();
                if let Some(id) = with(App::newcomer).flatten() {
                    welcome(hwnd, id);
                }
                if let Some((page, key)) = with(|app| app.waiting.take()).flatten() {
                    let place = if page == Page::Quick { quick::window() } else { Some(hwnd) };
                    if let Some(place) = place {
                        act_in(place, |app| app.on_page(page, |page, f, cx| page.key(key, f, cx)));
                    }
                }
            }
            WM_TOAST => {
                let process = with(|app| {
                    let process = app.listed.iter().find(|process| process.pid as usize == w.0).copied();
                    app.listed.retain(|listed| Some(*listed) != process);
                    process
                });
                if let Some(process) = process.flatten() {
                    go_to_session(hwnd, process);
                    remind(hwnd);
                }
            }
            WM_NOTE_DONE => finish_note(w.0 != 0),
            WM_CTLCOLOREDIT => return search::colors(HDC(w.0 as _)),
            WM_COMMAND
                if (w.0 >> 16) as u32 == EN_CHANGE && with(|app| app.search) == Some(HWND(l.0 as _)) =>
            {
                let query = search::text(HWND(l.0 as _));
                // the text can also be there because the page has changed
                if with(|app| app.query() != query) == Some(true) {
                    act(|app| app.set_query(query));
                    search::set_typing(HWND(l.0 as _), true);
                }
            }
            search::WM_TYPING => {
                with(|app| {
                    (app.recent.typing, app.find.typing) = (w.0 != 0, w.0 != 0);
                    app.redraw();
                });
            }
            // bit 30: the key was down already
            WM_KEYDOWN => key_down(VIRTUAL_KEY(w.0 as u16), l.0 & (1 << 30) != 0),
            search::WM_SHORTCUT => {
                let has_files = with(|app| app.page) == Some(Page::Find);
                let Some(action) = files::pressed(VIRTUAL_KEY(w.0 as u16)).filter(|_| has_files) else {
                    return LRESULT(0);
                };
                if l.0 & (1 << 30) == 0 {
                    act(|app| app.with_page(|page, f, cx| page.act(action, f, cx)));
                }
                return LRESULT(1);
            }

            WM_NCCALCSIZE if w.0 != 0 => {
                // keep the system's borders on the other sides, give the title bar's space to us
                let area = &raw mut (*(l.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                let top = (*area).top;
                let result = DefWindowProcW(hwnd, message, w, l);
                // a maximized window hangs over the screen by the width of its border
                (*area).top = if IsZoomed(hwnd).as_bool() { top + border(hwnd) } else { top };
                return result;
            }
            WM_NCHITTEST => return hit_test(hwnd, l),
            WM_NCACTIVATE => {
                with(|app| {
                    app.active = w.0 != 0;
                    app.redraw();
                });
                // -1: do not draw the classic title bar over ours
                return DefWindowProcW(hwnd, message, w, LPARAM(-1));
            }
            WM_NCMOUSEMOVE => {
                track_leaving(hwnd, TME_LEAVE | TME_NONCLIENT);
                with(|app| app.set_hover(caption_button(w)));
                return DefWindowProcW(hwnd, message, w, l);
            }
            WM_NCMOUSELEAVE => {
                with(|app| {
                    app.pressed = None;
                    app.set_hover(None);
                });
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if caption_button(w).is_some() => {
                with(|app| app.pressed = caption_button(w));
            }
            WM_NCLBUTTONUP if caption_button(w).is_some() => {
                let clicked =
                    with(|app| app.pressed.take()).flatten().filter(|p| Some(*p) == caption_button(w));
                match clicked {
                    Some(Chrome::Minimize) => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    Some(Chrome::Maximize) => {
                        let zoomed = IsZoomed(hwnd).as_bool();
                        let _ = ShowWindow(hwnd, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                    Some(Chrome::Close) => {
                        SendMessageW(hwnd, WM_CLOSE, None, None);
                    }
                    _ => {}
                }
            }

            WM_MOUSEMOVE => {
                track_leaving(hwnd, TME_LEAVE);
                let is_up = w.0 & LEFT_BUTTON == 0;
                if is_up && with(|app| std::mem::take(&mut app.mouse_down)) == Some(true) {
                    act(|app| app.mouse(Mouse::Lost));
                }
                act(|app| app.mouse(Mouse::Move(low(l) as f32 / app.scale, high(l) as f32 / app.scale)));
            }
            WM_MOUSELEAVE => act(|app| app.mouse(Mouse::Leave)),
            WM_SETCURSOR if HWND(w.0 as _) == hwnd && low(l) as u32 == HTCLIENT => {
                let shape = match with(|app| app.with_page(|page, _, _| page.pointer())) {
                    Some(Pointer::SizeAcross) => IDC_SIZEWE,
                    Some(Pointer::SizeDown) => IDC_SIZENS,
                    Some(Pointer::SizeBoth) => IDC_SIZEALL,
                    _ => return DefWindowProcW(hwnd, message, w, l),
                };
                if let Ok(cursor) = LoadCursorW(None, shape) {
                    SetCursor(Some(cursor));
                }
                return LRESULT(1);
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                if let Some(id) = embed::focused() {
                    with(|app| app.overview.select(id));
                }
                focus(hwnd);
                if let Some(search) = with(|app| app.search) {
                    search::set_typing(search, false);
                }
                SetCapture(hwnd);
                act(|app| {
                    app.mouse_down = true;
                    let (x, y) = (low(l) as f32 / app.scale, high(l) as f32 / app.scale);
                    app.mouse(if message == WM_LBUTTONDOWN { Mouse::Down(x, y) } else { Mouse::Double(x, y) })
                });
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                act(|app| {
                    app.mouse_down = false;
                    app.mouse(Mouse::Up)
                });
                if with(|app| app.page) == Some(Page::Overview)
                    && !embed::guests().is_empty()
                    && GetForegroundWindow() == hwnd
                {
                    // another terminal may be the one to work in now, once it is in its place
                    let _ = UpdateWindow(hwnd);
                    focus(hwnd);
                }
            }
            WM_RBUTTONUP => {
                focus(hwnd);
                if let Some(search) = with(|app| app.search) {
                    search::set_typing(search, false);
                }
                act(|app| app.mouse(Mouse::Right(low(l) as f32 / app.scale, high(l) as f32 / app.scale)));
            }
            WM_MOUSEWHEEL => {
                let notches = (w.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                act(|app| app.mouse(Mouse::Wheel(-notches * 3.0 * ROW)));
            }

            WM_CLOSE => {
                with(App::save_position);
                if with(|app| app.demo) == Some(true) {
                    let _ = DestroyWindow(hwnd);
                } else {
                    hide(hwnd);
                }
            }
            WM_WTSSESSION_CHANGE => {
                with(|app| match w.0 as u32 {
                    WTS_SESSION_LOCK => app.tell_recording(Order::Locked),
                    WTS_SESSION_UNLOCK => {
                        app.tell_recording(Order::Unlocked);
                        if app.popup_waiting {
                            app.plan();
                        }
                        // drawings made behind the lock screen can get lost
                        app.redraw();
                    }
                    _ => {}
                });
            }
            WM_DEVICECHANGE if matches!(w.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) => {
                with(|app| app.tell_finder(finder::Order::Drives));
            }
            WM_WAKE => show(hwnd),
            WM_ARRIVED => {
                with(|app| app.has_arrived(w.0 as isize));
            }
            WM_FOCUSED => {
                if let Some(id) = embed::focused() {
                    with(|app| {
                        app.overview.select(id);
                        app.redraw();
                    });
                }
            }
            WM_COPYDATA => {
                let Some(folder) = instance::told(l, FIND_IN).and_then(|text| folder(&text)) else {
                    return LRESULT(0);
                };
                search_in(hwnd, folder);
                return LRESULT(1);
            }
            WM_TRAY => match l.0 as u16 as u32 {
                NIN_SELECT | NIN_KEYSELECT => show(hwnd),
                WM_CONTEXTMENU => tray_menu(hwnd),
                _ => {}
            },
            _ if message == TASKBAR_CREATED.get() && message != 0 => add_to_tray(hwnd),
            WM_DESTROY => {
                drop::refuse(hwnd);
                embed::release_all();
                tray::remove(hwnd);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}

/// `repeated`: the key is being held down. That moves through the list but opens nothing twice.
fn list_key(key: VIRTUAL_KEY, ctrl: bool, repeated: bool) -> Option<ListKey> {
    Some(match key {
        VK_SPACE | VK_RETURN if repeated => return None,
        VK_UP => ListKey::Up,
        VK_DOWN => ListKey::Down,
        VK_LEFT => ListKey::Left,
        VK_RIGHT => ListKey::Right,
        VK_PRIOR => ListKey::PageUp,
        VK_NEXT => ListKey::PageDown,
        VK_HOME => ListKey::Home,
        VK_END => ListKey::End,
        VK_SPACE => ListKey::Space,
        VK_RETURN if ctrl => ListKey::CtrlEnter,
        VK_RETURN => ListKey::Enter,
        _ => return None,
    })
}

fn key_down(key: VIRTUAL_KEY, repeated: bool) {
    let Some((hwnd, search, page)) = with(|app| (app.hwnd, app.search, app.page)) else { return };
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let has_search = matches!(page, Page::Recent | Page::Find);
    match key {
        VK_TAB if has_search => return search::set_typing(search, !search::typing()),
        VK_F11 if page == Page::Overview && !repeated => return toggle_full(hwnd),
        VK_ESCAPE if page == Page::Overview => return leave_full(hwnd),
        VK_F if ctrl && has_search => return search::set_typing(search, true),
        VK_ESCAPE if has_search => {
            unsafe {
                let _ = SetWindowTextW(search, w!(""));
            }
            // there is nothing on the other page before something is typed
            return search::set_typing(search, page == Page::Find);
        }
        _ => {}
    }
    let Some(key_for_list) = list_key(key, ctrl, repeated) else { return };
    if !matches!(key_for_list, ListKey::Enter | ListKey::CtrlEnter) {
        search::set_typing(search, false);
    }
    act(|app| app.with_page(|page, f, cx| page.key(key_for_list, f, cx)));
}

fn hit_test(hwnd: HWND, l: LPARAM) -> LRESULT {
    unsafe {
        let system = DefWindowProcW(hwnd, WM_NCHITTEST, WPARAM(0), l);
        // without a frame it fills the screen
        if system.0 != HTCLIENT as isize || !window::has_frame(hwnd.0 as isize) {
            return system;
        }
        let mut point = POINT { x: low(l), y: high(l) };
        let mut client = RECT::default();
        let _ = ScreenToClient(hwnd, &mut point);
        let _ = GetClientRect(hwnd, &mut client);
        let border = border(hwnd);
        let code = if point.y < border && !IsZoomed(hwnd).as_bool() {
            match point.x {
                x if x < border => HTTOPLEFT,
                x if x >= client.right - border => HTTOPRIGHT,
                _ => HTTOP,
            }
        } else {
            let scale = scale_of(hwnd);
            let (x, y) = (point.x as f32 / scale, point.y as f32 / scale);
            let f = layout::frame(client.right as f32 / scale, client.bottom as f32 / scale, false);
            match f.buttons.iter().position(|button| button.contains(x, y)) {
                Some(i) => [HTMINBUTTON, HTMAXBUTTON, HTCLOSE][i],
                None if f.caption.contains(x, y) => HTCAPTION,
                None => HTCLIENT,
            }
        };
        LRESULT(code as isize)
    }
}

/// The title bar button a non-client mouse message is about.
fn caption_button(w: WPARAM) -> Option<Chrome> {
    match w.0 as u32 {
        HTMINBUTTON => Some(Chrome::Minimize),
        HTMAXBUTTON => Some(Chrome::Maximize),
        HTCLOSE => Some(Chrome::Close),
        _ => None,
    }
}

impl App {
    /// `place` is where the window is about to be moved to.
    fn snap(&mut self, place: &mut RECT) {
        let mut pointer = POINT::default();
        if unsafe { GetCursorPos(&mut pointer) }.is_err() {
            return;
        }
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        // Windows goes on from where the edge holds the window, but the pointer says when to let go
        let grip = self.grip.unwrap_or((pointer.x - place.left, pointer.y - place.top));
        let (x, y) = (pointer.x - grip.0, pointer.y - grip.1);
        let (outer, frame) = window::bounds(self.hwnd);
        let (left, top) = (frame.left - outer.left, frame.top - outer.top);
        let (right, bottom) = (outer.right - frame.right, outer.bottom - frame.bottom);
        let visible = [x + left, y + top, width - left - right, height - top - bottom];
        let by = snap::pull(visible, &work_areas(), (SNAP * self.scale).round() as i32);
        self.grip = (by != (0, 0)).then_some(grip);
        let (x, y) = (x + by.0, y + by.1);
        *place = RECT { left: x, top: y, right: x + width, bottom: y + height };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_a_key_down_moves_but_does_not_open_or_tick_again() {
        assert_eq!(list_key(VK_RETURN, false, false), Some(ListKey::Enter));
        assert_eq!(list_key(VK_RETURN, true, false), Some(ListKey::CtrlEnter));
        assert_eq!(list_key(VK_SPACE, false, false), Some(ListKey::Space));
        for key in [VK_RETURN, VK_SPACE] {
            assert_eq!(list_key(key, false, true), None);
        }
        assert_eq!(list_key(VK_DOWN, false, true), Some(ListKey::Down));
        assert_eq!(list_key(VK_TAB, false, false), None);
    }
}
