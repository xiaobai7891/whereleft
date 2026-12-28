//! The icons on the left of the main window: how large they are, which pages have one, and in which order. The
//! settings always have theirs, or there would be no way back.

use serde::{Deserialize, Serialize};

pub const SMALLEST: u32 = 16;
pub const LARGEST: u32 = 48;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum RailPage {
    Launch,
    Recent,
    Find,
    Overview,
    Restore,
}

pub const ALL: [RailPage; 5] =
    [RailPage::Launch, RailPage::Recent, RailPage::Find, RailPage::Overview, RailPage::Restore];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rail {
    /// In pixels at 100 % scaling.
    pub size: u32,
    /// All of them, from top to bottom.
    pub pages: Vec<RailPage>,
    pub hidden: Vec<RailPage>,
}

impl Default for Rail {
    fn default() -> Self {
        Self { size: 24, pages: ALL.into(), hidden: vec![] }
    }
}

impl Rail {
    /// Whatever the file says, every page is there once and one of them can be seen.
    pub fn checked(self) -> Self {
        // files from before there was this page
        let is_known = self.pages.is_empty() || self.pages.contains(&RailPage::Find);
        let mut pages = Vec::new();
        for page in self.pages.into_iter().chain(ALL) {
            if !pages.contains(&page) && (is_known || page != RailPage::Find) {
                pages.push(page);
            }
        }
        if !is_known {
            let recent = pages.iter().position(|page| *page == RailPage::Recent);
            pages.insert(recent.map_or(0, |place| place + 1), RailPage::Find);
        }
        let hides_all = ALL.iter().all(|page| self.hidden.contains(page));
        let hidden = if hides_all { vec![] } else { self.hidden };
        Self { size: self.size.clamp(SMALLEST, LARGEST), pages, hidden }
    }

    pub fn shows(&self, page: RailPage) -> bool {
        !self.hidden.contains(&page)
    }

    pub fn shown(&self) -> impl Iterator<Item = RailPage> {
        self.pages.iter().copied().filter(|page| self.shows(*page))
    }

    /// The last one stays.
    pub fn can_hide(&self, page: RailPage) -> bool {
        self.shown().any(|other| other != page)
    }

    pub fn toggle(&mut self, page: RailPage) {
        if !self.shows(page) {
            self.hidden.retain(|other| *other != page);
        } else if self.can_hide(page) {
            self.hidden.push(page);
        }
    }

    /// Returns whether that changes anything.
    pub fn put(&mut self, page: RailPage, place: usize) -> bool {
        let Some(from) = self.pages.iter().position(|other| *other == page) else { return false };
        let to = place.min(self.pages.len() - 1);
        self.pages.remove(from);
        self.pages.insert(to, page);
        from != to
    }

    /// What the window begins with.
    pub fn first(&self) -> RailPage {
        let usual = Some(RailPage::Recent).filter(|page| self.shows(*page));
        usual.or_else(|| self.shown().next()).unwrap_or(RailPage::Recent)
    }
}

#[cfg(test)]
mod tests {
    use super::RailPage::*;
    use super::*;

    fn shown(rail: &Rail) -> Vec<RailPage> {
        rail.shown().collect()
    }

    #[test]
    fn pages_can_be_hidden_except_for_the_last_one() {
        let mut rail = Rail::default();
        for page in [Launch, Find, Overview, Restore] {
            assert!(rail.can_hide(page));
            rail.toggle(page);
        }
        assert_eq!((shown(&rail), rail.can_hide(Recent)), (vec![Recent], false));
        rail.toggle(Recent);
        assert_eq!(shown(&rail), [Recent]);
        // back in its old place
        rail.toggle(Launch);
        assert_eq!((shown(&rail), rail.can_hide(Recent)), (vec![Launch, Recent], true));
    }

    #[test]
    fn pages_can_be_put_into_another_order() {
        let mut rail = Rail::default();
        assert!(rail.put(Restore, 0));
        assert_eq!(rail.pages, [Restore, Launch, Recent, Find, Overview]);
        assert!(rail.put(Restore, 2));
        assert_eq!(rail.pages, [Launch, Recent, Restore, Find, Overview]);
        assert!(!rail.put(Restore, 2));
        assert!(rail.put(Launch, 99));
        assert_eq!(rail.pages, [Recent, Restore, Find, Overview, Launch]);
        // those that are hidden keep their places among the others
        rail.toggle(Restore);
        rail.put(Launch, 0);
        assert_eq!(shown(&rail), [Launch, Recent, Find, Overview]);
    }

    #[test]
    fn the_window_begins_with_the_recent_folders_or_else_with_the_first_page() {
        let mut rail = Rail::default();
        assert_eq!(rail.first(), Recent);
        rail.toggle(Recent);
        assert_eq!(rail.first(), Launch);
        rail.put(Overview, 0);
        assert_eq!(rail.first(), Overview);
    }

    #[test]
    fn whatever_the_file_says_can_be_used() {
        let rail = |size, pages: &[RailPage], hidden: &[RailPage]| {
            Rail { size, pages: pages.into(), hidden: hidden.into() }.checked()
        };
        assert_eq!(rail(24, &ALL, &[]), Rail::default());
        assert_eq!((rail(0, &ALL, &[]).size, rail(500, &ALL, &[]).size), (SMALLEST, LARGEST));
        let few = rail(24, &[Overview, Overview, Recent, Find], &[Recent, Recent]);
        assert_eq!(few.pages, [Overview, Recent, Find, Launch, Restore]);
        assert_eq!(shown(&few), [Overview, Find, Launch, Restore]);
        assert_eq!(shown(&rail(24, &[], &ALL)), ALL);
        // the user has chosen this order before there was a page for finding files
        let before = rail(24, &[Restore, Recent, Launch, Overview], &[Launch, Overview]);
        assert_eq!(before.pages, [Restore, Recent, Find, Launch, Overview]);
        assert_eq!(shown(&before), [Restore, Recent, Find]);
        assert_eq!(shown(&rail(24, &[Launch], &[Launch, Recent, Overview, Restore])), [Find]);
        // one click brings it back, even when the file names it twice
        let mut twice = few;
        twice.toggle(Recent);
        assert!(twice.shows(Recent));
    }
}
