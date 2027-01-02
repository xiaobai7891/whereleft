//! The "overview" page: a live picture of every open terminal.

use super::dialog::Dialog;
use std::path::PathBuf;

use super::draw::{Align, Canvas, TextStyle};
use super::layout::{CONTROL, Frame, Rect};
use super::list::ListKey;
use super::overview_layout::{
    GAP, Grid, LABEL, TOP, Zone, choices, chosen_in, content_height, grip, halves, is_one_large, label_of,
    name_of_template, pack, page_area, picture_in, shape_of, sketch_of, split, within_gaps,
};
use super::page::{
    Command, Context, Effect, MenuId, Mouse, PageView, Pointer, Prompt, draw_header, switch_embedding,
};
use super::popup::{MenuItem, SKETCH};
use super::scroll::Scroll;
use super::web_strip::WebStrip;
use super::widgets::{self, Hits, STILL_A_CLICK};
use crate::agents::{Agent, Session, State, next_waiting, waiting_in};
use crate::board::{Block, Divider, Template, everyone};
use crate::browsers::Web;
use crate::capture::ProcId;
use crate::config::{Config, Layout};
use crate::history::path_key;
use crate::names;
use crate::overview::Tile;
use crate::text::{self, Text, t};
use crate::win::time;

/// The smallest block that borders can be moved to, with its label and its half of the gaps around it.
const LEAST: (f32, f32) = (160.0, 100.0);
/// Of the frame around the terminal to work in, outside of its picture.
const FRAME: f32 = 2.0;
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
    Full,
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

    /// The page with room for the browsers, if there are any. On the full screen all of it is for the terminals.
    pub fn frame(&self, whole: Frame, config: &Config) -> Frame {
        if whole.is_full { whole } else { whole.with_footer(self.webs.height(config)) }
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

    /// Not everything can be seen at once.
    pub fn is_long(&self, f: &Frame, config: &Config) -> bool {
        content_height(self.tiles.len(), f, config) > f.body.h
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
            ..Dialog::default()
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
        let is_current = self.current == Some(tile.id);
        let edge = match waiting {
            Some(_) => cx.theme.wait,
            None if is_current => cx.theme.accent,
            None if self.hits.under_mouse() == Some(Hit::Tile(tile.id)) => cx.theme.muted,
            None => cx.theme.edge,
        };
        if is_current {
            c.fill(picture.center(picture.w + 2.0 * FRAME, picture.h + 2.0 * FRAME), 0.0, edge);
        }
        c.fill(picture, 0.0, cx.theme.rail);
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
        let leftmost = f.header.x + f.margin() + title + 16.0;
        let mut right = f.header.right() - f.margin();
        let mut place = |width: f32| {
            let area = widgets::control(f.header, right, width);
            right = area.x - 8.0;
            area
        };

        let labels = choices().map(|choice| label_of(cx.lang, choice));
        let widths = labels.iter().map(|label| widgets::drop_down_width(c.fonts(), label));
        // does not change with the choice
        let layout = widths.fold(0.0, f32::max);
        let is_free = cx.config.overview_layout == Layout::Free;
        let template = widgets::drop_down_width(c.fonts(), t(cx.lang, Text::Templates));
        let embed = widgets::switch_width(c, t(cx.lang, Text::EmbedHere)) + 8.0;

        let label = t(cx.lang, if f.is_full { Text::LeaveFullScreen } else { Text::FullScreen });
        let width = widgets::plain_button_width(c, label);
        // of what has to fit in any case
        let others = layout + 8.0 + if is_free { template + 8.0 } else { 0.0 } + embed + 8.0;
        let has_label = f.is_full || f.header.right() - f.margin() - width - others >= leftmost;
        let area = place(if has_label { width } else { CONTROL });
        let hover = self.hits.add(area, Hit::Full);
        if has_label {
            widgets::plain_button(c, cx.theme, area, label, hover);
        } else {
            widgets::icon_button(c, cx.theme, area, "\u{e740}", hover);
        }

        let area = place(layout);
        let hover = self.hits.add(area, Hit::Layout);
        widgets::drop_down(c, cx.theme, area, &labels[chosen_in(cx.config)], hover);
        if is_free {
            let area = place(template);
            let hover = self.hits.add(area, Hit::Template);
            widgets::drop_down(c, cx.theme, area, t(cx.lang, Text::Templates), hover);
        }
        if !f.is_full {
            let area = place(embed);
            let hover = self.hits.add(area, Hit::Embed);
            let area = Rect { w: embed - 8.0, ..area };
            let label = t(cx.lang, Text::EmbedHere);
            widgets::switch(c, cx.theme, area, label, cx.config.embed_terminals, hover);
        }
        let waiting = self.waiting(cx.sessions).len();
        if waiting > 0 {
            let label = text::counted(cx.lang, Text::NextWaiting, waiting);
            let area = place(widgets::plain_button_width(c, &label));
            if area.x >= leftmost {
                let hover = self.hits.add(area, Hit::NextWaiting);
                widgets::urgent_button(c, cx.theme, area, &label, hover);
            }
        }
        if f.is_full {
            return;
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
        // comes last, so that no button has to make room for it
        let trouble = self.trouble(cx.sessions);
        let color = if trouble.contains(&Text::UnknownState) { cx.theme.bad } else { cx.theme.muted };
        for label in trouble.iter().map(|label| t(cx.lang, *label)) {
            let area = widgets::control(f.header, right, c.width(TextStyle::Detail, label) + 8.0);
            if area.x >= leftmost {
                c.text(TextStyle::Detail, label, area, Align::Left, color);
                break;
            }
        }
    }

    /// What is wrong with the reminders. The first one is said for which there is enough room.
    fn trouble(&self, sessions: &[Session]) -> &'static [Text] {
        if sessions.iter().any(|session| session.state == State::Unknown) {
            return &[Text::UnknownState, Text::RemindersMayFail];
        }
        let has_claude = || self.tiles.iter().any(|tile| tile.kinds.contains(&Agent::Claude));
        if sessions.is_empty() && has_claude() { &[Text::NoSessionState] } else { &[] }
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

/// The one next to this one in that direction, as they are on the page, or this one when there is none.
fn beside(cells: &[(isize, Rect)], from: usize, key: ListKey) -> usize {
    let here = cells[from].1;
    let distance = |there: Rect| {
        let (a, b) = (here.center(0.0, 0.0), there.center(0.0, 0.0));
        let is_level = there.y < here.bottom() && here.y < there.bottom();
        // one right above or below comes first, but the last row may have none
        let is_apart = there.x >= here.right() || here.x >= there.right();
        let (is_apart, gap, aside) = match key {
            ListKey::Left if is_level => (false, here.x - there.right(), b.y - a.y),
            ListKey::Right if is_level => (false, there.x - here.right(), b.y - a.y),
            ListKey::Up => (is_apart, here.y - there.bottom(), b.x - a.x),
            ListKey::Down => (is_apart, there.y - here.bottom(), b.x - a.x),
            _ => return None,
        };
        // whole numbers, so that rounding errors do not decide
        (gap >= 0.0).then(|| (is_apart, gap.round() as i32, aside.abs().round() as i32))
    };
    let others = cells.iter().enumerate().filter_map(|(i, (_, there))| Some((distance(*there)?, i)));
    others.min().map_or(from, |(_, i)| i)
}

fn slot_of(tile: &Tile) -> Slot {
    Slot { id: tile.id, key: tile.dirs.first().map(|dir| path_key(dir)).unwrap_or_default() }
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
            if f.is_full {
                // there has to be a way back
                self.draw_controls(c, f, cx);
            }
            return;
        }

        let content = content_height(self.tiles.len(), f, cx.config);
        self.scroll.by(0.0, content, f.body.h);
        self.add_hits(f, cx.config);
        let mut names = vec![];
        // on the full screen the pictures reach as far as the body
        c.clip(f.body.center(f.body.w + 2.0 * FRAME, f.body.h), || {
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
                    Some(Hit::Full) => Effect::Run(Command::ToggleFull),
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
            ListKey::Left | ListKey::Right | ListKey::Up | ListKey::Down => beside(&cells, i, key),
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
mod tests;
