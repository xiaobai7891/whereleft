//! The launch page as a panel at the edge of the screen. It never takes the keyboard by itself.
//!
//! No hook is needed: the pointer is looked at ten times a second. Only while something is being dragged along
//! the edge is there a strip that can be dropped on, because nothing else tells files from a moving window.

use std::cell::RefCell;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, IsWindowEnabled, ReleaseCapture, SetCapture, TME_LEAVE, VK_LBUTTON,
    VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, PCWSTR, Result, w};

use super::app;
use super::draw::Canvas;
use super::list::ROW;
use super::page::Mouse;
use super::system::{high, low, scale_of, screens, track_leaving};
use crate::config::PanelSettings;
use crate::panel::{Area, Docked, Edge, MIN_SIZE, Moment, Step, Watch, dock, let_go};
use crate::win::drop::{self, Dragged};
use crate::win::presence;

const CLASS: PCWSTR = w!("whereleft.panel");
const STRIP_CLASS: PCWSTR = w!("whereleft.edge");
const TIMER: usize = 1;
const LOOK_MS: u32 = 100;
const DEFAULT_SIZE: (f32, f32) = (640.0, 320.0);
/// So wide is the border that changes the size.
const BORDER: f32 = 6.0;
/// Height of the strip at the edge, in physical pixels.
const STRIP: i32 = 4;
/// Pictures of the panel on its way.
const FRAMES: i32 = 8;
/// So long it shows itself after it was turned on, and so long something that has gone wrong.
const SEEN_MS: i64 = 1_500;
const READ_MS: i64 = 4_000;
/// There is something to read on it.
const WM_TELL: u32 = WM_APP;

struct Panel {
    hwnd: HWND,
    strip: HWND,
    docked: Docked,
    watch: Watch,
    delay_ms: i64,
    canvas: Option<Canvas>,
    /// Menus, questions and moves that are going on, one inside the other.
    busy: u32,
    /// What had the keyboard before the first of them.
    front: HWND,
    /// The user is dragging its border and not all of it.
    is_sizing: bool,
    /// The left button went down on it and has not come up again.
    mouse_down: bool,
    /// But it was up the last time it was looked at.
    seems_up: bool,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|panel| panel.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn is_on() -> bool {
    with(|_| ()).is_some()
}

/// This is its window.
pub fn is(hwnd: HWND) -> bool {
    with(|panel| panel.hwnd == hwnd) == Some(true)
}

pub fn window() -> Option<HWND> {
    with(|panel| panel.hwnd)
}

/// Of the screen it is on; 0 without a panel.
pub fn scale() -> f32 {
    with(|panel| scale_of(panel.hwnd)).unwrap_or_default()
}

/// Follows the settings. Must not be called while the application's state is borrowed.
/// `is_new`: the user has just turned it on, if it was not there before.
pub fn apply(settings: &PanelSettings, is_new: bool) -> Result<()> {
    if !settings.on {
        close();
        app::panel_went_away();
        return Ok(());
    }
    if !is_on() {
        open(settings)?;
        if is_new {
            come_out_for(SEEN_MS);
        }
    }
    with(|panel| panel.delay_ms = settings.delay_ms.into());
    Ok(())
}

pub fn close() {
    // destroying the windows sends messages to them
    if let Some(panel) = PANEL.take() {
        for hwnd in [panel.strip, panel.hwnd] {
            drop::refuse(hwnd);
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

fn open(settings: &PanelSettings) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let handlers: [(PCWSTR, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT); 2] =
            [(CLASS, wndproc), (STRIP_CLASS, strip_proc)];
        for (class, handler) in handlers {
            RegisterClassW(&WNDCLASSW {
                style: CS_DBLCLKS | if class == CLASS { CS_DROPSHADOW } else { WNDCLASS_STYLES(0) },
                lpfnWndProc: Some(handler),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: class,
                ..Default::default()
            });
        }
        let screens = screens();
        // on the main screen
        let Some(main) = screens.first() else { return Ok(()) };
        let ([x, y, w, h], scale) = (main.work, main.scale);
        let create = |class, more| {
            let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | more;
            // without an owner, or it would disappear together with the main window
            CreateWindowExW(
                style,
                class,
                w!("whereleft"),
                WS_POPUP,
                x,
                y,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let (width, height) = ((DEFAULT_SIZE.0 * scale) as i32, (DEFAULT_SIZE.1 * scale) as i32);
        let middle = [x + (w - width) / 2, y, width, height.min(h)];
        let (place, scale) = settings.place.map_or((middle, scale), |place| (place, settings.scale));
        let Some(docked) = dock(settings.edge, place, scale, &screens) else { return Ok(()) };
        let hwnd = create(CLASS, WINDOW_EX_STYLE(0))?;
        let strip = create(STRIP_CLASS, WS_EX_LAYERED).inspect_err(|_| {
            let _ = DestroyWindow(hwnd);
        })?;
        PANEL.set(Some(Panel {
            hwnd,
            strip,
            docked,
            watch: Watch::default(),
            delay_ms: settings.delay_ms.into(),
            canvas: None,
            busy: 0,
            front: HWND::default(),
            is_sizing: false,
            mouse_down: false,
            seems_up: false,
        }));
        put(hwnd, docked.place);
        prepare(hwnd, strip).inspect_err(|_| close())
    }
}

fn prepare(hwnd: HWND, strip: HWND) -> Result<()> {
    // an `HWND` is not `Send`
    let window = hwnd.0 as isize;
    drop::accept(hwnd, move |dragged| app::on_dragged_to_panel(HWND(window as _), dragged))?;
    drop::accept(strip, on_edge)?;
    unsafe {
        // as good as invisible, but Windows still finds it under the pointer
        SetLayeredWindowAttributes(strip, COLORREF(0), 1, LWA_ALPHA)?;
        if SetTimer(Some(hwnd), TIMER, LOOK_MS, None) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}

fn put(hwnd: HWND, [x, y, w, h]: Area) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
    }
}

pub fn redraw() {
    if let Some(hwnd) = with(|panel| panel.hwnd) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Something was started from it. A double click that has only begun must still end on it and not on the window
/// below.
pub fn leave_soon() {
    let until = presence::awake_ms() + i64::from(unsafe { GetDoubleClickTime() });
    with(|panel| panel.watch.leave_at(until));
}

/// There is something to read on it. If it has already gone, it comes back.
pub fn stay() {
    let away = with(|panel| {
        panel.watch.stay();
        (!panel.watch.is_out()).then_some(panel.hwnd)
    });
    if let Some(Some(hwnd)) = away {
        // the application's state is borrowed
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_TELL, WPARAM(0), LPARAM(0));
        }
    }
}

/// A menu or a question comes from it and needs the keyboard.
pub fn begin() {
    let Some(hwnd) = with(|panel| {
        if panel.busy == 0 {
            panel.front = unsafe { GetForegroundWindow() };
        }
        panel.busy += 1;
        panel.hwnd
    }) else {
        return;
    };
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn end() {
    let back = with(|panel| {
        panel.busy = panel.busy.saturating_sub(1);
        (panel.busy == 0).then_some((panel.hwnd, panel.front))
    });
    if let Some(Some((hwnd, front))) = back {
        unsafe {
            // unless the user has gone somewhere else
            if GetForegroundWindow() == hwnd {
                let _ = SetForegroundWindow(front);
            }
        }
    }
}

/// Screens or taskbars have changed.
fn dock_again() {
    let Some(settings) = app::panel_settings() else { return };
    let moved = with(|panel| {
        let before = (panel.docked.place, panel.docked.scale);
        let (place, scale) = settings.place.map_or(before, |place| (place, settings.scale));
        panel.docked = dock(settings.edge, place, scale, &screens())?;
        Some((panel.hwnd, panel.docked.place))
    });
    if let Some(Some((hwnd, place))) = moved {
        put(hwnd, place);
    }
}

/// Something is being dragged over the strip at the edge.
fn on_edge(dragged: Dragged) -> bool {
    let Some((hwnd, is_out)) = with(|panel| (panel.hwnd, panel.watch.is_out())) else { return false };
    if is_asking(hwnd) {
        return false;
    }
    match dragged {
        // the program they come from has to wait
        Dragged::Over(..) if !is_out => come_out(|watch| watch.came_out(true), false),
        Dragged::Dropped(paths, ..) => app::on_dropped_at_the_edge(hwnd, paths),
        _ => {}
    }
    true
}

/// A question is open somewhere, so that nothing can be done here.
fn is_asking(hwnd: HWND) -> bool {
    !unsafe { IsWindowEnabled(hwnd) }.as_bool()
}

fn come_out_for(ms: i64) {
    let until = presence::awake_ms() + ms;
    come_out(|watch| watch.came_out_to_be_seen(until, pointer().unwrap_or_default()), true);
}

fn come_out(how: impl FnOnce(&mut Watch), slides: bool) {
    // Windows does not always tell when a taskbar has moved
    dock_again();
    let Some((hwnd, strip)) = with(|panel| {
        how(&mut panel.watch);
        (panel.hwnd, panel.strip)
    }) else {
        return;
    };
    app::panel_comes_out();
    slide(hwnd, true, slides);
    unsafe {
        let _ = ShowWindow(strip, SW_HIDE);
    }
}

fn go_away() {
    let Some(hwnd) = with(|panel| {
        panel.watch.went_away();
        panel.hwnd
    }) else {
        return;
    };
    slide(hwnd, false, true);
    app::panel_went_away();
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    with(|panel| panel.canvas = None);
}

/// Over the edge of the screen and into it, or back.
fn slide(hwnd: HWND, is_coming: bool, slides: bool) {
    let Some(docked) = with(|panel| panel.docked) else { return };
    let [x, y, w, h] = docked.place;
    let at = |away: f32| match docked.edge {
        Edge::Top => (x, y - (h as f32 * away) as i32),
        Edge::Left => (x - (w as f32 * away) as i32, y),
        Edge::Right => (x + (w as f32 * away) as i32, y),
    };
    unsafe {
        let mut animate = BOOL(1);
        let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut animate).cast()), flags);
        // it would come out from behind the taskbar otherwise
        let is_at_edge = match docked.edge {
            Edge::Top => y == docked.trigger[1],
            Edge::Left => x == docked.trigger[0],
            Edge::Right => x + w == docked.trigger[0] + 1,
        };
        let frames = if slides && animate.as_bool() && is_at_edge { FRAMES } else { 1 };
        for i in 1..=frames {
            let rest = 1.0 - i as f32 / frames as f32;
            let (x, y) = at(if is_coming { rest * rest } else { (1.0 - rest) * (1.0 - rest) });
            let flags = SWP_NOACTIVATE | if is_coming { SWP_SHOWWINDOW } else { SWP_NOZORDER };
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
            if i == 1 {
                let _ = UpdateWindow(hwnd);
            }
            if frames > 1 {
                let _ = DwmFlush();
            }
        }
    }
}

/// `None` on someone else's desktop, such as the lock screen.
fn pointer() -> Option<(i32, i32)> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok().map(|()| (point.x, point.y))
}

fn look() {
    let Some(pointer) = pointer() else { return };
    // this asks for the button itself, whichever is the left one
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 { VK_LBUTTON } else { VK_RBUTTON };
    let state = unsafe { GetAsyncKeyState(button.0.into()) };
    // something else has got hold of the mouse
    let lost = with(|panel| {
        let is_up = panel.mouse_down && state >= 0;
        // the message may still be on its way
        let is_lost = is_up && std::mem::replace(&mut panel.seems_up, is_up);
        panel.mouse_down &= !is_lost;
        panel.seems_up &= is_up;
        is_lost.then_some(panel.hwnd)
    });
    if let Some(Some(hwnd)) = lost {
        app::on_panel_mouse(hwnd, Mouse::Lost);
    }
    let is_dragging = app::is_dragging_in_panel();
    let step = with(|panel| {
        let moment = Moment {
            pointer,
            is_down: state < 0,
            was_clicked: state & 1 != 0,
            is_busy: panel.busy > 0 || is_dragging,
            now_ms: presence::awake_ms(),
        };
        let step = panel.watch.step(&panel.docked, panel.delay_ms, &moment);
        (step, panel.hwnd, panel.strip, panel.docked.trigger)
    });
    let Some((step, hwnd, strip, [x, y, w, h])) = step else { return };
    match step {
        Step::Stay => {}
        Step::ComeOut | Step::Expect
            if is_asking(hwnd) || presence::is_fullscreen_at(pointer.0, pointer.1) =>
        {
            with(|panel| panel.watch.went_away());
        }
        Step::ComeOut => come_out(|watch| watch.came_out(false), true),
        Step::GoAway => go_away(),
        Step::Expect => unsafe {
            // into the screen, not beyond it
            let right_edge = with(|panel| panel.docked.edge) == Some(Edge::Right);
            let x = if right_edge { x + 1 - STRIP } else { x };
            let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(strip, Some(HWND_TOPMOST), x, y, w.max(STRIP), h.max(STRIP), flags);
        },
        Step::Relax => unsafe {
            let _ = ShowWindow(strip, SW_HIDE);
        },
    }
}

/// After the user has moved it or changed its size.
fn settle(hwnd: HWND) {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
        return;
    }
    let place = [r.left, r.top, r.right - r.left, r.bottom - r.top];
    let screens = screens();
    let docked = with(|panel| {
        if place == panel.docked.place {
            // only a click
            return None;
        }
        let (edge, scale) = (panel.docked.edge, scale_of(hwnd));
        let is_sizing = panel.is_sizing;
        let docked =
            if is_sizing { dock(edge, place, scale, &screens) } else { let_go(place, scale, &screens) };
        panel.docked = docked?;
        Some(panel.docked)
    });
    if let Some(Some(docked)) = docked {
        put(hwnd, docked.place);
        app::panel_was_placed(&docked);
    }
}

fn hit_test(hwnd: HWND, l: LPARAM) -> u32 {
    let mut point = POINT { x: low(l), y: high(l) };
    let mut client = RECT::default();
    unsafe {
        let _ = ScreenToClient(hwnd, &mut point);
        let _ = GetClientRect(hwnd, &mut client);
    }
    let (Some(edge), scale) = (with(|panel| panel.docked.edge), scale_of(hwnd)) else { return HTCLIENT };
    let border = (BORDER * scale) as i32;
    // the side at the edge of the screen stays there
    let left = point.x < border && edge != Edge::Left;
    let right = point.x >= client.right - border && edge != Edge::Right;
    let top = point.y < border && edge != Edge::Top;
    let bottom = point.y >= client.bottom - border;
    match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ if app::can_grab_panel(point.x as f32 / scale, point.y as f32 / scale) => HTCAPTION,
        _ => HTCLIENT,
    }
}

/// It is only there to be dropped on.
extern "system" fn strip_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

extern "system" fn wndproc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let position = || (low(l) as f32 / scale_of(hwnd), high(l) as f32 / scale_of(hwnd));
    unsafe {
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let canvas = with(|panel| panel.canvas.take()).flatten();
                let canvas = app::paint_panel(hwnd, canvas);
                with(|panel| panel.canvas = canvas);
                let _ = EndPaint(hwnd, &ps);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            // other programs can ask every window to close
            WM_CLOSE | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP | WM_NCLBUTTONDBLCLK => {}
            WM_TIMER => look(),
            WM_NCHITTEST => return LRESULT(hit_test(hwnd, l) as isize),
            WM_GETMINMAXINFO => {
                let px = |v: f32| (v * scale_of(hwnd)).round() as i32;
                (*(l.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: px(MIN_SIZE.0), y: px(MIN_SIZE.1) };
            }
            WM_SIZE => {
                with(|panel| {
                    let resized =
                        panel.canvas.as_mut().map(|canvas| canvas.resize(hwnd, scale_of(hwnd)).is_ok());
                    if resized == Some(false) {
                        panel.canvas = None;
                    }
                });
                redraw();
            }
            WM_ENTERSIZEMOVE => {
                with(|panel| (panel.busy, panel.is_sizing) = (panel.busy + 1, false));
            }
            WM_SIZING => {
                with(|panel| panel.is_sizing = true);
            }
            WM_EXITSIZEMOVE => {
                with(|panel| panel.busy = panel.busy.saturating_sub(1));
                settle(hwnd);
            }
            WM_DPICHANGED => {
                let is_held = with(|panel| {
                    panel.canvas = None;
                    panel.busy > 0
                });
                if is_held == Some(true) {
                    // on its way to another screen
                    let r = &*(l.0 as *const RECT);
                    put(hwnd, [r.left, r.top, r.right - r.left, r.bottom - r.top]);
                } else {
                    dock_again();
                }
                redraw();
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                // not out of the hand of the user
                if with(|panel| panel.busy) == Some(0) {
                    dock_again();
                }
                redraw();
            }
            WM_TELL => come_out_for(READ_MS),

            WM_MOUSEMOVE => {
                track_leaving(hwnd, TME_LEAVE);
                const LEFT_BUTTON: usize = 1;
                let is_up = w.0 & LEFT_BUTTON == 0;
                if is_up && with(|panel| std::mem::take(&mut panel.mouse_down)) == Some(true) {
                    app::on_panel_mouse(hwnd, Mouse::Lost);
                }
                let (x, y) = position();
                app::on_panel_mouse(hwnd, Mouse::Move(x, y));
            }
            WM_MOUSELEAVE => app::on_panel_mouse(hwnd, Mouse::Leave),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                SetCapture(hwnd);
                with(|panel| panel.mouse_down = true);
                let (x, y) = position();
                let is_double = message == WM_LBUTTONDBLCLK;
                app::on_panel_mouse(hwnd, if is_double { Mouse::Double(x, y) } else { Mouse::Down(x, y) });
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                with(|panel| panel.mouse_down = false);
                app::on_panel_mouse(hwnd, Mouse::Up);
            }
            WM_RBUTTONUP => {
                let (x, y) = position();
                app::on_panel_mouse(hwnd, Mouse::Right(x, y));
            }
            WM_MOUSEWHEEL => {
                let notches = (w.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                app::on_panel_mouse(hwnd, Mouse::Wheel(-notches * 3.0 * ROW));
            }
            _ => return DefWindowProcW(hwnd, message, w, l),
        }
    }
    LRESULT(0)
}
