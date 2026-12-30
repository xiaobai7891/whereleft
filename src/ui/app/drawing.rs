//! What is on every page, and where everything goes.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

use super::{App, Chrome, Page};
use crate::rail::RailPage;
use crate::storage;
use crate::text::{self, Text, t};
use crate::ui::draw::{Align, Canvas, TextStyle};
use crate::ui::find_page::FOOTER;
use crate::ui::layout::{self, Frame, Rect};
use crate::ui::overview_layout::{crop, fit};
use crate::ui::overview_page::Picture;
use crate::ui::page::{Command, Effect, MenuId, Mouse, rail_page};
use crate::ui::popup::MenuItem;
use crate::ui::system::scale_of;
use crate::ui::theme::{Rgb, WHITE};
use crate::win::icon::Image;
use crate::win::thumbnail::Thumbnail;
use crate::win::{embed, icon};

const LOGO: f32 = 16.0;
/// The usual Windows red behind the close button.
const CLOSE_HOVER: Rgb = Rgb(0xc42b1c);

impl App {
    /// Windows draws the pictures on top of what we have drawn.
    fn place_pictures(&mut self) {
        if self.page != Page::Overview {
            self.pictures.clear();
            return;
        }
        let f = self.frame();
        let inside = embed::guests();
        let mut wanted = Vec::new();
        for Picture { id, area, seen, .. } in self.overview.pictures(&f, &self.config) {
            // of those on the stage there is more than a picture
            let source = embed::stand_of(id).or((!inside.contains(&id)).then_some(id));
            wanted.extend(source.map(|source| (id, source, area, seen.clip(f.body))));
        }
        let (webs, row) = self.overview.web_pictures(&f, &self.config);
        wanted.extend(webs.into_iter().map(|(id, area)| (id, id, area, area.clip(row))));
        self.pictures
            .retain(|id, (source, _)| wanted.iter().any(|(wanted, from, ..)| wanted == id && from == source));
        for (id, source, area, seen) in wanted {
            if !self.pictures.contains_key(&id) {
                // closed since we looked: the next look will notice
                let Some(picture) = Thumbnail::new(self.hwnd, source) else { continue };
                self.pictures.insert(id, (source, picture));
            }
            let picture = &self.pictures[&id].1;
            let (width, height) = picture.size().unwrap_or_default();
            let source = (width as f32, height as f32);
            // inside the frame around it
            let area = self.physical(area.center(area.w - 2.0, area.h - 2.0));
            let place = crop(fit(source, area), self.physical(seen), source);
            picture.show(place.map(|(to, from)| (outline(to), outline(from))));
        }
    }

    /// The part of the window they share, and where each terminal goes; `None` when there are none to show.
    pub(super) fn guest_places(&self) -> Option<(RECT, Vec<embed::Place>)> {
        if self.page != Page::Overview || !self.config.embed_terminals || self.ending {
            return None;
        }
        let f = self.frame();
        let mut wanted = self.overview.pictures(&f, &self.config);
        wanted.retain(|picture| self.overview.is_embeddable(picture.id) && !self.is_starting(picture.id));
        // inside the frame around it
        let inner = |area: Rect| area.center(area.w - 2.0, area.h - 2.0);
        let place = |Picture { id, area, seen, parked }: Picture| {
            let spot = match parked {
                Some((w, h)) => {
                    let size = outline(self.physical(inner(Rect::new(0.0, 0.0, w, h))));
                    embed::Spot::Stand { width: size.right - size.left, height: size.bottom - size.top }
                }
                None => embed::Spot::Stage {
                    area: outline(self.physical(inner(area))),
                    seen: outline(self.physical(seen.clip(inner(area)))),
                },
            };
            embed::Place { id, spot }
        };
        Some((outline(self.physical(f.body)), wanted.into_iter().map(place).collect()))
    }

    fn physical(&self, area: Rect) -> Rect {
        let s = self.scale;
        Rect::new(area.x * s, area.y * s, area.w * s, area.h * s)
    }

    /// The colour of the thin system border around the window.
    pub(super) fn apply_theme(&self) {
        let dark = BOOL::from(self.theme.dark);
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<BOOL>() as u32,
            );
        }
    }

    pub(super) fn frame(&self) -> Frame {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let (width, height) = (client.right as f32 / self.scale, client.bottom as f32 / self.scale);
        if self.full.is_some() && self.page == Page::Overview {
            return self.overview.frame(layout::full_frame(width, height), &self.config);
        }
        let frame =
            layout::frame(width, height, matches!(self.page, Page::Recent | Page::Restore | Page::Workspace))
                .with_rail(self.config.rail.size);
        let frame = if self.page == Page::Find { frame.with_footer(FOOTER) } else { frame };
        let message = match self.page {
            Page::Overview => return self.overview.frame(frame, &self.config),
            Page::Find => &self.find.message,
            Page::Recent => &self.recent.message,
            Page::Isolation => &self.isolation_page.message,
            _ => return frame,
        };
        if self.isolating.is_some() || message.is_some() { frame.with_notice() } else { frame }
    }

    pub(super) fn paint(&mut self) {
        let canvas = match self.canvas.take() {
            Some(canvas) => Ok(canvas),
            None => Canvas::new(&self.fonts, self.hwnd, self.scale),
        };
        let painted =
            canvas.and_then(|canvas| canvas.paint(self.theme.bg, |c| self.draw(c)).map(|()| canvas));
        match painted {
            Ok(canvas) => self.canvas = Some(canvas),
            // the next paint starts with a new surface
            Err(error) => storage::log(&self.paths, &format!("painting failed: {error}")),
        }
        self.place_pictures();
        self.look_up_more();
    }

    pub(super) fn draw(&mut self, c: &Canvas) {
        let f = self.frame();
        if !f.is_full {
            self.draw_caption(c, &f);
            self.draw_rail(c, &f);
        }
        let before = std::mem::take(&mut self.launch.at);
        self.with_page(|page, f, cx| page.draw(c, f, cx));
        self.launch.at = before;
    }

    fn draw_caption(&self, c: &Canvas, f: &Frame) {
        const NAME: &str = "WhereLeft";
        let color = if self.active { self.theme.text } else { self.theme.muted };
        let mut left = 12.0;
        if let Some(logo) = &self.logo {
            c.image(logo, Rect::new(left, (layout::CAPTION - LOGO) / 2.0, LOGO, LOGO));
            left += LOGO + 8.0;
        }
        let area = Rect::new(left, 0.0, 200.0, layout::CAPTION);
        c.text(TextStyle::DetailStrong, NAME, area, Align::Left, color);
        if self.unsaved || self.entries_unsaved || self.workspaces_unsaved {
            let left = left + c.width(TextStyle::DetailStrong, NAME) + 16.0;
            let area = Rect::new(left, 0.0, f.buttons[0].x - left, layout::CAPTION);
            c.text(TextStyle::Caption, t(self.lang, Text::NotSaved), area, Align::Left, self.theme.bad);
        }
        let zoomed = unsafe { IsZoomed(self.hwnd).as_bool() };
        let glyphs = [
            (Chrome::Minimize, "\u{e921}"),
            (Chrome::Maximize, if zoomed { "\u{e923}" } else { "\u{e922}" }),
            (Chrome::Close, "\u{e8bb}"),
        ];
        for ((part, glyph), rect) in glyphs.into_iter().zip(f.buttons) {
            let hover = self.hover == Some(part);
            let (background, color) = match part {
                Chrome::Close if hover => (CLOSE_HOVER, WHITE),
                _ => (self.theme.selected, color),
            };
            if hover {
                c.fill(rect, 0.0, background);
            }
            c.icon(TextStyle::Icon10, glyph, rect, color);
        }
    }

    fn draw_rail(&self, c: &Canvas, f: &Frame) {
        c.fill(f.rail, 0.0, self.theme.rail);
        let shown = match self.page {
            Page::Workspace => Page::Launch,
            Page::Isolation => Page::Recent,
            page => page,
        };
        for (page, glyph, rect) in self.nav(f) {
            if page == shown {
                c.fill(rect, 6.0, self.theme.selected);
                c.fill(Rect::new(rect.x, rect.y + 10.0, 3.0, rect.h - 20.0), 1.5, self.theme.accent);
            } else if self.hover == Some(Chrome::Nav(page)) {
                c.fill(rect, 6.0, self.theme.hover);
            }
            c.sized_icon(self.config.rail.size, glyph, rect, self.theme.text);
        }
    }

    pub(super) fn set_hover(&mut self, hover: Option<Chrome>) {
        if self.hover != hover {
            self.hover = hover;
            self.redraw();
        }
    }

    pub(super) fn mouse(&mut self, event: Mouse) -> Effect {
        match event {
            Mouse::Move(x, y) => self.set_hover(self.nav_at(x, y).map(Chrome::Nav)),
            Mouse::Leave => self.set_hover(None),
            Mouse::Down(x, y) => {
                if let Some(page) = self.nav_at(x, y) {
                    return Effect::Run(Command::Go(page));
                }
            }
            Mouse::Right(x, y) if self.frame().rail.contains(x, y) => return self.rail_menu(x, y),
            _ => {}
        }
        self.with_page(|page, f, cx| page.mouse(event, f, cx))
    }

    fn nav_at(&self, x: f32, y: f32) -> Option<Page> {
        self.nav(&self.frame()).find(|(.., rect)| rect.contains(x, y)).map(|(page, ..)| page)
    }

    /// The pages on the left, their icons and where they are.
    fn nav(&self, f: &Frame) -> impl Iterator<Item = (Page, &'static str, Rect)> {
        let pages = self.config.rail.shown().zip(f.nav).map(|(page, rect)| {
            let (page, glyph, _) = rail_page(page);
            (page, glyph, rect)
        });
        let [.., last] = f.nav;
        pages.chain([(Page::Settings, "\u{e713}", last)])
    }

    fn rail_menu(&self, x: f32, y: f32) -> Effect {
        let rail = &self.config.rail;
        let mut pages = rail.shown().zip(self.frame().nav);
        let page = pages.find(|(_, rect)| rect.contains(x, y)).map(|(page, _)| page);
        let page = page.filter(|page| rail.can_hide(*page));
        let hide = page.map(|page| text::hide_page(self.lang, t(self.lang, rail_page(page).2)));
        let labels = hide.into_iter().chain([t(self.lang, Text::CustomizeSidebar).to_string()]);
        let items = labels.map(|label| MenuItem::new(label, false)).collect();
        Effect::Run(Command::Menu { id: MenuId::Rail(page), anchor: Rect::new(x, y, 0.0, 0.0), items })
    }

    pub(super) fn chosen_on_rail(&mut self, page: Option<RailPage>, index: usize) -> Effect {
        let Some(page) = page.filter(|_| index == 0) else { return Effect::Run(Command::SidebarSettings) };
        self.config.rail.toggle(page);
        if self.page != rail_page(page).0 {
            return Effect::Save;
        }
        self.save_config();
        Effect::Run(Command::Go(rail_page(self.config.rail.first()).0))
    }

    pub(super) fn resized(&mut self) {
        self.scale = scale_of(self.hwnd);
        if let Some(canvas) = &mut self.canvas
            && canvas.resize(self.hwnd, self.scale).is_err()
        {
            self.canvas = None;
        }
        self.redraw();
    }
}

fn outline(area: Rect) -> RECT {
    let px = |v: f32| v.round() as i32;
    RECT { left: px(area.x), top: px(area.y), right: px(area.right()), bottom: px(area.bottom()) }
}

pub(super) fn load_logo(scale: f32) -> Option<Image> {
    icon::from_file(&std::env::current_exe().ok()?, 0, (LOGO * scale).round() as u32)
}
