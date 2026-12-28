#![windows_subsystem = "windows"]

use std::process::exit;

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

use whereleft::args::Args;
use whereleft::content::pdf;
use whereleft::win::{shellmenu, volume};
use whereleft::{isolated, isolating, searching};

fn main() {
    // the name of a folder can have letters in it that no text has
    let args = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned());
    let args: Vec<String> = args.collect();
    // other things this program does than showing its window
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [isolating::TASK, task] => exit(isolating::run_task(task)),
        [shellmenu::TASK, what] => exit(shellmenu::run(what)),
        [volume::TASK, letters] => exit(volume::run_task(letters)),
        [isolated::OUTSIDE, account, shell] => exit(isolated::outside(account, shell)),
        [isolated::INSIDE, name] => exit(isolated::inside(name)),
        [pdf::READ] => exit(pdf::serve()),
        [searching::SEARCH, ..] => exit(searching::run(&args[1..])),
        _ => {}
    }
    if let Err(error) = whereleft::ui::app::run(Args::parse(args)) {
        unsafe { MessageBoxW(None, &HSTRING::from(error.to_string()), w!("whereleft"), MB_ICONERROR) };
        exit(1);
    }
}
