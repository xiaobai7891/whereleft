//! The launch page: workspaces, and programs and folders as icons, in groups.

use std::collections::HashSet;
use std::path::PathBuf;

use super::draw::{Align, Canvas, TextStyle};
use super::launch_menu::{self, Asked, Target};
use super::layout::{Frame, MARGIN, Rect};
use super::list::ListKey;
use super::page::{Command, Context, Effect, MenuId, Mouse, PageView, Pick, Prompt, draw_header};
use super::scroll::Scroll;
use super::theme::Theme;
use super::widgets::{self, Hits, STILL_A_CLICK};
use super::worker::Icons;
use crate::history::path_key;
use crate::launcher::{Entry, Launcher};
use crate::opening::Problem;
use crate::terminal::{LaunchError, Terminal};
use crate::text::{self, Lang, Text, t};
use crate::workspace::{Workspace, Workspaces};

pub const ICON: f32 = 36.0;
/// Width and height of an entry with its name.
const TILE: f32 = 88.0;
const GAP: f32 = 4.0;
const TAB: f32 = 30.0;
const WIDEST_TAB: f32 = 180.0;
/// Height of a workspace, and how wide its name can get.
const CHIP: f32 = 40.0;
const WIDEST_NAME: f32 = 200.0;
/// Height of the line with what went wrong.
const MESSAGE: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    RunAsAdmin,
    Panel,
    Add,
    NewGroup,
    /// Of the one that could not be found.
    ChooseAgain,
    Group(usize),
    /// By its ID.
    Entry(u32),
    SaveDesktop,
    /// By its ID.
    Workspace(u32),
    Thumb,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum At {
    #[default]
    Window,
    Panel,
}

/// Where new entries belong.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Destination {
    pub at: At,
    pub group: usize,
    /// In front of the one at this place, or at the end.
    pub before: Option<usize>,
}

#[derive(Default)]
pub struct LaunchPage {
    pub launcher: Launcher,
    pub workspaces: Workspaces,
    /// The one that is being opened, by its ID, with how many of its items are done and how many there are.
    pub opening: Option<(u32, usize, usize)>,
    icons: Icons,
    /// In the window and in the panel.
    views: [View; 2],
    /// Which of them it is about at the moment.
    pub at: At,
    pub(super) asked: Asked,
    message: Option<String>,
    /// The message is not about something that was just clicked.
    lasts: bool,
    /// The one the message is about, when it is not where it used to be.
    pub(super) lost: Option<u32>,
}

/// What of it is on display, and what the mouse is doing there.
#[derive(Default)]
struct View {
    group: usize,
    /// Chosen with the keyboard, or its menu is open.
    current: Option<u32>,
    /// Scroll to the current one with the next drawing.
    reveal: bool,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    pressed_at: (f32, f32),
    drag: Option<Drag>,
    /// Where files from outside are being held.
    incoming: Option<(f32, f32)>,
    scroll: Scroll,
    /// Where the groups and the icons are, as last drawn.
    tabs: Vec<Rect>,
    body: Rect,
}

/// An entry on its way to another place.
#[derive(Clone, Copy, Debug)]
struct Drag {
    id: u32,
    at: (f32, f32),
}

/// Where something would go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    /// In the group on display, in front of the one that is there now.
    Before(usize),
    /// At the end of this one.
    Group(usize),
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

/// Puts boxes of these widths and the height of `area` next to each other, in as many rows as it takes.
fn wrap(widths: impl Iterator<Item = f32>, area: Rect, gap: f32) -> Vec<Rect> {
    let (mut x, mut y) = (area.x, area.y);
    let place = |width: f32| {
        if x > area.x && x + width > area.right() {
            (x, y) = (area.x, y + area.h + gap);
        }
        x += width + gap;
        Rect::new(x - width - gap, y, width, area.h)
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

    fn draw_header(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        draw_header(c, f, cx, Text::Launch);
        let add = t(cx.lang, Text::Add);
        let area = widgets::control(f.header, f.header.right() - MARGIN, widgets::plain_button_width(c, add));
        let hover = self.hits.add(area, Hit::Add);
        widgets::plain_button(c, cx.theme, area, add, hover);
        let mut right = area.x - 16.0;
        let (admin, panel) = (cx.config.run_as_admin, cx.config.panel.on);
        for (label, on, hit) in [(Text::Panel, panel, Hit::Panel), (Text::RunAsAdmin, admin, Hit::RunAsAdmin)]
        {
            let label = t(cx.lang, label);
            let area = widgets::control(f.header, right, widgets::switch_width(c, label));
            let hover = self.hits.add(area, hit);
            widgets::switch(c, cx.theme, area, label, on, hover);
            right = area.x - 24.0;
        }
    }

    /// The one `drop_at` means, in rows and columns.
    fn gap_at(&self, x: f32, y: f32, count: usize) -> (usize, usize) {
        let columns = columns(self.body.w);
        let cell = |at: f32| (at / (TILE + GAP)).max(0.0);
        let row = cell(y - self.body.y + self.scroll.offset) as usize;
        let column = (cell(x - self.body.x).round() as usize).min(columns);
        if row * columns + column <= count {
            return (row, column);
        }
        // behind the last one, which may be at the end of its row
        match (count / columns, count % columns) {
            (row @ 1.., 0) => (row - 1, columns),
            place => place,
        }
    }

    /// `None` where nothing can be dropped.
    fn drop_at(&self, x: f32, y: f32, count: usize) -> Option<Spot> {
        if let Some(i) = self.tabs.iter().position(|tab| tab.contains(x, y)) {
            return Some(Spot::Group(i));
        }
        let (row, column) = self.gap_at(x, y, count);
        self.body.contains(x, y).then(|| Spot::Before(row * columns(self.body.w) + column))
    }

    /// Shows where something at this place would go.
    fn draw_drop(&self, c: &Canvas, (x, y): (f32, f32), count: usize, theme: &Theme) {
        match self.drop_at(x, y, count) {
            Some(Spot::Group(i)) => c.outline(self.tabs[i], 4.0, theme.accent),
            Some(Spot::Before(_)) => {
                let (row, column) = self.gap_at(x, y, count);
                let at = |n: usize| n as f32 * (TILE + GAP);
                let top = self.body.y + at(row) - self.scroll.offset + 8.0;
                let left = self.body.x + at(column) - GAP / 2.0 - 1.0;
                c.fill(Rect::new(left, top, 2.0, TILE - 16.0).clip(self.body), 0.0, theme.accent);
            }
            None => {}
        }
    }

    /// Returns how much height they take. Only the window has the button for a new one.
    fn draw_workspaces(
        &mut self,
        c: &Canvas,
        area: Rect,
        workspaces: &Workspaces,
        opening: Option<(u32, usize, usize)>,
        has_button: bool,
        cx: &Context,
    ) -> f32 {
        const ICON: f32 = 16.0;
        let button = has_button.then(|| t(cx.lang, Text::SaveDesktop));
        let of = |list: &[Workspace]| -> Vec<(Hit, String, String)> {
            let chip = |workspace: &Workspace| {
                let count = match opening {
                    Some((id, done, all)) if id == workspace.id => text::opening(cx.lang, done, all),
                    _ => text::items(cx.lang, workspace.items.len()),
                };
                (Hit::Workspace(workspace.id), workspace.name.clone(), count)
            };
            list.iter().map(chip).collect()
        };
        let mut chips = of(&workspaces.list);
        chips.extend(button.map(|label| (Hit::SaveDesktop, label.into(), String::new())));
        let widths = |(_, name, count): &(Hit, String, String)| {
            let name = c.width(TextStyle::Body, name).min(WIDEST_NAME);
            let count = if count.is_empty() { 0.0 } else { c.width(TextStyle::Caption, count) + 10.0 };
            (name, count)
        };
        let width = |chip| {
            let (name, count) = widths(chip);
            14.0 + ICON + 10.0 + name + count + 14.0
        };
        let first = Rect::new(area.x + MARGIN, area.y + 14.0, area.w - 2.0 * MARGIN, CHIP);
        let places = wrap(chips.iter().map(width), first, 8.0);
        let is_inside = |place: &Rect| place.bottom() <= area.bottom();
        for (chip, place) in chips.iter().zip(&places).filter(|(_, place)| is_inside(place)) {
            let (hit, name, count) = chip;
            let hover = self.hits.add(*place, *hit) && self.drag.is_none();
            if hover {
                c.fill(*place, 6.0, cx.theme.hover);
            }
            c.outline(*place, 6.0, cx.theme.edge);
            let is_button = *hit == Hit::SaveDesktop;
            let (glyph, color) =
                if is_button { ("\u{e710}", cx.theme.muted) } else { ("\u{e7c4}", cx.theme.text) };
            let icon = Rect::new(place.x + 14.0, place.y, ICON, place.h);
            c.icon(
                if is_button { TextStyle::Icon12 } else { TextStyle::Icon16 },
                glyph,
                icon,
                cx.theme.muted,
            );
            let name_area = Rect::new(icon.right() + 10.0, place.y, widths(chip).0 + 1.0, place.h);
            c.text(TextStyle::Body, name, name_area, Align::Left, color);
            let area =
                Rect::new(name_area.right() + 9.0, place.y, place.right() - name_area.right() - 9.0, place.h);
            c.text(TextStyle::Caption, count, area, Align::Left, cx.theme.muted);
        }
        places.last().map_or(0.0, |last| last.bottom() - area.y).min(area.h)
    }

    fn draw(&mut self, c: &Canvas, area: Rect, launcher: &Launcher, icons: &Icons, theme: &Theme) {
        let tabs = Rect::new(area.x + MARGIN, area.y + 12.0, area.w - 2.0 * MARGIN, TAB);
        let width = |name: &str| (c.width(TextStyle::Body, name) + 28.0).min(WIDEST_TAB);
        let widths = launcher.groups.iter().map(|group| width(&group.name)).chain([TAB]);
        let mut places = wrap(widths, tabs, GAP);
        let top = places.last().map_or(tabs.y, |last| last.bottom()) + 8.0;
        if let Some(plus) = places.pop() {
            if self.hits.add(plus, Hit::NewGroup) {
                c.fill(plus, 4.0, theme.hover);
            }
            c.icon(TextStyle::Icon12, "\u{e710}", plus, theme.muted);
        }
        let is_dragging = self.drag.is_some();
        for (i, (group, place)) in launcher.groups.iter().zip(&places).enumerate() {
            let hover = self.hits.add(*place, Hit::Group(i)) && !is_dragging;
            if i == self.group || hover {
                c.fill(*place, 4.0, if i == self.group { theme.selected } else { theme.hover });
            }
            let color = if i == self.group { theme.text } else { theme.muted };
            c.text(TextStyle::Body, &group.name, place.center(place.w - 20.0, TAB), Align::Center, color);
        }

        self.tabs = places;
        self.body = Rect::new(area.x + 20.0, top, area.w - 32.0, (area.bottom() - top).max(0.0));
        let entries = self.entries(launcher);
        let content = content_height(entries.len(), self.body);
        if std::mem::take(&mut self.reveal)
            && let Some(i) = entries.iter().position(|entry| Some(entry.id) == self.current)
        {
            self.scroll.reveal(tile(i, self.body).y - self.body.y, TILE, self.body.h);
        }
        self.scroll.by(0.0, content, self.body.h);
        c.clip(self.body, || {
            for (i, entry) in entries.iter().enumerate() {
                let place = tile(i, self.body);
                let place = Rect { y: place.y - self.scroll.offset, ..place };
                let seen = place.clip(self.body);
                if seen.h > 0.0 {
                    let hover = self.hits.add(seen, Hit::Entry(entry.id)) && !is_dragging;
                    let is_current = Some(entry.id) == self.drag.map_or(self.current, |drag| Some(drag.id));
                    widgets::row_background(c, theme, place, is_current, hover);
                    draw_entry(c, entry, icons, place, theme);
                }
            }
        });
        widgets::scroll_bar(c, theme, self.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
        if let Some(at) = self.incoming {
            self.draw_drop(c, at, entries.len(), theme);
        }
        if let Some(Drag { id, at }) = self.drag
            && let Some(entry) = launcher.entry(id)
        {
            // next to the pointer, or nobody would see where it goes
            draw_icon(c, entry, icons, Rect::new(at.0 + 12.0, at.1 + 12.0, ICON, ICON), theme);
            self.draw_drop(c, at, entries.len(), theme);
        }
    }
}

fn draw_icon(c: &Canvas, entry: &Entry, icons: &Icons, place: Rect, theme: &Theme) {
    if let Some(image) = icons.images.get(&entry.icon_key()) {
        return c.image(image, place);
    }
    let glyph = if entry.is_folder { "\u{e8b7}" } else { "\u{ecaa}" };
    let color = if icons.gone.contains(&path_key(&entry.path)) { theme.edge } else { theme.muted };
    c.icon(TextStyle::Icon16, glyph, place, color);
}

fn draw_entry(c: &Canvas, entry: &Entry, icons: &Icons, place: Rect, theme: &Theme) {
    let is_gone = icons.gone.contains(&path_key(&entry.path));
    let icon = Rect::new(place.x + (place.w - ICON) / 2.0, place.y + 10.0, ICON, ICON);
    draw_icon(c, entry, icons, icon, theme);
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
    pub fn new(launcher: Launcher, workspaces: Workspaces) -> Self {
        Self { launcher, workspaces, ..Self::default() }
    }

    /// Something is on it that was not there when they were loaded.
    pub fn lacks_icons(&self) -> bool {
        let icons = &self.icons;
        !self.launcher.entries().all(|entry| {
            icons.images.contains_key(&entry.icon_key()) || icons.gone.contains(&path_key(&entry.path))
        })
    }

    pub fn group(&self) -> usize {
        self.view().group
    }

    /// What is at a place there now, was at the other one before. Both views go on showing the same group.
    pub fn groups_moved(&mut self, now_at: impl Fn(usize) -> usize) {
        for view in &mut self.views {
            view.group = now_at(view.group);
        }
    }

    pub fn show_group(&mut self, i: usize) {
        self.view_mut().show_group(i);
    }

    /// The last one is on display afterwards.
    pub fn add(&mut self, entries: Vec<Entry>, to: Destination) {
        self.at = to.at;
        // there may be fewer by now
        let group = to.group.min(self.launcher.groups.len() - 1);
        self.view_mut().show_group(group);
        self.view_mut().current = self.launcher.add_all(group, to.before, entries);
        self.view_mut().reveal = true;
    }

    /// Files from outside are here, or have left. Returns whether they can be dropped here.
    pub fn hold(&mut self, at: At, point: Option<(f32, f32)>) -> bool {
        self.at = at;
        self.view_mut().incoming = point.map(|point| self.landing(point));
        let count = self.view().entries(&self.launcher).len();
        self.view().incoming.is_some_and(|(x, y)| self.view().drop_at(x, y, count).is_some())
    }

    pub fn dropped(&mut self, paths: Vec<PathBuf>, point: (f32, f32)) -> Effect {
        self.view_mut().incoming = None;
        let (x, y) = self.landing(point);
        let count = self.view().entries(&self.launcher).len();
        let (group, before) = match self.view().drop_at(x, y, count) {
            Some(Spot::Group(i)) => (i, None),
            Some(Spot::Before(i)) => (self.view().group, Some(i)),
            None => return Effect::Redraw,
        };
        Effect::Run(Command::AddEntries(paths, Destination { at: self.at, group, before }))
    }

    /// In the panel every place will do: it has come out right under the files.
    fn landing(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (view, body) = (self.view(), self.view().body);
        let is_nowhere = view.drop_at(x, y, 0).is_none();
        if self.at == At::Panel && is_nowhere { (body.right() - 1.0, body.bottom() - 1.0) } else { (x, y) }
    }

    /// They were let go of before there was a place to choose.
    pub fn dropped_at_the_edge(&mut self, paths: Vec<PathBuf>) -> Effect {
        let to = Destination { at: At::Panel, group: self.views[At::Panel as usize].group, before: None };
        Effect::Run(Command::AddEntries(paths, to))
    }

    pub fn set_icons(&mut self, icons: Icons) {
        self.icons = icons;
    }

    fn view(&self) -> &View {
        &self.views[self.at as usize]
    }

    fn view_mut(&mut self) -> &mut View {
        &mut self.views[self.at as usize]
    }

    /// The mouse is moving something around, in the panel or into it.
    pub fn is_dragging_in_panel(&self) -> bool {
        let view = &self.views[At::Panel as usize];
        view.drag.is_some() || view.incoming.is_some() || view.scroll.is_held()
    }

    /// The next time it starts afresh, in the same group.
    pub fn panel_went_away(&mut self) {
        if !self.lasts {
            self.forget_message();
        }
        let view = &mut self.views[At::Panel as usize];
        (view.current, view.drag, view.incoming, view.pressed) = (None, None, None, None);
        view.hits.moved(None);
        view.scroll.release();
    }

    /// There is nothing at this place of the panel but room next to the groups.
    pub fn can_grab_panel(&self, x: f32, y: f32) -> bool {
        let view = &self.views[At::Panel as usize];
        y < view.body.y && view.hits.at(x, y).is_none()
    }

    /// A workspace is open. Returns whether something is missing.
    pub fn opened(&mut self, problems: &[(String, Problem)], terminal: &Terminal, lang: Lang) -> bool {
        self.opening = None;
        let mut messages: Vec<String> =
            problems.iter().map(|(name, problem)| text::problem(lang, name, problem, terminal)).collect();
        // a terminal that is not there is missing for all of them
        let mut told = HashSet::new();
        messages.retain(|message| told.insert(message.clone()));
        if !messages.is_empty() {
            // what Windows has to say ends with a full stop
            let parts: Vec<&str> = messages.iter().map(|text| text.trim_end_matches(['。', '.'])).collect();
            let message = parts.join(if lang == Lang::Zh { "；" } else { "; " });
            (self.message, self.lost, self.lasts) = (Some(message), None, false);
        }
        !problems.is_empty()
    }

    /// Shows why something did not work. It `lasts` if the user has not just asked for it.
    pub fn complain(&mut self, message: String, lasts: bool) {
        (self.message, self.lost, self.lasts) = (Some(message), None, lasts);
    }

    pub(super) fn forget_message(&mut self) {
        (self.message, self.lost) = (None, None);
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
            Err(error) => {
                (self.message, self.lasts) = (Some(text::could_not_open(lang, &entry.name, &error)), false);
                let is_lost = matches!(error, LaunchError::DirMissing(_) | LaunchError::Os(2 | 3));
                self.lost = is_lost.then_some(id);
            }
        }
        false
    }

    pub(super) fn run(&mut self, id: u32, as_admin: bool, cx: &Context) -> Effect {
        self.forget_message();
        let Some(entry) = self.launcher.entry(id) else { return Effect::Redraw };
        let as_admin = as_admin || entry.needs_admin(cx.config.run_as_admin);
        Effect::Run(Command::Launch(entry.clone(), as_admin))
    }

    fn click(&mut self, hit: Hit, cx: &mut Context) -> Effect {
        match hit {
            Hit::RunAsAdmin => {
                cx.config.run_as_admin = !cx.config.run_as_admin;
                Effect::Save
            }
            Hit::Panel => {
                cx.config.panel.on = !cx.config.panel.on;
                Effect::Save
            }
            Hit::Add => match self.view().hits.area(hit) {
                Some(anchor) => launch_menu::add_menu(anchor, cx.lang),
                None => Effect::Redraw,
            },
            Hit::NewGroup => launch_menu::ask_new_group(cx.lang),
            Hit::ChooseAgain => {
                let Some(entry) = self.lost.and_then(|id| self.launcher.entry(id)) else {
                    return Effect::Redraw;
                };
                self.asked.target = Some(Target::Entry(entry.id));
                Effect::Run(Command::Pick(Pick::NewPlace { folder: entry.is_folder }))
            }
            Hit::Entry(id) => self.run(id, false, cx),
            Hit::SaveDesktop => Effect::Run(Command::NewWorkspace),
            Hit::Workspace(id) => {
                self.forget_message();
                Effect::Run(Command::OpenWorkspace(id, false))
            }
            Hit::Group(_) | Hit::Thumb => Effect::Redraw,
        }
    }
}

impl LaunchPage {
    fn drop(&mut self, Drag { id, at }: Drag) -> Effect {
        let count = self.view().entries(&self.launcher).len();
        let moved = match self.view().drop_at(at.0, at.1, count) {
            // where it is already, it stays in its place
            Some(Spot::Group(i)) if i == self.view().group => false,
            Some(Spot::Group(i)) => self.launcher.move_entry(id, i, self.launcher.groups[i].entries.len()),
            Some(Spot::Before(i)) => self.launcher.move_entry(id, self.view().group, i),
            None => false,
        };
        if moved { Effect::SaveEntries } else { Effect::Redraw }
    }
}

impl PageView for LaunchPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        let view = &mut self.views[self.at as usize];
        view.hits.clear();
        if self.at == At::Window {
            view.draw_header(c, f, cx);
        }
        let mut area = Rect { y: f.header.bottom(), h: f.body.bottom() - f.header.bottom(), ..f.header };
        let footer = Rect { y: area.bottom() - MESSAGE, h: MESSAGE, ..area };
        if self.message.is_some() {
            area.h -= MESSAGE;
        }
        let used = view.draw_workspaces(c, area, &self.workspaces, self.opening, self.at == At::Window, cx);
        let area = Rect::new(area.x, area.y + used, area.w, area.h - used);
        view.draw(c, area, &self.launcher, &self.icons, cx.theme);
        if view.entries(&self.launcher).is_empty() {
            let line = view.body.center(view.body.w, 20.0);
            c.text(TextStyle::Body, t(cx.lang, Text::DropHere), line, Align::Center, cx.theme.muted);
        }
        if let Some(message) = &self.message {
            c.line(footer.x, footer.y, footer.w, cx.theme.line);
            let mut line = footer.center(footer.w - 2.0 * MARGIN, footer.h);
            if self.lost.is_some_and(|id| self.launcher.entry(id).is_some()) {
                let label = t(cx.lang, Text::ChooseAgain);
                let width = widgets::chip_width(c, label);
                let area = Rect::new(line.right() - width, line.y, width, line.h).center(width, 24.0);
                let hover = view.hits.add(area, Hit::ChooseAgain);
                widgets::chip(c, cx.theme, area, label, hover, false, true);
                line.w -= width + 16.0;
            }
            c.text(TextStyle::Detail, message, line, Align::Left, cx.theme.bad);
        }
    }

    fn mouse(&mut self, event: Mouse, _: &Frame, cx: &mut Context) -> Effect {
        let view = &mut self.views[self.at as usize];
        let (body, content) = (view.body, content_height(view.entries(&self.launcher).len(), view.body));
        match event {
            Mouse::Move(x, y) => {
                let (from_x, from_y) = view.pressed_at;
                if let Some(Hit::Entry(id)) = view.pressed
                    && (x - from_x).abs().max((y - from_y).abs()) > STILL_A_CLICK
                {
                    view.pressed = None;
                    view.drag = Some(Drag { id, at: (x, y) });
                }
                if let Some(drag) = &mut view.drag {
                    drag.at = (x, y);
                }
                let dragged = view.scroll.drag(y - body.y, content, body.h) || view.drag.is_some();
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
                    view.pressed_at = (x, y);
                    Effect::None
                }
            },
            Mouse::Lost => {
                view.scroll.release();
                view.pressed = None;
                view.drag = None;
                Effect::Redraw
            }
            Mouse::Up => {
                view.scroll.release();
                if let Some(drag) = view.drag.take() {
                    return self.drop(drag);
                }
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
            // not while something is being dragged
            Mouse::Right(x, y) if view.drag.is_none() => match view.hits.at(x, y) {
                Some(Hit::Entry(id)) => {
                    view.current = Some(id);
                    self.open_menu(Target::Entry(id), x, y, cx.lang)
                }
                Some(Hit::Workspace(id)) => self.open_menu(Target::Workspace(id), x, y, cx.lang),
                Some(Hit::Group(i)) => {
                    if i != view.group {
                        view.show_group(i);
                    }
                    self.open_menu(Target::Group(i), x, y, cx.lang)
                }
                _ => Effect::None,
            },
            Mouse::Right(..) => Effect::None,
        }
    }

    fn key(&mut self, key: ListKey, _: &Frame, cx: &mut Context) -> Effect {
        let view = &mut self.views[self.at as usize];
        let last_group = self.launcher.groups.len() - 1;
        match key {
            ListKey::Enter => return view.current.map_or(Effect::None, |id| self.run(id, false, cx)),
            ListKey::PageUp => view.show_group(view.group.saturating_sub(1)),
            ListKey::PageDown => view.show_group((view.group + 1).min(last_group)),
            _ => {}
        }
        let entries = view.entries(&self.launcher);
        let from = entries.iter().position(|entry| Some(entry.id) == view.current);
        let to = step(from, entries.len(), columns(view.body.w), key);
        view.current = to.map(|i| entries[i].id);
        view.reveal = true;
        Effect::Redraw
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        self.chosen_in_menu(menu, index, cx)
    }

    fn picked(&mut self, pick: Pick, path: PathBuf, _: &mut Context) -> Effect {
        self.picked_a_file(pick, path)
    }

    fn answered(&mut self, prompt: Prompt, answer: String, _: &mut Context) -> Effect {
        self.answered_question(prompt, &answer)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::config::Config;
    use crate::launcher::Rights;
    use crate::launcher::tests::launcher;
    use crate::terminal::FoundTerminals;
    use crate::ui::layout::frame;
    use crate::ui::theme::DARK;

    pub fn page() -> LaunchPage {
        let paths = [r"C:\a.exe", r"C:\b.exe", r"C:\c.txt", r"C:\d.exe", r"C:\e.exe"];
        let launcher = launcher(&[("日常", &paths), ("空的", &[]), ("游戏", &[r"D:\f.exe"])]);
        let mut page = LaunchPage::new(launcher, Workspaces::default());
        // three in a row
        page.view_mut().body = Rect::new(0.0, 0.0, 3.0 * (TILE + GAP), 100.0);
        page
    }

    pub fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let found = FoundTerminals::default();
        f(&mut Context {
            config,
            found: &found,
            sessions: &[],
            history: &[],
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart: false,
            push: None,
            hotkey_taken: false,
            theme: &DARK,
            index: &Default::default(),
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Default::default(),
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
        assert_eq!(page.view().group, 2);
    }

    #[test]
    fn a_double_click_starts_only_one() {
        let (mut page, mut config) = (page(), Config::default());
        let f = frame(1000.0, 640.0, false);
        page.view_mut().hits.add(Rect::new(0.0, 0.0, 88.0, 88.0), Hit::Entry(1));
        page.view_mut().hits.add(Rect::new(92.0, 0.0, 88.0, 88.0), Hit::Entry(2));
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
    fn an_entry_is_dropped_where_the_line_is() {
        let mut page = page();
        page.view_mut().body = Rect::new(0.0, 40.0, 3.0 * (TILE + GAP), 400.0);
        page.view_mut().tabs = vec![Rect::new(0.0, 0.0, 50.0, 30.0), Rect::new(60.0, 0.0, 50.0, 30.0)];
        let spot = |x, y, count| page.view().drop_at(x, y, count);
        assert_eq!([spot(30.0, 60.0, 5), spot(60.0, 60.0, 5)], [0, 1].map(|i| Some(Spot::Before(i))));
        // the end of the first row and the start of the second one are the same place
        assert_eq!([spot(270.0, 60.0, 5), spot(10.0, 140.0, 5)], [Some(Spot::Before(3)); 2]);
        assert_eq!(
            (page.view().gap_at(270.0, 60.0, 5), page.view().gap_at(10.0, 140.0, 5)),
            ((0, 3), (1, 0))
        );
        // behind the last one, however far away
        assert_eq!([spot(270.0, 140.0, 5), spot(10.0, 400.0, 5)], [Some(Spot::Before(5)); 2]);
        assert_eq!(
            (page.view().gap_at(10.0, 400.0, 3), page.view().gap_at(10.0, 400.0, 0)),
            ((0, 3), (0, 0))
        );
        assert_eq!(
            (spot(70.0, 10.0, 5), spot(300.0, 60.0, 5), spot(10.0, 35.0, 5)),
            (Some(Spot::Group(1)), None, None)
        );
    }

    #[test]
    fn dragging_moves_and_does_not_start() {
        let (mut page, mut config) = (page(), Config::default());
        let f = frame(1000.0, 640.0, false);
        page.view_mut().body = Rect::new(0.0, 40.0, 3.0 * (TILE + GAP), 400.0);
        page.view_mut().tabs = vec![Rect::new(0.0, 0.0, 50.0, 30.0), Rect::new(60.0, 0.0, 50.0, 30.0)];
        page.view_mut().hits.add(Rect::new(0.0, 40.0, TILE, TILE), Hit::Entry(1));
        let mut drag = |page: &mut LaunchPage, to: (f32, f32)| {
            with_context(&mut config, |cx| {
                page.mouse(Mouse::Down(40.0, 80.0), &f, cx);
                page.mouse(Mouse::Move(44.0, 80.0), &f, cx);
                assert!(page.view().drag.is_none());
                page.mouse(Mouse::Move(to.0, to.1), &f, cx);
                page.mouse(Mouse::Up, &f, cx)
            })
        };
        let order = |page: &LaunchPage, group: usize| {
            page.launcher.groups[group].entries.iter().map(|entry| entry.id).collect::<Vec<_>>()
        };
        assert!(matches!(drag(&mut page, (180.0, 80.0)), Effect::SaveEntries));
        assert_eq!(order(&page, 0), [2, 1, 3, 4, 5]);
        // outside, and on the group it is in
        for nowhere in [(500.0, 500.0), (10.0, 10.0)] {
            assert!(matches!(drag(&mut page, nowhere), Effect::Redraw));
        }
        assert_eq!(order(&page, 0), [2, 1, 3, 4, 5]);
        assert!(matches!(drag(&mut page, (70.0, 10.0)), Effect::SaveEntries));
        assert_eq!((order(&page, 0), order(&page, 1)), (vec![2, 3, 4, 5], vec![1]));
    }

    #[test]
    fn files_from_outside_go_where_the_line_is() {
        let mut page = page();
        page.view_mut().body = Rect::new(0.0, 40.0, 3.0 * (TILE + GAP), 400.0);
        page.view_mut().tabs = vec![Rect::new(0.0, 0.0, 50.0, 30.0), Rect::new(60.0, 0.0, 50.0, 30.0)];
        assert!(page.hold(At::Window, Some((100.0, 60.0))) && page.hold(At::Window, Some((70.0, 10.0))));
        assert!(!page.hold(At::Window, Some((300.0, 10.0))) && !page.hold(At::Window, None));
        let mut to = |x, y| match page.dropped(vec![r"C:\x.exe".into()], (x, y)) {
            Effect::Run(Command::AddEntries(paths, to)) => Some((paths.len(), to.group, to.before)),
            _ => None,
        };
        assert_eq!(
            [to(100.0, 60.0), to(70.0, 10.0), to(300.0, 10.0)],
            [Some((1, 0, Some(1))), Some((1, 1, None)), None]
        );
    }

    #[test]
    fn the_window_and_the_panel_do_not_get_mixed_up() {
        let mut page = page();
        for at in [At::Panel, At::Window] {
            page.at = at;
            let width = if at == At::Panel { 1.0 } else { 3.0 };
            page.view_mut().body = Rect::new(0.0, 40.0, width * (TILE + GAP), 400.0);
        }
        page.at = At::Panel;
        assert!(page.hold(At::Window, Some((200.0, 60.0))) && !page.is_dragging_in_panel());
        // there every place will do, even the very edge
        assert!(page.hold(At::Panel, Some((200.0, 0.0))) && page.is_dragging_in_panel());
        let Effect::Run(Command::AddEntries(_, to)) = page.dropped(vec![], (200.0, 0.0)) else { panic!() };
        assert_eq!(to, Destination { at: At::Panel, group: 0, before: Some(5) });
        assert!(!page.hold(At::Panel, None) && !page.is_dragging_in_panel());

        // by the time they are read, someone has gone to the other one
        page.at = At::Window;
        page.add(vec![Entry::default()], Destination { at: At::Panel, group: 1, before: None });
        assert_eq!(page.views.each_ref().map(|view| view.group), [0, 1]);
        let Effect::Run(Command::AddEntries(_, to)) = page.dropped_at_the_edge(vec![]) else { panic!() };
        assert_eq!(to, Destination { at: At::Panel, group: 1, before: None });
    }

    #[test]
    fn the_panel_takes_only_its_own_messages_along() {
        let mut page = page();
        page.launched(2, Err(LaunchError::Os(2)), Lang::En);
        page.panel_went_away();
        assert_eq!(page.message, None);
        page.complain("could not be saved".into(), true);
        page.panel_went_away();
        assert!(page.message.is_some());
    }

    #[test]
    fn administrator_rights_are_asked_for_as_set() {
        let (mut page, mut config) = (page(), Config { run_as_admin: true, ..Config::default() });
        page.launcher.entry_mut(2).unwrap().rights = Rights::Normal;
        with_context(&mut config, |cx| {
            let as_admin = [1, 2, 3].map(|id| started(page.run(id, false, cx)).unwrap().1);
            assert_eq!(as_admin, [true, false, false]);
            assert_eq!(started(page.run(2, true, cx)), Some((2, true)));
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
        assert_eq!(page.lost, Some(2));
        page.complain("something else".into(), false);
        assert_eq!(page.lost, None);
        // it was removed while Windows was asking
        assert!(!page.launched(99, Ok(()), Lang::Zh));
        assert_eq!(page.launcher.entries().map(|entry| entry.runs).collect::<Vec<_>>(), [1, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn many_groups_go_into_the_next_row() {
        let area = Rect::new(10.0, 5.0, 200.0, TAB);
        let places = wrap([90.0, 90.0, 90.0, 300.0].into_iter(), area, GAP);
        let corners: Vec<_> = places.iter().map(|place| (place.x, place.y)).collect();
        assert_eq!(corners, [(10.0, 5.0), (104.0, 5.0), (10.0, 39.0), (10.0, 73.0)]);
        assert_eq!(content_height(5, Rect::new(0.0, 0.0, 280.0, 0.0)), 2.0 * (TILE + GAP));
    }
}
