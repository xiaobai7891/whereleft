//! A window that is moved close to the edge of a screen goes the rest of the way.

/// How far a window has to go to meet the edges it is close to, to the right and down. All rectangles are
/// left, top, width and height, and `areas` are the screens without their taskbars.
pub fn pull(window: [i32; 4], areas: &[[i32; 4]], reach: i32) -> (i32, i32) {
    let [x, y, width, height] = window;
    let along = |start: i32, length: i32, side: usize| {
        let other = 1 - side;
        areas
            .iter()
            // an edge counts only where the window passes it
            .filter(|area| {
                window[other] < area[other] + area[other + 2]
                    && window[other] + window[other + 2] > area[other]
            })
            .flat_map(|area| [area[side] - start, area[side] + area[side + 2] - (start + length)])
            .filter(|way| way.abs() <= reach)
            .min_by_key(|way| way.abs())
            .unwrap_or(0)
    };
    (along(x, width, 0), along(y, height, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screen with the taskbar below, and one to the right of it that is lower and has none.
    const SCREENS: [[i32; 4]; 2] = [[0, 0, 1920, 1040], [1920, 200, 1280, 1024]];

    fn at(x: i32, y: i32) -> (i32, i32) {
        let (right, down) = pull([x, y, 1000, 640], &SCREENS, 16);
        (x + right, y + down)
    }

    #[test]
    fn close_to_an_edge_it_goes_there() {
        assert_eq!(at(16, 300), (0, 300));
        assert_eq!(at(400, 9), (400, 0));
        assert_eq!(at(400, 390), (400, 400), "the taskbar");
        assert_eq!(at(910, 300), (920, 300), "between the screens");
        assert_eq!(at(12, 395), (0, 400), "a corner");
    }

    #[test]
    fn beyond_an_edge_it_comes_back() {
        assert_eq!(at(-16, -3), (0, 0));
        assert_eq!(at(400, 410), (400, 400));
    }

    #[test]
    fn further_away_it_stays_where_it_is() {
        for place in [(17, 300), (-17, 300), (400, 17), (400, 383), (400, 417), (903, 300), (937, 300)] {
            assert_eq!(at(place.0, place.1), place);
        }
    }

    #[test]
    fn every_screen_has_edges() {
        assert_eq!(at(1925, 300), (1920, 300));
        assert_eq!(at(2195, 590), (2200, 584));
        // the left screen begins higher, but the window is not on it
        assert_eq!(at(2000, 5), (2000, 5));
        assert_eq!(at(2000, 205), (2000, 200));
    }

    #[test]
    fn the_nearer_edge_wins() {
        // as wide as the screen, almost
        assert_eq!(pull([9, 300, 1914, 640], &SCREENS[..1], 16), (-3, 0));
        assert_eq!(pull([2, 300, 1914, 640], &SCREENS[..1], 16), (-2, 0));
    }

    #[test]
    fn without_a_screen_nothing_happens() {
        assert_eq!(pull([5, 5, 1000, 640], &[], 16), (0, 0));
    }
}
