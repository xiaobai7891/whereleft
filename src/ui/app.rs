//! The main window: title bar, navigation rail and the page that is showing.
//!
//! Win32 calls that send messages back to us run only after the borrow of `APP` has ended.

mod commands;
mod drawing;
mod edge_panel;
mod events;
mod finding;
mod full;
mod loading;
mod newcomers;
mod news;
mod quick_window;
mod reminders;
mod saving;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    InvalidateRect, RDW_ALLCHILDREN, RDW_UPDATENOW, RedrawWindow, UpdateWindow,
};
use windows::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, Result, w};

use super::demo;
use super::dialog::{self, Dialog};
use super::draw::{Canvas, Fonts};
use super::file_icons::FileIcons;
use super::find_page::FindPage;
use super::isolation_page::IsolationPage;
use super::isolator::{Isolator, Order as IsolationOrder};
use super::launch_page::{At, LaunchPage};
use super::layout::{self, Frame};
use super::list::ListKey;
use super::note;
use super::overview_page::OverviewPage;
use super::page::{Command, Context, Effect, PageView, PushStatus, held, rail_page};
use super::panel;
use super::quick;
use super::quick_page::QuickPage;
use super::recent::{RecentPage, range_width, search_box};
use super::restore_page::RestorePage;
use super::search;
use super::settings::SettingsPage;
use super::system::{scale_of, system_is_dark, window_size, work_areas};
use super::theme::{self, Theme};
use super::toast;
use super::tray::Status as TrayStatus;
use super::worker::{self, Chosen, Mailbox, News, Tools};
use super::workspace_page::WorkspacePage;
use crate::agents::Session;
use crate::args::Args;
use crate::capture::ProcId;
use crate::config::{Config, Layout, Opened};
use crate::finder::{Finder, IndexState};
use crate::hiding::{Hiding, Order as BrowserOrder};
use crate::history::path_key;
use crate::hotkey::Hotkey;
use crate::isolating::Work;
use crate::isolation::Isolation;
use crate::launcher::Launcher;
use crate::notify::Notifier;
use crate::recording::{Order, Recording};
use crate::restore::Job;
use crate::saved::Searches;
use crate::snapshot::SessionKey;
use crate::storage::{self, Paths};
use crate::terminal::FoundTerminals;
use crate::text::{Lang, Text, t};
use crate::watch::Watch;
use crate::win::arrivals::Arrivals;
use crate::win::drop::{self, Dragged};
use crate::win::icon::Image;
use crate::win::thumbnail::Thumbnail;
use crate::win::wheel::{self, Wheel};
use crate::win::{autostart, embed, instance, session, sound, window};
use crate::workspace::{Item, Window, Workspace, Workspaces};

use commands::run_command;
use drawing::load_logo;
use edge_panel::open_panel;
pub(super) use edge_panel::{
    can_grab_panel, is_dragging_in_panel, on_dragged_to_panel, on_dropped_at_the_edge, on_panel_mouse,
    paint_panel, panel_comes_out, panel_settings, panel_was_placed, panel_went_away,
};
use events::wndproc;
use full::{Before, leave_full};
use newcomers::Newcomer;
pub(super) use quick_window::{
    close_quick, on_quick_action, on_quick_key, on_quick_mouse, on_quick_typed, paint_quick,
    show_quick_in_page,
};
use quick_window::{fit_quick, search_in};
use reminders::{add_to_tray, remind};

const CLASS: PCWSTR = w!("whereleft.main");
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
/// The keys that open the small search window were given up for a program that fills the screen.
const HOTKEY_TIMER: usize = 6;
/// The program was started again: come to the front.
const WM_WAKE: u32 = WM_APP + 4;
/// It was started again to search in a folder. This comes with its path.
const FIND_IN: usize = 1;
/// A terminal has opened. This comes with its window.
const WM_ARRIVED: u32 = WM_APP + 8;
/// Another terminal in the overview may be the one to work in now.
const WM_FOCUSED: u32 = WM_APP + 9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Launch,
    Recent,
    Find,
    Overview,
    Restore,
    Settings,
    /// Belongs to the launch page.
    Workspace,
    /// Belongs to the recent folders.
    Isolation,
    /// Only in the small search window.
    Quick,
}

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
    search: HWND,
    note: HWND,
    /// Where terminals live that have moved into the overview.
    dock: HWND,
    /// Windows is about to end all programs.
    ending: bool,
    /// The overview fills the screen. This is what the window was like before.
    full: Option<Before>,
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
    /// Missing in the demo.
    finder: Option<Finder>,
    find: FindPage,
    quick: QuickPage,
    /// What happens last was done in the small search window.
    is_in_quick: bool,
    /// The keys that open it, unless they do not at the moment.
    hotkey: Option<Hotkey>,
    /// Another program has them.
    is_hotkey_taken: bool,
    /// The name of the entry in the menus of File Explorer.
    menu_entry: Option<&'static str>,
    index: IndexState,
    /// Somebody can see what the finder says, on the page or anywhere.
    is_finding: bool,
    uses_finder: bool,
    /// The answer to what was typed on this page is there, and this key was pressed meanwhile.
    waiting: Option<(Page, ListKey)>,
    file_icons: FileIcons,
    searches: Searches,
    /// The recent folders and the favorites.
    projects: Vec<PathBuf>,
    overview: OverviewPage,
    /// What the overview shows, by window, and which window the picture is taken from.
    pictures: HashMap<isize, (isize, Thumbnail)>,
    /// The answer to what terminals are open is still on its way.
    looking: bool,
    /// Only while terminals move in by themselves.
    arrivals: Option<Arrivals>,
    /// Terminals that have just opened.
    newcomers: Vec<Newcomer>,
    /// Only while it may be meant for the page although it is over a terminal.
    wheel: Option<Wheel>,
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
        match &args.find_in {
            Some(folder) => instance::tell_other(CLASS, FIND_IN, &folder.to_string_lossy()),
            None if args.tray => {}
            None => instance::notify_other(CLASS, WM_WAKE),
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
        let loaded = if args.demo { demo::config().into() } else { Config::load(&paths.config()) };
        if loaded.recovered {
            storage::log(&paths, "config.json could not be read, what was in it goes to config.json.bad");
        }
        if loaded.is_incomplete {
            storage::log(&paths, "some settings were unreadable, config.json.bad is a copy of all of them");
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
            demo::launcher(lang).into()
        } else {
            storage::load_or_default::<Launcher>(&paths.launcher())
        };
        if entries.recovered {
            storage::log(&paths, "launcher.json could not be read, what was in it goes to launcher.json.bad");
        }
        let workspaces = if args.demo {
            demo::workspaces(lang).into()
        } else {
            storage::load_or_default::<Workspaces>(&paths.workspaces())
        };
        if workspaces.recovered {
            storage::log(
                &paths,
                "workspaces.json could not be read, what was in it goes to workspaces.json.bad",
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
            full: None,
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
            finder: None,
            find: FindPage::default(),
            quick: QuickPage::default(),
            is_in_quick: false,
            hotkey: None,
            is_hotkey_taken: false,
            // nobody knows whether there is one
            menu_entry: Some(""),
            index: if args.demo { demo::index() } else { IndexState::default() },
            is_finding: false,
            uses_finder: false,
            waiting: None,
            file_icons: FileIcons::default(),
            searches: if args.demo {
                demo::searches(lang)
            } else {
                storage::load_or_default::<Searches>(&paths.searches()).value
            },
            projects: vec![],
            overview: OverviewPage::default(),
            pictures: HashMap::new(),
            looking: false,
            arrivals: None,
            newcomers: vec![],
            wheel: None,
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
        } else if loaded.is_incomplete {
            app.recent.message = Some(t(app.lang, Text::SettingsIncomplete).to_string());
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
                app.start_finder();
            });
            open_panel(false);
        }
        with(App::follow_hotkey);
        with(App::follow_menu_entry);
        if let Some(folder) = args.find_in {
            search_in(hwnd, folder);
        } else if !args.tray {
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
        quick::close(false);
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
    cloak(hwnd, true);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        let _ = SetForegroundWindow(hwnd);
    }
    cloak(hwnd, false);
    with(|app| {
        app.follow_use();
        app.follow_arrivals();
    });
}

/// It is there as far as the program is concerned, but nobody can see it.
fn cloak(hwnd: HWND, on: bool) {
    let on = BOOL::from(on);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const on).cast(), size_of::<BOOL>() as u32);
    }
}

/// The program stays in the notification area; what is only needed for drawing is given back.
fn hide(hwnd: HWND) {
    cloak(hwnd, true);
    leave_full(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
        let _ = KillTimer(Some(hwnd), CLOCK_TIMER);
        let _ = KillTimer(Some(hwnd), TERMINALS_TIMER);
    }
    cloak(hwnd, false);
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
        app.follow_use();
        app.follow_arrivals();
        app.give_back();
    });
}

fn switch_to(page: Page) {
    if page != Page::Overview
        && let Some(hwnd) = with(|app| app.hwnd)
    {
        leave_full(hwnd);
        wheel::leave();
    }
    let Some((hwnd, search)) = with(|app| {
        app.page = page;
        app.refresh();
        app.follow_use();
        app.redraw();
        (app.hwnd, app.search)
    }) else {
        return;
    };
    fill_search();
    place_search();
    focus(hwnd);
    if matches!(page, Page::Recent | Page::Find) {
        search::set_typing(search, page == Page::Find);
    }
}

/// Each page that has the search box has its own text in it.
fn fill_search() {
    if let Some((search, hint, text)) = with(|app| (app.search, app.search_hint(), app.query().to_string())) {
        search::set_page(search, hint, &text);
    }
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
            ok: t(lang, Text::Yes).into(),
            cancel: Some(t(lang, Text::NotNow).into()),
            ..Dialog::default()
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

/// The same for the window, the panel or the small search window.
fn act_in(place: HWND, event: impl FnOnce(&mut App) -> Effect) {
    let (is_in_panel, is_in_quick) = (panel::is(place), quick::is(place));
    let handled = with(|app| {
        app.launch.at = if is_in_panel { At::Panel } else { At::Window };
        app.is_in_quick = is_in_quick;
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
                app.tell_search_settings();
                app.follow_hotkey();
                app.follow_menu_entry();
                app.follow_arrivals();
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
        Effect::SaveSearches => {
            with(App::save_searches);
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
        Effect::Run(command) if is_in_quick => {
            let opens = matches!(command, Command::OpenFiles(_) | Command::Reveal(_) | Command::Open { .. });
            let copies = matches!(command, Command::Copy(_) | Command::CopyFiles(_));
            if opens {
                quick::vanish();
            }
            run_command(hwnd, command);
            if copies && with(|app| app.quick.message.is_none()) == Some(true) {
                close_quick(true);
            }
        }
        Effect::Run(command) => run_command(hwnd, command),
    }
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

/// The user wants to work in this terminal, wherever it is and whatever is on display.
fn go_to(hwnd: HWND, id: isize) {
    if embed::guests().contains(&id) { work_in(hwnd, id) } else { window::bring_forward(id) }
}

/// The overview shows this terminal, which gets the keyboard if it lives in there or can move in now.
fn work_in(hwnd: HWND, id: isize) {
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

/// Puts the search box where the page wants it and gives everything the current colours and language.
fn apply_look() {
    let Some((search, note, theme, hint, scale)) = with(|app| {
        app.apply_theme();
        app.file_icons.clear();
        app.redraw();
        (app.search, app.note, app.theme, app.search_hint(), app.scale)
    }) else {
        return;
    };
    search::set_look(search, theme, hint, scale);
    search::use_font(note);
    place_search();
}

fn place_search() {
    let Some((search, scale, area)) = with(|app| {
        let area = match app.page {
            Page::Recent => Some(search_box(&app.frame(), range_width(&app.fonts, app.lang))),
            Page::Find => Some(app.find.search_box(&app.frame(), &app.fonts, app.lang)),
            _ => None,
        };
        (app.search, app.scale, area)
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
    // a minimized window is still painted, as one without any room, which would leave none for the terminals
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return;
    }
    let Some((body, places)) = places else {
        with(|app| app.follow_wheel(false));
        return embed::hide(dock);
    };
    let in_front = unsafe { GetForegroundWindow() } == hwnd;
    if embed::show(dock, body, &places, in_front) {
        // there is no picture of those that have moved in
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    with(|app| app.follow_wheel(in_front));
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
            Page::Find => &mut self.find,
            Page::Overview => &mut self.overview,
            Page::Restore => &mut self.restore,
            Page::Settings => &mut self.settings,
            Page::Workspace => &mut self.workspace,
            Page::Isolation => &mut self.isolation_page,
            Page::Quick => &mut self.quick,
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
            index: &self.index,
            hotkey_taken: self.is_hotkey_taken,
            projects: &self.projects,
            searches: &mut self.searches,
            icons: &self.file_icons,
            held: held(),
            theme: self.theme,
            lang: self.lang,
        };
        f(page, frame, &mut cx)
    }

    /// Shows why something did not work.
    fn complain(&mut self, message: String) {
        if self.is_in_quick && quick::come_back() {
            self.quick.message = Some(message);
            return;
        }
        let is_in_panel = self.launch.at == At::Panel;
        if is_in_panel || self.page == Page::Launch {
            self.launch.complain(message, false);
        } else if self.page == Page::Isolation {
            self.isolation_page.message = Some(message);
        } else if self.page == Page::Find {
            (self.find.message, self.find.said) = (Some(message), None);
        } else {
            self.recent.message = Some(message);
        }
        if is_in_panel {
            panel::stay();
        }
        self.redraw();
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

    /// Nobody else is to notice that the wheel is looked at. Only in columns can the page be moved.
    fn follow_wheel(&mut self, in_front: bool) {
        let is_shared = in_front
            && self.page == Page::Overview
            && self.config.overview_layout == Layout::Columns
            && !embed::guests().is_empty();
        if is_shared {
            let f = self.frame();
            let selected = self.overview.workplace(&self.config);
            wheel::set_page(self.hwnd, self.overview.is_long(&f, &self.config), selected);
        }
        if is_shared != self.wheel.is_some() {
            self.wheel = is_shared.then(Wheel::watch);
        }
    }

    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        panel::redraw();
        quick::redraw();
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
}

/// The search box or the terminal used last where there is one, otherwise the window itself.
fn focus(hwnd: HWND) {
    let inside = embed::guests();
    let target = with(|app| match app.page {
        Page::Recent | Page::Find => Some(app.search),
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
