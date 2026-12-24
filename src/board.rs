//! Shares an area out among terminals: side by side and one above the other, without gaps and overlaps.

use serde::{Deserialize, Serialize};

use crate::overview::grid;
use crate::ui::layout::Rect;

/// Dividers snap to this many equal steps across the whole area, so that they line up with each other.
const STEPS: f32 = 24.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Block<T> {
    One(T),
    /// From left to right.
    Row(Vec<Part<T>>),
    /// From top to bottom.
    Column(Vec<Part<T>>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part<T> {
    /// Of the row's width or the column's height.
    pub share: f32,
    pub block: Block<T>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

/// The border between two neighbors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    /// Without any thickness.
    pub line: Rect,
    pub upright: bool,
}

/// For those who have nothing to hide.
pub fn everyone<T>(_: &T) -> bool {
    true
}

/// Items can be hidden: they keep their place, but the others share it as long as they are not `shown`.
impl<T> Block<T> {
    fn is_row(&self) -> bool {
        matches!(self, Self::Row(_))
    }

    fn parts(&self) -> &[Part<T>] {
        match self {
            Self::One(_) => &[],
            Self::Row(parts) | Self::Column(parts) => parts,
        }
    }

    pub fn areas(&self, area: Rect, shown: &impl Fn(&T) -> bool) -> Vec<(&T, Rect)> {
        if let Self::One(item) = self {
            return if shown(item) { vec![(item, area)] } else { vec![] };
        }
        let slices = slices(self.parts(), self.is_row(), area, shown).into_iter();
        slices.flat_map(|(i, slice)| self.parts()[i].block.areas(slice, shown)).collect()
    }

    pub fn has(&self, wanted: &impl Fn(&T) -> bool) -> bool {
        match self {
            Self::One(item) => wanted(item),
            _ => self.parts().iter().any(|part| part.block.has(wanted)),
        }
    }

    pub fn items(&self) -> Vec<&T> {
        match self {
            Self::One(item) => vec![item],
            _ => self.parts().iter().flat_map(|part| part.block.items()).collect(),
        }
    }

    pub fn items_mut(&mut self) -> Vec<&mut T> {
        match self {
            Self::One(item) => vec![item],
            Self::Row(parts) | Self::Column(parts) => {
                parts.iter_mut().flat_map(|part| part.block.items_mut()).collect()
            }
        }
    }

    pub fn map<U>(self, change: &mut impl FnMut(T) -> U) -> Block<U> {
        let mut all = |parts: Vec<Part<T>>| {
            let part = |part: Part<T>| Part { share: part.share, block: part.block.map(change) };
            parts.into_iter().map(part).collect()
        };
        match self {
            Self::Row(parts) => Block::Row(all(parts)),
            Self::Column(parts) => Block::Column(all(parts)),
            Self::One(item) => Block::One(change(item)),
        }
    }

    pub fn dividers(&self, area: Rect, shown: &impl Fn(&T) -> bool) -> Vec<Divider> {
        let upright = self.is_row();
        let slices = slices(self.parts(), upright, area, shown);
        let line = |slice: &Rect| match upright {
            true => Rect::new(slice.x, slice.y, 0.0, slice.h),
            false => Rect::new(slice.x, slice.y, slice.w, 0.0),
        };
        let own = slices.iter().skip(1).map(|(_, slice)| Divider { line: line(slice), upright });
        let inside = slices.iter().flat_map(|(i, slice)| self.parts()[*i].block.dividers(*slice, shown));
        own.chain(inside).collect()
    }

    /// `n` is the place in the list of `dividers`, `least` the smallest size of a block.
    pub fn move_divider(
        &mut self,
        n: usize,
        area: Rect,
        to: (f32, f32),
        least: (f32, f32),
        shown: &impl Fn(&T) -> bool,
    ) {
        self.move_nth(&mut { n }, area, area, to, least, shown);
    }

    fn move_nth(
        &mut self,
        n: &mut usize,
        area: Rect,
        whole: Rect,
        to: (f32, f32),
        least: (f32, f32),
        shown: &impl Fn(&T) -> bool,
    ) -> bool {
        let row = self.is_row();
        let (Self::Row(parts) | Self::Column(parts)) = self else { return false };
        let slices = slices(parts, row, area, shown);
        if *n + 1 >= slices.len() {
            *n -= slices.len().saturating_sub(1);
            let mut slices = slices.into_iter();
            return slices.any(|(i, slice)| parts[i].block.move_nth(n, slice, whole, to, least, shown));
        }

        let along = |(across, down): (f32, f32)| if row { across } else { down };
        let ends = |area: Rect| (along((area.x, area.y)), along((area.right(), area.bottom())));
        let ((first, before), (second, after)) = (slices[*n], slices[*n + 1]);
        let (start, end) = (ends(before).0, ends(after).1);
        let lowest = start + along(parts[first].block.least(least, shown));
        let highest = end - along(parts[second].block.least(least, shown));
        if lowest <= highest {
            let (from, until) = ends(whole);
            let step = (until - from) / STEPS;
            let at = (from + ((along(to) - from) / step).round() * step).clamp(lowest, highest);
            let both = parts[first].share + parts[second].share;
            parts[first].share = both * (at - start) / (end - start);
            parts[second].share = both - parts[first].share;
        }
        true
    }

    /// The smallest size at which none of its blocks is smaller than `one`.
    fn least(&self, one: (f32, f32), shown: &impl Fn(&T) -> bool) -> (f32, f32) {
        let row = self.is_row();
        if let Self::One(_) = self {
            return one;
        }
        let shares = slices(self.parts(), row, Rect::new(0.0, 0.0, 1.0, 1.0), shown);
        shares.into_iter().fold((0.0, 0.0), |(width, height), (i, share)| {
            let (w, h) = self.parts()[i].block.least(one, shown);
            (f32::max(width, w / share.w), f32::max(height, h / share.h))
        })
    }

    /// Drops the others, whose neighbors grow. `None` when nothing is left.
    pub fn keep(self, wanted: &impl Fn(&T) -> bool) -> Option<Self> {
        let row = self.is_row();
        match self {
            Self::One(item) => wanted(&item).then_some(Self::One(item)),
            Self::Row(parts) | Self::Column(parts) => {
                let keep = |part: Part<T>| Some(Part { share: part.share, block: part.block.keep(wanted)? });
                join(parts.into_iter().filter_map(keep).collect(), row)
            }
        }
    }

    /// The item with the most room, and on which side of it there is room for another one. `None` when nothing
    /// is shown.
    pub fn largest(&self, area: Rect, shown: &impl Fn(&T) -> bool) -> Option<(&T, Side)> {
        let areas = self.areas(area, shown).into_iter();
        let (item, area) = areas.max_by(|(_, a), (_, b)| (a.w * a.h).total_cmp(&(b.w * b.h)))?;
        // half as wide is still wide enough to read
        Some((item, if area.w > area.h * 1.2 { Side::Right } else { Side::Bottom }))
    }

    /// Both get half of the area.
    pub fn beside(self, right: Self) -> Self {
        Self::Row([self, right].map(|block| Part { share: 0.5, block }).into())
    }
}

impl<T: Clone + PartialEq> Block<T> {
    /// The two share the place that the neighbor had.
    pub fn put_beside(self, neighbor: &T, new: T, side: Side) -> Self {
        let row = self.is_row();
        match self {
            Self::One(item) if item == *neighbor => {
                let (first, second) = match side {
                    Side::Left | Side::Top => (new, item),
                    Side::Right | Side::Bottom => (item, new),
                };
                let parts = [first, second].map(|item| Part { share: 0.5, block: Self::One(item) }).into();
                if matches!(side, Side::Left | Side::Right) { Self::Row(parts) } else { Self::Column(parts) }
            }
            Self::One(_) => self,
            Self::Row(parts) | Self::Column(parts) => {
                let put = |part: Part<T>| Part {
                    share: part.share,
                    block: part.block.put_beside(neighbor, new.clone(), side),
                };
                join(parts.into_iter().map(put).collect(), row).unwrap()
            }
        }
    }

    pub fn swap(&mut self, a: &T, b: &T) {
        for item in self.items_mut() {
            if item == a {
                *item = b.clone();
            } else if item == b {
                *item = a.clone();
            }
        }
    }
}

/// What each part gets, by its index. Those with nothing to show are left out.
fn slices<T>(parts: &[Part<T>], row: bool, area: Rect, shown: &impl Fn(&T) -> bool) -> Vec<(usize, Rect)> {
    let visible: Vec<_> = parts.iter().enumerate().filter(|(_, part)| part.block.has(shown)).collect();
    let sum: f32 = visible.iter().map(|(_, part)| part.share).sum();
    let mut start = 0.0;
    let slice = |(i, part): (usize, &Part<T>)| {
        let (from, share) = (start, part.share / sum);
        start += share;
        let slice = match row {
            true => Rect::new(area.x + area.w * from, area.y, area.w * share, area.h),
            false => Rect::new(area.x, area.y + area.h * from, area.w, area.h * share),
        };
        (i, slice)
    };
    visible.into_iter().map(slice).collect()
}

/// Keeps it simple: no row directly inside a row, none of a single block, and shares that add up to 1.
fn join<T>(parts: Vec<Part<T>>, row: bool) -> Option<Block<T>> {
    let mut flat: Vec<Part<T>> = Vec::new();
    for Part { share, block } in parts {
        // whatever the settings file says
        let share = share.clamp(0.01, 1.0);
        match block {
            Block::Row(inside) if row => {
                flat.extend(inside.into_iter().map(|part| Part { share: share * part.share, ..part }));
            }
            Block::Column(inside) if !row => {
                flat.extend(inside.into_iter().map(|part| Part { share: share * part.share, ..part }));
            }
            block => flat.push(Part { share, block }),
        }
    }
    if flat.len() <= 1 {
        return flat.pop().map(|part| part.block);
    }
    let sum: f32 = flat.iter().map(|part| part.share).sum();
    for part in &mut flat {
        part.share /= sum;
    }
    Some(if row { Block::Row(flat) } else { Block::Column(flat) })
}

/// Something to start from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Template {
    Even,
    LargeLeft,
    LargeTop,
    LargeMiddle,
    SideBySide,
}

impl Template {
    pub const ALL: [Self; 5] =
        [Self::Even, Self::LargeLeft, Self::LargeTop, Self::LargeMiddle, Self::SideBySide];

    /// The first one gets the large block. `None` without any.
    pub fn lay_out<T>(self, mut items: Vec<T>, area: Rect) -> Option<Block<T>> {
        const LARGE: f32 = 0.625;
        if items.len() < 2 {
            return items.pop().map(Block::One);
        }
        let row = matches!(self, Self::LargeLeft | Self::LargeMiddle | Self::SideBySide);
        let part = |share, block: Option<Block<T>>| block.map(|block| Part { share, block });
        let parts = match self {
            Self::Even => return even(items, area),
            Self::SideBySide => items.into_iter().map(|item| part(1.0, Some(Block::One(item)))).collect(),
            Self::LargeMiddle if items.len() > 2 => {
                let mut left = items.split_off(1);
                let right = left.split_off(left.len().div_ceil(2));
                let side = Rect::new(0.0, 0.0, area.w / 4.0, area.h);
                vec![
                    part(0.25, even(left, side)),
                    part(0.5, items.pop().map(Block::One)),
                    part(0.25, even(right, side)),
                ]
            }
            Self::LargeLeft | Self::LargeTop | Self::LargeMiddle => {
                let rest = items.split_off(1);
                let small = 1.0 - LARGE;
                let (width, height) = if row { (area.w * small, area.h) } else { (area.w, area.h * small) };
                let rest = even(rest, Rect::new(0.0, 0.0, width, height));
                vec![part(LARGE, items.pop().map(Block::One)), part(small, rest)]
            }
        };
        join(parts.into_iter().flatten().collect(), row)
    }
}

/// Rows of the same height; the last one may have fewer, wider blocks.
fn even<T>(items: Vec<T>, area: Rect) -> Option<Block<T>> {
    let cells = grid(items.len(), [0, 0, area.w as i32, area.h as i32], 0);
    let columns = cells.iter().filter(|cell| cell[1] == 0).count();
    let mut items = items.into_iter().map(|item| Part { share: 1.0, block: Block::One(item) }).peekable();
    let mut rows = Vec::new();
    while items.peek().is_some() {
        rows.extend(
            join(items.by_ref().take(columns).collect(), true).map(|block| Part { share: 1.0, block }),
        );
    }
    join(rows, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(100.0, 50.0, 1200.0, 600.0);
    const LEAST: (f32, f32) = (120.0, 100.0);

    fn places(board: &Block<char>) -> Vec<(char, [i32; 4])> {
        let whole = |r: Rect| [r.x, r.y, r.w, r.h].map(|v| v.round() as i32);
        board.areas(AREA, &everyone).into_iter().map(|(item, area)| (*item, whole(area))).collect()
    }

    fn part(share: f32, block: Block<char>) -> Part<char> {
        Part { share, block }
    }

    /// a | b over c
    fn sample() -> Block<char> {
        let right = Block::Column(vec![part(0.5, Block::One('b')), part(0.5, Block::One('c'))]);
        Block::Row(vec![part(0.75, Block::One('a')), part(0.25, right)])
    }

    #[track_caller]
    fn assert_fills_the_area(board: &Block<char>) {
        let areas = board.areas(AREA, &everyone);
        let covered: f32 = areas.iter().map(|(_, area)| area.w * area.h).sum();
        assert!((covered - AREA.w * AREA.h).abs() < 10.0, "{board:?}");
        for (i, (_, a)) in areas.iter().enumerate() {
            for (_, b) in &areas[i + 1..] {
                let common = a.clip(*b);
                assert!(common.w < 0.1 || common.h < 0.1, "{board:?}");
            }
        }
    }

    #[test]
    fn blocks_share_the_area() {
        assert_eq!(
            places(&sample()),
            [('a', [100, 50, 900, 600]), ('b', [1000, 50, 300, 300]), ('c', [1000, 350, 300, 300])]
        );
        assert_fills_the_area(&sample());
    }

    #[test]
    fn there_is_a_divider_between_neighbors() {
        let lines: Vec<_> = sample().dividers(AREA, &everyone).iter().map(|d| (d.upright, d.line)).collect();
        assert_eq!(
            lines,
            [(true, Rect::new(1000.0, 50.0, 0.0, 600.0)), (false, Rect::new(1000.0, 350.0, 300.0, 0.0))]
        );
        assert!(Block::One('a').dividers(AREA, &everyone).is_empty());
    }

    #[test]
    fn a_divider_snaps_to_the_grid_of_the_whole_area() {
        let mut board = sample();
        // the grid has a line every 50 pixels across and every 25 down
        board.move_divider(0, AREA, (707.0, 0.0), LEAST, &everyone);
        board.move_divider(1, AREA, (0.0, 262.0), LEAST, &everyone);
        assert_eq!(
            places(&board),
            [('a', [100, 50, 600, 600]), ('b', [700, 50, 600, 200]), ('c', [700, 250, 600, 400])]
        );
        assert_fills_the_area(&board);
    }

    #[test]
    fn a_divider_leaves_enough_room_on_both_sides() {
        let mut board = sample();
        board.move_divider(1, AREA, (0.0, 9_999.0), LEAST, &everyone);
        assert_eq!(places(&board)[2].1, [1000, 550, 300, 100]);
        board.move_divider(0, AREA, (-9_999.0, 0.0), LEAST, &everyone);
        assert_eq!(places(&board)[0].1, [100, 50, 120, 600]);
        // also for those deeper inside: the narrower half of the left side stays wide enough
        let left = Block::Row(vec![part(0.25, Block::One('x')), part(0.75, Block::One('y'))]);
        let left = Block::Column(vec![part(0.5, left), part(0.5, Block::One('z'))]);
        let mut board = Block::Row(vec![part(0.6, left), part(0.4, Block::One('a'))]);
        board.move_divider(0, AREA, (0.0, 0.0), LEAST, &everyone);
        assert_eq!(places(&board)[0], ('x', [100, 50, 120, 300]));
        // there is no room to move at all
        let mut board = sample();
        board.move_divider(0, AREA, (700.0, 0.0), (900.0, 100.0), &everyone);
        assert_eq!(board, sample());
    }

    #[test]
    fn the_others_take_the_place_of_one_that_is_gone() {
        let without = |gone: char| sample().keep(&|item| *item != gone).unwrap();
        assert_eq!(places(&without('c')), [('a', [100, 50, 900, 600]), ('b', [1000, 50, 300, 600])]);
        assert_eq!(places(&without('a')), [('b', [100, 50, 1200, 300]), ('c', [100, 350, 1200, 300])]);
        assert_eq!(sample().keep(&|item| *item == 'b'), Some(Block::One('b')));
        assert_eq!(sample().keep(&|_| false), None);
    }

    #[test]
    fn hidden_ones_take_no_room_but_keep_their_place() {
        let shown = |item: &char| *item != 'b' && *item != 'x';
        let places = |board: &Block<char>| {
            let whole = |r: Rect| [r.x, r.y, r.w, r.h].map(|v| v.round() as i32);
            board.areas(AREA, &shown).into_iter().map(|(i, a)| (*i, whole(a))).collect::<Vec<_>>()
        };
        // a | b over c | x, all of it as wide as before
        let mut board = Block::Row(vec![
            part(0.25, Block::One('a')),
            part(0.5, Block::Column(vec![part(0.25, Block::One('b')), part(0.75, Block::One('c'))])),
            part(0.25, Block::One('x')),
        ]);
        let before = places(&board);
        assert_eq!(before, [('a', [100, 50, 400, 600]), ('c', [500, 50, 800, 600])]);
        assert_eq!(board.dividers(AREA, &shown).len(), 1);
        assert_eq!(board.largest(AREA, &shown), Some((&'c', Side::Right)));
        assert_eq!(board.largest(AREA, &|_| false), None);
        board.move_divider(0, AREA, (700.0, 0.0), LEAST, &shown);
        assert_eq!(places(&board), [('a', [100, 50, 600, 600]), ('c', [700, 50, 600, 600])]);
        // once they are back, they have what they had
        let area_of = |item| board.areas(AREA, &everyone).into_iter().find(|(i, _)| **i == item).unwrap().1;
        assert!((area_of('x').w - 300.0).abs() < 0.1 && (area_of('b').h - 150.0).abs() < 0.1);
        assert_fills_the_area(&board);
    }

    #[test]
    fn a_new_one_takes_half_of_its_neighbor() {
        let board = sample().put_beside(&'a', 'n', Side::Bottom);
        assert_eq!(places(&board)[..2], [('a', [100, 50, 900, 300]), ('n', [100, 350, 900, 300])]);
        let board = sample().put_beside(&'a', 'n', Side::Left);
        assert_eq!(places(&board)[..2], [('n', [100, 50, 450, 600]), ('a', [550, 50, 450, 600])]);
        // now in one row with the others, so that the dividers can move past each other's old places
        assert!(matches!(&board, Block::Row(parts) if parts.len() == 3));
        assert_fills_the_area(&board);
    }

    #[test]
    fn the_largest_block_is_split_along_its_longer_side() {
        assert_eq!(sample().largest(AREA, &everyone), Some((&'a', Side::Right)));
        let tall = Rect::new(0.0, 0.0, 300.0, 900.0);
        assert_eq!(Block::One('a').largest(tall, &everyone), Some((&'a', Side::Bottom)));
    }

    #[test]
    fn two_blocks_trade_places() {
        let mut board = sample();
        board.swap(&'a', &'c');
        assert_eq!(places(&board).iter().map(|(item, _)| *item).collect::<String>(), "cba");
    }

    #[test]
    fn templates_have_a_place_for_everyone() {
        for template in Template::ALL {
            assert_eq!(template.lay_out(Vec::<char>::new(), AREA), None);
            for count in 1..=12 {
                let items: Vec<char> = ('a'..).take(count).collect();
                let board = template.lay_out(items.clone(), AREA).unwrap();
                let mut found: Vec<char> = board.items().into_iter().copied().collect();
                found.sort_unstable();
                assert_eq!(found, items, "{template:?}");
                assert_fills_the_area(&board);
            }
        }
        let shape = |template: Template, count| {
            let board = template.lay_out(('a'..).take(count).collect(), AREA).unwrap();
            let size = |item| board.areas(AREA, &everyone).into_iter().find(|(i, _)| **i == item).unwrap().1;
            (size('a'), size('b'))
        };
        let (a, b) = shape(Template::LargeLeft, 4);
        assert!(a.x == AREA.x && a.h == AREA.h && a.w > AREA.w / 2.0 && b.x > a.x);
        let (a, b) = shape(Template::LargeTop, 4);
        assert!(a.y == AREA.y && a.w == AREA.w && a.h > AREA.h / 2.0 && b.y > a.y);
        let (a, b) = shape(Template::LargeMiddle, 4);
        assert!(a.h == AREA.h && b.right() <= a.x + 0.1 && a.right() < AREA.right() - 100.0);
        let (a, b) = shape(Template::SideBySide, 4);
        assert!(a.h == AREA.h && (a.w - b.w).abs() < 0.1);
        let (a, b) = shape(Template::Even, 4);
        assert_eq!((a.w, a.h, b.w, b.h), (600.0, 300.0, 600.0, 300.0));
    }

    #[test]
    fn a_board_survives_saving_and_nonsense_in_the_file() {
        let saved = serde_json::to_string(&sample()).unwrap();
        let read: Block<char> = serde_json::from_str(&saved).unwrap();
        assert_eq!(read, sample());
        for nonsense in [
            r#"{"Row":[]}"#,
            r#"{"Row":[{"share":0,"block":{"One":"a"}},{"share":-3,"block":{"One":"b"}}]}"#,
            r#"{"Row":[{"share":1e30,"block":{"One":"a"}},{"share":1,"block":{"Column":[]}}]}"#,
        ] {
            let read: Block<char> = serde_json::from_str(nonsense).unwrap();
            if let Some(board) = read.keep(&|_| true) {
                assert_fills_the_area(&board);
                assert!(board.areas(AREA, &everyone).iter().all(|(_, area)| area.w > 1.0));
            }
        }
    }
}
