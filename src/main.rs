#![windows_subsystem = "windows"]

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

fn main() {
    if let Err(error) = whereleft::ui::app::run(whereleft::args::Args::parse(std::env::args().skip(1))) {
        unsafe { MessageBoxW(None, &HSTRING::from(error.to_string()), w!("whereleft"), MB_ICONERROR) };
        std::process::exit(1);
    }
}
