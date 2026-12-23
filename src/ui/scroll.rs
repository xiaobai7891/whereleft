//! A scrolled area and its scroll bar. Pixels at 100 % scaling.

#[derive(Default)]
pub struct Scroll {
    /// How far down the content has been scrolled.
    pub offset: f32,
    /// Distance from the top of the thumb to the mouse holding it.
    held: Option<f32>,
}

impl Scroll {
    /// `by(0.0, ..)` only puts the offset right after the content became shorter.
    pub fn by(&mut self, delta: f32, content: f32, view: f32) {
        self.offset = (self.offset + delta).min(content - view).max(0.0);
    }

    /// Scrolls as little as possible so that `top` to `top + height` is inside the view.
    pub fn reveal(&mut self, top: f32, height: f32, view: f32) {
        self.offset = self.offset.min(top).max(top + height - view);
    }

    /// Offset and height of the thumb, `None` when everything fits.
    pub fn thumb(&self, content: f32, view: f32) -> Option<(f32, f32)> {
        let hidden = content - view;
        (hidden > 0.0).then(|| {
            let height = (view * view / content).max(32.0);
            (self.offset / hidden * (view - height), height)
        })
    }

    /// Takes hold of the thumb; `y` is measured from the top of the view.
    pub fn grab(&mut self, y: f32, content: f32, view: f32) {
        self.held = self.thumb(content, view).map(|(top, _)| y - top);
    }

    /// Returns whether the thumb is being dragged.
    pub fn drag(&mut self, y: f32, content: f32, view: f32) -> bool {
        let Some(held) = self.held else { return false };
        if let Some((_, height)) = self.thumb(content, view) {
            self.offset = (y - held) / (view - height) * (content - view);
            self.by(0.0, content, view);
        }
        true
    }

    pub fn release(&mut self) {
        self.held = None;
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_inside_the_content_and_reveals_rows() {
        let mut s = Scroll::default();
        s.by(120.0, 800.0, 460.0);
        assert_eq!(s.offset, 120.0);
        s.by(1000.0, 800.0, 460.0);
        assert_eq!(s.offset, 340.0);
        s.by(0.0, 200.0, 460.0); // the list became shorter
        assert_eq!(s.offset, 0.0);

        s.reveal(440.0, 40.0, 460.0);
        assert_eq!(s.offset, 20.0);
        s.reveal(40.0, 40.0, 460.0);
        assert_eq!(s.offset, 20.0);
        s.reveal(0.0, 40.0, 460.0);
        assert_eq!(s.offset, 0.0);
    }

    #[test]
    fn thumb_shows_position_and_stays_big_enough_to_grab() {
        let at = |offset, content| Scroll { offset, held: None }.thumb(content, 400.0);
        assert_eq!(at(0.0, 400.0), None);
        assert_eq!(at(0.0, 800.0), Some((0.0, 200.0)));
        assert_eq!(at(400.0, 800.0), Some((200.0, 200.0)));
        let (offset, height) = at(39_600.0, 40_000.0).unwrap();
        assert_eq!((offset + height, height), (400.0, 32.0));
    }

    #[test]
    fn dragging_moves_the_content_with_the_mouse() {
        let mut s = Scroll::default();
        assert!(!s.drag(50.0, 800.0, 400.0));
        s.grab(50.0, 800.0, 400.0);
        assert!(s.is_held() && s.offset == 0.0);
        assert!(s.drag(150.0, 800.0, 400.0));
        assert_eq!(s.offset, 200.0);
        s.drag(9999.0, 800.0, 400.0);
        assert_eq!(s.offset, 400.0);
        s.release();
        assert!(!s.drag(0.0, 800.0, 400.0));
        assert_eq!(s.offset, 400.0);
    }
}
