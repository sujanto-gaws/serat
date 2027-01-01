//! Probe 8: which crashes leave a report, and whether it holds a piece of the marker.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use super::chain::{LONG, Waiting, command, confined, random, run};
use super::left::{ProbeCopy, all, delete, file_name, pid_of};
use super::report::{Hit, prove, search};

/// 64 letters and digits, new each time.
fn marker() -> Vec<u8> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    random(64)
        .into_iter()
        .map(|b| LETTERS[usize::from(b) % LETTERS.len()])
        .collect()
}

/// The report of `name` with `pid`, or the core file of `pid`, once it is whole. It is
/// deleted, being the job's own.
fn report_of(name: &str, pid: u32, wait: Duration) -> Option<String> {
    let until = Instant::now() + wait;
    loop {
        for path in all() {
            let file = file_name(&path);
            if file == format!("core.{pid}") {
                println!("STOP: probe8 a core file was left: {}", path.display());
                delete(&path);
                continue;
            }
            if !file.starts_with(name) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            if pid_of(&text) == Some(pid) {
                delete(&path);
                return Some(text);
            }
        }
        if Instant::now() >= until {
            return None;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// One crash of a fresh copy with a fresh marker.
struct Crash {
    marker: Vec<u8>,
    report: Option<String>,
    /// The signal it ended by, if it ended as `how` says: a kill at the time limit, or
    /// a death while loading, is not the crash that was asked for.
    signal: Option<i32>,
}

fn crash(how: &str, confine: bool) -> Crash {
    let (copy, marker) = (ProbeCopy::new("sp8"), marker());
    let mut args = vec!["mac"];
    if confine {
        args.push("limits=all");
    }
    args.extend(["crash", how]);
    let profile = confine.then(confined);
    let out = run(command(profile, &copy.0, &args), &marker, LONG);
    let report = report_of(copy.name(), out.pid, Duration::from_secs(60));
    println!(
        "RESULT: probe8 {how} confined={confine}: exit {:?} signal {:?} report={}",
        out.code,
        out.signal,
        report.is_some()
    );
    let signal = out.signal.filter(|&signal| match how {
        "alloc" => signal == 6 && out.stderr.contains("memory allocation of"),
        _ => out.stderr.contains("has overflowed its stack"),
    });
    if signal.is_none() {
        println!("RESULT: probe8 it did not end as asked: {}", out.line());
    }
    Crash {
        marker,
        report,
        signal,
    }
}

/// Ends a program that computes with the marker, from outside.
fn end_from_outside(confine: bool) -> (Vec<u8>, Option<String>) {
    let (copy, marker) = (ProbeCopy::new("sp8"), marker());
    let mut args = vec!["mac"];
    if confine {
        args.push("limits=all");
    } else {
        // It loops; if the job loses it, it ends by itself.
        args.extend(["limits=cpu", "cpu=60"]);
    }
    args.extend(["crash", "loop"]);
    let profile = confine.then(confined);
    let waiting = Waiting::start(command(profile, &copy.0, &args), &marker);
    let report = match waiting {
        Ok(mut waiting) => {
            thread::sleep(Duration::from_millis(200));
            let pid = waiting.0.id();
            let signal = waiting.end_by("SEGV");
            println!(
                "RESULT: probe8 the looping program ended by signal {signal:?} (SIGSEGV is 11)"
            );
            report_of(copy.name(), pid, Duration::from_secs(60))
        }
        Err(e) => {
            println!("RESULT: probe8 the program to be ended did not get ready: {e}");
            None
        }
    };
    (marker, report)
}

fn show(hits: &[Hit]) -> String {
    hits.iter()
        .map(|h| format!("{} bytes in {}", h.len, h.field))
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn crash_reports() {
    let mut failures = Vec::new();

    // The search, for real: a register of a real report must show the marker.
    let mut shown = false;
    for attempt in 1..=10 {
        let (marker, report) = end_from_outside(false);
        let Some(report) = report else {
            println!("RESULT: probe8 SIGSEGV unconfined, try {attempt}: no report");
            assert!(
                attempt < 2,
                "probe 8: an unconfined crash leaves no report, so no run counts"
            );
            continue;
        };
        let hits = search(&report, &marker);
        println!(
            "RESULT: probe8 SIGSEGV unconfined, try {attempt}: {}",
            show(&hits)
        );
        if hits.iter().any(|h| h.field.starts_with("register")) {
            shown = true;
            break;
        }
    }
    if !shown {
        println!(
            "STOP: probe8 no register of a real report showed the marker: section 5 or the search is wrong"
        );
        failures.push("no real register hit".to_owned());
    }

    for how in ["alloc", "overflow"] {
        let control = crash(how, false);
        let Some(first) = control.report else {
            failures.push(format!("{how}: the control before left no report"));
            continue;
        };
        let Some(signal) = control.signal else {
            failures.push(format!("{how}: the control did not end as asked"));
            continue;
        };
        // On paper, on the control's own report if the marker is not in it already.
        match prove(&first, &self::marker()) {
            Ok(()) => println!("RESULT: probe8 {how}: the planted values are found"),
            Err(e) => failures.push(format!("{how}: the search: {e}")),
        }
        println!(
            "RESULT: probe8 {how} control holds: {}",
            show(&search(&first, &control.marker))
        );

        let mut reports = 0;
        for run in 1..=5 {
            let confined = crash(how, true);
            if confined.signal != Some(signal) {
                // No report of a program that did not crash so says nothing.
                failures.push(format!(
                    "{how} {run}: the confined program ended by {:?}, the control by {signal}",
                    confined.signal
                ));
            }
            let Some(report) = confined.report else {
                continue;
            };
            reports += 1;
            let hits = search(&report, &confined.marker);
            if hits.is_empty() {
                println!("RESULT: probe8 {how} {run}: a report without the marker");
                continue;
            }
            println!("RESULT: probe8 {how} {run}: a hit: {}", show(&hits));
            // Chance, or real: it must come back with a new marker.
            let again = (0..3).any(|_| {
                let next = crash(how, true);
                next.report
                    .is_some_and(|r| !search(&r, &next.marker).is_empty())
            });
            if again {
                println!("STOP: probe8 {how}: a report holds a piece of the marker");
                failures.push(format!("{how}: {}", show(&hits)));
            } else {
                println!("RESULT: probe8 {how} {run}: did not come back; no verdict");
            }
        }

        if crash(how, false).report.is_none() {
            failures.push(format!(
                "{how}: the control after left no report, so \"no report\" does not count"
            ));
        }
        println!("RESULT: probe8 {how}: {reports} of 5 confined runs left a report");
    }

    // For the owner's decision on a memory fault. No verdict.
    let mut holding = 0;
    let mut reports = 0;
    for run in 1..=10 {
        let (marker, report) = end_from_outside(true);
        let Some(report) = report else {
            println!("RESULT: probe8 memory fault {run}: no report");
            continue;
        };
        reports += 1;
        let hits = search(&report, &marker);
        holding += usize::from(!hits.is_empty());
        println!("RESULT: probe8 memory fault {run}: {}", show(&hits));
    }
    println!(
        "RESULT: probe8 memory fault: {reports} of 10 left a report, {holding} of them hold a piece"
    );
    assert!(failures.is_empty(), "{failures:#?}");
}
