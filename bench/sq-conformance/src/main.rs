//! Prints the gate evidence table (p2-gate-protocol.md §2.1); exits non-zero if a
//! case fails. Owed cases do not fail the run.
//!
//! ```text
//! cargo run -p sq-conformance
//! ```

use std::process::ExitCode;

fn main() -> ExitCode {
    match sq_conformance::document().and_then(|text| sq_conformance::run_all(&text)) {
        Ok(report) => {
            println!("{}", report.markdown());
            if report.failures().is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(why) => {
            eprintln!("nothing ran: {why}");
            ExitCode::FAILURE
        }
    }
}
