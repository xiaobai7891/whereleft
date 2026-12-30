//! The few controls all pages share, and finding out which one the mouse is over.

use super::draw::{Align, Canvas, Fonts, TextStyle};
use super::layout::{CONTROL, Rect};
use super::scroll::Scroll;
use super::theme::{Theme, WHITE};

/// So far the mouse can move with the button down before something is dragged.
pub const STILL_A_CLICK: f32 = 6.0;

/// The clickable areas of the last drawing. Must be cleared when what they stand for changes.
pub struct Hits<T> {
    areas: Vec<(Rect, T)>,
    mouse: Option<(f32, f32)>,
}

impl<T> Default for Hits<T> {
    fn default() -> Self {
        Self { areas: vec![], mouse: None }
    }
}

impl<T: Copy + PartialEq> Hits<T> {
    pub fn clear(&mut self) {
        self.areas.clear();
    }

    /// Returns whether the mouse is over it.
    pub fn add(&mut self, area: Rect, id: T) -> bool {
        self.areas.push((area, id));
        self.is_over(area)
    }

    /// For what is drawn before its area is known.
    pub fn is_over(&self, area: Rect) -> bool {
        self.mouse.is_some_and(|(x, y)| area.contains(x, y))
    }

    /// Areas added later lie on top.
    pub fn at(&self, x: f32, y: f32) -> Option<T> {
        self.areas.iter().rev().find(|(area, _)| area.contains(x, y)).map(|(_, id)| *id)
    }

    /// What a mouse button went down on, which is also where it is when it comes up again.
    pub fn press(&mut self, x: f32, y: f32) -> Option<T> {
        self.mouse = Some((x, y));
        self.at(x, y)
    }

    pub fn area(&self, id: T) -> Option<Rect> {
        self.areas.iter().rev().find(|(_, other)| *other == id).map(|(area, _)| *area)
    }

    /// Returns whether something else is under the mouse now.
    pub fn moved(&mut self, to: Option<(f32, f32)>) -> bool {
        let before = self.under_mouse();
        self.mouse = to;
        self.under_mouse() != before
    }

    pub fn under_mouse(&self) -> Option<T> {
        self.mouse.and_then(|(x, y)| self.at(x, y))
    }
}

const PADDING: f32 = 10.0;
const ARROW: f32 = 12.0;
const RADIUS: f32 = 4.0;

pub fn drop_down_width(fonts: &Fonts, label: &str) -> f32 {
    fonts.width(TextStyle::Body, label) + 2.0 * PADDING + 8.0 + ARROW
}

pub fn drop_down(c: &Canvas, theme: &Theme, area: Rect, label: &str, hover: bool) {
    c.fill(area, RADIUS, if hover { theme.hover } else { theme.field });
    c.outline(area, RADIUS, theme.edge);
    let text = Rect::new(area.x + PADDING, area.y, area.w - 2.0 * PADDING - 8.0 - ARROW, area.h);
    c.text(TextStyle::Body, label, text, Align::Left, theme.text);
    let arrow = Rect::new(area.right() - PADDING - ARROW, area.y, ARROW, area.h);
    c.icon(TextStyle::Icon12, "\u{e70d}", arrow, theme.muted);
}

/// Looks like a text box but opens something when clicked.
pub fn field(c: &Canvas, theme: &Theme, area: Rect, label: &str, hover: bool) {
    c.fill(area, RADIUS, if hover { theme.hover } else { theme.field });
    c.outline(area, RADIUS, theme.edge);
    let text = Rect::new(area.x + PADDING, area.y, area.w - 2.0 * PADDING, area.h);
    c.text(TextStyle::Body, label, text, Align::Left, theme.text);
}

pub fn button_width(c: &Canvas, label: &str) -> f32 {
    c.width(TextStyle::BodyStrong, label) + 40.0
}

/// The one accented button of a page.
pub fn button(c: &Canvas, theme: &Theme, area: Rect, label: &str, enabled: bool) {
    if enabled {
        c.fill(area, RADIUS, theme.accent);
        c.text(TextStyle::BodyStrong, label, area, Align::Center, WHITE);
    } else {
        c.fill(area, RADIUS, theme.selected);
        c.text(TextStyle::BodyStrong, label, area, Align::Center, theme.muted);
    }
}

pub fn plain_button_width(c: &Canvas, label: &str) -> f32 {
    c.width(TextStyle::Body, label) + 32.0
}

pub fn plain_button(c: &Canvas, theme: &Theme, area: Rect, label: &str, hover: bool) {
    if hover {
        c.fill(area, RADIUS, theme.hover);
    }
    c.outline(area, RADIUS, theme.edge);
    c.text(TextStyle::Body, label, area, Align::Center, theme.text);
}

/// Where there is no room for words. It is as wide as it is high.
pub fn icon_button(c: &Canvas, theme: &Theme, area: Rect, glyph: &str, hover: bool) {
    if hover {
        c.fill(area, RADIUS, theme.hover);
    }
    c.outline(area, RADIUS, theme.edge);
    c.icon(TextStyle::Icon16, glyph, area, theme.text);
}

/// For something that waits for the user.
pub fn urgent_button(c: &Canvas, theme: &Theme, area: Rect, label: &str, hover: bool) {
    if hover {
        c.fill(area, RADIUS, theme.hover);
    }
    c.outline(area, RADIUS, theme.wait);
    c.text(TextStyle::Body, label, area, Align::Center, theme.wait);
}

/// One of several small choices in a row.
pub fn chip(c: &Canvas, theme: &Theme, area: Rect, label: &str, hover: bool, active: bool, enabled: bool) {
    if active || hover {
        c.fill(area, RADIUS, if active { theme.selected } else { theme.hover });
    }
    c.outline(area, RADIUS, if active { theme.accent } else { theme.edge });
    c.text(TextStyle::Detail, label, area, Align::Center, if enabled { theme.text } else { theme.muted });
}

pub fn chip_width(c: &Canvas, label: &str) -> f32 {
    c.width(TextStyle::Detail, label) + 24.0
}

pub fn checkbox(c: &Canvas, theme: &Theme, area: Rect, checked: bool, enabled: bool) {
    let mark = area.center(16.0, 16.0);
    if checked {
        c.fill(mark, 3.0, theme.accent);
        c.icon(TextStyle::Icon12, "\u{e73e}", mark, WHITE);
    } else {
        c.outline(mark, 3.0, if enabled { theme.muted } else { theme.edge });
    }
}

/// An empty star stays in the background until the mouse or the selection is on its row.
pub fn star(c: &Canvas, theme: &Theme, area: Rect, on: bool, hover: bool, row_active: bool) {
    let (glyph, color) = match (on, hover, row_active) {
        (true, ..) => ("\u{e735}", theme.accent),
        (_, true, _) => ("\u{e734}", theme.text),
        (_, _, true) => ("\u{e734}", theme.muted),
        _ => ("\u{e734}", theme.edge),
    };
    c.icon(TextStyle::Icon12, glyph, area, color);
}

pub fn row_background(c: &Canvas, theme: &Theme, area: Rect, current: bool, hover: bool) {
    if current {
        c.fill(area, 6.0, theme.selected);
    } else if hover {
        c.fill(area, 6.0, theme.hover);
    }
}

/// The thumb sits in the margin to the right of `area`.
pub fn scroll_bar<T: Copy + PartialEq>(
    c: &Canvas,
    theme: &Theme,
    area: Rect,
    scroll: &Scroll,
    content: f32,
    hits: &mut Hits<T>,
    id: T,
) {
    if let Some((offset, height)) = scroll.thumb(content, area.h) {
        let track = Rect::new(area.right(), area.y + offset, 12.0, height);
        let active = hits.add(track, id) || scroll.is_held();
        let bar = Rect::new(track.x + 4.0, track.y, 4.0, track.h);
        c.fill(bar, 2.0, if active { theme.muted } else { theme.edge });
    }
}

const KNOB: f32 = 16.0;

/// The line that the middle of the knob is on. To the right of it is room for the number.
pub fn slider_track(area: Rect) -> Rect {
    Rect::new(area.x + KNOB / 2.0, area.y, area.w - KNOB - 32.0, area.h)
}

/// `share` is how far to the right the knob is, from 0 to 1.
pub fn slider(c: &Canvas, theme: &Theme, area: Rect, share: f32, label: &str) {
    let track = slider_track(area);
    let line = Rect::new(track.x, track.y + (track.h - 4.0) / 2.0, track.w, 4.0);
    let done = track.w * share;
    c.fill(line, 2.0, theme.edge);
    c.fill(Rect { w: done, ..line }, 2.0, theme.accent);
    let knob = Rect::new(track.x + done - KNOB / 2.0, track.y + (track.h - KNOB) / 2.0, KNOB, KNOB);
    c.fill(knob, KNOB / 2.0, theme.accent);
    c.text(TextStyle::Body, label, area, Align::Right, theme.text);
}

pub fn toggle(c: &Canvas, theme: &Theme, area: Rect, on: bool) {
    let track = Rect::new(area.right() - 40.0, area.y + (area.h - 20.0) / 2.0, 40.0, 20.0);
    let knob = |x| Rect::new(x, track.y + 4.0, 12.0, 12.0);
    if on {
        c.fill(track, 10.0, theme.accent);
        c.fill(knob(track.right() - 16.0), 6.0, WHITE);
    } else {
        c.outline(track, 10.0, theme.muted);
        c.fill(knob(track.x + 4.0), 6.0, theme.muted);
    }
}

/// A toggle with its name in front of it.
pub fn switch(c: &Canvas, theme: &Theme, area: Rect, label: &str, on: bool, hover: bool) {
    let color = if hover { theme.text } else { theme.muted };
    c.text(TextStyle::Body, label, area, Align::Left, color);
    toggle(c, theme, area, on);
}

pub fn switch_width(c: &Canvas, label: &str) -> f32 {
    c.width(TextStyle::Body, label) + 10.0 + 40.0
}

/// A control of the usual height, `right` being its right edge.
pub fn control(bar: Rect, right: f32, width: f32) -> Rect {
    Rect::new(right - width, bar.y + (bar.h - CONTROL) / 2.0, width, CONTROL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_counts_even_if_the_mouse_was_never_seen_moving() {
        // touch screens and remote control send no movement first
        let mut hits = Hits::default();
        hits.add(Rect::new(0.0, 0.0, 100.0, 40.0), 1);
        assert_eq!(hits.press(10.0, 10.0), Some(1));
        assert_eq!(hits.under_mouse(), Some(1));
        assert_eq!(hits.press(10.0, 90.0), None);
        assert_eq!(hits.under_mouse(), None);
    }

    #[test]
    fn later_areas_are_on_top_and_only_changes_are_reported() {
        let mut hits = Hits::default();
        hits.add(Rect::new(0.0, 0.0, 100.0, 40.0), 1);
        hits.add(Rect::new(0.0, 0.0, 40.0, 40.0), 2);
        assert_eq!((hits.at(10.0, 10.0), hits.at(50.0, 10.0), hits.at(50.0, 50.0)), (Some(2), Some(1), None));
        assert!(hits.moved(Some((10.0, 10.0))));
        assert!(!hits.moved(Some((20.0, 10.0))));
        assert!(hits.moved(Some((50.0, 10.0))));
        assert!(hits.moved(None));
        hits.clear();
        assert_eq!(hits.at(10.0, 10.0), None);
    }
}
