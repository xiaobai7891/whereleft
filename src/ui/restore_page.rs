//! The "restore" page: what was open before, ready to be opened again.

use std::collections::HashMap;

use super::dialog::Dialog;
use super::draw::{Align, Canvas, TextStyle};
use super::layout::{Frame, MARGIN, Rect, columns};
use super::list::{self, ListKey, ListState, ROW};
use super::page::{Command, Context, Effect, MenuId, Mouse, PageView, Prompt, draw_header};
use super::popup::MenuItem;
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use super::worker::Plan;
use crate::capture::ItemKind;
use crate::history::path_key;
use crate::listing::format_when;
use crate::restore::{Row, Status, merge};
use crate::snapshot::{SessionKey, Snapshot};
use crate::text::{self, Lang, Text, t};
use crate::win::icon::Image;
use crate::win::time;

const HEADING: f32 = 36.0;
pub const ICON: f32 = 20.0;
/// Of the column that says what is going on with a row.
const STATUS: f32 = 128.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Record,
    Row(usize),
    Check(usize),
    Thumb,
    All,
    /// Restore, or stop while restoring.
    Go,
}

/// What can be done with a row.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RowAction {
    Start,
    Arguments,
    NeverShow,
}

#[derive(Debug, PartialEq)]
enum Line {
    Heading(Text),
    Row(usize),
}

#[derive(Default)]
pub struct RestorePage {
    loaded: bool,
    records: Vec<Snapshot>,
    chosen: usize,
    /// The record `rows` was made from, which lags behind `chosen` for a moment.
    rows_of: Option<(SessionKey, u32)>,
    rows: Vec<Row>,
    keys: Vec<String>,
    /// By row key.
    icons: HashMap<String, Image>,
    /// Only for the current row; the ticks are in `rows`.
    list: ListState,
    running: bool,
    /// Row to scroll to with the next drawing.
    reveal: Option<usize>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    scroll: Scroll,
    /// The choices of the open menu: the list may change while it is open.
    offered: Vec<RowAction>,
}

impl RestorePage {
    pub fn load(&mut self, plan: Plan) {
        self.records = plan.records;
        self.chosen = plan.chosen;
        let same_record = self.loaded && self.rows_of == self.record();
        self.rows = if same_record { merge(&self.rows, plan.rows) } else { plan.rows };
        self.rows_of = self.record();
        self.icons = plan.icons;
        self.loaded = true;
        self.rows_changed();
    }

    fn rows_changed(&mut self) {
        self.keys = self.rows.iter().map(|row| row.item.key()).collect();
        list::keep_current(&mut self.list, &self.keys);
        // rows may have moved: a click must not reach the row that used to be there
        self.hits.clear();
    }

    /// The chosen record, so that looking again does not switch to another one.
    pub fn record(&self) -> Option<(SessionKey, u32)> {
        self.records.get(self.chosen).map(|record| (record.session, record.seq))
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn progress(&mut self, key: &str, status: Status) {
        let Some(i) = self.keys.iter().position(|other| other == key) else { return };
        if !matches!(status, Status::Pending | Status::Starting | Status::Failed(_)) {
            self.rows[i].checked = false;
        }
        self.rows[i].status = status;
        self.reveal = Some(i);
    }

    pub fn finished(&mut self) {
        self.running = false;
    }

    fn can_tick(&self, i: usize) -> bool {
        !self.running
            && !matches!(self.rows[i].status, Status::AlreadyOpen | Status::Missing | Status::Starting)
    }

    fn set_ticked(&mut self, i: usize, ticked: bool, cx: &mut Context) {
        if self.can_tick(i) && self.rows[i].checked != ticked {
            self.rows[i].checked = ticked;
            cx.config.remembered.insert(self.keys[i].clone(), ticked);
        }
    }

    /// The rows "select all" is about: not those that already run.
    fn waiting(&self) -> Vec<usize> {
        let runs = |row: &Row| matches!(row.status, Status::InBackground | Status::Started);
        (0..self.rows.len()).filter(|&i| self.can_tick(i) && !runs(&self.rows[i])).collect()
    }

    fn all_ticked(&self) -> bool {
        let waiting = self.waiting();
        !waiting.is_empty() && waiting.iter().all(|&i| self.rows[i].checked)
    }

    fn tick_all(&mut self, cx: &mut Context) -> Effect {
        let ticked = !self.all_ticked();
        for i in self.waiting() {
            self.set_ticked(i, ticked, cx);
        }
        Effect::Save
    }

    /// Starts everything ticked, or a single row.
    fn start(&mut self, only: Option<usize>) -> Effect {
        let mut rows = self.rows.clone();
        if let Some(only) = only {
            for (i, row) in rows.iter_mut().enumerate() {
                row.checked = i == only && self.can_tick(i);
            }
        }
        if self.running || !rows.iter().any(|row| row.checked) {
            return Effect::None;
        }
        self.running = true;
        Effect::Run(Command::Restore(rows))
    }

    fn actions(&self, i: usize) -> Vec<(RowAction, Text)> {
        let mut actions = vec![];
        if self.can_tick(i) {
            let again = matches!(self.rows[i].status, Status::Failed(_) | Status::Cancelled);
            actions.push((RowAction::Start, if again { Text::Retry } else { Text::Start }));
        }
        if is_program(self.rows[i].item.kind) {
            actions.push((RowAction::Arguments, Text::SetArguments));
        }
        actions.push((RowAction::NeverShow, Text::NeverShow));
        actions
    }

    fn run_action(&mut self, i: usize, action: RowAction, cx: &mut Context) -> Effect {
        match action {
            RowAction::Start => self.start(Some(i)),
            RowAction::Arguments => {
                let dialog = Dialog {
                    title: t(cx.lang, Text::Arguments).into(),
                    text: vec![self.rows[i].item.name.clone()],
                    input: Some(cx.config.app_args.get(&self.keys[i]).cloned().unwrap_or_default()),
                    ok: t(cx.lang, Text::Ok).into(),
                    cancel: Some(t(cx.lang, Text::Cancel).into()),
                    ..Dialog::default()
                };
                Effect::Run(Command::Ask { prompt: Prompt::ProgramArguments, dialog })
            }
            RowAction::NeverShow => {
                let row = self.rows.remove(i);
                let path = path_key(&row.item.path);
                cx.config.never_show.insert(row.item.key());
                cx.config.extra_apps.retain(|exe| path_key(exe) != path);
                self.rows_changed();
                Effect::Save
            }
        }
    }

    fn current(&self) -> Option<usize> {
        self.keys.iter().position(|key| Some(key) == self.list.current.as_ref())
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
            let name = group_of(row.item.kind);
            if group != Some(name) {
                add(Line::Heading(name), if group.is_none() { HEADING - 2.0 } else { HEADING });
                group = Some(name);
            }
            add(Line::Row(i), ROW);
        }
        lines
    }

    fn content_height(&self) -> f32 {
        self.lines().last().map_or(0.0, |(_, area)| area.bottom())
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
        let (row, key) = (&self.rows[i], &self.keys[i]);
        let hover = self.hits.add(line.clip(view), Hit::Row(i));
        widgets::row_background(c, cx.theme, line, self.list.current.as_ref() == Some(key), hover);

        let [check, name, path, last] = columns(line, STATUS);
        self.hits.add(check.clip(view), Hit::Check(i));
        widgets::checkbox(c, cx.theme, check, row.checked, self.can_tick(i) || self.running);

        let cell = |column: Rect| Rect::new(column.x, column.y, column.w - 16.0, column.h);
        let mut name = cell(name);
        if is_program(row.item.kind) {
            let place = Rect::new(name.x, name.y + (name.h - ICON) / 2.0, ICON, ICON);
            match self.icons.get(key) {
                Some(image) => c.image(image, place),
                None => c.icon(TextStyle::Icon16, "\u{ecaa}", place, cx.theme.muted),
            }
            name = Rect::new(name.x + ICON + 10.0, name.y, name.w - ICON - 10.0, name.h);
        }
        let open = matches!(row.status, Status::AlreadyOpen | Status::InBackground | Status::Missing);
        let color = if open && !row.checked { cx.theme.muted } else { cx.theme.text };
        c.text(TextStyle::Body, &row.item.name, name, Align::Left, color);

        let (detail, color) = match &row.status {
            Status::Failed(error) => {
                (text::restore_error(cx.lang, error, &cx.config.terminal, &row.item.name), cx.theme.bad)
            }
            _ => (row.item.path.to_string_lossy().into_owned(), cx.theme.muted),
        };
        c.text(TextStyle::Detail, &detail, cell(path), Align::Left, color);
        let status = text::status(cx.lang, row.item.kind, &row.status);
        c.text(TextStyle::Detail, status, last, Align::Left, color);
    }

    fn record_labels(&self, lang: Lang) -> Vec<String> {
        let now_ms = time::now_ms();
        let now = time::local(now_ms);
        let label = |record: &Snapshot| {
            let taken = record.taken_ms;
            let when = text::when(lang, format_when(time::local(taken), now, now_ms - taken));
            format!("{when} · {}", text::items(lang, record.items.len()))
        };
        self.records.iter().map(label).collect()
    }

    fn press(&mut self, hit: Hit, y: f32, double: bool, f: &Frame, cx: &mut Context) -> Effect {
        match hit {
            Hit::Record => {
                let Some(anchor) = self.hits.area(hit) else { return Effect::None };
                let labels = self.record_labels(cx.lang).into_iter().enumerate();
                let items = labels.map(|(i, label)| MenuItem::new(label, i == self.chosen)).collect();
                Effect::Run(Command::Menu { id: MenuId::Record, anchor, items })
            }
            Hit::Row(i) => {
                self.list.current = Some(self.keys[i].clone());
                if double { self.start(Some(i)) } else { Effect::Redraw }
            }
            Hit::Check(i) => {
                self.list.current = Some(self.keys[i].clone());
                self.set_ticked(i, !self.rows[i].checked, cx);
                Effect::Save
            }
            Hit::Thumb => {
                self.scroll.grab(y - f.body.y, self.content_height(), f.body.h);
                Effect::Redraw
            }
            // the second half of a double click would undo what the first has done
            Hit::All | Hit::Go => {
                self.pressed = (!double).then_some(hit);
                Effect::None
            }
        }
    }
}

fn is_program(kind: ItemKind) -> bool {
    group_of(kind) == Text::Programs
}

fn group_of(kind: ItemKind) -> Text {
    match kind {
        ItemKind::App | ItemKind::Browser | ItemKind::Tray => Text::Programs,
        ItemKind::ClaudeDir | ItemKind::ShellDir => Text::Terminals,
        ItemKind::Folder => Text::Folders,
    }
}

impl PageView for RestorePage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        draw_header(c, f, cx, Text::Restore);
        if let Some(label) = self.record_labels(cx.lang).get(self.chosen) {
            let width = widgets::drop_down_width(c.fonts(), label);
            let area = widgets::control(f.header, f.header.right() - MARGIN, width);
            let hover = !self.running && self.hits.add(area, Hit::Record);
            widgets::drop_down(c, cx.theme, area, label, hover);
        }

        if self.rows.is_empty() {
            if self.loaded {
                let line = f.body.center(f.body.w, 20.0);
                c.text(TextStyle::Body, t(cx.lang, Text::NothingYet), line, Align::Center, cx.theme.muted);
            }
        } else {
            c.clip(f.body, || self.draw_rows(c, f.body, cx));
            let content = self.content_height();
            widgets::scroll_bar(c, cx.theme, f.body, &self.scroll, content, &mut self.hits, Hit::Thumb);
        }

        let Some(footer) = f.footer else { return };
        c.line(footer.x, footer.y, footer.w, cx.theme.line);
        if !self.waiting().is_empty() {
            let label = t(cx.lang, if self.all_ticked() { Text::SelectNone } else { Text::SelectAll });
            let width = widgets::plain_button_width(c, label);
            let area = widgets::control(footer, footer.x + MARGIN + width, width);
            let hover = self.hits.add(area, Hit::All);
            widgets::plain_button(c, cx.theme, area, label, hover);
        }
        let count = self.rows.iter().filter(|row| row.checked).count();
        let (label, enabled) = if self.running {
            (t(cx.lang, Text::Stop).to_string(), true)
        } else {
            (text::counted(cx.lang, Text::RestoreSelected, count), count > 0)
        };
        let area = widgets::control(footer, footer.right() - MARGIN, widgets::button_width(c, &label));
        if enabled {
            self.hits.add(area, Hit::Go);
        }
        widgets::button(c, cx.theme, area, &label, enabled);
    }

    fn mouse(&mut self, event: Mouse, f: &Frame, cx: &mut Context) -> Effect {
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
                Some(hit) => self.press(hit, y, matches!(event, Mouse::Double(..)), f, cx),
                None => Effect::None,
            },
            Mouse::Right(x, y) => match self.hits.at(x, y) {
                Some(Hit::Row(i) | Hit::Check(i)) if !self.running => {
                    self.list.current = Some(self.keys[i].clone());
                    let (actions, labels): (Vec<_>, Vec<_>) = self.actions(i).into_iter().unzip();
                    self.offered = actions;
                    let items = labels.iter().map(|label| MenuItem::new(t(cx.lang, *label), false)).collect();
                    let anchor = Rect::new(x, y, 0.0, 0.0);
                    Effect::Run(Command::Menu { id: MenuId::RestoreRow, anchor, items })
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
                match self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit)) {
                    Some(Hit::All) => self.tick_all(cx),
                    Some(Hit::Go) if self.running => Effect::Run(Command::StopRestoring),
                    Some(Hit::Go) => self.start(None),
                    _ => Effect::Redraw,
                }
            }
            Mouse::Wheel(delta) => {
                self.scroll.by(delta, self.content_height(), f.body.h);
                Effect::Redraw
            }
        }
    }

    fn key(&mut self, key: ListKey, f: &Frame, cx: &mut Context) -> Effect {
        match (key, self.current()) {
            (ListKey::Space, Some(i)) => {
                self.set_ticked(i, !self.rows[i].checked, cx);
                return Effect::Save;
            }
            (ListKey::Enter, Some(i)) => return self.start(Some(i)),
            (ListKey::CtrlEnter, _) => return self.start(None),
            _ => {}
        }
        list::on_key(&mut self.list, &self.keys, (f.body.h / ROW) as usize, key);
        self.reveal = self.current();
        Effect::Redraw
    }

    fn chosen(&mut self, menu: MenuId, index: usize, cx: &mut Context) -> Effect {
        match (menu, self.current()) {
            (MenuId::Record, _) => {
                self.chosen = index;
                Effect::Run(Command::LoadRecord)
            }
            (MenuId::RestoreRow, Some(i)) => self.run_action(i, self.offered[index], cx),
            _ => Effect::None,
        }
    }

    fn answered(&mut self, prompt: Prompt, answer: String, cx: &mut Context) -> Effect {
        let (Prompt::ProgramArguments, Some(i)) = (prompt, self.current()) else { return Effect::None };
        let (key, args) = (self.keys[i].clone(), answer.trim());
        if args.is_empty() {
            cx.config.app_args.remove(&key);
        } else {
            cx.config.app_args.insert(key, args.into());
        }
        Effect::Save
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Item;
    use crate::config::Config;
    use crate::terminal::{FoundTerminals, LaunchError};
    use crate::ui::layout::frame;
    use crate::ui::theme::DARK;

    const KINDS: [ItemKind; 6] = [
        ItemKind::App,
        ItemKind::Tray,
        ItemKind::ClaudeDir,
        ItemKind::ShellDir,
        ItemKind::Folder,
        ItemKind::Folder,
    ];

    fn plan(states: &[(bool, Status)]) -> Plan {
        let row = |(i, (checked, status)): (usize, &(bool, Status))| Row {
            item: Item { kind: KINDS[i], path: format!(r"D:\{i}").into(), name: i.to_string() },
            checked: *checked,
            status: status.clone(),
        };
        let rows: Vec<Row> = states.iter().enumerate().map(row).collect();
        let items = rows.iter().map(|row| row.item.clone()).collect();
        let record = Snapshot { version: 1, session: SessionKey { logon_ms: 1 }, seq: 2, taken_ms: 3, items };
        Plan { round: 0, records: vec![record], chosen: 0, rows, icons: HashMap::new() }
    }

    fn page(states: &[(bool, Status)]) -> RestorePage {
        let mut page = RestorePage::default();
        page.load(plan(states));
        page
    }

    fn with_context<R>(config: &mut Config, f: impl FnOnce(&mut Context) -> R) -> R {
        let found = FoundTerminals::default();
        let mut cx = Context {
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
        };
        f(&mut cx)
    }

    fn ticks(page: &RestorePage) -> Vec<bool> {
        page.rows.iter().map(|row| row.checked).collect()
    }

    fn started(effect: Effect) -> Vec<bool> {
        match effect {
            Effect::Run(Command::Restore(rows)) => rows.iter().map(|row| row.checked).collect(),
            _ => vec![],
        }
    }

    use Status::*;

    #[test]
    fn ticks_are_remembered_and_impossible_ones_refused() {
        let mut page =
            page(&[(true, Pending), (false, InBackground), (false, AlreadyOpen), (false, Missing)]);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            page.set_ticked(0, false, cx);
            page.set_ticked(1, true, cx);
            page.set_ticked(2, true, cx);
            page.set_ticked(3, true, cx);
        });
        assert_eq!(ticks(&page), [false, true, false, false]);
        let remembered = |i: usize| config.remembered.get(&page.keys[i]).copied();
        assert_eq!([0, 1, 2, 3].map(remembered), [Some(false), Some(true), None, None]);
    }

    #[test]
    fn select_all_leaves_out_what_already_runs_and_turns_into_select_none() {
        let mut page =
            page(&[(true, Pending), (false, Pending), (false, InBackground), (false, AlreadyOpen)]);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            assert!(!page.all_ticked());
            page.tick_all(cx);
            assert_eq!(ticks(&page), [true, true, false, false]);
            assert!(page.all_ticked());
            page.tick_all(cx);
        });
        assert_eq!(ticks(&page), [false; 4]);
        // only what changed is a choice of the user
        assert_eq!(config.remembered.len(), 2);
    }

    #[test]
    fn nothing_to_select_is_not_all_selected() {
        assert!(!page(&[(false, AlreadyOpen)]).all_ticked());
        assert!(!page(&[]).all_ticked());
    }

    #[test]
    fn starts_what_is_ticked_or_one_row() {
        let states = [(true, Pending), (false, Pending), (true, Pending), (false, Missing)];
        assert_eq!(started(page(&states).start(None)), [true, false, true, false]);
        assert_eq!(started(page(&states).start(Some(1))), [false, true, false, false]);
        assert!(started(page(&states).start(Some(3))).is_empty());
        assert!(started(page(&[(false, Pending)]).start(None)).is_empty());
        // a second click while the first one is still at work
        let mut busy = page(&states);
        assert!(!started(busy.start(None)).is_empty());
        assert!(busy.is_running() && started(busy.start(None)).is_empty());
        assert!(!busy.can_tick(1));
        busy.finished();
        assert!(busy.can_tick(1));
    }

    #[test]
    fn finished_rows_lose_their_tick_and_failed_ones_keep_it() {
        let mut page = page(&[(true, Pending), (true, Pending), (true, Pending), (true, Pending)]);
        let keys = page.keys.clone();
        page.progress(&keys[0], Starting);
        assert_eq!(page.rows[0].status, Starting);
        page.progress(&keys[0], Started);
        page.progress(&keys[1], Failed(LaunchError::Os(5)));
        page.progress(&keys[2], Cancelled);
        page.progress("unknown", Started);
        assert_eq!(ticks(&page), [false, true, false, true]);
        page.progress(&keys[3], InBackground);
        assert_eq!(ticks(&page), [false, true, false, false]);
    }

    #[test]
    fn looking_again_keeps_ticks_but_another_record_starts_afresh() {
        let mut page = page(&[(true, Pending), (true, Pending)]);
        page.rows[0].checked = false;
        page.load(plan(&[(true, Pending), (true, Pending)]));
        assert_eq!(ticks(&page), [false, true]);
        let mut other = plan(&[(true, Pending), (true, Pending)]);
        other.records[0].seq = 1;
        page.load(other);
        assert_eq!(ticks(&page), [true, true]);
    }

    #[test]
    fn rows_are_grouped_without_gaps() {
        let states: Vec<_> = KINDS.iter().map(|_| (true, Pending)).collect();
        let lines = page(&states).lines();
        let order: Vec<&Line> = lines.iter().map(|(line, _)| line).collect();
        use Line::{Heading, Row};
        assert_eq!(
            order,
            [
                &Heading(Text::Programs),
                &Row(0),
                &Row(1),
                &Heading(Text::Terminals),
                &Row(2),
                &Row(3),
                &Heading(Text::Folders),
                &Row(4),
                &Row(5),
            ]
        );
        assert_eq!(lines[0].1.y, 0.0);
        assert!(lines.windows(2).all(|pair| pair[0].1.bottom() == pair[1].1.y));
        assert!(page(&[]).lines().is_empty());
    }

    #[test]
    fn keys_tick_and_start() {
        let mut page = page(&[(true, Pending), (false, Pending)]);
        let f = frame(1000.0, 640.0, true);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            page.key(ListKey::Down, &f, cx);
            page.key(ListKey::Space, &f, cx);
            assert_eq!(ticks(&page), [true, true]);
            page.key(ListKey::Space, &f, cx);
            assert_eq!(started(page.key(ListKey::Enter, &f, cx)), [false, true]);
            page.finished();
            assert_eq!(started(page.key(ListKey::CtrlEnter, &f, cx)), [true, false]);
        });
    }

    #[test]
    fn a_double_click_on_the_button_does_not_stop_what_it_started() {
        let mut page = page(&[(true, Pending), (true, Pending)]);
        let f = frame(1000.0, 640.0, true);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Go);
            page.mouse(Mouse::Move(5.0, 5.0), &f, cx);
            page.mouse(Mouse::Down(5.0, 5.0), &f, cx);
            assert_eq!(started(page.mouse(Mouse::Up, &f, cx)), [true, true]);
            page.mouse(Mouse::Double(5.0, 5.0), &f, cx);
            assert!(matches!(page.mouse(Mouse::Up, &f, cx), Effect::Redraw));
            // a click of its own does stop
            page.mouse(Mouse::Down(5.0, 5.0), &f, cx);
            assert!(matches!(page.mouse(Mouse::Up, &f, cx), Effect::Run(Command::StopRestoring)));
        });
    }

    #[test]
    fn never_show_removes_the_row_for_good() {
        let mut page = page(&[(true, Pending), (true, Pending)]);
        let mut config = Config { extra_apps: vec![r"d:\0".into()], ..Config::default() };
        let key = page.keys[0].clone();
        with_context(&mut config, |cx| page.run_action(0, RowAction::NeverShow, cx));
        assert_eq!(page.rows.len(), 1);
        assert!(config.never_show.contains(&key) && config.extra_apps.is_empty());
    }

    #[test]
    fn a_menu_means_what_it_showed_even_if_the_list_changes_meanwhile() {
        let mut page = page(&[(true, Pending), (true, Pending)]);
        let f = frame(1000.0, 640.0, true);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            page.hits.add(Rect::new(0.0, 0.0, 10.0, 10.0), Hit::Row(0));
            let Effect::Run(Command::Menu { items, .. }) = page.mouse(Mouse::Right(5.0, 5.0), &f, cx) else {
                panic!("no menu");
            };
            assert_eq!(items[1].label, t(Lang::Zh, Text::SetArguments));
            // it was started elsewhere, so "start" is no longer among the choices
            page.load(plan(&[(false, AlreadyOpen), (true, Pending)]));
            let effect = page.chosen(MenuId::RestoreRow, 1, cx);
            assert!(matches!(effect, Effect::Run(Command::Ask { .. })));
        });
        assert!(config.never_show.is_empty());
    }

    #[test]
    fn typed_arguments_are_kept_per_program() {
        let mut page = page(&[(true, Pending)]);
        let mut config = Config::default();
        with_context(&mut config, |cx| {
            page.answered(Prompt::ProgramArguments, "  --profile work ".into(), cx);
            assert_eq!(cx.config.app_args.get(&page.keys[0]).unwrap(), "--profile work");
            page.answered(Prompt::ProgramArguments, " ".into(), cx);
            assert!(cx.config.app_args.is_empty());
        });
    }
}
