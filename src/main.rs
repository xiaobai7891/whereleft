#![windows_subsystem = "windows"]

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

use whereleft::args::Args;
use whereleft::isolating;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [isolating::TASK, task] = args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        std::process::exit(isolating::run_task(task));
    }
    if let Err(error) = whereleft::ui::app::run(Args::parse(args)) {
        unsafe { MessageBoxW(None, &HSTRING::from(error.to_string()), w!("whereleft"), MB_ICONERROR) };
        std::process::exit(1);
    }
}
