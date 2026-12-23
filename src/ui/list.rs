//! Selection, ticks and scrolling of a list. Rows are known by a stable key, never by their position.

use std::collections::HashSet;

pub const ROW: f32 = 40.0;

#[derive(Default)]
pub struct ListState {
    pub current: Option<String>,
    pub checked: HashSet<String>,
    /// Pixels scrolled down.
    pub scroll: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Space,
    Enter,
    CtrlEnter,
}

#[derive(Debug, PartialEq)]
pub enum ListAction {
    None,
    Open(Vec<String>),
}

/// `keys` are the rows on display, `page` is how many of them fit on the screen.
pub fn on_key(state: &mut ListState, keys: &[String], page: usize, key: ListKey) -> ListAction {
    let opening = |list: Vec<String>| if list.is_empty() { ListAction::None } else { ListAction::Open(list) };
    let position = keys.iter().position(|k| Some(k) == state.current.as_ref());
    let from = position.unwrap_or(0);
    let target = match key {
        ListKey::CtrlEnter => return opening(to_open(state, keys)),
        ListKey::Enter => return opening(position.map(|i| keys[i].clone()).into_iter().collect()),
        ListKey::Space => {
            if let Some(i) = position {
                toggle(state, &keys[i]);
            }
            return ListAction::None;
        }
        ListKey::Up => from.saturating_sub(1),
        ListKey::Down => from + 1,
        ListKey::PageUp => from.saturating_sub(page),
        ListKey::PageDown => from + page,
        ListKey::Home => 0,
        ListKey::End => usize::MAX,
    };
    state.current = keys.get(target.min(keys.len().saturating_sub(1))).cloned();
    ListAction::None
}

/// What the main button and Ctrl+Enter open: everything ticked, even rows the search hides right now,
/// or the current row when nothing is ticked.
pub fn to_open(state: &ListState, keys: &[String]) -> Vec<String> {
    if state.checked.is_empty() {
        return keys.iter().filter(|k| Some(*k) == state.current.as_ref()).cloned().collect();
    }
    let mut hidden: Vec<String> = state.checked.iter().filter(|k| !keys.contains(k)).cloned().collect();
    hidden.sort();
    keys.iter().filter(|k| state.checked.contains(*k)).cloned().chain(hidden).collect()
}

pub fn toggle(state: &mut ListState, key: &str) {
    if !state.checked.remove(key) {
        state.checked.insert(key.to_string());
    }
}

/// After the rows changed: the current row stays if it is still there, otherwise the first one is.
pub fn keep_current(state: &mut ListState, keys: &[String]) {
    if !state.current.as_ref().is_some_and(|current| keys.contains(current)) {
        state.current = keys.first().cloned();
    }
}

/// Scrolls as little as possible so that the row from `top` to `top + ROW` is inside the view.
pub fn reveal(state: &mut ListState, top: f32, view: f32) {
    state.scroll = state.scroll.min(top).max(top + ROW - view);
}

pub fn scroll_by(state: &mut ListState, delta: f32, content: f32, view: f32) {
    state.scroll = (state.scroll + delta).min(content - view).max(0.0);
}

/// Offset and height of the scroll bar's thumb, `None` when everything fits.
pub fn thumb(scroll: f32, content: f32, view: f32) -> Option<(f32, f32)> {
    let hidden = content - view;
    (hidden > 0.0).then(|| {
        let height = (view * view / content).max(32.0);
        (scroll / hidden * (view - height), height)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("k{i:02}")).collect()
    }

    fn state(current: &str, checked: &[&str]) -> ListState {
        ListState {
            current: Some(current.into()),
            checked: checked.iter().map(|s| s.to_string()).collect(),
            scroll: 0.0,
        }
    }

    fn open(list: &[&str]) -> ListAction {
        ListAction::Open(list.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn enter_opens_only_current_row() {
        let mut s = state("k04", &["k01", "k02", "k03"]);
        assert_eq!(on_key(&mut s, &keys(6), 5, ListKey::Enter), open(&["k04"]));
        assert_eq!(s.checked.len(), 3);
    }

    #[test]
    fn ctrl_enter_opens_all_checked_including_filtered_out() {
        let mut s = state("k00", &["k02", "k01", "z-hidden", "a-hidden"]);
        let action = on_key(&mut s, &keys(3), 5, ListKey::CtrlEnter);
        assert_eq!(action, open(&["k01", "k02", "a-hidden", "z-hidden"]));
    }

    #[test]
    fn nothing_checked_opens_the_current_row() {
        assert_eq!(to_open(&state("k02", &[]), &keys(3)), ["k02"]);
        assert!(to_open(&ListState::default(), &[]).is_empty());
        // a current row the search has hidden is not opened by accident
        assert!(to_open(&state("gone", &[]), &keys(3)).is_empty());
    }

    #[test]
    fn space_toggles_the_current_row() {
        let mut s = state("k01", &[]);
        assert_eq!(on_key(&mut s, &keys(3), 5, ListKey::Space), ListAction::None);
        assert!(s.checked.contains("k01"));
        on_key(&mut s, &keys(3), 5, ListKey::Space);
        assert!(s.checked.is_empty());
    }

    #[test]
    fn arrows_and_pages_stop_at_the_ends() {
        let all = keys(20);
        let mut s = state("k01", &[]);
        for (key, expected) in [
            (ListKey::Up, "k00"),
            (ListKey::Up, "k00"),
            (ListKey::PageDown, "k05"),
            (ListKey::Down, "k06"),
            (ListKey::End, "k19"),
            (ListKey::Down, "k19"),
            (ListKey::PageUp, "k14"),
            (ListKey::Home, "k00"),
            (ListKey::PageUp, "k00"),
        ] {
            on_key(&mut s, &all, 5, key);
            assert_eq!(s.current.as_deref(), Some(expected), "{key:?}");
        }
    }

    #[test]
    fn selection_survives_resort() {
        let mut s = state("k01", &["k02"]);
        let mut reversed = keys(4);
        reversed.reverse();
        keep_current(&mut s, &reversed);
        assert_eq!(s.current.as_deref(), Some("k01"));
        on_key(&mut s, &reversed, 5, ListKey::Down);
        assert_eq!(s.current.as_deref(), Some("k00"));
        assert!(s.checked.contains("k02"));
    }

    #[test]
    fn first_row_becomes_current_when_the_old_one_is_gone() {
        let mut s = state("gone", &[]);
        keep_current(&mut s, &keys(3));
        assert_eq!(s.current.as_deref(), Some("k00"));
        keep_current(&mut s, &[]);
        assert_eq!(s.current, None);
    }

    #[test]
    fn empty_list_ignores_keys() {
        let mut s = ListState::default();
        for key in
            [ListKey::Up, ListKey::Down, ListKey::PageDown, ListKey::End, ListKey::Space, ListKey::Enter]
        {
            assert_eq!(on_key(&mut s, &[], 5, key), ListAction::None, "{key:?}");
        }
        assert!(s.current.is_none() && s.checked.is_empty());
    }

    #[test]
    fn scrolling_stays_inside_the_content_and_follows_the_current_row() {
        let mut s = ListState::default();
        scroll_by(&mut s, 120.0, 800.0, 460.0);
        assert_eq!(s.scroll, 120.0);
        scroll_by(&mut s, 1000.0, 800.0, 460.0);
        assert_eq!(s.scroll, 340.0);
        scroll_by(&mut s, 0.0, 200.0, 460.0); // the list became shorter
        assert_eq!(s.scroll, 0.0);

        reveal(&mut s, 440.0, 460.0);
        assert_eq!(s.scroll, 20.0);
        reveal(&mut s, 40.0, 460.0);
        assert_eq!(s.scroll, 20.0);
        reveal(&mut s, 0.0, 460.0);
        assert_eq!(s.scroll, 0.0);
    }

    #[test]
    fn thumb_shows_position_and_stays_big_enough_to_grab() {
        assert_eq!(thumb(0.0, 400.0, 460.0), None);
        assert_eq!(thumb(0.0, 800.0, 400.0), Some((0.0, 200.0)));
        assert_eq!(thumb(400.0, 800.0, 400.0), Some((200.0, 200.0)));
        let (offset, height) = thumb(39_600.0, 40_000.0, 400.0).unwrap();
        assert_eq!((offset + height, height), (400.0, 32.0));
    }
}
