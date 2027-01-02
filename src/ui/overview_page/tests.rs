use super::*;
use crate::browsers::{Origin, Place};
use crate::terminal::FoundTerminals;
use crate::text::Lang;
use crate::ui::layout::{DEFAULT_SIZE, MARGIN, MIN_SIZE, frame, full_frame};
use crate::ui::overview_layout::{BOTTOM, MOST_COLUMNS};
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
        has_tabs: true,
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
fn the_full_screen_belongs_to_the_terminals() {
    let (f, full) = (frame(1920.0, 1080.0, false), full_frame(1920.0, 1080.0));
    let web = Web {
        id: 9,
        proc: ProcId { pid: 9, created: 9 },
        title: String::new(),
        place: Place::Desktop,
        origin: Origin { agent: Agent::Claude, session: String::new(), proc: None },
    };
    for layout in [Layout::Columns, Layout::LargeLeft, Layout::LargeTop, Layout::Free] {
        let mut config = Config { overview_layout: layout, overview_columns: 3, ..Config::default() };
        let mut page = page_with(4, &f, &config);
        let before = page.pictures(&f, &config)[0].area;
        let pictures = page.pictures(&full, &config);
        assert!(pictures[0].area.w > before.w && pictures[0].area.h > before.h, "{layout:?}");
        for Picture { area, .. } in &pictures {
            assert!(area.x >= full.margin() && area.right() <= 1920.0 - full.margin() + 0.1);
            assert!(area.y > full.header.bottom() && area.bottom() <= 1080.0, "{layout:?}");
        }
        page.webs.load(vec![web.clone()], &[]);
        assert!(page.frame(f, &config).footer.is_some() && page.frame(full, &config) == full);
        page.hits.add(full.header, Hit::Full);
        let effect = with_context(&mut config, |cx| {
            page.mouse(Mouse::Down(5.0, 5.0), &full, cx);
            page.mouse(Mouse::Up, &full, cx)
        });
        assert!(matches!(effect, Effect::Run(Command::ToggleFull)));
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
    let seen =
        |page: &OverviewPage| page.pictures(&f, &config).iter().map(|p| p.seen.w > 0.0).collect::<Vec<_>>();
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
    let mut menu =
        |config: &mut Config| match with_context(config, |cx| page.mouse(Mouse::Down(910.0, 50.0), &f, cx)) {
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
        hotkey_taken: false,
        theme,
        index: &Default::default(),
        projects: &[],
        searches: &mut Default::default(),
        icons: &Default::default(),
        held: Default::default(),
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
fn two_rows_are_in_sight_without_scrolling() {
    for (width, height) in
        [DEFAULT_SIZE, (1343.0, 766.0), (1920.0, 1040.0), (1080.0, 1920.0), (5120.0, 1440.0)]
    {
        for f in [frame(width, height, false).with_rail(24), full_frame(width, height)] {
            for columns in 1..=MOST_COLUMNS {
                let config = Config { overview_columns: columns, ..Config::default() };
                // a single column has the largest pictures, of which one is enough
                let count = if columns == 1 { 1 } else { 2 * columns };
                let page = page_with(count, &f, &config);
                assert!(!page.is_long(&f, &config), "{width} {height} {columns}");
                let pictures = page.pictures(&f, &config);
                let border = f.body.bottom() - BOTTOM.min(f.margin());
                assert!(pictures.iter().all(|picture| picture.area.bottom() <= border));
                // one more does not change the size of those that are there
                let more = page_with(count + 1, &f, &config).pictures(&f, &config);
                assert_eq!(more[..count], pictures);
            }
        }
    }
    // where that would leave no more than a few lines of each, the page scrolls
    let f = frame(MIN_SIZE.0, MIN_SIZE.1, false).with_footer(170.0);
    let config = Config::default();
    let page = page_with(4, &f, &config);
    assert!(page.is_long(&f, &config) && page.pictures(&f, &config)[0].area.h >= 150.0);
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
    assert_eq!(page.trouble(&[]), []);
    page.tiles = vec![Tile { kinds: vec![Agent::Codex], ..tile(1, r"E:\a") }];
    assert_eq!(page.trouble(&[]), []);
    // there is a Claude Code without a record, maybe because it has only just been started
    page.tiles[0].kinds = vec![Agent::Claude];
    assert_eq!(page.trouble(&[]), [Text::NoSessionState]);
    assert_eq!(page.trouble(&[session(State::Busy)]), []);
    let sessions = [session(State::Idle), session(State::Unknown)];
    assert_eq!(page.trouble(&sessions), [Text::UnknownState, Text::RemindersMayFail]);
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
    let mut config = Config { overview_columns: 1, ..Config::default() };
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

/// Which one is selected after the key was pressed in `from`.
fn arrow(page: &mut OverviewPage, from: isize, key: ListKey, f: &Frame, config: &mut Config) -> isize {
    page.select(from);
    with_context(config, |cx| page.key(key, f, cx));
    page.current.unwrap()
}

#[test]
fn arrows_go_to_the_picture_next_to_this_one() {
    use ListKey::{Down, Left, Right, Up};
    let f = frame(1000.0, 640.0, false);
    // 1 2
    // 3
    let mut config = Config::default();
    let mut page = page_with(3, &f, &config);
    let mut at = |from, key| arrow(&mut page, from, key, &f, &mut config);
    assert_eq!((at(1, Right), at(2, Down), at(3, Up), at(2, Left)), (2, 3, 1, 1));
    // there is nothing in that direction
    assert_eq!((at(1, Left), at(1, Up), at(3, Down), at(3, Right), at(2, Right)), (1, 1, 3, 3, 2));
}

#[test]
fn arrows_move_between_the_large_picture_and_the_small_ones_without_swapping_them() {
    let f = frame(1000.0, 640.0, false);
    let mut config = Config { overview_layout: Layout::LargeLeft, ..Config::default() };
    let mut page = page_with(3, &f, &config);
    let before = page.pictures(&f, &config);
    let small = arrow(&mut page, 1, ListKey::Right, &f, &mut config);
    assert!(small == 2 || small == 3, "{small}");
    for small in [2, 3] {
        assert_eq!(arrow(&mut page, small, ListKey::Left, &f, &mut config), 1);
    }
    page.select(small);
    assert_eq!(page.pictures(&f, &config), before);
    let effect = with_context(&mut config, |cx| page.key(ListKey::Enter, &f, cx));
    assert!(matches!(effect, Effect::Redraw));
    assert_eq!(ids(&page)[0], small);
}

#[test]
fn arrows_follow_the_places_of_a_free_grid() {
    use ListKey::{Down, Left, Right, Up};
    let f = frame(1000.0, 640.0, false);
    let mut config = Config { overview_layout: Layout::Free, ..Config::default() };
    let mut page = page_with(3, &f, &config);
    // 1 is tall on the left, 2 and 3 are above each other on the right
    with_context(&mut config, |cx| page.chosen(MenuId::Template, 1, cx));
    let [tall, above, below] = [1, 2, 3].map(|id| area_of(&page, id, &f, &config));
    assert!(tall.right() < above.x && above.x == below.x && above.bottom() < below.y);
    let mut at = |from, key| arrow(&mut page, from, key, &f, &mut config);
    assert_eq!((at(3, Left), at(2, Down), at(3, Up), at(2, Left)), (1, 3, 2, 1));
    // both are as near, so it is the first of them
    assert_eq!(at(1, Right), 2);
}

#[test]
fn arrows_stay_in_the_column_if_there_is_something_in_it() {
    // the border between 3 and 4 is a little higher than the one between 1 and 2
    let at = |x, y, h| Rect::new(x, y, 100.0, h);
    let cells = [(1, at(0.0, 0.0, 100.0)), (2, at(0.0, 116.0, 84.0))];
    let cells = [cells[0], cells[1], (3, at(116.0, 0.0, 88.0)), (4, at(116.0, 104.0, 96.0))];
    assert_eq!((beside(&cells, 0, ListKey::Down), beside(&cells, 1, ListKey::Up)), (1, 0));
    assert_eq!((beside(&cells, 2, ListKey::Down), beside(&cells, 3, ListKey::Up)), (3, 2));
}

#[test]
fn a_lone_terminal_stays_selected_whatever_the_arrow() {
    let f = frame(1000.0, 640.0, false);
    for layout in [Layout::Columns, Layout::LargeLeft, Layout::LargeTop, Layout::Free] {
        let mut config = Config { overview_layout: layout, ..Config::default() };
        let mut page = page_with(1, &f, &config);
        for key in [ListKey::Left, ListKey::Right, ListKey::Up, ListKey::Down] {
            assert_eq!(arrow(&mut page, 1, key, &f, &mut config), 1, "{layout:?} {key:?}");
        }
    }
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
        assert!(session_names(&page.tiles[2], cx).is_empty() && sessions_in(&page.tiles[2], cx).count() == 0);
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
        let mut config = Config { overview_layout: Layout::LargeLeft, embed_terminals, ..Config::default() };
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
