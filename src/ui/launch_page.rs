//! The launch page: programs and folders as icons, in groups.

use std::path::PathBuf;

use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{Command, Context, Effect, Mouse, PageView, draw_header};
use super::scroll::Scroll;
use super::theme::Theme;
use super::widgets::{self, Hits};
use super::worker::Icons;
use crate::history::path_key;
use crate::launcher::{Entry, Launcher};
use crate::terminal::LaunchError;
use crate::text::{self, Lang, Text, t};

pub const ICON: f32 = 36.0;
/// Width and height of an entry with its name.
const TILE: f32 = 88.0;
const GAP: f32 = 4.0;
const TAB: f32 = 30.0;
const WIDEST_TAB: f32 = 180.0;
/// Height of the line with what went wrong.
const MESSAGE: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    RunAsAdmin,
    Group(usize),
    /// By its ID.
    Entry(u32),
    Thumb,
}

#[derive(Default)]
pub struct LaunchPage {
    pub launcher: Launcher,
    icons: Icons,
    view: View,
    pub message: Option<String>,
}

/// What of it is on display, and what the mouse is doing there.
#[derive(Default)]
struct View {
    group: usize,
    /// Chosen with the keyboard.
    current: Option<u32>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    scroll: Scroll,
    /// Where the icons are, as last drawn.
    body: Rect,
}

fn columns(width: f32) -> usize {
    (((width + GAP) / (TILE + GAP)) as usize).max(1)
}

/// Place of an entry when nothing is scrolled.
fn tile(i: usize, body: Rect) -> Rect {
    let (row, column) = (i / columns(body.w), i % columns(body.w));
    let at = |n: usize| n as f32 * (TILE + GAP);
    Rect::new(body.x + at(column), body.y + at(row), TILE, TILE)
}

fn content_height(count: usize, body: Rect) -> f32 {
    count.div_ceil(columns(body.w)) as f32 * (TILE + GAP)
}

/// Puts boxes of these widths next to each other, in as many rows as it takes.
fn wrap(widths: impl Iterator<Item = f32>, area: Rect) -> Vec<Rect> {
    let (mut x, mut y) = (area.x, area.y);
    let place = |width: f32| {
        if x > area.x && x + width > area.right() {
            (x, y) = (area.x, y + TAB + GAP);
        }
        x += width + GAP;
        Rect::new(x - width - GAP, y, width, TAB)
    };
    widths.map(place).collect()
}

/// Which one the key leads to, out of `count` in rows of `columns`.
fn step(from: Option<usize>, count: usize, columns: usize, key: ListKey) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let Some(from) = from else { return Some(if key == ListKey::End { last } else { 0 }) };
    let to = match key {
        ListKey::Left => from.saturating_sub(1),
        ListKey::Right => from + 1,
        ListKey::Up => from.checked_sub(columns).unwrap_or(from),
        // the last row can be shorter
        ListKey::Down if from / columns < last / columns => from + columns,
        ListKey::Home => 0,
        ListKey::End => last,
        _ => from,
    };
    Some(to.min(last))
}

impl View {
    fn entries<'a>(&self, launcher: &'a Launcher) -> &'a [Entry] {
        &launcher.groups[self.group].entries
    }

    fn show_group(&mut self, i: usize) {
        self.group = i;
        self.current = None;
        self.scroll.offset = 0.0;
        self.hits.clear();
    }

    fn draw(&mut self, c: &Canvas, area: Rect, launcher: &Launcher, icons: &Icons, theme: &Theme) {
        let tabs = Rect::new(area.x + MARGIN, area.y + 12.0, area.w - 2.0 * MARGIN, 0.0);
        let width = |name: &str| (c.width(TextStyle::Body, name) + 28.0).min(WIDEST_TAB);
        let places = wrap(launcher.groups.iter().map(|group| width(&group.name)), tabs);
        for (i, (group, place)) in launcher.groups.iter().zip(&places).enumerate() {
            let hover = self.hits.add(*place, Hit::Group(i));
            if i == self.group || hover {
                c.fill(*place, 4.0, if i == self.group { theme.selected } else { theme.hover });
            }
            let color = if i == self.group { theme.text } else { theme.muted };
            c.text(TextStyle::Body, &group.name, place.center(place.w - 20.0, TAB), Align::Center, color);
        }

        let top = places.last().map_or(tabs.y, |last| last.bottom()) + 8.0;
        self.body = Rect::new(area.x + 20.0, top, area.w - 32.0, area.bottom() - top);
        let entries = self.entries(launcher);
        let content = content_height(entries.len(), self.body);
        self.scroll.by(0.0, content, self.body.h);
        c.clip(self.body, || {
            for (i, entry) in entries.iter().enumerate() {
                let place = tile(i, self.body);
                let place = Rect { y: place.y - self.scroll.offset, ..place };
                let seen = place.clip(self.body);
                if seen.h > 0.0 {
                    let hover = self.hits.add(seen, Hit::Entry(entry.id));
                    widgets::row_background(c, theme, place, self.current == Some(entry.id), hover);
                    draw_entry(c, entry, icons, place, theme);
                }
            }
        });
        widgets::scroll_bar(c, theme, self.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
    }
}

fn draw_entry(c: &Canvas, entry: &Entry, icons: &Icons, place: Rect, theme: &Theme) {
    let key = path_key(&entry.path);
    let is_gone = icons.gone.contains(&key);
    let icon = Rect::new(place.x + (place.w - ICON) / 2.0, place.y + 10.0, ICON, ICON);
    match icons.images.get(&key) {
        Some(image) => c.image(image, icon),
        None => {
            let glyph = if entry.is_folder { "\u{e8b7}" } else { "\u{ecaa}" };
            c.icon(TextStyle::Icon16, glyph, icon, if is_gone { theme.edge } else { theme.muted });
        }
    }
    let name = Rect::new(place.x + 2.0, icon.bottom() + 5.0, place.w - 4.0, 32.0);
    c.text(
        TextStyle::Label,
        &entry.name,
        name,
        Align::Center,
        if is_gone { theme.muted } else { theme.text },
    );
}

impl LaunchPage {
    pub fn new(launcher: Launcher) -> Self {
        Self { launcher, ..Self::default() }
    }

    /// Everything on it that has an icon.
    pub fn paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.launcher.entries().map(|entry| entry.path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths
    }

    pub fn set_icons(&mut self, icons: Icons) {
        self.icons = icons;
    }

    pub fn frame(&self, frame: Frame) -> Frame {
        frame.with_footer(if self.message.is_some() { MESSAGE } else { 0.0 })
    }

    /// Returns whether it has been used once more.
    pub fn launched(&mut self, id: u32, result: Result<(), LaunchError>, lang: Lang) -> bool {
        // it may have been removed in the meantime
        let Some(entry) = self.launcher.entry_mut(id) else { return false };
        match result {
            Ok(()) => {
                entry.runs += 1;
                return true;
            }
            Err(LaunchError::Cancelled) => {}
            Err(error) => self.message = Some(text::could_not_open(lang, &entry.name, &error)),
        }
        false
    }

    fn run(&mut self, id: u32, cx: &Context) -> Effect {
        self.message = None;
        let Some(entry) = self.launcher.entry(id) else { return Effect::Redraw };
        let as_admin = entry.needs_admin(cx.config.run_as_admin);
        Effect::Run(Command::Launch(entry.clone(), as_admin))
    }

    fn click(&mut self, hit: Hit, cx: &mut Context) -> Effect {
        match hit {
            Hit::RunAsAdmin => {
                cx.config.run_as_admin = !cx.config.run_as_admin;
                Effect::Save
            }
            Hit::Entry(id) => self.run(id, cx),
            Hit::Group(_) | Hit::Thumb => Effect::Redraw,
        }
    }
}

impl PageView for LaunchPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let view = &mut self.view;
        view.hits.clear();
        draw_header(c, f, cx, Text::Launch);
        let label = t(cx.lang, Text::RunAsAdmin);
        let area = widgets::control(f.header, f.header.right() - MARGIN, widgets::switch_width(c, label));
        let hover = view.hits.add(area, Hit::RunAsAdmin);
        widgets::switch(c, cx.theme, area, label, cx.config.run_as_admin, hover);

        let area = Rect { y: f.body.y, h: f.body.h, ..f.header };
        view.draw(c, area, &self.launcher, &self.icons, cx.theme);
        if view.entries(&self.launcher).is_empty() {
            let line = view.body.center(view.body.w, 20.0);
            c.text(TextStyle::Body, t(cx.lang, Text::NothingAdded), line, Align::Center, cx.theme.muted);
        }
        if let (Some(footer), Some(message)) = (f.footer, &self.message) {
            c.line(footer.x, footer.y, footer.w, cx.theme.line);
            let line = footer.center(footer.w - 2.0 * MARGIN, footer.h);
            c.text(TextStyle::Detail, message, line, Align::Left, cx.theme.bad);
        }
    }

    fn mouse(&mut self, event: Mouse, _: &Frame, cx: &mut Context) -> Effect {
        let view = &mut self.view;
        let (body, content) = (view.body, content_height(view.entries(&self.launcher).len(), view.body));
        match event {
            Mouse::Move(x, y) => {
                let dragged = view.scroll.drag(y - body.y, content, body.h);
                if view.hits.moved(Some((x, y))) || dragged { Effect::Redraw } else { Effect::None }
            }
            Mouse::Leave => {
                if view.hits.moved(None) {
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            Mouse::Down(x, y) | Mouse::Double(x, y) => match view.hits.press(x, y) {
                Some(Hit::Group(i)) => {
                    view.show_group(i);
                    Effect::Redraw
                }
                Some(Hit::Thumb) => {
                    view.scroll.grab(y - body.y, content, body.h);
                    Effect::Redraw
                }
                // whoever is used to double clicks must not get two of them
                hit => {
                    view.pressed = hit.filter(|_| matches!(event, Mouse::Down(..)));
                    Effect::None
                }
            },
            Mouse::Lost => {
                view.scroll.release();
                view.pressed = None;
                Effect::Redraw
            }
            Mouse::Up => {
                view.scroll.release();
                match view.pressed.take().filter(|hit| view.hits.under_mouse() == Some(*hit)) {
                    Some(hit) => {
                        view.current = None;
                        self.click(hit, cx)
                    }
                    None => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                view.scroll.by(delta, content, body.h);
                Effect::Redraw
            }
            Mouse::Right(..) => Effect::None,
        }
    }

    fn key(&mut self, key: ListKey, _: &Frame, cx: &mut Context) -> Effect {
        let view = &mut self.view;
        let last_group = self.launcher.groups.len() - 1;
        match key {
            ListKey::Enter => return view.current.map_or(Effect::None, |id| self.run(id, cx)),
            ListKey::PageUp => view.show_group(view.group.saturating_sub(1)),
            ListKey::PageDown => view.show_group((view.group + 1).min(last_group)),
            _ => {}
        }
        let entries = view.entries(&self.launcher);
        let from = entries.iter().position(|entry| Some(entry.id) == view.current);
        let to = step(from, entries.len(), columns(view.body.w), key);
        view.current = to.map(|i| entries[i].id);
        if let Some(i) = to {
            let place = tile(i, view.body);
            view.scroll.reveal(place.y - view.body.y, place.h, view.body.h);
        }
        Effect::Redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::launcher::Rights;
    use crate::launcher::tests::launcher;
    use crate::terminal::FoundTerminals;
    use crate::ui::layout::frame;
    use crate::ui::theme::DARK;

    fn page() -> LaunchPage {
        let paths = [r"C:\a.exe", r"C:\b.exe", r"C:\c.txt", r"C:\d.exe", r"C:\e.exe"];
        let launcher = launcher(&[("日常", &paths), ("空的", &[]), ("游戏", &[r"D:\f.exe"])]);
        let mut page = LaunchPage::new(launcher);
        // three in a row
        page.view.body = Rect::new(0.0, 0.0, 3.0 * (TILE + GAP), 100.0);
        page
    }

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let found = FoundTerminals::default();
        f(&mut Context {
            config,
            found: &found,
            sessions: &[],
            history: &[],
            autostart: false,
            push: None,
            theme: &DARK,
            lang: Lang::Zh,
        })
    }

    /// Which one was started, and whether as administrator.
    fn started(effect: Effect) -> Option<(u32, bool)> {
        match effect {
            Effect::Run(Command::Launch(entry, as_admin)) => Some((entry.id, as_admin)),
            _ => None,
        }
    }

    #[test]
    fn arrows_lead_through_the_rows() {
        use ListKey::*;
        let at = |from: usize, key| step(Some(from), 5, 3, key).unwrap();
        assert_eq!([at(0, Left), at(0, Right), at(0, Up), at(0, Down)], [0, 1, 0, 3]);
        // there is nothing below the third one, but there is a row
        assert_eq!([at(2, Down), at(3, Down), at(4, Right), at(4, Up)], [4, 3, 4, 1]);
        assert_eq!([at(3, Home), at(1, End)], [0, 4]);
        assert_eq!(
            (step(None, 5, 3, Down), step(None, 5, 3, End), step(None, 0, 3, Down)),
            (Some(0), Some(4), None)
        );
    }

    #[test]
    fn keys_choose_start_and_change_the_group() {
        let (mut page, mut config) = (page(), Config::default());
        let f = frame(1000.0, 640.0, false);
        with_context(&mut config, |cx| {
            let mut press = |key| started(page.key(key, &f, cx));
            assert_eq!(press(ListKey::Enter), None);
            press(ListKey::Down);
            press(ListKey::Down);
            assert_eq!(press(ListKey::Enter), Some((4, false)));
            // an empty group has nothing to start
            press(ListKey::PageDown);
            assert_eq!(press(ListKey::Enter), None);
            press(ListKey::PageDown);
            press(ListKey::PageDown);
            assert_eq!(press(ListKey::Enter), Some((6, false)));
        });
        assert_eq!(page.view.group, 2);
    }

    #[test]
    fn a_double_click_starts_only_one() {
        let (mut page, mut config) = (page(), Config::default());
        let f = frame(1000.0, 640.0, false);
        page.view.hits.add(Rect::new(0.0, 0.0, 88.0, 88.0), Hit::Entry(1));
        page.view.hits.add(Rect::new(92.0, 0.0, 88.0, 88.0), Hit::Entry(2));
        with_context(&mut config, |cx| {
            let mut send = |event| started(page.mouse(event, &f, cx));
            assert_eq!(send(Mouse::Down(10.0, 10.0)), None);
            assert_eq!(send(Mouse::Up), Some((1, false)));
            assert_eq!(send(Mouse::Double(10.0, 10.0)), None);
            assert_eq!(send(Mouse::Up), None);
            // let go of somewhere else, or not here at all
            send(Mouse::Down(10.0, 10.0));
            send(Mouse::Move(100.0, 10.0));
            assert_eq!(send(Mouse::Up), None);
            send(Mouse::Down(10.0, 10.0));
            send(Mouse::Lost);
            assert_eq!(send(Mouse::Up), None);
        });
    }

    #[test]
    fn administrator_rights_are_asked_for_as_set() {
        let (mut page, mut config) = (page(), Config { run_as_admin: true, ..Config::default() });
        page.launcher.entry_mut(2).unwrap().rights = Rights::Normal;
        with_context(&mut config, |cx| {
            let as_admin = [1, 2, 3].map(|id| started(page.run(id, cx)).unwrap().1);
            assert_eq!(as_admin, [true, false, false]);
        });
    }

    #[test]
    fn only_what_was_really_started_counts() {
        let mut page = page();
        assert!(page.launched(1, Ok(()), Lang::Zh));
        assert!(!page.launched(1, Err(LaunchError::Cancelled), Lang::Zh));
        assert_eq!(page.message, None);
        assert!(!page.launched(2, Err(LaunchError::Os(2)), Lang::En));
        assert!(page.message.as_ref().unwrap().starts_with("Could not open b: "));
        // it was removed while Windows was asking
        assert!(!page.launched(99, Ok(()), Lang::Zh));
        assert_eq!(page.launcher.entries().map(|entry| entry.runs).collect::<Vec<_>>(), [1, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn many_groups_go_into_the_next_row() {
        let area = Rect::new(10.0, 5.0, 200.0, 0.0);
        let places = wrap([90.0, 90.0, 90.0, 300.0].into_iter(), area);
        let corners: Vec<_> = places.iter().map(|place| (place.x, place.y)).collect();
        assert_eq!(corners, [(10.0, 5.0), (104.0, 5.0), (10.0, 39.0), (10.0, 73.0)]);
        assert_eq!(content_height(5, Rect::new(0.0, 0.0, 280.0, 0.0)), 2.0 * (TILE + GAP));
    }
}
