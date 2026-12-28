//! The two colour sets. One accent colour, used only for selection marks, ticks, the main button and focus.

use crate::config::ThemeChoice;

/// `0xRRGGBB`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u32);

pub const WHITE: Rgb = Rgb(0xffffff);

#[derive(Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub bg: Rgb,
    pub rail: Rgb,
    pub hover: Rgb,
    pub selected: Rgb,
    pub line: Rgb,
    pub field: Rgb,
    pub edge: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    /// The part of a name that was looked for.
    pub found: Rgb,
    pub bad: Rgb,
    /// Somebody is waiting for the user.
    pub wait: Rgb,
}

pub static DARK: Theme = Theme {
    dark: true,
    bg: Rgb(0x161618),
    rail: Rgb(0x1c1c1e),
    hover: Rgb(0x222225),
    selected: Rgb(0x2c2b30),
    line: Rgb(0x2c2c2e),
    field: Rgb(0x1f1f22),
    edge: Rgb(0x3a3a3f),
    text: Rgb(0xf2f2f4),
    muted: Rgb(0x92959b),
    accent: Rgb(0x1f74cc),
    found: Rgb(0x6db1f5),
    bad: Rgb(0xe0736a),
    wait: Rgb(0xe0a23c),
};

pub static LIGHT: Theme = Theme {
    dark: false,
    bg: Rgb(0xfbfbfc),
    rail: Rgb(0xf2f2f4),
    hover: Rgb(0xf0f1f3),
    selected: Rgb(0xe6e7ea),
    line: Rgb(0xe3e4e7),
    field: Rgb(0xffffff),
    edge: Rgb(0xcfd1d6),
    text: Rgb(0x1b1b1d),
    muted: Rgb(0x62656b),
    accent: Rgb(0x1a66b8),
    found: Rgb(0x1a66b8),
    bad: Rgb(0xb3372d),
    wait: Rgb(0x8f5a00),
};

pub fn pick(choice: ThemeChoice, system_is_dark: bool) -> &'static Theme {
    let dark = match choice {
        ThemeChoice::System => system_is_dark,
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
    };
    if dark { &DARK } else { &LIGHT }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG contrast ratio.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let luminance = |Rgb(c): Rgb| {
            let part = |shift: u32| {
                let v = (c >> shift & 255) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn text_is_readable_everywhere_it_appears() {
        for t in [&DARK, &LIGHT] {
            for background in [t.bg, t.hover, t.selected, t.field] {
                for color in [t.text, t.muted, t.wait, t.found] {
                    let ratio = contrast(color, background);
                    assert!(ratio >= 4.5, "{color:x?} on {background:x?}: {ratio:.2}");
                }
            }
            assert!(contrast(t.bad, t.bg) >= 4.5);
            assert!(contrast(WHITE, t.accent) >= 4.5);
        }
    }

    #[test]
    fn system_choice_follows_windows() {
        assert!(pick(ThemeChoice::System, true).dark && !pick(ThemeChoice::System, false).dark);
        assert!(pick(ThemeChoice::Dark, false).dark && !pick(ThemeChoice::Light, true).dark);
    }
}
