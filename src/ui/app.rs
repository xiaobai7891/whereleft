//! The main window: title bar, navigation rail and the page that is showing.
//!
//! Win32 calls that send messages back to us run only after the borrow of `APP` has ended.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect, MONITORINFO,
    PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, Result, w};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::{self, Frame, Rect};
use super::theme::{self, Rgb, Theme, WHITE};
use crate::config::Config;
use crate::storage::{self, Paths};
use crate::text::{Lang, Text, t};

const CLASS: PCWSTR = w!("kj.main");
/// The usual Windows red behind the close button.
const CLOSE_HOVER: Rgb = Rgb(0xc42b1c);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Recent,
    Restore,
    Settings,
}

const PAGES: [Page; 3] = [Page::Recent, Page::Restore, Page::Settings];

/// The parts of the window that are the same on every page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Chrome {
    Nav(Page),
    Minimize,
    Maximize,
    Close,
}

struct App {
    hwnd: HWND,
    paths: Paths,
    config: Config,
    fonts: Rc<Fonts>,
    canvas: Option<Canvas>,
    theme: &'static Theme,
    lang: Lang,
    scale: f32,
    page: Page,
    active: bool,
    hover: Option<Chrome>,
    pressed: Option<Chrome>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// `None` before the window is ready and while a message is already being handled.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn run() -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });

        let paths = Paths::from_env();
        let loaded = storage::load_or_default::<Config>(&paths.config());
        if loaded.recovered {
            storage::log(&paths, "config.json was unreadable and has been renamed to config.json.bad");
        }
        let config = loaded.value;
        let [x, y, width, height] =
            layout::initial_window(config.window, &work_areas(), window_size(layout::DEFAULT_SIZE, None));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("kj"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let app = App {
            hwnd,
            theme: theme::pick(config.theme, system_is_dark()),
            lang: Lang::pick(config.language),
            paths,
            config,
            fonts: Rc::new(Fonts::new()?),
            canvas: None,
            scale: scale_of(hwnd),
            page: Page::Recent,
            active: true,
            hover: None,
            pressed: None,
        };
        app.apply_theme();
        APP.set(Some(app));
        // recalculate the frame now that the title bar is ours
        let unchanged = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | unchanged)?;
        show(hwnd);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        APP.set(None);
    }
    Ok(())
}

/// Shows the window only once it has been painted, so that it never flashes white.
fn show(hwnd: HWND) {
    let cloak = |on: bool| unsafe {
        let on = BOOL::from(on);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const on).cast(), size_of::<BOOL>() as u32);
    };
    cloak(true);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
    cloak(false);
}

impl App {
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// The colour of the thin system border around the window.
    fn apply_theme(&self) {
        let dark = BOOL::from(self.theme.dark);
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<BOOL>() as u32,
            );
        }
    }

    fn save_config(&self) {
        let saved = serde_json::to_vec_pretty(&self.config)
            .map_err(std::io::Error::from)
            .and_then(|bytes| storage::write_atomic(&self.paths.config(), &bytes));
        if let Err(error) = saved {
            storage::log(&self.paths, &format!("saving config.json failed: {error}"));
        }
    }

    fn save_position(&mut self) {
        let mut r = RECT::default();
        unsafe {
            if IsZoomed(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                return;
            }
            if GetWindowRect(self.hwnd, &mut r).is_err() {
                return;
            }
        }
        let position = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        if self.config.window != position {
            self.config.window = position;
            self.save_config();
        }
    }

    fn frame(&self) -> Frame {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let (width, height) = (client.right as f32 / self.scale, client.bottom as f32 / self.scale);
        layout::frame(width, height, self.page != Page::Settings)
    }

    fn paint(&mut self) {
        let canvas = match self.canvas.take() {
            Some(canvas) => Ok(canvas),
            None => Canvas::new(&self.fonts, self.hwnd, self.scale),
        };
        let painted =
            canvas.and_then(|canvas| canvas.paint(self.theme.bg, |c| self.draw(c)).map(|()| canvas));
        match painted {
            Ok(canvas) => self.canvas = Some(canvas),
            // the next paint starts with a new surface
            Err(error) => storage::log(&self.paths, &format!("painting failed: {error}")),
        }
    }

    fn draw(&self, c: &Canvas) {
        let f = self.frame();
        self.draw_caption(c, &f);
        self.draw_rail(c, &f);
        let title = match self.page {
            Page::Recent => Text::Recent,
            Page::Restore => Text::Restore,
            Page::Settings => Text::Settings,
        };
        let title_area =
            Rect::new(f.header.x + layout::MARGIN, f.header.y, f.header.w - 2.0 * layout::MARGIN, f.header.h);
        c.text(TextStyle::Title, t(self.lang, title), title_area, Align::Left, self.theme.text);
        c.line(f.header.x, f.header.bottom() - 1.0, f.header.w, self.theme.line);
        if let Some(footer) = f.footer {
            c.line(footer.x, footer.y, footer.w, self.theme.line);
        }
    }

    fn draw_caption(&self, c: &Canvas, f: &Frame) {
        let color = if self.active { self.theme.text } else { self.theme.muted };
        c.text(TextStyle::Caption, "kj", Rect::new(12.0, 0.0, 200.0, layout::CAPTION), Align::Left, color);
        let zoomed = unsafe { IsZoomed(self.hwnd).as_bool() };
        let glyphs = [
            (Chrome::Minimize, "\u{e921}"),
            (Chrome::Maximize, if zoomed { "\u{e923}" } else { "\u{e922}" }),
            (Chrome::Close, "\u{e8bb}"),
        ];
        for ((part, glyph), rect) in glyphs.into_iter().zip(f.buttons) {
            let hover = self.hover == Some(part);
            let (background, color) = match part {
                Chrome::Close if hover => (CLOSE_HOVER, WHITE),
                _ => (self.theme.selected, color),
            };
            if hover {
                c.fill(rect, 0.0, background);
            }
            c.icon(TextStyle::Icon10, glyph, rect, color);
        }
    }

    fn draw_rail(&self, c: &Canvas, f: &Frame) {
        c.fill(f.rail, 0.0, self.theme.rail);
        for ((page, glyph), rect) in PAGES.into_iter().zip(["\u{e81c}", "\u{e777}", "\u{e713}"]).zip(f.nav) {
            if page == self.page {
                c.fill(rect, 6.0, self.theme.selected);
                c.fill(Rect::new(rect.x, rect.y + 10.0, 3.0, 16.0), 1.5, self.theme.accent);
            } else if self.hover == Some(Chrome::Nav(page)) {
                c.fill(rect, 6.0, self.theme.hover);
            }
            c.icon(TextStyle::Icon16, glyph, rect, self.theme.text);
        }
    }

    fn set_hover(&mut self, hover: Option<Chrome>) {
        if self.hover != hover {
            self.hover = hover;
            self.redraw();
        }
    }

    fn mouse_move(&mut self, x: f32, y: f32) {
        self.set_hover(self.nav_at(x, y).map(Chrome::Nav));
    }

    fn mouse_down(&mut self, x: f32, y: f32) {
        if let Some(page) = self.nav_at(x, y) {
            self.page = page;
            self.redraw();
        }
    }

    fn nav_at(&self, x: f32, y: f32) -> Option<Page> {
        PAGES.into_iter().zip(self.frame().nav).find(|(_, rect)| rect.contains(x, y)).map(|(page, _)| page)
    }

    fn resized(&mut self) {
        self.scale = scale_of(self.hwnd);
        if let Some(canvas) = &mut self.canvas
            && canvas.resize(self.hwnd, self.scale).is_err()
        {
            self.canvas = None;
        }
        self.redraw();
    }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(App::paint);
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE if w.0 != SIZE_MINIMIZED as usize => {
                with(App::resized);
            }
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                with(App::resized);
            }
            WM_GETMINMAXINFO => {
                let (width, height) = window_size(layout::MIN_SIZE, Some(hwnd));
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: width, y: height };
            }
            WM_EXITSIZEMOVE => {
                with(App::save_position);
            }
            WM_SETTINGCHANGE => {
                with(|app| {
                    app.theme = theme::pick(app.config.theme, system_is_dark());
                    app.apply_theme();
                    app.redraw();
                });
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
                with(|app| app.mouse_move(low(l) as f32 / app.scale, high(l) as f32 / app.scale));
            }
            WM_MOUSELEAVE => {
                with(|app| app.set_hover(None));
            }
            WM_LBUTTONDOWN => {
                with(|app| app.mouse_down(low(l) as f32 / app.scale, high(l) as f32 / app.scale));
            }

            WM_CLOSE => {
                with(App::save_position);
                let _ = DestroyWindow(hwnd);
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}

fn hit_test(hwnd: HWND, l: LPARAM) -> LRESULT {
    unsafe {
        let system = DefWindowProcW(hwnd, WM_NCHITTEST, WPARAM(0), l);
        if system.0 != HTCLIENT as isize {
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

fn track_leaving(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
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
fn low(l: LPARAM) -> i32 {
    l.0 as i16 as i32
}

fn high(l: LPARAM) -> i32 {
    (l.0 >> 16) as i16 as i32
}

fn scale_of(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

/// Width of the invisible border the system keeps for resizing.
fn border(hwnd: HWND) -> i32 {
    border_at(unsafe { GetDpiForWindow(hwnd) })
}

fn border_at(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// Outer size in physical pixels of a window with the given content; `None` stands for a new window.
fn window_size((width, height): (f32, f32), hwnd: Option<HWND>) -> (i32, i32) {
    let dpi = unsafe { hwnd.map_or_else(|| GetDpiForSystem(), |hwnd| GetDpiForWindow(hwnd)) };
    let px = |v: f32| (v * dpi as f32 / 96.0).round() as i32;
    (px(width) + 2 * border_at(dpi), px(height) + border_at(dpi))
}

/// Left, top, width and height of every monitor without its taskbar, the primary one first.
fn work_areas() -> Vec<[i32; 4]> {
    extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe {
            let list = &mut *(list.0 as *mut Vec<[i32; 4]>);
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                let r = info.rcWork;
                let area = [r.left, r.top, r.right - r.left, r.bottom - r.top];
                let primary = info.dwFlags & MONITORINFOF_PRIMARY != 0;
                list.insert(if primary { 0 } else { list.len() }, area);
            }
        }
        true.into()
    }
    let mut list = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize));
    }
    list
}

fn system_is_dark() -> bool {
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
