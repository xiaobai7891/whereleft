//! The notification about sessions that need the user. It never takes the keyboard.

use std::cell::RefCell;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::Rect;
use super::system::{high, low, scale_of};
use super::theme::Theme;
use super::widgets::Hits;
use crate::agents::Session;
use crate::capture::ProcId;
use crate::notify::Kind;
use crate::text::{self, Lang, Text};
use crate::win::presence;

/// An item was clicked. The ID of its process is in `WPARAM`.
pub const WM_TOAST: u32 = WM_APP + 6;

const CLASS: PCWSTR = w!("whereleft.toast");
const WIDTH: f32 = 360.0;
const HEAD: f32 = 44.0;
const ITEM: f32 = 40.0;
const MORE: f32 = 28.0;
const BOTTOM: f32 = 8.0;
/// To the edges of the screen.
const MARGIN: f32 = 12.0;
/// How many sessions are named.
const MOST: usize = 4;
const TIMER: usize = 1;
/// Seconds on display, counting only those in which the user was there to see it.
const STAYS: u32 = 10;
const THERE_MS: i64 = 5_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub proc: ProcId,
    pub name: String,
    /// What the session is about.
    pub detail: String,
    pub needs: String,
    pub is_waiting: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Content {
    pub title: String,
    pub items: Vec<Item>,
    /// How many there are beyond those.
    pub more: Option<String>,
}

/// `listed` in this order. `detail` is asked for what a session is about.
pub fn content(
    lang: Lang,
    listed: &[(&Session, Kind)],
    now_ms: i64,
    detail: impl Fn(&Session) -> String,
) -> Content {
    let waiting = listed.iter().filter(|(_, kind)| *kind != Kind::Done).count();
    let title = match waiting {
        0 => text::counted(lang, Text::TasksFinished, listed.len()),
        _ => text::counted(lang, Text::SessionsWaiting, waiting),
    };
    let items = listed.iter().take(MOST).map(|(session, kind)| Item {
        proc: session.proc,
        name: session.folder(),
        detail: detail(session),
        needs: text::needs(lang, *kind, session.lasted_ms(now_ms)),
        is_waiting: *kind != Kind::Done,
    });
    let more = listed.len().saturating_sub(MOST);
    Content { title, items: items.collect(), more: (more > 0).then(|| text::more(lang, more)) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Item(ProcId),
    Close,
}

struct Toast {
    hwnd: HWND,
    owner: HWND,
    content: Content,
    theme: &'static Theme,
    fonts: Rc<Fonts>,
    canvas: Option<Canvas>,
    scale: f32,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    /// The mouse is on it.
    hover: bool,
    /// Seconds left on display.
    left: u32,
}

thread_local! {
    static TOAST: RefCell<Option<Toast>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Toast) -> R) -> Option<R> {
    TOAST.with(|toast| toast.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn is_visible() -> bool {
    with(|_| ()).is_some()
}

/// Comes up, or stays for the full time again if it is there already.
pub fn show(owner: HWND, content: Content, theme: &'static Theme, fonts: &Rc<Fonts>) {
    if content.items.is_empty() {
        return hide();
    }
    if !is_visible() {
        let Some(hwnd) = create() else { return };
        TOAST.set(Some(Toast {
            hwnd,
            owner,
            content: content.clone(),
            theme,
            fonts: fonts.clone(),
            canvas: None,
            scale: scale_of(hwnd),
            hits: Hits::default(),
            pressed: None,
            hover: false,
            left: STAYS,
        }));
        unsafe {
            SetTimer(Some(hwnd), TIMER, 1_000, None);
        }
    }
    with(|toast| (toast.left, toast.theme, toast.content) = (STAYS, theme, content));
    place();
}

/// Changes what it says while it is on display. With nothing left to say it goes away.
pub fn update(content: Content, theme: &'static Theme) {
    if content.items.is_empty() {
        return hide();
    }
    let changed = with(|toast| {
        let changed = toast.content != content || toast.theme.dark != theme.dark;
        (toast.content, toast.theme) = (content, theme);
        changed
    });
    if changed == Some(true) {
        place();
    }
}

pub fn hide() {
    // destroying the window sends messages to it
    if let Some(toast) = TOAST.take() {
        unsafe {
            let _ = DestroyWindow(toast.hwnd);
        }
    }
}

fn create() -> Option<HWND> {
    let area = work_area();
    unsafe {
        let instance = GetModuleHandleW(None).ok()?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        // without an owner, or it would disappear together with the main window
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            w!("whereleft"),
            WS_POPUP,
            area.right - 1,
            area.bottom - 1,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
        .ok()
    }
}

/// The main screen without the taskbar.
fn work_area() -> RECT {
    let mut area = RECT::default();
    unsafe {
        let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut area).cast()), flags);
    }
    area
}

/// In the lower right corner, as large as it needs to be.
fn place() {
    let Some((hwnd, height)) = with(|toast| {
        toast.scale = scale_of(toast.hwnd);
        (toast.hwnd, toast.content.height())
    }) else {
        return;
    };
    let scale = scale_of(hwnd);
    let px = |v: f32| (v * scale).round() as i32;
    let (area, width, height) = (work_area(), px(WIDTH), px(height));
    let (x, y) = (area.right - width - px(MARGIN), area.bottom - height - px(MARGIN));
    unsafe {
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, flags);
        with(|toast| {
            let resized = toast.canvas.as_mut().map(|canvas| canvas.resize(hwnd, scale).is_ok());
            if resized == Some(false) {
                toast.canvas = None;
            }
        });
        let _ = InvalidateRect(Some(hwnd), None, false);
        let _ = UpdateWindow(hwnd);
    }
}

impl Content {
    fn height(&self) -> f32 {
        let more = if self.more.is_some() { MORE } else { 0.0 };
        HEAD + self.items.len() as f32 * ITEM + more + BOTTOM
    }
}

impl Toast {
    fn paint(&mut self) {
        let canvas = match self.canvas.take() {
            Some(canvas) => Ok(canvas),
            None => Canvas::new(&self.fonts, self.hwnd, self.scale),
        };
        if let Ok(canvas) = canvas
            && canvas.paint(self.theme.field, |c| self.draw(c)).is_ok()
        {
            self.canvas = Some(canvas);
        }
    }

    fn draw(&mut self, c: &Canvas) {
        let theme = self.theme;
        let (width, height) = c.size();
        c.outline(Rect::new(0.0, 0.0, width, height), 0.0, theme.edge);
        self.hits.clear();

        let title = Rect::new(16.0, 0.0, width - 64.0, HEAD);
        c.text(TextStyle::BodyStrong, &self.content.title, title, Align::Left, theme.text);
        let close = Rect::new(width - 40.0, (HEAD - 32.0) / 2.0, 32.0, 32.0);
        if self.hits.add(close, Hit::Close) {
            c.fill(close, 4.0, theme.hover);
        }
        c.icon(TextStyle::Icon10, "\u{e8bb}", close, theme.muted);

        for (i, item) in self.content.items.iter().enumerate() {
            let line = Rect::new(8.0, HEAD + i as f32 * ITEM, width - 16.0, ITEM);
            if self.hits.add(line, Hit::Item(item.proc)) {
                c.fill(line, 4.0, theme.hover);
            }
            let inner = Rect::new(line.x + 8.0, line.y, line.w - 16.0, line.h);
            let color = if item.is_waiting { theme.wait } else { theme.muted };
            c.text(TextStyle::Detail, &item.needs, inner, Align::Right, color);
            let room = inner.w - c.width(TextStyle::Detail, &item.needs) - 16.0;
            let name = c.width(TextStyle::BodyStrong, &item.name).min(room);
            let area = Rect::new(inner.x, inner.y, name, inner.h);
            c.text(TextStyle::BodyStrong, &item.name, area, Align::Left, theme.text);
            let rest = Rect::new(area.right() + 10.0, inner.y, (room - name - 10.0).max(0.0), inner.h);
            c.text(TextStyle::Detail, &item.detail, rest, Align::Left, theme.muted);
        }
        if let Some(more) = &self.content.more {
            let line = Rect::new(16.0, HEAD + self.content.items.len() as f32 * ITEM, width - 32.0, MORE);
            c.text(TextStyle::Detail, more, line, Align::Left, theme.muted);
        }
    }

    /// Another second has passed. Returns whether it has been there long enough.
    fn tick(&mut self, idle_ms: i64) -> bool {
        if !self.hover && idle_ms < THERE_MS {
            self.left = self.left.saturating_sub(1);
        }
        self.left == 0
    }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let position = |toast: &Toast| (low(l) as f32 / toast.scale, high(l) as f32 / toast.scale);
    let redraw = || unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    };
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                with(Toast::paint);
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            // other programs can ask every window to close
            WM_CLOSE => hide(),
            WM_TIMER => {
                if with(|toast| toast.tick(presence::idle_ms())) == Some(true) {
                    hide();
                }
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => place(),
            WM_MOUSEMOVE => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                };
                let _ = TrackMouseEvent(&mut track);
                let moved = with(|toast| {
                    toast.hover = true;
                    toast.hits.moved(Some(position(toast)))
                });
                if moved == Some(true) {
                    redraw();
                }
            }
            WM_MOUSELEAVE => {
                with(|toast| {
                    (toast.hover, toast.pressed) = (false, None);
                    toast.hits.moved(None)
                });
                redraw();
            }
            WM_LBUTTONDOWN => {
                with(|toast| {
                    let (x, y) = position(toast);
                    toast.pressed = toast.hits.press(x, y);
                });
            }
            WM_LBUTTONUP => {
                let clicked = with(|toast| {
                    let (x, y) = position(toast);
                    let hit = toast.pressed.take().filter(|hit| toast.hits.at(x, y) == Some(*hit));
                    hit.map(|hit| (toast.owner, hit))
                });
                match clicked.flatten() {
                    Some((owner, Hit::Item(proc))) => {
                        let _ = PostMessageW(Some(owner), WM_TOAST, WPARAM(proc.pid as usize), LPARAM(0));
                    }
                    Some((_, Hit::Close)) => hide(),
                    None => {}
                }
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{Agent, State, Wait};

    fn session(pid: u32, state: State) -> Session {
        let proc = ProcId { pid, created: 1 };
        Session {
            agent: Agent::Claude,
            proc,
            id: String::new(),
            name: String::new(),
            cwd: format!(r"E:\work\p{pid}").into(),
            state,
            since_ms: 1_000,
        }
    }

    #[test]
    fn the_title_counts_those_that_wait() {
        let (a, b) = (session(1, State::Waiting(Wait::Approval)), session(2, State::Idle));
        let about = |session: &Session| format!("task {}", session.proc.pid);
        let both = content(Lang::Zh, &[(&a, Kind::Approval), (&b, Kind::Done)], 121_000, about);
        assert_eq!((both.title.as_str(), both.more.as_deref()), ("待处理会话 (1)", None));
        let expected = Item {
            proc: a.proc,
            name: "p1".into(),
            detail: "task 1".into(),
            needs: "待授权 · 2 分钟".into(),
            is_waiting: true,
        };
        assert_eq!(both.items[0], expected);
        assert_eq!((both.items[1].needs.as_str(), both.items[1].is_waiting), ("已完成 · 2 分钟", false));
        let done = content(Lang::Zh, &[(&b, Kind::Done)], 1_000, about);
        assert_eq!(done.title, "任务已完成 (1)");
    }

    #[test]
    fn only_the_first_few_are_named() {
        let sessions: Vec<Session> = (0..6).map(|pid| session(pid, State::Waiting(Wait::Answer))).collect();
        let listed: Vec<_> = sessions.iter().map(|session| (session, Kind::Answer)).collect();
        let content = |count: usize| content(Lang::Zh, &listed[..count], 0, |_| String::new());
        assert_eq!((content(4).items.len(), content(4).more), (4, None));
        let six = content(6);
        assert_eq!((six.title.as_str(), six.items.len()), ("待处理会话 (6)", 4));
        assert_eq!(six.more.as_deref(), Some("另有 2 个"));
        assert!(six.height() > content(4).height());
    }
}
