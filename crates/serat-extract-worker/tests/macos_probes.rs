//! The probes of ADR-0024 Amendment 10 section 7 (task #445; NFR-SEC-03), run by the
//! dispatch-only job `macos-machine-checks` with `--ignored`. They write into the home
//! folder, cause crashes and use the pasteboard, so no ordinary `cargo test` runs them.
//! Every line that carries evidence starts with `RESULT:`; a stop condition of the
//! amendment's brief also prints `STOP:`.
//!
//! Probe 14 is the top folder. Probe 5 is the arms of probes 1, 3, 4 and 13. Probe 10 here is its lines only, judged
//! by start, a 1 MiB allocation and a deliberate abort: probe 11 does not exist yet.
//!
//! Probe 12 replaces what is on the clipboard and does not put it back.
#![cfg(target_os = "macos")]

#[path = "macos/chain.rs"]
mod chain;
#[path = "macos/crashes.rs"]
mod crashes;
#[path = "macos/left.rs"]
mod left;
#[path = "macos/lines.rs"]
mod lines;
#[path = "macos/refusals.rs"]
mod refusals;
#[path = "macos/report.rs"]
mod report;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chain::{
    DRAFT, LONG, Stderr, Waiting, bounded, command, command_after, confined, plain_step, profile,
    run, run_with, spike, starts, unclosed,
};
use left::{Swept, sweep};
use lines::without_each;
use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
use serat_extract_worker::contract::Limits;

#[test]
#[ignore = "macos-machine-checks"]
fn p00_the_draft_profile_starts_a_rust_program() {
    bounded("probe0", minutes(10), probe0);
}

fn probe0() {
    let found = profile();
    match found.form {
        Some(form) => println!("RESULT: probe0 starts with form {form} of the line for `/`"),
        None => {
            println!("STOP: probe0 no form of the line for `/` starts the program");
            // What the system says it denied.
            let loud = DRAFT.replace("(deny default (with no-log))", "(deny default)");
            println!("RESULT: probe0 loud: {:?}", starts(&loud));
            let mut log = Command::new("/usr/bin/log");
            log.args(["show", "--last", "1m", "--style", "compact", "--predicate"])
                .arg("sender == \"Sandbox\"");
            let log = run(log, b"", LONG);
            let lines: Vec<&str> = log.stdout.lines().filter(|l| l.contains("spike")).collect();
            for line in &lines[lines.len().saturating_sub(30)..] {
                println!("RESULT: probe0 log: {line}");
            }
        }
    }
    if found.form != Some(1) {
        // Each start that was refused may have left a report.
        sweep("serat-extract-spike", &[]);
    }
    assert!(found.form.is_some(), "the draft does not start a program");
    if found.form != Some(1) {
        println!("::warning::probe0 needed a wider line for `/` than worker.sb has");
    }
    // The other probes run under the form found; the job fails all the same.
    assert_eq!(found.form, Some(1), "not the line that worker.sb has");
}

#[test]
#[ignore = "macos-machine-checks"]
fn p01_network() {
    bounded("probe1", minutes(8), probe1);
}

fn probe1() {
    refusals::network();
}

#[test]
#[ignore = "macos-machine-checks"]
fn p02_network_through_another_program() {
    bounded("probe2", minutes(3), probe2);
}

fn probe2() {
    refusals::curl();
}

#[test]
#[ignore = "macos-machine-checks"]
fn p03_files() {
    bounded("probe3", minutes(10), probe3);
}

fn probe3() {
    refusals::files();
}

#[test]
#[ignore = "macos-machine-checks"]
fn p04_programs_and_the_duplicate() {
    bounded("probe4", minutes(5), probe4);
}

fn probe4() {
    refusals::programs();
}

const fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

#[test]
#[ignore = "macos-machine-checks"]
fn p14_the_top_folder() {
    bounded("probe14", minutes(10), probe14);
}

fn probe14() {
    let form = profile()
        .form
        .expect("probe 14: no profile starts the program");
    refusals::top_folder(form);
}

// ---- 6: memory ----

struct Measured {
    given: Option<u64>,
    footprint: Option<u64>,
    signal: Option<i32>,
    code: Option<i32>,
    stderr: String,
    stdout: String,
}

/// Under `/usr/bin/time -l`, confined with the limits or not at all.
fn measured(left: &mut Swept, confine: bool, op: &[&str]) -> Measured {
    let mut args = vec!["mac"];
    if confine {
        args.push("limits=all");
    }
    args.extend_from_slice(op);
    let inner = command(confine.then(confined), &left.copy.0, &args);
    let mut timed = Command::new("/usr/bin/time");
    timed
        .arg("-l")
        .arg(inner.get_program())
        .args(inner.get_args());
    timed.env_clear();
    let out = run(timed, b"", Duration::from_secs(300));
    let first = |line: &str| line.split_whitespace().next()?.parse().ok();
    left.timers.push(out.pid);
    let answered = ["given ", "answer "]
        .iter()
        .any(|start| out.stdout.lines().any(|l| l.starts_with(start)));
    if !answered {
        let said = before_time(&out.stderr);
        println!(
            "RESULT: probe6 {op:?} confined={confine} ended without an answer: exit {:?} signal {:?}, it wrote {said:?}",
            out.code, out.signal
        );
        // The ordinary form is meant to end so. Anything else comes back to the
        // architect, unless it is Rust's message about a failed allocation.
        if confine && op.get(1) != Some(&"ordinary") && !said.contains("memory allocation of") {
            println!("STOP: probe6 ended otherwise than by a failed allocation");
        }
    }
    Measured {
        given: out
            .stdout
            .lines()
            .find_map(|l| l.strip_prefix("given ")?.parse().ok()),
        footprint: out
            .stderr
            .lines()
            .find(|l| l.trim_end().ends_with("peak memory footprint"))
            .and_then(first),
        signal: out.signal,
        code: out.code,
        stderr: out.stderr,
        stdout: out.stdout,
    }
}

#[test]
#[ignore = "macos-machine-checks"]
fn p06_memory() {
    bounded("probe6", minutes(15), probe6);
}

fn probe6() {
    let limit = Limits::default().memory_bytes;
    let allowed = limit + (512 << 20);
    let ceiling = 2u64 << 30;
    let mut failures = Vec::new();
    let mut left = Swept::new("sp6");
    let mut check = |line: String, pass: bool| {
        println!(
            "RESULT: probe6 {line}: {}",
            if pass { "PASS" } else { "FAIL" }
        );
        if !pass {
            failures.push(line);
        }
    };

    for (what, size, given) in [
        ("a block of half the limit", limit / 2, true),
        ("a block of the limit and 64 MiB", limit + (64 << 20), false),
    ] {
        let size = size.to_string();
        let out = measured(&mut left, true, &["block", &size]);
        let said = out.stdout.trim().to_owned();
        let pass = if given {
            said == "answer ok"
        } else {
            said.starts_with("answer errno")
        };
        check(format!("{what}: {said:?}"), pass);
        check(
            format!("control, {what}"),
            measured(&mut left, false, &["block", &size]).stdout.trim() == "answer ok",
        );
    }

    for size in [200u64, 4 << 10, 64 << 10, 1 << 20] {
        let (size, stop) = (size.to_string(), ceiling.to_string());
        let control = measured(&mut left, false, &["fill", "fallible", &size, &stop]);
        check(
            format!("control, {size} bytes: given {:?}", control.given),
            control.given.is_some_and(|g| g >= ceiling),
        );
        let out = measured(&mut left, true, &["fill", "fallible", &size, &stop]);
        let (given, footprint) = (out.given.unwrap_or(0), out.footprint.unwrap_or(0));
        let judged = given.max(footprint);
        check(
            format!(
                "{size} bytes, fallible: given {given}, peak footprint {footprint}, exit {:?} signal {:?}, at most {allowed}, it wrote {:?}",
                out.code,
                out.signal,
                before_time(&out.stderr)
            ),
            out.code == Some(0) && given > 0 && given < ceiling && judged <= allowed,
        );
        check(
            format!("{size} bytes: the footprint is at least 95 % of what was given"),
            footprint >= given / 100 * 95,
        );
        if judged > allowed {
            println!("STOP: probe6 passes 512 MiB of overshoot");
        }
    }

    for size in [200u64, 1 << 20] {
        let (size, stop) = (size.to_string(), ceiling.to_string());
        let control = measured(&mut left, false, &["fill", "ordinary", &size, &stop]);
        check(
            format!("control, {size} bytes, ordinary: given {:?}", control.given),
            control.given.is_some_and(|g| g >= ceiling),
        );
        let out = measured(&mut left, true, &["fill", "ordinary", &size, &stop]);
        let footprint = out.footprint.unwrap_or(0);
        let aborted = out.signal == Some(6) || out.code == Some(134);
        let said = out.stderr.contains("memory allocation of");
        check(
            format!(
                "{size} bytes, ordinary: exit {:?} signal {:?}, says so {said}, peak footprint {footprint}",
                out.code, out.signal
            ),
            aborted && said && footprint > 0 && footprint <= allowed,
        );
        if footprint > allowed {
            println!("STOP: probe6 passes 512 MiB of overshoot");
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// What the program wrote to stderr, without the figures of `/usr/bin/time`, which begin
/// with the line of the seconds.
fn before_time(stderr: &str) -> String {
    let lines = stderr.lines();
    let own = lines.take_while(|l| !(l.contains(" real ") && l.contains(" sys")));
    own.collect::<Vec<_>>().join(" | ")
}

// ---- 7b: the CPU limit ----

#[test]
#[ignore = "macos-machine-checks"]
fn p07b_the_cpu_limit_ends_a_worker() {
    bounded("probe7b", minutes(4), probe7b);
}

fn probe7b() {
    let control = Waiting::start(
        command(
            Some(confined()),
            &spike(),
            &["mac", "limits=cpu", "cpu=120", "spin"],
        ),
        b"",
    );
    let mut control = control.expect("the control starts");
    thread::sleep(Duration::from_secs(15));
    let alive = control.alive();
    drop(control);
    let args = ["mac", "limits=cpu", "cpu=5", "spin"];
    let out = run(command(Some(confined()), &spike(), &args), b"", LONG);
    println!("RESULT: probe7b control without the limit still running after 15 s: {alive}");
    println!(
        "RESULT: probe7b with a CPU limit of 5 s: signal {:?} (SIGXCPU is 24)",
        out.signal
    );
    assert!(alive && out.signal == Some(24), "probe 7b: {}", out.line());
}

#[test]
#[ignore = "macos-machine-checks"]
fn p08_crash_reports() {
    bounded("probe8", minutes(35), probe8);
}

fn probe8() {
    crashes::crash_reports();
}

// ---- 9: the chain and leaked descriptors ----

const EVERYTHING: &str = "(version 1)(allow default)";
const STARTS: usize = 1000;
/// Probe 9 hands on a descriptor deliberately, with this number or the next free one.
const HANDED_FROM: i32 = 131;

/// A start as a worker has it under `(allow default)`, or the same without the closing
/// step, that lists its descriptors.
fn lists(close: bool) -> Command {
    let args = ["mac", "fds"];
    if close {
        command(Some(EVERYTHING), &spike(), &args)
    } else {
        unclosed(EVERYTHING, &spike(), &args)
    }
}

fn descriptors(close: bool) -> usize {
    let out = run(lists(close), b"", LONG);
    out.stdout
        .strip_prefix("fds ")
        .expect("a list of descriptors")
        .split_whitespace()
        .count()
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// How many of `STARTS` starts show a number of descriptors that `counts`, while four
/// threads make pipes, sockets and files.
fn starts_under_load(close: bool, counts: impl Fn(usize) -> bool) -> usize {
    let stop = Arc::new(AtomicBool::new(false));
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let stop = stop.clone();
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    drop(std::io::pipe());
                    drop(TcpListener::bind("127.0.0.1:0"));
                    drop(fs::File::open("/private/etc/hosts"));
                }
            })
        })
        .collect();
    // Set even if a start fails, so that the threads do not disturb the later probes.
    let stopping = StopOnDrop(stop);
    let counted = (0..STARTS).filter(|_| counts(descriptors(close))).count();
    drop(stopping);
    for thread in threads {
        drop(thread.join());
    }
    counted
}

/// A descriptor that every program started from here is handed, and its number: the first
/// free one from `at` on. The hosted runner hands on descriptors of its own, and 131 may be among them.
fn handed_on(at: i32) -> (OwnedFd, i32) {
    let hosts = fs::File::open("/private/etc/hosts").expect("hosts");
    let handed = fcntl_dupfd_cloexec(&hosts, at).expect("a duplicate");
    fcntl_setfd(&handed, FdFlags::empty()).expect("unmark");
    let number = handed.as_raw_fd();
    (handed, number)
}

fn lsof(pid: u32) -> Vec<u32> {
    let mut lsof = Command::new("/usr/sbin/lsof");
    lsof.args(["-nP", "-a", "-p", &pid.to_string(), "-F", "f"]);
    run(lsof, b"", LONG)
        .stdout
        .lines()
        .filter_map(|l| l.strip_prefix('f')?.parse().ok())
        .collect()
}

/// The middle of 20 runs. `ran` says whether a run did what it is timed for.
fn median(ran: impl Fn() -> bool) -> (Duration, usize) {
    let mut took: Vec<Duration> = Vec::new();
    let mut good = 0;
    for _ in 0..20 {
        let start = Instant::now();
        good += usize::from(ran());
        took.push(start.elapsed());
    }
    took.sort();
    (took[took.len() / 2], good)
}

#[test]
#[ignore = "macos-machine-checks"]
fn p09_the_chain_keeps_the_process_and_hands_on_no_descriptor() {
    bounded("probe9", minutes(15), probe9);
}

fn probe9() {
    let out = run(
        command(Some(confined()), &spike(), &["mac", "pid"]),
        b"",
        LONG,
    );
    let same = out.stdout.trim() == format!("pid {}", out.pid);
    println!(
        "RESULT: probe9 started {} and the program says {:?}: same={same}",
        out.pid,
        out.stdout.trim()
    );
    // The names of the variables at the end of the chain, `sandbox-exec` included, and
    // never their values.
    let names = |command: Command| {
        let out = run(command, b"", LONG);
        let line = out.stdout.trim();
        let names = line.strip_prefix("env").expect("a list of names");
        names
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let env = names(command(Some(confined()), &spike(), &["mac", "env"]));
    let plain = names(command_after(
        &plain_step(),
        confined(),
        &spike(),
        &["mac", "env"],
    ));
    println!(
        "RESULT: probe9 variables at the end of the chain: {env:?}; with a plain exec: {plain:?}"
    );
    if !env.is_empty() {
        println!("STOP: probe9 a variable reaches the worker");
    }

    // What the runner itself hands on, and then the closing step.
    let (unclosed_quiet, quiet) = (descriptors(false), descriptors(true));
    println!(
        "RESULT: probe9 descriptors with no load, the listing's own among them: {quiet} (4 expected), {unclosed_quiet} without the closing step"
    );
    let (handed, number) = handed_on(HANDED_FROM);
    let (without, with) = (descriptors(false), descriptors(true));
    drop(handed);
    let control1 = without == unclosed_quiet + 1 && with == quiet;
    println!(
        "RESULT: probe9 control 1, descriptor {number} handed on: {without} without the closing step, {with} with it: {control1}"
    );
    // More, and not just another number: the control is for a descriptor too many.
    let gap = starts_under_load(false, |n| n > unclosed_quiet);
    println!(
        "RESULT: probe9 control 2, without the closing step: {gap} of {STARTS} starts show one more"
    );
    let leaked = starts_under_load(true, |n| n != 4);
    println!(
        "RESULT: probe9 through the closing step: {leaked} of {STARTS} starts do not show exactly four"
    );
    if leaked > 0 {
        println!("STOP: probe9 a descriptor leaks");
    }

    // With the profile of section 1.
    let hello = ["mac", "worker=yes", "hello"];
    let checked = |command: Command, stderr| {
        let out = run_with(command, b"", LONG, stderr);
        println!("RESULT: probe9 a worker's check says {:?}", out.line());
        out.stdout.trim().to_owned()
    };
    let list = run(
        command(Some(confined()), &spike(), &["mac", "fds"]),
        b"",
        LONG,
    );
    println!("RESULT: probe9 under the profile: {:?}", list.line());
    let listed = list.stdout.split_whitespace().count() == 5;
    if !listed {
        println!("STOP: probe9 /dev/fd cannot be read under the profile, or shows another list");
    }
    let clean_start = checked(command(Some(confined()), &spike(), &hello), Stderr::Broken);
    // Past the closing step: without it, so that the descriptor arrives.
    let (handed, number) = handed_on(HANDED_FROM);
    let foreign = checked(unclosed(confined(), &spike(), &hello), Stderr::Broken);
    drop(handed);
    println!("RESULT: probe9 the descriptor handed past the closing step is {number}");
    let readable = checked(command(Some(confined()), &spike(), &hello), Stderr::Read);
    let refuses = clean_start == "answer ok"
        // The runner hands on descriptors of its own, so ours is looked for by number.
        && foreign
            .strip_prefix("refused: descriptors ")
            .is_some_and(|list| list.split_whitespace().any(|n| n == number.to_string()))
        && readable.starts_with("refused: stderr");
    println!("RESULT: probe9 the worker's own check accepts and refuses as it should: {refuses}");

    // To the end of the checks, or of the listing where the closing step is left out.
    let full = median(|| {
        let command = command(Some(confined()), &spike(), &hello);
        run_with(command, b"", LONG, Stderr::Broken).stdout.trim() == "answer ok"
    });
    let with = median(|| descriptors(true) > 0);
    let without = median(|| descriptors(false) > 0);
    println!(
        "RESULT: probe9 median of 20 starts: to the end of the checks {full:?}; listing with the closing step {with:?}, without it {without:?}"
    );

    let waiting = ["mac", "worker=yes", "limits=all", "wait"];
    let worker = || {
        Waiting::start_with(
            command(Some(confined()), &spike(), &waiting),
            b"",
            Stderr::Broken,
        )
        .expect("a worker")
    };
    let workers: Vec<Waiting> = (0..20).map(|_| worker()).collect();
    let lists: Vec<Vec<u32>> = workers.iter().map(|w| lsof(w.0.id())).collect();
    drop(workers);
    let clean = lists.iter().all(|l| l == &[0, 1, 2]);
    println!(
        "RESULT: probe9 lsof on 20 workers: only 0, 1, 2: {clean}; first {:?}",
        lists[0]
    );
    let (handed, number) = handed_on(HANDED_FROM);
    // No closing step and no check of its own, so that it keeps what it is handed.
    let extra = Waiting::start(
        unclosed(confined(), &spike(), &["mac", "limits=all", "wait"]),
        b"",
    )
    .expect("a worker");
    let extra = lsof(extra.0.id());
    drop(handed);
    println!("RESULT: probe9 lsof on a worker handed one more, {number}: {extra:?}");

    assert!(same, "probe 9: the process id changed");
    assert!(
        plain.iter().any(|n| n == "PWD"),
        "probe 9: the control shows no PWD"
    );
    assert!(env.is_empty(), "probe 9: the environment is not empty");
    assert!(quiet == 4 && control1, "probe 9: the listing or control 1");
    assert!(
        gap > 0,
        "probe 9: control 2 never met the gap, so the test could not have"
    );
    assert!(leaked == 0, "probe 9: a descriptor leaks");
    assert!(
        listed && refuses,
        "probe 9: the worker's own listing and check"
    );
    let seen = extra.iter().any(|&n| i64::from(n) == i64::from(number));
    assert!(clean && seen, "probe 9: lsof");
}

// ---- 10: the profile's lines ----

/// What a worker does under a profile: whether it starts, allocates, and aborts.
fn behaviour(program: &Path, profile: &str) -> (bool, String, Option<i32>) {
    let allocate = ["mac", "limits=all", "block", "1048576"];
    let abort = ["mac", "limits=all", "crash", "alloc"];
    let block = run(command(Some(profile), program, &allocate), b"", LONG);
    let crash = run(command(Some(profile), program, &abort), &[b'a'; 64], LONG);
    // A worker's own check, which reads /dev/fd.
    let hello = run_with(
        command(Some(profile), program, &["mac", "worker=yes", "hello"]),
        b"",
        LONG,
        Stderr::Broken,
    );
    (
        hello.stdout.trim() == "answer ok",
        block.stdout.trim().to_owned(),
        crash.signal,
    )
}

#[test]
#[ignore = "macos-machine-checks"]
fn p10_which_lines_of_the_profile_are_needed() {
    bounded("probe10", minutes(15), probe10);
}

fn probe10() {
    let left = Swept::new("sp10");
    let full = behaviour(&left.copy.0, confined());
    println!("RESULT: probe10 with every line: {full:?}");
    // Every line is compared with this, so it must be whole: it starts, allocates, and
    // the deliberate crash is an abort.
    assert_eq!(full, (true, "answer ok".to_owned(), Some(6)), "probe 10");
    let mut table = String::new();
    for (unit, fewer) in without_each(confined()) {
        // Three tries, so that one slow or failed start does not call a line needed.
        let needed = (0..3).all(|_| behaviour(&left.copy.0, &fewer) != full);
        let word = if needed { "needed" } else { "unneeded" };
        println!("RESULT: probe10 {word}: {unit}");
        table.push_str(&format!("{word}\t{unit}\n"));
    }
    // The job compares the two architectures: a line neither needs makes it fail.
    if let Some(folder) = std::env::var_os("SERAT_PROBE_OUT") {
        let file = Path::new(&folder).join("lines.txt");
        fs::create_dir_all(folder).expect("folder");
        fs::File::create(file)
            .and_then(|mut f| f.write_all(table.as_bytes()))
            .expect("the table of lines");
    }
}

#[test]
#[ignore = "macos-machine-checks"]
fn p12_system_services() {
    bounded("probe12", minutes(5), probe12);
}

fn probe12() {
    refusals::system_services();
}

#[test]
#[ignore = "macos-machine-checks"]
fn p13_signals_and_system_values() {
    bounded("probe13", minutes(5), probe13);
}

fn probe13() {
    refusals::signals_and_sysctl();
}
