//! The page that finds files.

use std::path::{Path, PathBuf};

use super::dialog::Dialog;
use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::files::{self, FileAction};
use super::layout::{CONTROL, Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, draw_header, draw_notice,
};
use super::popup::MenuItem;
use super::results::{MOST, PART, Results};
use super::settings::add_outside;
use super::widgets::{self, Hits};
use crate::content::Line;
use crate::finder::{Asker, Found, IndexState, Order};
use crate::launcher::has_extension;
use crate::listing::{LocalTime, format_when};
use crate::query::find::{Column, Query, Scope, problem};
use crate::query::hits::Row;
use crate::query::parse::Problem;
use crate::query::plan::{is_about_content, is_nothing, is_same};
use crate::query::rank::Kind;
use crate::saved::{Place, Search};
use crate::text::{self, Lang, Text, t};
use crate::win::time;

/// The row of kinds above the column titles.
const KIND_BAR: f32 = 44.0;
const CHIP: f32 = 28.0;
const HEAD: f32 = 36.0;
const ROW: f32 = 36.0;
const ICON: f32 = 16.0;
pub const FOOTER: f32 = 44.0;
/// The mouse has to move so far with a row before that means dragging.
const DRAG: f32 = 4.0;
/// The arrow at the end of the search box.
const ARROW: f32 = 32.0;
/// So many searches of the past are offered.
const PAST: usize = 10;

/// What can be added to a search from a menu, in groups. The user types the rest of those that end with a colon.
const CONDITIONS: [&[(Text, &str)]; 4] = [
    &[
        (Text::LargerThan, "size:>100mb"),
        (Text::ChangedToday, "dm:today"),
        (Text::ChangedThisWeek, "dm:last7days"),
    ],
    &[
        (Text::InContents, "content:"),
        (Text::ByExtension, "ext:"),
        (Text::ByRegex, "regex:"),
        (Text::MatchCase, "case:"),
        (Text::WholeWords, "ww:"),
    ],
    &[
        (Text::EmptyFolders, "empty:"),
        (Text::SameNames, "file: dupe:"),
        (Text::SameNamesAndSizes, "dupe: sizedupe:"),
    ],
    &[(Text::SyntaxHelp, "")],
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Search,
    Scope,
    Conditions,
    Searches,
    /// One of `text::syntax`.
    Example(usize),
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
    Retry,
    Journals,
    Cancel,
    ShowHelp,
    CloseHelp,
}

/// What has been done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said {
    Text(Text),
    /// So many results are in a file.
    Exported(usize),
}

/// What the list in the search box offers.
#[derive(Clone, Debug, PartialEq)]
enum Offer {
    Saved(Search),
    Past(String),
    Save,
    Export,
    Manage,
    Forget,
    Nothing,
}

/// The button is down on a row.
struct Grabbed {
    at: (f32, f32),
    path: PathBuf,
    /// It was selected already, maybe with others. Only when the button comes up it is clear that the user does
    /// not want to drag all of them.
    selects: bool,
}

pub struct FindPage {
    /// What is in the search box.
    query: String,
    /// The last of these that made sense. This is what the results belong to.
    searched: String,
    /// Why nothing can be searched for with `query`.
    problem: Option<Problem>,
    /// Instead of the results it is shown what can be typed.
    has_help: bool,
    kind: Kind,
    place: Place,
    /// The column and whether the largest comes first.
    sort: Option<(Column, bool)>,
    pub results: Results,
    /// Keys go to the search box rather than to the list.
    pub typing: bool,
    /// Why something has failed.
    pub message: Option<String>,
    /// What has been done, until the user does something else.
    pub said: Option<Said>,
    /// What the open menu or question is about. The list can change meanwhile.
    asked: Vec<Row>,
    /// What the results are about.
    last: Option<Query>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    grabbed: Option<Grabbed>,
    /// The last row that was clicked.
    clicked: Option<PathBuf>,
}

impl Default for FindPage {
    fn default() -> Self {
        Self {
            query: String::new(),
            searched: String::new(),
            problem: None,
            has_help: false,
            kind: Kind::All,
            place: Place::Everywhere,
            sort: None,
            results: Results::new(ROW),
            typing: false,
            message: None,
            said: None,
            asked: vec![],
            last: None,
            hits: Hits::default(),
            pressed: None,
            grabbed: None,
            clicked: None,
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
        let effect = self.search_unless_same(projects);
        effect.unwrap_or(Effect::Redraw)
    }

    /// Nothing if what was typed means the same as before, or nothing at all. Files are not read again for that.
    fn search_unless_same(&mut self, projects: &[PathBuf]) -> Option<Effect> {
        let last = self.last.take();
        let effect = {
            self.understand();
            let now = self.query_now(projects);
            let is_like = |last: &Query| {
                *last == Query { text: last.text.clone(), ..now.clone() } && is_same(&last.text, &now.text)
            };
            let is_known = last.as_ref().is_some_and(is_like);
            (!is_known).then(|| self.search(projects))
        };
        if effect.is_none() {
            self.last = last;
            (self.said, self.grabbed, self.has_help) = (None, None, false);
        }
        effect
    }

    /// Does this with everything that is selected.
    fn run(&mut self, action: FileAction, cx: &Context) -> Effect {
        self.asked = self.results.selected().cloned().collect();
        self.run_asked(action, cx)
    }

    fn run_asked(&mut self, action: FileAction, cx: &Context) -> Effect {
        self.message = None;
        self.said = match action {
            FileAction::Copy => Some(Said::Text(Text::FilesCopied)),
            FileAction::CopyPath => Some(Said::Text(Text::PathCopied)),
            _ => None,
        };
        files::act(action, &self.asked, false, cx)
    }

    fn rename(&mut self, name: &str, lang: Lang) -> Effect {
        let Some(row) = self.asked.first() else { return Effect::None };
        match files::new_name(name, &row.path) {
            Ok(Some(name)) => return Effect::Run(Command::RenameFile(row.path.clone(), name)),
            Ok(None) => {}
            Err(problem) => self.message = Some(t(lang, problem).into()),
        }
        Effect::Redraw
    }

    fn open_menu(&mut self, anchor: Rect, cx: &Context) -> Effect {
        self.asked = self.results.selected().cloned().collect();
        if self.asked.is_empty() {
            return Effect::Redraw;
        }
        let items = files::menu(cx, &self.asked);
        Effect::Run(Command::Menu { id: MenuId::Files, anchor, items })
    }

    /// Looks for this everywhere, whatever was looked for before.
    pub fn start_over(&mut self, query: String, projects: &[PathBuf]) -> Order {
        self.fill(Search { text: query, ..Search::default() });
        self.hits.clear();
        self.question(projects, true)
    }

    /// Shows everything in this folder.
    pub fn search_in(&mut self, folder: PathBuf, projects: &[PathBuf]) -> Order {
        self.fill(Search { place: Place::Folder(folder), ..Search::default() });
        self.hits.clear();
        self.question(projects, true)
    }

    fn fill(&mut self, search: Search) {
        (self.query, self.kind, self.place, self.sort) =
            (search.text, search.kind, search.place, search.sort);
        (self.message, self.has_help) = (None, false);
        self.understand();
    }

    /// What was typed, together with everything that was chosen.
    fn current(&self) -> Search {
        Search {
            name: String::new(),
            text: self.query.trim().into(),
            kind: self.kind,
            place: self.place.clone(),
            sort: self.sort,
        }
    }

    fn understand(&mut self) {
        self.problem = problem(&self.query);
        if self.problem.is_none() {
            self.searched.clone_from(&self.query);
        }
    }

    fn search(&mut self, projects: &[PathBuf]) -> Effect {
        // a click must not reach a row that takes the place of another one
        self.hits.clear();
        (self.said, self.grabbed, self.has_help) = (None, None, false);
        self.understand();
        Effect::Run(Command::Find(self.question(projects, true)))
    }

    /// The same after something has changed what is in the search box.
    fn search_typed(&mut self, projects: &[PathBuf]) -> Effect {
        match self.search(projects) {
            Effect::Run(Command::Find(order)) => Effect::Run(Command::FindTyped(order)),
            effect => effect,
        }
    }

    /// Something else has to be met as well.
    fn add(&mut self, condition: &str, cx: &Context) -> Effect {
        let before = self.query.trim_end();
        self.query = if before.is_empty() { condition.into() } else { format!("{before} {condition}") };
        self.message = None;
        self.search_typed(cx.projects)
    }

    fn offers(&self, cx: &Context) -> Vec<(Offer, MenuItem)> {
        let item = |text| MenuItem::new(t(cx.lang, text), false);
        let current = self.current();
        let saved = cx.searches.saved.iter().map(|search| {
            (Offer::Saved(search.clone()), MenuItem::new(&search.name, search.is_like(&current)))
        });
        let past = cx.searches.history().iter().take(PAST);
        let past = past.map(|text| (Offer::Past(text.clone()), MenuItem::new(text, false)));
        let mut groups: Vec<Vec<(Offer, MenuItem)>> = vec![saved.collect(), past.collect()];
        let mut others = vec![];
        if !self.asks_nothing() && self.problem.is_none() {
            others.push((Offer::Save, item(Text::SaveSearch)));
            // half of it is of no use to anybody
            if !is_about_content(&self.searched) || self.results.reading().is_some_and(|it| it.is_over) {
                others.push((Offer::Export, item(Text::ExportResults)));
            }
        }
        if !groups[0].is_empty() {
            others.push((Offer::Manage, item(Text::ManageSearches)));
        }
        if !groups[1].is_empty() {
            others.push((Offer::Forget, item(Text::ClearHistory)));
        }
        groups.push(others);
        let mut offers: Vec<(Offer, MenuItem)> = vec![];
        for group in groups {
            for (i, (offer, item)) in group.into_iter().enumerate() {
                let is_below = i == 0 && !offers.is_empty();
                offers.push((offer, if is_below { item.below_a_line() } else { item }));
            }
        }
        if offers.is_empty() {
            offers.push((Offer::Nothing, item(Text::NoSearches)));
        }
        offers
    }

    fn open_searches(&self, cx: &Context) -> Effect {
        // it is as wide as the box
        let anchor = self.hits.area(Hit::Search).unwrap_or_default();
        let items = self.offers(cx).into_iter().map(|(_, item)| item).collect();
        Effect::Run(Command::Menu { id: MenuId::Searches, anchor, items })
    }

    fn take(&mut self, offer: Offer, cx: &mut Context) -> Effect {
        match offer {
            Offer::Saved(search) => {
                self.fill(search);
                self.search_typed(cx.projects)
            }
            Offer::Past(text) => {
                self.query = text;
                self.search_typed(cx.projects)
            }
            Offer::Save => {
                let current = self.current();
                let known = cx.searches.saved.iter().find(|search| search.is_like(&current));
                let dialog = Dialog {
                    title: t(cx.lang, Text::SaveSearch).into(),
                    text: vec![t(cx.lang, Text::AskSearchName).into()],
                    input: Some(known.map_or(current.text, |search| search.name.clone())),
                    ok: t(cx.lang, Text::Save).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::SearchName, dialog })
            }
            Offer::Export => {
                self.message = None;
                Effect::Run(Command::Export(self.query_now(cx.projects)))
            }
            Offer::Manage => Effect::Run(Command::SavedSearches),
            Offer::Forget => {
                cx.searches.forget();
                Effect::SaveSearches
            }
            Offer::Nothing => Effect::None,
        }
    }

    /// What the user wants to know now. `is_other`: it is not what was asked before.
    pub fn question(&mut self, projects: &[PathBuf], is_other: bool) -> Order {
        let (round, count) = self.results.ask(is_other);
        let query = self.query_now(projects);
        self.last = Some(query.clone());
        Order::Ask(Asker::Page, round, query, count)
    }

    /// The same as before, unless files would have to be read again for that.
    pub fn ask_again(&mut self, projects: &[PathBuf]) -> Option<Order> {
        // it can also have been said only that there is something to wait for
        let has_begun = self.results.reading().is_some_and(|reading| reading.all > 0 || reading.is_over);
        let is_read = is_about_content(&self.searched) && !self.results.is_waiting() && has_begun;
        (!is_read).then(|| self.question(projects, false))
    }

    fn query_now(&self, projects: &[PathBuf]) -> Query {
        let scope = match &self.place {
            Place::Everywhere => Scope::Everywhere,
            Place::Drive(letter) => Scope::Drive(*letter),
            Place::Projects => Scope::Folders(projects.into()),
            Place::Folder(dir) => Scope::Folders(vec![dir.clone()]),
        };
        Query { text: self.searched.clone(), kind: self.kind, scope, sort: self.sort, skips_other: false }
    }

    /// Then the list has what was opened before.
    fn asks_nothing(&self) -> bool {
        self.kind == Kind::All && self.place == Place::Everywhere && is_nothing(&self.searched)
    }

    /// If the user has come near the end of the list.
    pub fn wants_more(&mut self, f: &Frame) -> Option<Order> {
        let count = self.results.wants_more(rows_area(f.body).h)?;
        Some(Order::More(Asker::Page, count))
    }

    /// Returns what was pressed while everybody was waiting for this.
    pub fn load(&mut self, found: Found) -> Option<ListKey> {
        self.forget_places();
        self.results.load(found)
    }

    /// These files were deleted.
    pub fn remove(&mut self, paths: &[PathBuf]) {
        if !paths.is_empty() {
            self.said = Some(Said::Text(Text::Deleted));
        }
        self.forget_places();
        self.results.remove(paths);
    }

    /// The rows are about to move. Until they are drawn again, a click must not reach one that takes the place of
    /// another one.
    fn forget_places(&mut self) {
        self.hits.clear();
    }

    fn press(&mut self, hit: Hit, at: (f32, f32), double: bool, f: &Frame, cx: &mut Context) -> Effect {
        self.said = None;
        match hit {
            Hit::Search => Effect::Run(Command::FocusSearch),
            Hit::Searches => self.open_searches(cx),
            Hit::Conditions => {
                let anchor = self.hits.area(hit).unwrap_or_default();
                let item = |(i, (text, condition)): (usize, &(Text, &'static str))| {
                    let item = MenuItem::new(t(cx.lang, *text), false).with_keys(condition);
                    if i == 0 { item.below_a_line() } else { item }
                };
                let items = CONDITIONS.iter().flat_map(|group| group.iter().enumerate().map(item));
                let mut items: Vec<MenuItem> = items.collect();
                items[0].is_below_line = false;
                Effect::Run(Command::Menu { id: MenuId::Conditions, anchor, items })
            }
            Hit::Scope => {
                let is_offline = |place: &Place| match place {
                    Place::Folder(dir) => {
                        cx.index.outside.iter().any(|outside| outside.is_offline && outside.top == *dir)
                    }
                    _ => false,
                };
                let places = self.places(cx).into_iter().map(|place| {
                    let item = MenuItem::new(place_name(cx.lang, &place), place == self.place);
                    if is_offline(&place) { item.with_keys(t(cx.lang, Text::Offline)) } else { item }
                });
                let item = |text| MenuItem::new(t(cx.lang, text), false);
                let mut items: Vec<MenuItem> = places.chain([item(Text::ChooseFolder)]).collect();
                items.push(item(Text::AddOutside).below_a_line());
                if !cx.index.outside.is_empty() {
                    items.push(item(Text::RefreshOutside).with_keys("F5"));
                }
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
            // another file may have taken the place since the first click
            Hit::Row(place) if double && self.clicked.is_some() && self.clicked == self.path_at(place) => {
                self.results.select(place);
                self.run(FileAction::Open, cx)
            }
            Hit::Row(place) => {
                self.clicked = self.path_at(place);
                let is_selected = |page: &Self| {
                    page.results.rows().get(place).filter(|row| page.results.is_selected(row)).cloned()
                };
                let selects = !cx.held.ctrl && !cx.held.shift && is_selected(self).is_some();
                if !selects {
                    self.results.click(place, cx.held.ctrl, cx.held.shift);
                }
                self.grabbed = is_selected(self).map(|row| Grabbed { at, path: row.path, selects });
                Effect::Redraw
            }
            Hit::Thumb => {
                let area = rows_area(f.body);
                self.results.scroll.grab(at.1 - area.y, self.results.height(), area.h);
                Effect::Redraw
            }
            // a double click counts once
            Hit::Kind(_) | Hit::Remedy(_) | Hit::StopIsolating | Hit::Example(_) => {
                self.pressed = (!double).then_some(hit);
                Effect::None
            }
        }
    }

    fn path_at(&self, place: usize) -> Option<PathBuf> {
        self.results.rows().get(place).map(|row| row.path.clone())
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
            Hit::Remedy(Remedy::Retry) => Effect::Run(Command::Find(Order::Retry)),
            Hit::Remedy(Remedy::Journals) => {
                self.message = None;
                Effect::Run(Command::KeepJournals(cx.index.without_journal.clone()))
            }
            Hit::Remedy(Remedy::Cancel) => Effect::Run(Command::Find(Order::Cancel)),
            Hit::Remedy(remedy @ (Remedy::ShowHelp | Remedy::CloseHelp)) => {
                self.has_help = remedy == Remedy::ShowHelp;
                Effect::Redraw
            }
            Hit::Example(i) => match text::syntax(cx.lang).get(i) {
                Some((example, _)) => {
                    self.query = example.to_string();
                    self.search_typed(cx.projects)
                }
                None => Effect::None,
            },
            Hit::StopIsolating => Effect::Run(Command::StopIsolating),
            _ => Effect::None,
        }
    }

    /// Those that can be chosen, without the one that lets the user pick another folder.
    fn places(&self, cx: &Context) -> Vec<Place> {
        let drives = cx.index.ready.iter().map(|letter| Place::Drive(*letter));
        let outside = cx.index.outside.iter().filter(|place| place.bytes.is_some());
        let outside = outside.map(|place| Place::Folder(place.top.clone()));
        let mut places: Vec<Place> = vec![Place::Everywhere];
        places.extend(drives.chain(outside).chain([Place::Projects]));
        if !places.contains(&self.place) {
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
        let height = self.results.row();
        for i in self.results.in_sight(area.h) {
            let line = Rect::new(area.x, offset + self.results.top(i), area.w, height);
            let hover = self.hits.add(line.clip(area), Hit::Row(i));
            let row = &self.results.rows()[i];
            widgets::row_background(c, cx.theme, line, self.results.is_selected(row), hover);
            if self.results.is_current(row) && !self.results.is_selected(row) {
                c.outline(line, 6.0, cx.theme.edge);
            }
            let about_file =
                if row.line.is_some() { Rect { y: line.y + 4.0, h: height - 28.0, ..line } } else { line };
            let [icon, name, path, size, time] = columns(about_file);
            if let Some(found) = &row.line {
                let below = Rect::new(name.x, name.bottom(), line.right() - 12.0 - name.x, 18.0);
                draw_line(c, found, below, cx);
            }
            let icon = Rect::new(icon.x, icon.y + (icon.h - ICON) / 2.0, ICON, ICON);
            cx.icons.draw(c, cx.theme, row, icon);
            let cell = |column: Rect| Rect { w: column.w - 16.0, ..column };
            draw_name(c, TextStyle::Body, row, cell(name), cx);
            let detail = |words: &str, area, align| {
                c.text(TextStyle::Detail, words, area, align, cx.theme.muted);
            };
            detail(&folder_of(cx.lang, row), cell(path), Align::Left);
            if let Some(bytes) = row.size {
                detail(&text::size(bytes), size, Align::Right);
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
        let is_main = !matches!(remedy, Remedy::Cancel | Remedy::ShowHelp);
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
            let (words, button) = match (&cx.index.building, trouble(cx.lang, cx.index)) {
                (Some((place, count)), _) => {
                    (text::indexing(cx.lang, place, *count), (Text::Cancel, Remedy::Cancel))
                }
                (None, Some(trouble)) => trouble,
                (None, None) => (say(Text::NoIndex).to_string(), (Text::BuildIndex, Remedy::Build)),
            };
            return self.draw_message(c, f.body, &[&words], Some(button), cx);
        }
        if self.has_help {
            return self.draw_help(c, f.body, cx);
        }
        let area = rows_area(f.body);
        self.draw_kinds(c, Rect { h: KIND_BAR, ..f.body }, cx);
        if self.results.rows().is_empty() {
            if let Some(problem) = &self.problem {
                self.draw_message(c, area, &[&text::search_problem(cx.lang, problem)], None, cx);
            } else if self.asks_nothing() {
                let help = Some((Text::SyntaxHelp, Remedy::ShowHelp));
                self.draw_message(c, area, &[Text::FindHint, Text::FindMore].map(say), help, cx);
            } else if let Some(reading) = self.results.reading().filter(|_| !self.results.is_waiting()) {
                let first = if reading.is_over { Text::NothingFound } else { Text::ReadingFiles };
                let rest = text::reading(cx.lang, reading);
                let lines = [say(first), &rest];
                let lines = if rest.is_empty() { &lines[..1] } else { &lines };
                self.draw_message(c, area, lines, None, cx);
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

    /// What can be typed, in two columns.
    fn draw_help(&mut self, c: &Canvas, body: Rect, cx: &Context) {
        let head = Rect::new(body.x + 12.0, body.y, body.w - 24.0, KIND_BAR);
        c.text(TextStyle::BodyStrong, t(cx.lang, Text::SyntaxHelp), head, Align::Left, cx.theme.text);
        let close = t(cx.lang, Text::Close);
        let width = widgets::chip_width(c, close);
        let button = Rect::new(head.right() - width, head.y + (head.h - CHIP) / 2.0, width, CHIP);
        let hover = self.hits.add(button, Hit::Remedy(Remedy::CloseHelp));
        widgets::chip(c, cx.theme, button, close, hover, false, true);
        let syntax = text::syntax(cx.lang);
        let in_column = syntax.len().div_ceil(2);
        let height = ((body.h - KIND_BAR - 8.0) / in_column as f32).min(ROW);
        let width = head.w / 2.0;
        let examples = syntax.iter().map(|(example, _)| c.width(TextStyle::Body, example));
        let first = examples.fold(0.0, f32::max).min(width / 2.0);
        for (i, (example, meaning)) in syntax.into_iter().enumerate() {
            let (column, place) = ((i / in_column) as f32, (i % in_column) as f32);
            let line =
                Rect::new(body.x + column * width, head.bottom() + place * height, width - 8.0, height);
            let hover = self.hits.add(line, Hit::Example(i));
            widgets::row_background(c, cx.theme, line, false, hover);
            let words = Rect::new(line.x + 12.0, line.y, first, line.h);
            c.text(TextStyle::Body, example, words, Align::Left, cx.theme.text);
            let left = words.right() + 16.0;
            let rest = Rect::new(left, line.y, line.right() - 8.0 - left, line.h);
            c.text(TextStyle::Detail, meaning, rest, Align::Left, cx.theme.muted);
        }
    }

    fn draw_footer(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let Some(footer) = f.footer.filter(|_| cx.config.search.on && !cx.index.ready.is_empty()) else {
            return;
        };
        c.line(footer.x, footer.y, footer.w, cx.theme.line);
        let area = Rect::new(footer.x + MARGIN, footer.y, footer.w - 2.0 * MARGIN, footer.h);
        let (words, remedy) = status(cx.lang, cx.index);
        let mut right = area.right();
        if let Some((label, remedy)) = remedy {
            let label = t(cx.lang, label);
            let width = widgets::chip_width(c, label);
            let button = Rect::new(right - width, area.y + (area.h - CHIP) / 2.0, width, CHIP);
            let hover = self.hits.add(button, Hit::Remedy(remedy));
            widgets::chip(c, cx.theme, button, label, hover, false, true);
            right = button.x - 12.0;
        }
        let (total, count) = (self.results.total(), self.results.selected().count());
        let left = match (&self.problem, self.said, total) {
            // it is in the middle if there is nothing else
            (Some(_), ..) if self.results.rows().is_empty() => String::new(),
            (Some(problem), ..) => text::search_problem(cx.lang, problem),
            (None, Some(Said::Text(said)), _) => t(cx.lang, said).to_string(),
            (None, Some(Said::Exported(count)), _) => text::exported(cx.lang, count),
            (None, None, 0) if self.asks_nothing() => String::new(),
            (None, None, _) if self.asks_nothing() => t(cx.lang, Text::RecentlyOpened).to_string(),
            // that is in the middle
            (None, None, 0) if self.results.reading().is_some() => String::new(),
            (None, None, _) => {
                let found = text::found(cx.lang, total, (total > MOST).then_some(MOST), count);
                let reading = self.results.reading().map(|reading| text::reading(cx.lang, reading));
                let parts = [Some(found), reading.filter(|text| !text.is_empty())];
                parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
            }
        };
        let width = c.width(TextStyle::Detail, &left).min(area.w * 0.7);
        let color = if self.problem.is_some() { cx.theme.bad } else { cx.theme.muted };
        c.text(TextStyle::Detail, &left, Rect { w: width, ..area }, Align::Left, color);
        let rest = Rect { x: area.x + width + 16.0, w: right - area.x - width - 16.0, ..area };
        c.text(TextStyle::Detail, &words, rest, Align::Right, cx.theme.muted);
    }
}

/// How things are with the index, and what can be done about it.
fn status(lang: Lang, index: &IndexState) -> (String, Option<(Text, Remedy)>) {
    if let Some((place, count)) = &index.building {
        return (text::indexing(lang, place, *count), Some((Text::Cancel, Remedy::Cancel)));
    }
    if let Some((words, remedy)) = trouble(lang, index) {
        return (words, Some(remedy));
    }
    if index.is_outdated {
        return (t(lang, Text::IndexOutdated).into(), Some((Text::RebuildIndex, Remedy::Build)));
    }
    if let Some((letter, code)) = index.unread.first() {
        return (text::index_behind(lang, *letter, *code), None);
    }
    let words = if index.is_catching_up { Text::IndexCatchingUp } else { Text::IndexCurrent };
    (t(lang, words).into(), None)
}

/// Why a drive cannot be searched, and what can be done about it.
fn trouble(lang: Lang, index: &IndexState) -> Option<(String, (Text, Remedy))> {
    if let Some((place, code)) = index.failed.first() {
        return Some((text::index_failed(lang, place, *code), (Text::TryAgain, Remedy::Retry)));
    }
    let off = &index.without_journal;
    (!off.is_empty()).then(|| (text::no_journal(lang, off), (Text::TurnOn, Remedy::Journals)))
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
fn fields(f: &Frame, title: f32, conditions: f32, place: f32) -> [Rect; 3] {
    let place = widgets::control(f.header, f.header.right() - MARGIN, place);
    let conditions = widgets::control(f.header, place.x - 8.0, conditions);
    let left = f.header.x + MARGIN + title + 24.0;
    [Rect::new(left, place.y, conditions.x - 8.0 - left, place.h), conditions, place]
}

/// What was found is above this line, and what is in other places below it.
pub fn draw_part(c: &Canvas, area: Rect, label: &str, cx: &Context) {
    c.text(TextStyle::Detail, label, area, Align::Left, cx.theme.muted);
    let width = c.width(TextStyle::Detail, label) + 12.0;
    c.line(area.x + width, area.y + area.h / 2.0, area.w - width, cx.theme.line);
}

/// Where something was found in a file.
fn draw_line(c: &Canvas, line: &Line, area: Rect, cx: &Context) {
    let number = line.number.map(|number| number.to_string()).unwrap_or_default();
    let width = if number.is_empty() { 0.0 } else { c.width(TextStyle::Caption, &number) + 10.0 };
    c.text(TextStyle::Caption, &number, area, Align::Left, cx.theme.muted);
    let rest = Rect { x: area.x + width, w: area.w - width, ..area };
    c.marked_text(TextStyle::Detail, &line.text, &line.marks, rest, [cx.theme.muted, cx.theme.found]);
}

/// With the part that was looked for. File Explorer does not say either that something is a shortcut.
pub fn draw_name(c: &Canvas, style: TextStyle, row: &Row, area: Rect, cx: &Context) {
    let is_link = !row.is_dir && has_extension(&row.path, &["lnk"]);
    let end = row.name.len() - if is_link { ".lnk".len() } else { 0 };
    let name = row.name.get(..end).unwrap_or(&row.name);
    c.marked_text(style, name, &row.marks, area, [cx.theme.text, cx.theme.found]);
}

pub fn folder_of(lang: Lang, row: &Row) -> String {
    let folder = row.path.parent().unwrap_or(Path::new("")).to_string_lossy();
    if row.is_offline { format!("{} · {folder}", t(lang, Text::Offline)) } else { folder.into_owned() }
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
        let [field, ..] = self.fields(f, fonts, lang);
        Rect::new(field.x + 30.0, field.y + 6.0, field.w - 32.0 - ARROW, 20.0)
    }

    /// The box, the menu with conditions and the one with places.
    fn fields(&self, f: &Frame, fonts: &Fonts, lang: Lang) -> [Rect; 3] {
        let title = fonts.width(TextStyle::Title, t(lang, Text::Search));
        let conditions = widgets::drop_down_width(fonts, t(lang, Text::Conditions));
        let place = widgets::drop_down_width(fonts, &place_name(lang, &self.place)).min(220.0);
        fields(f, title, conditions, place)
    }
}

impl PageView for FindPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        draw_header(c, f, cx, Text::Search);
        let [field, conditions, place] = self.fields(f, c.fonts(), cx.lang);
        self.hits.add(field, Hit::Search);
        c.fill(field, 4.0, cx.theme.field);
        c.outline(field, 4.0, if self.typing { cx.theme.accent } else { cx.theme.edge });
        let icon = Rect::new(field.x + 10.0, field.y, 12.0, field.h);
        c.icon(TextStyle::Icon12, "\u{e721}", icon, cx.theme.muted);
        let arrow = Rect::new(field.right() - ARROW, field.y, ARROW, field.h);
        let hover = self.hits.add(arrow, Hit::Searches);
        let color = if hover { cx.theme.text } else { cx.theme.muted };
        c.icon(TextStyle::Icon12, "\u{e70d}", arrow, color);
        let hover = self.hits.add(conditions, Hit::Conditions);
        widgets::drop_down(c, cx.theme, conditions, t(cx.lang, Text::Conditions), hover);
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
                let is_far = |grabbed: &mut Grabbed| (x - grabbed.at.0).hypot(y - grabbed.at.1) > DRAG;
                if self.grabbed.take_if(is_far).is_some() {
                    // Windows would look for the others, and everything here would have to wait for that
                    let there = self.results.selected().filter(|row| !row.is_offline);
                    let paths: Vec<PathBuf> = there.map(|row| row.path.clone()).collect();
                    if !paths.is_empty() {
                        return Effect::Run(Command::DragFiles(paths));
                    }
                }
                let height = self.results.height();
                let dragged = self.results.scroll.drag(y - area.y, height, area.h);
                redraw_if(self.hits.moved(Some((x, y))) || dragged)
            }
            Mouse::Leave => redraw_if(self.hits.moved(None)),
            Mouse::Down(x, y) | Mouse::Double(x, y) => match self.hits.press(x, y) {
                Some(hit) => self.press(hit, (x, y), matches!(event, Mouse::Double(..)), f, cx),
                None => Effect::None,
            },
            Mouse::Right(x, y) => match self.hits.at(x, y) {
                Some(Hit::Row(place)) => {
                    let row = self.results.rows().get(place);
                    if !row.is_some_and(|row| self.results.is_selected(row)) {
                        self.results.select(place);
                    }
                    self.open_menu(Rect::new(x, y, 0.0, 0.0), cx)
                }
                _ => Effect::None,
            },
            Mouse::Lost => {
                self.results.scroll.release();
                (self.pressed, self.grabbed) = (None, None);
                Effect::Redraw
            }
            Mouse::Up => {
                self.results.scroll.release();
                if let Some(grabbed) = self.grabbed.take().filter(|grabbed| grabbed.selects)
                    && let Some(place) = self.results.place_of(&grabbed.path)
                {
                    self.results.select(place);
                }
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
        self.said = None;
        if self.results.key(key, cx.held.shift, rows_area(f.body).h) {
            let action = if key == ListKey::CtrlEnter { FileAction::Reveal } else { FileAction::Open };
            return self.run(action, cx);
        }
        Effect::Redraw
    }

    fn act(&mut self, action: FileAction, f: &Frame, cx: &mut Context) -> Effect {
        match action {
            FileAction::SelectAll => {
                self.results.select_all();
                Effect::Redraw
            }
            FileAction::Menu => {
                let area = rows_area(f.body);
                self.results.reveal(area.h);
                let y = area.y - self.results.scroll.offset;
                let y = self.results.position().map_or(area.y, |place| y + self.results.top(place));
                self.open_menu(Rect::new(columns(area)[1].x, y, 0.0, self.results.row()), cx)
            }
            FileAction::Searches => self.open_searches(cx),
            FileAction::Refresh => Effect::Run(Command::Find(Order::Visit)),
            _ => self.run(action, cx),
        }
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match menu {
            MenuId::Place => {
                let mut places = self.places(cx);
                match index.checked_sub(places.len()) {
                    None => self.choose(places.swap_remove(index), cx),
                    Some(0) => Effect::Run(Command::Pick(Pick::SearchIn)),
                    Some(1) => Effect::Run(Command::Pick(Pick::Outside)),
                    Some(_) => Effect::Run(Command::Find(Order::Visit)),
                }
            }
            MenuId::Searches => match self.offers(cx).into_iter().nth(index) {
                Some((offer, _)) => self.take(offer, cx),
                None => Effect::None,
            },
            MenuId::Conditions => match CONDITIONS.iter().copied().flatten().nth(index) {
                Some((Text::SyntaxHelp, _)) => {
                    self.has_help = true;
                    Effect::Redraw
                }
                Some((_, condition)) => self.add(condition, cx),
                None => Effect::None,
            },
            MenuId::Files => {
                let Some(action) = files::chosen(index, &self.asked) else { return Effect::None };
                self.run_asked(action, cx)
            }
            _ => Effect::None,
        }
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, cx: &mut Context) -> Effect {
        match pick {
            Pick::SearchIn => self.choose(Place::Folder(path), cx),
            Pick::Outside => {
                self.message =
                    add_outside(&mut cx.config.search, path).err().map(|why| t(cx.lang, why).into());
                Effect::Save
            }
            _ => Effect::None,
        }
    }

    fn answered(&mut self, prompt: Prompt, answer: String, cx: &mut Context) -> Effect {
        let action = match prompt {
            Prompt::OpenMany => FileAction::Open,
            Prompt::TerminalMany => FileAction::Terminal,
            Prompt::DeleteMany => FileAction::Delete,
            Prompt::FileName => return self.rename(&answer, cx.lang),
            Prompt::SearchName if answer.trim().is_empty() => return Effect::None,
            Prompt::SearchName => {
                cx.searches.save(Search { name: answer.trim().into(), ..self.current() });
                return Effect::SaveSearches;
            }
            _ => return Effect::None,
        };
        files::act(action, &self.asked, true, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::finder::{OutsideState, Reading};
    use crate::terminal::FoundTerminals;
    use crate::ui::page::Held;
    use crate::win::volume::Outside;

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
            hotkey_taken: false,
            index: &index,
            projects: &[r"E:\work".into()],
            searches: &mut Default::default(),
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
        page.load(page_of(names, round));
        page
    }

    fn page_of(names: &[&str], round: u32) -> Found {
        let row = |name: &&str| Row {
            path: format!(r"E:\{name}").into(),
            name: name.to_string(),
            is_dir: false,
            size: Some(1),
            time: 1,
            marks: vec![],
            is_offline: false,
            line: None,
        };
        let rows: Vec<Row> = names.iter().map(row).collect();
        Found { round, total: rows.len(), main: rows.len(), rows, reading: None }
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
            // the small window has looked for something else, and everywhere
            let Order::Ask(_, _, query, _) = page.start_over("x".into(), cx.projects) else { panic!() };
            assert_eq!(query, Query { text: "x".into(), ..Query::default() });
        });
    }

    #[test]
    fn places_without_a_journal_are_added_and_offered() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            assert!(matches!(page.chosen(MenuId::Place, 5, cx), Effect::Run(Command::Pick(Pick::Outside))));
            page.picked(Pick::Outside, r"\\nas\share".into(), cx);
            assert!(page.message.is_none() && cx.config.search.outside.len() == 1);
            page.picked(Pick::Outside, r"\\nas\share\a".into(), cx);
            assert!(page.message.is_some() && cx.config.search.outside.len() == 1);
            let state = |path: &str, bytes| OutsideState {
                place: Outside { path: path.into(), serial: 0 },
                top: path.into(),
                is_offline: true,
                bytes,
            };
            let outside = vec![state(r"\\nas\share", Some(5)), state(r"F:\", None)];
            cx.index = Box::leak(Box::new(IndexState { ready: vec!['C'], outside, ..IndexState::default() }));
            // the other one has no index yet
            let Effect::Run(Command::Menu { items, .. }) =
                page.press(Hit::Scope, (0.0, 0.0), false, &frame(), cx)
            else {
                panic!()
            };
            let labels: Vec<(&str, &str)> =
                items.iter().map(|item| (item.label.as_str(), item.keys)).collect();
            assert_eq!(labels[2], (r"\\nas\share", "离线"));
            assert_eq!((labels.len(), labels[6].1), (7, "F5"));
            let query = asked(page.chosen(MenuId::Place, 2, cx));
            assert_eq!(query.scope, Scope::Folders(vec![r"\\nas\share".into()]));
            assert_eq!(page.places(cx).len(), 4);
            assert!(matches!(page.chosen(MenuId::Place, 6, cx), Effect::Run(Command::Find(Order::Visit))));
        });
    }

    #[test]
    fn files_are_only_read_again_when_the_user_wants_that() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            assert!(page.ask_again(cx.projects).is_some());
            asked(page.set_query("content:x".into(), cx.projects));
            assert!(page.ask_again(cx.projects).is_some());
            let load = |page: &mut FindPage, all, is_over| {
                let round = page.results.round();
                let reading = Some(Reading { all, is_over, ..Reading::default() });
                page.load(Found { reading, ..page_of(&["a"], round) });
            };
            let can_export = |page: &FindPage, cx: &Context| {
                page.offers(cx).iter().any(|(offer, _)| *offer == Offer::Export)
            };
            // no file has been read yet
            load(&mut page, 0, false);
            assert!(page.ask_again(cx.projects).is_some());
            load(&mut page, 9, false);
            assert!(page.ask_again(cx.projects).is_none() && !can_export(&page, cx));
            // there may be none to read
            load(&mut page, 0, true);
            assert!(page.ask_again(cx.projects).is_none());
            load(&mut page, 9, true);
            assert!(page.ask_again(cx.projects).is_none() && can_export(&page, cx));
            // nor for what means nothing, or nothing else
            for same in ["content:x ", "content:x foo:", "content:x regex:(", "content:x dm:l", " content:x"]
            {
                let effect = page.set_query(same.into(), cx.projects);
                assert!(matches!(effect, Effect::Redraw), "{same}");
                assert_eq!(page.results.rows().len(), 1);
            }
            assert_eq!(asked(page.set_query("content:x y".into(), cx.projects)).text, "content:x y");
            assert_eq!(asked(page.set_query("content:x".into(), cx.projects)).text, "content:x");
            let visit = page.act(FileAction::Refresh, &frame(), cx);
            assert!(matches!(visit, Effect::Run(Command::Find(Order::Visit))));
        });
    }

    #[test]
    fn a_title_sorts_both_ways_and_then_no_longer() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            let mut press =
                |column| asked(page.press(Hit::Head(column), (0.0, 0.0), false, &frame(), cx)).sort;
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
            page.press(Hit::Row(3), (0.0, 0.0), false, &frame(), cx);
            let double = page.press(Hit::Row(3), (0.0, 0.0), true, &frame(), cx);
            assert_eq!(opened(double), [Path::new(r"E:\03")]);
            let shown = page.key(ListKey::CtrlEnter, &frame(), cx);
            assert!(matches!(shown, Effect::Run(Command::Reveal(path)) if path == Path::new(r"E:\03")));
        });
        with_context(Held { shift: true, ..Held::default() }, |cx| {
            page.press(Hit::Row(5), (0.0, 0.0), false, &frame(), cx);
            assert_eq!(opened(page.key(ListKey::Enter, &frame(), cx)).len(), 3);
            page.press(Hit::Row(18), (0.0, 0.0), false, &frame(), cx);
            // so many programs at once are hardly what somebody wants
            let asked = page.key(ListKey::Enter, &frame(), cx);
            let is_question = matches!(asked, Effect::Run(Command::Ask { prompt: Prompt::OpenMany, dialog }) if dialog.title.contains("16"));
            assert!(is_question);
            assert_eq!(opened(page.answered(Prompt::OpenMany, String::new(), cx)).len(), 16);
        });
    }

    #[test]
    fn a_file_that_takes_the_place_of_another_one_is_not_opened() {
        let mut page = page(&["a", "b"]);
        let draw = |page: &mut FindPage| {
            page.hits.clear();
            for i in 0..3 {
                page.hits.add(Rect::new(0.0, i as f32 * 10.0, 100.0, 10.0), Hit::Row(i));
            }
        };
        with_context(Held::default(), |cx| {
            draw(&mut page);
            page.mouse(Mouse::Down(5.0, 15.0), &frame(), cx);
            page.mouse(Mouse::Up, &frame(), cx);
            let found = page_of(&["new", "a", "b"], page.results.round());
            page.load(found);
            // the user still sees the rows as they were
            assert!(matches!(page.mouse(Mouse::Right(5.0, 15.0), &frame(), cx), Effect::None));
            draw(&mut page);
            assert!(opened(page.mouse(Mouse::Double(5.0, 15.0), &frame(), cx)).is_empty());
            let selected: Vec<_> = page.results.selected().map(|row| row.name.clone()).collect();
            assert_eq!(selected, ["a"]);
            let double = page.mouse(Mouse::Double(5.0, 15.0), &frame(), cx);
            assert_eq!(opened(double), [Path::new(r"E:\a")]);
        });
    }

    /// The files that a command is about.
    fn paths_of(effect: Effect) -> Vec<String> {
        let paths = match effect {
            Effect::Run(
                Command::OpenFiles(paths)
                | Command::CopyFiles(paths)
                | Command::DeleteFiles(paths)
                | Command::ShellMenu(_, paths)
                | Command::DragFiles(paths)
                | Command::AddEntries(paths, _)
                | Command::Open { dirs: paths, .. },
            ) => paths,
            Effect::Run(Command::Copy(text)) => text.split("\r\n").map(PathBuf::from).collect(),
            _ => vec![],
        };
        paths.iter().map(|path| path.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn everything_that_is_selected_is_meant() {
        use FileAction::*;
        let mut page = page(&["a", "b", "c"]);
        with_context(Held { ctrl: true, ..Held::default() }, |cx| {
            page.press(Hit::Row(2), (0.0, 0.0), false, &frame(), cx);
            for action in [Open, Copy, CopyPath, AddEntry, Properties, More] {
                assert_eq!(paths_of(page.act(action, &frame(), cx)), [r"E:\a", r"E:\c"], "{action:?}");
            }
            // they are in the same folder
            assert_eq!(paths_of(page.act(Terminal, &frame(), cx)), [r"E:\"]);
            let asked = page.act(Delete, &frame(), cx);
            assert!(matches!(asked, Effect::Run(Command::Ask { prompt: Prompt::DeleteMany, .. })));
            assert!(matches!(page.act(Rename, &frame(), cx), Effect::Redraw));
        });
        with_context(Held::default(), |cx| {
            page.results.select(1);
            assert_eq!(paths_of(page.act(Delete, &frame(), cx)), [r"E:\b"]);
            page.act(SelectAll, &frame(), cx);
            assert_eq!(paths_of(page.act(Copy, &frame(), cx)).len(), 3);
        });
    }

    #[test]
    fn a_menu_is_about_what_was_selected_when_it_was_opened() {
        let mut page = page(&["a", "b", "c"]);
        page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Row(1));
        with_context(Held::default(), |cx| {
            let menu = page.mouse(Mouse::Right(5.0, 5.0), &frame(), cx);
            let Effect::Run(Command::Menu { id: MenuId::Files, items, .. }) = menu else { panic!() };
            let delete = items.iter().position(|item| item.label == "删除").unwrap();
            // meanwhile somebody else has deleted it
            page.results.remove(&[r"E:\b".into()]);
            assert_eq!(paths_of(page.chosen(MenuId::Files, delete, cx)), [r"E:\b"]);

            page.results.select_all();
            page.results.scroll.offset = 0.0;
            page.act(FileAction::Delete, &frame(), cx);
            page.results.select(0);
            assert_eq!(paths_of(page.answered(Prompt::DeleteMany, String::new(), cx)), [r"E:\a", r"E:\c"]);
        });
    }

    #[test]
    fn it_says_what_was_done_and_how_things_are() {
        let mut page = page(&["a", "b"]);
        page.remove(&[]);
        assert_eq!(page.said, None);
        page.remove(&[r"E:\a".into()]);
        assert_eq!(page.said, Some(Said::Text(Text::Deleted)));
        with_context(Held::default(), |cx| page.key(ListKey::Down, &frame(), cx));
        assert_eq!(page.said, None);

        let mut index = IndexState { ready: vec!['C'], ..IndexState::default() };
        let words = |index: &IndexState| status(Lang::Zh, index).0;
        assert_eq!(words(&index), "索引已是最新");
        index.is_catching_up = true;
        assert_eq!(words(&index), "正在更新索引");
        index.unread = vec![('C', 5)];
        assert!(words(&index).starts_with("无法读取 C: 的变更"));
        index.is_outdated = true;
        assert!(matches!(status(Lang::Zh, &index), (_, Some((_, Remedy::Build)))));
        index.building = Some(("C:".into(), 7));
        assert!(matches!(status(Lang::Zh, &index), (_, Some((_, Remedy::Cancel)))));
    }

    #[test]
    fn a_file_gets_the_name_that_was_typed() {
        let mut page = page(&["a.tar.gz"]);
        with_context(Held::default(), |cx| {
            let asked = page.act(FileAction::Rename, &frame(), cx);
            let Effect::Run(Command::Ask { prompt: Prompt::FileName, dialog }) = asked else { panic!() };
            assert_eq!((dialog.input.as_deref(), dialog.input_end), (Some("a.tar.gz"), 3));
            let mut answer = |text: &str| match page.answered(Prompt::FileName, text.into(), cx) {
                Effect::Run(Command::RenameFile(path, name)) => {
                    assert_eq!(path, Path::new(r"E:\a.tar.gz"));
                    Some(name)
                }
                _ => None,
            };
            assert_eq!(answer("b.gz"), Some("b.gz".into()));
            assert_eq!(answer("a.tar.gz"), None);
            assert_eq!(answer(r"..\b"), None);
            assert!(page.message.is_some());
        });
    }

    #[test]
    fn several_files_are_dragged_by_one_of_them() {
        let mut page = page(&["a", "b", "c"]);
        for i in 0..3 {
            page.hits.add(Rect::new(0.0, i as f32 * 10.0, 100.0, 10.0), Hit::Row(i));
        }
        with_context(Held::default(), |cx| {
            let f = frame();
            page.results.select_all();
            page.mouse(Mouse::Down(5.0, 15.0), &f, cx);
            assert!(paths_of(page.mouse(Mouse::Move(7.0, 16.0), &f, cx)).is_empty());
            assert_eq!(paths_of(page.mouse(Mouse::Move(15.0, 15.0), &f, cx)).len(), 3);
            assert!(paths_of(page.mouse(Mouse::Move(25.0, 15.0), &f, cx)).is_empty());
            page.mouse(Mouse::Lost, &f, cx);
            assert_eq!(page.results.selected().count(), 3);
            // without moving it is a click on one of them
            page.mouse(Mouse::Down(5.0, 15.0), &f, cx);
            page.mouse(Mouse::Up, &f, cx);
            assert_eq!(page.results.selected().map(|row| row.name.as_str()).collect::<Vec<_>>(), ["b"]);
            // one that is not selected goes alone
            page.mouse(Mouse::Down(5.0, 25.0), &f, cx);
            assert_eq!(paths_of(page.mouse(Mouse::Move(5.0, 5.0), &f, cx)), [r"E:\c"]);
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
        let [field, conditions, place] =
            fields(&crate::ui::layout::frame(760.0, 480.0, false).with_rail(48), 60.0, 90.0, 220.0);
        assert!(field.w > 180.0 && field.right() < conditions.x && conditions.right() < place.x);
    }

    #[test]
    fn a_menu_adds_conditions_to_what_was_typed() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            let typed = |effect: Effect| match effect {
                Effect::Run(Command::FindTyped(Order::Ask(_, _, query, _))) => query.text,
                _ => panic!("nothing was asked"),
            };
            let all: Vec<&str> = CONDITIONS.iter().copied().flatten().map(|(_, what)| *what).collect();
            let place = |what: &str| all.iter().position(|other| *other == what).unwrap();
            page.set_query("orders ".into(), cx.projects);
            assert_eq!(typed(page.chosen(MenuId::Conditions, place("dm:today"), cx)), "orders dm:today");
            assert_eq!(typed(page.chosen(MenuId::Conditions, place("ext:"), cx)), "orders dm:today ext:");
            assert_eq!(page.query(), "orders dm:today ext:");
            // the last one explains all of them
            page.chosen(MenuId::Conditions, all.len() - 1, cx);
            assert!(page.has_help);
            assert_eq!(typed(page.click(Hit::Example(1), cx)), "a|b");
            assert!(!page.has_help);
            for text in all.iter().copied().chain(text::syntax(Lang::Zh).map(|(example, _)| example)) {
                assert_eq!(problem(text), None, "{text}");
            }
        });
    }

    #[test]
    fn the_list_stays_while_what_was_typed_makes_no_sense() {
        let mut page = page(&["a"]);
        with_context(Held::default(), |cx| {
            page.set_query("orders".into(), cx.projects);
            assert!(matches!(page.set_query("orders foo:".into(), cx.projects), Effect::Redraw));
            assert_eq!((page.searched.as_str(), page.query()), ("orders", "orders foo:"));
            assert_eq!(page.problem, Some(Problem::Unknown("foo".into())));
            // it must not be saved like that
            assert!(!page.offers(cx).iter().any(|(offer, _)| *offer == Offer::Save));
            page.set_query("orders size:>1".into(), cx.projects);
            assert_eq!((page.problem.as_ref(), page.searched.as_str()), (None, "orders size:>1"));
        });
    }

    #[test]
    fn searches_can_be_saved_and_used_again() {
        let mut page = FindPage::default();
        with_context(Held::default(), |cx| {
            let offers = |page: &FindPage, cx: &Context| {
                page.offers(cx).into_iter().map(|(offer, _)| offer).collect::<Vec<_>>()
            };
            assert_eq!(offers(&page, cx), [Offer::Nothing]);
            page.set_query("size:>1gb".into(), cx.projects);
            page.click(Hit::Kind(Kind::Video), cx);
            assert_eq!(offers(&page, cx), [Offer::Save, Offer::Export]);
            let effect = page.chosen(MenuId::Searches, 0, cx);
            assert!(matches!(effect, Effect::Run(Command::Ask { prompt: Prompt::SearchName, .. })));
            assert!(matches!(page.answered(Prompt::SearchName, "  ".into(), cx), Effect::None));
            page.answered(Prompt::SearchName, " 大视频 ".into(), cx);
            assert_eq!((cx.searches.saved.len(), cx.searches.saved[0].name.as_str()), (1, "大视频"));
            cx.searches.remember("orders");
            page.start_over(String::new(), cx.projects);
            let saved = Offer::Saved(cx.searches.saved[0].clone());
            let expected = [saved, Offer::Past("orders".into()), Offer::Manage, Offer::Forget];
            assert_eq!(offers(&page, cx), expected);
            page.chosen(MenuId::Searches, 1, cx);
            assert_eq!((page.query(), page.kind), ("orders", Kind::All));
            page.chosen(MenuId::Searches, 0, cx);
            assert_eq!((page.query(), page.kind), ("size:>1gb", Kind::Video));
            assert!(page.offers(cx)[0].1.checked);
            page.take(Offer::Forget, cx);
            assert!(cx.searches.history().is_empty() && cx.searches.saved.len() == 1);
        });
    }
}
