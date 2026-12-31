//! Probe 8: which crashes leave a report, and whether it holds a piece of the marker.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use super::chain::{LONG, Waiting, command, confined, kill, random, run, spike, unique};
use super::report::{Hit, body, prove, search};

/// 64 letters and digits, new each time.
fn marker() -> Vec<u8> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    random(64)
        .into_iter()
        .map(|b| LETTERS[usize::from(b) % LETTERS.len()])
        .collect()
}

/// A copy of the test program under a name of its own, which is what its report is
/// named after. macOS may stop writing reports for one name.
struct Copy(PathBuf);

impl Copy {
    fn new() -> Self {
        let name = format!("sp8-{}", &unique()[..8]);
        // Beside the program that probe 0 starts, so that the profile holds for both.
        let path = spike().with_file_name(name);
        fs::copy(spike(), &path).expect("copy the test program");
        Self(path)
    }

    fn name(&self) -> &str {
        self.0.file_name().and_then(|n| n.to_str()).expect("a name")
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        drop(fs::remove_file(&self.0));
    }
}

fn folders() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").expect("HOME");
    vec![
        Path::new(&home).join("Library/Logs/DiagnosticReports"),
        PathBuf::from("/Library/Logs/DiagnosticReports"),
        PathBuf::from("/cores"),
    ]
}

fn files(folder: &Path, found: &mut BTreeSet<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, found);
        } else {
            found.insert(path);
        }
    }
}

/// The report of `name` with `pid`, or the core file of `pid`, once it is whole. It is
/// deleted, being the job's own.
fn report_of(name: &str, pid: u32, wait: Duration) -> Option<String> {
    let until = Instant::now() + wait;
    loop {
        let mut all = BTreeSet::new();
        for folder in folders() {
            files(&folder, &mut all);
        }
        for path in all {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let file = file.unwrap_or_default();
            if file == format!("core.{pid}") {
                println!("STOP: probe8 a core file was left: {}", path.display());
                drop(fs::remove_file(&path));
                continue;
            }
            if !file.starts_with(name) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let whole = body(&text).is_some_and(|b| b["pid"].as_u64() == Some(u64::from(pid)));
            if whole {
                if let Err(e) = fs::remove_file(&path) {
                    println!("RESULT: probe8 could not delete {}: {e}", path.display());
                }
                return Some(text);
            }
        }
        if Instant::now() >= until {
            return None;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// One crash of a fresh copy with a fresh marker, its report if one came, and whether it
/// did end by a signal.
fn crash(how: &str, confine: bool) -> (Vec<u8>, Option<String>, bool) {
    let (copy, marker) = (Copy::new(), marker());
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
    if out.signal.is_none() {
        println!("RESULT: probe8 it did not crash: {}", out.line());
    }
    (marker, report, out.signal.is_some())
}

/// Ends a program that computes with the marker, from outside.
fn end_from_outside(confine: bool) -> (Vec<u8>, Option<String>) {
    let (copy, marker) = (Copy::new(), marker());
    let mut args = vec!["mac"];
    if confine {
        args.push("limits=all");
    }
    args.extend(["crash", "loop"]);
    let profile = confine.then(confined);
    let waiting = Waiting::start(command(profile, &copy.0, &args), &marker);
    let report = match waiting {
        Ok(mut waiting) => {
            thread::sleep(Duration::from_millis(200));
            let pid = waiting.0.id();
            kill("SEGV", pid);
            drop(waiting.0.wait());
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
        let (marker, first, _) = crash(how, false);
        let Some(first) = first else {
            failures.push(format!("{how}: the control before left no report"));
            continue;
        };
        // On paper, on the control's own report if the marker is not in it already.
        let other = self::marker();
        match prove(&first, &other) {
            Ok(()) => println!("RESULT: probe8 {how}: the planted values are found"),
            Err(e) => failures.push(format!("{how}: the search: {e}")),
        }
        println!(
            "RESULT: probe8 {how} control holds: {}",
            show(&search(&first, &marker))
        );

        let mut reports = 0;
        for run in 1..=5 {
            let (marker, report, crashed) = crash(how, true);
            if !crashed {
                // No report of a program that did not crash says nothing.
                failures.push(format!("{how} {run}: the confined program did not crash"));
            }
            let Some(report) = report else { continue };
            reports += 1;
            let hits = search(&report, &marker);
            if hits.is_empty() {
                println!("RESULT: probe8 {how} {run}: a report without the marker");
                continue;
            }
            println!("RESULT: probe8 {how} {run}: a hit: {}", show(&hits));
            // Chance, or real: it must come back with a new marker.
            let again = (0..3).any(|_| {
                let (marker, report, _) = crash(how, true);
                report.is_some_and(|r| !search(&r, &marker).is_empty())
            });
            if again {
                println!("STOP: probe8 {how}: a report holds a piece of the marker");
                failures.push(format!("{how}: {}", show(&hits)));
            } else {
                println!("RESULT: probe8 {how} {run}: did not come back; no verdict");
            }
        }

        if crash(how, false).1.is_none() {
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
