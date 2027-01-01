//! Probe 8: which crashes leave a report, and whether it holds a piece of the marker.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::chain::{LONG, Stderr, Waiting, command, confined, random, run_with};
use super::left::{ProbeCopy, all, delete, file_name, pid_of, sweep};
use super::report::{Hit, holders, prove, search, thread_state};

/// 64 letters and digits, new each time.
fn marker() -> Vec<u8> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    random(64)
        .into_iter()
        .map(|b| LETTERS[usize::from(b) % LETTERS.len()])
        .collect()
}

/// Core files seen. One holds a worker's whole memory, so any of them fails the probe.
static CORE_FILES: AtomicUsize = AtomicUsize::new(0);

/// The report of `name` with `pid`, once it is whole. It is deleted, being the job's own,
/// and so is a core file of `pid`, which is counted.
fn report_of(name: &str, pid: u32, wait: Duration) -> Option<String> {
    let until = Instant::now() + wait;
    loop {
        let paths = all();
        // Before any report is returned.
        for path in &paths {
            let file = file_name(path);
            if file == format!("core.{pid}") {
                println!("STOP: probe8 a core file was left: {file}");
                CORE_FILES.fetch_add(1, Ordering::Relaxed);
                delete(path);
            }
        }
        for path in paths {
            let file = file_name(&path);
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

/// Who crashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum As {
    /// Unconfined, the control.
    Control,
    /// As a worker: confined, its limits set, the `exec` failed and stderr broken.
    Worker,
    /// The same with a stderr that can be read, which shows what the broken one does.
    WorkerWithStderr,
}

/// One crash of a fresh copy with a fresh marker.
struct Crash {
    marker: Vec<u8>,
    report: Option<String>,
    /// The signal it ended by, if it got as far as the crash: a kill at the time limit,
    /// or a death while loading, is not the crash that was asked for.
    signal: Option<i32>,
}

fn crash(how: &str, arm: As) -> Crash {
    let (copy, marker) = (ProbeCopy::new("sp8"), marker());
    let mut args = vec!["mac"];
    match arm {
        As::Control => {}
        As::Worker => args.extend(["worker=yes", "limits=all"]),
        As::WorkerWithStderr => args.extend(["worker=exec", "limits=all"]),
    }
    args.extend(["crash", how]);
    let profile = (arm != As::Control).then(confined);
    let stderr = if arm == As::Worker {
        Stderr::Broken
    } else {
        Stderr::Read
    };
    let out = run_with(command(profile, &copy.0, &args), &marker, LONG, stderr);
    let report = report_of(copy.name(), out.pid, Duration::from_secs(60));
    println!(
        "RESULT: probe8 {how} {arm:?}: exit {:?} signal {:?} report={}",
        out.code,
        out.signal,
        report.is_some()
    );
    let said = match (arm, how) {
        // Its stderr cannot be read.
        (As::Worker, _) => true,
        (_, "alloc") => out.stderr.contains("memory allocation of"),
        _ => out.stderr.contains("has overflowed its stack"),
    };
    let crashed = out.stdout.lines().any(|l| l == "crashing") && said;
    if !crashed {
        println!("RESULT: probe8 it did not end as asked: {}", out.line());
    }
    Crash {
        marker,
        report,
        signal: out.signal.filter(|_| crashed),
    }
}

/// Ends a program that computes with the marker, from outside. Also the signal it ended
/// by.
fn end_from_outside(confine: bool) -> (Vec<u8>, Option<String>, Option<i32>) {
    let (copy, marker) = (ProbeCopy::new("sp8"), marker());
    let mut args = vec!["mac"];
    if confine {
        args.extend(["worker=yes", "limits=all"]);
    } else {
        // It loops; if the job loses it, it ends by itself.
        args.extend(["limits=cpu", "cpu=60"]);
    }
    args.extend(["crash", "loop"]);
    let profile = confine.then(confined);
    let stderr = if confine {
        Stderr::Broken
    } else {
        Stderr::Read
    };
    let waiting = Waiting::start_with(command(profile, &copy.0, &args), &marker, stderr);
    let (report, signal) = match waiting {
        Ok(mut waiting) => {
            thread::sleep(Duration::from_millis(200));
            let pid = waiting.0.id();
            let signal = waiting.end_by("SEGV");
            println!(
                "RESULT: probe8 the looping program ended by signal {signal:?} (SIGSEGV is 11)"
            );
            (report_of(copy.name(), pid, Duration::from_secs(60)), signal)
        }
        Err(e) => {
            println!("RESULT: probe8 the program to be ended did not get ready: {e}");
            (None, None)
        }
    };
    (marker, report, signal)
}

const FAULT_RUNS: usize = 10;

const SIGABRT: i32 = 6;
const SIGSEGV: i32 = 11;
const SIGPIPE: i32 = 13;

fn show(hits: &[Hit]) -> String {
    hits.iter()
        .map(|h| format!("{} bytes in {}", h.len, h.field))
        .collect::<Vec<_>>()
        .join("; ")
}

/// For the figure the owner is given: a report that lists vector registers could hold
/// more of a document than the general ones. Names and lengths, never a value.
fn fields(report: &str, marker: &[u8]) {
    match thread_state(report) {
        Some(fields) => {
            for field in fields {
                println!("RESULT: probe8 memory fault, under threadState: {field}");
            }
        }
        None => println!("RESULT: probe8 memory fault: no threadState of a crashed thread"),
    }
    println!(
        "RESULT: probe8 memory fault, other fields that hold a piece: {:?}",
        holders(report, marker)
    );
}

pub fn crash_reports() {
    let mut failures = Vec::new();

    // The search, for real: a register of a real report must show the marker.
    let mut shown = false;
    for attempt in 1..=10 {
        let (marker, report, _) = end_from_outside(false);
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
        let control = crash(how, As::Control);
        let Some(first) = control.report else {
            failures.push(format!("{how}: the control before left no report"));
            continue;
        };
        if control.signal != Some(SIGABRT) {
            failures.push(format!("{how}: the control ended by {:?}", control.signal));
            continue;
        }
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
            let confined = crash(how, As::Worker);
            if confined.signal != Some(SIGPIPE) {
                println!("STOP: probe8 {how}: a worker's crash did not end by SIGPIPE");
                failures.push(format!(
                    "{how} {run}: the worker ended by {:?}",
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
                let next = crash(how, As::Worker);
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

        if crash(how, As::Control).report.is_none() {
            failures.push(format!(
                "{how}: the control after left no report, so \"no report\" does not count"
            ));
        }
        println!("RESULT: probe8 {how}: {reports} of 5 workers left a report");

        // With the reading end open it must abort and leave a report, or the broken pipe
        // is not what made the difference.
        let open = crash(how, As::WorkerWithStderr);
        if open.signal != Some(SIGABRT) || open.report.is_none() {
            failures.push(format!(
                "{how}: with stderr open the worker ended by {:?}, report={}",
                open.signal,
                open.report.is_some()
            ));
        }
    }

    // For the owner's decision on a memory fault. No verdict on what the reports hold,
    // but the figures count only if all ten runs ended by SIGSEGV, and a report still
    // comes after them: macOS may stop writing reports part way.
    let (mut faults, mut reports, mut holding) = (0, 0, 0);
    for run in 1..=FAULT_RUNS {
        let (marker, report, signal) = end_from_outside(true);
        if signal != Some(SIGSEGV) {
            println!("RESULT: probe8 memory fault {run}: ended by {signal:?}, not counted");
            continue;
        }
        faults += 1;
        let Some(report) = report else {
            println!("RESULT: probe8 memory fault {run}: no report");
            continue;
        };
        reports += 1;
        if reports == 1 {
            fields(&report, &marker);
        }
        let hits = search(&report, &marker);
        holding += usize::from(!hits.is_empty());
        println!("RESULT: probe8 memory fault {run}: {}", show(&hits));
    }
    println!(
        "RESULT: probe8 memory fault: of {faults} runs ended by SIGSEGV, {reports} left a report, {holding} of them hold a piece"
    );
    if faults != FAULT_RUNS {
        failures.push(format!(
            "memory fault: {faults} of {FAULT_RUNS} runs ended by SIGSEGV"
        ));
    }
    let (_, after, signal) = end_from_outside(false);
    println!(
        "RESULT: probe8 memory fault, the control after: signal {signal:?} report={}",
        after.is_some()
    );
    if signal != Some(SIGSEGV) || after.is_none() {
        failures.push("memory fault: the control after left no report".to_owned());
    }

    // Every copy has a name of its own, so what still carries one of them is a report
    // that came late or could not be read, and "no report" was not so.
    let left = sweep("sp8-", &[]);
    if left > 0 {
        println!("STOP: probe8 {left} reports came late or could not be read");
        failures.push(format!("{left} reports were not read"));
    }
    let cores = CORE_FILES.load(Ordering::Relaxed);
    if cores > 0 {
        failures.push(format!("{cores} core files were left"));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
