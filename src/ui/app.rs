//! The main window: title bar, navigation rail and the page that is showing.
//!
//! Win32 calls that send messages back to us run only after the borrow of `APP` has ended.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde::Serialize;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_UPDATENOW,
    RedrawWindow, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE,
    TME_NONCLIENT, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS, TrackMouseEvent, VIRTUAL_KEY, VK_CONTROL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::Shell::{NIN_SELECT, NINF_KEY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, Result, w};

use super::demo;
use super::dialog::{self, Dialog};
use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::isolation_page::IsolationPage;
use super::isolator::{Isolator, Order as IsolationOrder};
use super::launch_page::{self, At, LaunchPage};
use super::layout::{self, Frame, Rect};
use super::list::{ListKey, ROW};
use super::note::{self, WM_NOTE_DONE};
use super::overview_page::{OverviewPage, Picture, crop, fit, task_in};
use super::page::{Command, Context, Effect, MenuId, Mouse, PageView, Pick, Pointer, PushStatus, rail_page};
use super::panel;
use super::popup::{MenuItem, show_menu};
use super::recent::{RecentPage, range_width, search_box};
use super::restore_page::{ICON, RestorePage};
use super::search;
use super::settings::SettingsPage;
use super::theme::{self, Rgb, Theme, WHITE};
use super::toast::{self, WM_TOAST};
use super::tray::{self, Status as TrayStatus, TrayCommand, WM_TRAY};
use super::worker::{self, Chosen, Icons, Mailbox, News, PlanRequest, Sources, Tools, WM_NEWS};
use super::workspace_page::WorkspacePage;
use crate::agents::Session;
use crate::args::Args;
use crate::capture::ProcId;
use crate::config::{Config, Opened, PanelSettings, Sound};
use crate::hiding::{Hiding, Order as BrowserOrder};
use crate::history::path_key;
use crate::isolating::Work;
use crate::isolation::Isolation;
use crate::launcher::Launcher;
use crate::names;
use crate::notify::{self, Kind, Moment, Notifier, Rules};
use crate::overview::{grid, open_folders};
use crate::panel::{Area, Docked, Screen};
use crate::rail::RailPage;
use crate::recording::{Order, Recording};
use crate::restore::{Job, Row, Status, should_popup};
use crate::snap;
use crate::snapshot::{SessionKey, Store};
use crate::storage::{self, Loaded, Paths};
use crate::terminal::{FoundTerminals, LaunchError};
use crate::text::{self, Lang, Text, t};
use crate::watch::Watch;
use crate::win::drop::{self, Dragged};
use crate::win::icon::{self, Image};
use crate::win::thumbnail::Thumbnail;
use crate::win::{autostart, clipboard, embed, instance, pick, presence, session, sound, time, window};
use crate::workspace::{Item, Window, Workspace, Workspaces};

const CLASS: PCWSTR = w!("whereleft.main");
const LOGO: f32 = 16.0;
/// The usual Windows red behind the close button.
const CLOSE_HOVER: Rgb = Rgb(0xc42b1c);
/// So close to the edge of the screen the window goes there by itself.
const SNAP: f32 = 16.0;
/// Windows Terminal does not get any narrower.
const NARROWEST: f32 = 480.0;
/// Keeps "2 minutes ago" up to date.
const CLOCK_TIMER: usize = 1;
/// Notices terminals that were opened or closed while a page is on display that shows them.
const TERMINALS_TIMER: usize = 2;
/// The settings could not be saved: try again.
const SAVE_TIMER: usize = 4;
/// What is on the launch page has to be saved.
const ENTRIES_TIMER: usize = 5;
/// Sessions that wait may have to be told about.
const REMINDER_TIMER: usize = 3;
const MUTED_FOR: Duration = Duration::from_secs(3_600);
/// `MK_LBUTTON`: the left button is down while the mouse moves.
const LEFT_BUTTON: usize = 1;
/// The program was started again: come to the front.
const WM_WAKE: u32 = WM_APP + 4;
/// The tray icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Launch,
    Recent,
    Overview,
    Restore,
    Settings,
    /// Belongs to the launch page.
    Workspace,
    /// Belongs to the recent folders.
    Isolation,
}

/// The parts of the window that are the same on every page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Chrome {
    Nav(Page),
    Minimize,
    Maximize,
    Close,
}

/// What `remind` has to do.
struct Notice {
    is_new: bool,
    sound: Sound,
    toast: bool,
    content: toast::Content,
    theme: &'static Theme,
    fonts: Rc<Fonts>,
    /// Only when it is different from before.
    tray: Option<TrayStatus>,
    is_pending: bool,
}

struct App {
    hwnd: HWND,
    search: HWND,
    note: HWND,
    /// Where terminals live that have moved into the overview.
    dock: HWND,
    /// Windows is about to end all programs.
    ending: bool,
    /// The left button went down on our window and has not come up again.
    mouse_down: bool,
    /// While the edge of the screen holds the window that is being moved: where in it the pointer would be.
    grip: Option<(i32, i32)>,
    paths: Paths,
    config: Config,
    /// The last attempt to save the settings has failed.
    unsaved: bool,
    /// What is on the launch page has changed since it was saved, and the last attempt has failed.
    entries_due: bool,
    entries_unsaved: bool,
    workspaces_unsaved: bool,
    opened: Opened,
    found: FoundTerminals,
    mailbox: Mailbox,
    inbox: Receiver<News>,
    /// Number of the latest reload; answers to earlier ones are ignored.
    round: u32,
    reloaded: Option<Instant>,
    /// Every history file that is being read.
    history: Vec<PathBuf>,
    autostart: bool,
    /// Made-up data only, nothing is saved.
    demo: bool,
    /// Missing in the demo, or when Windows would not say who is signed in.
    recording: Option<Recording>,
    /// Missing in the demo. Follows the history files with these names, and what these accounts do.
    watch: Option<(Watch, Vec<PathBuf>, Vec<String>)>,
    /// Missing in the demo.
    hiding: Option<Hiding>,
    /// Missing in the demo. The other two are what it has told about.
    isolator: Option<Isolator>,
    isolation: Isolation,
    isolating: Option<Work>,
    isolation_page: IsolationPage,
    sessions: Vec<Session>,
    /// Before that nobody can say who is waiting.
    knows_sessions: bool,
    notifier: Notifier,
    /// What the notification is about, in its order.
    listed: Vec<ProcId>,
    muted_until: Option<Instant>,
    push: Option<PushStatus>,
    /// What the icon in the tray says.
    tray: Option<TrayStatus>,
    launch: LaunchPage,
    icons_loaded: Option<Instant>,
    /// In pixels.
    icons_size: u32,
    icons_round: u32,
    recent: RecentPage,
    overview: OverviewPage,
    /// What the overview shows, by window, and which window the picture is taken from.
    pictures: HashMap<isize, (isize, Thumbnail)>,
    /// The answer to what terminals are open is still on its way.
    looking: bool,
    restore: RestorePage,
    /// Who is signed in; `None` when Windows would not say.
    session: Option<SessionKey>,
    /// Number of the latest look at what can be restored, and when it was asked for.
    plan_round: u32,
    planned: Option<Instant>,
    /// It has not been answered yet.
    planning: bool,
    /// Come forward by ourselves as soon as there is something to restore.
    popup_waiting: bool,
    job: Arc<Job>,
    cancel: Arc<AtomicBool>,
    settings: SettingsPage,
    workspace: WorkspacePage,
    /// The workspace that is being opened, by its ID, and the one after that.
    opening: Option<u32>,
    opens_next: Option<(u32, bool)>,
    /// Where the user has asked for that.
    opens_at: At,
    /// Tells the one that looks after the current one, or still after the last one, to come to an end.
    opening_ends: Arc<AtomicBool>,
    /// Number of the latest look at the desktop.
    desktop_round: u32,
    fonts: Rc<Fonts>,
    canvas: Option<Canvas>,
    theme: &'static Theme,
    lang: Lang,
    scale: f32,
    /// In the title bar.
    logo: Option<Image>,
    page: Page,
    active: bool,
    hover: Option<Chrome>,
    pressed: Option<Chrome>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The message Explorer sends when it has (re)started and lost all icons.
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// `None` before the window is ready and while a message is already being handled.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn run(args: Args) -> Result<()> {
    if !args.demo && instance::claim().is_none() {
        if !args.tray {
            instance::notify_other(CLASS, WM_WAKE);
        }
        return Ok(());
    }
    unsafe {
        OleInitialize(None)?;
        // no "insert a disk" dialogs while looking for folders
        SetErrorMode(SEM_FAILCRITICALERRORS);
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
        let loaded = if args.demo {
            Loaded { value: demo::config(), recovered: false }
        } else {
            storage::load_or_default::<Config>(&paths.config())
        };
        if loaded.recovered {
            storage::log(&paths, "config.json was unreadable and has been renamed to config.json.bad");
        }
        let config = loaded.value;
        let [x, y, width, height] =
            layout::initial_window(config.window, &work_areas(), window_size(layout::DEFAULT_SIZE, None));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("whereleft"),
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
        let (sender, inbox) = channel();
        let opened = storage::load_or_default::<Opened>(&paths.opened()).value;
        let lang = Lang::pick(config.language);
        let entries = if args.demo {
            Loaded { value: demo::launcher(lang), recovered: false }
        } else {
            storage::load_or_default::<Launcher>(&paths.launcher())
        };
        if entries.recovered {
            storage::log(&paths, "launcher.json was unreadable and has been renamed to launcher.json.bad");
        }
        let workspaces = if args.demo {
            Loaded { value: demo::workspaces(lang), recovered: false }
        } else {
            storage::load_or_default::<Workspaces>(&paths.workspaces())
        };
        if workspaces.recovered {
            storage::log(
                &paths,
                "workspaces.json was unreadable and has been renamed to workspaces.json.bad",
            );
        }
        let launcher = entries.value.ready(t(lang, Text::Frequent));
        let mut launch = LaunchPage::new(launcher, workspaces.value.ready());
        let lost = [(entries.recovered, Text::EntriesLost), (workspaces.recovered, Text::WorkspacesLost)];
        let lost: Vec<&str> =
            lost.iter().filter(|(is_lost, _)| *is_lost).map(|(_, text)| t(lang, *text)).collect();
        if !lost.is_empty() {
            launch.complain(lost.join(" · "), true);
        }
        let mut app = App {
            hwnd,
            search: search::create(hwnd, instance)?,
            note: note::create(hwnd, instance)?,
            dock: embed::create_dock(hwnd, instance)?,
            ending: false,
            mouse_down: false,
            grip: None,
            opened,
            found: FoundTerminals::default(),
            mailbox: Mailbox::new(hwnd, sender),
            inbox,
            round: 0,
            reloaded: None,
            watch: None,
            hiding: None,
            isolator: None,
            isolation: if args.demo { demo::isolation(lang) } else { Isolation::default() },
            isolating: None,
            isolation_page: IsolationPage::default(),
            sessions: vec![],
            knows_sessions: false,
            notifier: Notifier::default(),
            listed: vec![],
            muted_until: None,
            push: None,
            tray: None,
            launch,
            icons_loaded: None,
            icons_size: 0,
            icons_round: 0,
            recent: RecentPage::default(),
            overview: OverviewPage::default(),
            pictures: HashMap::new(),
            looking: false,
            restore: RestorePage::default(),
            session: None,
            plan_round: 0,
            planned: None,
            planning: false,
            popup_waiting: args.tray && config.popup_after_login,
            job: Arc::default(),
            cancel: Arc::default(),
            settings: SettingsPage::default(),
            workspace: WorkspacePage::default(),
            opening: None,
            opens_next: None,
            opens_at: At::Window,
            opening_ends: Arc::default(),
            desktop_round: 0,
            history: vec![],
            autostart: false,
            demo: args.demo,
            recording: None,
            page: rail_page(config.rail.first()).0,
            theme: theme::pick(config.theme, system_is_dark()),
            lang,
            paths,
            config,
            unsaved: false,
            entries_due: false,
            entries_unsaved: false,
            workspaces_unsaved: false,
            fonts: Rc::new(Fonts::new()?),
            canvas: None,
            scale: scale_of(hwnd),
            logo: load_logo(scale_of(hwnd)),
            active: true,
            hover: None,
            pressed: None,
        };
        if loaded.recovered {
            app.recent.message = Some(t(app.lang, Text::SettingsLost).to_string());
        }
        APP.set(Some(app));
        embed::release_on_crash();
        if let Err(error) = drop::accept(hwnd, on_dragged) {
            with(|app| storage::log(&app.paths, &format!("accepting files failed: {error}")));
        }
        apply_look();
        // recalculate the frame now that the title bar is ours
        let unchanged = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | unchanged)?;
        if !args.demo {
            TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            add_to_tray(hwnd);
            with(|app| {
                // each of these can fail without the others being any less useful
                for (step, result) in [
                    ("following the moved program", autostart::refresh_path()),
                    ("asking to be ended last", session::end_last()),
                    ("watching for the lock screen", session::watch(hwnd)),
                ] {
                    if let Err(error) = result {
                        storage::log(&app.paths, &format!("{step} failed: {error}"));
                    }
                }
                match session::current_session() {
                    Ok(session) => {
                        let paused = !app.config.record;
                        app.recording = Some(Recording::start(app.paths.clone(), session, paused));
                        app.session = Some(session);
                    }
                    Err(error) => storage::log(&app.paths, &format!("starting to record failed: {error}")),
                }
                if app.popup_waiting {
                    app.plan();
                }
                app.watch_sessions();
                app.hiding = Some(worker::keep_hidden(app.mailbox.clone()));
                app.isolator = Some(Isolator::start(app.mailbox.clone(), app.paths.clone()));
                app.tell_hiding(BrowserOrder::Auto(app.config.hide_browsers));
            });
            open_panel(false);
        }
        if !args.tray {
            show(hwnd);
            ask_about_autostart(hwnd);
        }

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        embed::release_all();
        toast::hide();
        panel::close();
        with(App::save_entries_now);
        if let Some(hiding) = with(|app| app.hiding.take()).flatten() {
            hiding.finish();
        }
        APP.set(None);
    }
    Ok(())
}

/// Shows the window only once it has been painted, so that it never flashes white.
fn show(hwnd: HWND) {
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        return;
    }
    with(|app| {
        app.autostart = app.demo || autostart::is_enabled();
        app.refresh();
    });
    unsafe {
        SetTimer(Some(hwnd), CLOCK_TIMER, 30_000, None);
    }
    let cloak = |on: bool| unsafe {
        let on = BOOL::from(on);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const on).cast(), size_of::<BOOL>() as u32);
    };
    cloak(true);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        let _ = SetForegroundWindow(hwnd);
    }
    cloak(false);
}

/// The program stays in the notification area; what is only needed for drawing is given back.
fn hide(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = KillTimer(Some(hwnd), CLOCK_TIMER);
        let _ = KillTimer(Some(hwnd), TERMINALS_TIMER);
    }
    if let Some(dock) = with(|app| app.dock) {
        // nobody sees what those inside draw
        embed::hide(dock);
    }
    with(|app| {
        app.canvas = None;
        app.pictures.clear();
        // the panel can come out at any time
        if !panel::is_on() {
            app.forget_icons();
        }
        app.forget_plan();
        // the old ones hold on to some 9 MB for rendering
        if let Ok(fonts) = Fonts::new() {
            app.fonts = Rc::new(fonts);
        }
    });
}

fn switch_to(page: Page) {
    let Some(hwnd) = with(|app| {
        app.page = page;
        app.refresh();
        app.redraw();
        app.hwnd
    }) else {
        return;
    };
    place_search();
    focus(hwnd);
}

fn ask_about_autostart(hwnd: HWND) {
    let Some((lang, false, false)) = with(|app| (app.lang, app.config.autostart_asked, app.demo)) else {
        return;
    };
    let yes = ask(
        hwnd,
        Dialog {
            title: t(lang, Text::AskAutostart).into(),
            text: vec![t(lang, Text::AskAutostartWhy).into()],
            input: None,
            ok: t(lang, Text::Yes).into(),
            cancel: Some(t(lang, Text::NotNow).into()),
        },
    );
    with(|app| {
        app.config.autostart_asked = true;
        app.save_config();
    });
    if yes.is_some() {
        run_command(hwnd, Command::SetAutostart(true));
    }
}

fn ask(hwnd: HWND, dialog: Dialog) -> Option<String> {
    let (theme, fonts) = with(|app| (app.theme, app.fonts.clone()))?;
    alone(hwnd, || dialog::show(hwnd, dialog, theme, &fonts))
}

/// Windows lets only the owner of a question wait for the answer. The window and the panel both do here, because
/// there can be only one question at a time.
fn alone<R>(owner: HWND, question: impl FnOnce() -> R) -> R {
    let mut others = vec![with(|app| app.hwnd), panel::window()];
    others.retain(|other| {
        other.is_some_and(|other| other != owner && unsafe { IsWindowEnabled(other) }.as_bool())
    });
    let enable = |on| {
        for other in others.iter().flatten() {
            unsafe {
                let _ = EnableWindow(*other, on);
            }
        }
    };
    enable(false);
    let answer = question();
    enable(true);
    answer
}

/// Handles something the user did, then carries out what the page asks for.
fn act(event: impl FnOnce(&mut App) -> Effect) {
    if let Some(hwnd) = with(|app| app.hwnd) {
        act_in(hwnd, event);
    }
}

/// The same for the window or the panel.
fn act_in(place: HWND, event: impl FnOnce(&mut App) -> Effect) {
    let is_in_panel = panel::is(place);
    let handled = with(|app| {
        app.launch.at = if is_in_panel { At::Panel } else { At::Window };
        (app.hwnd, app.config.reminders.sound.clone(), event(app))
    });
    let Some((hwnd, before, effect)) = handled else { return };
    if !matches!(effect, Effect::None) {
        with(|app| app.redraw());
        place_note();
    }
    match effect {
        Effect::None | Effect::Redraw => {}
        Effect::Save => {
            with(|app| {
                app.save_config();
                app.tell_hiding(BrowserOrder::Auto(app.config.hide_browsers));
                match app.page {
                    // the lists of folders and files are among the settings
                    Page::Settings => app.reload(),
                    // the answer on its way does not know about the change
                    Page::Restore if app.planning => app.plan(),
                    _ => {}
                }
            });
            refresh_look();
            open_panel(true);
            if with(|app| app.config.embed_terminals) == Some(false) {
                embed::release_all();
            }
            // lets the user hear what has just been chosen
            let chosen = with(|app| app.config.reminders.sound.clone()).filter(|chosen| *chosen != before);
            if let Some(chosen) = chosen {
                sound::play(&chosen);
            }
            remind(hwnd);
        }
        Effect::SaveEntries => {
            with(|app| {
                app.save_entries();
                if app.launch.lacks_icons() {
                    app.load_icons();
                }
            });
        }
        Effect::SaveWorkspaces => {
            with(|app| {
                app.workspace.follow(&app.launch.workspaces);
                app.save_workspaces();
            });
        }
        Effect::Run(command) if is_in_panel => {
            if matches!(
                command,
                Command::Launch(..)
                    | Command::Open { .. }
                    | Command::Reveal(_)
                    | Command::OpenWorkspace(..)
                    | Command::EditWorkspace(..)
            ) {
                panel::leave_soon();
            }
            let needs_keyboard =
                matches!(command, Command::Menu { .. } | Command::Ask { .. } | Command::Pick(_));
            if needs_keyboard {
                panel::begin();
            }
            run_command(place, command);
            if needs_keyboard {
                panel::end();
            }
        }
        Effect::Run(command) => run_command(hwnd, command),
    }
}

/// As the settings want it.
fn open_panel(is_new: bool) {
    let Some(settings) = with(|app| (!app.demo).then(|| app.config.panel.clone())).flatten() else { return };
    let result = panel::apply(&settings, is_new);
    with(|app| {
        if let Err(error) = result {
            storage::log(&app.paths, &format!("the panel failed: {error}"));
        }
        if panel::is_on() && app.icons_loaded.is_none() {
            app.load_icons();
        }
    });
}

/// Follows changes of the theme and the language, whether made here or in Windows.
fn refresh_look() {
    let changed = with(|app| {
        let look = (theme::pick(app.config.theme, system_is_dark()), Lang::pick(app.config.language));
        let changed = (app.theme, app.lang) != look;
        (app.theme, app.lang) = look;
        changed
    });
    if changed == Some(true) {
        apply_look();
    }
}

fn run_command(hwnd: HWND, command: Command) {
    // a notification or the tray can lead to another page while a question is open
    let Some(asking) = with(|app| if panel::is(hwnd) { Page::Launch } else { app.page }) else { return };
    match command {
        Command::Menu { id, anchor, items } => {
            let Some((theme, fonts)) = with(|app| (app.theme, app.fonts.clone())) else { return };
            // the keys meant for the menu must not reach a terminal
            let in_terminal = embed::focused().is_some();
            if in_terminal {
                unsafe {
                    let _ = SetFocus(Some(hwnd));
                }
            }
            let chosen = show_menu(hwnd, anchor, items, theme, &fonts);
            if in_terminal {
                focus(hwnd);
            }
            if let Some(index) = chosen {
                act_in(hwnd, |app| match id {
                    MenuId::Rail(page) => app.chosen_on_rail(page, index),
                    _ => app.on_page(asking, |page, _, cx| page.chosen(id, index, cx)),
                });
            }
        }
        Command::Open { dirs, terminal, mode } => {
            with(|app| match app.chosen_environments() {
                Some(isolation) => worker::open(app.mailbox.clone(), isolation, terminal, mode, dirs),
                None => app.recent.opening_done(&dirs),
            });
        }
        Command::ShowFolder(dir) => {
            with(|app| worker::show_folder(app.mailbox.clone(), dir));
        }
        Command::Reveal(path) => {
            with(|app| worker::reveal(app.mailbox.clone(), path));
        }
        Command::AddEntries(paths, to) => {
            with(|app| worker::add_entries(app.mailbox.clone(), paths, to));
        }
        Command::Launch(entry, as_admin) => {
            with(|app| {
                if !app.demo {
                    worker::launch(app.mailbox.clone(), entry, as_admin);
                }
            });
        }
        Command::Copy(text) => {
            if let Err(error) = clipboard::copy(hwnd, &text) {
                with(|app| app.complain(error.message()));
            }
        }
        Command::Go(page) => {
            if page == Page::Settings {
                with(|app| app.settings.enter());
            }
            switch_to(page);
        }
        Command::TestPush => {
            with(|app| {
                if !app.demo {
                    app.push(t(app.lang, Text::TestText).to_string(), vec![]);
                    app.redraw();
                }
            });
        }
        Command::ReminderSettings => {
            with(|app| app.settings.show_reminders());
            switch_to(Page::Settings);
        }
        Command::SidebarSettings => {
            with(|app| app.settings.show_rail());
            switch_to(Page::Settings);
        }
        Command::SwitchTo(id) => {
            let is_on_display = with(|app| app.page) == Some(Page::Overview);
            if is_on_display && embed::guests().contains(&id) { embed::focus(id) } else { go_to(hwnd, id) }
        }
        Command::ShowBrowser(proc, id) => {
            with(|app| app.tell_hiding(BrowserOrder::Show(proc, id)));
        }
        Command::HideBrowser(proc) => {
            with(|app| app.tell_hiding(BrowserOrder::Hide(proc)));
        }
        Command::Arrange(mut ids) => {
            ids.retain(|id| window::can_be_placed(*id));
            if let Some((screen, _)) = screen(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }) {
                let cells = grid(ids.len(), screen.work, (NARROWEST * scale_of(hwnd)) as i32);
                worker::arrange(ids.into_iter().zip(cells).collect());
            }
        }
        Command::EditNote(key) => {
            let Some((note, text)) =
                with(|app| (app.note, app.config.notes.get(&key).cloned().unwrap_or_default()))
            else {
                return;
            };
            note::set_text(note, &text);
            with(|app| {
                let f = app.frame();
                app.recent.start_note(&key, &f);
                app.redraw();
            });
            place_note();
            if with(|app| app.recent.is_editing()) == Some(true) {
                note::show(note);
            }
        }
        Command::OpenWorkspace(id, only_open) => {
            with(|app| {
                app.opens_at = app.launch.at;
                app.open_workspace(id, only_open);
            });
        }
        Command::NewWorkspace => {
            let Some(name) = with(|app| {
                let name = app.launch.workspaces.free_name(t(app.lang, Text::Workspace));
                app.workspace = WorkspacePage::new(name.clone());
                name
            }) else {
                return;
            };
            switch_to(Page::Workspace);
            edit_name(&name);
        }
        Command::EditWorkspace(id, to_desktop) => {
            let opened = with(|app| {
                let workspace = app.launch.workspaces.get(id)?.clone();
                let page = if to_desktop { WorkspacePage::update } else { WorkspacePage::edit };
                app.workspace = page(workspace);
                Some(app.hwnd)
            });
            if let Some(window) = opened.flatten() {
                switch_to(Page::Workspace);
                if window != hwnd {
                    // the panel is too small for that
                    show(window);
                }
            }
        }
        Command::EditName(name) => edit_name(&name),
        Command::SaveWorkspace(replaces, name, windows) => {
            with(|app| app.put_workspace(replaces, name, windows));
            switch_to(Page::Launch);
        }
        Command::FocusSearch => {
            if let Some(search) = with(|app| app.search) {
                search::set_typing(search, true);
            }
        }
        Command::Pick(what) => {
            let pattern = match what {
                Pick::History => "*.jsonl",
                Pick::Sound => "*.wav",
                Pick::Entry { .. } => "*.exe;*.lnk;*.bat;*.cmd;*.com",
                Pick::NewPlace { .. } => "*.*",
                _ => "*.exe",
            };
            let picked =
                alone(hwnd, || if what.is_folder() { pick::folder(hwnd) } else { pick::file(hwnd, pattern) });
            match picked {
                Some(dir) if what == Pick::Folder => {
                    with(|app| app.add_folder(&dir));
                }
                Some(path) => {
                    act_in(hwnd, |app| app.on_page(asking, |page, _, cx| page.picked(what, path, cx)))
                }
                None => {}
            }
        }
        Command::Ask { prompt, dialog } => {
            if let Some(answer) = ask(hwnd, dialog) {
                act_in(hwnd, |app| app.on_page(asking, |page, _, cx| page.answered(prompt, answer, cx)));
            }
        }
        Command::ClearRecords => {
            with(|app| {
                app.tell_recording(Order::Clear);
                app.forget_plan();
            });
        }
        Command::Restore(rows) => {
            with(|app| {
                let Some(isolation) = app.chosen_environments() else { return app.restore.finished() };
                app.cancel = Arc::default();
                let (job, cancel) = (app.job.clone(), app.cancel.clone());
                worker::restore(app.mailbox.clone(), job, cancel, rows, app.config.clone(), isolation);
            });
        }
        Command::StopRestoring => {
            with(|app| app.cancel.store(true, Ordering::Relaxed));
        }
        Command::Isolate(order) => {
            with(|app| app.tell_isolator(order));
        }
        Command::StopIsolating => {
            with(|app| {
                if let Some(isolator) = &app.isolator {
                    isolator.stop();
                    app.isolating = Some(Work::TakingBack);
                }
            });
        }
        Command::LoadRecord => {
            with(App::plan);
        }
        Command::SetAutostart(on) => {
            let demo = with(|app| app.demo) == Some(true);
            let result = if demo { Ok(()) } else { autostart::set_enabled(on) };
            let Some(lang) = with(|app| {
                app.autostart = if demo { on } else { autostart::is_enabled() };
                app.redraw();
                app.lang
            }) else {
                return;
            };
            if let Err(error) = result {
                ask(
                    hwnd,
                    Dialog {
                        title: t(lang, Text::Autostart).into(),
                        text: vec![error.to_string()],
                        ok: t(lang, Text::Ok).into(),
                        ..Dialog::default()
                    },
                );
            }
        }
    }
}

/// Puts the text box on top of the name of the new workspace.
fn edit_name(name: &str) {
    let Some(note) = with(|app| {
        app.workspace.is_naming = true;
        app.redraw();
        app.note
    }) else {
        return;
    };
    note::set_text(note, name);
    place_note();
    note::show(note);
}

/// Files from File Explorer are on the window. Returns whether they can be dropped where they are.
fn on_dragged(dragged: Dragged) -> bool {
    let point = |app: &App, x: i32, y: i32| (x as f32 / app.scale, y as f32 / app.scale);
    match dragged {
        Dragged::Over(x, y) => with(|app| {
            let at = (app.page == Page::Launch).then(|| point(app, x, y));
            let can_drop = app.launch.hold(At::Window, at);
            app.redraw();
            can_drop
        }),
        Dragged::Away => with(|app| {
            app.launch.hold(At::Window, None);
            app.redraw();
            false
        }),
        Dragged::Dropped(paths, x, y) => {
            act(|app| {
                let at = point(app, x, y);
                if app.page == Page::Launch { app.launch.dropped(paths, at) } else { Effect::None }
            });
            Some(true)
        }
    }
    .unwrap_or(false)
}

pub(super) fn on_dragged_to_panel(hwnd: HWND, dragged: Dragged) -> bool {
    let scale = scale_of(hwnd);
    let hold = |at: Option<(f32, f32)>| {
        with(|app| {
            let can_drop = app.launch.hold(At::Panel, at);
            app.redraw();
            can_drop
        })
    };
    match dragged {
        Dragged::Over(x, y) => hold(Some((x as f32 / scale, y as f32 / scale))),
        Dragged::Away => hold(None),
        Dragged::Dropped(paths, x, y) => {
            act_in(hwnd, |app| app.launch.dropped(paths, (x as f32 / scale, y as f32 / scale)));
            Some(true)
        }
    }
    .unwrap_or(false)
}

pub(super) fn on_dropped_at_the_edge(hwnd: HWND, paths: Vec<PathBuf>) {
    act_in(hwnd, |app| app.launch.dropped_at_the_edge(paths));
}

pub(super) fn on_panel_mouse(hwnd: HWND, event: Mouse) {
    act_in(hwnd, |app| app.on_page(Page::Launch, |page, f, cx| page.mouse(event, f, cx)));
}

pub(super) fn paint_panel(hwnd: HWND, canvas: Option<Canvas>) -> Option<Canvas> {
    with(|app| {
        let canvas = canvas.or_else(|| Canvas::new(&app.fonts, hwnd, scale_of(hwnd)).ok())?;
        let (width, height) = canvas.size();
        let f = Frame {
            header: Rect::new(0.0, 0.0, width, 0.0),
            body: Rect::new(0.0, 0.0, width, height),
            ..Frame::default()
        };
        let before = std::mem::replace(&mut app.launch.at, At::Panel);
        let painted = canvas.paint(app.theme.bg, |c| {
            app.on_page_in(Page::Launch, &f, |page, f, cx| page.draw(c, f, cx));
            c.outline(f.body, 0.0, app.theme.edge);
        });
        app.launch.at = before;
        painted.ok().map(|()| canvas)
    })
    .flatten()
}

/// Without an answer it is better not to disturb.
pub(super) fn is_dragging_in_panel() -> bool {
    with(|app| app.launch.is_dragging_in_panel()).unwrap_or(true)
}

pub(super) fn can_grab_panel(x: f32, y: f32) -> bool {
    with(|app| app.launch.can_grab_panel(x, y)) == Some(true)
}

pub(super) fn panel_settings() -> Option<PanelSettings> {
    with(|app| app.config.panel.clone())
}

pub(super) fn panel_was_placed(docked: &Docked) {
    with(|app| {
        let panel = &mut app.config.panel;
        (panel.edge, panel.place, panel.scale) = (docked.edge, Some(docked.place), docked.scale);
        app.save_config();
        app.load_larger_icons();
    });
}

pub(super) fn panel_went_away() {
    with(|app| app.launch.panel_went_away());
}

pub(super) fn panel_comes_out() {
    with(|app| {
        let is_old = |time: Instant| time.elapsed() > Duration::from_secs(300);
        if app.icons_loaded.is_none_or(is_old) {
            app.load_icons();
        }
        app.load_larger_icons();
    });
}

/// The user wants to work in this terminal, wherever it is and whatever is on display.
fn go_to(hwnd: HWND, id: isize) {
    if !embed::guests().contains(&id) {
        return window::bring_forward(id);
    }
    if with(|app| app.page) != Some(Page::Overview) {
        switch_to(Page::Overview);
    }
    show(hwnd);
    with(|app| {
        let f = app.frame();
        app.overview.bring(id, &f, &app.config);
        app.redraw();
    });
    // it gets the keyboard once it is in its place
    unsafe {
        let _ = UpdateWindow(hwnd);
    }
    embed::focus(id);
}

fn go_to_session(hwnd: HWND, process: ProcId) {
    match with(|app| app.overview.tile_of(process).map(|tile| tile.id)).flatten() {
        Some(id) => go_to(hwnd, id),
        None => worker::show_program_of(process),
    }
}

/// Tells the user about sessions that need them, when it is time for that, and keeps the tray up to date.
fn remind(hwnd: HWND) {
    let Some(Some(notice)) = with(|app| app.knows_sessions.then(|| app.notice())) else { return };
    if notice.is_new {
        sound::play(&notice.sound);
    }
    if notice.is_new && notice.toast {
        toast::show(hwnd, notice.content, notice.theme, &notice.fonts);
    } else {
        toast::update(notice.content, notice.theme);
    }
    if let Some(status) = notice.tray {
        tray::update(hwnd, status);
    }
    unsafe {
        // the time on it has to be kept up to date
        if notice.is_pending || toast::is_visible() {
            SetTimer(Some(hwnd), REMINDER_TIMER, 1_000, None);
        } else {
            let _ = KillTimer(Some(hwnd), REMINDER_TIMER);
        }
    }
}

fn add_to_tray(hwnd: HWND) {
    if let Some(status) = with(|app| *app.tray.insert(app.tray_status())) {
        tray::add(hwnd, status);
    }
}

/// Puts the search box where the page wants it and gives everything the current colours and language.
fn apply_look() {
    let Some((search, note, theme, lang, scale)) = with(|app| {
        app.apply_theme();
        app.redraw();
        (app.search, app.note, app.theme, app.lang, app.scale)
    }) else {
        return;
    };
    search::set_look(search, theme, lang, scale);
    search::use_font(note);
    place_search();
}

fn place_search() {
    let Some((search, scale, area)) = with(|app| {
        let area = search_box(&app.frame(), range_width(&app.fonts, app.lang));
        (app.search, app.scale, (app.page == Page::Recent).then_some(area))
    }) else {
        return;
    };
    if let Some(area) = area {
        search::place(search, area, scale);
    }
    unsafe {
        let _ = ShowWindow(search, if area.is_some() { SW_SHOWNA } else { SW_HIDE });
    }
    place_note();
}

/// Moves the terminals that live in the overview to where their pictures would be.
fn place_guests() {
    let Some((hwnd, dock, places)) = with(|app| (app.hwnd, app.dock, app.guest_places())) else { return };
    let Some((body, places)) = places else { return embed::hide(dock) };
    let in_front = unsafe { GetForegroundWindow() } == hwnd;
    if embed::show(dock, body, &places, in_front) {
        // there is no picture of those that have moved in
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Keeps the box for the note on its row, or on the name of a workspace. Once that is out of sight, the editing
/// is over.
fn place_note() {
    let Some((note, scale, area)) = with(|app| {
        let area = match app.page {
            Page::Recent => app.recent.note_box(&app.frame()),
            Page::Workspace => app.workspace.name_box(&app.frame()),
            _ => None,
        };
        (app.note, app.scale, area)
    }) else {
        return;
    };
    match area {
        Some(area) => search::place(note, area, scale),
        None => finish_note(true),
    }
}

fn finish_note(save: bool) {
    let Some((hwnd, note, is_note, is_name)) =
        with(|app| (app.hwnd, app.note, app.recent.is_editing(), app.workspace.is_naming))
    else {
        return;
    };
    let text = save.then(|| search::text(note));
    if is_name {
        act(|app| app.workspace.named(text));
    } else if is_note {
        act(|app| app.recent.note_done(text, &mut app.config));
    }
    if unsafe { GetFocus() } == note {
        focus(hwnd);
    }
    note::hide(note);
}

impl App {
    /// Runs `f` with the page on display and what it needs to know.
    fn with_page<R>(&mut self, f: impl FnOnce(&mut dyn PageView, &Frame, &mut Context) -> R) -> R {
        self.on_page(self.page, f)
    }

    fn on_page<R>(&mut self, page: Page, f: impl FnOnce(&mut dyn PageView, &Frame, &mut Context) -> R) -> R {
        let frame = self.frame();
        self.on_page_in(page, &frame, f)
    }

    fn on_page_in<R>(
        &mut self,
        page: Page,
        frame: &Frame,
        f: impl FnOnce(&mut dyn PageView, &Frame, &mut Context) -> R,
    ) -> R {
        let page: &mut dyn PageView = match page {
            Page::Launch => &mut self.launch,
            Page::Recent => &mut self.recent,
            Page::Overview => &mut self.overview,
            Page::Restore => &mut self.restore,
            Page::Settings => &mut self.settings,
            Page::Workspace => &mut self.workspace,
            Page::Isolation => &mut self.isolation_page,
        };
        let mut cx = Context {
            config: &mut self.config,
            found: &self.found,
            sessions: &self.sessions,
            history: &self.history,
            isolation: &self.isolation,
            isolating: self.isolating.as_ref(),
            autostart: self.autostart,
            push: self.push,
            theme: self.theme,
            lang: self.lang,
        };
        f(page, frame, &mut cx)
    }

    /// Shows why something did not work.
    fn complain(&mut self, message: String) {
        let is_in_panel = self.launch.at == At::Panel;
        if is_in_panel || self.page == Page::Launch {
            self.launch.complain(message, false);
        } else if self.page == Page::Isolation {
            self.isolation_page.message = Some(message);
        } else {
            self.recent.message = Some(message);
        }
        if is_in_panel {
            panel::stay();
        }
        self.redraw();
    }

    fn reload(&mut self) {
        self.round += 1;
        self.reloaded = Some(Instant::now());
        if self.demo {
            self.isolation = demo::isolation(self.lang);
            self.recent.load(demo::listing(self.lang), &self.config);
            self.recent.set_open(demo::open(self.lang));
            return;
        }
        self.watch_sessions();
        let sources = Sources {
            history_files: self.config.history_files.clone(),
            added: [self.config.added_dirs.as_slice(), &self.config.favorites].concat(),
            opened: self.opened.times.iter().map(|(path, time)| (path.clone(), *time)).collect(),
            accounts: self.isolated_accounts(),
        };
        worker::reload(self.mailbox.clone(), self.round, sources);
    }

    /// Their identifiers.
    fn isolated_accounts(&self) -> Vec<String> {
        let ready = self.isolation.environments.iter().filter(|environment| environment.is_ready());
        ready.map(|environment| environment.user.clone()).collect()
    }

    /// Begins again when the user has changed where the files of Claude Code are.
    fn watch_sessions(&mut self) {
        let files = &self.config.history_files;
        let accounts = self.isolated_accounts();
        let is_same =
            |(_, other, others): &(Watch, Vec<PathBuf>, Vec<String>)| (other, others) == (files, &accounts);
        if !self.watch.as_ref().is_some_and(is_same) {
            let watch = worker::watch_sessions(self.mailbox.clone(), files.clone(), accounts.clone());
            self.watch = Some((watch, files.clone(), accounts));
        }
    }

    /// Claude Code may have been used and programs opened since the window was last in front.
    fn refresh(&mut self) {
        let is_old = |time: Option<Instant>| time.is_none_or(|time| time.elapsed() > Duration::from_secs(2));
        if is_old(self.reloaded) {
            self.reload();
        }
        if self.page == Page::Restore && is_old(self.planned) {
            self.plan();
        }
        if self.page == Page::Launch && is_old(self.icons_loaded) {
            self.load_icons();
        }
        if self.page == Page::Workspace {
            self.look_at_desktop();
        }
        let interval = match self.page {
            Page::Overview => 2_000,
            Page::Recent => 5_000,
            _ => return,
        };
        self.look_for_terminals();
        unsafe {
            SetTimer(Some(self.hwnd), TERMINALS_TIMER, interval, None);
        }
    }

    fn rules(&self) -> Rules {
        const MINUTE: i64 = 60_000;
        let wanted = &self.config.reminders;
        Rules {
            on_wait: wanted.on_wait,
            on_done: wanted.on_done,
            alert: wanted.toast || wanted.sound != Sound::Off,
            push: wanted.push,
            push_after_ms: i64::from(wanted.push_after) * MINUTE,
            away_after_ms: (wanted.push_away > 0).then(|| i64::from(wanted.push_away) * MINUTE),
        }
    }

    /// Sends a message to the user's phone.
    fn push(&mut self, text: String, about: Vec<(ProcId, i64)>) {
        self.push = Some(PushStatus::Sending);
        worker::push(self.mailbox.clone(), self.config.reminders.clone(), text, about);
    }

    fn push_about(&mut self, sessions: &[(ProcId, Kind)]) {
        let line = |(process, kind): &(ProcId, Kind)| {
            let session = self.sessions.iter().find(|session| session.proc == *process)?;
            let name = names::name_of(&self.config.session_names, session);
            let line = text::push_line(self.lang, *kind, &session.folder(), &session.label(name));
            Some((line, (session.proc, session.since_ms)))
        };
        let (lines, about): (Vec<String>, Vec<_>) = sessions.iter().filter_map(line).unzip();
        if !lines.is_empty() {
            self.push(lines.join("\n"), about);
        }
    }

    fn is_muted(&self) -> bool {
        self.muted_until.is_some_and(|end| Instant::now() < end)
    }

    fn moment(&self) -> Moment {
        let front = unsafe { GetForegroundWindow() };
        let front = if front == self.hwnd { embed::focused() } else { Some(front.0 as isize) };
        let in_front = self.overview.tiles().iter().find(|tile| Some(tile.id) == front && tile.one_tab);
        Moment {
            now_ms: presence::awake_ms(),
            idle_ms: presence::idle_ms(),
            locked: session::is_locked(),
            fullscreen: presence::is_fullscreen(),
            muted: self.is_muted(),
            in_front: in_front.map(|tile| tile.agents.clone()).unwrap_or_default(),
        }
    }

    fn notice(&mut self) -> Notice {
        let (rules, moment) = (self.rules(), self.moment());
        let events = self.notifier.on(&self.sessions, &rules, &moment);
        self.push_about(&events.push);
        if moment.muted || !toast::is_visible() {
            self.listed.clear();
        }
        let is_new = !events.alert.is_empty();
        if is_new {
            // the new ones first, and then whoever else is waiting
            let waiting = self.sessions.iter().filter(|session| session.is_waiting());
            let known = std::mem::take(&mut self.listed);
            for process in events.alert.into_iter().chain(known).chain(waiting.map(|session| session.proc)) {
                if !self.listed.contains(&process) {
                    self.listed.push(process);
                }
            }
        }
        let status = self.tray_status();
        Notice {
            is_new,
            sound: self.config.reminders.sound.clone(),
            toast: self.config.reminders.toast,
            content: self.toast_content(&rules),
            theme: self.theme,
            fonts: self.fonts.clone(),
            tray: (self.tray.replace(status) != Some(status)).then_some(status),
            is_pending: self.notifier.is_pending(),
        }
    }

    fn toast_content(&self, rules: &Rules) -> toast::Content {
        let needs = |process: &ProcId| {
            let session = self.sessions.iter().find(|session| session.proc == *process)?;
            Some((session, self.notifier.needs(*process, rules)?))
        };
        let listed: Vec<(&Session, Kind)> = self.listed.iter().filter_map(needs).collect();
        toast::content(self.lang, &listed, time::now_ms(), |session| {
            let name = names::name_of(&self.config.session_names, session);
            if !name.is_empty() {
                return session.label(name);
            }
            // the title is that of the tab on display
            let tile = self.overview.tile_of(session.proc).filter(|tile| tile.one_tab);
            session.label(tile.map_or("", |tile| task_in(&tile.title, &session.folder())))
        })
    }

    fn tray_status(&self) -> TrayStatus {
        TrayStatus {
            lang: self.lang,
            waiting: self.sessions.iter().filter(|session| session.is_waiting()).count(),
            muted: self.is_muted(),
            paused: !self.config.record,
        }
    }

    /// The list of folders says which of them are open.
    fn mark_open(&mut self) {
        self.recent.set_open(open_folders(self.overview.tiles(), &self.sessions));
    }

    /// The demo has none, because it must not show real ones.
    fn look_for_terminals(&mut self) {
        if self.demo {
            self.overview.load(vec![], &self.config);
        } else if !std::mem::replace(&mut self.looking, true) {
            worker::look_for_terminals(self.mailbox.clone());
        }
    }

    /// Windows draws the pictures on top of what we have drawn.
    fn place_pictures(&mut self) {
        if self.page != Page::Overview {
            self.pictures.clear();
            return;
        }
        let f = self.frame();
        let inside = embed::guests();
        let mut wanted = Vec::new();
        for Picture { id, area, seen, .. } in self.overview.pictures(&f, &self.config) {
            // of those on the stage there is more than a picture
            let source = embed::stand_of(id).or((!inside.contains(&id)).then_some(id));
            wanted.extend(source.map(|source| (id, source, area, seen.clip(f.body))));
        }
        let (webs, row) = self.overview.web_pictures(&f, &self.config);
        wanted.extend(webs.into_iter().map(|(id, area)| (id, id, area, area.clip(row))));
        self.pictures
            .retain(|id, (source, _)| wanted.iter().any(|(wanted, from, ..)| wanted == id && from == source));
        for (id, source, area, seen) in wanted {
            if !self.pictures.contains_key(&id) {
                // closed since we looked: the next look will notice
                let Some(picture) = Thumbnail::new(self.hwnd, source) else { continue };
                self.pictures.insert(id, (source, picture));
            }
            let picture = &self.pictures[&id].1;
            let (width, height) = picture.size().unwrap_or_default();
            let source = (width as f32, height as f32);
            // inside the frame around it
            let area = self.physical(area.center(area.w - 2.0, area.h - 2.0));
            let place = crop(fit(source, area), self.physical(seen), source);
            picture.show(place.map(|(to, from)| (outline(to), outline(from))));
        }
    }

    /// The part of the window they share, and where each terminal goes; `None` when there are none to show.
    fn guest_places(&self) -> Option<(RECT, Vec<embed::Place>)> {
        if self.page != Page::Overview || !self.config.embed_terminals || self.ending {
            return None;
        }
        let f = self.frame();
        let mut wanted = self.overview.pictures(&f, &self.config);
        wanted.retain(|picture| self.overview.is_embeddable(picture.id));
        // inside the frame around it
        let inner = |area: Rect| area.center(area.w - 2.0, area.h - 2.0);
        let place = |Picture { id, area, seen, parked }: Picture| {
            let spot = match parked {
                Some((w, h)) => {
                    let size = outline(self.physical(inner(Rect::new(0.0, 0.0, w, h))));
                    embed::Spot::Stand { width: size.right - size.left, height: size.bottom - size.top }
                }
                None => embed::Spot::Stage {
                    area: outline(self.physical(inner(area))),
                    seen: outline(self.physical(seen.clip(inner(area)))),
                },
            };
            embed::Place { id, spot }
        };
        Some((outline(self.physical(f.body)), wanted.into_iter().map(place).collect()))
    }

    fn physical(&self, area: Rect) -> Rect {
        let s = self.scale;
        Rect::new(area.x * s, area.y * s, area.w * s, area.h * s)
    }

    /// Looks for what can be restored. Nothing changes under the user's hands while it is being restored.
    fn plan(&mut self) {
        if self.restore.is_running() {
            return;
        }
        let icon_size = (ICON * self.scale).round() as u32;
        self.planned = Some(Instant::now());
        if self.demo {
            self.restore.load(demo::plan(self.lang, icon_size));
            return;
        }
        self.plan_round += 1;
        self.planning = true;
        let request = PlanRequest {
            round: self.plan_round,
            store: Store { dir: self.paths.snapshots() },
            session: self.session.unwrap_or(SessionKey { logon_ms: 0 }),
            record: self.restore.record(),
            config: self.config.clone(),
            icon_size,
        };
        worker::plan(self.mailbox.clone(), request);
    }

    /// For a new workspace.
    fn look_at_desktop(&mut self) {
        let icon_size = (ICON * self.scale).round() as u32;
        self.desktop_round += 1;
        if self.demo {
            return self.workspace.load(demo::desktop(self.lang, icon_size));
        }
        let (mailbox, round) = (self.mailbox.clone(), self.desktop_round);
        let saved = self.workspace.saved().to_vec();
        if self.workspace.follows_desktop() {
            let store = Store { dir: self.paths.snapshots() };
            worker::look_at_desktop(mailbox, round, store, self.session, saved, icon_size);
        } else if !self.workspace.is_loaded() {
            // these do not change by themselves
            worker::look_at_items(mailbox, round, saved, icon_size);
        }
    }

    /// One at a time: two of them could both start the same program.
    fn open_workspace(&mut self, id: u32, only_open: bool) {
        if let Some(current) = self.opening {
            self.opens_next = (current != id).then_some((id, only_open));
            self.opening_ends.store(current != id, Ordering::Relaxed);
            return;
        }
        let Some(isolation) = self.chosen_environments() else { return };
        let Some(workspace) = self.launch.workspaces.get(id) else { return };
        self.opening = Some(id);
        self.opening_ends.store(true, Ordering::Relaxed);
        self.opening_ends = Arc::default();
        let tools = Tools {
            terminal: self.config.terminal.clone(),
            isolation,
            only_open,
            entries: self.launch.launcher.entries().cloned().collect(),
            run_as_admin: self.config.run_as_admin,
        };
        let mut workspace = workspace.clone();
        let screens = work_areas();
        for item in &mut workspace.items {
            item.place = item.place.map(|place| place.on(&screens));
        }
        worker::open_workspace(self.mailbox.clone(), workspace, tools, self.opening_ends.clone());
    }

    fn put_workspace(&mut self, replaces: Option<u32>, name: String, windows: Vec<Window>) {
        // the user may have moved one a moment ago
        let item = |Window { id, item }| {
            let place = item.place.map(|before| window::place_of(id).unwrap_or(before));
            Item { place, ..item }
        };
        let items = windows.into_iter().map(item).collect();
        self.launch.workspaces.put(Workspace { id: replaces.unwrap_or(0), name, items });
        self.save_workspaces();
    }

    /// Icons are not worth keeping while nobody looks at them.
    fn forget_plan(&mut self) {
        if !self.restore.is_running() {
            self.restore = RestorePage::default();
            self.planned = None;
        }
    }

    /// Sharp in both the window and the panel.
    fn icon_size(&self) -> u32 {
        (launch_page::ICON * self.scale.max(panel::scale())).round() as u32
    }

    /// The panel can be on a screen with another scale by now.
    fn load_larger_icons(&mut self) {
        if self.icon_size() > self.icons_size {
            self.load_icons();
        }
    }

    /// Programs may have been updated, moved or removed since the last time.
    fn load_icons(&mut self) {
        let size = self.icon_size();
        (self.icons_loaded, self.icons_size) = (Some(Instant::now()), size);
        self.icons_round += 1;
        if self.demo {
            self.launch.set_icons(demo::icons(&self.launch.launcher, size));
            return;
        }
        let entries = self.launch.launcher.entries().cloned().collect();
        worker::load_icons(self.mailbox.clone(), self.icons_round, entries, size);
    }

    fn forget_icons(&mut self) {
        self.launch.set_icons(Icons::default());
        self.icons_loaded = None;
    }

    /// Whether to show the restore page now, given what could be restored.
    fn is_popup_due(&mut self, rows: &[Row]) -> bool {
        if !self.popup_waiting {
            return false;
        }
        let locked = session::is_locked();
        // after unlocking there will be another chance
        self.popup_waiting = locked;
        let last = storage::load_or_default::<Option<SessionKey>>(&self.paths.popup()).value;
        let already_shown = match (&last, &self.session) {
            (Some(last), Some(session)) => last.is_same(session),
            _ => false,
        };
        let has_rows = rows.iter().any(|row| row.status == Status::Pending);
        let due = should_popup(true, self.config.popup_after_login, locked, already_shown, has_rows);
        if due {
            self.save(&self.paths.popup(), &self.session);
        }
        due
    }

    /// Returns whether the restore page should come up by itself.
    fn receive(&mut self) -> bool {
        let visible = unsafe { IsWindowVisible(self.hwnd) }.as_bool();
        let mut popup = false;
        while let Ok(news) = self.inbox.try_recv() {
            match news {
                News::Listing(listing) if listing.round == self.round => {
                    self.found = listing.found.clone();
                    self.history = listing.files.clone();
                    self.recent.load(*listing, &self.config);
                }
                News::Listing(_) => {}
                News::Checked(key, check) => self.recent.set_state(key, check, &self.config),
                News::Opened(opening) => {
                    self.recent.opening_done(&opening.asked);
                    self.recent.message = None;
                    // whoever has cancelled something knows
                    if let Some(error) = opening.error.filter(|error| *error != LaunchError::Cancelled) {
                        self.complain(text::launch_error(self.lang, &error, &opening.terminal));
                    }
                    if !opening.dirs.is_empty() {
                        let now = time::now_ms();
                        self.recent.uncheck(&opening.dirs);
                        self.opened.times.extend(opening.dirs.into_iter().map(|dir| (dir, now)));
                        self.save(&self.paths.opened(), &self.opened);
                        self.reload();
                    }
                }
                News::Plan(plan) if plan.round == self.plan_round => {
                    self.planning = false;
                    popup = self.is_popup_due(&plan.rows) && !visible;
                    if !self.restore.is_running() {
                        self.restore.load(plan);
                    }
                }
                News::Overview { inside, tiles, webs } => {
                    self.looking = false;
                    self.overview.load_webs(webs, &self.sessions, &self.config);
                    if inside != embed::guests() {
                        self.look_for_terminals();
                    } else if let Some(tiles) = tiles {
                        self.overview.load(tiles, &self.config);
                        self.mark_open();
                    }
                    if let Some(id) = embed::focused() {
                        self.overview.select(id);
                    }
                }
                News::Sessions(sessions) => {
                    if names::follow(&mut self.config.session_names, &self.sessions, &sessions) {
                        self.save_config();
                    }
                    let before = std::mem::replace(&mut self.sessions, sessions);
                    self.knows_sessions = true;
                    self.mark_open();
                    if notify::has_news(&before, &self.sessions) {
                        self.look_for_terminals();
                    }
                }
                News::Launched(id, result) => {
                    let has_failed = !matches!(result, Ok(()) | Err(LaunchError::Cancelled));
                    if has_failed && self.launch.at == At::Panel {
                        // it says why
                        panel::stay();
                    }
                    if self.launch.launched(id, result, self.lang) && !self.entries_due {
                        // others often follow
                        self.entries_due = true;
                        self.save_entries_in(3_000);
                    }
                }
                News::Entries(entries, to) => {
                    self.launch.add(entries, to);
                    self.save_entries();
                    self.load_icons();
                }
                News::Icons(round, icons) => {
                    if round == self.icons_round && (visible || panel::is_on()) {
                        self.launch.set_icons(icons);
                    }
                }
                News::Desktop(desktop) => {
                    if desktop.round == self.desktop_round {
                        self.workspace.load(desktop);
                    }
                }
                News::WorkspaceProgress(id, done, all) => self.launch.opening = Some((id, done, all)),
                News::WorkspaceOpened(problems) => {
                    self.opening = None;
                    if !problems.is_empty() {
                        storage::log(&self.paths, &format!("{} items of a workspace failed", problems.len()));
                    }
                    let is_incomplete = self.launch.opened(&problems, &self.config.terminal, self.lang);
                    if is_incomplete && self.opens_at == At::Panel {
                        panel::stay();
                    }
                    if let Some((next, only_open)) = self.opens_next.take() {
                        self.open_workspace(next, only_open);
                    }
                }
                News::Isolation(isolation) => {
                    let before = self.isolated_accounts();
                    self.isolation = isolation;
                    self.watch_sessions();
                    // the list says which repositories are theirs
                    if visible && before != self.isolated_accounts() {
                        self.reload();
                    }
                }
                News::Isolating(work) => self.isolating = work,
                News::EnvironmentMade(account, dirs) => {
                    let choices = dirs.iter().map(|dir| (path_key(dir), account.clone()));
                    self.config.isolated.extend(choices);
                    self.save_config();
                    self.isolation_page.account = account;
                }
                News::EnvironmentGone(account) => {
                    self.config.isolated.retain(|_, other| *other != account);
                    self.save_config();
                }
                News::TakenOver => self.reload(),
                News::NotIsolated(trouble) => self.complain(text::trouble(self.lang, &trouble)),
                News::Browsers => {
                    if visible && self.page == Page::Overview {
                        self.look_for_terminals();
                    }
                }
                News::Pushed(about, outcome) => {
                    self.push = Some(outcome.map_or_else(PushStatus::Failed, |()| PushStatus::Sent));
                    if let Err(error) = outcome {
                        storage::log(&self.paths, &format!("a message to the phone failed: {error:?}"));
                        for (process, since_ms) in about.into_iter().filter(|_| error.may_pass()) {
                            self.notifier.push_failed(process, since_ms, presence::awake_ms());
                        }
                    }
                }
                News::Plan(_) => {}
                News::Progress(key, status) => self.restore.progress(&key, status),
                News::Restored => self.restore.finished(),
                News::NotShown(error) => {
                    self.complain(text::launch_error(self.lang, &error, &self.config.terminal));
                }
            }
        }
        if !visible && !popup {
            self.forget_plan();
        }
        self.redraw();
        popup
    }

    fn add_folder(&mut self, dir: &Path) {
        let key = path_key(dir);
        self.config.hidden_dirs.remove(&key);
        if !self.config.added_dirs.iter().any(|added| path_key(added) == key) {
            self.config.added_dirs.push(dir.to_path_buf());
        }
        self.save_config();
        self.recent.select(dir);
        self.reload();
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        panel::redraw();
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

    fn save_config(&mut self) {
        let before = self.unsaved;
        self.unsaved = !self.save(&self.paths.config(), &self.config);
        self.tell_recording(Order::Paused(!self.config.record));
        if self.unsaved {
            unsafe {
                SetTimer(Some(self.hwnd), SAVE_TIMER, 30_000, None);
            }
        }
        if self.unsaved != before {
            self.redraw();
        }
    }

    fn save_entries(&mut self) {
        let failed = !self.save(&self.paths.launcher(), &self.launch.launcher);
        self.entries_due = failed;
        if failed {
            self.save_entries_in(30_000);
        }
        if self.entries_unsaved != failed {
            self.entries_unsaved = failed;
            self.redraw();
        }
    }

    fn save_workspaces(&mut self) {
        let failed = !self.save(&self.paths.workspaces(), &self.launch.workspaces);
        if failed {
            self.save_entries_in(30_000);
        }
        if self.workspaces_unsaved != failed {
            self.workspaces_unsaved = failed;
            self.redraw();
        }
    }

    fn save_entries_in(&self, ms: u32) {
        unsafe {
            SetTimer(Some(self.hwnd), ENTRIES_TIMER, ms, None);
        }
    }

    /// What has not been saved yet, because the last attempt has failed or the program is about to end.
    fn save_entries_now(&mut self) {
        if self.entries_due {
            self.save_entries();
        }
        if self.workspaces_unsaved {
            self.save_workspaces();
        }
    }

    fn tell_recording(&self, order: Order) {
        if let Some(recording) = &self.recording {
            recording.tell(order);
        }
    }

    fn tell_hiding(&self, order: BrowserOrder) {
        if let Some(hiding) = &self.hiding {
            hiding.tell(order);
        }
    }

    /// `None` in the demo, where nothing is opened.
    fn chosen_environments(&self) -> Option<Chosen> {
        let isolator = self.isolator.clone()?;
        Some(Chosen { isolator, accounts: self.config.isolated.clone() })
    }

    fn tell_isolator(&self, order: IsolationOrder) {
        if let Some(isolator) = &self.isolator {
            isolator.tell(order);
        }
    }

    /// Returns whether that worked.
    fn save(&self, file: &Path, value: &impl Serialize) -> bool {
        if self.demo {
            return true;
        }
        let saved = serde_json::to_vec_pretty(value)
            .map_err(std::io::Error::from)
            .and_then(|bytes| storage::write_atomic(file, &bytes));
        if let Err(error) = &saved {
            storage::log(&self.paths, &format!("saving {} failed: {error}", file.display()));
        }
        saved.is_ok()
    }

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
        let frame =
            layout::frame(width, height, matches!(self.page, Page::Recent | Page::Restore | Page::Workspace))
                .with_rail(self.config.rail.size);
        let message = match self.page {
            Page::Overview => return self.overview.frame(frame, &self.config),
            Page::Recent => &self.recent.message,
            Page::Isolation => &self.isolation_page.message,
            _ => return frame,
        };
        if self.isolating.is_some() || message.is_some() { frame.with_notice() } else { frame }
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
        self.place_pictures();
    }

    fn draw(&mut self, c: &Canvas) {
        let f = self.frame();
        self.draw_caption(c, &f);
        self.draw_rail(c, &f);
        let before = std::mem::take(&mut self.launch.at);
        self.with_page(|page, f, cx| page.draw(c, f, cx));
        self.launch.at = before;
    }

    fn draw_caption(&self, c: &Canvas, f: &Frame) {
        const NAME: &str = "WhereLeft";
        let color = if self.active { self.theme.text } else { self.theme.muted };
        let mut left = 12.0;
        if let Some(logo) = &self.logo {
            c.image(logo, Rect::new(left, (layout::CAPTION - LOGO) / 2.0, LOGO, LOGO));
            left += LOGO + 8.0;
        }
        let area = Rect::new(left, 0.0, 200.0, layout::CAPTION);
        c.text(TextStyle::DetailStrong, NAME, area, Align::Left, color);
        if self.unsaved || self.entries_unsaved || self.workspaces_unsaved {
            let left = left + c.width(TextStyle::DetailStrong, NAME) + 16.0;
            let area = Rect::new(left, 0.0, f.buttons[0].x - left, layout::CAPTION);
            c.text(TextStyle::Caption, t(self.lang, Text::NotSaved), area, Align::Left, self.theme.bad);
        }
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
        let shown = match self.page {
            Page::Workspace => Page::Launch,
            Page::Isolation => Page::Recent,
            page => page,
        };
        for (page, glyph, rect) in self.nav(f) {
            if page == shown {
                c.fill(rect, 6.0, self.theme.selected);
                c.fill(Rect::new(rect.x, rect.y + 10.0, 3.0, rect.h - 20.0), 1.5, self.theme.accent);
            } else if self.hover == Some(Chrome::Nav(page)) {
                c.fill(rect, 6.0, self.theme.hover);
            }
            c.sized_icon(self.config.rail.size, glyph, rect, self.theme.text);
        }
    }

    fn set_hover(&mut self, hover: Option<Chrome>) {
        if self.hover != hover {
            self.hover = hover;
            self.redraw();
        }
    }

    fn mouse(&mut self, event: Mouse) -> Effect {
        match event {
            Mouse::Move(x, y) => self.set_hover(self.nav_at(x, y).map(Chrome::Nav)),
            Mouse::Leave => self.set_hover(None),
            Mouse::Down(x, y) => {
                if let Some(page) = self.nav_at(x, y) {
                    return Effect::Run(Command::Go(page));
                }
            }
            Mouse::Right(x, y) if self.frame().rail.contains(x, y) => return self.rail_menu(x, y),
            _ => {}
        }
        self.with_page(|page, f, cx| page.mouse(event, f, cx))
    }

    fn nav_at(&self, x: f32, y: f32) -> Option<Page> {
        self.nav(&self.frame()).find(|(.., rect)| rect.contains(x, y)).map(|(page, ..)| page)
    }

    /// The pages on the left, their icons and where they are.
    fn nav(&self, f: &Frame) -> impl Iterator<Item = (Page, &'static str, Rect)> {
        let pages = self.config.rail.shown().zip(f.nav).map(|(page, rect)| {
            let (page, glyph, _) = rail_page(page);
            (page, glyph, rect)
        });
        pages.chain([(Page::Settings, "\u{e713}", f.nav[4])])
    }

    fn rail_menu(&self, x: f32, y: f32) -> Effect {
        let rail = &self.config.rail;
        let mut pages = rail.shown().zip(self.frame().nav);
        let page = pages.find(|(_, rect)| rect.contains(x, y)).map(|(page, _)| page);
        let page = page.filter(|page| rail.can_hide(*page));
        let hide = page.map(|page| text::hide_page(self.lang, t(self.lang, rail_page(page).2)));
        let labels = hide.into_iter().chain([t(self.lang, Text::CustomizeSidebar).to_string()]);
        let items = labels.map(|label| MenuItem::new(label, false)).collect();
        Effect::Run(Command::Menu { id: MenuId::Rail(page), anchor: Rect::new(x, y, 0.0, 0.0), items })
    }

    fn chosen_on_rail(&mut self, page: Option<RailPage>, index: usize) -> Effect {
        let Some(page) = page.filter(|_| index == 0) else { return Effect::Run(Command::SidebarSettings) };
        self.config.rail.toggle(page);
        if self.page != rail_page(page).0 {
            return Effect::Save;
        }
        self.save_config();
        Effect::Run(Command::Go(rail_page(self.config.rail.first()).0))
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
                place_guests();
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE if w.0 != SIZE_MINIMIZED as usize => {
                with(App::resized);
                place_search();
            }
            WM_DPICHANGED => {
                let r = *(l.0 as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                with(|app| {
                    app.resized();
                    app.logo = load_logo(app.scale);
                    // they are needed in another size
                    app.icons_loaded = None;
                    app.refresh();
                });
                apply_look();
            }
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
                if w.0 as u16 as u32 != WA_INACTIVE {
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
                with(|app| {
                    app.recent.set_query(query, &app.config);
                    app.redraw();
                });
                search::set_typing(HWND(l.0 as _), true);
            }
            search::WM_TYPING => {
                with(|app| {
                    app.recent.typing = w.0 != 0;
                    app.redraw();
                });
            }
            // bit 30: the key was down already
            WM_KEYDOWN => key_down(VIRTUAL_KEY(w.0 as u16), l.0 & (1 << 30) != 0),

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
            WM_WAKE => show(hwnd),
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

fn tray_menu(hwnd: HWND) {
    let Some(status) = with(|app| app.tray_status()) else { return };
    match tray::menu(hwnd, status) {
        Some(TrayCommand::NextWaiting) => {
            if let Some(process) = with(|app| app.overview.visit_next(&app.sessions)).flatten() {
                go_to_session(hwnd, process);
            }
        }
        Some(TrayCommand::Mute) => {
            with(|app| app.muted_until = (!status.muted).then(|| Instant::now() + MUTED_FOR));
            remind(hwnd);
        }
        Some(TrayCommand::Open) => show(hwnd),
        Some(TrayCommand::Restore) => {
            switch_to(Page::Restore);
            show(hwnd);
        }
        Some(TrayCommand::Pause) => {
            with(|app| {
                app.config.record = !app.config.record;
                app.save_config();
                app.redraw();
            });
        }
        Some(TrayCommand::Quit) => {
            with(App::save_position);
            if embed::release_all() {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return;
            }
            // the ones left inside would be lost
            show(hwnd);
            ask(
                hwnd,
                Dialog {
                    title: t(status.lang, Text::CannotQuit).into(),
                    text: vec![t(status.lang, Text::NotResponding).into()],
                    ok: t(status.lang, Text::Ok).into(),
                    ..Dialog::default()
                },
            );
        }
        None => {}
    }
}

/// The search box or the terminal used last where there is one, otherwise the window itself.
fn focus(hwnd: HWND) {
    let inside = embed::guests();
    let target = with(|app| match app.page {
        Page::Recent => Some(app.search),
        Page::Overview => {
            // one that is still out of sight would take the keyboard away from this window
            let is_here = |id: &isize| inside.contains(id) && embed::stand_of(*id).is_none();
            app.overview.workplace(&app.config).filter(is_here).map(|id| HWND(id as _))
        }
        _ => None,
    });
    unsafe {
        let _ = SetFocus(Some(target.flatten().unwrap_or(hwnd)));
    }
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
    let Some((search, page)) = with(|app| (app.search, app.page)) else { return };
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    match key {
        VK_TAB if page == Page::Recent => return search::set_typing(search, !search::typing()),
        VK_F if ctrl && page == Page::Recent => return search::set_typing(search, true),
        VK_ESCAPE if page == Page::Recent => {
            unsafe {
                let _ = SetWindowTextW(search, w!(""));
            }
            return search::set_typing(search, false);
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

fn outline(area: Rect) -> RECT {
    let px = |v: f32| v.round() as i32;
    RECT { left: px(area.x), top: px(area.y), right: px(area.right()), bottom: px(area.bottom()) }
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

pub(super) fn track_leaving(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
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
pub(super) fn low(l: LPARAM) -> i32 {
    l.0 as i16 as i32
}

pub(super) fn high(l: LPARAM) -> i32 {
    (l.0 >> 16) as i16 as i32
}

pub(super) fn scale_of(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

fn load_logo(scale: f32) -> Option<Image> {
    icon::from_file(&std::env::current_exe().ok()?, 0, (LOGO * scale).round() as u32)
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

/// Without their taskbars.
fn work_areas() -> Vec<Area> {
    screens().into_iter().map(|screen| screen.work).collect()
}

/// Every monitor, the primary one first.
pub(super) fn screens() -> Vec<Screen> {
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
fn screen(monitor: HMONITOR) -> Option<(Screen, bool)> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then(|| {
        let area = |r: RECT| [r.left, r.top, r.right - r.left, r.bottom - r.top];
        let (mut dpi, mut same) = (96, 96);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same) };
        let screen = Screen { all: area(info.rcMonitor), work: area(info.rcWork), scale: dpi as f32 / 96.0 };
        (screen, info.dwFlags & MONITORINFOF_PRIMARY != 0)
    })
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
