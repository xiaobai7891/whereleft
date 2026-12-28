//! Keys that open the small search window from within any program.

use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// The number that Windows has for it.
    pub key: u16,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self { ctrl: true, alt: true, shift: false, win: false, key: b'F'.into() }
    }
}

const SPACE: u16 = 0x20;
const F1: u16 = 0x70;
const F24: u16 = 0x87;
const NAMES: [(u16, &str); 11] = [
    (SPACE, "Space"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2d, "Insert"),
    (0x2e, "Delete"),
];

/// Nothing for keys that are somewhere else on other keyboards, and for those that only make sense by themselves.
fn name_of(key: u16) -> Option<String> {
    let is_plain = |letter: &u8| letter.is_ascii_digit() || letter.is_ascii_uppercase();
    if let Some(letter) = u8::try_from(key).ok().filter(is_plain) {
        return Some(char::from(letter).into());
    }
    if (F1..=F24).contains(&key) {
        return Some(format!("F{}", key - F1 + 1));
    }
    NAMES.iter().find(|(known, _)| *known == key).map(|(_, name)| name.to_string())
}

impl Hotkey {
    /// Its last key can be used with others. Ctrl, Alt and the like are not such keys.
    pub fn is_known(&self) -> bool {
        name_of(self.key).is_some()
    }

    /// Whether it can be taken away from all other programs. Those with only one more key are often used by them.
    pub fn is_usable(&self) -> bool {
        let held = [self.ctrl, self.alt, self.shift, self.win].iter().filter(|held| **held).count();
        match self.key {
            F1..=F24 => held > 0,
            SPACE => held > usize::from(self.shift),
            key => name_of(key).is_some() && (self.win || held > 1),
        }
    }
}

impl Display for Hotkey {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let held = [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.win, "Win")];
        for (_, name) in held.into_iter().filter(|(is_held, _)| *is_held) {
            write!(f, "{name}+")?;
        }
        f.write_str(&name_of(self.key).unwrap_or_default())
    }
}

impl FromStr for Hotkey {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut hotkey = Self { ctrl: false, alt: false, shift: false, win: false, key: 0 };
        let mut parts = text.split('+').map(str::trim);
        let last = parts.next_back().unwrap_or_default();
        for part in parts {
            let held = match part.to_ascii_lowercase().as_str() {
                "ctrl" => &mut hotkey.ctrl,
                "alt" => &mut hotkey.alt,
                "shift" => &mut hotkey.shift,
                "win" => &mut hotkey.win,
                _ => return Err("not a key that can be held"),
            };
            *held = true;
        }
        let is_last = |key: &u16| name_of(*key).is_some_and(|name| name.eq_ignore_ascii_case(last));
        hotkey.key = (0..=F24).find(is_last).ok_or("not a key")?;
        if hotkey.is_usable() { Ok(hotkey) } else { Err("needs more keys") }
    }
}

impl TryFrom<String> for Hotkey {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Hotkey> for String {
    fn from(hotkey: Hotkey) -> Self {
        hotkey.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_read_the_way_it_is_written() {
        assert_eq!(Hotkey::default().to_string(), "Ctrl+Alt+F");
        for text in ["Ctrl+Alt+F", "Ctrl+Shift+0", "Alt+Space", "Win+Z", "Shift+F1", "Ctrl+Alt+Shift+Win+F24"]
        {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
        assert_eq!(" ctrl + alt+pagedown".parse::<Hotkey>().unwrap().to_string(), "Ctrl+Alt+PageDown");
        for key in 0..=0xff {
            let hotkey = Hotkey { key, ..Hotkey::default() };
            assert_eq!(hotkey.to_string().parse().ok(), hotkey.is_usable().then_some(hotkey), "{key}");
        }
    }

    #[test]
    fn what_other_programs_need_is_left_to_them() {
        for text in ["F", "Ctrl+C", "Alt+F", "Shift+A", "Delete", "Shift+Space", "Space", "F5", "Shift+Home"]
        {
            assert!(text.parse::<Hotkey>().is_err(), "{text}");
        }
        for text in ["", "+", "Ctrl+", "Ctrl+Alt", "Ctrl+Alt+", "Ctrl+Alt+F25", "Hyper+Alt+F", "Ctrl+Alt+Ä"]
        {
            assert!(text.parse::<Hotkey>().is_err(), "{text}");
        }
    }
}
