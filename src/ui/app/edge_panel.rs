//! What the panel at the edge of the screen needs from the program.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

use super::{Page, act_in, with};
use crate::config::PanelSettings;
use crate::panel::Docked;
use crate::storage;
use crate::ui::draw::Canvas;
use crate::ui::launch_page::At;
use crate::ui::layout::{Frame, Rect};
use crate::ui::page::Mouse;
use crate::ui::panel;
use crate::ui::system::scale_of;
use crate::win::drop::Dragged;

/// As the settings want it.
pub(super) fn open_panel(is_new: bool) {
    let Some(settings) = with(|app| (!app.demo).then(|| app.config.panel.clone())).flatten() else { return };
    let result = panel::apply(&settings, is_new);
    with(|app| {
        if let Err(error) = result {
            storage::log(&app.paths, &format!("the panel failed: {error}"));
        }
        if panel::is_on() && app.icons_loaded.is_none() {
            app.load_icons();
        }
    });
}

pub(in crate::ui) fn on_dragged_to_panel(hwnd: HWND, dragged: Dragged) -> bool {
    let scale = scale_of(hwnd);
    let hold = |at: Option<(f32, f32)>| {
        with(|app| {
            let can_drop = app.launch.hold(At::Panel, at);
            app.redraw();
            can_drop
        })
    };
    match dragged {
        Dragged::Over(x, y) => hold(Some((x as f32 / scale, y as f32 / scale))),
        Dragged::Away => hold(None),
        Dragged::Dropped(paths, x, y) => {
            act_in(hwnd, |app| app.launch.dropped(paths, (x as f32 / scale, y as f32 / scale)));
            Some(true)
        }
    }
    .unwrap_or(false)
}

pub(in crate::ui) fn on_dropped_at_the_edge(hwnd: HWND, paths: Vec<PathBuf>) {
    act_in(hwnd, |app| app.launch.dropped_at_the_edge(paths));
}

pub(in crate::ui) fn on_panel_mouse(hwnd: HWND, event: Mouse) {
    act_in(hwnd, |app| app.on_page(Page::Launch, |page, f, cx| page.mouse(event, f, cx)));
}

pub(in crate::ui) fn paint_panel(hwnd: HWND, canvas: Option<Canvas>) -> Option<Canvas> {
    with(|app| {
        let canvas = canvas.or_else(|| Canvas::new(&app.fonts, hwnd, scale_of(hwnd)).ok())?;
        let (width, height) = canvas.size();
        let f = Frame {
            header: Rect::new(0.0, 0.0, width, 0.0),
            body: Rect::new(0.0, 0.0, width, height),
            ..Frame::default()
        };
        let before = std::mem::replace(&mut app.launch.at, At::Panel);
        let painted = canvas.paint(app.theme.bg, |c| {
            app.on_page_in(Page::Launch, &f, |page, f, cx| page.draw(c, f, cx));
            c.outline(f.body, 0.0, app.theme.edge);
        });
        app.launch.at = before;
        painted.ok().map(|()| canvas)
    })
    .flatten()
}

/// Without an answer it is better not to disturb.
pub(in crate::ui) fn is_dragging_in_panel() -> bool {
    with(|app| app.launch.is_dragging_in_panel()).unwrap_or(true)
}

pub(in crate::ui) fn can_grab_panel(x: f32, y: f32) -> bool {
    with(|app| app.launch.can_grab_panel(x, y)) == Some(true)
}

pub(in crate::ui) fn panel_settings() -> Option<PanelSettings> {
    with(|app| app.config.panel.clone())
}

pub(in crate::ui) fn panel_was_placed(docked: &Docked) {
    with(|app| {
        let panel = &mut app.config.panel;
        (panel.edge, panel.place, panel.scale) = (docked.edge, Some(docked.place), docked.scale);
        app.save_config();
        app.load_larger_icons();
    });
}

pub(in crate::ui) fn panel_went_away() {
    with(|app| app.launch.panel_went_away());
}

pub(in crate::ui) fn panel_comes_out() {
    with(|app| {
        let is_old = |time: Instant| time.elapsed() > Duration::from_secs(300);
        if app.icons_loaded.is_none_or(is_old) {
            app.load_icons();
        }
        app.load_larger_icons();
    });
}
