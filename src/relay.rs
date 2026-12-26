//! What goes back and forth between the console a terminal shows and the one an isolated shell runs in: keys in
//! one direction, everything on the screen in the other.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The first line from outside. Those that follow are a `Size` each.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub dir: PathBuf,
    /// The folder is the whole of this drive in there.
    pub drive: Option<char>,
    /// Identifiers: of the project, and of the account and its group.
    pub project: String,
    pub account: String,
    pub group: String,
    /// The user, who may still look after the programs in there.
    pub user: String,
    /// `Environment::shows_windows`
    pub shows_windows: bool,
    /// Program and arguments.
    pub shell: Vec<String>,
    pub title: String,
    /// A later one takes the place of an earlier one with the same name.
    pub variables: Vec<(String, String)>,
    /// The region, such as `en-US`, and whether programs speak its language too.
    pub locale: String,
    pub speaks_it: bool,
    /// More folders to look for programs in.
    pub path: Vec<PathBuf>,
    pub size: Size,
    /// The program for the console it runs in, unless it is that of Windows.
    pub console: Option<PathBuf>,
}

/// Columns and rows.
pub type Size = (i16, i16);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Key {
    pub is_down: bool,
    pub code: u16,
    pub scan: u16,
    /// UTF-16. Zero for keys without a character.
    pub unit: u16,
    pub state: u32,
    pub repeat: u16,
}

const RIGHT_ALT: u32 = 0x1;
const LEFT_ALT: u32 = 0x2;
const CTRL: u32 = 0x4 | 0x8;
const SHIFT: u32 = 0x10;

const BACKSPACE: u16 = 0x08;
const TAB: u16 = 0x09;
const ALT: u16 = 0x12;
const SPACE: u16 = 0x20;
const DIGIT_2: u16 = 0x32;

/// Turns keys into what a terminal sends.
#[derive(Default)]
pub struct Keys {
    is_exact: bool,
    /// The first half of a character that needs two.
    half: Option<u16>,
}

impl Keys {
    /// `is_exact` when the other side understands keys the way Windows describes them.
    pub fn new(is_exact: bool) -> Self {
        Self { is_exact, half: None }
    }

    pub fn is_exact(&self) -> bool {
        self.is_exact
    }

    pub fn encode(&mut self, keys: &[Key]) -> Vec<u8> {
        let mut bytes = vec![];
        for key in keys {
            // what comes without a key is text: pasted, or an answer of the terminal
            if self.is_exact && key.code != 0 {
                let Key { is_down, code, scan, unit, state, repeat } = key;
                let down = u8::from(*is_down);
                bytes.extend(format!("\x1b[{code};{scan};{unit};{down};{state};{repeat}_").as_bytes());
                continue;
            }
            // a character entered by its number comes when Alt is let go
            if !key.is_down && (key.code != ALT || key.unit == 0) {
                continue;
            }
            for _ in 0..key.repeat.max(1) {
                match sequence(key) {
                    Some(sequence) => bytes.extend(sequence.as_bytes()),
                    None => self.character(key, &mut bytes),
                }
            }
        }
        bytes
    }

    fn character(&mut self, key: &Key, bytes: &mut Vec<u8>) {
        let is_nul = key.unit == 0;
        if is_nul && !(key.state & CTRL != 0 && [SPACE, DIGIT_2].contains(&key.code)) {
            return;
        }
        // together with Ctrl the right one is AltGr, which only chooses a character
        let is_alt = key.state & LEFT_ALT != 0 || key.state & (RIGHT_ALT | CTRL) == RIGHT_ALT;
        if is_alt && key.is_down && self.half.is_none() {
            bytes.push(b'\x1b');
        }
        let units = self.half.take().into_iter().chain([key.unit]);
        for character in char::decode_utf16(units) {
            match character {
                Ok(character) => bytes.extend(character.encode_utf8(&mut [0; 4]).as_bytes()),
                Err(half) if half.unpaired_surrogate() < 0xdc00 => {
                    self.half = Some(half.unpaired_surrogate())
                }
                Err(_) => {}
            }
        }
    }
}

/// For keys that are more than a character.
fn sequence(key: &Key) -> Option<String> {
    let has = |state: u32| u32::from(key.state & state != 0);
    let modifiers = 1 + has(SHIFT) + 2 * has(LEFT_ALT | RIGHT_ALT) + 4 * has(CTRL);
    let modified = if modifiers > 1 { format!(";{modifiers}") } else { String::new() };
    let letter = |letter: char| {
        let one = if modifiers > 1 { "1" } else { "" };
        format!("\x1b[{one}{modified}{letter}")
    };
    let number = |number: u8| format!("\x1b[{number}{modified}~");
    Some(match key.code {
        BACKSPACE => {
            let alt = if has(LEFT_ALT | RIGHT_ALT) == 1 { "\x1b" } else { "" };
            format!("{alt}{}", if has(CTRL) == 1 { '\x08' } else { '\x7f' })
        }
        TAB if has(SHIFT) == 1 => "\x1b[Z".into(),
        0x25 => letter('D'),
        0x26 => letter('A'),
        0x27 => letter('C'),
        0x28 => letter('B'),
        0x24 => letter('H'),
        0x23 => letter('F'),
        0x2d => number(2),
        0x2e => number(3),
        0x21 => number(5),
        0x22 => number(6),
        code @ 0x70..=0x73 => {
            let name = char::from(b'P' + (code - 0x70) as u8);
            if modifiers > 1 { letter(name) } else { format!("\x1bO{name}") }
        }
        code @ 0x74..=0x7b => number([15, 17, 18, 19, 20, 21, 23, 24][usize::from(code - 0x74)]),
        _ => return None,
    })
}

/// What comes from the inner console, on its way to the terminal. Adds a word to every title that programs give the
/// window, so that it can be told from others.
pub struct Screen {
    mark: String,
    /// The beginning of something that may become a title.
    held: Vec<u8>,
    /// The console wants to know where it begins. The terminal does not get to see the question: we would take its
    /// answer for a key.
    pub is_asking: bool,
    /// What programs have asked for: the mouse, and marks around text that is pasted.
    modes: Vec<u16>,
}

const ESC: u8 = 0x1b;
const BELL: u8 = 0x07;
const WHERE: &[u8] = b"\x1b[6n";
/// How a title begins, for all windows and for this one.
const TITLES: [&[u8]; 2] = [b"\x1b]0;", b"\x1b]2;"];
const TITLE_START: usize = 4;
/// How a program tells the terminal which folder it is in, for further tabs. Outside there is no such drive.
const FOLDER: &[u8] = b"\x1b]9;9;";
/// A title longer than this is something else.
const LONGEST: usize = 4096;
/// How a program switches something on or off.
const MODE: &[u8] = b"\x1b[?";
/// Clicks, clicks and moves in between, all moves, and pasted text.
const FOR_INPUT: [u16; 4] = [1000, 1002, 1003, 2004];

impl Screen {
    pub fn new(mark: &str) -> Self {
        Self { mark: mark.into(), held: vec![], is_asking: false, modes: vec![] }
    }

    /// Whether the program wants what the terminal sends instead of keys. Only there are the marks and the mouse.
    pub fn wants_text(&self) -> bool {
        !self.modes.is_empty()
    }

    fn switch(&mut self, numbers: &[u8], is_on: bool) {
        let numbers = numbers.split(|byte| *byte == b';').filter_map(|number| {
            let number = std::str::from_utf8(number).ok()?.parse().ok()?;
            FOR_INPUT.contains(&number).then_some(number)
        });
        for number in numbers {
            self.modes.retain(|mode| *mode != number);
            if is_on {
                self.modes.push(number);
            }
        }
    }

    pub fn pass(&mut self, bytes: &[u8]) -> Vec<u8> {
        let input = [std::mem::take(&mut self.held), bytes.to_vec()].concat();
        let mut output = Vec::with_capacity(input.len() + self.mark.len());
        let mut rest = input.as_slice();
        while let Some(start) = rest.iter().position(|byte| *byte == ESC) {
            output.extend(&rest[..start]);
            rest = &rest[start..];
            match sequence_at(rest) {
                Sequence::Other => {
                    output.push(ESC);
                    rest = &rest[1..];
                }
                Sequence::Where => {
                    self.is_asking = true;
                    rest = &rest[WHERE.len()..];
                }
                // without its beginning it is only text
                Sequence::Unfinished if rest.len() > LONGEST => rest = &rest[1..],
                Sequence::Unfinished => {
                    self.held = rest.to_vec();
                    return output;
                }
                Sequence::Mode(end) => {
                    self.switch(&rest[MODE.len()..end], rest[end] == b'h');
                    output.extend(&rest[..=end]);
                    rest = &rest[end + 1..];
                }
                Sequence::Title(end) => {
                    output.extend(&rest[..end]);
                    if end > TITLE_START && !rest[..end].ends_with(self.mark.as_bytes()) {
                        output.extend(self.mark.as_bytes());
                    }
                    rest = &rest[end..];
                    let length = end_length(rest);
                    output.extend(&rest[..length]);
                    rest = &rest[length..];
                }
                Sequence::Folder(end) => rest = &rest[end + end_length(&rest[end..])..],
            }
        }
        output.extend(rest);
        output
    }
}

/// The end of a text is one or two bytes that are not the start of anything.
fn end_length(end: &[u8]) -> usize {
    if end[0] == ESC { 2 } else { 1 }
}

enum Sequence {
    Other,
    Unfinished,
    Where,
    /// The numbers end here.
    Mode(usize),
    /// The text ends here.
    Title(usize),
    Folder(usize),
}

/// `bytes` begin with an escape character.
fn sequence_at(bytes: &[u8]) -> Sequence {
    let begins = |known: &[u8]| known.starts_with(bytes) && bytes.len() < known.len();
    if bytes.starts_with(WHERE) {
        return Sequence::Where;
    } else if bytes.starts_with(MODE) {
        let end = bytes[MODE.len()..].iter().position(|byte| !matches!(byte, b'0'..=b'9' | b';'));
        return match end.map(|end| end + MODE.len()) {
            None => Sequence::Unfinished,
            Some(end) if matches!(bytes[end], b'h' | b'l') => Sequence::Mode(end),
            Some(_) => Sequence::Other,
        };
    } else if [MODE, WHERE, FOLDER].into_iter().chain(TITLES).any(begins) {
        return Sequence::Unfinished;
    }
    let is_title = TITLES.iter().any(|title| bytes.starts_with(title));
    if !is_title && !bytes.starts_with(FOLDER) {
        return Sequence::Other;
    }
    let text = if is_title { Sequence::Title } else { Sequence::Folder };
    match bytes[TITLE_START..].iter().position(|byte| [ESC, BELL].contains(byte)).map(|i| i + TITLE_START) {
        None => Sequence::Unfinished,
        Some(end) if bytes[end] == BELL => text(end),
        Some(end) => match bytes.get(end + 1) {
            None => Sequence::Unfinished,
            Some(b'\\') => text(end),
            Some(_) => Sequence::Other,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u16, unit: u16, state: u32) -> Key {
        Key { is_down: true, code, scan: 0, unit, state, repeat: 1 }
    }

    fn encode(keys: &[Key]) -> String {
        String::from_utf8(Keys::default().encode(keys)).unwrap()
    }

    #[test]
    fn text_arrives_as_it_was_typed() {
        let keys: Vec<Key> = "aé中😀".encode_utf16().map(|unit| key(0, unit, 0)).collect();
        assert_eq!(encode(&keys), "aé中😀");
        // the halves of a character may come one at a time
        let mut encoder = Keys::default();
        let parts: Vec<Vec<u8>> = keys.iter().map(|key| encoder.encode(&[*key])).collect();
        assert_eq!(parts.concat(), "aé中😀".as_bytes());
        assert_eq!(encode(&[key(0, 0xdc00, 0), key(0x41, 'a' as u16, 0)]), "a");
    }

    #[test]
    fn letting_go_of_a_key_is_nothing_except_for_a_number() {
        let up = |code, unit| Key { is_down: false, ..key(code, unit, 0) };
        assert_eq!(encode(&[key(0x41, 'a' as u16, 0), up(0x41, 'a' as u16), up(ALT, 0)]), "a");
        assert_eq!(encode(&[up(ALT, 'é' as u16)]), "é");
        assert_eq!(encode(&[Key { repeat: 3, ..key(0x41, 'a' as u16, 0) }]), "aaa");
    }

    #[test]
    fn special_keys_have_their_sequences() {
        for (code, state, expected) in [
            (0x26, 0, "\x1b[A"),
            (0x25, CTRL, "\x1b[1;5D"),
            (0x27, SHIFT | LEFT_ALT, "\x1b[1;4C"),
            (0x24, 0, "\x1b[H"),
            (0x2e, 0, "\x1b[3~"),
            (0x2e, SHIFT, "\x1b[3;2~"),
            (0x70, 0, "\x1bOP"),
            (0x73, SHIFT, "\x1b[1;2S"),
            (0x74, 0, "\x1b[15~"),
            (0x7b, CTRL, "\x1b[24;5~"),
            (TAB, SHIFT, "\x1b[Z"),
            (BACKSPACE, 0, "\x7f"),
            (BACKSPACE, CTRL, "\x08"),
            (BACKSPACE, LEFT_ALT, "\x1b\x7f"),
            (0x10, SHIFT, ""),
            (0x5b, 0, ""),
        ] {
            assert_eq!(encode(&[key(code, 0, state)]), expected, "{code:x} {state:x}");
        }
    }

    #[test]
    fn characters_keep_what_is_held_down_with_them() {
        let letter = |unit: char, state| encode(&[key(0x43, unit as u16, state)]);
        assert_eq!(letter('\x03', CTRL), "\x03");
        assert_eq!(letter('c', LEFT_ALT), "\x1bc");
        assert_eq!(letter('c', RIGHT_ALT), "\x1bc");
        assert_eq!(letter('\x03', CTRL | LEFT_ALT), "\x1b\x03");
        // AltGr
        assert_eq!(letter('€', 0x8 | RIGHT_ALT), "€");
        assert_eq!(encode(&[key(TAB, 9, 0), key(0x0d, 13, 0), key(0x1b, 27, 0)]), "\t\r\x1b");
        assert_eq!(encode(&[key(SPACE, 0, CTRL)]), "\0");
        assert_eq!(encode(&[key(0x11, 0, CTRL)]), "");
    }

    #[test]
    fn keys_can_be_passed_on_as_they_are() {
        let mut keys = Keys::new(true);
        let enter = Key { is_down: true, code: 13, scan: 28, unit: 13, state: SHIFT, repeat: 1 };
        assert_eq!(keys.encode(&[enter]), b"\x1b[13;28;13;1;16;1_");
        let up = Key { is_down: false, ..enter };
        assert_eq!(keys.encode(&[up]), b"\x1b[13;28;13;0;16;1_");
        let text: Vec<Key> = "\x1b[200~😀".encode_utf16().map(|unit| key(0, unit, 0)).collect();
        assert_eq!(keys.encode(&text), "\x1b[200~😀".as_bytes());
    }

    #[test]
    fn titles_are_marked_and_everything_else_passes() {
        let text = "\x1b[2J中\x1b]0;app\x07x\x1b]2;b\x1b\\y\x1b]8;;http://x\x07z\x1b[0m\x1b]0;\x07";
        let marked = "\x1b[2J中\x1b]0;app (i)\x07x\x1b]2;b (i)\x1b\\y\x1b]8;;http://x\x07z\x1b[0m\x1b]0;\x07";
        assert_eq!(Screen::new(" (i)").pass(text.as_bytes()), marked.as_bytes());
        // wherever it is cut
        for i in 0..text.len() {
            let mut screen = Screen::new(" (i)");
            let parts = [screen.pass(&text.as_bytes()[..i]), screen.pass(&text.as_bytes()[i..])].concat();
            assert_eq!(parts, marked.as_bytes(), "{i}");
        }
        let mut screen = Screen::new(" (i)");
        assert_eq!(screen.pass(marked.as_bytes()), marked.as_bytes());
    }

    #[test]
    fn it_is_known_who_wants_the_mouse() {
        let mut screen = Screen::new("!");
        let mut pass = |text: &str| {
            assert_eq!(screen.pass(text.as_bytes()), text.as_bytes());
            screen.wants_text()
        };
        assert!(!pass("\x1b[?25l\x1b[?1004h\x1b[?9001h"));
        assert!(pass("\x1b[?2004h"));
        assert!(pass("\x1b[?1003;1006h\x1b[?2004l"));
        assert!(pass("\x1b[?1000l\x1b[?1003$p"));
        assert!(!pass("\x1b[?1003;1006l"));
        // in two pieces
        assert_eq!(screen.pass(b"a\x1b[?20"), b"a");
        assert_eq!(screen.pass(b"04hb"), b"\x1b[?2004hb");
        assert!(screen.wants_text());
    }

    #[test]
    fn the_question_where_it_begins_is_for_us() {
        let mut screen = Screen::new("!");
        assert_eq!(screen.pass(b"a\x1b[6"), b"a");
        assert!(!screen.is_asking);
        assert_eq!(screen.pass(b"nb\x1b[6;1H"), b"b\x1b[6;1H");
        assert!(screen.is_asking);
    }

    #[test]
    fn folders_of_the_environment_mean_nothing_outside() {
        let text = "a\x1b]9;9;W:\\src\x07b\x1b]9;9;\"W:\\\"\x1b\\c\x1b]9;4;1;50\x07";
        for i in 0..text.len() {
            let mut screen = Screen::new("!");
            let parts = [screen.pass(&text.as_bytes()[..i]), screen.pass(&text.as_bytes()[i..])].concat();
            assert_eq!(parts, b"abc\x1b]9;4;1;50\x07", "{i}");
        }
    }

    #[test]
    fn a_title_without_an_end_is_not_held_for_ever() {
        let mut screen = Screen::new("!");
        assert!(screen.pass(b"\x1b]0;abc").is_empty());
        let rest = vec![b'x'; LONGEST];
        assert_eq!(screen.pass(&rest), [b"]0;abc".to_vec(), rest].concat());
        assert_eq!(screen.pass(b"\x1b]0;a\x1b[0m"), b"\x1b]0;a\x1b[0m");
    }
}
