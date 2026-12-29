//! The console of the terminal this was started in. A program with windows has none until it joins that of the
//! program that started it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Globalization::WideCharToMultiByte;
use windows::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO,
    DISABLE_NEWLINE_AUTO_RETURN, ENABLE_EXTENDED_FLAGS, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    ENABLE_WRAP_AT_EOL_OUTPUT, FOCUS_EVENT, FreeConsole, GetConsoleMode, GetConsoleOutputCP,
    GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, STD_ERROR_HANDLE,
    STD_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, SetConsoleOutputCP, WINDOW_BUFFER_SIZE_EVENT,
    WriteConsoleW,
};
use windows::core::{BOOL, PCSTR};

use crate::relay::{Key, Size};

const UTF_8: u32 = 65001;

pub struct Console {
    input: File,
    output: File,
    modes: [CONSOLE_MODE; 2],
}

/// What happened since the last time.
#[derive(Default)]
pub struct Events {
    pub keys: Vec<Key>,
    pub is_resized: bool,
    /// Whether the terminal is in front now, if that has changed.
    pub is_focused: Option<bool>,
}

impl Console {
    /// Keys arrive as they are pressed, and what is written may contain sequences for colors and positions.
    pub fn join() -> io::Result<Self> {
        unsafe {
            let _ = FreeConsole();
            // or a window of our own
            AttachConsole(ATTACH_PARENT_PROCESS).or_else(|_| AllocConsole())?;
        }
        let open = |name| OpenOptions::new().read(true).write(true).open(name);
        let mut console =
            Self { input: open("CONIN$")?, output: open("CONOUT$")?, modes: [CONSOLE_MODE::default(); 2] };
        unsafe {
            GetConsoleMode(handle(&console.input), &mut console.modes[0])?;
            GetConsoleMode(handle(&console.output), &mut console.modes[1])?;
            SetConsoleMode(
                handle(&console.output),
                ENABLE_PROCESSED_OUTPUT
                    | ENABLE_WRAP_AT_EOL_OUTPUT
                    | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                    | DISABLE_NEWLINE_AUTO_RETURN,
            )?;
            SetConsoleOutputCP(UTF_8)?;
        }
        console.set_text(false)?;
        Ok(console)
    }

    /// Whether everything arrives as the text a terminal sends for it, instead of keys as such.
    pub fn set_text(&self, is_text: bool) -> io::Result<()> {
        let text = if is_text { ENABLE_VIRTUAL_TERMINAL_INPUT } else { CONSOLE_MODE::default() };
        let mode = ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS | text;
        Ok(unsafe { SetConsoleMode(handle(&self.input), mode) }?)
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.output).write_all(bytes)
    }

    fn info(&self) -> io::Result<CONSOLE_SCREEN_BUFFER_INFO> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        unsafe { GetConsoleScreenBufferInfo(handle(&self.output), &mut info) }?;
        Ok(info)
    }

    pub fn size(&self) -> io::Result<Size> {
        let window = self.info()?.srWindow;
        Ok((window.Right - window.Left + 1, window.Bottom - window.Top + 1))
    }

    /// Column and row within what can be seen.
    pub fn cursor(&self) -> io::Result<(i16, i16)> {
        let info = self.info()?;
        Ok((info.dwCursorPosition.X - info.srWindow.Left, info.dwCursorPosition.Y - info.srWindow.Top))
    }

    /// Waits until something happens.
    pub fn read(&self) -> io::Result<Events> {
        let mut records = [INPUT_RECORD::default(); 256];
        let mut count = 0;
        unsafe { ReadConsoleInputW(handle(&self.input), &mut records, &mut count) }?;
        let mut events = Events::default();
        for record in &records[..count as usize] {
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent };
                    events.keys.push(Key {
                        is_down: key.bKeyDown.as_bool(),
                        code: key.wVirtualKeyCode,
                        scan: key.wVirtualScanCode,
                        unit: unsafe { key.uChar.UnicodeChar },
                        state: key.dwControlKeyState,
                        repeat: key.wRepeatCount,
                    });
                }
                WINDOW_BUFFER_SIZE_EVENT => events.is_resized = true,
                FOCUS_EVENT => {
                    events.is_focused = Some(unsafe { record.Event.FocusEvent }.bSetFocus.as_bool())
                }
                _ => {}
            }
        }
        Ok(events)
    }

    pub fn leave(&self) {
        unsafe {
            let _ = SetConsoleMode(handle(&self.input), self.modes[0]);
            let _ = SetConsoleMode(handle(&self.output), self.modes[1]);
        }
    }
}

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

/// Writes lines to the console of the program that started this one, or to wherever it wants them.
pub struct Printer {
    out: File,
    is_console: bool,
    /// For everything else.
    code_page: u32,
    /// The beginning of a line.
    rest: Vec<u8>,
    /// Some letters do not exist in this encoding.
    pub has_lost: bool,
}

impl Printer {
    pub fn output(is_utf8: bool) -> Option<Self> {
        Self::open(STD_OUTPUT_HANDLE, is_utf8)
    }

    pub fn errors(is_utf8: bool) -> Option<Self> {
        Self::open(STD_ERROR_HANDLE, is_utf8)
    }

    fn open(which: STD_HANDLE, is_utf8: bool) -> Option<Self> {
        unsafe {
            // before the console is there and brings its own
            let given = GetStdHandle(which).ok().filter(|given| !given.is_invalid());
            let given = given.filter(|given| [FILE_TYPE_DISK, FILE_TYPE_PIPE].contains(&GetFileType(*given)));
            // it is there already if this is not the first one
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            let code_page = match GetConsoleOutputCP() {
                _ if is_utf8 => UTF_8,
                0 => UTF_8,
                code_page => code_page,
            };
            let out = match given {
                Some(given) => File::from_raw_handle(given.0),
                None => OpenOptions::new().read(true).write(true).open("CONOUT$").ok()?,
            };
            Some(Self { out, is_console: given.is_none(), code_page, rest: vec![], has_lost: false })
        }
    }

    fn print(&mut self, end: usize) -> io::Result<()> {
        let bytes: Vec<u8> = self.rest.drain(..end).collect();
        if !self.is_console && self.code_page == UTF_8 {
            return self.out.write_all(&bytes);
        }
        let text: Vec<u16> = String::from_utf8_lossy(&bytes).encode_utf16().collect();
        if !self.is_console {
            let (bytes, has_lost) = encoded(&text, self.code_page);
            self.has_lost |= has_lost;
            return self.out.write_all(&bytes);
        }
        for part in text.chunks(8_000) {
            unsafe { WriteConsoleW(handle(&self.out), part, None, None) }?;
        }
        Ok(())
    }
}

/// What cannot be written in this encoding becomes a question mark. The second value is whether that has happened.
fn encoded(text: &[u16], code_page: u32) -> (Vec<u8>, bool) {
    if text.is_empty() {
        return (vec![], false);
    }
    let mut has_lost = BOOL::default();
    // those that have all letters do not want to be asked
    let asked = (![UTF_8, 54_936].contains(&code_page)).then_some(&raw mut has_lost);
    unsafe {
        let length = WideCharToMultiByte(code_page, 0, text, None, PCSTR::null(), None);
        let mut bytes = vec![0; length as usize];
        if WideCharToMultiByte(code_page, 0, text, Some(&mut bytes), PCSTR::null(), asked) == 0 {
            // there are more that do not want to be asked
            WideCharToMultiByte(code_page, 0, text, Some(&mut bytes), PCSTR::null(), None);
        }
        (bytes, has_lost.as_bool())
    }
}

impl Write for Printer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        const MUCH: usize = 1 << 16;
        self.rest.extend_from_slice(bytes);
        if self.rest.len() > MUCH
            && let Some(end) = self.rest.iter().rposition(|byte| *byte == b'\n')
        {
            self.print(end + 1)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.print(self.rest.len())
    }
}

impl Drop for Printer {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek};

    use super::*;

    #[test]
    fn encodings_that_are_not_asked_are_written_too() {
        const UTF_7: u32 = 65_000;
        let text: Vec<u16> = "report.txt".encode_utf16().collect();
        for code_page in [UTF_7, 50_220, 52_936, 936, UTF_8] {
            assert_eq!(encoded(&text, code_page), (b"report.txt".to_vec(), false), "{code_page}");
        }
    }

    #[test]
    fn lines_arrive_in_the_encoding_that_is_wanted() {
        for (code_page, expected) in
            [(UTF_8, "订单 🎉\r\n".as_bytes().to_vec()), (936, vec![0xb6, 0xa9, 0xb5, 0xa5])]
        {
            let mut file = tempfile::tempfile().unwrap();
            let out = file.try_clone().unwrap();
            let mut printer = Printer { out, is_console: false, code_page, rest: vec![], has_lost: false };
            let line = "订单 🎉\r\n".as_bytes();
            // in the middle of a letter
            for part in [&line[..2], &line[2..]].into_iter().chain([line; 6_000]) {
                printer.write_all(part).unwrap();
            }
            printer.flush().unwrap();
            assert_eq!(printer.has_lost, code_page != UTF_8);
            drop(printer);
            let mut written = vec![];
            file.rewind().unwrap();
            file.read_to_end(&mut written).unwrap();
            assert!(written.starts_with(&expected), "{:?}", &written[..12]);
            assert_eq!(written.iter().filter(|byte| **byte == b'\n').count(), 6_001);
            assert!(written.len().is_multiple_of(6_001));
        }
    }
}
