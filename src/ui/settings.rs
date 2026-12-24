//! The settings page, the settings of the notifications, and two lists: where folders come from and which
//! programs are always offered.

use std::path::PathBuf;

use super::app::Page;
use super::dialog::Dialog;
use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ROW;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, draw_header, switch_embedding,
};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use crate::config::{LangChoice, Sound, ThemeChoice};
use crate::terminal::{OpenMode, Terminal};
use crate::text::{self, Text, t};
use crate::win::launch::{join_args, split_args};

const OPTION: f32 = 48.0;
const HEADING: f32 = 42.0;
const FIELD: f32 = 200.0;
const WIDEST: f32 = 680.0;

const THEMES: [(ThemeChoice, Text); 3] =
    [(ThemeChoice::System, Text::System), (ThemeChoice::Light, Text::Light), (ThemeChoice::Dark, Text::Dark)];
const LANGUAGES: [(LangChoice, Text); 3] =
    [(LangChoice::System, Text::System), (LangChoice::Zh, Text::Chinese), (LangChoice::En, Text::English)];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum View {
    #[default]
    Main,
    Reminders,
    Folders,
    Apps,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Switch {
    Autostart,
    Popup,
    Record,
    Embed,
    OnWait,
    OnDone,
    Toast,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Show(View),
    Pick(Pick),
    EditArguments,
    ClearRecords,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Menu(MenuId),
    Switch(Switch),
    Action(Action),
    /// Position in `entries`.
    Remove(usize),
    Thumb,
}

enum Row {
    Heading(Text),
    Choice(Text, String, MenuId),
    Switch(Text, bool, Switch),
    Field(Text, String, Action),
    Button(Text, Text, Action),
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
    /// Found automatically, cannot be removed.
    Found(PathBuf),
    History(PathBuf),
    Added(PathBuf),
    /// A `history::path_key`.
    Hidden(String),
    App(PathBuf),
    /// A `capture::Item::key`.
    NeverShown(String),
}

#[derive(Default)]
pub struct SettingsPage {
    view: View,
    /// The way back leads to the overview.
    from_overview: bool,
    scroll: Scroll,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    entries: Vec<Entry>,
}

impl SettingsPage {
    pub fn show_reminders(&mut self) {
        *self = Self { view: View::Reminders, from_overview: true, ..Self::default() };
    }

    /// The user has come here by the usual way.
    pub fn enter(&mut self) {
        if self.from_overview {
            *self = Self::default();
        }
    }

    fn rows(&self, cx: &Context) -> Vec<Row> {
        match self.view {
            View::Main => Self::main_rows(cx),
            View::Reminders => Self::reminder_rows(cx),
            View::Folders | View::Apps => vec![],
        }
    }

    fn reminder_rows(cx: &Context) -> Vec<Row> {
        let wanted = &cx.config.reminders;
        let sound = match &wanted.sound {
            Sound::System => t(cx.lang, Text::SystemDefault).to_string(),
            Sound::File(file) => file.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            Sound::Off => t(cx.lang, Text::TurnedOff).to_string(),
        };
        vec![
            Row::Heading(Text::ReminderEvents),
            Row::Switch(Text::OnWait, wanted.on_wait, Switch::OnWait),
            Row::Switch(Text::OnDone, wanted.on_done, Switch::OnDone),
            Row::Heading(Text::OnDesktop),
            Row::Switch(Text::ShowToast, wanted.toast, Switch::Toast),
            Row::Choice(Text::Sound, sound, MenuId::Sound),
        ]
    }

    fn main_rows(cx: &Context) -> Vec<Row> {
        let config = &*cx.config;
        let name = |choice: Text| t(cx.lang, choice).to_string();
        let mut rows = vec![
            Row::Heading(Text::Terminal),
            Row::Choice(Text::DefaultTerminal, text::terminal(&config.terminal), MenuId::DefaultTerminal),
        ];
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
        let theme = THEMES.iter().find(|(choice, _)| *choice == config.theme).map_or(Text::System, |c| c.1);
        let language =
            LANGUAGES.iter().find(|(choice, _)| *choice == config.language).map_or(Text::System, |c| c.1);
        rows.extend([
            Row::Switch(Text::Embed, config.embed_terminals, Switch::Embed),
            Row::Heading(Text::Startup),
            Row::Switch(Text::Autostart, cx.autostart, Switch::Autostart),
            Row::Switch(Text::PopupAfterLogin, config.popup_after_login, Switch::Popup),
            Row::Heading(Text::General),
            Row::Choice(Text::Theme, name(theme), MenuId::Theme),
            Row::Choice(Text::Language, name(language), MenuId::Language),
            Row::Button(Text::ReminderSettings, Text::Manage, Action::Show(View::Reminders)),
            Row::Heading(Text::Data),
            Row::Switch(Text::Record, config.record, Switch::Record),
            Row::Button(Text::SavedRecords, Text::Clear, Action::ClearRecords),
            Row::Button(Text::FolderSources, Text::Manage, Action::Show(View::Folders)),
            Row::Button(Text::RestoreList, Text::Manage, Action::Show(View::Apps)),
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
            View::Main | View::Reminders => vec![],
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
        }
    }

    fn content_height(&self, cx: &Context) -> f32 {
        let height = match self.view {
            View::Main | View::Reminders => self.rows(cx).iter().map(Row::height).sum(),
            View::Folders | View::Apps => self.entries.len() as f32 * ROW,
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
                Row::Button(name, button, action) => {
                    label(name);
                    let button = t(cx.lang, button);
                    let area = widgets::control(line, line.right(), widgets::plain_button_width(c, button));
                    let hover = self.hits.add(area.clip(f.body), Hit::Action(action));
                    widgets::plain_button(c, cx.theme, area, button, hover);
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
            let (label, button) = match entry {
                Entry::Heading(name) => {
                    let area = Rect::new(line.x, line.y + 12.0, line.w, 24.0);
                    c.text(TextStyle::Caption, t(cx.lang, *name), area, Align::Left, cx.theme.muted);
                    continue;
                }
                Entry::Found(path) => (path.to_string_lossy(), None),
                Entry::History(path) | Entry::Added(path) | Entry::App(path) => {
                    (path.to_string_lossy(), Some(Text::Remove))
                }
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
            let area = Rect::new(line.x, line.y, right - line.x, line.h);
            c.text(TextStyle::Body, &label, area, Align::Left, cx.theme.text);
        }
    }

    /// Title with a way back on the left and what can be added on the right.
    fn draw_list_header(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let (title, adds): (Text, &[(Text, Pick)]) = match self.view {
            View::Folders => {
                (Text::FolderSources, &[(Text::AddFolder, Pick::Folder), (Text::AddHistory, Pick::History)])
            }
            View::Reminders => (Text::ReminderSettings, &[]),
            _ => (Text::RestoreList, &[(Text::AddProgram, Pick::App)]),
        };
        let back = widgets::control(f.header, f.header.x + 16.0 + 32.0, 32.0);
        if self.hits.add(back, Hit::Action(Action::Show(View::Main))) {
            c.fill(back, 6.0, cx.theme.hover);
        }
        c.icon(TextStyle::Icon16, "\u{e72b}", back, cx.theme.text);
        let area = Rect::new(back.right() + 8.0, f.header.y, 400.0, f.header.h);
        c.text(TextStyle::Title, t(cx.lang, title), area, Align::Left, cx.theme.text);
        c.line(f.header.x, f.header.bottom() - 1.0, f.header.w, cx.theme.line);
        let mut right = f.header.right() - MARGIN;
        for (label, pick) in adds {
            let label = t(cx.lang, *label);
            let area = widgets::control(f.header, right, widgets::plain_button_width(c, label));
            let hover = self.hits.add(area, Hit::Action(Action::Pick(*pick)));
            widgets::plain_button(c, cx.theme, area, label, hover);
            right = area.x - 8.0;
        }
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
            Hit::Switch(switch @ (Switch::OnWait | Switch::OnDone | Switch::Toast)) => {
                let wanted = &mut cx.config.reminders;
                let on = match switch {
                    Switch::OnWait => &mut wanted.on_wait,
                    Switch::OnDone => &mut wanted.on_done,
                    _ => &mut wanted.toast,
                };
                *on = !*on;
                Effect::Save
            }
            Hit::Action(Action::Show(View::Main)) if self.from_overview => {
                Effect::Run(Command::Go(Page::Overview))
            }
            Hit::Action(Action::Show(view)) => {
                *self = Self { view, ..Self::default() };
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
                };
                Effect::Run(Command::Ask { prompt: Prompt::TerminalArguments, dialog })
            }
            Hit::Action(Action::ClearRecords) => {
                let dialog = Dialog {
                    title: t(cx.lang, Text::AskClear).into(),
                    text: vec![t(cx.lang, Text::AskClearWhy).into()],
                    input: None,
                    ok: t(cx.lang, Text::Clear).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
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
                    Entry::Heading(_) | Entry::Found(_) => {}
                }
                // the rest moves up: a second click must not remove the next one
                self.hits.clear();
                Effect::Save
            }
            Hit::Menu(_) | Hit::Thumb => Effect::None,
        }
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
            View::Main => draw_header(c, f, cx, Text::Settings),
            _ => self.draw_list_header(c, f, cx),
        }
        c.clip(f.body, || match self.view {
            View::Main | View::Reminders => self.draw_options(c, f, cx),
            View::Folders | View::Apps => self.draw_entries(c, f, cx),
        });
        widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let (content, view) = (self.content_height(cx), f.body.h);
        match event {
            Mouse::Move(x, y) => {
                let dragged = self.scroll.drag(y - f.body.y, content, view);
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
                hit => {
                    self.pressed = hit;
                    Effect::None
                }
            },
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
                Effect::Save
            }
            Prompt::ClearRecords => Effect::Run(Command::ClearRecords),
            Prompt::Embed => {
                cx.config.embed_terminals = true;
                Effect::Save
            }
            Prompt::ProgramArguments => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::terminal::FoundTerminals;
    use crate::text::Lang;

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let (found, theme) = (FoundTerminals::default(), &crate::ui::theme::DARK);
        let (sessions, history, autostart) = (&[][..], &[][..], false);
        f(&mut Context { config, found: &found, sessions, history, autostart, theme, lang: Lang::Zh })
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
            page.click(Hit::Action(Action::Show(View::Reminders)), cx);
            // one that was opened here stays open
            page.enter();
            assert_eq!(page.view, View::Reminders);
            assert!(matches!(page.click(back, cx), Effect::Redraw));
            assert_eq!(page.view, View::Main);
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
            autostart: false,
            theme,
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
