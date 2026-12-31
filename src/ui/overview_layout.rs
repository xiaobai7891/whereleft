//! Where everything on the overview goes.

use super::layout::{Frame, Rect};
use super::popup::SKETCH;
use crate::board::{Block, Divider, Part, Side, Template, everyone};
use crate::config::{Config, Layout};
use crate::text::{self, Lang, Text, t};

pub const GAP: f32 = 16.0;
pub const LABEL: f32 = 28.0;
/// Above and below what fills the page.
pub const TOP: f32 = 4.0;
pub const BOTTOM: f32 = 16.0;
/// Height of a picture relative to its width, unless the page is too low for that.
const SHAPE: f32 = 0.53;
/// No picture is made lower than this to fit into the page, which scrolls instead.
const LOWEST: f32 = 150.0;
pub const MOST_COLUMNS: usize = 4;

/// Which part of another terminal's place the dragged one gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    /// They trade places.
    All,
    Half(Side),
}

impl Zone {
    pub fn at(area: Rect, x: f32, y: f32) -> Self {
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
    pub fn split(self, area: Rect) -> (Rect, Rect) {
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

pub fn is_one_large(config: &Config) -> bool {
    matches!(config.overview_layout, Layout::LargeLeft | Layout::LargeTop)
}

/// The layouts the menu offers, and the number of columns where that matters.
pub fn choices() -> [(Layout, usize); MOST_COLUMNS + 3] {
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
pub fn chosen_in(config: &Config) -> usize {
    match config.overview_layout {
        Layout::Columns => config.overview_columns.clamp(1, MOST_COLUMNS) - 1,
        layout => choices().iter().position(|(other, _)| *other == layout).unwrap_or_default(),
    }
}

pub fn label_of(lang: Lang, (layout, columns): (Layout, usize)) -> String {
    match layout {
        Layout::Columns => text::columns(lang, columns),
        Layout::LargeLeft => t(lang, Text::LargeAndRight).into(),
        Layout::LargeTop => t(lang, Text::LargeAndBelow).into(),
        Layout::Free => t(lang, Text::FreeGrid).into(),
    }
}

pub fn name_of_template(template: Template) -> Text {
    match template {
        Template::Even => Text::Even,
        Template::LargeLeft => Text::LargeLeft,
        Template::LargeTop => Text::LargeTop,
        Template::LargeMiddle => Text::LargeMiddle,
        Template::SideBySide => Text::SideBySide,
    }
}

pub fn sketch_of((layout, columns): (Layout, usize)) -> Vec<Rect> {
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
pub fn page_area(f: &Frame) -> Rect {
    let margin = f.margin();
    let (width, height) = (f.header.w - 2.0 * margin, f.body.h - TOP - BOTTOM.min(margin));
    Rect::new(f.header.x + margin - GAP / 2.0, f.body.y + TOP - GAP / 2.0, width + GAP, height + GAP)
}

pub fn within_gaps(area: Rect) -> Rect {
    let half = GAP / 2.0;
    Rect::new(area.x + half, area.y + half, (area.w - GAP).max(1.0), (area.h - GAP).max(LABEL + 1.0))
}

pub fn picture_in(cell: Rect) -> Rect {
    Rect::new(cell.x, cell.y + LABEL, cell.w, cell.h - LABEL)
}

/// Where the mouse can take hold of it.
pub fn grip(Divider { line, upright }: &Divider) -> Rect {
    match upright {
        true => Rect::new(line.x - GAP / 2.0, line.y, GAP, line.h),
        false => Rect::new(line.x, line.y - GAP / 2.0, line.w, GAP),
    }
}

/// The large terminal and the place for the small ones.
pub fn halves(config: &Config) -> Block<()> {
    let share = config.overview_share.clamp(0.3, 0.9);
    let parts = [share, 1.0 - share].map(|share| Part { share, block: Block::One(()) }).into();
    if config.overview_layout == Layout::LargeTop { Block::Column(parts) } else { Block::Row(parts) }
}

/// What the large terminal gets and what is left for the small ones, `count` in number. They have the shape of
/// the large one, so there may be room they cannot use. That goes to the large one as well.
pub fn split(count: usize, f: &Frame, config: &Config) -> [Rect; 2] {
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
pub fn shape_of(cell: Rect) -> f32 {
    (cell.h - LABEL) / cell.w
}

/// Pictures of the same shape, height by width, in as many columns as it takes to make them as large as possible.
pub fn pack(count: usize, area: Rect, shape: f32) -> Vec<Rect> {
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

pub struct Grid {
    left: f32,
    top: f32,
    /// One picture with its label.
    width: f32,
    height: f32,
    columns: usize,
}

impl Grid {
    pub fn new(f: &Frame, config: &Config) -> Self {
        let columns = config.overview_columns.clamp(1, MOST_COLUMNS);
        let width = (f.header.w - 2.0 * f.margin() + GAP) / columns as f32 - GAP;
        let (left, top) = (f.header.x + f.margin(), f.body.y + TOP);
        // two rows are in sight at once, or the only one in a single column
        let row = page_area(f).h / columns.min(2) as f32;
        let picture = (width * SHAPE).min((row - GAP - LABEL).max(LOWEST)).floor();
        Self { left, top, width, height: LABEL + picture, columns }
    }

    pub fn cell(&self, i: usize, scrolled: f32) -> Rect {
        let (row, column) = ((i / self.columns) as f32, (i % self.columns) as f32);
        let x = self.left + column * (self.width + GAP);
        Rect::new(x, self.top + row * (self.height + GAP) - scrolled, self.width, self.height)
    }

    fn content_height(&self, count: usize) -> f32 {
        2.0 * TOP + count.div_ceil(self.columns) as f32 * (self.height + GAP) - GAP
    }
}

/// Only columns can be longer than the page.
pub fn content_height(count: usize, f: &Frame, config: &Config) -> f32 {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
