//! Prints what a workspace could be made of, for comparing with reality.

use std::time::Instant;

use whereleft::win::{self, Com, window};

fn main() {
    let _com = Com::start();
    let start = Instant::now();
    let (windows, _) = win::windows(&[]).expect("processes");
    let elapsed = start.elapsed();
    for found in &windows {
        let place = window::place_of(found.id);
        let elsewhere = if window::is_on_this_desktop(found.id) { "" } else { "\ton another desktop" };
        println!("{:x}\t{:?} {:?}\t{place:?}{elsewhere}", found.id, found.item.kind, found.item.paths);
    }
    eprintln!("{} windows in {} ms", windows.len(), elapsed.as_millis());
}
