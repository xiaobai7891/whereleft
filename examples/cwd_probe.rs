//! Writes the folder it was started in to the file given as its argument, then stays for the given seconds.
//! Used by `tests/launch_dirs.rs`.

use std::time::Duration;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let out = args.next().expect("output file");
    let stay = args.next().and_then(|s| s.to_str()?.parse().ok()).unwrap_or(0);
    let dir = std::env::current_dir().expect("current folder");
    std::fs::write(out, dir.to_string_lossy().as_bytes()).expect("write result");
    // let go of the folder so that the test can delete it
    std::env::set_current_dir(std::env::temp_dir()).expect("leave folder");
    std::thread::sleep(Duration::from_secs(stay));
}
