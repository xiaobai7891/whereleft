//! The "overview" page: a live picture of every open terminal.

use super::dialog::Dialog;
use std::path::PathBuf;

use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pointer, Prompt, draw_header, switch_embedding,
};
use super::popup::{MenuItem, SKETCH};
use super::scroll::Scroll;
use super::web_strip::WebStrip;
use super::widgets::{self, Hits, STILL_A_CLICK};
use crate::agents::{Agent, Session, State, next_waiting, waiting_in};
use crate::board::{Block, Divider, Part, Side, Template, everyone};
use crate::browsers::Web;
use crate::capture::ProcId;
use crate::config::{Config, Layout};
use crate::history::path_key;
use crate::names;
use crate::overview::Tile;
use crate::text::{self, Lang, Text, t};
use crate::win::time;

const GAP: f32 = 16.0;
const LABEL: f32 = 28.0;
/// Above and below what fills the page.
const TOP: f32 = 4.0;
const BOTTOM: f32 = 16.0;
/// Height of a picture relative to its width; two rows fit into the window as it opens first.
const SHAPE: f32 = 0.53;
pub const MOST_COLUMNS: usize = 4;
/// The smallest block that borders can be moved to, with its label and its half of the gaps around it.
const LEAST: (f32, f32) = (160.0, 100.0);
/// The free grid forgets those that are closed when it has more places than that.
const MOST_PLACES: usize = 24;
/// About the shape of the page, for deciding whether to put terminals side by side.
const PAGE: Rect = Rect::new(0.0, 0.0, 900.0, 540.0);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Layout,
    Template,
    Embed,
    Arrange,
    NextWaiting,
    Reminders,
    /// `Tile::id`.
    Tile(isize),
    /// The name of the sessions in it.
    Name(isize),
    /// By its place in the list of `dividers`.
    Divider(usize),
    Thumb,
}

/// A place in the free grid.
#[derive(Clone, Debug, PartialEq)]
struct Slot {
    /// `Tile::id`, or something negative before it was ever open.
    id: isize,
    /// `history::path_key` of its first folder.
    key: String,
}

/// Which part of another terminal's place the dragged one gets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    /// They trade places.
    All,
    Half(Side),
}

impl Zone {
    fn at(area: Rect, x: f32, y: f32) -> Self {
        const EDGE: f32 = 0.25;
        let (across, down) = ((x - area.x) / area.w, (y - area.y) / area.h);
        let sides = [
            (across, Side::Left),
            (down, Side::Top),
            (1.0 - across, Side::Right),
            (1.0 - down, Side::Bottom),
        ];
        let (distance, side) = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        if distance < EDGE { Self::Half(side) } else { Self::All }
    }

    /// The part it takes, and the part that is left.
    fn split(self, area: Rect) -> (Rect, Rect) {
        let Rect { x, y, w, h } = area;
        let left = (Rect::new(x, y, w / 2.0, h), Rect::new(x + w / 2.0, y, w / 2.0, h));
        let top = (Rect::new(x, y, w, h / 2.0), Rect::new(x, y + h / 2.0, w, h / 2.0));
        match self {
            Self::All => (area, Rect::new(x, y, 0.0, 0.0)),
            Self::Half(Side::Left) => left,
            Self::Half(Side::Right) => (left.1, left.0),
            Self::Half(Side::Top) => top,
            Self::Half(Side::Bottom) => (top.1, top.0),
        }
    }
}

/// Where a terminal goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    /// `Tile::id`.
    pub id: isize,
    pub area: Rect,
    /// The rest is what a dragged one would take.
    pub seen: Rect,
    /// Too small to work in. It keeps this size meanwhile, the one it has when it is worked in.
    pub parked: Option<(f32, f32)>,
}

#[derive(Default)]
pub struct OverviewPage {
    loaded: bool,
    tiles: Vec<Tile>,
    current: Option<isize>,
    /// The session that was gone to last because it was waiting.
    visited: Option<ProcId>,
    /// The IDs of the sessions that are getting a name.
    naming: Vec<String>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    /// Where the button went down on a picture, until it has become a drag.
    grabbed: Option<(f32, f32)>,
    /// The picture that is being moved, by `Tile::id`.
    dragged: Option<isize>,
    /// Where it goes when it is let go.
    target: Option<(isize, Zone)>,
    /// The borders that are being moved: two where they meet.
    held: Vec<usize>,
    /// Some have been, and that is not saved yet.
    has_moved: bool,
    pointer: Pointer,
    /// The free grid the way the user arranged it, with the places of terminals that have been closed.
    board: Option<Block<Slot>>,
    scroll: Scroll,
    webs: WebStrip,
}

impl OverviewPage {
    /// Windows that are known already stay where they are. New ones follow, favorites first.
    pub fn load(&mut self, mut tiles: Vec<Tile>, config: &Config) {
        let place = |id| self.tiles.iter().position(|tile| tile.id == id).unwrap_or(usize::MAX);
        tiles.sort_by_key(|tile| (place(tile.id), !is_favorite(tile, config)));
        let ids = |tiles: &[Tile]| tiles.iter().map(|tile| tile.id).collect::<Vec<_>>();
        if ids(&self.tiles) != ids(&tiles) {
            // a click must not reach the picture that used to be there, and the borders are other ones now
            self.hits.clear();
            self.held.clear();
        }
        self.loaded = true;
        self.tiles = tiles;
        if !self.tiles.iter().any(|tile| Some(tile.id) == self.current) {
            self.current = self.tiles.first().map(|tile| tile.id);
        }
        self.update_board(config);
    }

    pub fn load_webs(&mut self, webs: Vec<Web>, sessions: &[Session], config: &Config) {
        let before = self.webs.height(config);
        self.webs.load(webs, sessions);
        if self.webs.height(config) != before {
            // everything above has moved
            self.hits.clear();
        }
    }

    /// The page with room for the browsers, if there are any.
    pub fn frame(&self, whole: Frame, config: &Config) -> Frame {
        whole.with_footer(self.webs.height(config))
    }

    /// Where the pictures of the browsers go, by window, and the part of the page in which they can be seen.
    pub fn web_pictures(&self, f: &Frame, config: &Config) -> (Vec<(isize, Rect)>, Rect) {
        f.footer.map_or_else(Default::default, |area| self.webs.pictures(area, config))
    }

    /// The window that gets the keyboard.
    pub fn workplace(&self, config: &Config) -> Option<isize> {
        if is_one_large(config) { self.tiles.first().map(|tile| tile.id) } else { self.current }
    }

    pub fn select(&mut self, id: isize) {
        self.current = Some(id);
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// The user wants to work in this one next.
    pub fn bring(&mut self, id: isize, f: &Frame, config: &Config) {
        if is_one_large(config) {
            self.enlarge(id);
        }
        self.current = Some(id);
        self.reveal(id, f, config);
    }

    pub fn is_embeddable(&self, id: isize) -> bool {
        self.tiles.iter().any(|tile| tile.id == id && tile.embeddable)
    }

    /// Where the pictures go, whether in sight or not.
    pub fn pictures(&self, f: &Frame, config: &Config) -> Vec<Picture> {
        let cells = self.cells(f, config);
        let large = cells.first().map(|(_, cell)| (cell.w, cell.h - LABEL)).filter(|_| is_one_large(config));
        let picture = |(i, (id, cell)): (usize, (isize, Rect))| {
            let area = picture_in(cell);
            let seen = match self.target {
                Some((target, zone)) if target == id => zone.split(area).1,
                _ => area,
            };
            Picture { id, area, seen, parked: large.filter(|_| i > 0) }
        };
        cells.into_iter().enumerate().map(picture).collect()
    }

    /// The pictures together with their labels.
    fn cells(&self, f: &Frame, config: &Config) -> Vec<(isize, Rect)> {
        let ids = self.tiles.iter().map(|tile| tile.id);
        match config.overview_layout {
            Layout::Columns => {
                let grid = Grid::new(f, config);
                ids.enumerate().map(|(i, id)| (id, grid.cell(i, self.scroll.offset))).collect()
            }
            Layout::Free => {
                let Some(board) = self.full_board() else { return vec![] };
                board
                    .areas(page_area(f), &|slot| self.is_open(slot))
                    .into_iter()
                    .map(|(slot, area)| (slot.id, within_gaps(area)))
                    .collect()
            }
            Layout::LargeLeft | Layout::LargeTop => {
                let count = self.tiles.len().saturating_sub(1);
                if count == 0 {
                    return ids.map(|id| (id, within_gaps(page_area(f)))).collect();
                }
                let [large, rest] = split(count, f, config);
                let large = within_gaps(large);
                let small = pack(count, within_gaps(rest), shape_of(large));
                ids.zip(std::iter::once(large).chain(small)).collect()
            }
        }
    }

    /// The borders that can be moved.
    fn dividers(&self, f: &Frame, config: &Config) -> Vec<Divider> {
        match config.overview_layout {
            Layout::Columns => vec![],
            Layout::Free => {
                let dividers = |board: Block<Slot>| board.dividers(page_area(f), &|slot| self.is_open(slot));
                self.full_board().map(dividers).unwrap_or_default()
            }
            _ if self.tiles.len() < 2 => vec![],
            _ => {
                let [_, rest] = split(self.tiles.len() - 1, f, config);
                let upright = config.overview_layout == Layout::LargeLeft;
                let line = match upright {
                    true => Rect::new(rest.x, rest.y, 0.0, rest.h),
                    false => Rect::new(rest.x, rest.y, rest.w, 0.0),
                };
                vec![Divider { line, upright }]
            }
        }
    }

    fn dividers_at(&self, x: f32, y: f32, f: &Frame, config: &Config) -> Vec<usize> {
        let dividers = self.dividers(f, config).into_iter().enumerate();
        dividers.filter(|(_, divider)| grip(divider).contains(x, y)).map(|(i, _)| i).collect()
    }

    fn pointer_for(&self, dividers: &[usize], f: &Frame, config: &Config) -> Pointer {
        let all = self.dividers(f, config);
        let has =
            |upright| dividers.iter().any(|i| all.get(*i).is_some_and(|divider| divider.upright == upright));
        match (has(true), has(false)) {
            (true, true) => Pointer::SizeBoth,
            (true, false) => Pointer::SizeAcross,
            (false, true) => Pointer::SizeDown,
            (false, false) => Pointer::Arrow,
        }
    }

    fn move_dividers(&mut self, to: (f32, f32), f: &Frame, config: &mut Config) {
        self.has_moved = true;
        if config.overview_layout == Layout::Free {
            let Some(mut board) = self.full_board() else { return };
            for i in &self.held {
                board.move_divider(*i, page_area(f), to, LEAST, &|slot| self.is_open(slot));
            }
            self.board = Some(board);
        } else {
            let mut halves = halves(config);
            halves.move_divider(0, page_area(f), to, LEAST, &everyone);
            if let Block::Row(parts) | Block::Column(parts) = halves {
                config.overview_share = parts[0].share;
            }
        }
        self.hits.clear();
    }

    /// The arrangement of the user, in which terminals that are closed still have their places. New ones get a
    /// part of the largest block, but only become a part of the arrangement when the user changes it.
    fn full_board(&self) -> Option<Block<Slot>> {
        let is_open = |slot: &Slot| self.is_open(slot);
        let known: Vec<isize> =
            self.board.iter().flat_map(|board| board.items()).map(|slot| slot.id).collect();
        let is_new = |tile: &&Tile| !known.contains(&tile.id);
        let new = self.tiles.iter().filter(is_new).map(slot_of);
        match self.board.clone() {
            Some(board) if board.has(&is_open) => Some(new.fold(board, |board, slot| {
                let Some((neighbor, side)) = board.largest(PAGE, &is_open) else { return board };
                let neighbor = neighbor.clone();
                board.put_beside(&neighbor, slot, side)
            })),
            closed => {
                let even = Template::Even.lay_out(new.collect(), PAGE)?;
                Some(match closed {
                    Some(closed) => even.beside(closed),
                    None => even,
                })
            }
        }
    }

    fn is_open(&self, slot: &Slot) -> bool {
        self.tiles.iter().any(|tile| tile.id == slot.id)
    }

    /// Terminals go back to where their folder had a place.
    fn update_board(&mut self, config: &Config) {
        if config.overview_layout != Layout::Free {
            return;
        }
        let mut unknown = 0;
        let mut closed = |key| {
            unknown -= 1;
            Slot { id: unknown, key }
        };
        let saved = || config.overview_board.clone()?.keep(&|_| true).map(|board| board.map(&mut closed));
        let Some(mut board) = self.board.take().or_else(saved) else { return };
        for new in self.tiles.iter().map(slot_of) {
            let mut slots = board.items_mut();
            if new.key.is_empty() || slots.iter().any(|slot| slot.id == new.id) {
                continue;
            }
            if let Some(slot) = slots.iter_mut().find(|slot| slot.key == new.key && !self.is_open(slot)) {
                slot.id = new.id;
            }
        }
        self.board = Some(board);
    }

    fn save_board(&mut self, board: Option<Block<Slot>>, config: &mut Config) -> Effect {
        // a terminal may have gone to another folder since it got its place
        let mut now = |slot: Slot| self.tiles.iter().find(|tile| tile.id == slot.id).map_or(slot, slot_of);
        let is_full = board.as_ref().is_some_and(|board| board.items().len() > MOST_PLACES);
        let wanted = |slot: &Slot| self.is_open(slot) || !is_full && !slot.key.is_empty();
        self.board = board.and_then(|board| board.keep(&wanted)).map(|board| board.map(&mut now));
        config.overview_board = self.board.clone().map(|board| board.map(&mut |slot| slot.key));
        self.hits.clear();
        Effect::Save
    }

    /// Everything on the page that can be clicked or moved, except for the controls.
    fn add_hits(&mut self, f: &Frame, config: &Config) {
        self.hits.clear();
        for (id, cell) in self.cells(f, config) {
            self.hits.add(cell.clip(f.body), Hit::Tile(id));
        }
        for (i, divider) in self.dividers(f, config).iter().enumerate() {
            self.hits.add(grip(divider), Hit::Divider(i));
        }
    }

    /// The terminal the user wants to work in trades places with the large one.
    fn enlarge(&mut self, id: isize) {
        if let Some(i) = self.tiles.iter().position(|tile| tile.id == id) {
            self.tiles.swap(0, i);
            self.current = Some(id);
            self.hits.clear();
        }
    }

    fn open(&mut self, id: isize, config: &Config) -> Effect {
        if self.workplace(config) != Some(id) && is_one_large(config) {
            self.enlarge(id);
            return Effect::Redraw;
        }
        self.current = Some(id);
        Effect::Run(Command::SwitchTo(id))
    }

    /// Those that wait and whose terminal is here.
    fn waiting<'a>(&self, sessions: &'a [Session]) -> Vec<&'a Session> {
        let is_here = |session: &&Session| self.tiles.iter().any(|tile| tile.agents.contains(&session.proc));
        sessions.iter().filter(|session| session.is_waiting()).filter(is_here).collect()
    }

    fn ask_for_name(&mut self, id: isize, cx: &Context) -> Effect {
        let Some(tile) = self.tiles.iter().find(|tile| tile.id == id) else { return Effect::None };
        self.naming = sessions_in(tile, cx).map(|session| session.id.clone()).collect();
        let dialog = Dialog {
            title: t(cx.lang, Text::SessionName).into(),
            text: vec![t(cx.lang, Text::AskSessionName).into()],
            input: Some(session_names(tile, cx).first().copied().unwrap_or_default().into()),
            ok: t(cx.lang, Text::Ok).into(),
            cancel: Some(t(cx.lang, Text::Cancel).into()),
        };
        Effect::Run(Command::Ask { prompt: Prompt::SessionName, dialog })
    }

    /// The window in which this session runs.
    pub fn tile_of(&self, process: ProcId) -> Option<&Tile> {
        self.tiles.iter().find(|tile| tile.agents.contains(&process))
    }

    /// The next of these sessions that waits for the user.
    pub fn visit_next<'a>(&mut self, sessions: impl IntoIterator<Item = &'a Session>) -> Option<ProcId> {
        let next = next_waiting(sessions, self.visited)?.proc;
        self.visited = Some(next);
        Some(next)
    }

    /// Goes to the terminal of a session that waits for the user, each time to another one.
    pub fn go_to_next(&mut self, f: &Frame, cx: &Context) -> Effect {
        let Some(process) = self.visit_next(self.waiting(cx.sessions)) else { return Effect::None };
        let Some(tile) = self.tile_of(process) else { return Effect::None };
        let (id, embeddable) = (tile.id, tile.embeddable);
        let has_to_move = is_one_large(cx.config) && self.workplace(cx.config) != Some(id);
        self.bring(id, f, cx.config);
        if has_to_move && cx.config.embed_terminals && embeddable {
            // gets the keyboard once it is in its place
            return Effect::Redraw;
        }
        Effect::Run(Command::SwitchTo(id))
    }

    /// Only columns can be longer than the page.
    fn reveal(&mut self, id: isize, f: &Frame, config: &Config) {
        let cell = self.cells(f, config).into_iter().find(|(other, _)| *other == id);
        if let Some((_, cell)) = cell.filter(|_| config.overview_layout == Layout::Columns) {
            let top = cell.y + self.scroll.offset - f.body.y;
            self.scroll.reveal(top - TOP, cell.h + 2.0 * TOP, f.body.h);
        }
    }

    /// Lets go of the picture that is being moved.
    fn drop(&mut self, config: &mut Config) -> Effect {
        let (Some(id), Some((target, zone))) = (self.dragged.take(), self.target.take()) else {
            return Effect::Redraw;
        };
        if config.overview_layout != Layout::Free {
            let place = |id| self.tiles.iter().position(|tile| tile.id == id);
            if let (Some(a), Some(b)) = (place(id), place(target)) {
                self.tiles.swap(a, b);
                self.hits.clear();
            }
            return Effect::Redraw;
        }
        let Some(mut board) = self.full_board() else { return Effect::Redraw };
        let slot = |id| board.items().into_iter().find(|slot| slot.id == id).cloned();
        let (Some(moved), Some(target)) = (slot(id), slot(target)) else { return Effect::Redraw };
        match zone {
            Zone::All => board.swap(&moved, &target),
            Zone::Half(side) => {
                let Some(rest) = board.keep(&|slot| *slot != moved) else { return Effect::Redraw };
                board = rest.put_beside(&target, moved, side);
            }
        }
        self.save_board(Some(board), config)
    }

    /// Moves the picture that was taken hold of to where the mouse is. Returns whether one is being dragged.
    fn drag(&mut self, x: f32, y: f32, f: &Frame, config: &Config) -> bool {
        if let (Some(Hit::Tile(id)), Some((from_x, from_y))) = (self.pressed, self.grabbed)
            && (x - from_x).abs().max((y - from_y).abs()) > STILL_A_CLICK
        {
            self.pressed = None;
            self.grabbed = None;
            self.dragged = Some(id);
            self.current = Some(id);
        }
        let Some(id) = self.dragged else { return false };
        let under_mouse = self.cells(f, config).into_iter().find(|(_, cell)| cell.contains(x, y));
        let under_mouse = under_mouse.filter(|(other, _)| *other != id);
        if config.overview_layout != Layout::Columns {
            let is_free = config.overview_layout == Layout::Free;
            let zone = |cell| if is_free { Zone::at(cell, x, y) } else { Zone::All };
            self.target = under_mouse.map(|(other, cell)| (other, zone(cell)));
            return true;
        }
        // the others make room at once
        let place = |id| self.tiles.iter().position(|tile| tile.id == id);
        if let (Some(from), Some(to)) = (place(id), under_mouse.and_then(|(other, _)| place(other))) {
            let tile = self.tiles.remove(from);
            self.tiles.insert(to, tile);
            self.hits.clear();
        }
        true
    }

    fn let_go(&mut self) {
        self.scroll.release();
        self.pressed = None;
        self.grabbed = None;
        self.dragged = None;
        self.target = None;
        self.held.clear();
        self.has_moved = false;
    }

    /// Returns where the name of its sessions can be changed.
    fn draw_tile(&self, c: &Canvas, tile: &Tile, cell: Rect, cx: &Context) -> Option<Rect> {
        let mut left = cell.x;
        let mut right = cell.right();
        let waiting = waiting_in(cx.sessions, &tile.agents);
        if let Some(session @ Session { state: State::Waiting(wait), .. }) = waiting {
            let label = text::needs(cx.lang, (*wait).into(), session.lasted_ms(time::now_ms()));
            let area = Rect::new(cell.x, cell.y, cell.w, LABEL);
            c.text(TextStyle::Detail, &label, area, Align::Right, cx.theme.wait);
            right -= c.width(TextStyle::Detail, &label) + 16.0;
        }
        if is_favorite(tile, cx.config) {
            widgets::star(c, cx.theme, Rect::new(left, cell.y, 14.0, LABEL), true, false, false);
            left += 20.0;
        }
        let notes: Vec<&str> = tile
            .dirs
            .iter()
            .filter_map(|dir| cx.config.notes.get(&path_key(dir)).map(String::as_str))
            .collect();
        let folder = name_of(tile, cx);
        let task = if tile.agents.is_empty() {
            ""
        } else {
            task_in(&tile.title, text::without_isolated_mark(&folder))
        };
        let write = |left: &mut f32, style, words: &str, color| {
            let rest = Rect::new(*left, cell.y, right - *left, LABEL);
            // less than that is no more than an ellipsis
            if !words.is_empty() && rest.w > 24.0 {
                c.text(style, words, rest, Align::Left, color);
                *left += c.width(style, words) + 10.0;
            }
        };
        write(&mut left, TextStyle::BodyStrong, &folder, cx.theme.text);
        let labels: Vec<&str> =
            tile.kinds.iter().map(|agent| agent.label()).filter(|label| !label.is_empty()).collect();
        write(&mut left, TextStyle::Detail, &labels.join(text::comma(cx.lang)), cx.theme.muted);
        let name = session_names(tile, cx).join(text::comma(cx.lang));
        let area = Rect::new(left - 4.0, cell.y, c.width(TextStyle::Detail, &name).max(12.0) + 8.0, LABEL);
        let area = area.clip(Rect::new(cell.x, cell.y, (right - cell.x).max(0.0), LABEL));
        let area = Some(area).filter(|area| area.w > 16.0 && sessions_in(tile, cx).next().is_some());
        if let Some(area) = area {
            let hover = self.hits.is_over(area);
            if hover {
                c.fill(area.center(area.w, 20.0), 4.0, cx.theme.hover);
            }
            if name.is_empty() {
                let color = if hover { cx.theme.text } else { cx.theme.edge };
                c.icon(TextStyle::Icon12, "\u{e70f}", Rect::new(left, cell.y, 12.0, LABEL), color);
                left += 22.0;
            }
        }
        write(&mut left, TextStyle::Detail, &name, cx.theme.text);
        write(&mut left, TextStyle::Detail, tile.branch.as_deref().unwrap_or_default(), cx.theme.muted);
        write(&mut left, TextStyle::Detail, &notes.join(text::comma(cx.lang)), cx.theme.text);
        write(&mut left, TextStyle::Detail, task, cx.theme.muted);

        let picture = picture_in(cell);
        c.fill(picture, 0.0, cx.theme.rail);
        let edge = match self.current == Some(tile.id) {
            _ if self.hits.under_mouse() == Some(Hit::Tile(tile.id)) => cx.theme.accent,
            _ if waiting.is_some() => cx.theme.wait,
            true => cx.theme.muted,
            false => cx.theme.edge,
        };
        c.outline(picture, 0.0, edge);
        if let Some((_, zone)) = self.target.filter(|(target, _)| *target == tile.id) {
            let (taken, _) = zone.split(picture);
            c.fill(taken, 0.0, cx.theme.selected);
            c.outline(taken, 0.0, cx.theme.accent);
        }
        area
    }

    /// From right to left.
    fn draw_controls(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let title = c.width(TextStyle::Title, t(cx.lang, Text::Overview));
        let leftmost = f.header.x + MARGIN + title + 16.0;
        let mut right = f.header.right() - MARGIN;
        let mut place = |width: f32| {
            let area = widgets::control(f.header, right, width);
            right = area.x - 8.0;
            area
        };

        // does not change its width with the choice
        let labels = choices().map(|choice| label_of(cx.lang, choice));
        let widths = labels.iter().map(|label| widgets::drop_down_width(c.fonts(), label));
        let area = place(widths.fold(0.0, f32::max));
        let hover = self.hits.add(area, Hit::Layout);
        widgets::drop_down(c, cx.theme, area, &labels[chosen_in(cx.config)], hover);

        if cx.config.overview_layout == Layout::Free {
            let label = t(cx.lang, Text::Templates);
            let area = place(widgets::drop_down_width(c.fonts(), label));
            let hover = self.hits.add(area, Hit::Template);
            widgets::drop_down(c, cx.theme, area, label, hover);
        }
        let label = t(cx.lang, Text::EmbedHere);
        let width = widgets::switch_width(c, label);
        let area = place(width + 8.0);
        let hover = self.hits.add(area, Hit::Embed);
        let area = Rect { w: width, ..area };
        widgets::switch(c, cx.theme, area, label, cx.config.embed_terminals, hover);
        let waiting = self.waiting(cx.sessions).len();
        if waiting > 0 {
            let label = text::counted(cx.lang, Text::NextWaiting, waiting);
            let area = place(widgets::plain_button_width(c, &label));
            if area.x >= leftmost {
                let hover = self.hits.add(area, Hit::NextWaiting);
                widgets::urgent_button(c, cx.theme, area, &label, hover);
            }
        }
        if let Some((label, is_certain)) = self.trouble(cx.sessions) {
            let label = t(cx.lang, label);
            let area = place(c.width(TextStyle::Detail, label) + 8.0);
            if area.x >= leftmost {
                let color = if is_certain { cx.theme.bad } else { cx.theme.muted };
                c.text(TextStyle::Detail, label, area, Align::Left, color);
            }
        }
        let label = t(cx.lang, Text::ReminderSettings);
        let area = place(widgets::plain_button_width(c, label));
        if area.x >= leftmost {
            let hover = self.hits.add(area, Hit::Reminders);
            widgets::plain_button(c, cx.theme, area, label, hover);
        }
        // they are not on the desktop when they are in here
        if !cx.config.embed_terminals {
            let label = t(cx.lang, Text::Arrange);
            let area = place(widgets::plain_button_width(c, label));
            if area.x >= leftmost {
                let hover = self.hits.add(area, Hit::Arrange);
                widgets::plain_button(c, cx.theme, area, label, hover);
            }
        }
    }

    /// What is wrong with the reminders, and whether that is certain.
    fn trouble(&self, sessions: &[Session]) -> Option<(Text, bool)> {
        if sessions.iter().any(|session| session.state == State::Unknown) {
            return Some((Text::UnknownState, true));
        }
        let has_claude = || self.tiles.iter().any(|tile| tile.kinds.contains(&Agent::Claude));
        (sessions.is_empty() && has_claude()).then_some((Text::NoSessionState, false))
    }

    fn menu(&self, hit: Hit, cx: &Context) -> Effect {
        let (id, items) = match hit {
            Hit::Layout => {
                let item = |(i, choice)| {
                    MenuItem::new(label_of(cx.lang, choice), i == chosen_in(cx.config))
                        .with_sketch(sketch_of(choice))
                };
                (MenuId::Layout, choices().into_iter().enumerate().map(item).collect())
            }
            _ => {
                let item = |template: Template| {
                    let blocks = template.lay_out((0..4).collect(), SKETCH);
                    let areas = blocks.iter().flat_map(|board| board.areas(SKETCH, &everyone));
                    let sketch = areas.map(|(_, area)| area);
                    MenuItem::new(t(cx.lang, name_of_template(template)), false).with_sketch(sketch.collect())
                };
                (MenuId::Template, Template::ALL.map(item).into())
            }
        };
        match self.hits.area(hit) {
            Some(anchor) => Effect::Run(Command::Menu { id, anchor, items }),
            None => Effect::None,
        }
    }
}

/// Those that keep a record. There may be more, started by one of them.
fn sessions_in<'a>(tile: &'a Tile, cx: &'a Context) -> impl Iterator<Item = &'a Session> {
    cx.sessions.iter().filter(|session| tile.agents.contains(&session.proc))
}

/// Without repetitions.
fn session_names<'a>(tile: &'a Tile, cx: &'a Context) -> Vec<&'a str> {
    let mut list = vec![];
    for name in sessions_in(tile, cx).map(|session| names::name_of(&cx.config.session_names, session)) {
        if !name.is_empty() && !list.contains(&name) {
            list.push(name);
        }
    }
    list
}

fn slot_of(tile: &Tile) -> Slot {
    Slot { id: tile.id, key: tile.dirs.first().map(|dir| path_key(dir)).unwrap_or_default() }
}

fn is_one_large(config: &Config) -> bool {
    matches!(config.overview_layout, Layout::LargeLeft | Layout::LargeTop)
}

/// The layouts the menu offers, and the number of columns where that matters.
fn choices() -> [(Layout, usize); MOST_COLUMNS + 3] {
    let columns = |i: usize| (Layout::Columns, i + 1);
    [
        columns(0),
        columns(1),
        columns(2),
        columns(3),
        (Layout::LargeLeft, 0),
        (Layout::LargeTop, 0),
        (Layout::Free, 0),
    ]
}

/// Which of the `choices` it is.
fn chosen_in(config: &Config) -> usize {
    match config.overview_layout {
        Layout::Columns => config.overview_columns.clamp(1, MOST_COLUMNS) - 1,
        layout => choices().iter().position(|(other, _)| *other == layout).unwrap_or_default(),
    }
}

fn label_of(lang: Lang, (layout, columns): (Layout, usize)) -> String {
    match layout {
        Layout::Columns => text::columns(lang, columns),
        Layout::LargeLeft => t(lang, Text::LargeAndRight).into(),
        Layout::LargeTop => t(lang, Text::LargeAndBelow).into(),
        Layout::Free => t(lang, Text::FreeGrid).into(),
    }
}

fn name_of_template(template: Template) -> Text {
    match template {
        Template::Even => Text::Even,
        Template::LargeLeft => Text::LargeLeft,
        Template::LargeTop => Text::LargeTop,
        Template::LargeMiddle => Text::LargeMiddle,
        Template::SideBySide => Text::SideBySide,
    }
}

fn sketch_of((layout, columns): (Layout, usize)) -> Vec<Rect> {
    let part = |share, block| Part { share, block };
    let line =
        |count: usize| (0..count).map(|_| part(1.0 / count as f32, Block::One(()))).collect::<Vec<_>>();
    let board = match layout {
        Layout::Columns => {
            Block::Column(vec![part(0.5, Block::Row(line(columns))), part(0.5, Block::Row(line(columns)))])
        }
        Layout::LargeLeft => Block::Row(vec![part(0.7, Block::One(())), part(0.3, Block::Column(line(3)))]),
        Layout::LargeTop => Block::Column(vec![part(0.65, Block::One(())), part(0.35, Block::Row(line(4)))]),
        Layout::Free => {
            let uneven =
                |first| Block::Column(vec![part(first, Block::One(())), part(1.0 - first, Block::One(()))]);
            Block::Row(vec![part(0.4, uneven(0.65)), part(0.6, uneven(0.35))])
        }
    };
    board.areas(SKETCH, &everyone).into_iter().map(|(_, area)| area).collect()
}

/// What the borders divide. There is half a gap around every block, so also around the whole.
fn page_area(f: &Frame) -> Rect {
    let (width, height) = (f.header.w - 2.0 * MARGIN, f.body.h - TOP - BOTTOM);
    Rect::new(f.header.x + MARGIN - GAP / 2.0, f.body.y + TOP - GAP / 2.0, width + GAP, height + GAP)
}

fn within_gaps(area: Rect) -> Rect {
    let half = GAP / 2.0;
    Rect::new(area.x + half, area.y + half, (area.w - GAP).max(1.0), (area.h - GAP).max(LABEL + 1.0))
}

fn picture_in(cell: Rect) -> Rect {
    Rect::new(cell.x, cell.y + LABEL, cell.w, cell.h - LABEL)
}

/// Where the mouse can take hold of it.
fn grip(Divider { line, upright }: &Divider) -> Rect {
    match upright {
        true => Rect::new(line.x - GAP / 2.0, line.y, GAP, line.h),
        false => Rect::new(line.x, line.y - GAP / 2.0, line.w, GAP),
    }
}

/// The large terminal and the place for the small ones.
fn halves(config: &Config) -> Block<()> {
    let share = config.overview_share.clamp(0.3, 0.9);
    let parts = [share, 1.0 - share].map(|share| Part { share, block: Block::One(()) }).into();
    if config.overview_layout == Layout::LargeTop { Block::Column(parts) } else { Block::Row(parts) }
}

/// What the large terminal gets and what is left for the small ones, `count` in number. They have the shape of
/// the large one, so there may be room they cannot use. That goes to the large one as well.
fn split(count: usize, f: &Frame, config: &Config) -> [Rect; 2] {
    let halves = halves(config);
    let areas = halves.areas(page_area(f), &everyone);
    let (large, rest) = (areas[0].1, areas[1].1);
    let small = pack(count, within_gaps(rest), shape_of(within_gaps(large)));
    let end = |edge: fn(&Rect) -> f32| small.iter().map(edge).fold(0.0, f32::max) + GAP / 2.0;
    if config.overview_layout == Layout::LargeTop {
        let spare = (rest.bottom() - end(Rect::bottom)).max(0.0);
        return [Rect { h: large.h + spare, ..large }, Rect { y: rest.y + spare, h: rest.h - spare, ..rest }];
    }
    let spare = (rest.right() - end(Rect::right)).max(0.0);
    [Rect { w: large.w + spare, ..large }, Rect { x: rest.x + spare, w: rest.w - spare, ..rest }]
}

/// The height of its picture, relative to the width.
fn shape_of(cell: Rect) -> f32 {
    (cell.h - LABEL) / cell.w
}

/// Pictures of the same shape, height by width, in as many columns as it takes to make them as large as possible.
fn pack(count: usize, area: Rect, shape: f32) -> Vec<Rect> {
    let width = |columns: usize| {
        let rows = count.div_ceil(columns) as f32;
        let height = (area.h + GAP) / rows - GAP - LABEL;
        ((area.w + GAP) / columns as f32 - GAP).min(height / shape).max(1.0)
    };
    let Some(columns) = (1..=count).max_by(|a, b| width(*a).total_cmp(&width(*b)).then(b.cmp(a))) else {
        return vec![];
    };
    let (width, height) = (width(columns), LABEL + width(columns) * shape);
    let cell = |i: usize| {
        let (row, column) = ((i / columns) as f32, (i % columns) as f32);
        Rect::new(area.x + column * (width + GAP), area.y + row * (height + GAP), width, height)
    };
    (0..count).map(cell).collect()
}

fn is_favorite(tile: &Tile, config: &Config) -> bool {
    let favorite = |key| config.favorites.iter().any(|dir| path_key(dir) == key);
    tile.dirs.iter().any(|dir| favorite(path_key(dir)))
}

/// What an agent is working on, from the title it gives to its terminal. `folder` is where that is.
pub fn task_in<'a>(title: &'a str, folder: &str) -> &'a str {
    // Codex and agy put what they need from the user in front, and agy its own name as well
    let after = |title: &'a str, sign: &str| title.split_once(sign).map_or(title, |(_, rest)| rest);
    let title = without_mark(after(after(title, "Action Required | "), "Antigravity CLI · "));
    // Codex ends with the folder
    let task = title.strip_suffix(folder).map(|rest| rest.strip_suffix(" | ").unwrap_or(rest));
    task.filter(|task| task.is_empty() || title.len() - task.len() > folder.len()).unwrap_or(title)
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
    let name = |dir: &PathBuf| dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy().into_owned();
    let mark = |dir: &PathBuf| if tile.isolated.contains(dir) { t(cx.lang, Text::IsolatedMark) } else { "" };
    let names: Vec<_> = tile.dirs.iter().map(|dir| name(dir) + mark(dir)).collect();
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
    fn new(f: &Frame, config: &Config) -> Self {
        let columns = config.overview_columns.clamp(1, MOST_COLUMNS);
        let width = (f.header.w - 2.0 * MARGIN + GAP) / columns as f32 - GAP;
        let (left, top) = (f.header.x + MARGIN, f.body.y + TOP);
        Self { left, top, width, height: LABEL + (width * SHAPE).floor(), columns }
    }

    fn cell(&self, i: usize, scrolled: f32) -> Rect {
        let (row, column) = ((i / self.columns) as f32, (i % self.columns) as f32);
        let x = self.left + column * (self.width + GAP);
        Rect::new(x, self.top + row * (self.height + GAP) - scrolled, self.width, self.height)
    }

    fn content_height(&self, count: usize) -> f32 {
        2.0 * TOP + count.div_ceil(self.columns) as f32 * (self.height + GAP) - GAP
    }
}

/// Only columns can be longer than the page.
fn content_height(count: usize, f: &Frame, config: &Config) -> f32 {
    match config.overview_layout {
        Layout::Columns => Grid::new(f, config).content_height(count),
        _ => 0.0,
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
        if let Some(area) = f.footer {
            self.webs.draw(c, area, cx);
        }
        if self.tiles.is_empty() {
            if self.loaded {
                let area = f.body.center(f.body.w, 20.0);
                c.text(TextStyle::Body, t(cx.lang, Text::NoTerminals), area, Align::Center, cx.theme.muted);
            }
            return;
        }

        let content = content_height(self.tiles.len(), f, cx.config);
        self.scroll.by(0.0, content, f.body.h);
        self.add_hits(f, cx.config);
        let mut names = vec![];
        c.clip(f.body, || {
            for (id, cell) in self.cells(f, cx.config) {
                let tile = self.tiles.iter().find(|tile| tile.id == id);
                if let Some(tile) = tile.filter(|_| cell.bottom() > f.body.y && cell.y < f.body.bottom()) {
                    names.extend(self.draw_tile(c, tile, cell, cx).map(|area| (id, area)));
                }
            }
            for (i, divider) in self.dividers(f, cx.config).iter().enumerate() {
                let hover = self.hits.under_mouse() == Some(Hit::Divider(i)) && self.dragged.is_none();
                if self.held.contains(&i) || self.held.is_empty() && hover {
                    let grip = grip(divider);
                    let line = match divider.upright {
                        true => grip.center(2.0, grip.h - GAP),
                        false => grip.center(grip.w - GAP, 2.0),
                    };
                    c.fill(line, 0.0, cx.theme.accent);
                }
            }
        });
        for (id, area) in names {
            self.hits.add(area.clip(f.body), Hit::Name(id));
        }
        widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
        self.draw_controls(c, f, cx);
    }

    fn pointer(&self) -> Pointer {
        self.pointer
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
        let content = content_height(self.tiles.len(), f, cx.config);
        let is_moving = self.dragged.is_some() || !self.held.is_empty() || self.scroll.is_held();
        if let Some(area) = f.footer.filter(|_| !is_moving) {
            let effect = self.webs.mouse(event, area, cx);
            if !matches!(effect, Effect::None) {
                match event {
                    Mouse::Move(x, y) => {
                        self.hits.moved(Some((x, y)));
                        self.pointer = Pointer::Arrow;
                    }
                    Mouse::Leave => {
                        self.hits.moved(None);
                    }
                    _ => {}
                }
                return effect;
            }
        }
        match event {
            Mouse::Move(x, y) if !self.held.is_empty() => {
                self.move_dividers((x, y), f, cx.config);
                self.hits.moved(Some((x, y)));
                Effect::Redraw
            }
            Mouse::Move(x, y) => {
                let dragged =
                    self.drag(x, y, f, cx.config) || self.scroll.drag(y - f.body.y, content, f.body.h);
                let near = if dragged { vec![] } else { self.dividers_at(x, y, f, cx.config) };
                self.pointer = self.pointer_for(&near, f, cx.config);
                if self.hits.moved(Some((x, y))) || dragged { Effect::Redraw } else { Effect::None }
            }
            Mouse::Leave => {
                if self.hits.moved(None) {
                    Effect::Redraw
                } else {
                    Effect::None
                }
            }
            // the first click has put another terminal there
            Mouse::Double(x, y)
                if is_one_large(cx.config) && matches!(self.hits.press(x, y), Some(Hit::Tile(_))) =>
            {
                self.let_go();
                Effect::None
            }
            Mouse::Down(x, y) | Mouse::Double(x, y) => match self.hits.press(x, y) {
                Some(hit @ (Hit::Layout | Hit::Template)) => self.menu(hit, cx),
                Some(Hit::Divider(_)) => {
                    self.held = self.dividers_at(x, y, f, cx.config);
                    self.pointer = self.pointer_for(&self.held, f, cx.config);
                    Effect::Redraw
                }
                Some(Hit::Thumb) => {
                    self.scroll.grab(y - f.body.y, content, f.body.h);
                    Effect::Redraw
                }
                hit => {
                    self.let_go();
                    self.pressed = hit;
                    self.grabbed = matches!(hit, Some(Hit::Tile(_))).then_some((x, y));
                    Effect::None
                }
            },
            Mouse::Up | Mouse::Lost if self.has_moved => {
                self.let_go();
                if cx.config.overview_layout == Layout::Free {
                    self.save_board(self.full_board(), cx.config)
                } else {
                    Effect::Save
                }
            }
            Mouse::Up if self.dragged.is_some() => {
                self.current = self.dragged;
                let effect = self.drop(cx.config);
                self.let_go();
                effect
            }
            Mouse::Up => {
                let pressed = self.pressed.filter(|hit| self.hits.under_mouse() == Some(*hit));
                self.let_go();
                match pressed {
                    Some(Hit::Tile(id)) => self.open(id, cx.config),
                    Some(Hit::Name(id)) => self.ask_for_name(id, cx),
                    Some(Hit::Embed) => switch_embedding(cx),
                    Some(Hit::NextWaiting) => self.go_to_next(f, cx),
                    Some(Hit::Reminders) => Effect::Run(Command::ReminderSettings),
                    Some(Hit::Arrange) => {
                        let ids = self.cells(f, cx.config).into_iter().map(|(id, _)| id);
                        Effect::Run(Command::Arrange(ids.collect()))
                    }
                    _ => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, content, f.body.h);
                Effect::Redraw
            }
            Mouse::Lost => {
                self.let_go();
                Effect::Redraw
            }
            Mouse::Right(..) => Effect::None,
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, cx: &mut Context) -> Effect {
        let cells = self.cells(f, cx.config);
        let Some(i) = cells.iter().position(|(id, _)| Some(*id) == self.current) else { return Effect::None };
        let last = cells.len() - 1;
        let target = match key {
            ListKey::Enter | ListKey::CtrlEnter => return self.open(cells[i].0, cx.config),
            ListKey::Up => i.saturating_sub(1),
            ListKey::Down => (i + 1).min(last),
            ListKey::Home => 0,
            ListKey::End => last,
            _ => return Effect::None,
        };
        let (id, _) = cells[target];
        self.current = Some(id);
        self.reveal(id, f, cx.config);
        Effect::Redraw
    }

    fn answered(&mut self, prompt: Prompt, answer: String, cx: &mut Context) -> Effect {
        match prompt {
            Prompt::Embed => cx.config.embed_terminals = true,
            Prompt::SessionName => {
                let ids = std::mem::take(&mut self.naming);
                names::give(&mut cx.config.session_names, &ids, &answer, cx.sessions, time::now_ms());
            }
            _ => return Effect::None,
        }
        Effect::Save
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match menu {
            MenuId::Layout => {
                let (layout, columns) = choices()[index];
                cx.config.overview_layout = layout;
                if layout == Layout::Columns {
                    cx.config.overview_columns = columns;
                }
                self.scroll.offset = 0.0;
                self.hits.clear();
                self.update_board(cx.config);
                Effect::Save
            }
            MenuId::Template => {
                let template = Template::ALL[index];
                // starts afresh, so there is no place for those that are closed
                let Some(board) = self.full_board() else { return Effect::None };
                let open = board.items().into_iter().filter(|slot| self.is_open(slot));
                let mut slots: Vec<Slot> = open.cloned().collect();
                if !matches!(template, Template::Even | Template::SideBySide) {
                    // false comes first
                    slots.sort_by_key(|slot| Some(slot.id) != self.current);
                }
                self.save_board(template.lay_out(slots, PAGE), cx.config)
            }
            _ => Effect::None,
        }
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
        Tile {
            id,
            dirs: vec![dir.into()],
            isolated: vec![],
            title: String::new(),
            agents: vec![],
            kinds: vec![],
            one_tab: true,
            embeddable: true,
            branch: None,
        }
    }

    fn ids(page: &OverviewPage) -> Vec<isize> {
        page.tiles.iter().map(|tile| tile.id).collect()
    }

    /// Terminals 1 to 4 in folders a to d, and what can be clicked in the way it is drawn.
    fn page_with(count: usize, f: &Frame, config: &Config) -> OverviewPage {
        let mut page = OverviewPage::default();
        page.load(some_tiles(count), config);
        page.add_hits(f, config);
        page
    }

    fn some_tiles(count: usize) -> Vec<Tile> {
        (1..=count as isize).map(|id| tile(id, &format!(r"E:\{}", (b'a' + id as u8 - 1) as char))).collect()
    }

    fn area_of(page: &OverviewPage, id: isize, f: &Frame, config: &Config) -> Rect {
        page.pictures(f, config).into_iter().find(|picture| picture.id == id).unwrap().area
    }

    /// From the middle of one picture to a place in another, given in parts of its size.
    fn drag(
        page: &mut OverviewPage,
        (from, to): (isize, isize),
        (across, down): (f32, f32),
        f: &Frame,
        config: &mut Config,
    ) -> Effect {
        let (start, end) = (area_of(page, from, f, config), area_of(page, to, f, config));
        with_context(config, |cx| {
            page.mouse(Mouse::Down(start.x + start.w / 2.0, start.y + start.h / 2.0), f, cx);
            page.mouse(Mouse::Move(end.x + end.w * across, end.y + end.h * down), f, cx);
        });
        page.add_hits(f, config);
        with_context(config, |cx| page.mouse(Mouse::Up, f, cx))
    }

    #[test]
    fn a_click_on_a_small_picture_makes_it_the_large_one() {
        let f = frame(1000.0, 640.0, false);
        for layout in [Layout::LargeLeft, Layout::LargeTop] {
            let mut config = Config { overview_layout: layout, ..Config::default() };
            let mut page = page_with(4, &f, &config);
            let pictures = page.pictures(&f, &config);
            let large = pictures[0].area;
            assert!(pictures[1..].iter().all(|small| {
                small.parked == Some((large.w, large.h))
                    && small.area.w * small.area.h < large.w * large.h / 4.0
                    && small.area.clip(large).w * small.area.clip(large).h == 0.0
                    && small.area.right() <= f.header.right() - MARGIN + 0.1
                    && small.area.bottom() <= f.body.bottom()
                    // the same shape, so that the picture fills its frame
                    && (small.area.w / small.area.h - large.w / large.h).abs() < 0.01
            }));
            assert_eq!((pictures[0].id, pictures[0].parked), (1, None));

            let small = pictures[2].area;
            let click = |page: &mut OverviewPage, area: Rect, config: &mut Config| {
                with_context(config, |cx| {
                    page.mouse(Mouse::Down(area.x + 5.0, area.y + 5.0), &f, cx);
                    page.mouse(Mouse::Up, &f, cx)
                })
            };
            assert!(matches!(click(&mut page, small, &mut config), Effect::Redraw));
            assert_eq!((ids(&page), page.workplace(&config)), (vec![3, 2, 1, 4], Some(3)));
            // it is where the work happens now
            page.add_hits(&f, &config);
            assert!(matches!(click(&mut page, large, &mut config), Effect::Run(Command::SwitchTo(3))));
            // another look does not change that, and the next one takes over when it is closed
            page.load(some_tiles(4), &config);
            assert_eq!(ids(&page), [3, 2, 1, 4]);
            page.load(some_tiles(2), &config);
            assert_eq!(page.workplace(&config), Some(2));
        }
    }

    #[test]
    fn the_large_one_gets_the_room_the_small_ones_cannot_use() {
        let f = frame(1000.0, 640.0, false);
        for layout in [Layout::LargeLeft, Layout::LargeTop] {
            let config = Config { overview_layout: layout, ..Config::default() };
            for count in 2..=9 {
                let page = page_with(count, &f, &config);
                let pictures = page.pictures(&f, &config);
                let small = pictures[1..].iter().map(|picture| picture.area);
                let (edge, border) = match layout {
                    Layout::LargeLeft => {
                        (small.map(|area| area.right()).fold(0.0, f32::max), f.header.right() - MARGIN)
                    }
                    _ => (small.map(|area| area.bottom()).fold(0.0, f32::max), f.body.bottom() - BOTTOM),
                };
                assert!(edge <= border + 0.1 && edge > border - 40.0, "{layout:?} {count}: {edge} {border}");
                // it is between them that the border can be moved
                let line = page.dividers(&f, &config)[0].line;
                let (large, first) = (pictures[0].area, pictures[1].area);
                match layout {
                    Layout::LargeLeft => assert!(line.x > large.right() && line.x < first.x),
                    _ => assert!(line.y > large.bottom() && line.y < first.y - LABEL + 0.1),
                }
            }
        }
    }

    #[test]
    fn many_small_pictures_all_stay_in_sight() {
        for (width, height) in [(760.0, 480.0), (1000.0, 640.0), (1920.0, 1040.0)] {
            let f = frame(width, height, false);
            for layout in [Layout::LargeLeft, Layout::LargeTop] {
                let config = Config { overview_layout: layout, ..Config::default() };
                for count in 1..=14 {
                    let pictures = page_with(count, &f, &config).pictures(&f, &config);
                    assert_eq!(pictures.len(), count);
                    for (i, a) in pictures.iter().enumerate() {
                        assert!(a.area.w > 20.0 && a.area.h > 10.0, "{count} {:?}", a.area);
                        assert!(a.area.right() <= width && a.area.bottom() <= height);
                        let apart = |b: &Picture| {
                            let common = a.area.clip(b.area);
                            common.w == 0.0 || common.h == 0.0
                        };
                        assert!(pictures[i + 1..].iter().all(apart));
                    }
                }
            }
        }
    }

    #[test]
    fn dropping_a_picture_on_another_one_swaps_them() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::LargeLeft, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        drag(&mut page, (3, 1), (0.1, 0.5), &f, &mut config);
        assert_eq!(ids(&page), [3, 2, 1, 4]);
        // nothing changes while it is on its way, only what is under it shows
        let (start, end) = (area_of(&page, 2, &f, &config), area_of(&page, 3, &f, &config));
        page.add_hits(&f, &config);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(start.x + 9.0, start.y + 9.0), &f, cx);
            page.mouse(Mouse::Move(end.x + 50.0, end.y + 50.0), &f, cx);
        });
        assert_eq!(ids(&page), [3, 2, 1, 4]);
        let seen = |page: &OverviewPage| {
            page.pictures(&f, &config).iter().map(|p| p.seen.w > 0.0).collect::<Vec<_>>()
        };
        assert_eq!(seen(&page), [false, true, true, true]);
        with_context(&mut config.clone(), |cx| page.mouse(Mouse::Lost, &f, cx));
        assert_eq!((ids(&page), seen(&page)), (vec![3, 2, 1, 4], vec![true; 4]));
    }

    #[test]
    fn the_border_of_the_large_one_can_be_moved() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::LargeLeft, ..Config::default() };
        let mut page = page_with(3, &f, &config);
        let before = area_of(&page, 1, &f, &config);
        let (x, y) = (before.right() + GAP / 2.0, 300.0);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(x, y), &f, cx);
            assert_eq!(page.pointer(), Pointer::SizeAcross);
            page.mouse(Mouse::Move(x - 200.0, y), &f, cx);
        });
        let after = area_of(&page, 1, &f, &config);
        assert!((before.w - after.w - 200.0).abs() < 25.0, "{} {}", before.w, after.w);
        assert!(matches!(with_context(&mut config, |cx| page.mouse(Mouse::Up, &f, cx)), Effect::Save));
        // the button is up again
        with_context(&mut config, |cx| page.mouse(Mouse::Move(x, y), &f, cx));
        assert_eq!(area_of(&page, 1, &f, &config), after);
        // whatever a settings file says
        for nonsense in [-5.0, 0.0, 99.0] {
            config.overview_share = nonsense;
            assert!(page.pictures(&f, &config).iter().all(|p| p.area.w > 20.0 && p.area.h > 10.0));
        }
    }

    #[test]
    fn a_free_grid_fills_the_page_and_everything_in_it_can_be_moved() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        let order = |page: &OverviewPage, config: &Config| {
            page.pictures(&f, config).iter().map(|p| p.id).collect::<Vec<_>>()
        };
        assert_eq!(order(&page, &config), [1, 2, 3, 4]);
        assert!(page.pictures(&f, &config).iter().all(|p| p.parked.is_none()));
        assert_eq!(config.overview_board, None);

        // onto the middle: they trade places
        assert!(matches!(drag(&mut page, (1, 4), (0.5, 0.5), &f, &mut config), Effect::Save));
        assert_eq!(order(&page, &config), [4, 2, 3, 1]);
        // close to an edge: it goes there, and the others take its old place
        let old = area_of(&page, 2, &f, &config);
        page.add_hits(&f, &config);
        assert!(matches!(drag(&mut page, (2, 3), (0.95, 0.5), &f, &mut config), Effect::Save));
        assert_eq!(order(&page, &config), [4, 3, 2, 1]);
        let (left, right) = (area_of(&page, 3, &f, &config), area_of(&page, 2, &f, &config));
        assert!(left.y == right.y && (left.w - right.w).abs() < 1.0 && left.right() < right.x);
        assert!(area_of(&page, 4, &f, &config).right() >= old.right() - 0.1);
        // dropped on itself or nowhere
        page.add_hits(&f, &config);
        let before = config.clone();
        drag(&mut page, (4, 4), (0.9, 0.9), &f, &mut config);
        assert_eq!(config, before);
        let keys: Vec<String> = config.overview_board.unwrap().items().into_iter().cloned().collect();
        assert_eq!(keys, [r"e:\d", r"e:\c", r"e:\b", r"e:\a"]);
    }

    #[test]
    fn the_terminal_that_was_moved_gets_the_keyboard() {
        let f = frame(1000.0, 640.0, false);
        for layout in [Layout::Columns, Layout::Free] {
            let mut config = Config { overview_layout: layout, ..Config::default() };
            let mut page = page_with(4, &f, &config);
            let (start, end) = (area_of(&page, 1, &f, &config), area_of(&page, 4, &f, &config));
            with_context(&mut config, |cx| {
                page.mouse(Mouse::Down(start.x + 50.0, start.y + 50.0), &f, cx);
                page.mouse(Mouse::Move(end.x + end.w / 2.0, end.y + end.h / 2.0), &f, cx);
                // meanwhile the keyboard is still where it was
                page.select(2);
                page.mouse(Mouse::Up, &f, cx);
            });
            assert_eq!(page.workplace(&config), Some(1));
        }
    }

    #[test]
    fn where_two_borders_meet_both_move() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        with_context(&mut config, |cx| {
            page.chosen(MenuId::Template, 3, cx); // one in the middle, two on the left
        });
        page.add_hits(&f, &config);
        let before = page.pictures(&f, &config);
        let (above, middle) = (before[0].area, before[2].area);
        assert!(above.right() < middle.x && before[1].area.x == above.x);
        let corner = (above.right() + GAP / 2.0 - 1.0, above.bottom() + GAP / 2.0);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(corner.0, corner.1), &f, cx);
            assert_eq!(page.pointer(), Pointer::SizeBoth);
            page.mouse(Mouse::Move(corner.0 + 80.0, corner.1 + 70.0), &f, cx);
        });
        let after = page.pictures(&f, &config);
        assert!((after[0].area.w - above.w - 80.0).abs() < 25.0);
        assert!((after[0].area.h - above.h - 70.0).abs() < 15.0);
        assert_eq!(after[1].area.bottom(), before[1].area.bottom());
    }

    #[test]
    fn a_closed_terminal_comes_back_to_its_place() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        drag(&mut page, (1, 4), (0.5, 0.5), &f, &mut config);
        let places = |page: &OverviewPage, config: &Config| {
            let of = |p: Picture| {
                let dir = &page.tiles.iter().find(|tile| tile.id == p.id).unwrap().dirs[0];
                (path_key(dir), [p.area.x, p.area.y, p.area.w, p.area.h].map(|v| v.round() as i32))
            };
            page.pictures(&f, config).into_iter().map(of).collect::<Vec<_>>()
        };
        let before = places(&page, &config);
        // terminal 2 is closed: the others fill the page
        let mut tiles = some_tiles(4);
        tiles.remove(1);
        page.load(tiles.clone(), &config);
        assert_eq!(places(&page, &config).len(), 3);
        // it is opened again, in another window of course
        tiles.push(tile(9, r"E:\B"));
        page.load(tiles.clone(), &config);
        assert_eq!(places(&page, &config), before);
        // the same after whereleft has been started again, whatever is opened first
        let mut later = OverviewPage::default();
        later.load(vec![tile(7, r"E:\new")], &config);
        assert_eq!(later.pictures(&f, &config).len(), 1);
        later.load(vec![tile(7, r"E:\new"), tile(5, r"E:\a"), tile(6, r"E:\b")], &config);
        later.load(vec![tile(5, r"E:\a"), tile(6, r"E:\b"), tile(8, r"E:\c"), tile(9, r"E:\d")], &config);
        assert_eq!(places(&later, &config), before);
    }

    #[test]
    fn changing_the_grid_leaves_the_places_of_closed_terminals_alone() {
        let f = frame(1000.0, 640.0, false);
        let places = |page: &OverviewPage, config: &Config| {
            let of = |p: Picture| {
                let dir = &page.tiles.iter().find(|tile| tile.id == p.id).unwrap().dirs[0];
                (path_key(dir), [p.area.x, p.area.y, p.area.w, p.area.h].map(|v| v.round() as i32))
            };
            page.pictures(&f, config).into_iter().map(of).collect::<Vec<_>>()
        };
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        drag(&mut page, (1, 4), (0.5, 0.5), &f, &mut config);
        // d b / c a: d is made wider, b is closed, then the border between c and a is moved
        page.add_hits(&f, &config);
        let d = area_of(&page, 4, &f, &config);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(d.right() + GAP / 2.0, d.y + 50.0), &f, cx);
            page.mouse(Mouse::Move(d.right() + 150.0, d.y + 50.0), &f, cx);
            page.mouse(Mouse::Up, &f, cx);
        });
        let b = area_of(&page, 2, &f, &config);
        let mut tiles = some_tiles(4);
        tiles.remove(1);
        page.load(tiles.clone(), &config);
        page.add_hits(&f, &config);
        let before = area_of(&page, 3, &f, &config);
        with_context(&mut config, |cx| {
            let (x, y) = (before.right() + GAP / 2.0, before.y + 50.0);
            page.mouse(Mouse::Down(x, y), &f, cx);
            page.mouse(Mouse::Move(x + 120.0, y), &f, cx);
            assert!(matches!(page.mouse(Mouse::Up, &f, cx), Effect::Save));
        });
        let (now, others) = (area_of(&page, 3, &f, &config), area_of(&page, 4, &f, &config));
        assert!(now.w > before.w + 90.0 && others.w > 900.0);

        // the same page and one after a restart
        tiles.push(tile(9, r"E:\b"));
        page.load(tiles.clone(), &config);
        let mut later = OverviewPage::default();
        later.load(tiles, &config);
        assert_eq!(places(&later, &config), places(&page, &config));
        let again = area_of(&page, 9, &f, &config);
        assert!((again.x - b.x).abs() < 0.1 && (again.w - b.w).abs() < 0.1 && again.y == b.y);
        assert_eq!(area_of(&page, 3, &f, &config), now);

        // moving and swapping others leaves it alone as well
        page.load(some_tiles(4).into_iter().filter(|tile| tile.id != 2).collect(), &config);
        page.add_hits(&f, &config);
        drag(&mut page, (3, 1), (0.5, 0.5), &f, &mut config);
        page.add_hits(&f, &config);
        drag(&mut page, (3, 1), (0.5, 0.05), &f, &mut config);
        let keys: Vec<String> = config.overview_board.clone().unwrap().items().into_iter().cloned().collect();
        assert!(keys.contains(&r"e:\b".to_string()) && keys.len() == 4, "{keys:?}");
        // a template starts afresh
        with_context(&mut config, |cx| page.chosen(MenuId::Template, 0, cx));
        assert_eq!(config.overview_board.unwrap().items().len(), 3);
    }

    #[test]
    fn places_of_closed_terminals_do_not_pile_up_forever() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(2, &f, &config);
        for i in 0..60 {
            page.load(vec![tile(1, r"E:\a"), tile(2, r"E:\b"), tile(100 + i, &format!(r"E:\{i}"))], &config);
            page.add_hits(&f, &config);
            drag(&mut page, (1, 2), (0.5, 0.5), &f, &mut config);
        }
        assert!(config.overview_board.unwrap().items().len() <= MOST_PLACES);
        assert_eq!(page.pictures(&f, &Config { overview_board: None, ..config }).len(), 3);
    }

    #[test]
    fn a_double_click_on_a_small_picture_counts_once() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::LargeLeft, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        let small = area_of(&page, 3, &f, &config);
        let (x, y) = (small.x + 5.0, small.y + 5.0);
        with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(x, y), &f, cx);
            page.mouse(Mouse::Up, &f, cx);
            page.add_hits(&f, cx.config);
            page.mouse(Mouse::Double(x, y), &f, cx);
            page.mouse(Mouse::Up, &f, cx);
        });
        assert_eq!(ids(&page), [3, 2, 1, 4]);
    }

    #[test]
    fn a_border_that_was_moved_is_saved_however_that_ends() {
        let f = frame(1000.0, 640.0, false);
        for (layout, end, closes) in [
            (Layout::Free, Mouse::Lost, false),
            (Layout::LargeLeft, Mouse::Lost, false),
            (Layout::Free, Mouse::Up, true),
        ] {
            let mut config = Config { overview_layout: layout, ..Config::default() };
            let mut page = page_with(3, &f, &config);
            let first = area_of(&page, 1, &f, &config);
            let (x, y) = (first.right() + GAP / 2.0, first.y + 50.0);
            with_context(&mut config, |cx| {
                page.mouse(Mouse::Down(x, y), &f, cx);
                page.mouse(Mouse::Move(x + 80.0, y), &f, cx);
            });
            let moved = area_of(&page, 1, &f, &config);
            assert_ne!(moved, first);
            if closes {
                // the borders are other ones now, none of which the user has taken hold of
                page.load(some_tiles(2), &config);
                let now = area_of(&page, 1, &f, &config);
                with_context(&mut config, |cx| page.mouse(Mouse::Move(x - 200.0, y), &f, cx));
                assert_eq!(area_of(&page, 1, &f, &config), now);
            }
            let effect = with_context(&mut config, |cx| page.mouse(end, &f, cx));
            assert!(matches!(effect, Effect::Save), "{layout:?}");
            assert_eq!(config.overview_board.is_some(), layout == Layout::Free);
        }
    }

    #[test]
    fn terminals_in_the_same_folder_and_those_without_one_have_their_own_places() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = OverviewPage::default();
        let nowhere = |id| Tile { dirs: vec![], ..tile(id, "") };
        let tiles = || vec![tile(1, r"E:\a"), tile(2, r"E:\a"), nowhere(3), nowhere(4)];
        page.load(tiles(), &config);
        page.add_hits(&f, &config);
        drag(&mut page, (1, 2), (0.5, 0.5), &f, &mut config);
        let order = |page: &OverviewPage| page.pictures(&f, &config).iter().map(|p| p.id).collect::<Vec<_>>();
        page.load(tiles(), &config);
        assert_eq!(order(&page), [2, 1, 3, 4]);
        let mut later = OverviewPage::default();
        later.load(tiles(), &config);
        assert_eq!(order(&later).len(), 4);
    }

    #[test]
    fn a_template_starts_with_the_terminal_worked_in_last() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
        let mut page = page_with(5, &f, &config);
        page.select(4);
        assert!(matches!(with_context(&mut config, |cx| page.chosen(MenuId::Template, 1, cx)), Effect::Save));
        let pictures = page.pictures(&f, &config);
        let largest = pictures.iter().max_by(|a, b| (a.area.w * a.area.h).total_cmp(&(b.area.w * b.area.h)));
        assert_eq!(largest.unwrap().id, 4);
        assert_eq!(config.overview_board.as_ref().unwrap().items().len(), 5);
    }

    #[test]
    fn the_menu_offers_every_layout_and_ticks_the_one_in_use() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = page_with(3, &f, &config);
        page.hits.add(Rect::new(900.0, 40.0, 80.0, 32.0), Hit::Layout);
        let mut menu = |config: &mut Config| match with_context(config, |cx| {
            page.mouse(Mouse::Down(910.0, 50.0), &f, cx)
        }) {
            Effect::Run(Command::Menu { id: MenuId::Layout, items, .. }) => items,
            _ => panic!("no menu"),
        };
        for i in 0..7 {
            let mut page = OverviewPage::default();
            with_context(&mut config, |cx| page.chosen(MenuId::Layout, i, cx));
            let items = menu(&mut config);
            assert_eq!(items.iter().position(|item| item.checked), Some(i));
            assert!(items.iter().all(|item| {
                item.sketch.len() > 1
                    && item
                        .sketch
                        .iter()
                        .all(|part| part.right() < SKETCH.w + 0.01 && part.bottom() < SKETCH.h + 0.01)
                    || item.label.starts_with('1')
            }));
        }
        assert_eq!(config.overview_layout, Layout::Free);
    }

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        with_sessions(&[], config, f)
    }

    fn with_sessions<R>(sessions: &[Session], config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let found = FoundTerminals::default();
        let theme = &crate::ui::theme::DARK;
        let (history, autostart) = (&[][..], false);
        f(&mut Context {
            config,
            found: &found,
            sessions,
            history,
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart,
            push: None,
            theme,
            lang: Lang::Zh,
        })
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
            assert_eq!(pictures.iter().map(|picture| picture.id).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
            assert!(pictures.iter().all(|picture| picture.parked.is_none() && picture.seen == picture.area));
            let areas: Vec<Rect> = pictures.iter().map(|picture| picture.area).collect();
            assert_eq!(areas[0].x, f.header.x + MARGIN);
            assert!((areas[columns - 1].right() - (f.header.right() - MARGIN)).abs() < 0.01);
            assert!(columns == 1 || areas[1].x > areas[0].right());
            assert!(areas.iter().take(columns).all(|area| area.y == areas[0].y));
            assert!(areas[4].y > areas[0].bottom());
        }
        // two rows of two are entirely in sight at first
        config.overview_columns = 2;
        assert!(page.pictures(&f, &config)[3].area.bottom() <= f.body.bottom());
        // whatever a settings file says
        for nonsense in [0, 1000] {
            config.overview_columns = nonsense;
            assert!(page.pictures(&f, &config).iter().all(|picture| picture.area.w > 100.0));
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
        let area = page.pictures(&f, &config)[1].area;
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
    fn reminders_that_may_not_work_are_mentioned() {
        let session = |state| Session {
            agent: Agent::Claude,
            proc: ProcId { pid: 5, created: 5 },
            id: String::new(),
            name: String::new(),
            cwd: r"E:\a".into(),
            state,
            since_ms: 0,
        };
        let mut page = OverviewPage::default();
        assert_eq!(page.trouble(&[]), None);
        page.tiles = vec![Tile { kinds: vec![Agent::Codex], ..tile(1, r"E:\a") }];
        assert_eq!(page.trouble(&[]), None);
        // there is a Claude Code without a record, maybe because it has only just been started
        page.tiles[0].kinds = vec![Agent::Claude];
        assert_eq!(page.trouble(&[]), Some((Text::NoSessionState, false)));
        assert_eq!(page.trouble(&[session(State::Busy)]), None);
        let sessions = [session(State::Idle), session(State::Unknown)];
        assert_eq!(page.trouble(&sessions), Some((Text::UnknownState, true)));
    }

    #[test]
    fn dragging_a_picture_moves_it_and_does_not_switch() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = OverviewPage::default();
        let tiles = || (1..=4).map(|id| tile(id, r"E:\a")).collect::<Vec<_>>();
        page.load(tiles(), &config);
        let places = page.pictures(&f, &config);
        let middle = |i: usize| (places[i].area.x + 100.0, places[i].area.y + 100.0);
        page.add_hits(&f, &config);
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
        page.add_hits(&f, &config);
        let at = |i: usize| (places[i].area.x + 100.0, places[i].area.y + 100.0);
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
        page.add_hits(&f, &config);
        let at = |i: usize| (places[i].area.x + 100.0, places[i].area.y + 100.0);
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
        for (title, task) in [
            ("✳ 修复 登录", "修复 登录"),
            ("✳ Clean up orders", "Clean up orders"),
            ("⠼ orders", ""),
            ("orders", ""),
            ("⠧ Add refunds | orders", "Add refunds"),
            ("[ ! ] Action Required | Add refunds | orders", "Add refunds"),
            ("[ . ] Action Required | orders", ""),
            ("⚑ 1 needs you · Antigravity CLI · Add refunds", "Add refunds"),
            ("管理员:Antigravity CLI · Add refunds", "Add refunds"),
        ] {
            assert_eq!(task_in(title, "orders"), task, "{title}");
        }
        assert_eq!(task_in("✳ Plan", ""), "Plan");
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

    fn session(pid: u32, state: State) -> Session {
        let proc = ProcId { pid, created: u64::from(pid) };
        Session {
            agent: Agent::Claude,
            proc,
            id: String::new(),
            name: String::new(),
            cwd: PathBuf::new(),
            state,
            since_ms: i64::from(pid),
        }
    }

    /// Window 1 has the sessions 10 and 40 in two tabs, window 2 has 20 and window 3 has 30.
    fn page_with_sessions(config: &Config) -> OverviewPage {
        let mut page = OverviewPage::default();
        let agents = |pids: &[u32]| pids.iter().map(|&pid| session(pid, State::Busy).proc).collect();
        let window = |id, pids: &[u32]| Tile { agents: agents(pids), ..tile(id, r"E:\a") };
        page.load(vec![window(1, &[10, 40]), window(2, &[20]), window(3, &[30])], config);
        page
    }

    const WAITING: State = State::Waiting(crate::agents::Wait::Answer);

    #[test]
    fn a_name_goes_to_the_sessions_of_that_window() {
        let mut config = Config::default();
        let mut page = page_with_sessions(&config);
        let named = |pid, id: &str| Session { id: id.into(), ..session(pid, State::Idle) };
        let sessions = [named(10, "a"), named(20, "b"), named(40, "c")];
        with_sessions(&sessions, &mut config, |cx| {
            let effect = page.ask_for_name(1, cx);
            assert!(matches!(effect, Effect::Run(Command::Ask { prompt: Prompt::SessionName, .. })));
            assert!(matches!(page.answered(Prompt::SessionName, "支付".into(), cx), Effect::Save));
            assert_eq!(session_names(&page.tiles[0], cx), ["支付"]);
            assert!(session_names(&page.tiles[1], cx).is_empty());
            // one without a record cannot get any
            assert!(
                session_names(&page.tiles[2], cx).is_empty() && sessions_in(&page.tiles[2], cx).count() == 0
            );
            let effect = page.ask_for_name(1, cx);
            let Effect::Run(Command::Ask { dialog, .. }) = effect else { panic!("not asked") };
            assert_eq!(dialog.input.as_deref(), Some("支付"));
        });
    }

    #[test]
    fn those_that_wait_are_visited_in_turn() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = page_with_sessions(&config);
        // 50 runs in a terminal that is not here, like the one of an editor
        let sessions = [(10, State::Busy), (20, WAITING), (30, State::Idle), (40, WAITING), (50, WAITING)];
        let sessions = sessions.map(|(pid, state)| session(pid, state));
        with_sessions(&sessions, &mut config, |cx| {
            assert_eq!(page.waiting(cx.sessions).len(), 2);
            for expected in [2, 1, 2] {
                let effect = page.go_to_next(&f, cx);
                assert!(matches!(effect, Effect::Run(Command::SwitchTo(id)) if id == expected), "{expected}");
                assert_eq!(page.current, Some(expected));
            }
        });
        let effect = with_sessions(&sessions[..1], &mut config, |cx| page.go_to_next(&f, cx));
        assert!(matches!(effect, Effect::None));
    }

    #[test]
    fn one_that_waits_trades_places_with_the_large_one() {
        let f = frame(1000.0, 640.0, false);
        let sessions = [session(30, WAITING)];
        for embed_terminals in [false, true] {
            let mut config =
                Config { overview_layout: Layout::LargeLeft, embed_terminals, ..Config::default() };
            let mut page = page_with_sessions(&config);
            with_sessions(&sessions, &mut config, |cx| {
                let effect = page.go_to_next(&f, cx);
                assert_eq!((ids(&page), page.current), (vec![3, 2, 1], Some(3)));
                // one that lives in here gets the keyboard when it has arrived, otherwise it comes to the front
                let switches = matches!(effect, Effect::Run(Command::SwitchTo(3)));
                assert_eq!(switches, !embed_terminals);
                assert!(matches!(page.go_to_next(&f, cx), Effect::Run(Command::SwitchTo(3))));
            });
        }
    }

    #[test]
    fn terminals_can_be_embedded_from_here_after_the_same_warning() {
        let f = frame(1000.0, 640.0, false);
        let mut config = Config::default();
        let mut page = page_with(2, &f, &config);
        page.hits.add(Rect::new(500.0, 40.0, 80.0, 32.0), Hit::Embed);
        with_context(&mut config, |cx| {
            let mut click = |cx: &mut Context| {
                page.mouse(Mouse::Down(510.0, 50.0), &f, cx);
                page.mouse(Mouse::Up, &f, cx)
            };
            assert!(matches!(click(cx), Effect::Run(Command::Ask { prompt: Prompt::Embed, .. })));
            assert!(!cx.config.embed_terminals);
            assert!(matches!(page.answered(Prompt::Embed, String::new(), cx), Effect::Save));
            assert!(cx.config.embed_terminals);
        });
    }
}
