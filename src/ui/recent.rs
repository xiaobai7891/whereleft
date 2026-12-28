//! The "recent folders" page.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::app::Page;
use super::dialog::Dialog;
use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::isolator::Order;
use super::layout::{Frame, MARGIN, Rect, folder_columns};
use super::list::{self, ListAction, ListKey, ListState, ROW};
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, draw_header, draw_notice,
    new_environment,
};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use super::worker::{Check, Listing};
use crate::config::Config;
use crate::history::{DirEntry, path_key};
use crate::listing::{BATCHES, Batch, DirState, Filter, Sort, SortKey, format_when, visible_rows};
use crate::overview::Open;
use crate::terminal::{OpenMode, Terminal, choices};
use crate::text::{self, Lang, Text, t};
use crate::win::time;

/// The row of batches above the column titles.
const BATCH_BAR: f32 = 44.0;
const CHIP: f32 = 28.0;
const HEAD: f32 = 36.0;
const SEARCH_WIDTH: f32 = 262.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Search,
    Range,
    Sort(SortKey),
    /// Position on display.
    Row(usize),
    Check(usize),
    Star(usize),
    Note(usize),
    /// The terminals that are open in it already.
    Opened(usize),
    Thumb,
    Terminal,
    Isolation,
    Stop,
    Open,
    AddFolder,
    Batch(Batch),
}

#[derive(Default)]
pub struct RecentPage {
    loaded: bool,
    entries: Vec<DirEntry>,
    states: HashMap<String, DirState>,
    branches: HashMap<String, String>,
    /// The repositories that were made in an isolated terminal, by key.
    foreign: HashSet<String>,
    /// The terminals in each folder, by key.
    open: HashMap<String, Open>,
    /// The folder and the window that was gone to last.
    visited: Option<(String, isize)>,
    /// On how many of the last 30 days each folder was used, by key.
    days: HashMap<String, usize>,
    /// The keys of `Config::favorites`.
    favorites: HashSet<String>,
    /// What each of `BATCHES` would tick.
    picks: [Vec<String>; BATCHES.len()],
    /// The one that was clicked last.
    batch: Option<Batch>,
    /// Indexes into `entries`, and their keys.
    rows: Vec<usize>,
    keys: Vec<String>,
    list: ListState,
    query: String,
    /// Folders on their way to a terminal, by key. Asking for them again would open a second one.
    opening: HashSet<String>,
    /// The folder whose note is being edited, by key.
    editing: Option<String>,
    /// Why the last attempt to open something failed.
    pub message: Option<String>,
    /// Keys go to the search box rather than to the list.
    pub typing: bool,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    scroll: Scroll,
    right_clicked: Rect,
}

impl RecentPage {
    pub fn load(&mut self, listing: Listing, config: &Config) {
        self.loaded = true;
        self.entries = listing.entries;
        // folders still being checked keep what was known about them
        for key in listing.states.keys() {
            if !listing.branches.contains_key(key) {
                self.branches.remove(key);
            }
            self.foreign.remove(key);
        }
        self.foreign.extend(listing.foreign);
        self.states.extend(listing.states);
        self.branches.extend(listing.branches);
        self.days = listing.days;
        self.refresh(config);
    }

    pub fn set_state(&mut self, key: String, check: Check, config: &Config) {
        match check.branch {
            Some(branch) => self.branches.insert(key.clone(), branch),
            None => self.branches.remove(&key),
        };
        if check.is_foreign {
            self.foreign.insert(key.clone());
        } else {
            self.foreign.remove(&key);
        }
        self.states.insert(key, check.state);
        self.refresh(config);
    }

    /// Which folders have a terminal, by key.
    pub fn set_open(&mut self, open: HashMap<String, Open>) {
        self.open = open;
    }

    /// The first window of the folder, or the one after that when the user has just been there.
    fn next_window(&mut self, key: &str) -> Option<isize> {
        let windows = &self.open.get(key)?.windows;
        let last = self.visited.take().filter(|(folder, _)| folder == key).map(|(_, id)| id);
        let place = windows.iter().position(|id| Some(*id) == last).map_or(0, |i| (i + 1) % windows.len());
        let id = *windows.get(place)?;
        self.visited = Some((key.to_string(), id));
        Some(id)
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String, config: &Config) {
        if self.query != query {
            self.query = query;
            self.scroll.offset = 0.0;
            self.list.current = None;
            self.refresh(config);
        }
    }

    pub fn uncheck(&mut self, dirs: &[PathBuf]) {
        for dir in dirs {
            self.list.checked.remove(&path_key(dir));
        }
    }

    /// The answer to `Command::Open` is there, whatever came of it.
    pub fn opening_done(&mut self, asked: &[PathBuf]) {
        for dir in asked {
            self.opening.remove(&path_key(dir));
        }
    }

    pub fn select(&mut self, dir: &Path) {
        self.list.current = Some(path_key(dir));
    }

    fn refresh(&mut self, config: &Config) {
        self.favorites = config.favorites.iter().map(|dir| path_key(dir)).collect();
        let filter = Filter {
            query: &self.query,
            sort: config.sort,
            limit: (!config.show_all).then_some(20),
            hidden: &config.hidden_dirs,
            favorites: &self.favorites,
            notes: &config.notes,
        };
        self.rows = visible_rows(&self.entries, &self.states, &filter);
        let keys = self.rows.iter().map(|&i| path_key(&self.entries[i].path)).collect();
        if self.keys != keys {
            // a click must not reach the row that used to be there
            self.hits.clear();
            self.keys = keys;
        }
        let (states, hidden) = (&self.states, &config.hidden_dirs);
        self.list.checked.retain(|key| states.get(key) != Some(&DirState::Missing) && !hidden.contains(key));
        list::keep_current(&mut self.list, &self.keys);
        self.picks = self.find_picks(config);
    }

    /// The accounts of the environments in which the button would open terminals, empty for none.
    fn environments<'a>(&self, config: &'a Config) -> HashSet<&'a str> {
        let account = |key: String| config.isolated.get(&key).map_or("", String::as_str);
        list::to_open(&self.list, &self.keys).into_iter().map(account).collect()
    }

    fn isolation_label(&self, cx: &Context) -> String {
        let chosen = self.environments(cx.config);
        let name = match chosen.iter().next() {
            _ if chosen.len() > 1 => t(cx.lang, Text::Several),
            None | Some(&"") => t(cx.lang, Text::NoIsolation),
            Some(account) => match cx.isolation.find(account) {
                Some(environment) => &environment.name,
                None => t(cx.lang, Text::EnvironmentGone),
            },
        };
        text::isolation(cx.lang, name)
    }

    /// From now on, for everything the button would open.
    fn isolate(&self, account: Option<&str>, config: &mut Config) {
        for key in list::to_open(&self.list, &self.keys) {
            match account {
                Some(account) => config.isolated.insert(key, account.into()),
                None => config.isolated.remove(&key),
            };
        }
    }

    fn paths(&self, keys: &[String]) -> Vec<PathBuf> {
        let by_key: HashMap<String, &PathBuf> =
            self.entries.iter().map(|entry| (path_key(&entry.path), &entry.path)).collect();
        keys.iter().filter_map(|key| by_key.get(key).map(|path| path.to_path_buf())).collect()
    }

    fn current_path(&self) -> Option<PathBuf> {
        self.paths(self.list.current.as_slice()).pop()
    }

    fn open(&mut self, keys: &[String], terminal: Terminal, mode: OpenMode) -> Effect {
        self.message = None;
        let mut dirs = self.paths(keys);
        dirs.retain(|dir| self.opening.insert(path_key(dir)));
        if dirs.is_empty() { Effect::Redraw } else { Effect::Run(Command::Open { dirs, terminal, mode }) }
    }

    fn open_default(&mut self, keys: &[String], cx: &Context) -> Effect {
        self.open(keys, cx.config.terminal.clone(), cx.config.open_mode)
    }

    /// Ticks exactly what belongs to the batch, or nothing when that is what is ticked already.
    fn pick(&mut self, batch: Batch, config: &mut Config) -> Effect {
        let again = self.active_batch() == Some(batch);
        // time has passed since the list was made
        self.refresh(config);
        self.batch = (!again).then_some(batch);
        self.list.checked = if again { HashSet::new() } else { self.picks(batch).iter().cloned().collect() };
        if self.list.checked.iter().all(|key| self.keys.contains(key)) {
            return Effect::Redraw;
        }
        // some are older than the 20 on display: nothing gets ticked out of sight
        config.show_all = true;
        self.refresh(config);
        Effect::Save
    }

    /// The batch that was chosen, as long as the ticks have not been changed since.
    fn active_batch(&self) -> Option<Batch> {
        self.batch.filter(|batch| {
            let picks = self.picks(*batch);
            !picks.is_empty()
                && picks.len() == self.list.checked.len()
                && picks.iter().all(|key| self.list.checked.contains(key))
        })
    }

    fn picks(&self, batch: Batch) -> &[String] {
        BATCHES.iter().position(|other| *other == batch).map_or(&[], |i| &self.picks[i])
    }

    /// What each batch would tick: only folders that match the search and can be opened right now.
    fn find_picks(&self, config: &Config) -> [Vec<String>; BATCHES.len()] {
        let filter = Filter {
            query: &self.query,
            sort: config.sort,
            limit: None,
            hidden: &config.hidden_dirs,
            favorites: &self.favorites,
            notes: &config.notes,
        };
        let shown: HashSet<usize> = self.rows.iter().copied().collect();
        let now_ms = time::now_ms();
        let mut picks: [Vec<String>; BATCHES.len()] = Default::default();
        for i in visible_rows(&self.entries, &self.states, &filter) {
            let entry = &self.entries[i];
            let key = path_key(&entry.path);
            if matches!(self.states.get(&key), Some(DirState::Offline | DirState::NoAccess)) {
                continue;
            }
            let days = self.days.get(&key).copied().unwrap_or(0);
            for (batch, picks) in BATCHES.iter().zip(&mut picks) {
                let on_display = *batch != Batch::All || shown.contains(&i);
                let favorite = self.favorites.contains(&key);
                if on_display && batch.includes(favorite, entry.last_used_ms, days, now_ms) {
                    picks.push(key.clone());
                }
            }
        }
        picks
    }

    fn toggle_favorite(&mut self, key: &str, config: &mut Config) -> Effect {
        if self.favorites.contains(key) {
            config.favorites.retain(|dir| path_key(dir) != key);
        } else {
            config.favorites.extend(self.paths(&[key.to_string()]));
        }
        self.refresh(config);
        Effect::Save
    }

    /// The text box counts as the editor of this folder's note from now on, so it must have its text already.
    pub fn start_note(&mut self, key: &str, f: &Frame) {
        self.editing = Some(key.to_string());
        if let Some(i) = self.edited_row() {
            self.scroll.reveal(i as f32 * ROW, ROW, rows_area(f.body).h);
        }
    }

    /// The text box was left, with this text unless the user cancelled.
    pub fn note_done(&mut self, text: Option<String>, config: &mut Config) -> Effect {
        let Some(key) = self.editing.take() else { return Effect::None };
        let before = config.notes.get(&key).map_or("", String::as_str);
        let Some(text) = text.map(|text| text.trim().to_string()).filter(|text| text != before) else {
            return Effect::Redraw;
        };
        if text.is_empty() {
            config.notes.remove(&key);
        } else {
            config.notes.insert(key, text);
        }
        // the search looks into the notes
        self.refresh(config);
        Effect::Save
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    fn edited_row(&self) -> Option<usize> {
        self.keys.iter().position(|key| Some(key) == self.editing.as_ref())
    }

    /// Where the text box for the note goes; `None` when its row is not entirely in sight.
    pub fn note_box(&self, f: &Frame) -> Option<Rect> {
        let area = rows_area(f.body);
        let y = area.y + self.edited_row()? as f32 * ROW - self.scroll.offset;
        let line = Rect::new(area.x, y, area.w, ROW);
        let field = note_field(folder_columns(line)[3]);
        // half a pixel of tolerance for rounding
        let in_sight = line.y > area.y - 0.5 && line.bottom() < area.bottom() + 0.5;
        in_sight.then(|| Rect::new(field.x + 8.0, field.y + 6.0, field.w - 16.0, 20.0))
    }

    fn content_height(&self) -> f32 {
        self.rows.len() as f32 * ROW
    }

    fn click(&mut self, hit: Hit, cx: &mut Context) -> Effect {
        match hit {
            Hit::Open => {
                let keys = list::to_open(&self.list, &self.keys);
                self.open_default(&keys, cx)
            }
            Hit::AddFolder => Effect::Run(Command::Pick(Pick::Folder)),
            Hit::Stop => Effect::Run(Command::StopIsolating),
            Hit::Batch(batch) => self.pick(batch, cx.config),
            _ => Effect::None,
        }
    }

    fn press(&mut self, hit: Hit, y: f32, double: bool, f: &Frame, cx: &mut Context) -> Effect {
        match hit {
            Hit::Search => Effect::Run(Command::FocusSearch),
            Hit::Range => {
                let items = vec![
                    MenuItem::new(t(cx.lang, Text::Last20), !cx.config.show_all),
                    MenuItem::new(t(cx.lang, Text::All), cx.config.show_all),
                ];
                self.menu(MenuId::Range, hit, items)
            }
            Hit::Terminal => {
                let items = choices(cx.found, &cx.config.terminal)
                    .iter()
                    .map(|(terminal, mode)| {
                        let chosen = *terminal == cx.config.terminal
                            && (*mode == cx.config.open_mode
                                || !matches!(terminal, Terminal::WindowsTerminal { .. }));
                        MenuItem::new(text::terminal_and_mode(cx.lang, terminal, *mode), chosen)
                    })
                    .collect();
                self.menu(MenuId::Terminal, hit, items)
            }
            Hit::Isolation => {
                let chosen = self.environments(cx.config);
                let is_only = |account: &str| chosen.len() == 1 && chosen.contains(account);
                let environments = cx.isolation.environments.iter();
                let mut items = vec![MenuItem::new(t(cx.lang, Text::NoIsolation), is_only(""))];
                items.extend(environments.map(|other| MenuItem::new(&other.name, is_only(&other.account))));
                let more = [Text::NewEnvironment, Text::ManageEnvironments];
                items.extend(more.map(|label| MenuItem::new(t(cx.lang, label), false)));
                self.menu(MenuId::Isolation, hit, items)
            }
            Hit::Sort(key) => {
                let sort = &mut cx.config.sort;
                *sort = if sort.key == key {
                    Sort { key, descending: !sort.descending }
                } else {
                    Sort { key, descending: key == SortKey::LastUsed }
                };
                self.scroll.offset = 0.0;
                self.refresh(cx.config);
                Effect::Save
            }
            Hit::Row(i) => {
                self.list.current = Some(self.keys[i].clone());
                if double {
                    let keys = [self.keys[i].clone()];
                    self.open_default(&keys, cx)
                } else {
                    Effect::Redraw
                }
            }
            Hit::Check(i) => {
                let key = self.keys[i].clone();
                list::toggle(&mut self.list, &key);
                self.list.current = Some(key);
                Effect::Redraw
            }
            // the row moves away, and a second click would hit the one that took its place
            Hit::Star(_) if double => Effect::None,
            Hit::Star(i) => {
                let key = self.keys[i].clone();
                self.toggle_favorite(&key, cx.config)
            }
            Hit::Note(i) => {
                let key = self.keys[i].clone();
                self.list.current = Some(key.clone());
                Effect::Run(Command::EditNote(key))
            }
            // the first click has gone there
            Hit::Opened(_) if double => Effect::None,
            Hit::Opened(i) => {
                let key = self.keys[i].clone();
                self.list.current = Some(key.clone());
                self.next_window(&key).map_or(Effect::Redraw, |id| Effect::Run(Command::SwitchTo(id)))
            }
            Hit::Thumb => {
                let area = rows_area(f.body);
                self.scroll.grab(y - area.y, self.content_height(), area.h);
                Effect::Redraw
            }
            // a double click opens once
            Hit::Open | Hit::AddFolder | Hit::Batch(_) | Hit::Stop => {
                self.pressed = (!double).then_some(hit);
                Effect::None
            }
        }
    }

    fn menu(&self, id: MenuId, below: Hit, items: Vec<MenuItem>) -> Effect {
        match self.hits.area(below) {
            Some(anchor) => Effect::Run(Command::Menu { id, anchor, items }),
            None => Effect::None,
        }
    }

    fn draw_batches(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        const GAP: f32 = 8.0;
        let name = |batch| match batch {
            Batch::Favorite => Text::Favorites,
            Batch::Hour => Text::LastHour,
            Batch::Day => Text::LastDay,
            Batch::Week => Text::LastWeek,
            Batch::Frequent => Text::Frequent,
            Batch::All => Text::All,
        };
        let active = self.active_batch();
        let label = t(cx.lang, Text::Select);
        let place = Rect::new(area.x + 12.0, area.y, c.width(TextStyle::Caption, label), area.h);
        c.text(TextStyle::Caption, label, place, Align::Left, cx.theme.muted);
        let mut x = place.right() + 12.0;
        for (i, batch) in BATCHES.into_iter().enumerate() {
            let label = t(cx.lang, name(batch));
            let width = widgets::chip_width(c, label);
            let chip = Rect::new(x, area.y + (area.h - CHIP) / 2.0, width, CHIP);
            let enabled = !self.picks[i].is_empty();
            let hover = enabled && self.hits.add(chip, Hit::Batch(batch));
            widgets::chip(c, cx.theme, chip, label, hover, active == Some(batch), enabled);
            x = chip.right() + GAP;
        }
    }

    fn draw_head(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        let [_, _, name, note, path, last] = folder_columns(area);
        c.text(TextStyle::Caption, t(cx.lang, Text::Note), note, Align::Left, cx.theme.muted);
        for (column, key, label) in [
            (name, SortKey::Name, Text::Name),
            (path, SortKey::Path, Text::Path),
            (last, SortKey::LastUsed, Text::LastUsed),
        ] {
            let hover = self.hits.add(column, Hit::Sort(key));
            let label = t(cx.lang, label);
            let color = if hover { cx.theme.text } else { cx.theme.muted };
            c.text(TextStyle::Caption, label, column, Align::Left, color);
            if cx.config.sort.key == key {
                let arrow =
                    Rect::new(column.x + c.width(TextStyle::Caption, label) + 6.0, column.y, 8.0, column.h);
                let glyph = if cx.config.sort.descending { "\u{e70d}" } else { "\u{e70e}" };
                c.icon(TextStyle::Icon8, glyph, arrow, cx.theme.text);
            }
        }
    }

    fn draw_rows(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        self.scroll.by(0.0, self.content_height(), area.h);
        let now_ms = time::now_ms();
        let now = time::local(now_ms);
        let first = (self.scroll.offset / ROW) as usize;
        for (i, &row) in self.rows.iter().enumerate().skip(first) {
            let y = area.y + i as f32 * ROW - self.scroll.offset;
            if y >= area.bottom() {
                break;
            }
            let line = Rect::new(area.x, y, area.w, ROW);
            let key = &self.keys[i];
            let row_hover = self.hits.add(line.clip(area), Hit::Row(i));
            let current = self.list.current.as_ref() == Some(key);
            widgets::row_background(c, cx.theme, line, current, row_hover);

            let favorite = self.favorites.contains(key);
            if !favorite && i > 0 && self.favorites.contains(&self.keys[i - 1]) {
                c.line(line.x, line.y, line.w, cx.theme.line);
            }

            let [check, star, name, note, path, last] = folder_columns(line);
            self.hits.add(check.clip(area), Hit::Check(i));
            widgets::checkbox(c, cx.theme, check, self.list.checked.contains(key), true);
            let hover = self.hits.add(star.clip(area), Hit::Star(i));
            widgets::star(c, cx.theme, star, favorite, hover, current || row_hover);

            let entry = &self.entries[row];
            let state = self.states.get(key).copied().unwrap_or(DirState::Unknown);
            let (color, when) = match state {
                DirState::Offline => (cx.theme.muted, t(cx.lang, Text::Offline).to_string()),
                DirState::NoAccess => (cx.theme.muted, t(cx.lang, Text::NoAccess).to_string()),
                _ => {
                    let when = entry.last_used_ms.map_or_else(String::new, |then| {
                        text::when(cx.lang, format_when(time::local(then), now, now_ms - then))
                    });
                    (cx.theme.text, when)
                }
            };
            let rows = area;
            let cell = |column: Rect| Rect::new(column.x, column.y, column.w - 16.0, column.h);
            c.text(TextStyle::Body, &entry.name, cell(name), Align::Left, color);
            let mut place = cell(path);
            if cx.config.isolated.contains_key(key) {
                let label = t(cx.lang, Text::Isolated);
                let area = Rect::new(place.x, place.y, c.width(TextStyle::Detail, label), place.h);
                c.text(TextStyle::Detail, label, area, Align::Left, cx.theme.text);
                let gap = Rect::new(area.right(), place.y, 12.0, place.h);
                if self.open.contains_key(key) {
                    c.text(TextStyle::Detail, "·", gap, Align::Center, cx.theme.text);
                }
                place = Rect::new(gap.right(), place.y, (place.w - area.w - gap.w).max(0.0), place.h);
            }
            if let Some(open) = self.open.get(key) {
                let (label, count, color) = match open.waiting {
                    0 => (Text::AlreadyOpen, open.windows.len(), cx.theme.text),
                    waiting => (Text::Waiting, waiting, cx.theme.wait),
                };
                let label = text::counted(cx.lang, label, count);
                let width = c.width(TextStyle::Detail, &label);
                let area = Rect::new(place.x, place.y, width, place.h);
                c.text(TextStyle::Detail, &label, area, Align::Left, color);
                if self.hits.add(area.clip(rows), Hit::Opened(i)) {
                    c.line(area.x, area.y + area.h / 2.0 + 9.0, width, color);
                }
                place = Rect::new(area.right() + 12.0, place.y, (place.w - width - 12.0).max(0.0), place.h);
            }
            let mut branch = self.branches.get(key).map(|branch| format!(" · {branch}")).unwrap_or_default();
            if self.foreign.contains(key) {
                branch += &format!(" · {}", t(cx.lang, Text::ForeignRepository));
            }
            let full = entry.path.to_string_lossy();
            // the end of a long path gives way to the branch
            let end = c.width(TextStyle::Detail, &branch).min(place.w / 2.0);
            let shown = c.width(TextStyle::Detail, &full).min(place.w - end);
            for (words, x, w) in [(&*full, place.x, shown), (&branch, place.x + shown, end)] {
                c.text(
                    TextStyle::Detail,
                    words,
                    Rect::new(x, place.y, w, place.h),
                    Align::Left,
                    cx.theme.muted,
                );
            }
            c.text(TextStyle::Detail, &when, last, Align::Left, cx.theme.muted);

            let field = note_field(note);
            let hover = self.hits.add(field.clip(area), Hit::Note(i));
            if self.editing.as_ref() == Some(key) {
                c.fill(field, 4.0, cx.theme.field);
                c.outline(field, 4.0, cx.theme.accent);
                continue;
            }
            if hover {
                c.outline(field, 4.0, cx.theme.edge);
            }
            match cx.config.notes.get(key) {
                Some(text) => c.text(TextStyle::Detail, text, cell(note), Align::Left, color),
                None if hover => {
                    let pencil = Rect::new(note.x, note.y, 12.0, note.h);
                    c.icon(TextStyle::Icon12, "\u{e70f}", pencil, cx.theme.muted);
                }
                None => {}
            }
        }
    }

    fn draw_empty(&mut self, c: &Canvas, body: Rect, cx: &Context) {
        let message = if self.query.trim().is_empty() { Text::NothingYet } else { Text::NoMatch };
        let line = body.center(body.w, 20.0);
        c.text(TextStyle::Body, t(cx.lang, message), line, Align::Center, cx.theme.muted);
        if message == Text::NothingYet {
            let label = t(cx.lang, Text::AddFolder);
            let button =
                Rect { y: line.bottom() + 16.0, ..body.center(widgets::plain_button_width(c, label), 32.0) };
            let hover = self.hits.add(button, Hit::AddFolder);
            widgets::plain_button(c, cx.theme, button, label, hover);
        }
    }
}

/// The frame around a note, so that the text inside lines up with the column.
fn note_field(column: Rect) -> Rect {
    Rect::new(column.x - 8.0, column.y + 4.0, column.w - 4.0, column.h - 8.0)
}

/// The part of the body below the batches and the column titles.
fn rows_area(body: Rect) -> Rect {
    let top = BATCH_BAR + HEAD;
    Rect::new(body.x, body.y + top, body.w, body.h - top)
}

/// Where the text box inside the search field goes.
pub fn search_box(f: &Frame, range_width: f32) -> Rect {
    let field = search_field(f, range_width);
    Rect::new(field.x + 30.0, field.y + 6.0, field.w - 40.0, 20.0)
}

fn search_field(f: &Frame, range_width: f32) -> Rect {
    widgets::control(f.header, f.header.right() - MARGIN - range_width - 8.0, SEARCH_WIDTH)
}

/// The range drop-down does not change its width with the choice, or the search field would move.
pub fn range_width(fonts: &Fonts, lang: Lang) -> f32 {
    let width = |label| widgets::drop_down_width(fonts, label);
    width(t(lang, Text::Last20)).max(width(t(lang, Text::All)))
}

impl PageView for RecentPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        draw_header(c, f, cx, Text::Recent);

        let width = range_width(c.fonts(), cx.lang);
        let range = widgets::control(f.header, f.header.right() - MARGIN, width);
        let hover = self.hits.add(range, Hit::Range);
        let label = if cx.config.show_all { Text::All } else { Text::Last20 };
        widgets::drop_down(c, cx.theme, range, t(cx.lang, label), hover);

        let field = search_field(f, width);
        self.hits.add(field, Hit::Search);
        c.fill(field, 4.0, cx.theme.field);
        c.outline(field, 4.0, if self.typing { cx.theme.accent } else { cx.theme.edge });
        c.icon(
            TextStyle::Icon12,
            "\u{e721}",
            Rect::new(field.x + 10.0, field.y, 12.0, field.h),
            cx.theme.muted,
        );

        if self.rows.is_empty() {
            if self.loaded {
                self.draw_empty(c, f.body, cx);
            }
        } else {
            let area = rows_area(f.body);
            self.draw_batches(c, Rect::new(f.body.x, f.body.y, f.body.w, BATCH_BAR), cx);
            self.draw_head(c, Rect::new(f.body.x, f.body.y + BATCH_BAR, f.body.w, HEAD), cx);
            c.clip(area, || self.draw_rows(c, area, cx));
            let content = self.content_height();
            widgets::scroll_bar(c, cx.theme, area, &self.scroll, content, &mut self.hits, Hit::Thumb);
        }

        let Some(footer) = f.footer else { return };
        c.line(footer.x, footer.y, footer.w, cx.theme.line);
        let label = text::terminal_and_mode(cx.lang, &cx.config.terminal, cx.config.open_mode);
        let width = widgets::drop_down_width(c.fonts(), &label);
        let terminal = widgets::control(footer, footer.x + MARGIN + width, width);
        let hover = self.hits.add(terminal, Hit::Terminal);
        widgets::drop_down(c, cx.theme, terminal, &label, hover);

        let chosen = self.environments(cx.config);
        let is_isolated = !chosen.is_empty() && !chosen.contains("");
        let label = if is_isolated { Text::OpenIsolated } else { Text::OpenTerminal };
        let label = text::counted(cx.lang, label, self.list.checked.len());
        let open = widgets::control(footer, footer.right() - MARGIN, widgets::button_width(c, &label));
        let enabled = !self.list.checked.is_empty() || !self.rows.is_empty();
        if enabled {
            self.hits.add(open, Hit::Open);
        }
        widgets::button(c, cx.theme, open, &label, enabled);

        let label = self.isolation_label(cx);
        let left = terminal.right() + 8.0;
        let width = widgets::drop_down_width(c.fonts(), &label).min(open.x - 16.0 - left);
        let isolation = widgets::control(footer, left + width, width);
        let hover = self.hits.add(isolation, Hit::Isolation);
        widgets::drop_down(c, cx.theme, isolation, &label, hover);
        draw_notice(c, f, cx, self.message.as_deref(), &mut self.hits, Hit::Stop);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let view = rows_area(f.body).h;
        match event {
            Mouse::Move(x, y) => {
                let dragged = self.scroll.drag(y - rows_area(f.body).y, self.content_height(), view);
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
                Some(hit) => self.press(hit, y, matches!(event, Mouse::Double(..)), f, cx),
                None => Effect::None,
            },
            Mouse::Right(x, y) => match self.hits.at(x, y) {
                Some(Hit::Row(i) | Hit::Check(i) | Hit::Star(i) | Hit::Note(i) | Hit::Opened(i)) => {
                    let favorite = self.favorites.contains(&self.keys[i]);
                    self.list.current = Some(self.keys[i].clone());
                    self.right_clicked = Rect::new(x, y, 0.0, 0.0);
                    let mut labels = vec![
                        Text::OpenWith,
                        if favorite { Text::RemoveFavorite } else { Text::AddFavorite },
                        Text::EditNote,
                        Text::ShowInExplorer,
                        Text::CopyPath,
                        Text::HideFromList,
                    ];
                    labels.extend(self.foreign.contains(&self.keys[i]).then_some(Text::TakeOver));
                    let items = labels.iter().map(|label| MenuItem::new(t(cx.lang, *label), false)).collect();
                    let anchor = self.right_clicked;
                    Effect::Run(Command::Menu { id: MenuId::Row, anchor, items })
                }
                _ => Effect::None,
            },
            Mouse::Lost => {
                self.scroll.release();
                self.pressed = None;
                Effect::Redraw
            }
            Mouse::Up => {
                self.scroll.release();
                let released_on = self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit));
                match released_on {
                    Some(hit) => self.click(hit, cx),
                    None => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, self.content_height(), view);
                Effect::Redraw
            }
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, cx: &mut Context) -> Effect {
        let view = rows_area(f.body).h;
        match list::on_key(&mut self.list, &self.keys, (view / ROW) as usize, key) {
            ListAction::Open(keys) => self.open_default(&keys, cx),
            ListAction::None => {
                if let Some(i) = self.keys.iter().position(|key| Some(key) == self.list.current.as_ref()) {
                    self.scroll.reveal(i as f32 * ROW, ROW, view);
                }
                Effect::Redraw
            }
        }
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match menu {
            MenuId::Range => {
                cx.config.show_all = index == 1;
                self.scroll.offset = 0.0;
                self.refresh(cx.config);
                Effect::Save
            }
            MenuId::Terminal => {
                let mut choices = choices(cx.found, &cx.config.terminal);
                (cx.config.terminal, cx.config.open_mode) = choices.swap_remove(index);
                self.message = None;
                Effect::Save
            }
            MenuId::Isolation => {
                self.message = None;
                let environments = &cx.isolation.environments;
                match index.checked_sub(1).map(|i| (i, environments.get(i))) {
                    None => self.isolate(None, cx.config),
                    Some((_, Some(environment))) => self.isolate(Some(&environment.account), cx.config),
                    Some((i, None)) if i == environments.len() => return new_environment(cx),
                    Some(_) => return Effect::Run(Command::Go(Page::Isolation)),
                }
                Effect::Save
            }
            MenuId::Row => {
                let Some(path) = self.current_path() else { return Effect::None };
                match index {
                    0 => {
                        let items = choices(cx.found, &cx.config.terminal)
                            .iter()
                            .map(|(terminal, mode)| {
                                MenuItem::new(text::terminal_and_mode(cx.lang, terminal, *mode), false)
                            })
                            .collect();
                        Effect::Run(Command::Menu {
                            id: MenuId::RowTerminal,
                            anchor: self.right_clicked,
                            items,
                        })
                    }
                    1 => self.toggle_favorite(&path_key(&path), cx.config),
                    2 => Effect::Run(Command::EditNote(path_key(&path))),
                    3 => Effect::Run(Command::ShowFolder(path)),
                    4 => Effect::Run(Command::Copy(path.to_string_lossy().into_owned())),
                    5 => {
                        cx.config.hidden_dirs.insert(path_key(&path));
                        self.refresh(cx.config);
                        Effect::Save
                    }
                    _ => {
                        let why = [Text::AskTakeOverWhat, Text::AskTakeOverRisk];
                        let dialog = Dialog {
                            title: t(cx.lang, Text::TakeOver).into(),
                            text: why.map(|line| t(cx.lang, line).to_string()).into(),
                            ok: t(cx.lang, Text::Change).into(),
                            cancel: Some(t(cx.lang, Text::Cancel).into()),
                            ..Dialog::default()
                        };
                        Effect::Run(Command::Ask { prompt: Prompt::TakeOver, dialog })
                    }
                }
            }
            MenuId::RowTerminal => {
                let (terminal, mode) = choices(cx.found, &cx.config.terminal).swap_remove(index);
                let keys: Vec<String> = self.list.current.iter().cloned().collect();
                self.open(&keys, terminal, mode)
            }
            _ => Effect::None,
        }
    }

    fn answered(&mut self, prompt: Prompt, answer: String, _: &mut Context) -> Effect {
        let name = answer.trim();
        if prompt == Prompt::TakeOver {
            let dir = self.current_path();
            return dir.map_or(Effect::None, |dir| Effect::Run(Command::Isolate(Order::TakeOver(dir))));
        }
        if prompt != Prompt::NewEnvironment || name.is_empty() {
            return Effect::None;
        }
        let dirs = self.paths(&list::to_open(&self.list, &self.keys));
        Effect::Run(Command::Isolate(Order::Create(name.into(), dirs)))
    }
}

/// Can take many seconds for a network path, so never call it on the window's thread.
pub fn check_dir(path: &Path) -> DirState {
    let root = path.ancestors().last().unwrap_or(path);
    match std::fs::metadata(path) {
        Ok(found) if found.is_dir() => DirState::Exists,
        Ok(_) => DirState::Missing,
        Err(error) if error.kind() == ErrorKind::PermissionDenied => DirState::NoAccess,
        // only trust "not found" while the drive or share itself is there
        Err(error) if error.kind() == ErrorKind::NotFound && root.exists() => DirState::Missing,
        Err(_) => DirState::Offline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::FoundTerminals;

    #[test]
    fn check_dir_tells_missing_from_offline() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check_dir(dir.path()), DirState::Exists);
        assert_eq!(check_dir(&dir.path().join("gone").join("deeper")), DirState::Missing);
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert_eq!(check_dir(&file), DirState::Missing);

        let absent = ('A'..='Z').rev().map(|c| format!(r"{c}:\")).find(|root| !Path::new(root).exists());
        let absent = Path::new(&absent.expect("a free drive letter")).join("project");
        assert_eq!(check_dir(&absent), DirState::Offline);
    }

    fn page(names: &[&str], config: &Config) -> RecentPage {
        // newest first
        let entries = names.iter().enumerate().map(|(i, name)| DirEntry {
            path: format!(r"E:\{name}").into(),
            name: name.to_string(),
            last_used_ms: Some(100 - i as i64),
        });
        let mut page = RecentPage::default();
        page.load(
            Listing {
                round: 1,
                entries: entries.collect(),
                states: HashMap::new(),
                branches: HashMap::new(),
                foreign: HashSet::new(),
                days: HashMap::new(),
                files: vec![],
                found: Default::default(),
            },
            config,
        );
        page
    }

    #[test]
    fn a_ticked_folder_that_turns_out_missing_or_gets_hidden_is_no_longer_counted() {
        let mut config = Config::default();
        let mut page = page(&["a", "b", "c"], &config);
        for key in [r"e:\a", r"e:\b", r"e:\c"] {
            list::toggle(&mut page.list, key);
        }
        page.set_state(
            r"e:\a".into(),
            Check { state: DirState::Missing, branch: None, is_foreign: false },
            &config,
        );
        config.hidden_dirs.insert(r"e:\b".into());
        page.refresh(&config);
        assert_eq!(page.list.checked.iter().collect::<Vec<_>>(), [r"e:\c"]);
        assert_eq!(page.keys, [r"e:\c"]);
    }

    const HOUR: i64 = 3_600_000;

    /// Folders `d0`, `d1`, ... last used so many hours ago.
    fn used(hours_ago: &[i64], config: &Config) -> RecentPage {
        let now = time::now_ms();
        let entries = hours_ago.iter().enumerate().map(|(i, hours)| DirEntry {
            path: format!(r"E:\d{i}").into(),
            name: format!("d{i}"),
            last_used_ms: Some(now - hours * HOUR),
        });
        let mut page = RecentPage::default();
        page.load(
            Listing {
                round: 1,
                entries: entries.collect(),
                states: HashMap::new(),
                branches: HashMap::new(),
                foreign: HashSet::new(),
                days: HashMap::from([(r"e:\d0".into(), 9), (r"e:\d3".into(), 5), (r"e:\d2".into(), 4)]),
                files: vec![],
                found: Default::default(),
            },
            config,
        );
        page
    }

    fn ticked(page: &RecentPage) -> Vec<String> {
        let mut keys: Vec<String> = page.list.checked.iter().map(|key| key.replace(r"e:\", "")).collect();
        keys.sort();
        keys
    }

    #[test]
    fn a_batch_replaces_the_ticks_and_a_second_click_takes_them_away() {
        let mut config = Config::default();
        let mut page = used(&[0, 5, 30, 200], &config);
        list::toggle(&mut page.list, r"e:\d3");
        page.pick(Batch::Hour, &mut config);
        assert_eq!((ticked(&page), page.active_batch()), (vec!["d0".into()], Some(Batch::Hour)));
        page.pick(Batch::Week, &mut config);
        assert_eq!((ticked(&page).len(), page.active_batch()), (3, Some(Batch::Week)));
        page.pick(Batch::Frequent, &mut config);
        assert_eq!(ticked(&page), ["d0", "d3"]);
        page.pick(Batch::Frequent, &mut config);
        assert_eq!((ticked(&page).len(), page.active_batch()), (0, None));
        // changed by hand, so it is no longer that batch and a click brings it back
        page.pick(Batch::Day, &mut config);
        list::toggle(&mut page.list, r"e:\d1");
        assert_eq!(page.active_batch(), None);
        page.pick(Batch::Day, &mut config);
        assert_eq!(ticked(&page), ["d0", "d1"]);
    }

    #[test]
    fn a_batch_leaves_out_what_cannot_be_opened_and_what_the_search_hides() {
        let mut config = Config::default();
        let mut page = used(&[0, 0, 0, 0], &config);
        page.set_state(
            r"e:\d0".into(),
            Check { state: DirState::Offline, branch: None, is_foreign: false },
            &config,
        );
        page.set_state(
            r"e:\d1".into(),
            Check { state: DirState::Missing, branch: None, is_foreign: false },
            &config,
        );
        page.pick(Batch::All, &mut config);
        assert_eq!(ticked(&page), ["d2", "d3"]);
        page.set_query("d3".into(), &config);
        page.pick(Batch::Hour, &mut config);
        assert_eq!(ticked(&page), ["d3"]);
    }

    #[test]
    fn a_batch_never_ticks_something_out_of_sight() {
        // 25 folders of today, but the list shows only the last 20
        let mut config = Config::default();
        let mut page = used(&[1; 25], &config);
        page.pick(Batch::All, &mut config);
        assert_eq!((ticked(&page).len(), config.show_all), (20, false));
        assert!(matches!(page.pick(Batch::Day, &mut config), Effect::Save));
        assert_eq!((ticked(&page).len(), page.keys.len(), config.show_all), (25, 25, true));
    }

    #[test]
    fn a_star_brings_a_folder_to_the_top_whatever_the_range() {
        let mut config = Config::default();
        let mut page = used(&(0..25).collect::<Vec<_>>(), &config);
        assert_eq!((page.keys.len(), page.keys.contains(&r"e:\d24".into())), (20, false));
        config.show_all = true;
        page.refresh(&config);
        assert!(matches!(page.toggle_favorite(r"e:\d24", &mut config), Effect::Save));
        // the path as it is spelled, so that the folder survives without any history
        assert_eq!(config.favorites, [PathBuf::from(r"E:\d24")]);
        config.show_all = false;
        page.refresh(&config);
        assert_eq!(
            (page.keys.len(), page.keys[0].as_str(), page.keys[1].as_str()),
            (21, r"e:\d24", r"e:\d0")
        );

        page.pick(Batch::Favorite, &mut config);
        assert_eq!(ticked(&page), ["d24"]);
        page.toggle_favorite(r"e:\d24", &mut config);
        assert_eq!((config.favorites.len(), page.keys.len()), (0, 20));
    }

    #[test]
    fn a_double_click_on_a_star_leaves_the_next_row_alone() {
        let mut config = Config::default();
        let mut page = page(&["a", "b", "c"], &config);
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let found = Default::default();
        let mut cx = context(&mut config, &found);
        page.press(Hit::Star(2), 0.0, false, &f, &mut cx);
        assert_eq!(page.keys, [r"e:\c", r"e:\a", r"e:\b"]);
        page.press(Hit::Star(2), 0.0, true, &f, &mut cx);
        assert_eq!(page.keys, [r"e:\c", r"e:\a", r"e:\b"]);
    }

    #[test]
    fn a_note_is_saved_without_blanks_and_an_empty_one_is_removed() {
        let mut config = Config::default();
        let mut page = page(&["a", "b"], &config);
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        page.start_note(r"e:\b", &f);
        assert!(matches!(page.note_done(Some("  周五上线 ".into()), &mut config), Effect::Save));
        assert_eq!(config.notes, [(r"e:\b".to_string(), "周五上线".to_string())].into());
        assert!(!page.is_editing());
        // leaving the box can be reported twice
        assert!(matches!(page.note_done(Some(String::new()), &mut config), Effect::None));
        assert_eq!(config.notes.len(), 1);

        page.start_note(r"e:\b", &f);
        assert!(matches!(page.note_done(None, &mut config), Effect::Redraw));
        page.start_note(r"e:\b", &f);
        assert!(matches!(page.note_done(Some("周五上线".into()), &mut config), Effect::Redraw));
        assert_eq!(config.notes[r"e:\b"], "周五上线");

        page.start_note(r"e:\b", &f);
        assert!(matches!(page.note_done(Some(" ".into()), &mut config), Effect::Save));
        assert!(config.notes.is_empty());
    }

    #[test]
    fn what_is_open_already_is_gone_to_and_not_opened_again() {
        let mut config = Config::default();
        let mut page = page(&["a", "b"], &config);
        page.set_open([(r"e:\a".to_string(), Open { windows: vec![7, 5, 6], waiting: 1 })].into());
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let found = Default::default();
        let mut cx = context(&mut config, &found);
        let mut click = |double| page.press(Hit::Opened(0), 0.0, double, &f, &mut cx);
        // one after the other, and the second half of a double click does nothing
        for expected in [7, 5, 6, 7] {
            assert!(matches!(click(false), Effect::Run(Command::SwitchTo(id)) if id == expected));
            assert!(matches!(click(true), Effect::None));
        }
        // it has been closed in the meantime
        page.set_open(HashMap::new());
        let mut cx = context(&mut config, &found);
        assert!(matches!(page.press(Hit::Opened(0), 0.0, false, &f, &mut cx), Effect::Redraw));
    }

    #[test]
    fn a_branch_that_is_gone_is_forgotten() {
        let config = Config::default();
        let mut page = page(&["a"], &config);
        page.set_state(
            r"e:\a".into(),
            Check { state: DirState::Exists, branch: Some("main".into()), is_foreign: false },
            &config,
        );
        assert_eq!(page.branches[r"e:\a"], "main");
        page.set_state(
            r"e:\a".into(),
            Check { state: DirState::Exists, branch: None, is_foreign: false },
            &config,
        );
        assert!(page.branches.is_empty());
    }

    #[test]
    fn the_note_box_follows_its_row_until_that_is_out_of_sight() {
        let config = Config::default();
        let mut page = used(&(0..20).collect::<Vec<_>>(), &config);
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let area = rows_area(f.body);
        assert_eq!(page.note_box(&f), None);
        page.start_note(r"e:\d2", &f);
        let first = page.note_box(&f).unwrap();
        assert!(first.y > area.y + 2.0 * ROW && first.bottom() < area.y + 3.0 * ROW);
        page.scroll.offset = ROW;
        assert_eq!(page.note_box(&f).unwrap().y, first.y - ROW);
        page.scroll.offset = 2.0 * ROW + 1.0;
        assert_eq!(page.note_box(&f), None);

        // the text box is placed right away, and a row that is not in sight would end the editing at once
        page.start_note(r"e:\d19", &f);
        assert!(page.note_box(&f).unwrap().bottom() < area.bottom());
        page.set_state(
            r"e:\d19".into(),
            Check { state: DirState::Missing, branch: None, is_foreign: false },
            &config,
        );
        assert_eq!(page.note_box(&f), None);
    }

    #[test]
    fn a_click_on_a_note_changes_nothing_before_the_text_box_is_ready() {
        let mut config = Config::default();
        config.notes.insert(r"e:\b".into(), "keep me".into());
        let mut page = page(&["a", "b"], &config);
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let found = Default::default();
        let mut cx = context(&mut config, &found);
        let effect = page.press(Hit::Note(1), 0.0, false, &f, &mut cx);
        assert!(matches!(effect, Effect::Run(Command::EditNote(key)) if key == r"e:\b"));
        // whatever is left in the box from the last time does not belong to this folder
        assert!(!page.is_editing());
        page.note_done(Some("from the last time".into()), &mut config);
        assert_eq!(config.notes[r"e:\b"], "keep me");
    }

    #[test]
    fn the_click_that_ends_a_note_still_arrives() {
        let mut config = Config::default();
        let mut page = page(&["a", "b"], &config);
        page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Row(1));
        page.start_note(r"e:\a", &crate::ui::layout::frame(1000.0, 640.0, true));
        page.note_done(Some("x".into()), &mut config);
        assert_eq!(page.hits.at(5.0, 5.0), Some(Hit::Row(1)));
        // but not when the rows have moved
        page.toggle_favorite(r"e:\b", &mut config);
        assert_eq!(page.hits.at(5.0, 5.0), None);
    }

    fn context<'a>(config: &'a mut Config, found: &'a FoundTerminals) -> Context<'a> {
        let theme = &crate::ui::theme::DARK;
        Context {
            config,
            found,
            sessions: &[],
            history: &[],
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart: false,
            push: None,
            hotkey_taken: false,
            index: Box::leak(Box::default()),
            projects: &[],
            searches: Box::leak(Box::default()),
            icons: Box::leak(Box::default()),
            held: Default::default(),
            theme,
            lang: Lang::Zh,
        }
    }

    fn opened(effect: Effect) -> Vec<PathBuf> {
        match effect {
            Effect::Run(Command::Open { dirs, .. }) => dirs,
            _ => vec![],
        }
    }

    #[test]
    fn a_folder_on_its_way_to_a_terminal_is_not_opened_again() {
        let config = Config::default();
        let mut page = page(&["a", "b"], &config);
        let keys = [r"e:\a".to_string(), r"e:\b".to_string()];
        let open = |page: &mut RecentPage, keys: &[String]| {
            opened(page.open(keys, Terminal::Cmd, OpenMode::NewWindow))
        };
        assert_eq!(open(&mut page, &keys[..1]), [Path::new(r"E:\a")]);
        assert_eq!(open(&mut page, &keys), [Path::new(r"E:\b")]);
        assert!(open(&mut page, &keys).is_empty());
        // whether it worked or not, it can be tried again afterwards
        page.opening_done(&[r"E:\a".into()]);
        assert_eq!(open(&mut page, &keys), [Path::new(r"E:\a")]);
    }

    #[test]
    fn an_environment_is_chosen_for_what_would_be_opened_and_remembered() {
        use crate::isolation::{Environment, Isolation};
        let mut config = Config::default();
        let found = FoundTerminals::default();
        let mut page = page(&["a", "b", "c"], &config);
        let environment = |account: &str| Environment { account: account.into(), ..Environment::default() };
        let isolation = Isolation { environments: vec![environment("one"), environment("two")] };
        let choose = |page: &mut RecentPage, config: &mut Config, index| {
            let mut cx = Context { isolation: &isolation, ..context(config, &found) };
            page.chosen(MenuId::Isolation, index, &mut cx)
        };
        // only the current row
        assert!(matches!(choose(&mut page, &mut config, 1), Effect::Save));
        assert_eq!(config.isolated, HashMap::from([(r"e:\a".into(), "one".into())]));
        assert_eq!(page.environments(&config), HashSet::from(["one"]));
        // all that are ticked
        page.list.checked = HashSet::from([r"e:\a".into(), r"e:\c".into()]);
        assert_eq!(page.environments(&config), HashSet::from(["one", ""]));
        choose(&mut page, &mut config, 2);
        assert_eq!(page.environments(&config), HashSet::from(["two"]));
        assert!(!config.isolated.contains_key(r"e:\b"));
        choose(&mut page, &mut config, 0);
        assert!(config.isolated.is_empty());
        // the last two lines of the menu
        let asks = matches!(choose(&mut page, &mut config, 3), Effect::Run(Command::Ask { .. }));
        assert!(
            asks && matches!(choose(&mut page, &mut config, 4), Effect::Run(Command::Go(Page::Isolation)))
        );
        let made = page.answered(Prompt::NewEnvironment, " Work ".into(), &mut context(&mut config, &found));
        let dirs = vec![PathBuf::from(r"E:\a"), r"E:\c".into()];
        assert!(
            matches!(made, Effect::Run(Command::Isolate(order)) if order == Order::Create("Work".into(), dirs))
        );
    }

    #[test]
    fn a_double_click_on_the_button_opens_once() {
        let mut config = Config::default();
        let mut page = page(&["a", "b"], &config);
        list::toggle(&mut page.list, r"e:\b");
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let found = Default::default();
        let mut cx = context(&mut config, &found);
        page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Open);
        page.mouse(Mouse::Move(5.0, 5.0), &f, &mut cx);
        page.mouse(Mouse::Down(5.0, 5.0), &f, &mut cx);
        assert_eq!(opened(page.mouse(Mouse::Up, &f, &mut cx)), [PathBuf::from(r"E:\b")]);
        // the first answer is quick and takes the tick away: the current row must not be opened instead
        page.opening_done(&[r"E:\b".into()]);
        page.uncheck(&[r"E:\b".into()]);
        page.mouse(Mouse::Double(5.0, 5.0), &f, &mut cx);
        assert!(opened(page.mouse(Mouse::Up, &f, &mut cx)).is_empty());
    }

    #[test]
    fn searching_selects_the_first_match_and_keeps_ticks() {
        let config = Config::default();
        let mut page = page(&["a", "b", "ab"], &config);
        list::toggle(&mut page.list, r"e:\a");
        page.set_query("b".into(), &config);
        assert_eq!(page.list.current.as_deref(), Some(r"e:\b"));
        assert_eq!(list::to_open(&page.list, &page.keys), [r"e:\a"]);
        assert_eq!(page.paths(&[r"e:\a".to_string()]), [PathBuf::from(r"E:\a")]);
    }
}
