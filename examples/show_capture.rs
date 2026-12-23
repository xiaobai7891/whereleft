//! Prints what would be remembered right now, for comparing with reality.

use std::collections::HashSet;
use std::time::Instant;

use whereleft::capture::{Env, classify};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

fn main() {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
    let start = Instant::now();
    let raw = whereleft::win::capture().expect("capture");
    let items = classify(&raw, &mut HashSet::new(), &Env::current());
    let elapsed = start.elapsed();
    for item in &items {
        println!("{:?}\t{}\t{}", item.kind, item.name, item.path.display());
    }
    eprintln!("{} items from {} processes in {} ms", items.len(), raw.procs.len(), elapsed.as_millis());
}
