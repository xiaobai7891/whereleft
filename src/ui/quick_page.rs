//! What is in the small search window: the text box, the best results below it, and the keys at the bottom.

use std::path::PathBuf;

use super::draw::{Align, Canvas, TextStyle};
use super::files::{self, FileAction};
use super::find_page::{draw_name, folder_of};
use super::layout::{Frame, Rect};
use super::list::ListKey;
use super::page::{Command, Context, Effect, Mouse, PageView};
use super::results::Results;
use super::widgets::{self, Hits};
use crate::finder::{Asker, Found, IndexState, Order};
use crate::panel::{Area, Screen};
use crate::query::find::{Query, problem};
use crate::query::parse::Problem;
use crate::query::plan::is_about_content;
use crate::text::{self, Lang, Text, t};

pub const WIDTH: f32 = 640.0;
/// The part with the text box.
const INPUT: f32 = 52.0;
const ROW: f32 = 48.0;
/// Above and below the rows.
const GAP: f32 = 6.0;
const KEYS: f32 = 36.0;
/// So many results are shown if there is room for them.
const MOST: usize = 8;
const SIDE: f32 = 18.0;
const ICON: f32 = 16.0;

pub struct QuickPage {
    query: String,
    results: Results,
    /// How many rows fit on the screen.
    most: usize,
    /// Why something has failed.
    pub message: Option<String>,
    /// Why nothing can be searched for with what was typed. The results are those of what was typed before.
    problem: Option<Problem>,
    /// By their places in the list.
    hits: Hits<usize>,
    pressed: Option<PathBuf>,
}

impl Default for QuickPage {
    fn default() -> Self {
        Self {
            query: String::new(),
            results: Results::new(ROW),
            most: MOST,
            message: None,
            problem: None,
            hits: Hits::default(),
            pressed: None,
        }
    }
}

/// How many rows there is room for.
fn most_rows(screen: &Screen) -> usize {
    let room = screen.work[3] as f32 / screen.scale - INPUT - 2.0 * GAP - KEYS;
    ((room / ROW) as usize).clamp(1, MOST)
}

/// Where the window goes if its content is so high. The top stays where it is whatever the height is, and there is
/// always room for all rows.
pub fn place(screen: &Screen, height: f32) -> Area {
    let px = |v: f32| (v * screen.scale).round() as i32;
    let [x, y, w, h] = screen.work;
    let highest = px(INPUT + most_rows(screen) as f32 * ROW + 2.0 * GAP + KEYS).min(h);
    let width = px(WIDTH).min(w);
    [x + (w - width) / 2, y + (h / 5).min(h - highest), width, px(height).min(h)]
}

/// Where the box for the text goes.
pub fn text_area(width: f32) -> Rect {
    let left = SIDE + ICON + 12.0;
    Rect::new(left, 14.0, width - left - SIDE, 24.0)
}

impl QuickPage {
    /// The window opens. Nothing is left from the last time.
    pub fn start_over(&mut self, screen: &Screen) {
        self.results.clear();
        self.most = most_rows(screen);
        self.query.clear();
        (self.message, self.problem, self.pressed) = (None, None, None);
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) -> Effect {
        if self.query == query {
            return Effect::None;
        }
        self.query = query;
        self.message = None;
        self.problem = problem(&self.query);
        if self.problem.is_some() {
            return Effect::Redraw;
        }
        if self.needs_page() {
            // what was asked before does not matter any more
            self.results.clear();
            self.forget_places();
            return Effect::Redraw;
        }
        self.forget_places();
        self.pressed = None;
        Effect::Run(Command::Find(self.question()))
    }

    /// Until the rows are drawn again, a click must not reach one that takes the place of another one.
    fn forget_places(&mut self) {
        self.hits.clear();
    }

    /// Reading files takes longer than anybody keeps this window open.
    fn needs_page(&self) -> bool {
        is_about_content(&self.query)
    }

    pub fn question(&mut self) -> Order {
        let (round, _) = self.results.ask(true);
        let query = Query { text: self.query.clone(), ..Query::default() };
        Order::Ask(Asker::Quick, round, query, self.most)
    }

    /// Returns what was pressed while everybody was waiting for this.
    pub fn load(&mut self, found: Found) -> Option<ListKey> {
        self.forget_places();
        // so few rows are not divided into those here and those in other places
        self.results.load(Found { main: found.total, ..found })
    }

    /// What there is to say instead of results.
    fn status(&self, lang: Lang, index: &IndexState) -> Option<String> {
        if index.ready.is_empty() {
            return Some(match &index.building {
                Some((place, count)) => text::indexing(lang, place, *count),
                None => t(lang, Text::NoIndex).into(),
            });
        }
        if self.needs_page() {
            return Some(t(lang, Text::ContentsInPage).into());
        }
        let is_empty = self.results.rows().is_empty() && !self.results.is_waiting();
        let is_nothing = is_empty && !self.query.trim().is_empty();
        is_nothing.then(|| t(lang, Text::NothingFound).into())
    }

    pub fn height(&self, index: &IndexState) -> f32 {
        let rows = if self.status(Lang::En, index).is_some() { 1 } else { self.results.rows().len() };
        INPUT + if rows > 0 { rows as f32 * ROW + 2.0 * GAP } else { 0.0 } + KEYS
    }

    fn run(&self, action: FileAction, cx: &Context) -> Effect {
        let rows: Vec<_> = self.results.selected().cloned().collect();
        files::act(action, &rows, false, cx)
    }

    fn draw_rows(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        for (i, row) in self.results.rows().iter().enumerate() {
            let line = Rect::new(area.x + 8.0, area.y + GAP + i as f32 * ROW, area.w - 16.0, ROW);
            let is_current = self.results.is_selected(row);
            let hover = self.hits.add(line, i);
            widgets::row_background(c, cx.theme, line, is_current, hover);
            let icon = Rect::new(line.x + 10.0, line.y + (ROW - ICON) / 2.0, ICON, ICON);
            cx.icons.draw(c, cx.theme, row, icon);
            let left = icon.right() + 16.0;
            let key = if is_current { "Enter" } else { "" };
            let end = c.width(TextStyle::Caption, "Enter") + 24.0;
            let words = Rect::new(left, line.y + 5.0, line.right() - end - left, 20.0);
            draw_name(c, TextStyle::Body, row, words, cx);
            let below = Rect { y: words.bottom() + 1.0, h: 17.0, ..words };
            c.text(TextStyle::Caption, &folder_of(cx.lang, row), below, Align::Left, cx.theme.muted);
            c.text(TextStyle::Caption, key, Rect { w: line.w - 10.0, ..line }, Align::Right, cx.theme.muted);
        }
    }

    fn draw_keys(&self, c: &Canvas, area: Rect, cx: &Context) {
        c.line(area.x, area.y, area.w, cx.theme.line);
        let area = Rect::new(area.x + SIDE, area.y, area.w - 2.0 * SIDE, area.h);
        let problem = self.problem.as_ref().map(|problem| text::search_problem(cx.lang, problem));
        if let Some(message) = problem.as_ref().or(self.message.as_ref()) {
            return c.text(TextStyle::Caption, message, area, Align::Left, cx.theme.bad);
        }
        let mut x = area.x;
        for (key, text) in [
            ("Enter", Text::Open),
            ("Ctrl+Enter", Text::OpenPlace),
            ("Ctrl+T", Text::OpenInTerminal),
            ("Tab", Text::ShowInSearch),
        ] {
            for (words, color, gap) in [(key, cx.theme.text, 6.0), (t(cx.lang, text), cx.theme.muted, 18.0)] {
                let width = c.width(TextStyle::Caption, words);
                c.text(TextStyle::Caption, words, Rect { x, w: width + 1.0, ..area }, Align::Left, color);
                x += width + gap;
            }
        }
    }
}

impl PageView for QuickPage {
    fn draw(&mut self, c: &Canvas, f: &Frame, cx: &Context) {
        self.hits.clear();
        let area = f.body;
        c.icon(TextStyle::Icon16, "\u{e721}", Rect::new(SIDE, 0.0, ICON, INPUT), cx.theme.muted);
        let keys = Rect { y: area.h - KEYS, h: KEYS, ..area };
        if keys.y > INPUT {
            c.line(area.x, INPUT, area.w, cx.theme.line);
        }
        let rows = Rect { y: INPUT, h: keys.y - INPUT, ..area };
        match self.status(cx.lang, cx.index) {
            Some(status) => c.text(TextStyle::Body, &status, rows, Align::Center, cx.theme.muted),
            // the window may still be too low for them
            None => c.clip(rows, || self.draw_rows(c, rows, cx)),
        }
        self.draw_keys(c, keys, cx);
    }

    fn mouse(&mut self, event: Mouse, _: &Frame, cx: &mut Context) -> Effect {
        let redraw_if = |is_needed| if is_needed { Effect::Redraw } else { Effect::None };
        match event {
            Mouse::Move(x, y) => redraw_if(self.hits.moved(Some((x, y)))),
            Mouse::Leave => redraw_if(self.hits.moved(None)),
            Mouse::Down(x, y) => {
                let row = self.hits.press(x, y).and_then(|place| self.results.rows().get(place));
                self.pressed = row.map(|row| row.path.clone());
                Effect::None
            }
            Mouse::Up => {
                let from = self.pressed.take().and_then(|path| self.results.place_of(&path));
                let Some(place) = from.filter(|from| self.hits.under_mouse() == Some(*from)) else {
                    return Effect::None;
                };
                self.results.select(place);
                self.run(FileAction::Open, cx)
            }
            Mouse::Lost => {
                self.pressed = None;
                Effect::None
            }
            Mouse::Double(..) | Mouse::Right(..) | Mouse::Wheel(_) => Effect::None,
        }
    }

    fn key(&mut self, key: ListKey, _: &Frame, cx: &mut Context) -> Effect {
        if cx.index.ready.is_empty() || self.needs_page() {
            let is_enter = matches!(key, ListKey::Enter | ListKey::CtrlEnter);
            // the page has a button for that
            return if is_enter { Effect::Run(Command::SearchFor(self.query.clone())) } else { Effect::None };
        }
        let height = self.results.height().max(ROW);
        if !self.results.key(key, false, height) {
            return Effect::Redraw;
        }
        self.run(if key == ListKey::CtrlEnter { FileAction::Reveal } else { FileAction::Open }, cx)
    }

    fn act(&mut self, action: FileAction, _: &Frame, cx: &mut Context) -> Effect {
        match action {
            FileAction::Terminal | FileAction::Copy | FileAction::CopyPath => self.run(action, cx),
            _ => Effect::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::Config;
    use crate::query::hits::Row;
    use crate::terminal::FoundTerminals;
    use crate::ui::page::Held;

    fn screen(work: Area, scale: f32) -> Screen {
        Screen { all: work, work, scale }
    }

    fn with_context<R>(ready: &[char], f: impl FnOnce(&mut Context) -> R) -> R {
        let index = IndexState { ready: ready.into(), ..IndexState::default() };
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
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Held::default(),
            theme: &crate::ui::theme::DARK,
            lang: Lang::Zh,
        })
    }

    fn page() -> QuickPage {
        let mut page = QuickPage::default();
        page.start_over(&screen([0, 0, 1920, 1040], 1.0));
        page
    }

    fn answer(page: &mut QuickPage, names: &[&str]) -> Option<ListKey> {
        let Order::Ask(Asker::Quick, round, ..) = page.question() else { panic!() };
        load(page, round, names)
    }

    fn load(page: &mut QuickPage, round: u32, names: &[&str]) -> Option<ListKey> {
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
        page.load(Found { round, total: 100, main: 1, rows, reading: None })
    }

    fn opened(effect: Effect) -> Vec<PathBuf> {
        match effect {
            Effect::Run(Command::OpenFiles(paths)) => paths,
            _ => vec![],
        }
    }

    #[test]
    fn it_stays_on_the_screen_however_much_was_found() {
        for (work, scale) in [
            ([0, 0, 1920, 1040], 1.0),
            ([-2560, -300, 2560, 1400], 1.5),
            ([1920, 40, 1366, 728], 1.0),
            ([0, 0, 1366, 728], 2.0),
            ([0, 0, 1080, 1880], 1.25),
            ([0, 0, 800, 560], 1.5),
        ] {
            let screen = screen(work, scale);
            let mut page = QuickPage::default();
            page.start_over(&screen);
            let mut tops = vec![];
            for count in 0..=page.most {
                let names: Vec<String> = (0..count).map(|i| i.to_string()).collect();
                answer(&mut page, &names.iter().map(String::as_str).collect::<Vec<_>>());
                let index = IndexState { ready: vec!['C'], ..IndexState::default() };
                let height = page.height(&index);
                let [x, y, w, h] = place(&screen, height);
                assert!(x >= work[0] && y >= work[1], "{work:?} {count}");
                assert!(x + w <= work[0] + work[2] && y + h <= work[1] + work[3], "{work:?} {count}");
                assert!((h as f32 - height * scale).abs() <= 1.0, "nothing is cut off: {work:?} {count}");
                tops.push(y);
            }
            tops.dedup();
            assert_eq!(tops.len(), 1, "it jumps");
        }
        assert_eq!(most_rows(&screen([0, 0, 1920, 1040], 1.0)), 8);
        assert_eq!(most_rows(&screen([0, 0, 800, 300], 1.5)), 2);
    }

    #[test]
    fn the_keys_reach_what_was_found() {
        let mut page = page();
        with_context(&['C'], |cx| {
            let f = Frame::default();
            answer(&mut page, &["a", "b", "c"]);
            assert_eq!(opened(page.key(ListKey::Enter, &f, cx)), [Path::new(r"E:\a")]);
            for key in [ListKey::Down, ListKey::Down, ListKey::Down, ListKey::Up] {
                page.key(key, &f, cx);
            }
            assert_eq!(opened(page.key(ListKey::Enter, &f, cx)), [Path::new(r"E:\b")]);
            page.key(ListKey::PageDown, &f, cx);
            let shown = page.key(ListKey::CtrlEnter, &f, cx);
            assert!(matches!(shown, Effect::Run(Command::Reveal(path)) if path == Path::new(r"E:\c")));
            let copied = page.act(FileAction::CopyPath, &f, cx);
            assert!(matches!(copied, Effect::Run(Command::Copy(text)) if text == r"E:\c"));
            assert!(matches!(page.act(FileAction::Delete, &f, cx), Effect::None));
        });
    }

    #[test]
    fn who_types_fast_opens_what_was_typed() {
        let mut page = page();
        with_context(&['C'], |cx| {
            answer(&mut page, &["a"]);
            let asked = page.set_query("b".into());
            let Effect::Run(Command::Find(Order::Ask(_, round, query, count))) = asked else { panic!() };
            assert_eq!((query.text.as_str(), count), ("b", 8));
            assert!(opened(page.key(ListKey::Enter, &Frame::default(), cx)).is_empty());
            assert_eq!(load(&mut page, round - 1, &["a"]), None);
            assert_eq!(load(&mut page, round, &["b"]), Some(ListKey::Enter));
            assert!(matches!(page.set_query("b".into()), Effect::None));
        });
    }

    #[test]
    fn files_are_not_read_for_the_small_window() {
        let mut page = page();
        with_context(&['C'], |cx| {
            answer(&mut page, &["a", "b"]);
            assert!(matches!(page.set_query("content:x".into()), Effect::Redraw));
            assert!(page.status(cx.lang, cx.index).is_some() && page.results.rows().is_empty());
            assert_eq!(page.height(cx.index), INPUT + ROW + 2.0 * GAP + KEYS);
            let opened = page.key(ListKey::Enter, &Frame::default(), cx);
            assert!(matches!(opened, Effect::Run(Command::SearchFor(text)) if text == "content:x"));
            assert!(matches!(page.set_query("x".into()), Effect::Run(Command::Find(_))));
        });
    }

    #[test]
    fn a_click_opens_the_row_it_began_on() {
        let mut page = page();
        with_context(&['C'], |cx| {
            let f = Frame::default();
            answer(&mut page, &["a", "b"]);
            let mut click = |page: &mut QuickPage, from: f32, to: f32| {
                for i in 0..2 {
                    page.hits.add(Rect::new(0.0, i as f32 * 10.0, 100.0, 10.0), i);
                }
                page.mouse(Mouse::Move(5.0, from), &f, cx);
                page.mouse(Mouse::Down(5.0, from), &f, cx);
                page.mouse(Mouse::Move(5.0, to), &f, cx);
                opened(page.mouse(Mouse::Up, &f, cx))
            };
            assert_eq!(click(&mut page, 15.0, 15.0), [Path::new(r"E:\b")]);
            assert!(click(&mut page, 15.0, 5.0).is_empty());
            assert!(click(&mut page, 50.0, 5.0).is_empty());
            // others have taken their places, but the user does not see that yet
            page.hits.add(Rect::new(0.0, 0.0, 100.0, 10.0), 0);
            answer(&mut page, &["new", "a"]);
            page.mouse(Mouse::Down(5.0, 5.0), &f, cx);
            assert!(opened(page.mouse(Mouse::Up, &f, cx)).is_empty());
        });
    }

    #[test]
    fn nothing_is_left_from_the_last_time() {
        let mut page = page();
        page.set_query("a".into());
        page.message = Some("failed".into());
        let Order::Ask(_, round, ..) = page.question() else { panic!() };
        page.start_over(&screen([0, 0, 1920, 1040], 1.0));
        // this answer has come too late
        assert_eq!(load(&mut page, round, &["a"]), None);
        assert!(page.query().is_empty() && page.message.is_none());
        let index = IndexState { ready: vec!['C'], ..IndexState::default() };
        assert_eq!(page.height(&index), INPUT + KEYS);
        with_context(&[], |cx| {
            // there is no index yet: the page says more about it
            let asked = page.key(ListKey::Enter, &Frame::default(), cx);
            assert!(matches!(asked, Effect::Run(Command::SearchFor(_))));
        });
    }
}
