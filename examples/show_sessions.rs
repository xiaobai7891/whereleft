//! Prints what every running session is doing, whenever that changes, for comparing with reality.

use std::time::Duration;

use whereleft::agents::Session;
use whereleft::watch::Watch;

fn main() {
    let seconds = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(2);
    // the identifiers of the accounts of isolated terminals come after that
    let accounts = std::env::args().skip(2).collect();
    let _watch = Watch::start(vec![], accounts, |sessions| {
        for session in &sessions {
            let Session { agent, proc, state, since_ms, cwd, .. } = session;
            println!("{agent:?}\t{}\t{state:?}\t{since_ms}\t{}", proc.pid, cwd.display());
        }
        println!("--");
    });
    std::thread::sleep(Duration::from_secs(seconds));
}
