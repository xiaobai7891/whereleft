//! Making a workspace out of what is open right now, or changing one.

use std::collections::{HashMap, HashSet};

use super::app::Page;
use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect, columns};
use super::list::{self, ListKey, ListState, ROW};
use super::page::{Command, Context, Effect, Mouse, PageView, back_button, draw_sub_header};
use super::restore_page::ICON;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use super::worker::Desktop;
use crate::opening::windows_of;
use crate::text::{self, Lang, Text, t};
use crate::win::icon::Image;
use crate::workspace::{Item, Kind, Window, Workspace};

const HEADING: f32 = 36.0;
const NAME: f32 = 220.0;
/// Of the column that says where a window is.
const PLACE: f32 = 184.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Back,
    Name,
    Row(usize),
    Check(usize),
    Thumb,
    All,
    Save,
}

#[derive(Default)]
enum Purpose {
    #[default]
    New,
    /// Make this one like the desktop is now.
    Update(Workspace),
    /// Choose what of this one stays, whether it is open or not.
    Edit(Workspace),
}

struct Row {
    /// How many windows are in front of it.
    depth: usize,
    window: Window,
    /// Belongs to the workspace, but is not on the desktop.
    is_missing: bool,
}

#[derive(Debug, PartialEq)]
enum Line {
    Heading(Text),
    Row(usize),
}

#[derive(Default)]
pub struct WorkspacePage {
    purpose: Purpose,
    name: String,
    /// The text box lies on top of the name.
    pub is_naming: bool,
    is_loaded: bool,
    rows: Vec<Row>,
    /// Stay the same as long as the window is open.
    keys: Vec<String>,
    /// By `Item::key`.
    icons: HashMap<String, Image>,
    list: ListState,
    /// Row to scroll to with the next drawing.
    reveal: Option<usize>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    scroll: Scroll,
}

fn keys_of(rows: &[Row]) -> Vec<String> {
    let mut without_window: HashMap<String, usize> = HashMap::new();
    let mut key = |Window { id, item }: &Window| {
        if *id != 0 {
            return id.to_string();
        }
        // the same folder can be in there twice
        let count = without_window.entry(item.key()).or_default();
        *count += 1;
        format!("{} {count}", item.key())
    };
    rows.iter().map(|row| key(&row.window)).collect()
}

fn heading(kind: Kind) -> Text {
    match kind {
        Kind::Terminal => Text::Terminals,
        Kind::Program => Text::Programs,
        Kind::Folder => Text::Folders,
    }
}

fn name_field(f: &Frame) -> Rect {
    widgets::control(f.header, f.header.right() - MARGIN, NAME)
}

impl WorkspacePage {
    pub fn new(name: String) -> Self {
        Self { name, ..Self::default() }
    }

    pub fn update(workspace: Workspace) -> Self {
        Self { name: workspace.name.clone(), purpose: Purpose::Update(workspace), ..Self::default() }
    }

    pub fn edit(workspace: Workspace) -> Self {
        Self { name: workspace.name.clone(), purpose: Purpose::Edit(workspace), ..Self::default() }
    }

    /// What belongs to the workspace so far.
    pub fn saved(&self) -> &[Item] {
        match &self.purpose {
            Purpose::New => &[],
            Purpose::Update(workspace) | Purpose::Edit(workspace) => &workspace.items,
        }
    }

    /// It is about the windows there are at the moment.
    pub fn follows_desktop(&self) -> bool {
        !matches!(self.purpose, Purpose::Edit(_))
    }

    pub fn is_loaded(&self) -> bool {
        self.is_loaded
    }

    /// Those of the workspace that is to be updated, with what they belong to. The others are new to it.
    fn rows_for(&self, windows: Vec<Window>) -> Vec<(Row, bool)> {
        let saved = if self.follows_desktop() { self.saved() } else { &[] };
        let found = windows_of(saved, &windows);
        let is_hidden_one =
            |item: &Item| windows.iter().any(|window| window.id == 0 && window.item.key() == item.key());
        let closed = saved.iter().zip(&found).filter(|(item, id)| id.is_none() && !is_hidden_one(item));
        let closed = closed.map(|(item, _)| Window { id: 0, item: item.clone() }).collect::<Vec<_>>();
        let is_wanted = |window: &Window| match (&self.purpose, window.id) {
            // what only runs in the background is rarely wanted
            (Purpose::New, id) => id != 0,
            (Purpose::Edit(_), _) => true,
            (Purpose::Update(_), 0) => saved.iter().any(|item| item.key() == window.item.key()),
            (Purpose::Update(_), id) => found.contains(&Some(id)),
        };
        let wanted: Vec<bool> = windows.iter().map(is_wanted).collect();
        let open = windows.into_iter().zip(wanted).map(|(window, is_wanted)| (window, false, is_wanted));
        let rows = open.chain(closed.into_iter().map(|window| (window, true, true)));
        let row = |(depth, (window, is_missing, is_wanted))| (Row { depth, window, is_missing }, is_wanted);
        rows.enumerate().map(row).collect()
    }

    /// Windows may have come, gone and moved since the last time. The user's ticks stay.
    pub fn load(&mut self, desktop: Desktop) {
        let known: HashSet<String> = self.keys.drain(..).collect();
        let mut rows = self.rows_for(desktop.windows);
        rows.sort_by_cached_key(|(Row { window, depth, .. }, _)| {
            (window.item.kind, window.item.key(), *depth)
        });
        let (rows, wanted): (Vec<Row>, Vec<bool>) = rows.into_iter().unzip();
        (self.keys, self.rows) = (keys_of(&rows), rows);
        let new = self.keys.iter().zip(wanted).filter(|(key, is_wanted)| *is_wanted && !known.contains(*key));
        self.list.checked.extend(new.map(|(key, _)| key.clone()));
        self.list.checked.retain(|key| self.keys.contains(key));
        list::keep_current(&mut self.list, &self.keys);
        self.icons = desktop.icons;
        self.is_loaded = true;
        // rows may have moved: a click must not reach the row that used to be there
        self.hits.clear();
    }

    pub fn name_box(&self, f: &Frame) -> Option<Rect> {
        let field = name_field(f);
        self.is_naming.then(|| Rect::new(field.x + 10.0, field.y + 6.0, field.w - 20.0, 20.0))
    }

    /// The text box was left, with this text unless the user cancelled.
    pub fn named(&mut self, name: Option<String>) -> Effect {
        self.is_naming = false;
        if let Some(name) = name.map(|name| name.trim().to_string()).filter(|name| !name.is_empty()) {
            self.name = name;
        }
        Effect::Redraw
    }

    fn is_ticked(&self, i: usize) -> bool {
        self.list.checked.contains(&self.keys[i])
    }

    fn all_ticked(&self) -> bool {
        self.keys.iter().all(|key| self.list.checked.contains(key))
    }

    fn tick_all(&mut self) {
        self.list.checked =
            if self.all_ticked() { HashSet::new() } else { self.keys.iter().cloned().collect() };
    }

    fn save(&self) -> Effect {
        let mut rows: Vec<&Row> =
            (0..self.rows.len()).filter(|i| self.is_ticked(*i)).map(|i| &self.rows[i]).collect();
        if rows.is_empty() {
            return Effect::None;
        }
        rows.sort_by_key(|row| row.depth);
        let windows = rows.into_iter().map(|row| row.window.clone()).collect();
        let replaces = match &self.purpose {
            Purpose::New => None,
            Purpose::Update(workspace) | Purpose::Edit(workspace) => Some(workspace.id),
        };
        Effect::Run(Command::SaveWorkspace(replaces, self.name.clone(), windows))
    }

    /// Everything in the list from top to bottom. Only the vertical position and the height count.
    fn lines(&self) -> Vec<(Line, Rect)> {
        let mut lines: Vec<(Line, Rect)> = Vec::new();
        let mut add = |line, height| {
            let y = lines.last().map_or(0.0, |(_, area)| area.bottom());
            lines.push((line, Rect::new(0.0, y, 0.0, height)));
        };
        let mut group = None;
        for (i, row) in self.rows.iter().enumerate() {
            let kind = row.window.item.kind;
            if group != Some(kind) {
                add(Line::Heading(heading(kind)), HEADING);
                group = Some(kind);
            }
            add(Line::Row(i), ROW);
        }
        lines
    }

    fn content_height(&self) -> f32 {
        self.lines().last().map_or(0.0, |(_, area)| area.bottom())
    }

    fn draw_header(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let hover = self.hits.add(back_button(f), Hit::Back);
        let title = match self.purpose {
            Purpose::New => Text::SaveDesktop,
            Purpose::Update(_) => Text::UpdateWorkspace,
            Purpose::Edit(_) => Text::EditWorkspace,
        };
        draw_sub_header(c, f, cx, title, hover);
        let field = name_field(f);
        let hover = self.hits.add(field, Hit::Name);
        widgets::field(
            c,
            cx.theme,
            field,
            if self.is_naming { "" } else { &self.name },
            hover && !self.is_naming,
        );
        let label = t(cx.lang, Text::Name);
        let width = c.width(TextStyle::Body, label);
        let area = Rect::new(field.x - 10.0 - width, field.y, width, field.h);
        c.text(TextStyle::Body, label, area, Align::Left, cx.theme.muted);
    }

    fn draw_rows(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        let lines = self.lines();
        if let Some(i) = self.reveal.take()
            && let Some((_, place)) = lines.iter().find(|(line, _)| *line == Line::Row(i))
        {
            self.scroll.reveal(place.y, place.h, area.h);
        }
        self.scroll.by(0.0, self.content_height(), area.h);
        for (line, place) in lines {
            let place = Rect::new(area.x, area.y + place.y - self.scroll.offset, area.w, place.h);
            if place.bottom() <= area.y || place.y >= area.bottom() {
                continue;
            }
            match line {
                Line::Heading(name) => {
                    let area = Rect::new(place.x + 12.0, place.bottom() - 22.0, place.w - 24.0, 16.0);
                    c.text(TextStyle::Caption, t(cx.lang, name), area, Align::Left, cx.theme.muted);
                }
                Line::Row(i) => self.draw_row(c, i, place, area, cx),
            }
        }
    }

    fn draw_row(&mut self, c: &Canvas, i: usize, line: Rect, view: Rect, cx: &Context) {
        let hover = self.hits.add(line.clip(view), Hit::Row(i));
        let is_current = self.list.current.as_ref() == Some(&self.keys[i]);
        widgets::row_background(c, cx.theme, line, is_current, hover);

        let [check, name, path, last] = columns(line, PLACE);
        self.hits.add(check.clip(view), Hit::Check(i));
        widgets::checkbox(c, cx.theme, check, self.is_ticked(i), true);

        let row = &self.rows[i];
        let item = &row.window.item;
        let icon = Rect::new(name.x, name.y + (name.h - ICON) / 2.0, ICON, ICON);
        let glyph = match item.kind {
            Kind::Terminal => "\u{e756}",
            Kind::Program => "\u{ecaa}",
            Kind::Folder => "\u{e8b7}",
        };
        match self.icons.get(&item.key()) {
            Some(image) => c.image(image, icon),
            None => c.icon(TextStyle::Icon16, glyph, icon, cx.theme.muted),
        }
        let cell =
            |column: Rect, left: f32| Rect::new(column.x + left, column.y, column.w - 16.0 - left, column.h);
        c.text(TextStyle::Body, &item.name, cell(name, ICON + 10.0), Align::Left, cx.theme.text);
        let paths: Vec<_> = item.paths.iter().map(|path| path.to_string_lossy()).collect();
        let detail = paths.join(text::comma(cx.lang));
        c.text(TextStyle::Detail, &detail, cell(path, 0.0), Align::Left, cx.theme.muted);
        let place = place_text(cx.lang, row);
        c.text(TextStyle::Detail, &place, last, Align::Left, cx.theme.muted);
    }

    fn press(&mut self, hit: Hit, y: f32, double: bool, f: &Frame) -> Effect {
        match hit {
            Hit::Row(i) => self.list.current = Some(self.keys[i].clone()),
            Hit::Check(i) => {
                let key = self.keys[i].clone();
                list::toggle(&mut self.list, &key);
                self.list.current = Some(key);
            }
            Hit::Thumb => self.scroll.grab(y - f.body.y, self.content_height(), f.body.h),
            // the second half of a double click would undo what the first has done
            _ => {
                self.pressed = (!double).then_some(hit);
                return Effect::None;
            }
        }
        Effect::Redraw
    }

    fn click(&mut self, hit: Hit) -> Effect {
        match hit {
            Hit::Back => Effect::Run(Command::Go(Page::Launch)),
            Hit::Name => Effect::Run(Command::EditName(self.name.clone())),
            Hit::Save => self.save(),
            Hit::All => {
                self.tick_all();
                Effect::Redraw
            }
            Hit::Row(_) | Hit::Check(_) | Hit::Thumb => Effect::Redraw,
        }
    }
}

fn place_text(lang: Lang, row: &Row) -> String {
    let item = &row.window.item;
    match &item.place {
        _ if row.is_missing => t(lang, Text::NotOpen).into(),
        Some(place) => text::place(lang, place),
        None if item.kind == Kind::Program => t(lang, Text::InBackground).into(),
        None => t(lang, Text::Overview).into(),
    }
}

impl PageView for WorkspacePage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        self.draw_header(c, f, cx);
        if self.rows.is_empty() {
            if self.is_loaded {
                let line = f.body.center(f.body.w, 20.0);
                c.text(TextStyle::Body, t(cx.lang, Text::NoWindows), line, Align::Center, cx.theme.muted);
            }
        } else {
            c.clip(f.body, || self.draw_rows(c, f.body, cx));
            let content = self.content_height();
            widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
        }

        let Some(footer) = f.footer else { return };
        c.line(footer.x, footer.y, footer.w, cx.theme.line);
        if !self.rows.is_empty() {
            let label = t(cx.lang, if self.all_ticked() { Text::SelectNone } else { Text::SelectAll });
            let width = widgets::plain_button_width(c, label);
            let area = widgets::control(footer, footer.x + MARGIN + width, width);
            let hover = self.hits.add(area, Hit::All);
            widgets::plain_button(c, cx.theme, area, label, hover);
        }
        let count = self.list.checked.len();
        let label = text::counted(cx.lang, Text::Save, count);
        let area = widgets::control(footer, footer.right() - MARGIN, widgets::button_width(c, &label));
        if count > 0 {
            self.hits.add(area, Hit::Save);
        }
        widgets::button(c, cx.theme, area, &label, count > 0);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, _: &mut Context) -> Effect {
        match event {
            Mouse::Move(x, y) => {
                let dragged = self.scroll.drag(y - f.body.y, self.content_height(), f.body.h);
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
                Some(hit) => self.press(hit, y, matches!(event, Mouse::Double(..)), f),
                None => Effect::None,
            },
            Mouse::Right(..) => Effect::None,
            Mouse::Lost => {
                self.scroll.release();
                self.pressed = None;
                Effect::Redraw
            }
            Mouse::Up => {
                self.scroll.release();
                match self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit)) {
                    Some(hit) => self.click(hit),
                    None => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, self.content_height(), f.body.h);
                Effect::Redraw
            }
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, _: &mut Context) -> Effect {
        if key == ListKey::CtrlEnter {
            return self.save();
        }
        list::on_key(&mut self.list, &self.keys, (f.body.h / ROW) as usize, key);
        self.reveal = self.keys.iter().position(|key| Some(key) == self.list.current.as_ref());
        Effect::Redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{Place, Shape};

    fn window(id: isize, kind: Kind, path: &str) -> Window {
        Window { id, item: Item::new(kind, vec![path.into()]) }
    }

    fn desktop(windows: Vec<Window>) -> Desktop {
        Desktop { windows, ..Desktop::default() }
    }

    fn page() -> WorkspacePage {
        let mut page = WorkspacePage::new("Daily".into());
        page.load(desktop(vec![
            window(7, Kind::Program, r"D:\editor.exe"),
            window(8, Kind::Terminal, r"E:\b"),
            window(9, Kind::Terminal, r"E:\a"),
            window(0, Kind::Program, r"D:\chat.exe"),
        ]));
        page
    }

    /// The name and the windows, by their IDs.
    fn saved(effect: Effect) -> Option<(String, Vec<isize>)> {
        match effect {
            Effect::Run(Command::SaveWorkspace(_, name, windows)) => {
                Some((name, windows.iter().map(|window| window.id).collect()))
            }
            _ => None,
        }
    }

    #[test]
    fn everything_with_a_window_is_ticked_and_saved_in_its_order() {
        let page = page();
        let shown: Vec<_> = page.rows.iter().map(|row| row.window.item.name.as_str()).collect();
        assert_eq!(shown, ["a", "b", "chat", "editor"]);
        assert_eq!(saved(page.save()), Some(("Daily".into(), vec![7, 8, 9])));
    }

    #[test]
    fn ticks_stay_when_windows_come_and_go() {
        let mut page = page();
        list::toggle(&mut page.list, "8");
        page.load(desktop(vec![
            window(9, Kind::Terminal, r"E:\changed"),
            window(8, Kind::Terminal, r"E:\b"),
            window(10, Kind::Folder, r"E:\new"),
        ]));
        assert_eq!(saved(page.save()).unwrap().1, [9, 10]);
        // it is not remembered for later that a window was ticked that is gone
        assert_eq!(page.list.checked.len(), 2);
    }

    #[test]
    fn an_update_keeps_what_belongs_to_it_and_offers_the_rest() {
        let place = Some(Place { shape: Shape::Normal, area: [0, 0, 100, 100], screen: [0, 0, 900, 900] });
        let item = |kind, path: &str| Item { place, ..Item::new(kind, vec![path.into()]) };
        let items = vec![
            item(Kind::Terminal, r"E:\b"),
            item(Kind::Terminal, r"E:\closed"),
            item(Kind::Terminal, r"E:\closed"),
            Item::new(Kind::Program, vec![r"D:\chat.exe".into()]),
        ];
        let mut page = WorkspacePage::update(Workspace { id: 4, name: "Daily".into(), items: items.clone() });
        let windows = vec![
            window(7, Kind::Program, r"D:\editor.exe"),
            window(8, Kind::Terminal, r"E:\b"),
            window(9, Kind::Terminal, r"E:\b"),
            window(0, Kind::Program, r"D:\chat.exe"),
        ];
        page.load(desktop(windows.clone()));
        let missing: Vec<_> = page.rows.iter().map(|row| row.is_missing).collect();
        assert_eq!(missing, [false, false, true, true, false, false]);
        // the windows first and in their order, then what is not open
        assert_eq!(saved(page.save()).unwrap().1, [8, 0, 0, 0]);
        // one of the closed ones is not wanted any more, and stays like that
        list::toggle(&mut page.list, &page.keys[2].clone());
        page.load(desktop(windows));
        assert_eq!(saved(page.save()).unwrap().1, [8, 0, 0]);
        let Effect::Run(Command::SaveWorkspace(replaces, ..)) = page.save() else { panic!() };
        assert_eq!(replaces, Some(4));

        let mut page = WorkspacePage::edit(Workspace { id: 4, name: "Daily".into(), items: items.clone() });
        assert_eq!((page.saved(), page.follows_desktop()), (&items[..], false));
        page.load(desktop(items.into_iter().map(|item| Window { id: 0, item }).collect()));
        assert!(page.all_ticked() && page.keys.len() == 4 && !page.rows.iter().any(|row| row.is_missing));
    }

    #[test]
    fn all_or_none_and_nothing_is_not_saved() {
        let mut page = page();
        page.tick_all();
        assert_eq!(saved(page.save()).unwrap().1, [7, 8, 9, 0]);
        page.tick_all();
        assert_eq!(saved(page.save()), None);
    }

    #[test]
    fn an_empty_name_keeps_the_one_before() {
        let mut page = page();
        for (typed, expected) in [(Some(" "), "Daily"), (None, "Daily"), (Some(" Work "), "Work")] {
            page.is_naming = true;
            page.named(typed.map(String::from));
            assert_eq!((page.name.as_str(), page.is_naming), (expected, false));
        }
    }
}
