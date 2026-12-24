//! Prints what every running session is doing, whenever that changes, for comparing with reality.

use std::time::Duration;

use whereleft::watch::Watch;

fn main() {
    let seconds = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(2);
    let _watch = Watch::start(vec![], |sessions| {
        for session in &sessions {
            println!("{:?}\t{}\t{:?}\t{}", session.agent, session.proc.pid, session.state, session.since_ms);
        }
        println!("--");
    });
    std::thread::sleep(Duration::from_secs(seconds));
}
