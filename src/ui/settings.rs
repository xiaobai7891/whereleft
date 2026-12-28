//! The settings page, the settings of the notifications, and two lists: where folders come from and which
//! programs are always offered.

use std::path::PathBuf;

use super::app::Page;
use super::dialog::Dialog;
use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ROW;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, PushStatus, back_button, draw_header,
    draw_sub_header, rail_page, switch_embedding,
};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use crate::config::{LangChoice, Proxy, Refused, Reminders, SearchSettings, Sound, ThemeChoice};
use crate::finder::Order;
use crate::push::{self, PushError};
use crate::rail::{LARGEST, Rail, RailPage, SMALLEST};
use crate::terminal::{OpenMode, Terminal};
use crate::text::{self, Text, t};
use crate::win::launch::{join_args, split_args};
use crate::win::secret;
use crate::win::volume::{Outside, has_journal};

const OPTION: f32 = 48.0;
const HEADING: f32 = 42.0;
const FIELD: f32 = 200.0;
const WIDEST: f32 = 680.0;

/// Minutes to choose from.
const DELAYS: [u32; 6] = [0, 1, 2, 5, 10, 30];
const AWAY: [u32; 4] = [1, 3, 5, 10];
const MOST_MINUTES: u32 = 1440;
/// Milliseconds the pointer stays at the edge of the screen before the panel comes out.
const PANEL_DELAYS: [u32; 4] = [200, 300, 500, 1_000];

const THEMES: [(ThemeChoice, Text); 3] =
    [(ThemeChoice::System, Text::System), (ThemeChoice::Light, Text::Light), (ThemeChoice::Dark, Text::Dark)];
const LANGUAGES: [(LangChoice, Text); 3] =
    [(LangChoice::System, Text::System), (LangChoice::Zh, Text::Chinese), (LangChoice::En, Text::English)];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum View {
    #[default]
    Main,
    Reminders,
    Rail,
    Folders,
    Apps,
    /// Sticks, and folders on the network.
    Outside,
    /// Where results come last.
    OtherPlaces,
    Skipped,
    Searches,
}

/// What the main view shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Group {
    #[default]
    General,
    Terminal,
    Search,
    Reminders,
    Data,
}

const GROUPS: [(Group, Text); 5] = [
    (Group::General, Text::General),
    (Group::Terminal, Text::Terminal),
    (Group::Search, Text::Search),
    (Group::Reminders, Text::Reminders),
    (Group::Data, Text::Data),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    Autostart,
    Popup,
    Record,
    Embed,
    HideBrowsers,
    Panel,
    OnWait,
    OnDone,
    Toast,
    Push,
    Search,
    Hotkey,
    Explorer,
    History,
    Page(RailPage),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Show(View),
    Pick(Pick),
    EditArguments,
    ClearRecords,
    EditToken,
    EditChat,
    TestPush,
    ResetRail,
    EditHotkey,
    AddPlaceName,
    ResetPlaces,
    BuildIndex,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Group(Group),
    Menu(MenuId),
    Switch(Switch),
    Action(Action),
    /// Position in `entries`.
    Remove(usize),
    Slider,
    /// To drag it to another place.
    Page(RailPage),
    Thumb,
}

enum Row {
    Heading(Text),
    Choice(Text, String, MenuId),
    Switch(Text, bool, Switch),
    Field(Text, String, Action),
    /// The last part is something to know about it, and whether that is bad.
    Button(Text, Text, Action, Option<(String, bool)>),
    IconSize(u32),
    Page(RailPage, bool),
}

impl Row {
    fn height(&self) -> f32 {
        if matches!(self, Self::Heading(_)) { HEADING } else { OPTION }
    }
}

/// A line of one of the two lists.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Heading(Text),
    /// Why the last one was not added.
    Problem(Text),
    /// Where it is now, and something to know about it.
    Outside(Outside, PathBuf, String),
    /// Found automatically, cannot be removed.
    Found(PathBuf),
    History(PathBuf),
    Added(PathBuf),
    /// A `history::path_key`.
    Hidden(String),
    App(PathBuf),
    /// A `capture::Item::key`.
    NeverShown(String),
    /// As in `index::places`.
    Place(String),
    Skipped(PathBuf),
    /// The name of a saved search.
    Search(String),
}

#[derive(Default)]
pub struct SettingsPage {
    view: View,
    group: Group,
    /// The way back leads to the overview.
    from_overview: bool,
    /// Why the last thing typed in was not accepted.
    problem: Option<Text>,
    scroll: Scroll,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    /// The line below the knob that is being dragged. It is where it was then, although everything moves when the
    /// icons grow.
    sliding: Option<Rect>,
    moving: Option<RailPage>,
    entries: Vec<Entry>,
    /// The user is asked whether it is to be forgotten.
    removing: Option<Outside>,
}

impl SettingsPage {
    pub fn show_reminders(&mut self) {
        *self = Self { view: View::Reminders, from_overview: true, ..Self::default() };
    }

    pub fn show_searches(&mut self) {
        *self = Self { view: View::Searches, group: Group::Search, ..Self::default() };
    }

    pub fn show_rail(&mut self) {
        *self = Self { view: View::Rail, ..Self::default() };
    }

    /// The user has come here by the usual way.
    pub fn enter(&mut self) {
        if self.from_overview {
            *self = Self::default();
        }
    }

    fn rows(&self, cx: &Context) -> Vec<Row> {
        match self.view {
            View::Main => match self.group {
                Group::General => Self::general_rows(cx),
                Group::Terminal => Self::terminal_rows(cx),
                Group::Search => self.search_rows(cx),
                Group::Reminders => self.reminder_rows(cx),
                Group::Data => vec![
                    Row::Switch(Text::Record, cx.config.record, Switch::Record),
                    Row::Button(Text::SavedRecords, Text::Clear, Action::ClearRecords, None),
                    Row::Button(Text::FolderSources, Text::Manage, Action::Show(View::Folders), None),
                    Row::Button(Text::RestoreList, Text::Manage, Action::Show(View::Apps), None),
                ],
            },
            View::Reminders => self.reminder_rows(cx),
            View::Rail => {
                let rail = &cx.config.rail;
                let pages = rail.pages.iter().map(|page| Row::Page(*page, rail.shows(*page)));
                [Row::IconSize(rail.size), Row::Heading(Text::ShownPages)].into_iter().chain(pages).collect()
            }
            _ => vec![],
        }
    }

    fn search_rows(&self, cx: &Context) -> Vec<Row> {
        let wanted = &cx.config.search;
        let mut rows = vec![Row::Switch(Text::SearchFiles, wanted.on, Switch::Search)];
        if !wanted.on {
            return rows;
        }
        let keys = wanted.hotkey.to_string();
        let keys = match self.problem {
            Some(problem) => (t(cx.lang, problem).to_string(), true),
            None if cx.hotkey_taken => (format!("{keys} {}", t(cx.lang, Text::HotkeyTaken)), true),
            None => (keys, false),
        };
        let index = match &cx.index.building {
            Some((place, count)) => Some((text::indexing(cx.lang, place, *count), false)),
            None if cx.index.ready.is_empty() => None,
            None => Some((text::index_size(&cx.index.ready, cx.index.bytes), false)),
        };
        rows.push(Row::Switch(Text::QuickWindow, wanted.hotkey_on, Switch::Hotkey));
        if wanted.hotkey_on {
            rows.push(Row::Button(Text::Hotkey, Text::Change, Action::EditHotkey, Some(keys)));
        }
        rows.extend([
            Row::Switch(Text::InExplorer, wanted.in_explorer, Switch::Explorer),
            Row::Switch(Text::SearchHistory, cx.searches.keeps_history(), Switch::History),
            Row::Button(Text::SavedSearches, Text::Manage, Action::Show(View::Searches), None),
            Row::Button(Text::OutsidePlaces, Text::Manage, Action::Show(View::Outside), None),
            Row::Button(Text::OtherPlaces, Text::Manage, Action::Show(View::OtherPlaces), None),
            Row::Button(Text::SkippedFolders, Text::Manage, Action::Show(View::Skipped), None),
            Row::Button(Text::FileIndex, Text::RebuildIndex, Action::BuildIndex, index),
        ]);
        rows
    }

    fn reminder_rows(&self, cx: &Context) -> Vec<Row> {
        let wanted = &cx.config.reminders;
        let name = |choice: Text| t(cx.lang, choice).to_string();
        let delay = match wanted.push_after {
            0 => name(Text::AtOnce),
            minutes => text::minutes(cx.lang, minutes),
        };
        let away = match wanted.push_away {
            0 => name(Text::TurnedOff),
            minutes => text::minutes(cx.lang, minutes),
        };
        let proxy = match &wanted.push_proxy {
            Proxy::System => name(Text::SystemProxy),
            Proxy::None => name(Text::NoProxy),
            Proxy::Custom(stored) => without_password(&secret::reveal(stored).unwrap_or_default()),
        };
        let chat = if wanted.push_chat.is_empty() { name(Text::IsNotSet) } else { wanted.push_chat.clone() };
        let is_ready = !wanted.push_token.is_empty() && !wanted.push_chat.is_empty();
        let note = match (self.problem, cx.push) {
            (Some(problem), _) => Some((name(problem), true)),
            _ if wanted.push && !is_ready => Some((text::push_error(cx.lang, PushError::NotSet), true)),
            (_, Some(PushStatus::Sending)) => Some((name(Text::Sending), false)),
            (_, Some(PushStatus::Sent)) => Some((name(Text::Sent), false)),
            (_, Some(PushStatus::Failed(error))) => Some((text::push_error(cx.lang, error), true)),
            _ => None,
        };
        let sound = match &wanted.sound {
            Sound::System => name(Text::SystemDefault),
            Sound::File(file) => file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Sound::Off => name(Text::TurnedOff),
        };
        let token = if wanted.push_token.is_empty() { Text::IsNotSet } else { Text::IsSet };
        vec![
            Row::Heading(Text::ReminderEvents),
            Row::Switch(Text::OnWait, wanted.on_wait, Switch::OnWait),
            Row::Switch(Text::OnDone, wanted.on_done, Switch::OnDone),
            Row::Heading(Text::OnDesktop),
            Row::Switch(Text::ShowToast, wanted.toast, Switch::Toast),
            Row::Choice(Text::Sound, sound, MenuId::Sound),
            Row::Heading(Text::Telegram),
            Row::Switch(Text::EnablePush, wanted.push, Switch::Push),
            Row::Field(Text::BotToken, name(token), Action::EditToken),
            Row::Field(Text::ChatId, chat, Action::EditChat),
            Row::Choice(Text::PushDelay, delay, MenuId::PushAfter),
            Row::Choice(Text::AwayTime, away, MenuId::PushAway),
            Row::Choice(Text::ProxyServer, proxy, MenuId::PushProxy),
            Row::Button(Text::TestMessage, Text::Send, Action::TestPush, note),
        ]
    }

    fn general_rows(cx: &Context) -> Vec<Row> {
        let config = &*cx.config;
        let name = |choice: Text| t(cx.lang, choice).to_string();
        let theme = THEMES.iter().find(|(choice, _)| *choice == config.theme).map_or(Text::System, |c| c.1);
        let language =
            LANGUAGES.iter().find(|(choice, _)| *choice == config.language).map_or(Text::System, |c| c.1);
        vec![
            Row::Choice(Text::Theme, name(theme), MenuId::Theme),
            Row::Choice(Text::Language, name(language), MenuId::Language),
            Row::Button(Text::Sidebar, Text::Manage, Action::Show(View::Rail), None),
            Row::Switch(Text::Autostart, cx.autostart, Switch::Autostart),
            Row::Switch(Text::PopupAfterLogin, config.popup_after_login, Switch::Popup),
            Row::Switch(Text::Panel, config.panel.on, Switch::Panel),
            Row::Choice(Text::PanelDelay, text::seconds(cx.lang, config.panel.delay_ms), MenuId::PanelDelay),
        ]
    }

    fn terminal_rows(cx: &Context) -> Vec<Row> {
        let config = &*cx.config;
        let name = |choice: Text| t(cx.lang, choice).to_string();
        let terminal = text::terminal(&config.terminal);
        let mut rows = vec![Row::Choice(Text::DefaultTerminal, terminal, MenuId::DefaultTerminal)];
        match &config.terminal {
            Terminal::WindowsTerminal { profile } => {
                let profile = match profile {
                    None => name(Text::DefaultProfile),
                    Some(guid) => cx
                        .found
                        .wt_profiles
                        .iter()
                        .find(|profile| profile.guid == *guid)
                        .map_or_else(|| name(Text::ProfileGone), |profile| profile.name.clone()),
                };
                let mode = match config.open_mode {
                    OpenMode::NewWindow => Text::NewWindow,
                    OpenMode::NewTab => Text::NewTab,
                };
                rows.push(Row::Choice(Text::Profile, profile, MenuId::Profile));
                rows.push(Row::Choice(Text::OpenIn, name(mode), MenuId::OpenMode));
            }
            Terminal::Custom { program, args } => {
                let program = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
                rows.push(Row::Field(Text::Program, program, Action::Pick(Pick::Terminal)));
                rows.push(Row::Field(Text::Arguments, join_args(args), Action::EditArguments));
            }
            _ => {}
        }
        rows.extend([
            Row::Switch(Text::Embed, config.embed_terminals, Switch::Embed),
            Row::Switch(Text::HideBrowsers, config.hide_browsers, Switch::HideBrowsers),
        ]);
        rows
    }

    fn list_entries(&self, cx: &Context) -> Vec<Entry> {
        let config = &*cx.config;
        let sorted = |mut list: Vec<Entry>, heading: Text| {
            list.sort_by_key(|entry| format!("{entry:?}"));
            if !list.is_empty() {
                list.insert(0, Entry::Heading(heading));
            }
            list
        };
        match self.view {
            View::Main | View::Reminders | View::Rail => vec![],
            View::Folders => {
                let mut history: Vec<Entry> = cx
                    .history
                    .iter()
                    .filter(|file| !config.history_files.contains(file))
                    .cloned()
                    .map(Entry::Found)
                    .collect();
                history.extend(config.history_files.iter().cloned().map(Entry::History));
                let mut entries = sorted(history, Text::HistoryFiles);
                let added = config.added_dirs.iter().cloned().map(Entry::Added).collect();
                entries.extend(sorted(added, Text::AddedFolders));
                let hidden = config.hidden_dirs.iter().cloned().map(Entry::Hidden).collect();
                entries.extend(sorted(hidden, Text::HiddenFolders));
                entries
            }
            View::Apps => {
                let apps = config.extra_apps.iter().cloned().map(Entry::App).collect();
                let mut entries = sorted(apps, Text::AlwaysOffered);
                let never = config.never_show.iter().cloned().map(Entry::NeverShown).collect();
                entries.extend(sorted(never, Text::NeverShown));
                entries
            }
            View::Outside => {
                let entry = |place: &Outside| {
                    let state = cx.index.outside.iter().find(|state| state.place == *place);
                    let top = state.map_or(&place.path, |state| &state.top).clone();
                    let is_offline = state.is_some_and(|place| place.is_offline);
                    let size = state.and_then(|place| place.bytes).map(text::size);
                    let offline = is_offline.then(|| t(cx.lang, Text::Offline).to_string());
                    let about = offline.into_iter().chain(size).collect::<Vec<_>>().join(" · ");
                    Entry::Outside(place.clone(), top, about)
                };
                let places = config.search.outside.iter().map(entry);
                let first = self.problem.map_or(Entry::Heading(Text::OutsidePlacesWhat), Entry::Problem);
                [first].into_iter().chain(places).collect()
            }
            View::OtherPlaces => {
                let places = config.search.other().into_iter().map(Entry::Place);
                [Entry::Heading(Text::OtherPlacesWhat)].into_iter().chain(places).collect()
            }
            View::Skipped => {
                let skipped = config.search.skipped.iter().cloned().map(Entry::Skipped);
                sorted(skipped.collect(), Text::SkippedFoldersWhat)
            }
            View::Searches => {
                let saved = cx.searches.saved.iter().map(|search| Entry::Search(search.name.clone()));
                [Entry::Heading(Text::SavedSearchesWhat)].into_iter().chain(saved).collect()
            }
        }
    }

    fn content_height(&self, cx: &Context) -> f32 {
        let height = match self.view {
            View::Main | View::Reminders | View::Rail => self.rows(cx).iter().map(Row::height).sum(),
            _ => self.entries.len() as f32 * ROW,
        };
        height + 12.0
    }

    fn draw_options(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let width = (f.body.w - 24.0).min(WIDEST);
        let mut y = f.body.y - self.scroll.offset;
        for row in self.rows(cx) {
            let line = Rect::new(f.body.x + 12.0, y, width, row.height());
            y = line.bottom();
            if line.bottom() < f.body.y || line.y > f.body.bottom() {
                continue;
            }
            let field = widgets::control(line, line.right(), FIELD);
            let label = |label: Text| {
                c.text(TextStyle::Body, t(cx.lang, label), line, Align::Left, cx.theme.text);
                c.line(line.x, line.bottom() - 1.0, line.w, cx.theme.line);
            };
            match row {
                Row::Heading(name) => {
                    let area = Rect::new(line.x, line.y + 18.0, line.w, 20.0);
                    c.text(TextStyle::BodyStrong, t(cx.lang, name), area, Align::Left, cx.theme.text);
                }
                Row::Choice(name, value, menu) => {
                    label(name);
                    let hover = self.hits.add(field.clip(f.body), Hit::Menu(menu));
                    widgets::drop_down(c, cx.theme, field, &value, hover);
                }
                Row::Field(name, value, action) => {
                    label(name);
                    let hover = self.hits.add(field.clip(f.body), Hit::Action(action));
                    widgets::field(c, cx.theme, field, &value, hover);
                }
                Row::Switch(name, on, switch) => {
                    label(name);
                    self.hits
                        .add(widgets::control(line, line.right(), 56.0).clip(f.body), Hit::Switch(switch));
                    widgets::toggle(c, cx.theme, line, on);
                }
                Row::IconSize(size) => {
                    label(Text::IconSize);
                    self.hits.add(field.clip(f.body), Hit::Slider);
                    let share = (size - SMALLEST) as f32 / (LARGEST - SMALLEST) as f32;
                    widgets::slider(c, cx.theme, field, share, &size.to_string());
                }
                Row::Page(page, on) => {
                    let hover = self.hits.add(line.clip(f.body), Hit::Page(page));
                    let is_moving = self.moving == Some(page);
                    let wider = Rect { x: line.x - 8.0, w: line.w + 16.0, ..line };
                    widgets::row_background(c, cx.theme, wider, is_moving, hover && self.moving.is_none());
                    c.line(line.x, line.bottom() - 1.0, line.w, cx.theme.line);
                    let (_, glyph, name) = rail_page(page);
                    let color = if on { cx.theme.text } else { cx.theme.muted };
                    let grip = Rect::new(line.x, line.y, 28.0, line.h);
                    let icon = Rect::new(grip.right(), line.y, 28.0, line.h);
                    c.icon(TextStyle::Icon16, "\u{e784}", grip, cx.theme.muted);
                    c.icon(TextStyle::Icon16, glyph, icon, color);
                    let left = icon.right() + 8.0;
                    let area = Rect::new(left, line.y, line.right() - 64.0 - left, line.h);
                    c.text(TextStyle::Body, t(cx.lang, name), area, Align::Left, color);
                    let toggle = widgets::control(line, line.right(), 56.0);
                    self.hits.add(toggle.clip(f.body), Hit::Switch(Switch::Page(page)));
                    widgets::toggle(c, cx.theme, line, on);
                }
                Row::Button(name, button, action, note) => {
                    label(name);
                    let button = t(cx.lang, button);
                    let area = widgets::control(line, line.right(), widgets::plain_button_width(c, button));
                    let hover = self.hits.add(area.clip(f.body), Hit::Action(action));
                    widgets::plain_button(c, cx.theme, area, button, hover);
                    if let Some((note, is_bad)) = note {
                        let left = line.x + c.width(TextStyle::Body, t(cx.lang, name)) + 16.0;
                        let room = Rect::new(left, line.y, area.x - 12.0 - left, line.h);
                        let color = if is_bad { cx.theme.bad } else { cx.theme.muted };
                        c.text(TextStyle::Detail, &note, room, Align::Right, color);
                    }
                }
            }
        }
    }

    fn draw_entries(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        if self.entries.is_empty() {
            let area = f.body.center(f.body.w, 20.0);
            c.text(TextStyle::Body, t(cx.lang, Text::NothingAdded), area, Align::Center, cx.theme.muted);
            return;
        }
        for (i, entry) in self.entries.iter().enumerate() {
            let y = f.body.y + i as f32 * ROW - self.scroll.offset;
            let line = Rect::new(f.body.x + 12.0, y, f.body.w - 24.0, ROW);
            if line.bottom() < f.body.y || line.y > f.body.bottom() {
                continue;
            }
            let mut about = "";
            let (label, button) = match entry {
                Entry::Heading(name) | Entry::Problem(name) => {
                    let area = Rect::new(line.x, line.y + 12.0, line.w, 24.0);
                    let is_bad = matches!(entry, Entry::Problem(_));
                    let color = if is_bad { cx.theme.bad } else { cx.theme.muted };
                    c.text(TextStyle::Caption, t(cx.lang, *name), area, Align::Left, color);
                    continue;
                }
                Entry::Outside(_, path, state) => {
                    about = state;
                    (path.to_string_lossy(), Some(Text::Remove))
                }
                Entry::Found(path) => (path.to_string_lossy(), None),
                Entry::History(path) | Entry::Added(path) | Entry::App(path) | Entry::Skipped(path) => {
                    (path.to_string_lossy(), Some(Text::Remove))
                }
                Entry::Place(rule) => (text::place_rule(cx.lang, rule).into(), Some(Text::Remove)),
                Entry::Search(name) => (name.into(), Some(Text::Remove)),
                Entry::Hidden(key) => (key.into(), Some(Text::ShowAgain)),
                Entry::NeverShown(key) => {
                    (key.split_once(' ').map_or(&**key, |(_, path)| path).into(), Some(Text::ShowAgain))
                }
            };
            let mut right = line.right();
            if let Some(button) = button {
                let button = t(cx.lang, button);
                let area = widgets::control(line, line.right(), widgets::plain_button_width(c, button));
                let hover = self.hits.add(area.clip(f.body), Hit::Remove(i));
                widgets::plain_button(c, cx.theme, area, button, hover);
                right = area.x - 16.0;
            }
            if !about.is_empty() {
                let width = c.width(TextStyle::Detail, about);
                let area = Rect::new(right - width, line.y, width, line.h);
                c.text(TextStyle::Detail, about, area, Align::Right, cx.theme.muted);
                right = area.x - 16.0;
            }
            let area = Rect::new(line.x, line.y, right - line.x, line.h);
            c.text(TextStyle::Body, &label, area, Align::Left, cx.theme.text);
        }
    }

    fn draw_groups(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        draw_header(c, f, cx, Text::Settings);
        let mut left = f.header.x + MARGIN + c.width(TextStyle::Title, t(cx.lang, Text::Settings)) + 16.0;
        for (group, label) in GROUPS {
            let label = t(cx.lang, label);
            let area = Rect::new(left, f.header.y, c.width(TextStyle::Body, label) + 24.0, f.header.h);
            let hover = self.hits.add(area, Hit::Group(group));
            let is_shown = group == self.group;
            let color = if is_shown || hover { cx.theme.text } else { cx.theme.muted };
            c.text(TextStyle::Body, label, area, Align::Center, color);
            if is_shown {
                let line = Rect::new(area.x + 12.0, area.bottom() - 3.0, area.w - 24.0, 3.0);
                c.fill(line, 1.5, cx.theme.accent);
            }
            left = area.right();
        }
    }

    /// Title with a way back on the left and what can be done on the right.
    fn draw_list_header(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let (title, buttons): (Text, &[(Text, Action)]) = match self.view {
            View::Folders => (
                Text::FolderSources,
                &[
                    (Text::AddFolder, Action::Pick(Pick::Folder)),
                    (Text::AddHistory, Action::Pick(Pick::History)),
                ],
            ),
            View::Reminders => (Text::ReminderSettings, &[]),
            View::Rail => (Text::Sidebar, &[(Text::ResetSidebar, Action::ResetRail)]),
            View::OtherPlaces => (
                Text::OtherPlaces,
                &[
                    (Text::ResetPlaces, Action::ResetPlaces),
                    (Text::AddName, Action::AddPlaceName),
                    (Text::AddFolder, Action::Pick(Pick::OtherPlace)),
                ],
            ),
            View::Outside => (Text::OutsidePlaces, &[(Text::AddFolder, Action::Pick(Pick::Outside))]),
            View::Skipped => (Text::SkippedFolders, &[(Text::AddFolder, Action::Pick(Pick::Skipped))]),
            View::Searches => (Text::SavedSearches, &[]),
            _ => (Text::RestoreList, &[(Text::AddProgram, Action::Pick(Pick::App))]),
        };
        let hover = self.hits.add(back_button(f), Hit::Action(Action::Show(View::Main)));
        draw_sub_header(c, f, cx, title, hover);
        let mut right = f.header.right() - MARGIN;
        for (label, action) in buttons {
            let label = t(cx.lang, *label);
            let area = widgets::control(f.header, right, widgets::plain_button_width(c, label));
            let hover = self.hits.add(area, Hit::Action(*action));
            widgets::plain_button(c, cx.theme, area, label, hover);
            right = area.x - 8.0;
        }
    }

    /// What is being dragged follows the mouse. Returns whether that changes anything.
    fn change_rail(&mut self, x: f32, y: f32, cx: &mut Context) -> bool {
        let rail = &mut cx.config.rail;
        if let Some(track) = self.sliding {
            let share = ((x - track.x) / track.w).clamp(0.0, 1.0);
            let size = SMALLEST + (share * (LARGEST - SMALLEST) as f32).round() as u32;
            return std::mem::replace(&mut rail.size, size) != size;
        }
        let Some(page) = self.moving else { return false };
        let rows = rail.pages.iter().filter_map(|page| self.hits.area(Hit::Page(*page)));
        let top = rows.map(|row| row.y).fold(f32::INFINITY, f32::min);
        rail.put(page, ((y - top) / OPTION).max(0.0) as usize)
    }

    fn open_menu(&self, id: MenuId, cx: &Context) -> Effect {
        let name = |label: Text| t(cx.lang, label);
        let config = &*cx.config;
        let items = match id {
            MenuId::DefaultTerminal => terminals(cx)
                .iter()
                .map(|terminal| match terminal {
                    Some(terminal) => {
                        let same =
                            std::mem::discriminant(terminal) == std::mem::discriminant(&config.terminal);
                        MenuItem::new(text::terminal(terminal), same)
                    }
                    None => {
                        let custom = matches!(config.terminal, Terminal::Custom { .. });
                        MenuItem::new(name(Text::Custom), custom)
                    }
                })
                .collect(),
            MenuId::Profile => {
                let current = match &config.terminal {
                    Terminal::WindowsTerminal { profile } => profile.as_deref(),
                    _ => None,
                };
                let first = MenuItem::new(name(Text::DefaultProfile), current.is_none());
                let others = cx
                    .found
                    .wt_profiles
                    .iter()
                    .map(|profile| MenuItem::new(&profile.name, current == Some(&profile.guid)));
                std::iter::once(first).chain(others).collect()
            }
            MenuId::OpenMode => vec![
                MenuItem::new(name(Text::NewWindow), config.open_mode == OpenMode::NewWindow),
                MenuItem::new(name(Text::NewTab), config.open_mode == OpenMode::NewTab),
            ],
            MenuId::Theme => {
                THEMES.map(|(choice, label)| MenuItem::new(name(label), choice == config.theme)).into()
            }
            MenuId::Language => {
                LANGUAGES.map(|(choice, label)| MenuItem::new(name(label), choice == config.language)).into()
            }
            MenuId::Sound => {
                let sound = &config.reminders.sound;
                vec![
                    MenuItem::new(name(Text::SystemDefault), *sound == Sound::System),
                    MenuItem::new(name(Text::CustomSound), matches!(sound, Sound::File(_))),
                    MenuItem::new(name(Text::TurnedOff), *sound == Sound::Off),
                ]
            }
            MenuId::PanelDelay => {
                let item = |ms| MenuItem::new(text::seconds(cx.lang, ms), ms == config.panel.delay_ms);
                PANEL_DELAYS.map(item).into()
            }
            MenuId::PushAfter => {
                let known = DELAYS.map(|minutes| {
                    let label = if minutes == 0 {
                        name(Text::AtOnce).into()
                    } else {
                        text::minutes(cx.lang, minutes)
                    };
                    MenuItem::new(label, minutes == config.reminders.push_after)
                });
                let is_other = !DELAYS.contains(&config.reminders.push_after);
                known.into_iter().chain([MenuItem::new(name(Text::CustomChoice), is_other)]).collect()
            }
            MenuId::PushAway => {
                let chosen = config.reminders.push_away;
                let known =
                    AWAY.map(|minutes| MenuItem::new(text::minutes(cx.lang, minutes), minutes == chosen));
                let is_other = chosen != 0 && !AWAY.contains(&chosen);
                let others = [
                    MenuItem::new(name(Text::CustomChoice), is_other),
                    MenuItem::new(name(Text::TurnedOff), chosen == 0),
                ];
                known.into_iter().chain(others).collect()
            }
            MenuId::PushProxy => {
                let proxy = &config.reminders.push_proxy;
                vec![
                    MenuItem::new(name(Text::SystemProxy), *proxy == Proxy::System),
                    MenuItem::new(name(Text::NoProxy), *proxy == Proxy::None),
                    MenuItem::new(name(Text::CustomChoice), matches!(proxy, Proxy::Custom(_))),
                ]
            }
            _ => return Effect::None,
        };
        match self.hits.area(Hit::Menu(id)) {
            Some(anchor) => Effect::Run(Command::Menu { id, anchor, items }),
            None => Effect::None,
        }
    }

    fn click(&mut self, hit: Hit, cx: &mut Context) -> Effect {
        match hit {
            Hit::Switch(Switch::Autostart) => Effect::Run(Command::SetAutostart(!cx.autostart)),
            Hit::Switch(Switch::Popup) => {
                cx.config.popup_after_login = !cx.config.popup_after_login;
                Effect::Save
            }
            Hit::Switch(Switch::Record) => {
                cx.config.record = !cx.config.record;
                Effect::Save
            }
            Hit::Switch(Switch::Embed) => switch_embedding(cx),
            Hit::Switch(Switch::Panel) => {
                cx.config.panel.on = !cx.config.panel.on;
                Effect::Save
            }
            Hit::Switch(Switch::HideBrowsers) => {
                cx.config.hide_browsers = !cx.config.hide_browsers;
                Effect::Save
            }
            Hit::Switch(Switch::Search) if cx.config.search.on => {
                let dialog = Dialog {
                    title: t(cx.lang, Text::AskStopSearching).into(),
                    text: vec![t(cx.lang, Text::AskStopSearchingWhat).into()],
                    ok: t(cx.lang, Text::TurnOff).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::StopSearching, dialog })
            }
            Hit::Switch(Switch::Search) => {
                cx.config.search.on = true;
                Effect::Save
            }
            Hit::Switch(Switch::Hotkey) => {
                self.problem = None;
                cx.config.search.hotkey_on = !cx.config.search.hotkey_on;
                Effect::Save
            }
            Hit::Switch(Switch::Explorer) => {
                cx.config.search.in_explorer = !cx.config.search.in_explorer;
                Effect::Save
            }
            Hit::Switch(Switch::History) => {
                let is_wanted = !cx.searches.keeps_history();
                cx.searches.keep_history(is_wanted);
                Effect::SaveSearches
            }
            Hit::Action(Action::EditHotkey) => {
                self.problem = None;
                let dialog = Dialog {
                    title: t(cx.lang, Text::Hotkey).into(),
                    text: vec![t(cx.lang, Text::AskHotkey).into()],
                    input: Some(cx.config.search.hotkey.to_string()),
                    records_keys: true,
                    ok: t(cx.lang, Text::Ok).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::Hotkey, dialog })
            }
            Hit::Action(Action::AddPlaceName) => {
                ask_for(cx, Prompt::PlaceName, Text::AddName, Text::AskPlaceName, String::new())
            }
            Hit::Action(Action::ResetPlaces) => {
                cx.config.search.other = None;
                Effect::Save
            }
            Hit::Action(Action::BuildIndex) => Effect::Run(Command::Find(Order::Build)),
            Hit::Switch(Switch::Page(page)) => {
                cx.config.rail.toggle(page);
                Effect::Save
            }
            Hit::Action(Action::ResetRail) => {
                cx.config.rail = Rail::default();
                Effect::Save
            }
            Hit::Switch(switch @ (Switch::OnWait | Switch::OnDone | Switch::Toast | Switch::Push)) => {
                self.problem = None;
                let wanted = &mut cx.config.reminders;
                let on = match switch {
                    Switch::OnWait => &mut wanted.on_wait,
                    Switch::OnDone => &mut wanted.on_done,
                    Switch::Push => &mut wanted.push,
                    _ => &mut wanted.toast,
                };
                *on = !*on;
                Effect::Save
            }
            Hit::Action(Action::Show(View::Main)) if self.from_overview => {
                Effect::Run(Command::Go(Page::Overview))
            }
            Hit::Action(Action::Show(view)) => {
                *self = Self { view, group: self.group, ..Self::default() };
                Effect::Redraw
            }
            Hit::Group(group) => {
                *self = Self { group, ..Self::default() };
                Effect::Redraw
            }
            Hit::Action(Action::Pick(pick)) => Effect::Run(Command::Pick(pick)),
            Hit::Action(Action::EditArguments) => {
                let Terminal::Custom { args, .. } = &cx.config.terminal else { return Effect::None };
                let dialog = Dialog {
                    title: t(cx.lang, Text::Arguments).into(),
                    text: vec![t(cx.lang, Text::DirPlaceholder).into()],
                    input: Some(join_args(args)),
                    ok: t(cx.lang, Text::Ok).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::TerminalArguments, dialog })
            }
            // what is saved already is not shown again
            Hit::Action(Action::EditToken) => {
                ask_for(cx, Prompt::PushToken, Text::BotToken, Text::AskToken, String::new())
            }
            Hit::Action(Action::EditChat) => {
                let chat = cx.config.reminders.push_chat.clone();
                ask_for(cx, Prompt::PushChat, Text::ChatId, Text::AskChat, chat)
            }
            Hit::Action(Action::TestPush) => {
                self.problem = None;
                Effect::Run(Command::TestPush)
            }
            Hit::Action(Action::ClearRecords) => {
                let dialog = Dialog {
                    title: t(cx.lang, Text::AskClear).into(),
                    text: vec![t(cx.lang, Text::AskClearWhy).into()],
                    ok: t(cx.lang, Text::Clear).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::ClearRecords, dialog })
            }
            Hit::Remove(i) => {
                let config = &mut *cx.config;
                match &self.entries[i] {
                    Entry::History(file) => config.history_files.retain(|other| other != file),
                    Entry::Added(dir) => config.added_dirs.retain(|other| other != dir),
                    Entry::Hidden(key) => {
                        config.hidden_dirs.remove(key);
                    }
                    Entry::NeverShown(key) => {
                        config.never_show.remove(key);
                    }
                    Entry::App(exe) => config.extra_apps.retain(|other| other != exe),
                    Entry::Place(rule) => {
                        let mut others = config.search.other();
                        others.retain(|other| other != rule);
                        config.search.other = Some(others);
                    }
                    Entry::Skipped(dir) => config.search.skipped.retain(|other| other != dir),
                    Entry::Outside(place, top, _) => {
                        self.problem = None;
                        if cx.index.outside.iter().any(|state| state.place == *place && state.is_offline) {
                            let dialog = Dialog {
                                title: text::ask_forget(cx.lang, &top.to_string_lossy()),
                                text: vec![t(cx.lang, Text::ForgetOfflineWhat).into()],
                                ok: t(cx.lang, Text::Remove).into(),
                                cancel: Some(t(cx.lang, Text::Cancel).into()),
                                ..Dialog::default()
                            };
                            self.removing = Some(place.clone());
                            return Effect::Run(Command::Ask { prompt: Prompt::ForgetPlace, dialog });
                        }
                        config.search.outside.retain(|other| other != place);
                    }
                    Entry::Search(name) => {
                        cx.searches.saved.retain(|search| search.name != *name);
                        self.hits.clear();
                        return Effect::SaveSearches;
                    }
                    Entry::Heading(_) | Entry::Problem(_) | Entry::Found(_) => {}
                }
                // the rest moves up: a second click must not remove the next one
                self.hits.clear();
                Effect::Save
            }
            Hit::Menu(_) | Hit::Slider | Hit::Page(_) | Hit::Thumb => Effect::None,
        }
    }
}

fn ask_for(cx: &Context, prompt: Prompt, title: Text, text: Text, input: String) -> Effect {
    let dialog = Dialog {
        title: t(cx.lang, title).into(),
        text: vec![t(cx.lang, text).into()],
        input: Some(input),
        ok: t(cx.lang, Text::Ok).into(),
        cancel: Some(t(cx.lang, Text::Cancel).into()),
        ..Dialog::default()
    };
    Effect::Run(Command::Ask { prompt, dialog })
}

fn without_password(address: &str) -> String {
    match (address.split_once("://"), address.rsplit_once('@')) {
        (Some((scheme, _)), Some((_, server))) => format!("{scheme}://{server}"),
        (None, Some((_, server))) => server.to_string(),
        _ => address.to_string(),
    }
}

/// What can be chosen as the default; `None` stands for a program of the user's own.
fn terminals(cx: &Context) -> Vec<Option<Terminal>> {
    let profile = match &cx.config.terminal {
        Terminal::WindowsTerminal { profile } => profile.clone(),
        _ => None,
    };
    [
        (cx.found.wt.is_some(), Terminal::WindowsTerminal { profile }),
        (cx.found.pwsh.is_some(), Terminal::Pwsh),
        (cx.found.powershell.is_some(), Terminal::WindowsPowerShell),
        (cx.found.cmd.is_some(), Terminal::Cmd),
        (cx.found.git_bash.is_some(), Terminal::GitBash),
    ]
    .into_iter()
    .filter_map(|(available, terminal)| available.then_some(Some(terminal)))
    .chain([None])
    .collect()
}

impl PageView for SettingsPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        self.entries = self.list_entries(cx);
        let content = self.content_height(cx);
        self.scroll.by(0.0, content, f.body.h);
        match self.view {
            View::Main => self.draw_groups(c, f, cx),
            _ => self.draw_list_header(c, f, cx),
        }
        c.clip(f.body, || match self.view {
            View::Main | View::Reminders | View::Rail => self.draw_options(c, f, cx),
            _ => self.draw_entries(c, f, cx),
        });
        widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let (content, view) = (self.content_height(cx), f.body.h);
        match event {
            Mouse::Move(x, y) => {
                let dragged = self.scroll.drag(y - f.body.y, content, view) || self.change_rail(x, y, cx);
                if self.hits.moved(Some((x, y))) || dragged { Effect::Redraw } else { Effect::None }
            }
            Mouse::Leave => {
                if self.hits.moved(None) {
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            Mouse::Down(x, y) | Mouse::Double(x, y) => match self.hits.press(x, y) {
                Some(Hit::Menu(id)) => self.open_menu(id, cx),
                Some(Hit::Thumb) => {
                    self.scroll.grab(y - f.body.y, content, view);
                    Effect::Redraw
                }
                Some(Hit::Slider) => {
                    self.sliding = self.hits.area(Hit::Slider).map(widgets::slider_track);
                    self.change_rail(x, y, cx);
                    Effect::Redraw
                }
                Some(Hit::Page(page)) => {
                    self.moving = Some(page);
                    Effect::Redraw
                }
                hit => {
                    self.pressed = hit;
                    Effect::None
                }
            },
            Mouse::Up | Mouse::Lost if self.sliding.is_some() || self.moving.is_some() => {
                (self.sliding, self.moving) = (None, None);
                Effect::Save
            }
            Mouse::Up => {
                self.scroll.release();
                match self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit)) {
                    Some(hit) => self.click(hit, cx),
                    None => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, content, view);
                Effect::Redraw
            }
            Mouse::Lost => {
                self.scroll.release();
                self.pressed = None;
                Effect::Redraw
            }
            Mouse::Right(..) => Effect::None,
        }
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        self.problem = None;
        match menu {
            MenuId::DefaultTerminal => match terminals(cx).swap_remove(index) {
                Some(terminal) => cx.config.terminal = terminal,
                None => return Effect::Run(Command::Pick(Pick::Terminal)),
            },
            MenuId::Profile => {
                let profile = index.checked_sub(1).map(|i| cx.found.wt_profiles[i].guid.clone());
                cx.config.terminal = Terminal::WindowsTerminal { profile };
            }
            MenuId::OpenMode => {
                cx.config.open_mode = if index == 0 { OpenMode::NewWindow } else { OpenMode::NewTab };
            }
            MenuId::Theme => cx.config.theme = THEMES[index].0,
            MenuId::Language => cx.config.language = LANGUAGES[index].0,
            MenuId::Sound => match index {
                0 => cx.config.reminders.sound = Sound::System,
                1 => return Effect::Run(Command::Pick(Pick::Sound)),
                _ => cx.config.reminders.sound = Sound::Off,
            },
            MenuId::PanelDelay => cx.config.panel.delay_ms = PANEL_DELAYS[index],
            MenuId::PushAfter => match DELAYS.get(index) {
                Some(minutes) => cx.config.reminders.push_after = *minutes,
                None => {
                    let minutes = cx.config.reminders.push_after.to_string();
                    return ask_for(cx, Prompt::PushAfter, Text::PushDelay, Text::AskMinutes, minutes);
                }
            },
            MenuId::PushAway => match AWAY.get(index) {
                Some(minutes) => cx.config.reminders.push_away = *minutes,
                None if index == AWAY.len() => {
                    let minutes = cx.config.reminders.push_away.to_string();
                    return ask_for(cx, Prompt::PushAway, Text::AwayTime, Text::AskMinutes, minutes);
                }
                None => cx.config.reminders.push_away = 0,
            },
            MenuId::PushProxy => match index {
                0 => cx.config.reminders.push_proxy = Proxy::System,
                1 => cx.config.reminders.push_proxy = Proxy::None,
                _ => {
                    let address = match &cx.config.reminders.push_proxy {
                        Proxy::Custom(stored) => secret::reveal(stored).unwrap_or_default(),
                        _ => String::new(),
                    };
                    return ask_for(cx, Prompt::PushProxy, Text::ProxyServer, Text::AskProxy, address);
                }
            },
            _ => return Effect::None,
        }
        Effect::Save
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, cx: &mut Context) -> Effect {
        let config = &mut *cx.config;
        match pick {
            Pick::Terminal => {
                let args = match &config.terminal {
                    Terminal::Custom { args, .. } => args.clone(),
                    _ => vec![],
                };
                config.terminal = Terminal::Custom { program: path, args };
            }
            Pick::History if !config.history_files.contains(&path) => config.history_files.push(path),
            Pick::App if !config.extra_apps.contains(&path) => config.extra_apps.push(path),
            Pick::Sound => config.reminders.sound = Sound::File(path),
            Pick::OtherPlace => add_place(&mut config.search, path.to_string_lossy().into()),
            Pick::Outside => self.problem = add_outside(&mut config.search, path).err(),
            Pick::Skipped if !config.search.skipped.contains(&path) => config.search.skipped.push(path),
            _ => {}
        }
        Effect::Save
    }

    fn answered(&mut self, prompt: Prompt, answer: String, cx: &mut Context) -> Effect {
        match prompt {
            Prompt::TerminalArguments => {
                if let Terminal::Custom { args, .. } = &mut cx.config.terminal {
                    *args = split_args(&answer);
                }
            }
            Prompt::ClearRecords => return Effect::Run(Command::ClearRecords),
            Prompt::Embed => cx.config.embed_terminals = true,
            Prompt::ProgramArguments => return Effect::None,
            Prompt::StopSearching => return Effect::Run(Command::StopSearching),
            Prompt::ForgetPlace => {
                let place = self.removing.take();
                cx.config.search.outside.retain(|other| Some(other) != place.as_ref());
            }
            Prompt::Hotkey => match answer.parse() {
                Ok(hotkey) => cx.config.search.hotkey = hotkey,
                Err(_) => {
                    self.problem = Some(Text::HotkeyNeedsMore);
                    return Effect::Redraw;
                }
            },
            Prompt::PlaceName => {
                let name = answer.trim();
                if name.is_empty() || name.contains(['/', ':', '\\']) {
                    return Effect::Redraw;
                }
                add_place(&mut cx.config.search, name.into());
            }
            _ => {
                self.problem = accept(prompt, answer.trim(), &mut cx.config.reminders).err();
                if self.problem.is_some() {
                    return Effect::Redraw;
                }
            }
        }
        Effect::Save
    }
}

/// It is searched from now on, unless it is already.
pub fn add_outside(settings: &mut SearchSettings, path: PathBuf) -> Result<(), Text> {
    if has_journal(&path) {
        return Err(Text::IsSearchedAlready);
    }
    settings.add_outside(Outside::new(path)).map_err(|why| match why {
        Refused::Known => Text::IsSearchedAlready,
        Refused::Full => Text::TooManyPlaces,
    })
}

/// What is found there comes last.
fn add_place(settings: &mut SearchSettings, rule: String) {
    let mut others = settings.other();
    if !others.iter().any(|other| other.to_lowercase() == rule.to_lowercase()) {
        others.push(rule);
        settings.other = Some(others);
    }
}

/// Takes over what was typed in for the notifications, or says what is wrong with it.
fn accept(prompt: Prompt, answer: &str, wanted: &mut Reminders) -> Result<(), Text> {
    let minutes = || answer.parse().ok().filter(|minutes| *minutes <= MOST_MINUTES).ok_or(Text::BadMinutes);
    let protected = |is_valid: bool| secret::protect(answer).filter(|_| is_valid);
    match prompt {
        // the one that is saved stays
        Prompt::PushToken if answer.is_empty() => {}
        Prompt::PushToken => {
            wanted.push_token = protected(push::is_token(answer)).ok_or(Text::BadTokenFormat)?;
        }
        Prompt::PushChat if answer.is_empty() || push::is_chat(answer) => wanted.push_chat = answer.into(),
        Prompt::PushChat => return Err(Text::BadChatFormat),
        Prompt::PushAfter => wanted.push_after = minutes()?,
        Prompt::PushAway => wanted.push_away = minutes()?,
        Prompt::PushProxy => {
            let is_valid = push::proxy_address(answer).is_some();
            wanted.push_proxy = Proxy::Custom(protected(is_valid).ok_or(Text::BadProxyFormat)?);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::finder::{IndexState, OutsideState};
    use crate::terminal::FoundTerminals;
    use crate::text::Lang;

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let (found, theme) = (FoundTerminals::default(), &crate::ui::theme::DARK);
        let (sessions, history, autostart) = (&[][..], &[][..], false);
        let (push, lang) = (None, Lang::Zh);
        let (isolation, isolating) = (&crate::isolation::NOTHING, None);
        f(&mut Context {
            config,
            found: &found,
            sessions,
            history,
            isolation,
            isolating,
            autostart,
            push,
            hotkey_taken: false,
            theme,
            index: &Default::default(),
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Default::default(),
            lang,
        })
    }

    #[test]
    fn every_change_of_the_notifications_is_saved() {
        let mut config = Config::default();
        let before = config.reminders.clone();
        let mut page = SettingsPage::default();
        with_context(&mut config, |cx| {
            for switch in [Switch::OnWait, Switch::OnDone, Switch::Toast] {
                assert!(matches!(page.click(Hit::Switch(switch), cx), Effect::Save));
            }
            assert!(matches!(page.chosen(MenuId::Sound, 2, cx), Effect::Save));
            let changed = &cx.config.reminders;
            let switches = (changed.on_wait, changed.on_done, changed.toast);
            assert_eq!(switches, (!before.on_wait, !before.on_done, !before.toast));
            assert_eq!(changed.sound, Sound::Off);
            // nothing changes before a file has been chosen
            assert!(matches!(page.chosen(MenuId::Sound, 1, cx), Effect::Run(Command::Pick(Pick::Sound))));
            assert_eq!(cx.config.reminders.sound, Sound::Off);
            assert!(matches!(page.picked(Pick::Sound, r"D:\a.wav".into(), cx), Effect::Save));
            assert_eq!(cx.config.reminders.sound, Sound::File(r"D:\a.wav".into()));
        });
    }

    fn at(x: f32, y: f32) -> (Mouse, Mouse) {
        (Mouse::Down(x, y), Mouse::Move(x, y))
    }

    #[test]
    fn the_icons_grow_while_the_knob_is_dragged() {
        let mut config = Config::default();
        let mut page = SettingsPage { view: View::Rail, ..SettingsPage::default() };
        let area = Rect::new(500.0, 100.0, 200.0, 32.0);
        page.hits.add(area, Hit::Slider);
        let track = widgets::slider_track(area);
        let f = crate::ui::layout::frame(1000.0, 640.0, false);
        with_context(&mut config, |cx| {
            page.mouse(at(track.x + track.w / 2.0, 110.0).0, &f, cx);
            assert_eq!(cx.config.rail.size, 32);
            // everything has moved to the right by now, but the size only follows the mouse
            page.hits.clear();
            page.hits.add(Rect { x: 530.0, ..area }, Hit::Slider);
            assert!(matches!(page.mouse(at(track.right() + 50.0, 300.0).1, &f, cx), Effect::Redraw));
            assert_eq!(cx.config.rail.size, LARGEST);
            page.mouse(at(0.0, 110.0).1, &f, cx);
            assert_eq!(cx.config.rail.size, SMALLEST);
            assert!(matches!(page.mouse(Mouse::Up, &f, cx), Effect::Save));
            // the button is up
            page.mouse(at(track.right(), 110.0).1, &f, cx);
            assert_eq!(cx.config.rail.size, SMALLEST);
        });
    }

    #[test]
    fn pages_are_dragged_into_another_order_and_hidden_with_their_switch() {
        use RailPage::*;
        let mut config = Config::default();
        let mut page = SettingsPage { view: View::Rail, ..SettingsPage::default() };
        let place = |i: usize| Rect::new(80.0, 200.0 + i as f32 * OPTION, 600.0, OPTION);
        for (i, name) in config.rail.pages.iter().enumerate() {
            page.hits.add(place(i), Hit::Page(*name));
        }
        let middle = |i: usize| place(i).y + OPTION / 2.0;
        let f = crate::ui::layout::frame(1000.0, 640.0, false);
        with_context(&mut config, |cx| {
            page.mouse(at(100.0, middle(4)).0, &f, cx);
            page.mouse(at(100.0, middle(1)).1, &f, cx);
            assert_eq!(cx.config.rail.pages, [Launch, Restore, Recent, Find, Overview]);
            page.mouse(at(100.0, 0.0).1, &f, cx);
            assert_eq!(cx.config.rail.pages, [Restore, Launch, Recent, Find, Overview]);
            page.mouse(at(100.0, 639.0).1, &f, cx);
            assert_eq!(cx.config.rail.pages, [Launch, Recent, Find, Overview, Restore]);
            // the user has switched to another program: it stays where it is
            assert!(matches!(page.mouse(Mouse::Lost, &f, cx), Effect::Save));
            page.mouse(at(100.0, 0.0).1, &f, cx);
            assert_eq!(cx.config.rail.pages, [Launch, Recent, Find, Overview, Restore]);

            assert!(matches!(page.click(Hit::Switch(Switch::Page(Recent)), cx), Effect::Save));
            assert!(!cx.config.rail.shows(Recent));
            assert!(matches!(page.click(Hit::Action(Action::ResetRail), cx), Effect::Save));
            assert_eq!(cx.config.rail, Rail::default());
        });
    }

    #[test]
    fn what_is_typed_in_is_checked_before_it_is_saved() {
        let mut config = Config::default();
        let mut page = SettingsPage { view: View::Reminders, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            let mut answer = |cx: &mut Context, prompt, text: &str| {
                let saved = matches!(page.answered(prompt, text.into(), cx), Effect::Save);
                (saved, page.problem)
            };
            let ok = (true, None);
            assert_eq!(answer(cx, Prompt::PushToken, " 12:abc \t"), ok);
            assert_eq!(answer(cx, Prompt::PushToken, "abc"), (false, Some(Text::BadTokenFormat)));
            // closed without typing anything
            assert_eq!(answer(cx, Prompt::PushToken, ""), ok);
            assert_eq!(secret::reveal(&cx.config.reminders.push_token).as_deref(), Some("12:abc"));

            assert_eq!(answer(cx, Prompt::PushChat, "-100123"), ok);
            assert_eq!(answer(cx, Prompt::PushChat, "me"), (false, Some(Text::BadChatFormat)));
            assert_eq!(cx.config.reminders.push_chat, "-100123");

            assert_eq!(answer(cx, Prompt::PushAfter, "7"), ok);
            assert_eq!(answer(cx, Prompt::PushAway, "1440"), ok);
            for bad in ["1441", "-1", "2.5", "", "soon"] {
                assert_eq!(answer(cx, Prompt::PushAfter, bad), (false, Some(Text::BadMinutes)), "{bad}");
            }
            assert_eq!((cx.config.reminders.push_after, cx.config.reminders.push_away), (7, 1440));

            assert_eq!(answer(cx, Prompt::PushProxy, "socks5://me:pw@127.0.0.1:7890"), ok);
            assert_eq!(answer(cx, Prompt::PushProxy, "7890"), (false, Some(Text::BadProxyFormat)));
            let Proxy::Custom(stored) = &cx.config.reminders.push_proxy else { panic!("not saved") };
            assert!(!stored.contains("pw"));
            assert_eq!(without_password(&secret::reveal(stored).unwrap()), "socks5://127.0.0.1:7890");
        });
    }

    #[test]
    fn the_lists_of_minutes_say_what_they_do() {
        let mut config = Config::default();
        let mut page = SettingsPage { view: View::Reminders, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            page.chosen(MenuId::PushAfter, 0, cx);
            page.chosen(MenuId::PushAway, 3, cx);
            assert_eq!((cx.config.reminders.push_after, cx.config.reminders.push_away), (0, 10));
            let asks = |effect, expected| matches!(effect, Effect::Run(Command::Ask { prompt, .. }) if prompt == expected);
            assert!(asks(page.chosen(MenuId::PushAfter, 6, cx), Prompt::PushAfter));
            assert!(asks(page.chosen(MenuId::PushAway, 4, cx), Prompt::PushAway));
            page.problem = Some(Text::BadMinutes);
            page.chosen(MenuId::PushAway, 5, cx);
            assert_eq!((cx.config.reminders.push_away, page.problem), (0, None));
            assert!(asks(page.chosen(MenuId::PushProxy, 2, cx), Prompt::PushProxy));
            page.chosen(MenuId::PushProxy, 1, cx);
            assert_eq!(cx.config.reminders.push_proxy, Proxy::None);
        });
    }

    #[test]
    fn a_push_that_cannot_work_says_why() {
        let mut config = Config::default();
        let page = SettingsPage { view: View::Reminders, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            let note = |cx: &Context| {
                page.rows(cx).into_iter().find_map(|row| match row {
                    Row::Button(.., note) => note,
                    _ => None,
                })
            };
            assert_eq!(note(cx), None);
            cx.config.reminders.push = true;
            assert_eq!(note(cx), Some(("请先设置 Bot Token 和 Chat ID".into(), true)));
            cx.config.reminders.push_token = "x".into();
            cx.config.reminders.push_chat = "5".into();
            cx.push = Some(PushStatus::Failed(PushError::BadToken));
            assert_eq!(note(cx), Some(("Bot Token 无效".into(), true)));
            cx.push = Some(PushStatus::Sent);
            assert_eq!(note(cx), Some(("已发送".into(), false)));
        });
    }

    #[test]
    fn places_are_added_and_removed() {
        let mut config = Config::default();
        config.search.on = true;
        let mut page = SettingsPage { view: View::OtherPlaces, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            let usual = cx.config.search.other();
            page.answered(Prompt::PlaceName, " Vendor ".into(), cx);
            page.answered(Prompt::PlaceName, "NODE_MODULES".into(), cx);
            page.picked(Pick::OtherPlace, r"E:\archive".into(), cx);
            assert!(matches!(page.answered(Prompt::PlaceName, r"a\b".into(), cx), Effect::Redraw));
            let others = cx.config.search.other();
            assert_eq!(others[..usual.len()], usual);
            assert_eq!(others[usual.len()..], ["Vendor", r"E:\archive"]);

            page.entries = page.list_entries(cx);
            let place = page.entries.iter().position(|entry| *entry == Entry::Place("node_modules".into()));
            assert!(matches!(page.click(Hit::Remove(place.unwrap()), cx), Effect::Save));
            assert!(!cx.config.search.other().contains(&"node_modules".to_string()));
            page.click(Hit::Action(Action::ResetPlaces), cx);
            assert_eq!(cx.config.search.other(), usual);

            page.view = View::Skipped;
            page.picked(Pick::Skipped, r"E:\secret".into(), cx);
            page.picked(Pick::Skipped, r"E:\secret".into(), cx);
            assert_eq!(cx.config.search.skipped, [PathBuf::from(r"E:\secret")]);
            page.entries = page.list_entries(cx);
            page.click(Hit::Remove(1), cx);
            assert!(cx.config.search.skipped.is_empty());

            page.view = View::Outside;
            page.picked(Pick::Outside, r"\\nas\share\photos".into(), cx);
            page.picked(Pick::Outside, r"\\nas\share".into(), cx);
            // the first one is in the second one
            assert_eq!(cx.config.search.outside.len(), 1);
            page.picked(Pick::Outside, r"\\nas\share\music".into(), cx);
            page.entries = page.list_entries(cx);
            assert_eq!(page.entries[0], Entry::Problem(Text::IsSearchedAlready));
            page.click(Hit::Remove(1), cx);
            assert!(cx.config.search.outside.is_empty() && page.problem.is_none());
            // an index that cannot be built again is worth a question
            page.picked(Pick::Outside, r"\\nas\share".into(), cx);
            let place = cx.config.search.outside[0].clone();
            let state = OutsideState { top: place.path.clone(), place, is_offline: true, bytes: Some(1) };
            cx.index = Box::leak(Box::new(IndexState { outside: vec![state], ..IndexState::default() }));
            page.entries = page.list_entries(cx);
            let asked = page.click(Hit::Remove(1), cx);
            assert!(matches!(asked, Effect::Run(Command::Ask { prompt: Prompt::ForgetPlace, .. })));
            assert_eq!(cx.config.search.outside.len(), 1);
            page.answered(Prompt::ForgetPlace, String::new(), cx);
            assert!(cx.config.search.outside.is_empty());
        });
    }

    #[test]
    fn searching_is_only_turned_off_after_a_question() {
        let mut config = Config::default();
        let mut page = SettingsPage { group: Group::Search, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            assert_eq!(page.rows(cx).len(), 1);
            assert!(matches!(page.click(Hit::Switch(Switch::Search), cx), Effect::Save));
            assert!(cx.config.search.on && page.rows(cx).len() == 10);
            let asked = page.click(Hit::Switch(Switch::Search), cx);
            assert!(matches!(asked, Effect::Run(Command::Ask { prompt: Prompt::StopSearching, .. })));
            assert!(cx.config.search.on);
            let answered = page.answered(Prompt::StopSearching, String::new(), cx);
            assert!(matches!(answered, Effect::Run(Command::StopSearching)));
        });
    }

    #[test]
    fn only_usable_keys_are_accepted() {
        let mut config = Config::default();
        config.search.on = true;
        let mut page = SettingsPage { group: Group::Search, ..SettingsPage::default() };
        with_context(&mut config, |cx| {
            let note = |page: &SettingsPage, cx: &Context| {
                page.rows(cx).into_iter().find_map(|row| match row {
                    Row::Button(Text::Hotkey, _, _, note) => note,
                    _ => None,
                })
            };
            assert_eq!(note(&page, cx), Some(("Ctrl+Alt+F".into(), false)));
            assert!(matches!(page.answered(Prompt::Hotkey, "Ctrl+C".into(), cx), Effect::Redraw));
            assert!(note(&page, cx).unwrap().1);
            assert!(matches!(page.answered(Prompt::Hotkey, "Ctrl+Shift+Space".into(), cx), Effect::Save));
            page.click(Hit::Group(Group::Search), cx);
            assert_eq!(note(&page, cx), Some(("Ctrl+Shift+Space".into(), false)));
            cx.hotkey_taken = true;
            assert!(note(&page, cx).unwrap().1);
        });
    }

    #[test]
    fn the_way_back_leads_to_where_the_user_came_from() {
        let mut config = Config::default();
        let mut page = SettingsPage::default();
        let back = Hit::Action(Action::Show(View::Main));
        with_context(&mut config, |cx| {
            page.show_reminders();
            assert!(matches!(page.click(back, cx), Effect::Run(Command::Go(Page::Overview))));
            page.enter();
            assert_eq!(page.view, View::Main);
            page.click(Hit::Group(Group::Data), cx);
            page.click(Hit::Action(Action::Show(View::Folders)), cx);
            // one that was opened here stays open
            page.enter();
            assert_eq!(page.view, View::Folders);
            assert!(matches!(page.click(back, cx), Effect::Redraw));
            assert_eq!((page.view, page.group), (View::Main, Group::Data));
        });
    }

    #[test]
    fn every_setting_is_in_one_of_the_groups() {
        let mut config = Config::default();
        config.search.on = true;
        let mut page = SettingsPage::default();
        with_context(&mut config, |cx| {
            let mut found: Vec<Text> = vec![];
            for (group, _) in GROUPS {
                assert!(matches!(page.click(Hit::Group(group), cx), Effect::Redraw));
                let rows = page.rows(cx);
                assert!(!rows.is_empty(), "{group:?}");
                found.extend(rows.iter().filter_map(|row| match row {
                    Row::Choice(name, ..) | Row::Switch(name, ..) => Some(*name),
                    Row::Field(name, ..) | Row::Button(name, ..) => Some(*name),
                    _ => None,
                }));
            }
            let expected = [
                Text::Theme,
                Text::Language,
                Text::Sidebar,
                Text::Autostart,
                Text::PopupAfterLogin,
                Text::Panel,
                Text::PanelDelay,
                Text::DefaultTerminal,
                Text::Profile,
                Text::OpenIn,
                Text::Embed,
                Text::HideBrowsers,
                Text::SearchFiles,
                Text::QuickWindow,
                Text::Hotkey,
                Text::InExplorer,
                Text::SearchHistory,
                Text::SavedSearches,
                Text::OutsidePlaces,
                Text::OtherPlaces,
                Text::SkippedFolders,
                Text::FileIndex,
                Text::OnWait,
                Text::OnDone,
                Text::ShowToast,
                Text::Sound,
                Text::EnablePush,
                Text::BotToken,
                Text::ChatId,
                Text::PushDelay,
                Text::AwayTime,
                Text::ProxyServer,
                Text::TestMessage,
                Text::Record,
                Text::SavedRecords,
                Text::FolderSources,
                Text::RestoreList,
            ];
            assert_eq!(found, expected);
        });
    }

    #[test]
    fn terminals_move_into_the_overview_only_after_a_warning() {
        let found = FoundTerminals::default();
        let mut config = Config::default();
        let theme = &crate::ui::theme::DARK;
        let mut cx = Context {
            config: &mut config,
            found: &found,
            sessions: &[],
            history: &[],
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart: false,
            push: None,
            theme,
            hotkey_taken: false,
            index: &Default::default(),
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Default::default(),
            lang: Lang::Zh,
        };
        let mut page = SettingsPage::default();
        let switch = Hit::Switch(Switch::Embed);
        let Effect::Run(Command::Ask { prompt, dialog }) = page.click(switch, &mut cx) else {
            panic!("not asked");
        };
        assert!(prompt == Prompt::Embed && dialog.cancel.is_some());
        assert!(!cx.config.embed_terminals);
        assert!(matches!(page.answered(prompt, String::new(), &mut cx), Effect::Save));
        assert!(cx.config.embed_terminals);
        // nothing to warn about on the way back
        assert!(matches!(page.click(switch, &mut cx), Effect::Save));
        assert!(!cx.config.embed_terminals);
    }
}
