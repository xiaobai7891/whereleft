//! What a page is given and what it can ask the window to do.

use std::path::PathBuf;

use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_SHIFT};

use super::app::Page;
use super::dialog::Dialog;
use super::draw::{Align, Canvas, TextStyle};
use super::file_icons::FileIcons;
use super::files::FileAction;
use super::isolator;
use super::launch_page::Destination;
use super::layout::{Frame, MARGIN, Rect};
use super::list::ListKey;
use super::popup::MenuItem;
use super::theme::Theme;
use super::widgets::{self, Hits};
use crate::agents::Session;
use crate::capture::ProcId;
use crate::config::Config;
use crate::finder::{self, IndexState};
use crate::isolating::Work;
use crate::isolation::{DirList, Isolation};
use crate::launcher::Entry;
use crate::push::PushError;
use crate::query::find::Query;
use crate::rail::RailPage;
use crate::restore::Row;
use crate::saved::Searches;
use crate::terminal::{FoundTerminals, OpenMode, Terminal};
use crate::text::{self, Lang, Text, t};
use crate::workspace::Window;

pub struct Context<'a> {
    pub config: &'a mut Config,
    pub found: &'a FoundTerminals,
    /// Every session of Claude Code that is running.
    pub sessions: &'a [Session],
    /// Every history file that is being read.
    pub history: &'a [PathBuf],
    /// The environments for isolated terminals.
    pub isolation: &'a Isolation,
    /// What is being done to them.
    pub isolating: Option<&'a Work>,
    /// The program starts with Windows.
    pub autostart: bool,
    /// `None` before the first one.
    pub push: Option<PushStatus>,
    /// What can be searched for files.
    pub index: &'a IndexState,
    /// Another program has the keys that open the small search window.
    pub hotkey_taken: bool,
    /// The recent folders, the last ones first.
    pub projects: &'a [PathBuf],
    pub searches: &'a mut Searches,
    pub icons: &'a FileIcons,
    pub held: Held,
    pub theme: &'static Theme,
    pub lang: Lang,
}

/// The keys that are held down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Held {
    pub ctrl: bool,
    pub shift: bool,
}

pub fn held() -> Held {
    let is_down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    Held { ctrl: is_down(VK_CONTROL), shift: is_down(VK_SHIFT) }
}

/// What became of the last message to the phone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PushStatus {
    Sending,
    Sent,
    Failed(PushError),
}

/// What the mouse pointer looks like.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Pointer {
    #[default]
    Arrow,
    SizeAcross,
    SizeDown,
    SizeBoth,
}

/// Positions are pixels at 100 % scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    Move(f32, f32),
    Leave,
    Down(f32, f32),
    Double(f32, f32),
    Right(f32, f32),
    Up,
    /// The button is no longer down, but we never heard of it: the user switched to another program.
    Lost,
    /// Pixels to scroll down.
    Wheel(f32),
}

pub enum Effect {
    None,
    Redraw,
    /// The settings changed: save them and redraw.
    Save,
    /// The same for what is on the launch page.
    SaveEntries,
    SaveSearches,
    SaveWorkspaces,
    Run(Command),
}

pub enum Command {
    Menu {
        id: MenuId,
        anchor: Rect,
        items: Vec<MenuItem>,
    },
    Open {
        dirs: Vec<PathBuf>,
        terminal: Terminal,
        mode: OpenMode,
    },
    ShowFolder(PathBuf),
    /// The way a double click in File Explorer does.
    OpenFiles(Vec<PathBuf>),
    CopyFiles(Vec<PathBuf>),
    /// Into the recycle bin.
    DeleteFiles(Vec<PathBuf>),
    /// Give this one another name.
    RenameFile(PathBuf, String),
    /// The whole menu of File Explorer, or only the properties.
    ShellMenu(bool, Vec<PathBuf>),
    /// The user has begun to move them somewhere else.
    DragFiles(Vec<PathBuf>),
    Find(finder::Order),
    /// The same after the page has changed what is in the search box. The user goes on typing there.
    FindTyped(finder::Order),
    /// Let the user choose a file for everything that is found with this.
    Export(Query),
    /// Show everything that is found with this on the search page.
    SearchFor(String),
    /// Have Windows note what changes on these drives, so that they can be searched.
    KeepJournals(Vec<char>),
    /// Turn it off and delete everything that is only there for it.
    StopSearching,
    /// In File Explorer, in the folder it lies in.
    Reveal(PathBuf),
    /// Put these on the launch page.
    AddEntries(Vec<PathBuf>, Destination),
    /// Something from the launch page, maybe as administrator.
    Launch(Entry, bool),
    Copy(String),
    FocusSearch,
    /// Bring another program's window to the front.
    SwitchTo(isize),
    /// Bring back the windows of a browser, this one to the front.
    ShowBrowser(ProcId, isize),
    HideBrowser(ProcId),
    /// Lay these windows out side by side on the screen, the first one at the top left.
    Arrange(Vec<isize>),
    /// The page fills the screen, or is in the window again.
    ToggleFull,
    /// Let the user edit the note of this folder, given by its key.
    EditNote(String),
    /// By its ID, or only what of it is open already.
    OpenWorkspace(u32, bool),
    /// Choose what of the desktop belongs to a new workspace.
    NewWorkspace,
    /// Change this one, by its ID: what belongs to it, or everything to what is on the desktop now.
    EditWorkspace(u32, bool),
    /// Let the user change this name of a workspace that is not saved yet.
    EditName(String),
    /// With this name and these windows, the uppermost first. Replaces the one with this ID.
    SaveWorkspace(Option<u32>, String, Vec<Window>),
    Go(Page),
    /// The settings of the notifications. The way back leads to where the user is now.
    ReminderSettings,
    SidebarSettings,
    SavedSearches,
    /// Send a message to the phone to see whether that works.
    TestPush,
    Pick(Pick),
    Ask {
        prompt: Prompt,
        dialog: Dialog,
    },
    SetAutostart(bool),
    /// Start the ticked rows one after the other.
    Restore(Vec<Row>),
    StopRestoring,
    Isolate(isolator::Order),
    StopIsolating,
    /// Show another record.
    LoadRecord,
    ClearRecords,
}

/// What a file or folder is wanted for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    /// One more folder for the list.
    Folder,
    History,
    Terminal,
    App,
    /// An audio file for the notifications.
    Sound,
    /// These are for the launch page.
    Entry {
        folder: bool,
    },
    /// Where one is now that has been moved.
    NewPlace {
        folder: bool,
    },
    StartIn,
    /// For an isolated environment.
    Isolated(DirList),
    /// Files are looked for in this folder.
    SearchIn,
    /// What is found in this folder comes last.
    OtherPlace,
    /// This folder is not searched.
    Skipped,
    /// This one is searched too, although it is not on a drive with a journal.
    Outside,
}

impl Pick {
    pub fn is_folder(self) -> bool {
        matches!(
            self,
            Self::Folder
                | Self::SearchIn
                | Self::OtherPlace
                | Self::Outside
                | Self::Skipped
                | Self::StartIn
                | Self::Isolated(_)
                | Self::Entry { folder: true }
                | Self::NewPlace { folder: true }
        )
    }
}

/// Which question an answer belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prompt {
    TerminalArguments,
    /// A place that is offline.
    ForgetPlace,
    ProgramArguments,
    ClearRecords,
    Embed,
    SessionName,
    PushToken,
    PushChat,
    PushAfter,
    PushAway,
    PushProxy,
    EntryName,
    EntryArguments,
    EntryRemove,
    NewGroup,
    GroupName,
    GroupRemove,
    WorkspaceName,
    WorkspaceRemove,
    NewEnvironment,
    TakeOver,
    EnvironmentName,
    EnvironmentRemove,
    ShowWindows,
    Locale,
    TimeZone,
    Variable,
    OpenMany,
    TerminalMany,
    DeleteMany,
    FileName,
    Hotkey,
    PlaceName,
    StopSearching,
    SearchName,
}

/// Which menu a choice belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuId {
    Range,
    Terminal,
    Row,
    RowTerminal,
    Record,
    RestoreRow,
    Layout,
    Template,
    DefaultTerminal,
    Profile,
    OpenMode,
    Theme,
    Language,
    /// Of the icon of this page, or of the empty space.
    Rail(Option<RailPage>),
    Sound,
    PushAfter,
    PushAway,
    PushProxy,
    AddEntry,
    Entry,
    EntryStartIn,
    EntryRights,
    EntryGroup,
    Group,
    Workspace,
    PanelDelay,
    /// Things to add to a search.
    Conditions,
    /// Saved searches and those of the past.
    Searches,
    Isolation,
    Environment,
    Drive,
    Locale,
    TimeZone,
    /// Where to look for files.
    Place,
    Files,
}

pub trait PageView {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context);

    fn mouse(&mut self, _event: Mouse, _f: &Frame, _cx: &mut Context) -> Effect {
        Effect::None
    }

    fn pointer(&self) -> Pointer {
        Pointer::Arrow
    }

    fn key(&mut self, _key: ListKey, _f: &Frame, _cx: &mut Context) -> Effect {
        Effect::None
    }

    /// Something to be done with the files that are selected.
    fn act(&mut self, _action: FileAction, _f: &Frame, _cx: &mut Context) -> Effect {
        Effect::None
    }

    fn chosen(&mut self, _menu: MenuId, _index: usize, _cx: &mut Context) -> Effect {
        Effect::None
    }

    fn picked(&mut self, _pick: Pick, _path: PathBuf, _cx: &mut Context) -> Effect {
        Effect::None
    }

    fn answered(&mut self, _prompt: Prompt, _answer: String, _cx: &mut Context) -> Effect {
        Effect::None
    }
}

/// Terminals move into the overview or back to the desktop. Asks first, because they can get lost there.
pub fn switch_embedding(cx: &mut Context) -> Effect {
    if cx.config.embed_terminals {
        cx.config.embed_terminals = false;
        return Effect::Save;
    }
    let text = [Text::AskEmbedWhat, Text::AskEmbedRisk];
    let dialog = Dialog {
        title: t(cx.lang, Text::AskEmbed).into(),
        text: text.map(|line| t(cx.lang, line).to_string()).into(),
        ok: t(cx.lang, Text::TurnOn).into(),
        cancel: Some(t(cx.lang, Text::Cancel).into()),
        ..Dialog::default()
    };
    Effect::Run(Command::Ask { prompt: Prompt::Embed, dialog })
}

/// Asks for its name.
pub fn new_environment(cx: &Context) -> Effect {
    let text = [Text::AskNewEnvironmentWhat, Text::AskNewEnvironmentHow];
    let dialog = Dialog {
        title: t(cx.lang, Text::NewEnvironment).into(),
        text: text.map(|line| t(cx.lang, line).to_string()).into(),
        input: Some(cx.isolation.free_name(t(cx.lang, Text::DefaultEnvironment))),
        ok: t(cx.lang, Text::Create).into(),
        cancel: Some(t(cx.lang, Text::Cancel).into()),
        ..Dialog::default()
    };
    Effect::Run(Command::Ask { prompt: Prompt::NewEnvironment, dialog })
}

/// What is being done to an environment, or what went wrong. `stop` gives it up where that is possible.
pub fn draw_notice<T: Copy + PartialEq>(
    c: &Canvas,
    f: &Frame,
    cx: &Context,
    message: Option<&str>,
    hits: &mut Hits<T>,
    stop: T,
) {
    let Some(area) = f.notice else { return };
    c.line(area.x, area.y, area.w, cx.theme.line);
    let (words, color) = match (cx.isolating, message) {
        (Some(work), _) => (text::work(cx.lang, work), cx.theme.text),
        (None, Some(message)) => (message.to_string(), cx.theme.bad),
        (None, None) => return,
    };
    let mut place = Rect::new(area.x + MARGIN, area.y, area.w - 2.0 * MARGIN, area.h);
    if let Some(Work::Allowing(..)) = cx.isolating {
        let label = t(cx.lang, Text::Cancel);
        let button = widgets::control(area, place.right(), widgets::plain_button_width(c, label));
        let hover = hits.add(button, stop);
        widgets::plain_button(c, cx.theme, button, label, hover);
        place.w = button.x - 16.0 - place.x;
    }
    c.text(TextStyle::Detail, &words, place, Align::Left, color);
}

/// The page itself, its icon and its name.
pub fn rail_page(page: RailPage) -> (Page, &'static str, Text) {
    match page {
        RailPage::Launch => (Page::Launch, "\u{e71d}", Text::Launch),
        RailPage::Recent => (Page::Recent, "\u{e81c}", Text::Recent),
        RailPage::Find => (Page::Find, "\u{e721}", Text::Search),
        RailPage::Overview => (Page::Overview, "\u{e7c4}", Text::Overview),
        RailPage::Restore => (Page::Restore, "\u{e777}", Text::Restore),
    }
}

/// On the left of a page that belongs to another one.
pub fn back_button(f: &Frame) -> Rect {
    widgets::control(f.header, f.header.x + 16.0 + 32.0, 32.0)
}

pub fn draw_sub_header(c: &Canvas, f: &Frame, cx: &Context, title: Text, hover_back: bool) {
    let back = back_button(f);
    if hover_back {
        c.fill(back, 6.0, cx.theme.hover);
    }
    c.icon(TextStyle::Icon16, "\u{e72b}", back, cx.theme.text);
    let area = Rect::new(back.right() + 8.0, f.header.y, 400.0, f.header.h);
    c.text(TextStyle::Title, t(cx.lang, title), area, Align::Left, cx.theme.text);
    c.line(f.header.x, f.header.bottom() - 1.0, f.header.w, cx.theme.line);
}

pub fn draw_header(c: &Canvas, f: &Frame, cx: &Context, title: Text) {
    let area = Rect::new(f.header.x + f.margin(), f.header.y, f.header.w - 2.0 * f.margin(), f.header.h);
    c.text(TextStyle::Title, t(cx.lang, title), area, Align::Left, cx.theme.text);
    c.line(f.header.x, f.header.bottom() - 1.0, f.header.w, cx.theme.line);
}
