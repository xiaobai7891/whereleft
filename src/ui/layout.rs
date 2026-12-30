//! Where everything goes, in pixels at 100 % scaling. No drawing and no Win32 here.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The part of this box that lies inside `area`.
    pub fn clip(&self, area: Self) -> Self {
        let (x, y) = (self.x.max(area.x), self.y.max(area.y));
        let (right, bottom) = (self.right().min(area.right()), self.bottom().min(area.bottom()));
        Self::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
    }

    /// A box of the given size in the middle of this one.
    pub fn center(&self, w: f32, h: f32) -> Self {
        Self::new(self.x + (self.w - w) / 2.0, self.y + (self.h - h) / 2.0, w, h)
    }
}

pub const DEFAULT_SIZE: (f32, f32) = (1000.0, 640.0);
pub const MIN_SIZE: (f32, f32) = (760.0, 480.0);
pub const CAPTION: f32 = 32.0;
/// Space between the edge of a header or footer and what is in it.
pub const MARGIN: f32 = 24.0;
/// Height of every field, drop-down and button.
pub const CONTROL: f32 = 32.0;

const PAGES: usize = crate::rail::ALL.len();
const RAIL: f32 = 48.0;
const BAR: f32 = 56.0;
const BODY_PADDING: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub caption: Rect,
    /// Minimize, maximize, close.
    pub buttons: [Rect; 3],
    pub rail: Rect,
    /// A place for each page from the top, and the settings at the bottom.
    pub nav: [Rect; PAGES + 1],
    pub header: Rect,
    pub body: Rect,
    /// Between the body and the footer.
    pub notice: Option<Rect>,
    pub footer: Option<Rect>,
    /// There is nothing but the page, and it fills the screen.
    pub is_full: bool,
}

impl Frame {
    /// Space on both sides of what the page shows.
    pub fn margin(&self) -> f32 {
        if self.is_full { BODY_PADDING } else { MARGIN }
    }

    /// With icons of this size on the left. What is next to them makes room.
    pub fn with_rail(self, icon: u32) -> Self {
        let button = icon as f32 + 20.0;
        let rail = Rect { w: button + 12.0, ..self.rail };
        let more = rail.w - self.rail.w;
        let beside = |area: Rect| Rect { x: area.x + more, w: area.w - more, ..area };
        Self {
            rail,
            nav: nav(rail, button),
            header: beside(self.header),
            body: beside(self.body),
            notice: self.notice.map(beside),
            footer: self.footer.map(beside),
            ..self
        }
    }

    /// With a line below the body that says what is going on.
    pub fn with_notice(self) -> Self {
        const NOTICE: f32 = 44.0;
        let body = Rect { h: self.body.h - NOTICE, ..self.body };
        Self { body, notice: Some(Rect { y: body.bottom(), h: NOTICE, ..self.header }), ..self }
    }

    /// With less room for the body and a footer of this height below it, or none if that is 0.
    pub fn with_footer(self, height: f32) -> Self {
        if height <= 0.0 {
            return self;
        }
        let body = Rect { h: self.body.h - height, ..self.body };
        Self { body, footer: Some(Rect { y: body.bottom(), h: height, ..self.header }), ..self }
    }
}

/// With buttons of this height.
fn nav(rail: Rect, button: f32) -> [Rect; PAGES + 1] {
    std::array::from_fn(|i| {
        let top = rail.y + 8.0 + i as f32 * (button + 4.0);
        let y = if i == PAGES { rail.bottom() - 8.0 - button } else { top };
        Rect::new(4.0, y, rail.w - 8.0, button)
    })
}

/// `width` and `height` are the whole window including our own title bar.
pub fn frame(width: f32, height: f32, has_footer: bool) -> Frame {
    const BUTTON: f32 = 46.0;
    let button = |i: f32| Rect::new(width - BUTTON * (3.0 - i), 0.0, BUTTON, CAPTION);
    let rail = Rect::new(0.0, CAPTION, RAIL, height - CAPTION);
    let bar = |y| Rect::new(RAIL, y, width - RAIL, BAR);
    let footer = has_footer.then(|| bar(height - BAR));
    let body_top = CAPTION + BAR;
    let body_bottom = footer.map_or(height, |f| f.y);
    Frame {
        caption: Rect::new(0.0, 0.0, width, CAPTION),
        buttons: [button(0.0), button(1.0), button(2.0)],
        rail,
        nav: nav(rail, 36.0),
        header: bar(CAPTION),
        body: Rect::new(
            RAIL + BODY_PADDING,
            body_top,
            width - RAIL - 2.0 * BODY_PADDING,
            body_bottom - body_top,
        ),
        notice: None,
        footer,
        is_full: false,
    }
}

/// A page that fills the screen, with a low header.
pub fn full_frame(width: f32, height: f32) -> Frame {
    const HEADER: f32 = 40.0;
    Frame {
        header: Rect::new(0.0, 0.0, width, HEADER),
        body: Rect::new(BODY_PADDING, HEADER, width - 2.0 * BODY_PADDING, height - HEADER),
        is_full: true,
        ..Frame::default()
    }
}

/// Checkbox, name, path and the last column of a list row, which is this wide.
pub fn columns(body: Rect, last: f32) -> [Rect; 4] {
    const CHECK: f32 = 40.0;
    const NAME: f32 = 212.0;
    let path = body.w - 12.0 - CHECK - NAME - last;
    side_by_side(body, [CHECK, NAME, path, last])
}

/// Checkbox, star, name, note, path and time of a row in the folder list.
pub fn folder_columns(body: Rect) -> [Rect; 6] {
    const CHECK: f32 = 40.0;
    const STAR: f32 = 28.0;
    const NAME: f32 = 184.0;
    const LAST: f32 = 112.0;
    let rest = body.w - 12.0 - CHECK - STAR - NAME - LAST;
    let note = (rest * 0.34).max(110.0);
    side_by_side(body, [CHECK, STAR, NAME, note, rest - note, LAST])
}

fn side_by_side<const N: usize>(body: Rect, widths: [f32; N]) -> [Rect; N] {
    let mut x = body.x;
    widths.map(|w| {
        x += w;
        Rect::new(x - w, body.y, w, body.h)
    })
}

/// Left, top, width and height of the window in physical pixels.
///
/// A saved position is used unless its title bar could not be reached any more. `work_areas` lists the
/// monitors without their taskbars, the primary one first.
pub fn initial_window(saved: Option<[i32; 4]>, work_areas: &[[i32; 4]], default: (i32, i32)) -> [i32; 4] {
    let reachable = |&[left, top, width, _]: &[i32; 4]| {
        work_areas.iter().any(|&[x, y, w, h]| {
            let visible = (left + width).min(x + w) - left.max(x);
            visible >= 100 && top >= y && top <= y + h - 32
        })
    };
    if let Some(rect) = saved.filter(reachable) {
        return rect;
    }
    let [x, y, w, h] = work_areas.first().copied().unwrap_or([0, 0, default.0, default.1]);
    let (width, height) = (default.0.min(w), default.1.min(h));
    [x + (w - width) / 2, y + (h - height) / 2, width, height]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rail::{LARGEST, SMALLEST};

    #[test]
    fn frame_matches_mockup() {
        let f = frame(1000.0, 640.0, true);
        assert_eq!(f.caption, Rect::new(0.0, 0.0, 1000.0, 32.0));
        assert_eq!(f.buttons.map(|b| b.x), [862.0, 908.0, 954.0]);
        assert_eq!(f.buttons[2].right(), 1000.0);
        assert_eq!(f.rail, Rect::new(0.0, 32.0, 48.0, 608.0));
        assert_eq!(f.nav[0], Rect::new(4.0, 40.0, 40.0, 36.0));
        assert_eq!(f.nav[1], Rect::new(4.0, 80.0, 40.0, 36.0));
        assert_eq!(f.nav[2], Rect::new(4.0, 120.0, 40.0, 36.0));
        assert_eq!(f.nav[4], Rect::new(4.0, 200.0, 40.0, 36.0));
        assert_eq!(f.nav[5], Rect::new(4.0, 596.0, 40.0, 36.0));
        assert_eq!(f.header, Rect::new(48.0, 32.0, 952.0, 56.0));
        assert_eq!(f.body, Rect::new(60.0, 88.0, 928.0, 496.0));
        assert_eq!(f.footer, Some(Rect::new(48.0, 584.0, 952.0, 56.0)));
    }

    #[test]
    fn larger_icons_take_their_room_from_what_is_next_to_them() {
        for has_footer in [false, true] {
            let before = frame(1000.0, 640.0, has_footer);
            assert_eq!(before.with_rail(SMALLEST), before);
            for (size, rail, button) in [(24, 56.0, 44.0), (31, 63.0, 51.0), (LARGEST, 80.0, 68.0)] {
                let f = before.with_rail(size);
                assert_eq!((f.caption, f.buttons), (before.caption, before.buttons));
                assert_eq!(f.rail, Rect::new(0.0, 32.0, rail, 608.0));
                assert_eq!(f.nav[0], Rect::new(4.0, 40.0, rail - 8.0, button));
                assert_eq!(f.nav[5].bottom(), before.nav[5].bottom());
                assert_eq!(f.header, Rect::new(rail, 32.0, 1000.0 - rail, 56.0));
                assert_eq!((f.body.x, f.body.right()), (rail + 12.0, before.body.right()));
                assert_eq!((f.body.y, f.body.bottom()), (before.body.y, before.body.bottom()));
                assert_eq!(f.footer.map(|area| (area.x, area.right())), has_footer.then_some((rail, 1000.0)));
            }
        }
    }

    #[test]
    fn the_smallest_window_has_room_for_the_largest_icons() {
        let f = frame(MIN_SIZE.0, MIN_SIZE.1, true).with_rail(LARGEST);
        for pair in f.nav.windows(2) {
            assert!(pair[0].bottom() < pair[1].y, "{pair:?}");
        }
        assert!(columns(f.body, 128.0)[2].w > 200.0);
        assert!(folder_columns(f.body)[4].w > 160.0);
    }

    #[test]
    fn a_notice_takes_its_room_from_the_body() {
        for has_footer in [false, true] {
            let before = frame(1000.0, 640.0, has_footer);
            let f = before.with_notice();
            let notice = f.notice.unwrap();
            assert_eq!((f.body.y, f.body.bottom()), (before.body.y, notice.y));
            assert_eq!((notice.bottom(), f.footer), (before.body.bottom(), before.footer));
        }
    }

    #[test]
    fn body_reaches_the_bottom_without_a_footer() {
        let f = frame(1000.0, 640.0, false);
        assert_eq!((f.footer, f.body.bottom()), (None, 640.0));
    }

    #[test]
    fn a_page_that_fills_the_screen_has_nothing_around_it() {
        let f = full_frame(1920.0, 1080.0);
        assert_eq!((f.header.w, f.header.y, f.header.bottom()), (1920.0, 0.0, f.body.y));
        assert_eq!((f.body.x, f.body.right(), f.body.bottom()), (f.margin(), 1920.0 - f.margin(), 1080.0));
        assert!(f.header.h >= CONTROL && f.margin() < MARGIN);
        // nothing else can be clicked
        for area in [f.caption, f.rail].into_iter().chain(f.buttons).chain(f.nav) {
            assert!(!area.contains(area.x, area.y));
        }
    }

    #[test]
    fn columns_fill_width() {
        for width in [DEFAULT_SIZE.0, MIN_SIZE.0] {
            let body = frame(width, 640.0, true).body;
            let c = columns(body, 128.0);
            assert_eq!([c[0].w, c[1].w, c[3].w], [40.0, 212.0, 128.0]);
            assert_eq!(c[0].x, body.x);
            for i in 1..4 {
                assert_eq!(c[i].x, c[i - 1].right());
            }
            assert_eq!(c[3].right(), body.right() - 12.0);
            assert!(c[2].w > 200.0);

            let c = folder_columns(body);
            assert_eq!((c[0].x, c[5].right()), (body.x, body.right() - 12.0));
            assert!(c.windows(2).all(|pair| (pair[0].right() - pair[1].x).abs() < 0.01));
            assert!(c[3].w >= 110.0 && c[4].w > 200.0);
        }
    }

    const FULL_HD: [i32; 4] = [0, 0, 1920, 1040];

    #[test]
    fn first_window_is_centered_and_fits_the_screen() {
        assert_eq!(initial_window(None, &[FULL_HD], (1000, 640)), [460, 200, 1000, 640]);
        assert_eq!(initial_window(None, &[[0, 40, 900, 600]], (1500, 960)), [0, 40, 900, 600]);
    }

    #[test]
    fn saved_position_is_kept_on_any_monitor() {
        let left = [-1280, 0, 1280, 984];
        let saved = [-1200, 40, 900, 700];
        assert_eq!(initial_window(Some(saved), &[FULL_HD, left], (1000, 640)), saved);
        // partly off screen, but the title bar can still be grabbed
        let half = [1500, 600, 1000, 640];
        assert_eq!(initial_window(Some(half), &[FULL_HD], (1000, 640)), half);
    }

    #[test]
    fn unreachable_position_falls_back_to_the_center() {
        let centered = [460, 200, 1000, 640];
        for saved in [
            [-1200, 40, 1000, 640], // monitor unplugged
            [1880, 40, 1000, 640],  // only a sliver visible
            [100, 1030, 1000, 640], // title bar under the taskbar
            [100, -200, 1000, 640], // title bar above the screen
            [0, 0, 0, 0],
        ] {
            assert_eq!(initial_window(Some(saved), &[FULL_HD], (1000, 640)), centered, "{saved:?}");
        }
    }
}
