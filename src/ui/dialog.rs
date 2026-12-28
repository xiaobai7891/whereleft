//! A question on top of the window, optionally with a line of text to edit.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, HDC, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_UPDATENOW, RedrawWindow, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, SetFocus, VIRTUAL_KEY, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::{CONTROL, Rect};
use super::search;
use super::system::{high, low, scale_of};
use super::theme::Theme;
use super::widgets::{self, Hits};
use crate::win::hotkey;

const CLASS: PCWSTR = w!("whereleft.dialog");
const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
const LINE: f32 = 22.0;

#[derive(Clone, Default)]
pub struct Dialog {
    pub title: String,
    /// One entry per line.
    pub text: Vec<String>,
    /// Asks for a line of text, starting with this one.
    pub input: Option<String>,
    /// So much at its end is not selected, in UTF-16.
    pub input_end: usize,
    /// The text is the name of the keys that are pressed.
    pub records_keys: bool,
    pub ok: String,
    pub cancel: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Ok,
    Cancel,
}

struct State {
    dialog: Dialog,
    theme: &'static Theme,
    fonts: Rc<Fonts>,
    canvas: Option<Canvas>,
    scale: f32,
    hits: Hits<Answer>,
    answer: Option<Answer>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|state| state.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Dialog {
    fn input_area(&self) -> Rect {
        let y = PADDING + 24.0 + self.text.len() as f32 * LINE + 12.0;
        Rect::new(PADDING, y, WIDTH - 2.0 * PADDING, CONTROL)
    }

    fn height(&self) -> f32 {
        let above = if self.input.is_some() { self.input_area().bottom() } else { self.input_area().y };
        above + 20.0 + CONTROL + PADDING
    }
}

impl State {
    fn paint(&mut self, hwnd: HWND) {
        let canvas = match self.canvas.take() {
            Some(canvas) => Ok(canvas),
            None => Canvas::new(&self.fonts, hwnd, self.scale),
        };
        if let Ok(canvas) = canvas
            && canvas.paint(self.theme.bg, |c| self.draw(c)).is_ok()
        {
            self.canvas = Some(canvas);
        }
    }

    fn draw(&mut self, c: &Canvas) {
        let (dialog, theme) = (&self.dialog, self.theme);
        let height = dialog.height();
        c.outline(Rect::new(0.0, 0.0, WIDTH, height), 0.0, theme.edge);
        let line = |y| Rect::new(PADDING, y, WIDTH - 2.0 * PADDING, LINE);
        c.text(TextStyle::BodyStrong, &dialog.title, line(PADDING - 4.0), Align::Left, theme.text);
        for (i, text) in dialog.text.iter().enumerate() {
            let area = line(PADDING + 24.0 + i as f32 * LINE);
            c.text(TextStyle::Detail, text, area, Align::Left, theme.muted);
        }
        if dialog.input.is_some() {
            c.fill(dialog.input_area(), 4.0, theme.field);
            c.outline(dialog.input_area(), 4.0, theme.accent);
        }
        self.hits.clear();
        let bar = Rect::new(0.0, height - PADDING - CONTROL, WIDTH, CONTROL);
        let ok = widgets::control(bar, WIDTH - PADDING, widgets::button_width(c, &dialog.ok));
        self.hits.add(ok, Answer::Ok);
        widgets::button(c, theme, ok, &dialog.ok, true);
        if let Some(label) = &dialog.cancel {
            let cancel = widgets::control(bar, ok.x - 8.0, widgets::plain_button_width(c, label));
            let hover = self.hits.add(cancel, Answer::Cancel);
            widgets::plain_button(c, theme, cancel, label, hover);
        }
    }
}

/// Returns the text (empty without `input`), or `None` when cancelled.
/// Must not be called while the application's state is borrowed.
pub fn show(owner: HWND, dialog: Dialog, theme: &'static Theme, fonts: &Rc<Fonts>) -> Option<String> {
    let scale = scale_of(owner);
    let px = |v: f32| (v * scale).round() as i32;
    let (width, height) = (px(WIDTH), px(dialog.height()));
    unsafe {
        let mut outer = RECT::default();
        GetWindowRect(owner, &mut outer).ok()?;
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let work = monitor.rcWork;
        let instance = GetModuleHandleW(None).ok()?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(&dialog.title),
            WS_POPUP | WS_CLIPCHILDREN,
            ((outer.left + outer.right - width) / 2).min(work.right - width).max(work.left),
            ((outer.top + outer.bottom - height) / 2).min(work.bottom - height).max(work.top),
            width,
            height,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        let (input_end, records_keys) = (dialog.input_end, dialog.records_keys);
        let input = dialog.input.as_ref().and_then(|text| {
            let area = dialog.input_area();
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                px(area.x + 10.0),
                px(area.y + 6.0),
                px(area.w - 20.0),
                px(20.0),
                Some(hwnd),
                None,
                Some(instance),
                None,
            )
            .ok()?;
            search::use_font(edit);
            Some(edit)
        });
        STATE.set(Some(State {
            dialog,
            theme,
            fonts: fonts.clone(),
            canvas: None,
            scale,
            hits: Hits::default(),
            answer: None,
        }));
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        let _ = SetFocus(Some(input.unwrap_or(hwnd)));
        if let Some(input) = input {
            // typing replaces the old name
            let end = (GetWindowTextLengthW(input) as usize).saturating_sub(input_end);
            SendMessageW(input, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(end as isize)));
        }
        let answer = wait(input.filter(|_| records_keys));
        let text = input.map(search::text).unwrap_or_default();
        STATE.set(None);
        // the owner first, or Windows activates some other program's window
        let _ = EnableWindow(owner, true);
        let _ = DestroyWindow(hwnd);
        (answer == Answer::Ok).then_some(text)
    }
}

/// `recorder` gets the names of the keys that are pressed.
fn wait(recorder: Option<HWND>) -> Answer {
    let mut message = MSG::default();
    loop {
        unsafe {
            if !GetMessageW(&mut message, None, 0, 0).as_bool() {
                // the application is quitting: pass it on to the main loop
                PostQuitMessage(message.wParam.0 as i32);
                return Answer::Cancel;
            }
            let key = VIRTUAL_KEY(message.wParam.0 as u16);
            if message.message == WM_KEYDOWN {
                match key {
                    VK_RETURN => return Answer::Ok,
                    VK_ESCAPE => return Answer::Cancel,
                    _ => {}
                }
            }
            if let (Some(recorder), WM_KEYDOWN | WM_SYSKEYDOWN) = (recorder, message.message) {
                let pressed = hotkey::pressed(key);
                if pressed.is_known() {
                    let name = pressed.to_string();
                    let _ = SetWindowTextW(recorder, &HSTRING::from(&name));
                    let end = name.len();
                    SendMessageW(recorder, EM_SETSEL, Some(WPARAM(end)), Some(LPARAM(end as isize)));
                }
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        if let Some(answer) = with(|state| state.answer).flatten() {
            return answer;
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let position = |state: &State| (low(l) as f32 / state.scale, high(l) as f32 / state.scale);
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(|state| state.paint(hwnd));
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_CTLCOLOREDIT => return search::colors(HDC(w.0 as _)),
            WM_NCHITTEST => {
                // everything but the buttons moves the dialog
                let mut point = POINT { x: low(l), y: high(l) };
                let _ = ScreenToClient(hwnd, &mut point);
                let on_button = with(|state| {
                    state.hits.at(point.x as f32 / state.scale, point.y as f32 / state.scale).is_some()
                });
                return LRESULT(if on_button == Some(true) { HTCLIENT } else { HTCAPTION } as isize);
            }
            WM_MOUSEMOVE | WM_NCMOUSEMOVE => {
                let to = |state: &State| (message == WM_MOUSEMOVE).then(|| position(state));
                if with(|state| state.hits.moved(to(state))) == Some(true) {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            WM_LBUTTONUP => {
                with(|state| {
                    let (x, y) = position(state);
                    state.answer = state.hits.at(x, y);
                });
            }
            WM_CLOSE => {
                with(|state| state.answer = Some(Answer::Cancel));
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}
