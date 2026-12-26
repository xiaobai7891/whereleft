//! The console of the terminal this was started in. A program with windows has none until it joins that of the
//! program that started it.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO,
    DISABLE_NEWLINE_AUTO_RETURN, ENABLE_EXTENDED_FLAGS, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    ENABLE_WRAP_AT_EOL_OUTPUT, FOCUS_EVENT, FreeConsole, GetConsoleMode, GetConsoleScreenBufferInfo,
    INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, SetConsoleMode, SetConsoleOutputCP, WINDOW_BUFFER_SIZE_EVENT,
};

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
