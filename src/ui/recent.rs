//! The "recent folders" page.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::{Frame, MARGIN, Rect, columns};
use super::list::{self, ListAction, ListKey, ListState, ROW};
use super::page::{Command, Context, Effect, MenuId, Mouse, PageView, Pick, draw_header};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use super::worker::Listing;
use crate::config::Config;
use crate::history::{DirEntry, path_key};
use crate::listing::{DirState, Filter, Sort, SortKey, format_when, visible_rows};
use crate::terminal::{OpenMode, Terminal, choices};
use crate::text::{self, Lang, Text, t};
use crate::win::time;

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
    Thumb,
    Terminal,
    Open,
    AddFolder,
}

#[derive(Default)]
pub struct RecentPage {
    loaded: bool,
    entries: Vec<DirEntry>,
    states: HashMap<String, DirState>,
    /// Indexes into `entries`, and their keys.
    rows: Vec<usize>,
    keys: Vec<String>,
    list: ListState,
    query: String,
    /// Folders on their way to a terminal, by key. Asking for them again would open a second one.
    opening: HashSet<String>,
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
        self.states.extend(listing.states);
        self.refresh(config);
    }

    pub fn set_state(&mut self, key: String, state: DirState, config: &Config) {
        self.states.insert(key, state);
        self.refresh(config);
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
        let filter = Filter {
            query: &self.query,
            sort: config.sort,
            limit: (!config.show_all).then_some(20),
            hidden: &config.hidden_dirs,
        };
        self.rows = visible_rows(&self.entries, &self.states, &filter);
        self.keys = self.rows.iter().map(|&i| path_key(&self.entries[i].path)).collect();
        let (states, hidden) = (&self.states, &config.hidden_dirs);
        self.list.checked.retain(|key| states.get(key) != Some(&DirState::Missing) && !hidden.contains(key));
        list::keep_current(&mut self.list, &self.keys);
        // rows may have moved: a click must not reach the row that used to be there
        self.hits.clear();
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
            Hit::Thumb => {
                let area = rows_area(f.body);
                self.scroll.grab(y - area.y, self.content_height(), area.h);
                Effect::Redraw
            }
            // a double click opens once
            Hit::Open | Hit::AddFolder => {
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

    fn draw_head(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        let [_, name, path, last] = columns(area);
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
            let hover = self.hits.add(line.clip(area), Hit::Row(i));
            widgets::row_background(c, cx.theme, line, self.list.current.as_ref() == Some(key), hover);

            let [check, name, path, last] = columns(line);
            self.hits.add(check.clip(area), Hit::Check(i));
            widgets::checkbox(c, cx.theme, check, self.list.checked.contains(key), true);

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
            let cell = |column: Rect| Rect::new(column.x, column.y, column.w - 16.0, column.h);
            c.text(TextStyle::Body, &entry.name, cell(name), Align::Left, color);
            let full = entry.path.to_string_lossy();
            c.text(TextStyle::Detail, &full, cell(path), Align::Left, cx.theme.muted);
            c.text(TextStyle::Detail, &when, last, Align::Left, cx.theme.muted);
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

/// The part of the body below the column titles.
fn rows_area(body: Rect) -> Rect {
    Rect::new(body.x, body.y + HEAD, body.w, body.h - HEAD)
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
            self.draw_head(c, Rect::new(f.body.x, f.body.y, f.body.w, HEAD), cx);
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

        let label = text::counted(cx.lang, Text::OpenTerminal, self.list.checked.len());
        let open = widgets::control(footer, footer.right() - MARGIN, widgets::button_width(c, &label));
        let enabled = !self.list.checked.is_empty() || !self.rows.is_empty();
        if enabled {
            self.hits.add(open, Hit::Open);
        }
        widgets::button(c, cx.theme, open, &label, enabled);

        if let Some(message) = &self.message {
            let area =
                Rect::new(terminal.right() + 16.0, footer.y, open.x - terminal.right() - 32.0, footer.h);
            c.text(TextStyle::Detail, message, area, Align::Left, cx.theme.bad);
        }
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
            Mouse::Down(x, y) | Mouse::Double(x, y) => match self.hits.at(x, y) {
                Some(hit) => self.press(hit, y, matches!(event, Mouse::Double(..)), f, cx),
                None => Effect::None,
            },
            Mouse::Right(x, y) => match self.hits.at(x, y) {
                Some(Hit::Row(i) | Hit::Check(i)) => {
                    self.list.current = Some(self.keys[i].clone());
                    self.right_clicked = Rect::new(x, y, 0.0, 0.0);
                    let items = [Text::OpenWith, Text::ShowInExplorer, Text::CopyPath, Text::HideFromList]
                        .map(|label| MenuItem::new(t(cx.lang, label), false));
                    let anchor = self.right_clicked;
                    Effect::Run(Command::Menu { id: MenuId::Row, anchor, items: items.into() })
                }
                _ => Effect::None,
            },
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
                    1 => Effect::Run(Command::ShowFolder(path)),
                    2 => Effect::Run(Command::Copy(path.to_string_lossy().into_owned())),
                    _ => {
                        cx.config.hidden_dirs.insert(path_key(&path));
                        self.refresh(cx.config);
                        Effect::Save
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
        page.set_state(r"e:\a".into(), DirState::Missing, &config);
        config.hidden_dirs.insert(r"e:\b".into());
        page.refresh(&config);
        assert_eq!(page.list.checked.iter().collect::<Vec<_>>(), [r"e:\c"]);
        assert_eq!(page.keys, [r"e:\c"]);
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
    fn a_double_click_on_the_button_opens_once() {
        let mut config = Config::default();
        let mut page = page(&["a", "b"], &config);
        list::toggle(&mut page.list, r"e:\b");
        let f = crate::ui::layout::frame(1000.0, 640.0, true);
        let found = Default::default();
        let mut cx = Context {
            config: &mut config,
            found: &found,
            history: &[],
            autostart: false,
            theme: &crate::ui::theme::DARK,
            lang: Lang::Zh,
        };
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
