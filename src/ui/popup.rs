//! Drop-down lists and context menus, drawn like the rest of the window.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::Rect;
use super::system::{high, low, scale_of};
use super::theme::Theme;

const CLASS: PCWSTR = w!("whereleft.menu");
const ITEM: f32 = 32.0;
const PADDING: f32 = 4.0;
/// Longer menus scroll.
const MOST: usize = 12;
pub const SKETCH: Rect = Rect::new(0.0, 0.0, 24.0, 16.0);
/// Between the drawing and the label.
const SKETCH_GAP: f32 = 12.0;

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub checked: bool,
    /// A little drawing in front of the label, made of boxes within `SKETCH`.
    pub sketch: Vec<Rect>,
    /// What to press instead.
    pub keys: &'static str,
    /// There is a line above it.
    pub is_below_line: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, checked: bool) -> Self {
        Self { label: label.into(), checked, sketch: vec![], keys: "", is_below_line: false }
    }

    pub fn with_keys(self, keys: &'static str) -> Self {
        Self { keys, ..self }
    }

    pub fn below_a_line(self) -> Self {
        Self { is_below_line: true, ..self }
    }

    pub fn with_sketch(self, sketch: Vec<Rect>) -> Self {
        Self { sketch, ..self }
    }
}

struct Menu {
    items: Vec<MenuItem>,
    theme: &'static Theme,
    fonts: Rc<Fonts>,
    canvas: Option<Canvas>,
    scale: f32,
    /// Where the labels start. There is room for ticks and drawings only when some item has one.
    indent: f32,
    ticks: bool,
    hot: Option<usize>,
    first: usize,
    visible: usize,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|menu| menu.try_borrow_mut().ok()?.as_mut().map(f))
}

impl Menu {
    fn item_area(&self, slot: usize, width: f32) -> Rect {
        Rect::new(PADDING, PADDING + ITEM * slot as f32, width - 2.0 * PADDING, ITEM)
    }

    fn at(&self, x: i32, y: i32, width: f32) -> Option<usize> {
        let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
        (0..self.visible)
            .find(|slot| self.item_area(*slot, width).contains(x, y))
            .map(|slot| self.first + slot)
    }

    fn step(&mut self, down: bool) {
        let last = self.items.len() - 1;
        let hot = match (self.hot, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.hot = Some(hot);
        self.first = self.first.min(hot).max((hot + 1).saturating_sub(self.visible));
    }

    fn scroll(&mut self, down: bool) {
        self.first = if down {
            (self.first + 1).min(self.items.len() - self.visible)
        } else {
            self.first.saturating_sub(1)
        };
    }

    fn paint(&mut self, hwnd: HWND) {
        let canvas = match self.canvas.take() {
            Some(canvas) => Ok(canvas),
            None => Canvas::new(&self.fonts, hwnd, self.scale),
        };
        if let Ok(canvas) = canvas
            && canvas.paint(self.theme.field, |c| self.draw(c)).is_ok()
        {
            self.canvas = Some(canvas);
        }
    }

    fn draw(&self, c: &Canvas) {
        let (width, height) = c.size();
        c.outline(Rect::new(0.0, 0.0, width, height), 0.0, self.theme.edge);
        for slot in 0..self.visible {
            let index = self.first + slot;
            let area = self.item_area(slot, width);
            if self.hot == Some(index) {
                c.fill(area, 4.0, self.theme.selected);
            }
            let item = &self.items[index];
            if item.checked {
                let tick = Rect::new(area.x + 6.0, area.y, 16.0, area.h);
                c.icon(TextStyle::Icon12, "\u{e73e}", tick, self.theme.text);
            }
            let left = area.x + if self.ticks { 28.0 } else { 12.0 };
            let top = area.y + (area.h - SKETCH.h) / 2.0;
            for part in &item.sketch {
                // a gap of one pixel between the boxes
                let part = Rect::new(left + part.x, top + part.y, part.w - 1.0, part.h - 1.0);
                c.fill(part, 1.0, self.theme.muted);
            }
            let text = Rect::new(area.x + self.indent, area.y, area.w - self.indent - 12.0, area.h);
            c.text(TextStyle::Body, &item.label, text, Align::Left, self.theme.text);
            c.text(TextStyle::Caption, item.keys, text, Align::Right, self.theme.muted);
            if item.is_below_line && slot > 0 {
                c.line(area.x, area.y, area.w, self.theme.edge);
            }
        }
    }
}

/// Shows the menu below `anchor`, which is in the owner's coordinates, and waits for a choice.
/// Must not be called while the application's state is borrowed.
pub fn show_menu(
    owner: HWND,
    anchor: Rect,
    items: Vec<MenuItem>,
    theme: &'static Theme,
    fonts: &Rc<Fonts>,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let scale = scale_of(owner);
    let px = |v: f32| (v * scale).round() as i32;
    let ticks = items.iter().any(|item| item.checked);
    let sketches = items.iter().any(|item| !item.sketch.is_empty());
    let indent = if ticks { 28.0 } else { 12.0 } + if sketches { SKETCH.w + SKETCH_GAP } else { 0.0 };
    let wide = |item: &MenuItem| {
        let keys = if item.keys.is_empty() { 0.0 } else { 32.0 + fonts.width(TextStyle::Caption, item.keys) };
        fonts.width(TextStyle::Body, &item.label) + keys
    };
    let widest = items.iter().map(wide).fold(0.0, f32::max);
    let width = (widest + indent + 20.0).clamp(anchor.w.max(120.0), 480.0_f32.max(anchor.w));
    let visible = items.len().min(MOST);
    let (w, h) = (px(width), px(ITEM * visible as f32 + 2.0 * PADDING));
    let hot = items.iter().position(|item| item.checked);
    let first = hot.map_or(0, |hot| (hot + 1).saturating_sub(visible));

    unsafe {
        let mut below = POINT { x: px(anchor.x), y: px(anchor.bottom() + 2.0) };
        let mut above = POINT { x: px(anchor.x), y: px(anchor.y - 2.0) - h };
        let _ = ClientToScreen(owner, &mut below);
        let _ = ClientToScreen(owner, &mut above);
        let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromPoint(below, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let work = monitor.rcWork;
        let y = if below.y + h <= work.bottom || above.y < work.top { below.y } else { above.y };
        let x = below.x.min(work.right - w).max(work.left);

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
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            None,
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(owner),
            None,
            Some(instance),
            None,
        )
        .ok()?;
        let menu = Menu {
            items,
            theme,
            fonts: fonts.clone(),
            canvas: None,
            scale,
            indent,
            ticks,
            hot,
            first,
            visible,
        };
        MENU.set(Some(menu));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetCapture(hwnd);
        let chosen = wait(owner, hwnd, width);
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
        MENU.set(None);
        let _ = DestroyWindow(hwnd);
        chosen
    }
}

fn wait(owner: HWND, hwnd: HWND, width: f32) -> Option<usize> {
    let mut message = MSG::default();
    loop {
        unsafe {
            if !GetMessageW(&mut message, None, 0, 0).as_bool() {
                // the application is quitting: pass it on to the main loop
                PostQuitMessage(message.wParam.0 as i32);
                return None;
            }
            let item = || with(|menu| menu.at(low(message.lParam), high(message.lParam), width)).flatten();
            match message.message {
                WM_MOUSEMOVE if message.hwnd == hwnd => {
                    with(|menu| menu.hot = item_at(menu, &message, width).or(menu.hot));
                }
                WM_LBUTTONUP | WM_RBUTTONUP if message.hwnd == hwnd => {
                    if let Some(index) = item() {
                        return Some(index);
                    }
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN if message.hwnd == hwnd => {
                    item()?;
                }
                WM_MOUSEWHEEL => {
                    with(|menu| menu.scroll((message.wParam.0 >> 16) as i16 <= 0));
                }
                WM_KEYDOWN => match VIRTUAL_KEY(message.wParam.0 as u16) {
                    VK_ESCAPE => return None,
                    VK_RETURN => return with(|menu| menu.hot).flatten(),
                    VK_UP => {
                        with(|menu| menu.step(false));
                    }
                    VK_DOWN => {
                        with(|menu| menu.step(true));
                    }
                    _ => {}
                },
                WM_SYSKEYDOWN | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN => {
                    DispatchMessageW(&message);
                    return None;
                }
                WM_KEYUP | WM_CHAR => {}
                _ => {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                    if message.message == WM_PAINT {
                        continue;
                    }
                }
            }
            // another window or program took over
            if GetCapture() != hwnd || GetForegroundWindow() != owner {
                return None;
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn item_at(menu: &Menu, message: &MSG, width: f32) -> Option<usize> {
    menu.at(low(message.lParam), high(message.lParam), width)
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(|menu| menu.paint(hwnd));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_CAPTURECHANGED => {
                // wake up the loop above so that it notices
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}
