//! What one worker costs before it does any work: spawn, confinement, an empty input,
//! one line out, exit and reap. An input to NFR-PRF-09 (task #244), not its budget.
//!
//! ```text
//! cargo test --release -p serat-extract-worker --test spawn_cost -- --ignored --nocapture
//! ```
#![cfg(target_os = "linux")]

use std::fs::File;
use std::path::Path;
use std::time::Instant;

use serat_extract_worker::contract::Limits;
use serat_extract_worker::sandbox::run;

#[test]
#[ignore = "a measurement, run by hand with --release"]
fn spawn_cost() {
    let child = Path::new(env!("CARGO_BIN_EXE_serat-extract-spike"));
    for mode in ["read", "read-unconfined"] {
        let mut micros: Vec<u128> = (0..100)
            .map(|_| {
                let input = File::open("/dev/null").expect("/dev/null");
                let start = Instant::now();
                run(child, &[mode], input, &Limits::default()).expect("runs");
                start.elapsed().as_micros()
            })
            .collect();
        micros.sort_unstable();
        let load = std::fs::read_to_string("/proc/loadavg").expect("/proc/loadavg");
        println!("load average at the end of the run: {}", load.trim());
        println!(
            "{mode}: p50 {} us, p95 {} us, min {} us, max {} us",
            micros[49], micros[94], micros[0], micros[99]
        );
    }
}
