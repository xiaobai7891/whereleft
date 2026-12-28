//! The page that finds files.

use std::path::{Path, PathBuf};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::{CONTROL, Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, draw_header, draw_notice,
};
use super::popup::MenuItem;
use super::results::{MOST, PART, Results};
use super::widgets::{self, Hits};
use crate::finder::{Asker, IndexState, Order};
use crate::launcher::has_extension;
use crate::listing::{LocalTime, format_when};
use crate::query::find::{Column, Query, Scope};
use crate::query::hits::Row;
use crate::query::rank::Kind;
use crate::text::{self, Lang, Text, t};
use crate::win::time;

/// The row of kinds above the column titles.
const KIND_BAR: f32 = 44.0;
const CHIP: f32 = 28.0;
const HEAD: f32 = 36.0;
const ROW: f32 = 36.0;
const ICON: f32 = 16.0;
pub const FOOTER: f32 = 44.0;
/// More are only opened at once after a question.
const MANY: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Search,
    Scope,
    Kind(Kind),
    Head(Column),
    /// Its place in the list.
    Row(usize),
    Thumb,
    /// What the button in the middle or in the footer does.
    Remedy(Remedy),
    StopIsolating,
}

/// What can be done about the index.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Remedy {
    Begin,
    Build,
    Cancel,
}

/// Where to search.
#[derive(Clone, Debug, Default, PartialEq)]
enum Place {
    #[default]
    Everywhere,
    Drive(char),
    /// The recent folders.
    Projects,
    Folder(PathBuf),
}

pub struct FindPage {
    query: String,
    kind: Kind,
    place: Place,
    /// The column and whether the largest comes first.
    sort: Option<(Column, bool)>,
    pub results: Results,
    /// Keys go to the search box rather than to the list.
    pub typing: bool,
    /// Why something has failed.
    pub message: Option<String>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
}

impl Default for FindPage {
    fn default() -> Self {
        Self {
            query: String::new(),
            kind: Kind::All,
            place: Place::Everywhere,
            sort: None,
            results: Results::new(ROW),
            typing: false,
            message: None,
            hits: Hits::default(),
            pressed: None,
        }
    }
}

impl FindPage {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String, projects: &[PathBuf]) -> Effect {
        if self.query == query {
            return Effect::None;
        }
        self.query = query;
        self.message = None;
        self.search(projects)
    }

    fn search(&mut self, projects: &[PathBuf]) -> Effect {
        // a click must not reach a row that takes the place of another one
        self.hits.clear();
        Effect::Run(Command::Find(self.question(projects, true)))
    }

    /// What the user wants to know now. `is_other`: it is not what was asked before.
    pub fn question(&mut self, projects: &[PathBuf], is_other: bool) -> Order {
        let (round, count) = self.results.ask(is_other);
        let scope = match &self.place {
            Place::Everywhere => Scope::Everywhere,
            Place::Drive(letter) => Scope::Drive(*letter),
            Place::Projects => Scope::Folders(projects.into()),
            Place::Folder(dir) => Scope::Folders(vec![dir.clone()]),
        };
        let query = Query { text: self.query.clone(), kind: self.kind, scope, sort: self.sort };
        Order::Ask(Asker::Page, round, query, count)
    }

    /// Then the list has what was opened before.
    fn asks_nothing(&self) -> bool {
        self.query.trim().is_empty() && self.kind == Kind::All && self.place == Place::Everywhere
    }

    /// If the user has come near the end of the list.
    pub fn wants_more(&mut self, f: &Frame) -> Option<Order> {
        let count = self.results.wants_more(rows_area(f.body).h)?;
        Some(Order::More(Asker::Page, count))
    }

    fn open(&mut self, key: ListKey, cx: &Context) -> Effect {
        let paths = self.results.selected();
        self.message = None;
        match paths.as_slice() {
            [] => Effect::Redraw,
            [first, ..] if key == ListKey::CtrlEnter => Effect::Run(Command::Reveal(first.clone())),
            _ if paths.len() > MANY => {
                let dialog = text::ask_open_many(cx.lang, paths.len());
                Effect::Run(Command::Ask { prompt: Prompt::OpenMany, dialog })
            }
            _ => Effect::Run(Command::OpenFiles(paths)),
        }
    }

    fn press(&mut self, hit: Hit, y: f32, double: bool, f: &Frame, cx: &mut Context) -> Effect {
        match hit {
            Hit::Search => Effect::Run(Command::FocusSearch),
            Hit::Scope => {
                let items = self.places(cx).into_iter().map(|place| {
                    let is_chosen = place == self.place;
                    MenuItem::new(place_name(cx.lang, &place), is_chosen)
                });
                let choose = MenuItem::new(t(cx.lang, Text::ChooseFolder), false);
                let items = items.chain([choose]).collect();
                let anchor = self.hits.area(hit).unwrap_or_default();
                Effect::Run(Command::Menu { id: MenuId::Place, anchor, items })
            }
            Hit::Head(column) => {
                // the times and sizes that matter are the largest
                let first = matches!(column, Column::Size | Column::Time);
                self.sort = match self.sort {
                    Some((other, descending)) if other == column => {
                        (descending == first).then_some((column, !first))
                    }
                    _ => Some((column, first)),
                };
                self.search(cx.projects)
            }
            Hit::Row(place) if double => {
                self.results.select(place);
                self.open(ListKey::Enter, cx)
            }
            Hit::Row(place) => {
                self.results.click(place, cx.held.ctrl, cx.held.shift);
                Effect::Redraw
            }
            Hit::Thumb => {
                let area = rows_area(f.body);
                self.results.scroll.grab(y - area.y, self.results.height(), area.h);
                Effect::Redraw
            }
            // a double click counts once
            Hit::Kind(_) | Hit::Remedy(_) | Hit::StopIsolating => {
                self.pressed = (!double).then_some(hit);
                Effect::None
            }
        }
    }

    fn click(&mut self, hit: Hit, cx: &mut Context) -> Effect {
        match hit {
            Hit::Kind(kind) => {
                self.kind = kind;
                self.search(cx.projects)
            }
            Hit::Remedy(Remedy::Begin) => {
                cx.config.search.on = true;
                Effect::Save
            }
            Hit::Remedy(Remedy::Build) => Effect::Run(Command::Find(Order::Build)),
            Hit::Remedy(Remedy::Cancel) => Effect::Run(Command::Find(Order::Cancel)),
            Hit::StopIsolating => Effect::Run(Command::StopIsolating),
            _ => Effect::None,
        }
    }

    /// Those that can be chosen, without the one that lets the user pick another folder.
    fn places(&self, cx: &Context) -> Vec<Place> {
        let drives = cx.index.ready.iter().map(|letter| Place::Drive(*letter));
        let mut places: Vec<Place> =
            [Place::Everywhere].into_iter().chain(drives).chain([Place::Projects]).collect();
        if let Place::Folder(_) = self.place {
            places.push(self.place.clone());
        }
        places
    }

    fn choose(&mut self, place: Place, cx: &Context) -> Effect {
        self.place = place;
        self.search(cx.projects)
    }

    fn draw_kinds(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        const GAP: f32 = 8.0;
        let mut x = area.x + 12.0;
        for kind in Kind::ALL {
            let label = t(cx.lang, kind_name(kind));
            let width = widgets::chip_width(c, label);
            let chip = Rect::new(x, area.y + (area.h - CHIP) / 2.0, width, CHIP);
            let hover = self.hits.add(chip, Hit::Kind(kind));
            widgets::chip(c, cx.theme, chip, label, hover, self.kind == kind, true);
            x = chip.right() + GAP;
        }
    }

    fn draw_head(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        let [_, name, path, size, time] = columns(area);
        for (column, area, label, align) in [
            (Column::Name, name, Text::Name, Align::Left),
            (Column::Path, path, Text::Path, Align::Left),
            (Column::Size, size, Text::Size, Align::Right),
            (Column::Time, time, Text::Modified, Align::Right),
        ] {
            let label = t(cx.lang, label);
            let hover = self.hits.add(area, Hit::Head(column));
            let color = if hover { cx.theme.text } else { cx.theme.muted };
            c.text(TextStyle::Caption, label, area, align, color);
            let Some((_, descending)) = self.sort.filter(|(other, _)| *other == column) else { continue };
            let width = c.width(TextStyle::Caption, label);
            let x = match align {
                Align::Right => area.right() - width - 14.0,
                _ => area.x + width + 6.0,
            };
            let glyph = if descending { "\u{e70d}" } else { "\u{e70e}" };
            c.icon(TextStyle::Icon8, glyph, Rect::new(x, area.y, 8.0, area.h), cx.theme.text);
        }
    }

    fn draw_rows(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        self.results.scroll.by(0.0, self.results.height(), area.h);
        let offset = area.y - self.results.scroll.offset;
        if let Some(part) = self.results.part() {
            let place = Rect::new(area.x + 12.0, offset + self.results.top(part) - PART, area.w - 24.0, PART);
            draw_part(c, place, &text::others(cx.lang, self.results.others()), cx);
        }
        let clock = Clock::now();
        for i in self.results.in_sight(area.h) {
            let line = Rect::new(area.x, offset + self.results.top(i), area.w, ROW);
            let hover = self.hits.add(line.clip(area), Hit::Row(i));
            let row = &self.results.rows()[i];
            widgets::row_background(c, cx.theme, line, self.results.is_selected(row), hover);
            if self.results.is_current(row) && !self.results.is_selected(row) {
                c.outline(line, 6.0, cx.theme.edge);
            }
            let [icon, name, path, size, time] = columns(line);
            let icon = Rect::new(icon.x, icon.y + (icon.h - ICON) / 2.0, ICON, ICON);
            cx.icons.draw(c, cx.theme, row, icon);
            let cell = |column: Rect| Rect { w: column.w - 16.0, ..column };
            draw_name(c, TextStyle::Body, row, cell(name), cx);
            let detail = |words: &str, area, align| {
                c.text(TextStyle::Detail, words, area, align, cx.theme.muted);
            };
            detail(&folder_of(row), cell(path), Align::Left);
            if !row.is_dir {
                detail(&text::size(row.size), size, Align::Right);
            }
            detail(&clock.tell(cx.lang, row.time), time, Align::Right);
        }
    }

    /// The first line is about what there is, and the others say more about it.
    fn draw_message(
        &mut self,
        c: &Canvas,
        body: Rect,
        lines: &[&str],
        button: Option<(Text, Remedy)>,
        cx: &Context,
    ) {
        const LINE: f32 = 24.0;
        let height = lines.len() as f32 * LINE + if button.is_some() { 16.0 + CONTROL } else { 0.0 };
        let mut y = body.y + ((body.h - height) / 2.0).max(0.0);
        for (i, line) in lines.iter().enumerate() {
            let (style, color) = match i {
                0 if lines.len() > 1 => (TextStyle::BodyStrong, cx.theme.text),
                _ => (TextStyle::Body, cx.theme.muted),
            };
            c.text(style, line, Rect::new(body.x, y, body.w, LINE), Align::Center, color);
            y += LINE;
        }
        let Some((label, remedy)) = button else { return };
        let label = t(cx.lang, label);
        let is_main = remedy != Remedy::Cancel;
        let width =
            if is_main { widgets::button_width(c, label) } else { widgets::plain_button_width(c, label) };
        let area = Rect { y: y + 16.0, ..body.center(width, CONTROL) };
        let hover = self.hits.add(area, Hit::Remedy(remedy));
        if is_main {
            widgets::button(c, cx.theme, area, label, true);
        } else {
            widgets::plain_button(c, cx.theme, area, label, hover);
        }
    }

    fn draw_body(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let say = |text| t(cx.lang, text);
        if !cx.config.search.on {
            let lines = [Text::NoIndex, Text::IndexWhat, Text::IndexWhere, Text::IndexHowLong].map(say);
            return self.draw_message(c, f.body, &lines, Some((Text::BuildIndex, Remedy::Begin)), cx);
        }
        if cx.index.ready.is_empty() {
            let trouble = trouble(cx.lang, cx.index);
            let (words, button) = match (cx.index.building, trouble) {
                (Some((letter, count)), _) => {
                    (text::indexing(cx.lang, letter, count), (Text::Cancel, Remedy::Cancel))
                }
                (None, Some(trouble)) => (trouble, (Text::TryAgain, Remedy::Build)),
                (None, None) => (say(Text::NoIndex).to_string(), (Text::BuildIndex, Remedy::Build)),
            };
            return self.draw_message(c, f.body, &[&words], Some(button), cx);
        }
        let area = rows_area(f.body);
        self.draw_kinds(c, Rect { h: KIND_BAR, ..f.body }, cx);
        if self.results.rows().is_empty() {
            if self.asks_nothing() {
                self.draw_message(c, area, &[Text::FindHint, Text::FindMore].map(say), None, cx);
            } else if !self.results.is_waiting() {
                self.draw_message(c, area, &[say(Text::NothingFound)], None, cx);
            }
            return;
        }
        self.draw_head(c, Rect::new(f.body.x, f.body.y + KIND_BAR, f.body.w, HEAD), cx);
        c.clip(area, || self.draw_rows(c, area, cx));
        let (scroll, height) = (&self.results.scroll, self.results.height());
        widgets::scroll_bar(c, cx.theme, area, scroll, height, &mut self.hits, Hit::Thumb);
    }

    fn draw_footer(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let Some(footer) = f.footer.filter(|_| cx.config.search.on && !cx.index.ready.is_empty()) else {
            return;
        };
        c.line(footer.x, footer.y, footer.w, cx.theme.line);
        let area = Rect::new(footer.x + MARGIN, footer.y, footer.w - 2.0 * MARGIN, footer.h);
        let (words, remedy) = match (cx.index.building, trouble(cx.lang, cx.index)) {
            (Some((letter, count)), _) => {
                (text::indexing(cx.lang, letter, count), Some((Text::Cancel, Remedy::Cancel)))
            }
            (None, Some(trouble)) => (trouble, Some((Text::TryAgain, Remedy::Build))),
            (None, None) if cx.index.is_outdated => {
                (t(cx.lang, Text::IndexOutdated).to_string(), Some((Text::RebuildIndex, Remedy::Build)))
            }
            (None, None) => (t(cx.lang, Text::IndexCurrent).to_string(), None),
        };
        let mut right = area.right();
        if let Some((label, remedy)) = remedy {
            let label = t(cx.lang, label);
            let width = widgets::chip_width(c, label);
            let button = Rect::new(right - width, area.y + (area.h - CHIP) / 2.0, width, CHIP);
            let hover = self.hits.add(button, Hit::Remedy(remedy));
            widgets::chip(c, cx.theme, button, label, hover, false, true);
            right = button.x - 12.0;
        }
        let (total, count) = (self.results.total(), self.results.selected().len());
        let left = match total {
            0 if self.asks_nothing() => String::new(),
            _ if self.asks_nothing() => t(cx.lang, Text::RecentlyOpened).to_string(),
            _ => text::found(cx.lang, total, (total > MOST).then_some(MOST), count),
        };
        let width = c.width(TextStyle::Detail, &left).min(area.w / 2.0);
        c.text(TextStyle::Detail, &left, Rect { w: width, ..area }, Align::Left, cx.theme.muted);
        let rest = Rect { x: area.x + width + 16.0, w: right - area.x - width - 16.0, ..area };
        c.text(TextStyle::Detail, &words, rest, Align::Right, cx.theme.muted);
    }
}

/// Drives that cannot be searched, and why.
fn trouble(lang: Lang, index: &IndexState) -> Option<String> {
    let failed = index.failed.first().map(|(letter, code)| text::index_failed(lang, *letter, *code));
    failed.or_else(|| {
        (!index.without_journal.is_empty()).then(|| text::no_journal(lang, &index.without_journal))
    })
}

fn kind_name(kind: Kind) -> Text {
    match kind {
        Kind::All => Text::All,
        Kind::Folder => Text::Folders,
        Kind::Document => Text::Documents,
        Kind::Picture => Text::Pictures,
        Kind::Video => Text::Videos,
        Kind::Audio => Text::Audio,
        Kind::Archive => Text::Archives,
        Kind::Program => Text::Programs,
    }
}

fn place_name(lang: Lang, place: &Place) -> String {
    match place {
        Place::Everywhere => t(lang, Text::Everywhere).into(),
        Place::Drive(letter) => format!("{letter}:"),
        Place::Projects => t(lang, Text::Recent).into(),
        Place::Folder(dir) => dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned(),
    }
}

/// Icon, name, folder, size and time.
fn columns(line: Rect) -> [Rect; 5] {
    const LEFT: f32 = 12.0;
    const ICON: f32 = 28.0;
    const SIZE: f32 = 76.0;
    const TIME: f32 = 116.0;
    let rest = line.w - 2.0 * LEFT - ICON - SIZE - TIME;
    let name = (rest * 0.42).clamp(160.0, 520.0);
    let mut x = line.x + LEFT;
    [ICON, name, rest - name, SIZE, TIME].map(|w| {
        x += w;
        Rect::new(x - w, line.y, w, line.h)
    })
}

/// The part of the body below the kinds and the column titles.
fn rows_area(body: Rect) -> Rect {
    let top = KIND_BAR + HEAD;
    Rect::new(body.x, body.y + top, body.w, body.h - top)
}

/// The box with the text and the list of places next to it.
fn fields(f: &Frame, title: f32, place: f32) -> (Rect, Rect) {
    let place = widgets::control(f.header, f.header.right() - MARGIN, place);
    let left = f.header.x + MARGIN + title + 24.0;
    (Rect::new(left, place.y, place.x - 8.0 - left, place.h), place)
}

/// What was found is above this line, and what is in other places below it.
pub fn draw_part(c: &Canvas, area: Rect, label: &str, cx: &Context) {
    c.text(TextStyle::Detail, label, area, Align::Left, cx.theme.muted);
    let width = c.width(TextStyle::Detail, label) + 12.0;
    c.line(area.x + width, area.y + area.h / 2.0, area.w - width, cx.theme.line);
}

/// With the part that was looked for. File Explorer does not say either that something is a shortcut.
pub fn draw_name(c: &Canvas, style: TextStyle, row: &Row, area: Rect, cx: &Context) {
    let is_link = !row.is_dir && has_extension(&row.path, &["lnk"]);
    let end = row.name.len() - if is_link { ".lnk".len() } else { 0 };
    let name = row.name.get(..end).unwrap_or(&row.name);
    c.marked_text(style, name, &row.marks, area, [cx.theme.text, cx.theme.found]);
}

pub fn folder_of(row: &Row) -> String {
    row.path.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned()
}

/// What time it is, so that every row says the same.
pub struct Clock {
    now_ms: i64,
    now: LocalTime,
}

impl Clock {
    pub fn now() -> Self {
        let now_ms = time::now_ms();
        Self { now_ms, now: time::local(now_ms) }
    }

    /// `time` is in seconds since 2000; 0 if nobody knows.
    pub fn tell(&self, lang: Lang, time: u32) -> String {
        const UNTIL_2000: i64 = 946_684_800;
        if time == 0 {
            return String::new();
        }
        let then = (i64::from(time) + UNTIL_2000) * 1_000;
        text::when(lang, format_when(time::local(then), self.now, self.now_ms - then))
    }
}

impl FindPage {
    /// Where the text box inside the search field goes.
    pub fn search_box(&self, f: &Frame, fonts: &Fonts, lang: Lang) -> Rect {
        let (field, _) = self.fields(f, fonts, lang);
        Rect::new(field.x + 30.0, field.y + 6.0, field.w - 40.0, 20.0)
    }

    fn fields(&self, f: &Frame, fonts: &Fonts, lang: Lang) -> (Rect, Rect) {
        let title = fonts.width(TextStyle::Title, t(lang, Text::Search));
        let place = widgets::drop_down_width(fonts, &place_name(lang, &self.place)).min(220.0);
        fields(f, title, place)
    }
}

impl PageView for FindPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        draw_header(c, f, cx, Text::Search);
        let (field, place) = self.fields(f, c.fonts(), cx.lang);
        self.hits.add(field, Hit::Search);
        c.fill(field, 4.0, cx.theme.field);
        c.outline(field, 4.0, if self.typing { cx.theme.accent } else { cx.theme.edge });
        let icon = Rect::new(field.x + 10.0, field.y, 12.0, field.h);
        c.icon(TextStyle::Icon12, "\u{e721}", icon, cx.theme.muted);
        let hover = self.hits.add(place, Hit::Scope);
        widgets::drop_down(c, cx.theme, place, &place_name(cx.lang, &self.place), hover);
        self.draw_body(c, f, cx);
        self.draw_footer(c, f, cx);
        draw_notice(c, f, cx, self.message.as_deref(), &mut self.hits, Hit::StopIsolating);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let area = rows_area(f.body);
        let redraw_if = |is_needed| if is_needed { Effect::Redraw } else { Effect::None };
        match event {
            Mouse::Move(x, y) => {
                let height = self.results.height();
                let dragged = self.results.scroll.drag(y - area.y, height, area.h);
                redraw_if(self.hits.moved(Some((x, y))) || dragged)
            }
            Mouse::Leave => redraw_if(self.hits.moved(None)),
            Mouse::Down(x, y) | Mouse::Double(x, y) => match self.hits.press(x, y) {
                Some(hit) => self.press(hit, y, matches!(event, Mouse::Double(..)), f, cx),
                None => Effect::None,
            },
            Mouse::Right(..) => Effect::None,
            Mouse::Lost => {
                self.results.scroll.release();
                self.pressed = None;
                Effect::Redraw
            }
            Mouse::Up => {
                self.results.scroll.release();
                let released_on = self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit));
                released_on.map_or(Effect::Redraw, |hit| self.click(hit, cx))
            }
            Mouse::Wheel(delta) => {
                let height = self.results.height();
                self.results.scroll.by(delta, height, area.h);
                Effect::Redraw
            }
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, cx: &mut Context) -> Effect {
        if self.results.key(key, cx.held.shift, rows_area(f.body).h) {
            return self.open(key, cx);
        }
        Effect::Redraw
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match menu {
            MenuId::Place => match self.places(cx).into_iter().nth(index) {
                Some(place) => self.choose(place, cx),
                None => Effect::Run(Command::Pick(Pick::SearchIn)),
            },
            _ => Effect::None,
        }
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, cx: &mut Context) -> Effect {
        if pick == Pick::SearchIn { self.choose(Place::Folder(path), cx) } else { Effect::None }
    }

    fn answered(&mut self, prompt: Prompt, _: String, _: &mut Context) -> Effect {
        match prompt {
            Prompt::OpenMany => Effect::Run(Command::OpenFiles(self.results.selected())),
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::finder::Found;
    use crate::terminal::FoundTerminals;
    use crate::ui::page::Held;

    /// With what is on two drives, and one recent folder.
    fn with_context<R>(held: Held, f: impl FnOnce(&mut Context) -> R) -> R {
        let index = IndexState { ready: vec!['C', 'E'], ..IndexState::default() };
        f(&mut Context {
            config: &mut Config::default(),
            found: &FoundTerminals::default(),
            sessions: &[],
            history: &[],
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart: false,
            push: None,
            index: &index,
            projects: &[r"E:\work".into()],
            icons: &Default::default(),
            held,
            theme: &crate::ui::theme::DARK,
            lang: Lang::Zh,
        })
    }

    fn frame() -> Frame {
        crate::ui::layout::frame(1000.0, 640.0, false).with_footer(FOOTER)
    }

    fn page(names: &[&str]) -> FindPage {
        let mut page = FindPage::default();
        let Order::Ask(_, round, ..) = page.question(&[], true) else { panic!() };
        let row = |name: &&str| Row {
            path: format!(r"E:\{name}").into(),
            name: name.to_string(),
            is_dir: false,
            size: 1,
            time: 1,
            marks: vec![],
        };
        let rows: Vec<Row> = names.iter().map(row).collect();
        page.results.load(Found { round, total: rows.len(), main: rows.len(), rows });
        page
    }

    fn asked(effect: Effect) -> Query {
        match effect {
            Effect::Run(Command::Find(Order::Ask(Asker::Page, _, query, _))) => query,
            _ => panic!("nothing was asked"),
        }
    }

    fn opened(effect: Effect) -> Vec<PathBuf> {
        match effect {
            Effect::Run(Command::OpenFiles(paths)) => paths,
            _ => vec![],
        }
    }

    #[test]
    fn whatever_the_user_changes_is_a_new_question() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            let query = asked(page.set_query("orders".into(), cx.projects));
            assert_eq!((query.text.as_str(), query.kind, query.sort), ("orders", Kind::All, None));
            assert!(matches!(page.set_query("orders".into(), cx.projects), Effect::None));
            assert_eq!(asked(page.click(Hit::Kind(Kind::Document), cx)).kind, Kind::Document);
            let places = [
                (0, Scope::Everywhere),
                (2, Scope::Drive('E')),
                (3, Scope::Folders(vec![r"E:\work".into()])),
            ];
            for (index, scope) in places {
                assert_eq!(asked(page.chosen(MenuId::Place, index, cx)).scope, scope);
            }
            let picking = page.chosen(MenuId::Place, 4, cx);
            assert!(matches!(picking, Effect::Run(Command::Pick(Pick::SearchIn))));
            let query = asked(page.picked(Pick::SearchIn, r"D:\x".into(), cx));
            assert_eq!(query.scope, Scope::Folders(vec![r"D:\x".into()]));
            // it stays in the list, and everything else is still as it was
            assert_eq!(asked(page.chosen(MenuId::Place, 4, cx)), query);
            assert_eq!((query.text.as_str(), query.kind), ("orders", Kind::Document));
        });
    }

    #[test]
    fn a_title_sorts_both_ways_and_then_no_longer() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            let mut press = |column| asked(page.press(Hit::Head(column), 0.0, false, &frame(), cx)).sort;
            assert_eq!(press(Column::Name), Some((Column::Name, false)));
            assert_eq!(press(Column::Name), Some((Column::Name, true)));
            assert_eq!(press(Column::Name), None);
            assert_eq!(press(Column::Size), Some((Column::Size, true)));
            assert_eq!(press(Column::Size), Some((Column::Size, false)));
            assert_eq!(press(Column::Time), Some((Column::Time, true)));
            assert_eq!(press(Column::Path), Some((Column::Path, false)));
        });
    }

    #[test]
    fn what_is_selected_is_opened() {
        let names: Vec<String> = (0..20).map(|i| format!("{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut page = page(&names);
        with_context(Held::default(), |cx| {
            assert_eq!(opened(page.key(ListKey::Enter, &frame(), cx)), [Path::new(r"E:\00")]);
            assert_eq!(opened(page.press(Hit::Row(3), 0.0, true, &frame(), cx)), [Path::new(r"E:\03")]);
            let shown = page.key(ListKey::CtrlEnter, &frame(), cx);
            assert!(matches!(shown, Effect::Run(Command::Reveal(path)) if path == Path::new(r"E:\03")));
        });
        with_context(Held { shift: true, ..Held::default() }, |cx| {
            page.press(Hit::Row(5), 0.0, false, &frame(), cx);
            assert_eq!(opened(page.key(ListKey::Enter, &frame(), cx)).len(), 3);
            page.press(Hit::Row(18), 0.0, false, &frame(), cx);
            // so many programs at once are hardly what somebody wants
            let asked = page.key(ListKey::Enter, &frame(), cx);
            let is_question = matches!(asked, Effect::Run(Command::Ask { prompt: Prompt::OpenMany, dialog }) if dialog.title.contains("16"));
            assert!(is_question);
            assert_eq!(opened(page.answered(Prompt::OpenMany, String::new(), cx)).len(), 16);
        });
    }

    #[test]
    fn a_click_does_not_reach_a_row_that_is_about_to_change() {
        let mut page = page(&["a", "b"]);
        page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Row(1));
        with_context(Held::default(), |cx| {
            page.set_query("x".into(), cx.projects);
            assert!(matches!(page.mouse(Mouse::Double(5.0, 5.0), &frame(), cx), Effect::None));
        });
    }

    #[test]
    fn the_columns_fill_the_smallest_and_the_largest_window() {
        for width in [656.0, 928.0, 3_000.0] {
            let columns = columns(Rect::new(60.0, 0.0, width, ROW));
            assert!(columns.windows(2).all(|pair| (pair[0].right() - pair[1].x).abs() < 0.01));
            assert!((columns[4].right() - (60.0 + width - 12.0)).abs() < 0.01);
            assert!(columns.iter().all(|column| column.w >= 28.0) && columns[2].w > 200.0, "{columns:?}");
        }
        let (field, place) =
            fields(&crate::ui::layout::frame(760.0, 480.0, false).with_rail(48), 60.0, 220.0);
        assert!(field.w > 200.0 && field.right() < place.x);
    }
}
