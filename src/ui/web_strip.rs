//! The strip at the bottom of the overview: the browsers that sessions have started.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::draw::{Align, Canvas, TextStyle};
use super::layout::{MARGIN, Rect};
use super::page::{Command, Context, Effect, Mouse};
use super::scroll::Scroll;
use super::widgets::{self, Hits};
use crate::agents::{Agent, Session};
use crate::browsers::{Place, Web};
use crate::capture::ProcId;
use crate::config::Config;
use crate::text::{self, Text, t};

const HEADER: f32 = 44.0;
const PICTURE: f32 = 84.0;
const LABEL: f32 = 26.0;
const BOTTOM: f32 = 16.0;
const GAP: f32 = 12.0;
const WIDEST: f32 = 217.0;
const NARROWEST: f32 = 160.0;
/// Sessions close browsers and start new ones all the time. The terminals above must not change their size
/// whenever that happens.
const LINGER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Fold,
    AutoHide,
    /// `Web::id`.
    Web(isize),
    /// The button of that one.
    Switch(isize),
}

#[derive(Default)]
pub struct WebStrip {
    webs: Vec<Web>,
    /// Where the session of each browser works. Kept because the browser can outlive it.
    homes: HashMap<ProcId, String>,
    /// When there was last one.
    seen: Option<Instant>,
    hits: Hits<Hit>,
    pressed: Option<Hit>,
    is_over: bool,
    /// From left to right.
    scroll: Scroll,
}

impl WebStrip {
    pub fn load(&mut self, webs: Vec<Web>, sessions: &[Session]) {
        self.homes.retain(|proc, _| webs.iter().any(|web| web.proc == *proc));
        for web in &webs {
            if let Some(session) = web.session_in(sessions) {
                self.homes.insert(web.proc, session.folder());
            }
        }
        if !webs.is_empty() {
            self.seen = Some(Instant::now());
        }
        if !webs.iter().map(|web| web.id).eq(self.webs.iter().map(|web| web.id)) {
            // a click must not reach the one that used to be there
            self.hits.clear();
        }
        self.webs = webs;
    }

    /// 0 when there is nothing to show.
    pub fn height(&self, config: &Config) -> f32 {
        match self.seen {
            Some(seen) if !self.webs.is_empty() || seen.elapsed() < LINGER => {
                if config.browsers_folded {
                    HEADER
                } else {
                    HEADER + PICTURE + LABEL + BOTTOM
                }
            }
            _ => 0.0,
        }
    }

    /// Where the pictures go, by `Web::id`, and the part of the strip in which they can be seen.
    pub fn pictures(&self, area: Rect, config: &Config) -> (Vec<(isize, Rect)>, Rect) {
        let row = row_in(area);
        if config.browsers_folded {
            return (vec![], row);
        }
        let webs = self.webs.iter().enumerate().filter(|(_, web)| web.place != Place::OffScreen);
        (webs.map(|(i, web)| (web.id, Rect { h: PICTURE, ..self.card(i, row) })).collect(), row)
    }

    fn card(&self, i: usize, row: Rect) -> Rect {
        let width = card_width(self.webs.len(), row.w);
        Rect::new(row.x + i as f32 * (width + GAP) - self.scroll.offset, row.y, width, PICTURE + LABEL)
    }

    fn content(&self, row: Rect) -> f32 {
        self.webs.len() as f32 * (card_width(self.webs.len(), row.w) + GAP) - GAP
    }

    pub fn draw(&mut self, c: &Canvas, area: Rect, cx: &Context) {
        self.hits.clear();
        c.line(area.x, area.y, area.w, cx.theme.line);
        let header = Rect::new(area.x + MARGIN, area.y, area.w - 2.0 * MARGIN, HEADER);
        let title = text::counted(cx.lang, Text::Browsers, self.webs.len());
        c.text(TextStyle::BodyStrong, &title, header, Align::Left, cx.theme.text);
        let left = header.x + c.width(TextStyle::BodyStrong, &title) + 12.0;
        let fold = Rect::new(header.right() - 20.0, header.y, 28.0, header.h).center(28.0, 28.0);
        let label = t(cx.lang, Text::AutoHide);
        let width = c.width(TextStyle::Detail, label) + 10.0 + 40.0;
        let switch = Rect::new(fold.x - 12.0 - width, header.y, width, header.h);
        let hover = self.hits.add(switch, Hit::AutoHide);
        let color = if hover { cx.theme.text } else { cx.theme.muted };
        c.text(TextStyle::Detail, label, switch, Align::Left, color);
        widgets::toggle(c, cx.theme, switch, cx.config.hide_browsers);
        let rest = Rect::new(left, header.y, switch.x - left, header.h);
        c.text(TextStyle::Detail, t(cx.lang, Text::StartedBySessions), rest, Align::Left, cx.theme.muted);
        if self.hits.add(fold, Hit::Fold) {
            c.fill(fold, 4.0, cx.theme.hover);
        }
        let arrow = if cx.config.browsers_folded { "\u{e70e}" } else { "\u{e70d}" };
        c.icon(TextStyle::Icon12, arrow, fold, cx.theme.muted);
        if cx.config.browsers_folded {
            return;
        }

        let row = row_in(area);
        self.scroll.by(0.0, self.content(row), row.w);
        c.clip(row, || {
            for (i, web) in self.webs.iter().enumerate() {
                let card = self.card(i, row);
                let hover = self.hits.add(card.clip(row), Hit::Web(web.id));
                let picture = Rect { h: PICTURE, ..card };
                c.fill(picture, 0.0, cx.theme.rail);
                c.outline(picture, 0.0, if hover { cx.theme.accent } else { cx.theme.edge });
                if web.place == Place::OffScreen {
                    let words = t(cx.lang, Text::OffScreen);
                    c.text(TextStyle::Detail, words, picture, Align::Center, cx.theme.muted);
                }

                let words = t(cx.lang, if web.place == Place::Desktop { Text::Hide } else { Text::Show });
                let width = widgets::chip_width(c, words);
                let label = Rect::new(card.x, card.y + PICTURE, card.w - width - 8.0, LABEL);
                let button = Rect::new(label.right() + 8.0, label.y, width, label.h).center(width, 20.0);
                let hover = self.hits.add(button.clip(row), Hit::Switch(web.id));
                widgets::chip(c, cx.theme, button, words, hover, false, true);
                let home = self.home(web);
                let half = Rect { w: c.width(TextStyle::BodyStrong, home).min(label.w / 2.0), ..label };
                c.text(TextStyle::BodyStrong, home, half, Align::Left, cx.theme.text);
                let left = half.right() + 8.0;
                let rest = Rect::new(left, label.y, label.right() - left, label.h);
                c.text(TextStyle::Detail, &web.title, rest, Align::Left, cx.theme.muted);
            }
        });
    }

    /// The folder of its session, or at least which program that was.
    fn home(&self, web: &Web) -> &str {
        match (self.homes.get(&web.proc), web.origin.agent) {
            (Some(folder), _) => folder,
            (None, Agent::Claude) => "Claude Code",
            (None, agent) => agent.label(),
        }
    }

    fn web(&self, id: isize) -> Option<&Web> {
        self.webs.iter().find(|web| web.id == id)
    }

    fn show(&self, id: isize) -> Effect {
        self.web(id).map_or(Effect::None, |web| Effect::Run(Command::ShowBrowser(web.proc, id)))
    }

    /// `Effect::None` when it is none of its business.
    pub fn mouse(&mut self, event: Mouse, area: Rect, cx: &mut Context) -> Effect {
        match event {
            Mouse::Move(x, y) => {
                self.is_over = area.contains(x, y);
                if self.hits.moved(Some((x, y))) { Effect::Redraw } else { Effect::None }
            }
            Mouse::Leave => {
                self.is_over = false;
                if self.hits.moved(None) { Effect::Redraw } else { Effect::None }
            }
            Mouse::Down(x, y) | Mouse::Double(x, y) => {
                self.pressed = self.hits.press(x, y);
                self.is_over = area.contains(x, y);
                if self.is_over { Effect::Redraw } else { Effect::None }
            }
            Mouse::Up => {
                let pressed = self.pressed.take().filter(|hit| self.hits.under_mouse() == Some(*hit));
                match pressed {
                    Some(Hit::Fold) => {
                        cx.config.browsers_folded = !cx.config.browsers_folded;
                        self.hits.clear();
                        Effect::Save
                    }
                    Some(Hit::AutoHide) => {
                        cx.config.hide_browsers = !cx.config.hide_browsers;
                        Effect::Save
                    }
                    Some(Hit::Web(id)) => self.show(id),
                    Some(Hit::Switch(id)) => match self.web(id) {
                        Some(web) if web.place == Place::Desktop => {
                            Effect::Run(Command::HideBrowser(web.proc))
                        }
                        _ => self.show(id),
                    },
                    None => Effect::None,
                }
            }
            Mouse::Wheel(delta) if self.is_over => {
                let row = row_in(area);
                self.scroll.by(delta, self.content(row), row.w);
                Effect::Redraw
            }
            Mouse::Lost => {
                self.pressed = None;
                Effect::None
            }
            Mouse::Wheel(_) | Mouse::Right(..) => Effect::None,
        }
    }
}

fn row_in(area: Rect) -> Rect {
    Rect::new(area.x + MARGIN, area.y + HEADER, area.w - 2.0 * MARGIN, PICTURE + LABEL)
}

fn card_width(count: usize, width: f32) -> f32 {
    ((width + GAP) / count.max(1) as f32 - GAP).clamp(NARROWEST, WIDEST)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::State;
    use crate::browsers::Origin;
    use crate::terminal::FoundTerminals;
    use crate::text::Lang;
    use crate::ui::theme;

    const AREA: Rect = Rect::new(48.0, 470.0, 952.0, 170.0);

    fn web(id: isize, session: &str) -> Web {
        Web {
            id,
            proc: ProcId { pid: id as u32, created: 1 },
            title: "Orders".into(),
            place: Place::Desktop,
            origin: Origin { agent: Agent::Claude, session: session.into(), proc: None },
        }
    }

    fn session(id: &str, cwd: &str) -> Session {
        Session {
            agent: Agent::Claude,
            proc: ProcId { pid: 1, created: 1 },
            id: id.into(),
            name: String::new(),
            cwd: cwd.into(),
            state: State::Busy,
            since_ms: 0,
        }
    }

    #[test]
    fn the_strip_is_only_there_when_it_is_needed() {
        let mut config = Config::default();
        let mut strip = WebStrip::default();
        strip.load(vec![], &[]);
        assert_eq!(strip.height(&config), 0.0);
        strip.load(vec![web(1, "a")], &[]);
        assert_eq!(strip.height(&config), AREA.h);
        assert_eq!(strip.pictures(AREA, &config).0.len(), 1);
        // the next one may be on its way
        strip.load(vec![], &[]);
        assert_eq!(strip.height(&config), AREA.h);
        strip.seen = Instant::now().checked_sub(LINGER);
        assert_eq!(strip.height(&config), 0.0);

        strip.load(vec![web(1, "a")], &[]);
        config.browsers_folded = true;
        assert_eq!(strip.height(&config), HEADER);
        assert!(strip.pictures(AREA, &config).0.is_empty());
    }

    #[test]
    fn a_browser_keeps_the_name_of_its_folder() {
        let mut strip = WebStrip::default();
        strip.load(vec![web(1, "a"), web(2, "b")], &[session("a", r"E:\orders")]);
        assert_eq!((strip.home(&strip.webs[0]), strip.home(&strip.webs[1])), ("orders", "Claude Code"));
        // its session has ended
        strip.load(vec![web(1, "a")], &[]);
        assert_eq!(strip.home(&strip.webs[0]), "orders");
        strip.load(vec![], &[]);
        assert!(strip.homes.is_empty());
    }

    #[test]
    fn many_browsers_can_all_be_reached() {
        let mut config = Config::default();
        let found = FoundTerminals::default();
        let mut cx = Context {
            config: &mut config,
            found: &found,
            sessions: &[],
            history: &[],
            isolation: &crate::isolation::NOTHING,
            isolating: None,
            autostart: false,
            push: None,
            hotkey_taken: false,
            theme: theme::pick(crate::config::ThemeChoice::Dark, true),
            index: &Default::default(),
            projects: &[],
            searches: &mut Default::default(),
            icons: &Default::default(),
            held: Default::default(),
            lang: Lang::En,
        };
        let mut strip = WebStrip::default();
        strip.load((1..=9).map(|id| web(id, "a")).collect(), &[]);
        let edges = |strip: &WebStrip, config: &Config| {
            let (pictures, row) = strip.pictures(AREA, config);
            (pictures[0].1.x - row.x, pictures[8].1.right() - row.right())
        };
        let (first, last) = edges(&strip, cx.config);
        assert!(first == 0.0 && last > 0.0);
        // only when the mouse is there
        strip.mouse(Mouse::Wheel(9_999.0), AREA, &mut cx);
        assert_eq!(edges(&strip, cx.config).0, 0.0);
        strip.mouse(Mouse::Move(AREA.x + 50.0, AREA.y + 60.0), AREA, &mut cx);
        strip.mouse(Mouse::Wheel(9_999.0), AREA, &mut cx);
        assert!(edges(&strip, cx.config).1.abs() < 0.1);
    }
}
