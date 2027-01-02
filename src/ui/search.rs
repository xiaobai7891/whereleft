//! The search box. A real Windows text box, so that input methods, selection and undo just work.
//!
//! It keeps the keyboard focus even while the user works in the list, and passes on the keys that belong
//! there. Letters therefore always reach the input method, including the very first one.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DeleteObject,
    GetDC, HBRUSH, HDC, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
};
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETMARGINS, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, VIRTUAL_KEY, VK_APPS, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F, VK_HOME,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

use super::files::{self, FileAction};
use super::layout::Rect;
use super::theme::{Rgb, Theme};

/// Sent to the parent when the user starts (`WPARAM` 1) or stops (0) typing a search.
pub const WM_TYPING: u32 = WM_APP + 2;
/// Offers the parent a key that means something for files, as in `WM_KEYDOWN`. It answers with 1 if it takes it.
pub const WM_SHORTCUT: u32 = WM_APP + 7;

/// The colours and the font of a text box, and what is in it as long as nothing is typed.
pub struct Look {
    text: COLORREF,
    muted: COLORREF,
    background: COLORREF,
    brush: HBRUSH,
    font: HFONT,
    placeholder: Vec<u16>,
}

impl Look {
    /// `size` is in physical pixels.
    pub fn new(theme: &Theme, background: Rgb, placeholder: &str, size: f32) -> Self {
        let background = color(background);
        let height = -size.round() as i32;
        let font = unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        Self {
            text: color(theme.text),
            muted: color(theme.muted),
            background,
            brush: unsafe { CreateSolidBrush(background) },
            font,
            placeholder: placeholder.encode_utf16().collect(),
        }
    }

    pub fn give_font(&self, hwnd: HWND) {
        set_font(hwnd, self.font);
    }

    /// The answer to `WM_CTLCOLOREDIT`.
    pub fn colors(&self, dc: HDC) -> LRESULT {
        unsafe {
            SetTextColor(dc, self.text);
            SetBkColor(dc, self.background);
        }
        LRESULT(self.brush.0 as isize)
    }

    /// The built-in placeholder has a fixed grey that is hard to read on a dark background.
    pub fn draw_placeholder(&self, hwnd: HWND) {
        unsafe {
            let dc = GetDC(Some(hwnd));
            let previous = SelectObject(dc, self.font.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, self.muted);
            let _ = TextOutW(dc, 1, 0, &self.placeholder);
            SelectObject(dc, previous);
            ReleaseDC(Some(hwnd), dc);
        }
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.font.into());
            let _ = DeleteObject(self.brush.into());
        }
    }
}

thread_local! {
    /// Kept apart from the application's state because the box asks for its colours at any time.
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
    /// An input method is showing unfinished text in the box, which does not count as its text yet.
    static COMPOSING: Cell<bool> = const { Cell::new(false) };
    /// The user is typing a search; otherwise they are in the list and there is no caret.
    static TYPING: Cell<bool> = const { Cell::new(false) };
    /// The parent has taken the last key. The character that follows it is not for the box either.
    static TAKEN: Cell<bool> = const { Cell::new(false) };
}

pub fn create(parent: HWND, instance: HINSTANCE) -> Result<HWND> {
    let hwnd = text_box(parent, instance)?;
    unsafe { SetWindowSubclass(hwnd, Some(subclass), 1, 0).ok()? };
    Ok(hwnd)
}

/// A text box without a frame, not visible yet.
pub fn text_box(parent: HWND, instance: HINSTANCE) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            None,
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance),
            None,
        )
    }
}

/// Tells the parent with `WM_TYPING`, so it must not be called while the application is borrowed.
pub fn set_typing(hwnd: HWND, typing: bool) {
    if TYPING.replace(typing) == typing {
        return;
    }
    unsafe {
        if GetFocus() == hwnd {
            let _ = if typing { ShowCaret(Some(hwnd)) } else { HideCaret(Some(hwnd)) };
        }
        if let Ok(parent) = GetParent(hwnd) {
            SendMessageW(parent, WM_TYPING, Some(WPARAM(typing as usize)), None);
        }
    }
}

pub fn typing() -> bool {
    TYPING.get()
}

/// `placeholder` is there as long as nothing is typed.
pub fn set_look(hwnd: HWND, theme: &Theme, placeholder: &str, scale: f32) {
    // the box still has the old font until it gets the new one
    let _old = LOOK.replace(Some(Look::new(theme, theme.field, placeholder, 14.0 * scale)));
    use_font(hwnd);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

/// Another page is on display, with another text in its box.
pub fn set_page(hwnd: HWND, placeholder: &str, text: &str) {
    LOOK.with_borrow_mut(|look| {
        if let Some(look) = look {
            look.placeholder = placeholder.encode_utf16().collect();
        }
    });
    if self::text(hwnd) == text {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, true);
        }
        return;
    }
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(text.len())), Some(LPARAM(text.len() as isize)));
    }
}

/// Gives any text box the look of the search box.
pub fn use_font(hwnd: HWND) {
    if let Some(font) = LOOK.with_borrow(|look| look.as_ref().map(|look| look.font)) {
        set_font(hwnd, font);
    }
}

fn set_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
        // setting a font brings the default margins back
        SendMessageW(hwnd, EM_SETMARGINS, Some(WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize)), None);
    }
}

pub fn place(hwnd: HWND, area: Rect, scale: f32) {
    let px = |v: f32| (v * scale).round() as i32;
    unsafe {
        let _ = MoveWindow(hwnd, px(area.x), px(area.y), px(area.w), px(area.h), true);
    }
}

pub fn text(hwnd: HWND) -> String {
    // one more for the zero at the end
    let mut buffer = vec![0u16; unsafe { GetWindowTextLengthW(hwnd) } as usize + 1];
    let length = unsafe { GetWindowTextW(hwnd, &mut buffer) } as usize;
    String::from_utf16_lossy(&buffer[..length])
}

/// The answer to `WM_CTLCOLOREDIT`.
pub fn colors(dc: HDC) -> LRESULT {
    LOOK.with_borrow(|look| look.as_ref().map(|look| look.colors(dc))).unwrap_or_default()
}

/// Whether some of the text is selected.
pub fn has_selection(hwnd: HWND) -> bool {
    let (mut start, mut end) = (0u32, 0u32);
    let (from, to) = (WPARAM(&raw mut start as usize), LPARAM(&raw mut end as isize));
    unsafe { SendMessageW(hwnd, EM_GETSEL, Some(from), Some(to)) };
    start != end
}

fn color(Rgb(rgb): Rgb) -> COLORREF {
    COLORREF((rgb & 0xff) << 16 | rgb & 0xff00 | rgb >> 16)
}

extern "system" fn subclass(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        match message {
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(w.0 as u16);
                let for_parent = match key {
                    VK_ESCAPE | VK_TAB | VK_RETURN | VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => true,
                    VK_SPACE | VK_HOME | VK_END => !typing(),
                    VK_F => GetKeyState(VK_CONTROL.0 as i32) < 0,
                    _ => false,
                };
                if for_parent {
                    if let Ok(parent) = GetParent(hwnd) {
                        SendMessageW(parent, message, Some(w), Some(l));
                    }
                    return LRESULT(0);
                }
                // set before anything opens that would let the character through
                TAKEN.set(true);
                let is_taken = is_free(hwnd, key) && offer(hwnd, key, l);
                TAKEN.set(is_taken);
                if is_taken {
                    return LRESULT(0);
                }
            }
            WM_SYSKEYDOWN if w.0 == VK_RETURN.0 as usize => {
                // or Windows would open the menu of the window once Alt is released
                let result = DefSubclassProc(hwnd, message, w, l);
                offer(hwnd, VK_RETURN, l);
                return result;
            }
            WM_SYSCHAR if w.0 == 0x0d => return LRESULT(0),
            WM_SYSKEYDOWN if w.0 == VK_DOWN.0 as usize && offer(hwnd, VK_DOWN, l) => return LRESULT(0),
            // by the keyboard; there is a menu of the box as well
            WM_CONTEXTMENU if l.0 == -1 && !typing() && offer(hwnd, VK_APPS, LPARAM(0)) => {
                return LRESULT(0);
            }
            WM_CHAR if TAKEN.get() => return LRESULT(0),
            // the characters of keys handled above; the box would beep or insert a space
            WM_CHAR if matches!(w.0, 0x06 | 0x09 | 0x0a | 0x0d | 0x1b) => return LRESULT(0),
            WM_CHAR if w.0 == 0x20 && !typing() => return LRESULT(0),
            WM_LBUTTONDOWN => set_typing(hwnd, true),
            WM_SETFOCUS => {
                let result = DefSubclassProc(hwnd, message, w, l);
                if !typing() {
                    let _ = HideCaret(Some(hwnd));
                }
                return result;
            }
            WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
                COMPOSING.set(message == WM_IME_STARTCOMPOSITION);
                set_typing(hwnd, true);
                let _ = InvalidateRect(Some(hwnd), None, true);
            }
            WM_PAINT => {
                let result = DefSubclassProc(hwnd, message, w, l);
                if GetWindowTextLengthW(hwnd) == 0 && !COMPOSING.get() {
                    LOOK.with_borrow(|look| {
                        look.as_ref().inspect(|look| look.draw_placeholder(hwnd)).is_some()
                    });
                }
                return result;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, w, l)
    }
}

fn offer(hwnd: HWND, key: VIRTUAL_KEY, l: LPARAM) -> bool {
    let answer = unsafe {
        GetParent(hwnd).map(|parent| SendMessageW(parent, WM_SHORTCUT, Some(WPARAM(key.0.into())), Some(l)))
    };
    answer.is_ok_and(|answer| answer.0 == 1)
}

/// Whether the box has no use for a key that means something for files.
fn is_free(hwnd: HWND, key: VIRTUAL_KEY) -> bool {
    match files::pressed(key) {
        Some(FileAction::Copy) => !typing() || !has_selection(hwnd),
        Some(FileAction::SelectAll | FileAction::Delete) => !typing(),
        // it opens a menu when it is released
        Some(FileAction::Menu) | None => false,
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_a_long_text_is_read() {
        // never on the screen
        let hwnd = text_box(HWND_MESSAGE, HINSTANCE::default()).unwrap();
        let [short, full, long] = [511, 512, 5_000].map(|length| "a".repeat(length));
        let halved = format!("{short}😀");
        for typed in [String::new(), short, full, long, halved] {
            unsafe { SetWindowTextW(hwnd, &HSTRING::from(&typed)) }.unwrap();
            let read = text(hwnd);
            assert!(read == typed, "{} of {} bytes were read", read.len(), typed.len());
        }
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }
}
