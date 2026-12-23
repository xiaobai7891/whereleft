//! Prints which terminal windows are open and in which folders, for comparing with reality.

use std::time::Instant;

use whereleft::overview::tiles;
use whereleft::win::{process::list_processes, window::terminal_windows};

fn main() {
    let start = Instant::now();
    let windows = terminal_windows(&[]);
    let procs = list_processes(&[]).expect("processes");
    let tiles = tiles(&windows, &procs);
    let elapsed = start.elapsed();
    for tile in &tiles {
        println!("{:x}\t{}\t{:?}", tile.id, tile.title, tile.dirs);
    }
    eprintln!("{} of {} windows in {} ms", tiles.len(), windows.len(), elapsed.as_millis());
}
