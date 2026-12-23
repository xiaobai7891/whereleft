//! The "overview" page: a live picture of every open terminal.

use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{Command, Context, Effect, MenuId, Mouse, PageView, draw_header};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use crate::config::Config;
use crate::history::path_key;
use crate::overview::Tile;
use crate::text::{self, Text, t};

const GAP: f32 = 16.0;
const LABEL: f32 = 28.0;
/// Height of a picture relative to its width; two rows fit into the window as it opens first.
const SHAPE: f32 = 0.53;
pub const MOST_COLUMNS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Columns,
    Arrange,
    /// `Tile::id`.
    Tile(isize),
    Thumb,
}

#[derive(Default)]
pub struct OverviewPage {
    loaded: bool,
    tiles: Vec<Tile>,
    current: Option<isize>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    /// Where the button went down on a picture, until it has become a drag.
    grabbed: Option<(f32, f32)>,
    /// The picture that is being moved, by `Tile::id`.
    dragged: Option<isize>,
    scroll: Scroll,
}

impl OverviewPage {
    /// Windows that are known already stay where they are. New ones follow, favorites first.
    pub fn load(&mut self, mut tiles: Vec<Tile>, config: &Config) {
        let place = |id| self.tiles.iter().position(|tile| tile.id == id).unwrap_or(usize::MAX);
        tiles.sort_by_key(|tile| (place(tile.id), !is_favorite(tile, config)));
        let ids = |tiles: &[Tile]| tiles.iter().map(|tile| tile.id).collect::<Vec<_>>();
        if ids(&self.tiles) != ids(&tiles) {
            // a click must not reach the picture that used to be there
            self.hits.clear();
        }
        self.loaded = true;
        self.tiles = tiles;
        if self.position().is_none() {
            self.current = self.tiles.first().map(|tile| tile.id);
        }
    }

    /// The window the user worked in last.
    pub fn current(&self) -> Option<isize> {
        self.current
    }

    pub fn select(&mut self, id: isize) {
        self.current = Some(id);
    }

    pub fn is_embeddable(&self, id: isize) -> bool {
        self.tiles.iter().any(|tile| tile.id == id && tile.embeddable)
    }

    fn position(&self) -> Option<usize> {
        self.tiles.iter().position(|tile| Some(tile.id) == self.current)
    }

    /// Where the pictures go, whether in sight or not.
    pub fn pictures(&self, f: &Frame, config: &Config) -> Vec<(isize, Rect)> {
        let grid = Grid::new(f, config);
        let picture = |i| {
            let cell = grid.cell(i, self.scroll.offset);
            Rect::new(cell.x, cell.y + LABEL, cell.w, cell.h - LABEL)
        };
        self.tiles.iter().enumerate().map(|(i, tile)| (tile.id, picture(i))).collect()
    }

    /// Moves the picture that was taken hold of to where the mouse is. Returns whether one is being dragged.
    fn drag(&mut self, x: f32, y: f32, f: &Frame, config: &Config) -> bool {
        const STILL_A_CLICK: f32 = 6.0;
        if let (Some(Hit::Tile(id)), Some((from_x, from_y))) = (self.pressed, self.grabbed)
            && (x - from_x).abs().max((y - from_y).abs()) > STILL_A_CLICK
        {
            self.pressed = None;
            self.grabbed = None;
            self.dragged = Some(id);
            self.current = Some(id);
        }
        let Some(id) = self.dragged else { return false };
        let grid = Grid::new(f, config);
        let under_mouse = (0..self.tiles.len()).find(|i| grid.cell(*i, self.scroll.offset).contains(x, y));
        let from = self.tiles.iter().position(|tile| tile.id == id);
        if let (Some(from), Some(to)) = (from, under_mouse)
            && from != to
        {
            let tile = self.tiles.remove(from);
            self.tiles.insert(to, tile);
            self.hits.clear();
        }
        true
    }

    fn draw_tile(&mut self, c: &Canvas, tile: &Tile, cell: Rect, view: Rect, cx: &Context) {
        let hover = self.hits.add(cell.clip(view), Hit::Tile(tile.id));
        let mut left = cell.x;
        if is_favorite(tile, cx.config) {
            widgets::star(c, cx.theme, Rect::new(left, cell.y, 14.0, LABEL), true, false, false);
            left += 20.0;
        }
        let notes: Vec<&str> = tile
            .dirs
            .iter()
            .filter_map(|dir| cx.config.notes.get(&path_key(dir)).map(String::as_str))
            .collect();
        let task = if tile.claude { without_mark(&tile.title) } else { "" };
        for (style, words, color) in [
            (TextStyle::BodyStrong, name_of(tile, cx).as_str(), cx.theme.text),
            (TextStyle::Detail, &notes.join(text::comma(cx.lang)), cx.theme.text),
            (TextStyle::Detail, task, cx.theme.muted),
        ] {
            let rest = Rect::new(left, cell.y, cell.right() - left, LABEL);
            // less than that is no more than an ellipsis
            if !words.is_empty() && rest.w > 24.0 {
                c.text(style, words, rest, Align::Left, color);
                left += c.width(style, words) + 10.0;
            }
        }

        let picture = Rect::new(cell.x, cell.y + LABEL, cell.w, cell.h - LABEL);
        c.fill(picture, 0.0, cx.theme.rail);
        let edge = match self.current == Some(tile.id) {
            _ if hover => cx.theme.accent,
            true => cx.theme.muted,
            false => cx.theme.edge,
        };
        c.outline(picture, 0.0, edge);
    }
}

fn is_favorite(tile: &Tile, config: &Config) -> bool {
    let favorite = |key| config.favorites.iter().any(|dir| path_key(dir) == key);
    tile.dirs.iter().any(|dir| favorite(path_key(dir)))
}

/// Claude Code starts its titles with a symbol that turns while it is working.
fn without_mark(title: &str) -> &str {
    match title.split_once(' ') {
        Some((mark, rest)) if mark.chars().count() == 1 && !mark.contains(char::is_alphanumeric) => rest,
        _ => title,
    }
}

/// The folders in the window, or its title when they are not known.
fn name_of(tile: &Tile, cx: &Context) -> String {
    if tile.dirs.is_empty() {
        return tile.title.clone();
    }
    let names: Vec<_> =
        tile.dirs.iter().map(|dir| dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy()).collect();
    names.join(text::comma(cx.lang))
}

struct Grid {
    left: f32,
    top: f32,
    /// One picture with its label.
    width: f32,
    height: f32,
    columns: usize,
}

impl Grid {
    const TOP: f32 = 4.0;

    fn new(f: &Frame, config: &Config) -> Self {
        let columns = config.overview_columns.clamp(1, MOST_COLUMNS);
        let width = (f.header.w - 2.0 * MARGIN + GAP) / columns as f32 - GAP;
        let (left, top) = (f.header.x + MARGIN, f.body.y + Self::TOP);
        Self { left, top, width, height: LABEL + (width * SHAPE).floor(), columns }
    }

    fn cell(&self, i: usize, scrolled: f32) -> Rect {
        let (row, column) = ((i / self.columns) as f32, (i % self.columns) as f32);
        let x = self.left + column * (self.width + GAP);
        Rect::new(x, self.top + row * (self.height + GAP) - scrolled, self.width, self.height)
    }

    fn content_height(&self, count: usize) -> f32 {
        2.0 * Self::TOP + count.div_ceil(self.columns) as f32 * (self.height + GAP) - GAP
    }
}

/// The biggest box with the shape of `source` in the middle of `area`, but never bigger than `source`.
pub fn fit((width, height): (f32, f32), area: Rect) -> Rect {
    if width <= 0.0 || height <= 0.0 {
        return area.center(0.0, 0.0);
    }
    let scale = (area.w / width).min(area.h / height).min(1.0);
    area.center(width * scale, height * scale)
}

/// The part of a picture inside `view`: where it goes, and which part of the source that is.
/// `None` when nothing of it is in sight.
pub fn crop(picture: Rect, view: Rect, source: (f32, f32)) -> Option<(Rect, Rect)> {
    let to = picture.clip(view);
    if to.w <= 0.0 || to.h <= 0.0 {
        return None;
    }
    let scale = (source.0 / picture.w, source.1 / picture.h);
    let (x, y) = ((to.x - picture.x) * scale.0, (to.y - picture.y) * scale.1);
    Some((to, Rect::new(x, y, to.w * scale.0, to.h * scale.1)))
}

impl PageView for OverviewPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        draw_header(c, f, cx, Text::Overview);
        if self.tiles.is_empty() {
            if self.loaded {
                let area = f.body.center(f.body.w, 20.0);
                c.text(TextStyle::Body, t(cx.lang, Text::NoTerminals), area, Align::Center, cx.theme.muted);
            }
            return;
        }

        let grid = Grid::new(f, cx.config);
        let content = grid.content_height(self.tiles.len());
        self.scroll.by(0.0, content, f.body.h);
        let tiles = std::mem::take(&mut self.tiles);
        c.clip(f.body, || {
            for (i, tile) in tiles.iter().enumerate() {
                let cell = grid.cell(i, self.scroll.offset);
                if cell.bottom() > f.body.y && cell.y < f.body.bottom() {
                    self.draw_tile(c, tile, cell, f.body, cx);
                }
            }
        });
        self.tiles = tiles;
        widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);

        // does not change its width with the choice
        let label = |count| text::columns(cx.lang, count);
        let width = (1..=MOST_COLUMNS)
            .map(|count| widgets::drop_down_width(c.fonts(), &label(count)))
            .fold(0.0, f32::max);
        let columns = widgets::control(f.header, f.header.right() - MARGIN, width);
        let hover = self.hits.add(columns, Hit::Columns);
        widgets::drop_down(c, cx.theme, columns, &label(grid.columns), hover);

        if cx.config.embed_terminals {
            // they are not on the desktop
            return;
        }
        let label = t(cx.lang, Text::Arrange);
        let arrange = widgets::control(f.header, columns.x - 8.0, widgets::plain_button_width(c, label));
        let hover = self.hits.add(arrange, Hit::Arrange);
        widgets::plain_button(c, cx.theme, arrange, label, hover);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let content = Grid::new(f, cx.config).content_height(self.tiles.len());
        match event {
            Mouse::Move(x, y) => {
                let dragged =
                    self.drag(x, y, f, cx.config) || self.scroll.drag(y - f.body.y, content, f.body.h);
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
                Some(Hit::Columns) => {
                    let items = (1..=MOST_COLUMNS)
                        .map(|count| {
                            MenuItem::new(text::columns(cx.lang, count), count == cx.config.overview_columns)
                        })
                        .collect();
                    match self.hits.area(Hit::Columns) {
                        Some(anchor) => Effect::Run(Command::Menu { id: MenuId::Columns, anchor, items }),
                        None => Effect::None,
                    }
                }
                Some(Hit::Thumb) => {
                    self.scroll.grab(y - f.body.y, content, f.body.h);
                    Effect::Redraw
                }
                hit => {
                    self.pressed = hit;
                    self.dragged = None;
                    self.grabbed = matches!(hit, Some(Hit::Tile(_))).then_some((x, y));
                    Effect::None
                }
            },
            Mouse::Up => {
                self.scroll.release();
                self.grabbed = None;
                self.dragged = None;
                match self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit)) {
                    Some(Hit::Tile(id)) => {
                        self.current = Some(id);
                        Effect::Run(Command::SwitchTo(id))
                    }
                    Some(Hit::Arrange) => {
                        Effect::Run(Command::Arrange(self.tiles.iter().map(|tile| tile.id).collect()))
                    }
                    _ => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, content, f.body.h);
                Effect::Redraw
            }
            Mouse::Lost => {
                self.scroll.release();
                self.pressed = None;
                self.grabbed = None;
                self.dragged = None;
                Effect::Redraw
            }
            Mouse::Right(..) => Effect::None,
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, cx: &mut Context) -> Effect {
        let Some(i) = self.position() else { return Effect::None };
        let last = self.tiles.len() - 1;
        let target = match key {
            ListKey::Enter | ListKey::CtrlEnter => {
                return Effect::Run(Command::SwitchTo(self.tiles[i].id));
            }
            ListKey::Up => i.saturating_sub(1),
            ListKey::Down => (i + 1).min(last),
            ListKey::Home => 0,
            ListKey::End => last,
            _ => return Effect::None,
        };
        self.current = Some(self.tiles[target].id);
        let cell = Grid::new(f, cx.config).cell(target, 0.0);
        self.scroll.reveal(cell.y - f.body.y - Grid::TOP, cell.h + 2.0 * Grid::TOP, f.body.h);
        Effect::Redraw
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        if menu != MenuId::Columns {
            return Effect::None;
        }
        cx.config.overview_columns = index + 1;
        self.scroll.offset = 0.0;
        Effect::Save
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::FoundTerminals;
    use crate::text::Lang;
    use crate::ui::layout::frame;
    use std::path::PathBuf;

    fn tile(id: isize, dir: &str) -> Tile {
        Tile { id, dirs: vec![dir.into()], title: String::new(), claude: false, embeddable: true }
    }

    fn ids(page: &OverviewPage) -> Vec<isize> {
        page.tiles.iter().map(|tile| tile.id).collect()
    }

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let found = FoundTerminals::default();
        let theme = &crate::ui::theme::DARK;
        f(&mut Context { config, found: &found, history: &[], autostart: false, theme, lang: Lang::Zh })
    }

    #[test]
    fn known_windows_stay_and_new_ones_follow_with_favorites_first() {
        let mut config = Config { favorites: vec![PathBuf::from(r"E:\star")], ..Config::default() };
        let mut page = OverviewPage::default();
        // Windows lists the one used last first
        page.load(vec![tile(3, r"E:\c"), tile(1, r"E:\a"), tile(2, r"e:\Star")], &config);
        assert_eq!(ids(&page), [2, 3, 1]);
        page.load(vec![tile(1, r"E:\a"), tile(4, r"E:\d"), tile(3, r"E:\other")], &config);
        assert_eq!(ids(&page), [3, 1, 4]);
        assert_eq!(page.tiles[0].dirs, [PathBuf::from(r"E:\other")]);
        // becoming a favorite does not move a window under the mouse
        config.favorites.push(r"E:\d".into());
        page.load(vec![tile(3, r"E:\c"), tile(1, r"E:\a"), tile(4, r"E:\d")], &config);
        assert_eq!(ids(&page), [3, 1, 4]);
    }

    #[test]
    fn pictures_fill_the_width_in_the_chosen_number_of_columns() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        page.load((1..=5).map(|id| tile(id, r"E:\a")).collect(), &config);
        for columns in 1..=MOST_COLUMNS {
            config.overview_columns = columns;
            let pictures = page.pictures(&f, &config);
            assert_eq!(pictures.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
            assert_eq!(pictures[0].1.x, f.header.x + MARGIN);
            assert!((pictures[columns - 1].1.right() - (f.header.right() - MARGIN)).abs() < 0.01);
            assert!(columns == 1 || pictures[1].1.x > pictures[0].1.right());
            assert!(pictures.iter().take(columns).all(|(_, area)| area.y == pictures[0].1.y));
            assert!(pictures[4].1.y > pictures[0].1.bottom());
        }
        // two rows of two are entirely in sight at first
        config.overview_columns = 2;
        assert!(page.pictures(&f, &config)[3].1.bottom() <= f.body.bottom());
        // whatever a settings file says
        for nonsense in [0, 1000] {
            config.overview_columns = nonsense;
            assert!(page.pictures(&f, &config).iter().all(|(_, area)| area.w > 100.0));
        }
    }

    #[test]
    fn a_picture_keeps_its_shape_and_is_never_blown_up() {
        let area = Rect::new(100.0, 50.0, 400.0, 200.0);
        assert_eq!(fit((800.0, 400.0), area), area);
        assert_eq!(fit((400.0, 400.0), area), Rect::new(200.0, 50.0, 200.0, 200.0));
        assert_eq!(fit((1600.0, 400.0), area), Rect::new(100.0, 100.0, 400.0, 100.0));
        assert_eq!(fit((100.0, 50.0), area), Rect::new(250.0, 125.0, 100.0, 50.0));
        assert_eq!(fit((0.0, 0.0), area).w, 0.0);
    }

    #[test]
    fn only_the_part_in_sight_is_shown() {
        let view = Rect::new(0.0, 100.0, 1000.0, 500.0);
        let picture = Rect::new(10.0, 50.0, 400.0, 200.0);
        let (to, from) = crop(picture, view, (800.0, 400.0)).unwrap();
        assert_eq!(to, Rect::new(10.0, 100.0, 400.0, 150.0));
        assert_eq!(from, Rect::new(0.0, 100.0, 800.0, 300.0));
        assert!(crop(Rect::new(10.0, 700.0, 400.0, 200.0), view, (800.0, 400.0)).is_none());
        assert!(crop(Rect::new(10.0, 200.0, 0.0, 0.0), view, (0.0, 0.0)).is_none());
    }

    #[test]
    fn a_click_switches_to_the_window_even_if_the_list_changed_meanwhile() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        page.load(vec![tile(1, r"E:\a"), tile(2, r"E:\b")], &config);
        let area = page.pictures(&f, &config)[1].1;
        page.hits.add(area, Hit::Tile(2));
        let (x, y) = (area.x + 5.0, area.y + 5.0);
        let click = |page: &mut OverviewPage, config: &mut Config, between: Vec<Tile>| {
            with_context(config, |cx| page.mouse(Mouse::Down(x, y), &f, cx));
            page.load(between, config);
            match with_context(config, |cx| page.mouse(Mouse::Up, &f, cx)) {
                Effect::Run(Command::SwitchTo(id)) => Some(id),
                _ => None,
            }
        };
        let both = vec![tile(1, r"E:\a"), tile(2, r"E:\b")];
        assert_eq!(click(&mut page, &mut config, both), Some(2));
        page.hits.add(area, Hit::Tile(2));
        assert_eq!(click(&mut page, &mut config, vec![tile(1, r"E:\a")]), None);
    }

    #[test]
    fn dragging_a_picture_moves_it_and_does_not_switch() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        let tiles = || (1..=4).map(|id| tile(id, r"E:\a")).collect::<Vec<_>>();
        page.load(tiles(), &config);
        let places = page.pictures(&f, &config);
        let middle = |i: usize| (places[i].1.x + 100.0, places[i].1.y + 100.0);
        for (id, area) in &places {
            page.hits.add(*area, Hit::Tile(*id));
        }
        with_context(&mut config, |cx| {
            let (x, y) = middle(0);
            page.mouse(Mouse::Down(x, y), &f, cx);
            // the hand is never quite still
            page.mouse(Mouse::Move(x + 3.0, y - 2.0), &f, cx);
            assert_eq!(ids(&page), [1, 2, 3, 4]);
            assert!(matches!(page.mouse(Mouse::Up, &f, cx), Effect::Run(Command::SwitchTo(1))));

            page.mouse(Mouse::Down(x, y), &f, cx);
            page.mouse(Mouse::Move(middle(1).0, middle(1).1), &f, cx);
            page.mouse(Mouse::Move(middle(3).0, middle(3).1), &f, cx);
            assert_eq!(ids(&page), [2, 3, 4, 1]);
            // between the pictures and outside nothing happens
            page.mouse(Mouse::Move(-50.0, 5_000.0), &f, cx);
            assert_eq!(ids(&page), [2, 3, 4, 1]);
            assert!(!matches!(page.mouse(Mouse::Up, &f, cx), Effect::Run(_)));
            // the button is up again
            page.mouse(Mouse::Move(middle(0).0, middle(0).1), &f, cx);
            assert_eq!(ids(&page), [2, 3, 4, 1]);
        });
        // another look at what is open does not put them back
        page.load(tiles(), &config);
        assert_eq!(ids(&page), [2, 3, 4, 1]);
    }

    #[test]
    fn a_drag_ends_when_the_button_was_released_over_another_program() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        page.load((1..=4).map(|id| tile(id, r"E:\a")).collect(), &config);
        let places = page.pictures(&f, &config);
        page.hits.add(places[0].1, Hit::Tile(1));
        let at = |i: usize| (places[i].1.x + 100.0, places[i].1.y + 100.0);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(at(0).0, at(0).1), &f, cx);
            page.mouse(Mouse::Move(at(1).0, at(1).1), &f, cx);
            page.mouse(Mouse::Lost, &f, cx);
            page.mouse(Mouse::Move(at(3).0, at(3).1), &f, cx);
        });
        assert_eq!(ids(&page), [2, 1, 3, 4]);
    }

    #[test]
    fn a_window_that_closes_while_it_is_dragged_is_gone() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        page.load(vec![tile(1, r"E:\a"), tile(2, r"E:\b"), tile(3, r"E:\c")], &config);
        let places = page.pictures(&f, &config);
        page.hits.add(places[0].1, Hit::Tile(1));
        let at = |i: usize| (places[i].1.x + 100.0, places[i].1.y + 100.0);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(at(0).0, at(0).1), &f, cx);
            page.mouse(Mouse::Move(at(1).0, at(1).1), &f, cx);
        });
        page.load(vec![tile(2, r"E:\b"), tile(3, r"E:\c")], &config);
        with_context(&mut config, |cx| page.mouse(Mouse::Move(at(0).0, at(0).1), &f, cx));
        assert_eq!(ids(&page), [2, 3]);
    }

    #[test]
    fn only_a_symbol_on_its_own_is_left_out_of_a_title() {
        assert_eq!(without_mark("✳ 修复 登录"), "修复 登录");
        assert_eq!(without_mark("◐ Fix it"), "Fix it");
        assert_eq!(without_mark("A plan"), "A plan");
        assert_eq!(without_mark("修 复"), "修 复");
        assert_eq!(without_mark("(draft) x"), "(draft) x");
        assert_eq!(without_mark("✳"), "✳");
    }

    #[test]
    fn keys_walk_through_the_windows() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        page.load(vec![tile(1, r"E:\a"), tile(2, r"E:\b"), tile(3, r"E:\c")], &config);
        with_context(&mut config, |cx| {
            let mut press = |key| page.key(key, &f, cx);
            assert!(matches!(press(ListKey::Enter), Effect::Run(Command::SwitchTo(1))));
            press(ListKey::Down);
            press(ListKey::Down);
            press(ListKey::Down);
            assert!(matches!(press(ListKey::Enter), Effect::Run(Command::SwitchTo(3))));
            press(ListKey::Up);
            assert!(matches!(press(ListKey::Enter), Effect::Run(Command::SwitchTo(2))));
        });
        // the current one was closed
        page.load(vec![tile(1, r"E:\a"), tile(3, r"E:\c")], &config);
        assert_eq!(page.current, Some(1));
    }
}
