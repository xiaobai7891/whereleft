//! The small search window. It comes up over everything else and is gone as soon as the user does something else.

use std::cell::RefCell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, HDC, InvalidateRect, MONITOR_DEFAULTTONEAREST, MonitorFromPoint, PAINTSTRUCT,
    RDW_ALLCHILDREN, RDW_UPDATENOW, RedrawWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Error, PCWSTR, Result, w};

use super::app;
use super::draw::Canvas;
use super::files::{self, FileAction};
use super::list::ListKey;
use super::page::Mouse;
use super::quick_page::{self, WIDTH, text_area};
use super::search::{self, Look};
use super::system::{high, low, scale_of, screen, track_leaving};
use super::theme::Theme;
use crate::panel::{Area, Screen};

const CLASS: PCWSTR = w!("whereleft.quick");
const TIMER: usize = 1;
/// What was opened has so much time to come to the front.
const PATIENCE_MS: u32 = 2_000;
/// Another window has the keyboard now.
const WM_LEFT: u32 = WM_APP;
/// There is something to read in it.
const WM_TELL: u32 = WM_APP + 1;

struct Quick {
    hwnd: HWND,
    edit: HWND,
    look: Look,
    canvas: Option<Canvas>,
    screen: Screen,
    /// What had the keyboard before.
    front: HWND,
    /// Where the mouse pointer was when the window came up under it. It does not mean anything there.
    pointer: Option<POINT>,
    /// Nobody can see it any more. It is only still there because it has the right to bring another program to
    /// the front.
    is_cloaked: bool,
    /// An input method is showing unfinished text in the box.
    is_composing: bool,
    /// The character that follows the last key is not for the box.
    is_taken: bool,
    mouse_down: bool,
}

thread_local! {
    static QUICK: RefCell<Option<Quick>> = const { RefCell::new(None) };
}

impl Quick {
    /// The mouse has not been moved since the window came up.
    fn is_untouched(&mut self) -> bool {
        let now = pointer();
        self.pointer.take_if(|before| *before != now);
        self.pointer.is_some()
    }
}

fn with<R>(f: impl FnOnce(&mut Quick) -> R) -> Option<R> {
    QUICK.with(|quick| quick.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn window() -> Option<HWND> {
    with(|quick| quick.hwnd)
}

/// This is its window.
pub fn is(hwnd: HWND) -> bool {
    window() == Some(hwnd)
}

/// Whether the user can see it.
pub fn is_open() -> bool {
    with(|quick| !quick.is_cloaked) == Some(true)
}

/// The screen with the mouse pointer.
pub fn screen_in_use() -> Option<Screen> {
    screen(unsafe { MonitorFromPoint(pointer(), MONITOR_DEFAULTTONEAREST) }).map(|(screen, _)| screen)
}

fn pointer() -> POINT {
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
    }
    at
}

/// Must not be called while the application's state is borrowed. `height` is that of its content.
pub fn open(screen: Screen, height: f32, theme: &Theme, placeholder: &str) -> Result<()> {
    close(false);
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let front = GetForegroundWindow();
        let place @ [x, y, w, h] = quick_page::place(&screen, height);
        let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let name = w!("whereleft");
        let shape = WS_POPUP | WS_CLIPCHILDREN;
        // without an owner, or it would disappear together with the main window
        let hwnd = CreateWindowExW(style, CLASS, name, shape, x, y, w, h, None, None, Some(instance), None)?;
        let failed = |error: Error| {
            let _ = DestroyWindow(hwnd);
            error
        };
        let edit = search::text_box(hwnd, instance).map_err(failed)?;
        SetWindowSubclass(edit, Some(subclass), 1, 0).ok().map_err(failed)?;
        let look = Look::new(theme, theme.bg, placeholder, 18.0 * screen.scale);
        look.give_font(edit);
        QUICK.set(Some(Quick {
            hwnd,
            edit,
            look,
            canvas: None,
            screen,
            front,
            pointer: Some(pointer()),
            is_cloaked: false,
            is_composing: false,
            is_taken: false,
            mouse_down: false,
        }));
        search::place(edit, text_area(WIDTH), screen.scale);
        let _ = ShowWindow(edit, SW_SHOWNA);
        // only since Windows 11
        set_attribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
        // so that it never flashes white
        set_attribute(hwnd, DWMWA_CLOAK, 1);
        put(hwnd, place, SWP_SHOWWINDOW);
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
        set_attribute(hwnd, DWMWA_CLOAK, 0);
    }
    Ok(())
}

fn set_attribute(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: i32) {
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), size_of::<i32>() as u32);
    }
}

fn put(hwnd: HWND, [x, y, w, h]: Area, flags: SET_WINDOW_POS_FLAGS) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
    }
}

/// `goes_back`: to the program that was used before. Must not be called while the application's state is borrowed.
pub fn close(goes_back: bool) {
    // destroying the window sends messages to it
    let Some(quick) = QUICK.take() else { return };
    unsafe {
        if goes_back && GetForegroundWindow() == quick.hwnd {
            let _ = SetForegroundWindow(quick.front);
        }
        let _ = DestroyWindow(quick.hwnd);
    }
}

/// Something is about to be opened from it. Windows only lets a program come to the front if it was started from
/// there, so the window must not lose the keyboard yet.
pub fn vanish() {
    let hwnd = with(|quick| {
        quick.is_cloaked = true;
        quick.hwnd
    });
    if let Some(hwnd) = hwnd {
        set_attribute(hwnd, DWMWA_CLOAK, 1);
        unsafe {
            SetTimer(Some(hwnd), TIMER, PATIENCE_MS, None);
        }
    }
}

/// There is something to read in it. Returns whether it is still there.
pub fn come_back() -> bool {
    let hwnd = window();
    if let Some(hwnd) = hwnd {
        // the application's state is borrowed
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_TELL, WPARAM(0), LPARAM(0));
        }
    }
    hwnd.is_some()
}

/// Its content is so high now.
pub fn fit(height: f32) {
    let Some((hwnd, place)) = with(|quick| (quick.hwnd, quick_page::place(&quick.screen, height))) else {
        return;
    };
    let mut now = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut now);
    }
    if now.bottom - now.top != place[3] {
        put(hwnd, place, SWP_NOACTIVATE);
    }
}

pub fn redraw() {
    if let Some(hwnd) = window() {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let position = || (low(l) as f32 / scale_of(hwnd), high(l) as f32 / scale_of(hwnd));
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let canvas = with(|quick| quick.canvas.take()).flatten();
                let canvas = app::paint_quick(hwnd, canvas);
                with(|quick| quick.canvas = canvas);
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_CTLCOLOREDIT => {
                return with(|quick| quick.look.colors(HDC(w.0 as _))).unwrap_or_default();
            }
            WM_COMMAND if (w.0 >> 16) as u32 == EN_CHANGE => {
                app::on_quick_typed(hwnd, search::text(HWND(l.0 as _)));
            }
            WM_SETFOCUS => {
                if let Some(edit) = with(|quick| quick.edit) {
                    let _ = SetFocus(Some(edit));
                }
            }
            WM_ACTIVATE if w.0 as u16 as u32 == WA_INACTIVE => {
                // it cannot be destroyed right now
                let _ = PostMessageW(Some(hwnd), WM_LEFT, WPARAM(0), LPARAM(0));
            }
            WM_LEFT if GetForegroundWindow() != hwnd => app::close_quick(false),
            WM_TELL => {
                let _ = KillTimer(Some(hwnd), TIMER);
                with(|quick| quick.is_cloaked = false);
                set_attribute(hwnd, DWMWA_CLOAK, 0);
                redraw();
            }
            WM_TIMER | WM_CLOSE => {
                let _ = KillTimer(Some(hwnd), TIMER);
                app::close_quick(true);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            WM_SIZE => {
                with(|quick| {
                    let resized =
                        quick.canvas.as_mut().map(|canvas| canvas.resize(hwnd, scale_of(hwnd)).is_ok());
                    if resized == Some(false) {
                        quick.canvas = None;
                    }
                });
                redraw();
            }

            WM_MOUSEMOVE if with(Quick::is_untouched) == Some(true) => {}
            WM_MOUSEMOVE => {
                track_leaving(hwnd, TME_LEAVE);
                const LEFT_BUTTON: usize = 1;
                let is_up = w.0 & LEFT_BUTTON == 0;
                if is_up && with(|quick| std::mem::take(&mut quick.mouse_down)) == Some(true) {
                    app::on_quick_mouse(hwnd, Mouse::Lost);
                }
                let (x, y) = position();
                app::on_quick_mouse(hwnd, Mouse::Move(x, y));
            }
            WM_MOUSELEAVE => app::on_quick_mouse(hwnd, Mouse::Leave),
            WM_LBUTTONDOWN => {
                SetCapture(hwnd);
                with(|quick| quick.mouse_down = true);
                let (x, y) = position();
                app::on_quick_mouse(hwnd, Mouse::Down(x, y));
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                with(|quick| quick.mouse_down = false);
                app::on_quick_mouse(hwnd, Mouse::Up);
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}

/// What a key means here. The box has the others.
enum Meaning {
    Close,
    ShowPage,
    List(ListKey),
    Act(FileAction),
}

/// `has_selection`: some of the text in the box is selected.
fn meaning(key: VIRTUAL_KEY, ctrl: bool, action: Option<FileAction>, has_selection: bool) -> Option<Meaning> {
    Some(match (key, action) {
        (VK_ESCAPE, _) => Meaning::Close,
        (VK_TAB, _) => Meaning::ShowPage,
        (VK_UP, _) => Meaning::List(ListKey::Up),
        (VK_DOWN, _) => Meaning::List(ListKey::Down),
        (VK_PRIOR, _) => Meaning::List(ListKey::PageUp),
        (VK_NEXT, _) => Meaning::List(ListKey::PageDown),
        (VK_RETURN, _) => Meaning::List(if ctrl { ListKey::CtrlEnter } else { ListKey::Enter }),
        (_, Some(FileAction::Copy)) if has_selection => return None,
        (_, Some(action @ (FileAction::Terminal | FileAction::Copy | FileAction::CopyPath))) => {
            Meaning::Act(action)
        }
        _ => return None,
    })
}

extern "system" fn subclass(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        match message {
            // they are meant for what is being opened
            WM_KEYDOWN | WM_CHAR if !is_open() => return LRESULT(0),
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(w.0 as u16);
                let ctrl = GetKeyState(VK_CONTROL.0.into()) < 0;
                let meaning = meaning(key, ctrl, files::pressed(key), search::has_selection(hwnd));
                with(|quick| quick.is_taken = meaning.is_some());
                let (Some(meaning), Some(window)) = (meaning, window()) else {
                    return DefSubclassProc(hwnd, message, w, l);
                };
                // bit 30: the key was down already
                let is_repeated = l.0 & (1 << 30) != 0;
                match meaning {
                    Meaning::Close => app::close_quick(true),
                    Meaning::ShowPage => app::show_quick_in_page(window),
                    Meaning::List(ListKey::Enter | ListKey::CtrlEnter) | Meaning::Act(_) if is_repeated => {}
                    Meaning::List(key) => app::on_quick_key(window, key),
                    Meaning::Act(action) => app::on_quick_action(window, action),
                }
                return LRESULT(0);
            }
            // the box would beep
            WM_CHAR if with(|quick| quick.is_taken) == Some(true) => return LRESULT(0),
            WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
                with(|quick| quick.is_composing = message == WM_IME_STARTCOMPOSITION);
                let _ = InvalidateRect(Some(hwnd), None, true);
            }
            WM_PAINT => {
                let result = DefSubclassProc(hwnd, message, w, l);
                if GetWindowTextLengthW(hwnd) == 0 {
                    with(|quick| {
                        if !quick.is_composing {
                            quick.look.draw_placeholder(hwnd);
                        }
                    });
                }
                return result;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, w, l)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_DELETE, VK_F2, VK_HOME, VK_T};

    use super::*;

    #[test]
    fn the_box_keeps_the_keys_that_change_its_text() {
        let is_taken = |key, action, has_selection| meaning(key, true, action, has_selection).is_some();
        assert!(is_taken(VK_T, Some(FileAction::Terminal), true));
        assert!(is_taken(VK_C, Some(FileAction::Copy), false));
        assert!(!is_taken(VK_C, Some(FileAction::Copy), true));
        assert!(!is_taken(VK_DELETE, Some(FileAction::Delete), false));
        assert!(!is_taken(VK_F2, Some(FileAction::Rename), false));
        assert!(!is_taken(VK_HOME, None, false));
        assert!(matches!(meaning(VK_RETURN, true, None, false), Some(Meaning::List(ListKey::CtrlEnter))));
        assert!(matches!(meaning(VK_RETURN, false, None, false), Some(Meaning::List(ListKey::Enter))));
    }
}
