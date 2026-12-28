//! What isolated environments may use. Belongs to the page with the recent folders.

use std::path::{Path, PathBuf};

use super::app::Page;
use super::dialog::Dialog;
use super::draw::{Align, Canvas, TextStyle};
use super::isolator::{Order, Setting};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ROW;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, back_button, draw_notice,
    draw_sub_header, new_environment,
};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use crate::isolation::{DirList, Environment, Variable};
use crate::text::{self, Lang, Text, t};
use crate::win::{free_drives, locale, secret};

const OPTION: f32 = 48.0;
const FIELD: f32 = 200.0;
const WIDEST: f32 = 680.0;
/// Of the name in front of the path of a project.
const NAME: f32 = 160.0;
/// The widest the choice between the environments gets.
const CHOICE: f32 = 220.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Back,
    Stop,
    New,
    Remove,
    Rename,
    ShowWindows,
    Menu(MenuId),
    Add(DirList),
    TakeAway(DirList, usize),
    AddVariable,
    TakeVariable(usize),
    Withdraw(usize),
    Thumb,
}

enum Row {
    Field(Text, String, Hit),
    Choice(Text, String, MenuId),
    Switch(Text, bool, Hit),
    /// With what adds to it.
    Heading(Text, Option<(Text, Hit)>),
    /// A name, a path or something like that, and how to get rid of it.
    Item(Option<String>, String, Text, Hit),
    Nothing,
}

impl Row {
    fn height(&self) -> f32 {
        if matches!(self, Self::Item(..) | Self::Nothing) { ROW } else { OPTION }
    }
}

#[derive(Default)]
pub struct IsolationPage {
    /// The account of the environment on display. The first one if there is none like that.
    pub account: String,
    /// Why the last change was not made.
    pub message: Option<String>,
    scroll: Scroll,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
}

fn name_of(dir: &Path) -> String {
    dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned()
}

/// Whether a project is shown as a drive, and as which one.
fn drives(chosen: Option<char>) -> Vec<Option<char>> {
    let mut drives = vec![None];
    drives.extend(free_drives().into_iter().map(Some));
    if !drives.contains(&chosen) {
        drives.push(chosen);
    }
    drives
}

fn drive_name(lang: Lang, drive: Option<char>) -> String {
    drive.map_or_else(|| t(lang, Text::RealPath).into(), |letter| text::drive(lang, letter))
}

/// The last line of the menu stands for all others.
const LOCALES: [&str; 10] =
    ["zh-CN", "zh-TW", "en-US", "en-GB", "ja-JP", "ko-KR", "de-DE", "fr-FR", "es-ES", "ru-RU"];
const ZONES: [&str; 10] = [
    "UTC",
    "Asia/Shanghai",
    "Asia/Tokyo",
    "Asia/Singapore",
    "Europe/London",
    "Europe/Berlin",
    "Europe/Moscow",
    "America/New_York",
    "America/Chicago",
    "America/Los_Angeles",
];

/// "Like the system", what is known, and something else.
fn choices(lang: Lang, known: &[&str], chosen: Option<&str>, name: fn(&str) -> String) -> Vec<MenuItem> {
    let is_other = chosen.is_some_and(|chosen| !known.contains(&chosen));
    let system = MenuItem::new(t(lang, Text::LikeSystem), chosen.is_none());
    let known = known.iter().map(|other| MenuItem::new(name(other), chosen == Some(other)));
    let other = MenuItem::new(t(lang, Text::CustomChoice), is_other);
    std::iter::once(system).chain(known).chain([other]).collect()
}

/// `Region/City`, as programs from other systems know them.
fn is_time_zone(zone: &str) -> bool {
    let is_part = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || "_+-".contains(c))
    };
    zone.split('/').all(is_part)
}

/// `NAME=value`. The folders in `PATH` are those of the tools.
fn variable(text: &str) -> Option<(&str, &str)> {
    let (name, value) = text.split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    let is_name = !name.is_empty() && !name.eq_ignore_ascii_case("PATH") && !name.contains('\0');
    (is_name && !value.is_empty() && !value.contains('\0')).then_some((name, value))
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

impl IsolationPage {
    fn environment<'a>(&self, cx: &'a Context) -> Option<&'a Environment> {
        cx.isolation.find(&self.account).or(cx.isolation.environments.first())
    }

    fn rows(&self, cx: &Context) -> Vec<Row> {
        let Some(environment) = self.environment(cx) else { return vec![] };
        let or_system = |name: Option<String>| name.unwrap_or_else(|| t(cx.lang, Text::LikeSystem).into());
        let mut rows = vec![
            Row::Field(Text::Name, environment.name.clone(), Hit::Rename),
            Row::Choice(Text::ShownAs, drive_name(cx.lang, environment.drive), MenuId::Drive),
            Row::Choice(
                Text::Region,
                or_system(environment.locale.as_deref().map(locale::display_name)),
                MenuId::Locale,
            ),
            Row::Choice(Text::TimeZone, or_system(environment.time_zone.clone()), MenuId::TimeZone),
            Row::Switch(Text::ShowWindows, environment.shows_windows, Hit::ShowWindows),
        ];
        for (name, list) in [
            (Text::ToolDirs, DirList::Tools),
            (Text::WritableDirs, DirList::Writable),
            (Text::UnreadableDirs, DirList::Hidden),
        ] {
            rows.push(Row::Heading(name, Some((Text::AddFolder, Hit::Add(list)))));
            let dirs = environment.dirs(list).iter().enumerate();
            rows.extend(dirs.map(|(i, dir)| {
                Row::Item(None, dir.display().to_string(), Text::Remove, Hit::TakeAway(list, i))
            }));
            if environment.dirs(list).is_empty() {
                rows.push(Row::Nothing);
            }
        }
        rows.push(Row::Heading(Text::Variables, Some((Text::Add, Hit::AddVariable))));
        let variables = environment.variables.iter().enumerate();
        rows.extend(variables.map(|(i, variable)| {
            // what is saved already is not shown again
            let is_set = t(cx.lang, Text::IsSet).to_string();
            Row::Item(Some(variable.name.clone()), is_set, Text::Remove, Hit::TakeVariable(i))
        }));
        if environment.variables.is_empty() {
            rows.push(Row::Nothing);
        }
        rows.push(Row::Heading(Text::OpenProjects, None));
        let projects = environment.projects.iter().enumerate();
        rows.extend(projects.map(|(i, project)| {
            let path = project.path.display().to_string();
            Row::Item(Some(name_of(&project.path)), path, Text::Withdraw, Hit::Withdraw(i))
        }));
        if environment.projects.is_empty() {
            rows.push(Row::Nothing);
        }
        rows
    }

    fn content_height(&self, cx: &Context) -> f32 {
        self.rows(cx).iter().map(Row::height).sum::<f32>() + 12.0
    }

    fn draw_header(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let hover = self.hits.add(back_button(f), Hit::Back);
        draw_sub_header(c, f, cx, Text::IsolatedEnvironment, hover);
        let Some(environment) = self.environment(cx) else { return };
        let label = t(cx.lang, Text::RemoveEnvironment);
        let remove =
            widgets::control(f.header, f.header.right() - MARGIN, widgets::plain_button_width(c, label));
        let hover = self.hits.add(remove, Hit::Remove);
        widgets::plain_button(c, cx.theme, remove, label, hover);
        let width = widgets::drop_down_width(c.fonts(), &environment.name).min(CHOICE);
        let choice = widgets::control(f.header, remove.x - 8.0, width);
        let hover = self.hits.add(choice, Hit::Menu(MenuId::Environment));
        widgets::drop_down(c, cx.theme, choice, &environment.name, hover);
    }

    fn draw_rows(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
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
                Row::Field(name, value, hit) => {
                    label(name);
                    let hover = self.hits.add(field.clip(f.body), hit);
                    widgets::field(c, cx.theme, field, &value, hover);
                }
                Row::Choice(name, value, menu) => {
                    label(name);
                    let hover = self.hits.add(field.clip(f.body), Hit::Menu(menu));
                    widgets::drop_down(c, cx.theme, field, &value, hover);
                }
                Row::Switch(name, on, hit) => {
                    label(name);
                    self.hits.add(widgets::control(line, line.right(), 56.0).clip(f.body), hit);
                    widgets::toggle(c, cx.theme, line, on);
                }
                Row::Heading(name, button) => {
                    let area = Rect::new(line.x, line.y + 8.0, line.w, line.h - 8.0);
                    c.text(TextStyle::BodyStrong, t(cx.lang, name), area, Align::Left, cx.theme.text);
                    if let Some((label, hit)) = button {
                        self.draw_button(c, f, cx, area, label, hit);
                    }
                }
                Row::Item(name, path, button, hit) => {
                    let right = self.draw_button(c, f, cx, line, button, hit) - 16.0;
                    let mut area = Rect::new(line.x, line.y, right - line.x, line.h);
                    if let Some(name) = name {
                        let place = Rect::new(line.x, line.y, NAME - 16.0, line.h);
                        c.text(TextStyle::Body, &name, place, Align::Left, cx.theme.text);
                        area = Rect::new(line.x + NAME, line.y, right - line.x - NAME, line.h);
                    }
                    c.text(TextStyle::Detail, &path, area, Align::Left, cx.theme.muted);
                }
                Row::Nothing => {
                    c.text(TextStyle::Detail, t(cx.lang, Text::Empty), line, Align::Left, cx.theme.muted);
                }
            }
        }
    }

    /// At the end of the line. Returns where it begins.
    fn draw_button(&mut self, c: &Canvas, f: &Frame, cx: &Context, line: Rect, label: Text, hit: Hit) -> f32 {
        let label = t(cx.lang, label);
        let area = widgets::control(line, line.right(), widgets::plain_button_width(c, label));
        let hover = self.hits.add(area.clip(f.body), hit);
        widgets::plain_button(c, cx.theme, area, label, hover);
        area.x
    }

    fn draw_empty(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let line = f.body.center(f.body.w, 20.0);
        c.text(TextStyle::Body, t(cx.lang, Text::NoEnvironments), line, Align::Center, cx.theme.muted);
        let label = t(cx.lang, Text::NewEnvironment);
        let width = widgets::plain_button_width(c, label);
        let button = Rect { y: line.bottom() + 16.0, ..f.body.center(width, 32.0) };
        let hover = self.hits.add(button, Hit::New);
        widgets::plain_button(c, cx.theme, button, label, hover);
    }

    fn open_menu(&self, id: MenuId, cx: &Context) -> Effect {
        let (Some(environment), Some(anchor)) = (self.environment(cx), self.hits.area(Hit::Menu(id))) else {
            return Effect::None;
        };
        let items = match id {
            MenuId::Environment => {
                let item =
                    |other: &Environment| MenuItem::new(&other.name, other.account == environment.account);
                let new = MenuItem::new(t(cx.lang, Text::NewEnvironment), false);
                cx.isolation.environments.iter().map(item).chain([new]).collect()
            }
            MenuId::Locale => choices(cx.lang, &LOCALES, environment.locale.as_deref(), locale::display_name),
            MenuId::TimeZone => choices(cx.lang, &ZONES, environment.time_zone.as_deref(), str::to_string),
            _ => {
                let item = |drive| MenuItem::new(drive_name(cx.lang, drive), drive == environment.drive);
                drives(environment.drive).into_iter().map(item).collect()
            }
        };
        Effect::Run(Command::Menu { id, anchor, items })
    }

    fn click(&mut self, hit: Hit, cx: &Context) -> Effect {
        let order = |order| Effect::Run(Command::Isolate(order));
        let button = |text| Some(t(cx.lang, text).to_string());
        match hit {
            Hit::Back => return Effect::Run(Command::Go(Page::Recent)),
            Hit::Stop => return Effect::Run(Command::StopIsolating),
            Hit::New => return new_environment(cx),
            _ => {}
        }
        let Some(environment) = self.environment(cx) else { return Effect::None };
        let account = environment.account.clone();
        self.message = None;
        match hit {
            Hit::Rename => {
                let dialog = Dialog {
                    title: t(cx.lang, Text::Name).into(),
                    input: Some(environment.name.clone()),
                    ok: t(cx.lang, Text::Ok).into(),
                    cancel: button(Text::Cancel),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::EnvironmentName, dialog })
            }
            Hit::Remove => {
                let why = [Text::AskRemoveEnvironmentWhat, Text::AskRemoveEnvironmentThen];
                let dialog = Dialog {
                    title: text::ask_remove_environment(cx.lang, &environment.name),
                    text: why.map(|line| t(cx.lang, line).to_string()).into(),
                    ok: t(cx.lang, Text::Delete).into(),
                    cancel: button(Text::Cancel),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::EnvironmentRemove, dialog })
            }
            Hit::ShowWindows if environment.shows_windows => {
                order(Order::Set(account, Setting::ShowsWindows(false)))
            }
            Hit::ShowWindows => {
                let why = [Text::AskShowWindowsWhat, Text::AskShowWindowsRisk, Text::AskShowWindowsWhen];
                let dialog = Dialog {
                    title: t(cx.lang, Text::ShowWindows).into(),
                    text: why.map(|line| t(cx.lang, line).to_string()).into(),
                    ok: t(cx.lang, Text::Allow).into(),
                    cancel: button(Text::Cancel),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::ShowWindows, dialog })
            }
            Hit::Add(list) => Effect::Run(Command::Pick(Pick::Isolated(list))),
            Hit::TakeAway(list, i) => {
                let dir = environment.dirs(list).get(i).cloned();
                dir.map_or(Effect::None, |dir| order(Order::TakeAway(account, list, dir)))
            }
            Hit::AddVariable => {
                ask_for(cx, Prompt::Variable, Text::Variables, Text::AskVariable, String::new())
            }
            Hit::TakeVariable(i) => {
                let name = environment.variables.get(i).map(|variable| variable.name.clone());
                name.map_or(Effect::None, |name| order(Order::Set(account, Setting::NoVariable(name))))
            }
            Hit::Withdraw(i) => {
                let project = environment.projects.get(i).map(|project| project.path.clone());
                project.map_or(Effect::None, |dir| order(Order::Withdraw(account, dir)))
            }
            _ => Effect::None,
        }
    }
}

impl PageView for IsolationPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        let content = self.content_height(cx);
        self.scroll.by(0.0, content, f.body.h);
        self.draw_header(c, f, cx);
        if cx.isolation.environments.is_empty() {
            self.draw_empty(c, f, cx);
        } else {
            c.clip(f.body, || self.draw_rows(c, f, cx));
            widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
        }
        draw_notice(c, f, cx, self.message.as_deref(), &mut self.hits, Hit::Stop);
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
                    // the next line has moved up under the mouse by the second click
                    self.pressed = hit.filter(|_| matches!(event, Mouse::Down(..)));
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
        self.message = None;
        match (menu, cx.isolation.environments.get(index)) {
            (MenuId::Environment, Some(environment)) => {
                self.account = environment.account.clone();
                self.scroll.offset = 0.0;
                Effect::Redraw
            }
            (MenuId::Environment, None) => new_environment(cx),
            _ => {
                let Some(environment) = self.environment(cx) else { return Effect::None };
                // the first line is the system's
                let known = |known: &[&str]| match index.checked_sub(1) {
                    None => Some(None),
                    Some(i) => known.get(i).map(|name| Some(name.to_string())),
                };
                let setting = match menu {
                    MenuId::Locale => known(&LOCALES).map(Setting::Locale),
                    MenuId::TimeZone => known(&ZONES).map(Setting::TimeZone),
                    _ => Some(Setting::Drive(drives(environment.drive).get(index).copied().flatten())),
                };
                match (setting, menu) {
                    (Some(setting), _) => {
                        Effect::Run(Command::Isolate(Order::Set(environment.account.clone(), setting)))
                    }
                    (None, MenuId::Locale) => {
                        let now = environment.locale.clone().unwrap_or_default();
                        ask_for(cx, Prompt::Locale, Text::Region, Text::AskLocale, now)
                    }
                    (None, _) => {
                        let now = environment.time_zone.clone().unwrap_or_default();
                        ask_for(cx, Prompt::TimeZone, Text::TimeZone, Text::AskTimeZone, now)
                    }
                }
            }
        }
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, cx: &mut Context) -> Effect {
        let (Pick::Isolated(list), Some(environment)) = (pick, self.environment(cx)) else {
            return Effect::None;
        };
        Effect::Run(Command::Isolate(Order::Add(environment.account.clone(), list, path)))
    }

    fn answered(&mut self, prompt: Prompt, answer: String, cx: &mut Context) -> Effect {
        let order = |order| Effect::Run(Command::Isolate(order));
        let name = answer.trim();
        if prompt == Prompt::NewEnvironment && !name.is_empty() {
            return order(Order::Create(name.into(), vec![]));
        }
        let Some(environment) = self.environment(cx) else { return Effect::None };
        let account = environment.account.clone();
        match prompt {
            Prompt::EnvironmentRemove => order(Order::Remove(account)),
            Prompt::ShowWindows => order(Order::Set(account, Setting::ShowsWindows(true))),
            Prompt::EnvironmentName if !name.is_empty() => {
                order(Order::Set(account, Setting::Name(name.into())))
            }
            Prompt::Locale | Prompt::TimeZone | Prompt::Variable => {
                let setting = match prompt {
                    Prompt::Locale => locale::is_known(name).then(|| Setting::Locale(Some(name.into()))),
                    Prompt::TimeZone => is_time_zone(name).then(|| Setting::TimeZone(Some(name.into()))),
                    _ => variable(&answer).and_then(|(name, value)| {
                        let value = secret::protect(value)?;
                        Some(Setting::Variable(Variable { name: name.into(), value }))
                    }),
                };
                let Some(setting) = setting else {
                    let why = match prompt {
                        Prompt::Locale => Text::BadLocale,
                        Prompt::TimeZone => Text::BadTimeZone,
                        _ => Text::BadVariable,
                    };
                    self.message = Some(t(cx.lang, why).into());
                    return Effect::Redraw;
                };
                order(Order::Set(account, setting))
            }
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::isolation::{Isolation, Project};
    use crate::terminal::FoundTerminals;
    use crate::ui::theme;

    fn isolation() -> Isolation {
        let environment = |account: &str, dir: &str| Environment {
            name: account.to_uppercase(),
            account: account.into(),
            drive: Some('W'),
            tools: vec![r"C:\Users\me\bin".into()],
            projects: vec![Project { path: dir.into(), sid: String::new() }],
            ..Environment::default()
        };
        Isolation { environments: vec![environment("a", r"E:\one"), environment("b", r"E:\two")] }
    }

    fn with_page<R>(isolation: &Isolation, f: impl FnOnce(&mut IsolationPage, &mut Context) -> R) -> R {
        let (mut config, found) = (Config::default(), FoundTerminals::default());
        let mut cx = Context {
            config: &mut config,
            found: &found,
            sessions: &[],
            history: &[],
            isolation,
            isolating: None,
            autostart: false,
            push: None,
            hotkey_taken: false,
            theme: theme::pick(crate::config::ThemeChoice::Dark, true),
            index: &Default::default(),
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Default::default(),
            lang: Lang::En,
        };
        f(&mut IsolationPage::default(), &mut cx)
    }

    fn ordered(effect: Effect) -> Option<Order> {
        match effect {
            Effect::Run(Command::Isolate(order)) => Some(order),
            _ => None,
        }
    }

    #[test]
    fn windows_are_only_allowed_after_a_question() {
        let set = |shows| Some(Order::Set("a".into(), Setting::ShowsWindows(shows)));
        let mut isolation = isolation();
        with_page(&isolation, |page, cx| {
            let effect = page.click(Hit::ShowWindows, cx);
            assert!(matches!(effect, Effect::Run(Command::Ask { prompt: Prompt::ShowWindows, .. })));
            assert_eq!(ordered(page.answered(Prompt::ShowWindows, String::new(), cx)), set(true));
        });
        isolation.environments[0].shows_windows = true;
        with_page(&isolation, |page, cx| assert_eq!(ordered(page.click(Hit::ShowWindows, cx)), set(false)));
    }

    #[test]
    fn every_change_is_made_to_the_environment_on_display() {
        with_page(&isolation(), |page, cx| {
            let withdraw = |page: &mut IsolationPage, cx: &Context| ordered(page.click(Hit::Withdraw(0), cx));
            assert_eq!(withdraw(page, cx), Some(Order::Withdraw("a".into(), r"E:\one".into())));
            page.chosen(MenuId::Environment, 1, cx);
            assert_eq!(withdraw(page, cx), Some(Order::Withdraw("b".into(), r"E:\two".into())));
            let removed = ordered(page.click(Hit::TakeAway(DirList::Tools, 0), cx));
            let tools = r"C:\Users\me\bin".into();
            assert_eq!(removed, Some(Order::TakeAway("b".into(), DirList::Tools, tools)));
            let set = |setting| Some(Order::Set("b".into(), setting));
            assert_eq!(ordered(page.chosen(MenuId::Drive, 0, cx)), set(Setting::Drive(None)));
            let answer = ordered(page.answered(Prompt::EnvironmentName, " C ".into(), cx));
            assert_eq!(answer, set(Setting::Name("C".into())));
            assert_eq!(ordered(page.answered(Prompt::EnvironmentName, " ".into(), cx)), None);
            let answer = ordered(page.answered(Prompt::EnvironmentRemove, String::new(), cx));
            assert_eq!(answer, Some(Order::Remove("b".into())));
        });
    }

    #[test]
    fn regions_and_time_zones_are_chosen_or_typed_in() {
        with_page(&isolation(), |page, cx| {
            let set = |setting| Some(Order::Set("a".into(), setting));
            assert_eq!(ordered(page.chosen(MenuId::Locale, 0, cx)), set(Setting::Locale(None)));
            let english = Setting::Locale(Some("en-US".into()));
            assert_eq!(ordered(page.chosen(MenuId::Locale, 3, cx)), set(english));
            let last = LOCALES.len() + 1;
            assert!(matches!(page.chosen(MenuId::Locale, last, cx), Effect::Run(Command::Ask { .. })));
            let utc = Setting::TimeZone(Some("UTC".into()));
            assert_eq!(ordered(page.chosen(MenuId::TimeZone, 1, cx)), set(utc));

            let brazil = Setting::Locale(Some("pt-BR".into()));
            assert_eq!(ordered(page.answered(Prompt::Locale, " pt-BR ".into(), cx)), set(brazil));
            for (prompt, wrong) in [
                (Prompt::Locale, "brazil"),
                (Prompt::TimeZone, "Asia/"),
                (Prompt::TimeZone, "GMT 8"),
                (Prompt::Variable, "TOKEN"),
                (Prompt::Variable, "=1"),
                (Prompt::Variable, "Path=C:"),
                (Prompt::Variable, "TOKEN= "),
            ] {
                page.message = None;
                assert!(ordered(page.answered(prompt, wrong.into(), cx)).is_none(), "{wrong}");
                assert!(page.message.is_some(), "{wrong}");
            }
        });
        for zone in ["UTC", "Asia/Ho_Chi_Minh", "America/Argentina/Buenos_Aires", "Etc/GMT+8", "EST5EDT"] {
            assert!(is_time_zone(zone), "{zone}");
        }
    }

    #[test]
    fn a_variable_is_encrypted_before_it_goes_anywhere() {
        with_page(&isolation(), |page, cx| {
            let answer = ordered(page.answered(Prompt::Variable, " TOKEN = a=b ".into(), cx));
            let Some(Order::Set(_, Setting::Variable(variable))) = answer else { panic!("nothing set") };
            assert_eq!(variable.name, "TOKEN");
            assert_eq!(secret::reveal(&variable.value).as_deref(), Some("a=b"));
        });
    }

    #[test]
    fn an_environment_that_is_gone_gives_way_to_the_first() {
        with_page(&isolation(), |page, cx| {
            page.account = "gone".into();
            assert_eq!(page.environment(cx).unwrap().account, "a");
            // a line that is no longer there
            assert_eq!(ordered(page.click(Hit::Withdraw(7), cx)), None);
        });
        with_page(&Isolation::default(), |page, cx| {
            assert!(page.rows(cx).is_empty());
            let answer = ordered(page.answered(Prompt::NewEnvironment, "Work".into(), cx));
            assert_eq!(answer, Some(Order::Create("Work".into(), vec![])));
        });
    }

    #[test]
    fn the_chosen_drive_can_always_be_chosen_again() {
        assert_eq!(drives(None)[0], None);
        // the system is there, so its letter is not among the free ones
        assert!(!drives(None).contains(&Some('C')) && drives(Some('C')).contains(&Some('C')));
    }
}
