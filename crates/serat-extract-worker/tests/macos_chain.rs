//! The parts of starting a worker that need no Mac (task #445; ADR-0024 Amendment 10
//! sections 1 and 7): the closing step, the broken stderr, and the probes' own time
//! limit and repeated signal. Linux has the bash, the pipes and the signals for them.
#![cfg(target_os = "linux")]

#[path = "macos/chain.rs"]
#[allow(dead_code)]
mod chain;

use std::os::unix::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use chain::{CLOSING_STEP, LONG, Stderr, Waiting, after, bounded, plain_step, run, run_with};
use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};

fn closing(program: &str) -> Command {
    after(CLOSING_STEP, program)
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]);
    command
}

#[test]
fn the_closing_step_closes_what_is_handed_on_and_passes_the_arguments() {
    let file = std::fs::File::open("/etc/hostname").or_else(|_| std::fs::File::open("/dev/null"));
    let handed = fcntl_dupfd_cloexec(file.expect("a file"), 131).expect("a duplicate");
    fcntl_setfd(&handed, FdFlags::empty()).expect("unmark");
    let script = r#"[ -e /proc/self/fd/131 ] && echo there || echo gone; printf '[%s]' "$@""#;
    let args = ["-c", script, "x", "a b", "$(id)", "*"];

    let mut without = Command::new("/bin/bash");
    without.args(args);
    assert_eq!(run(without, b"", LONG).stdout, "there\n[a b][$(id)][*]");
    let mut with = closing("/bin/bash");
    with.args(args).env_clear();
    assert_eq!(run(with, b"", LONG).stdout, "gone\n[a b][$(id)][*]");
}

#[test]
fn the_closing_step_hands_on_no_variable_and_starts_in_the_root() {
    // The program says its folder, and `env` the variables it was given.
    let given = |mut command: Command| {
        command.env_clear().env("SERAT_GIVEN", "1");
        run(command, b"", LONG).stdout
    };
    assert_eq!(given(closing("/usr/bin/env")), "");
    assert_eq!(given(closing("/bin/pwd")), "/\n");
    let names = given(after(&plain_step(), "/usr/bin/env"));
    assert!(names.lines().any(|l| l.starts_with("PWD=")), "{names:?}");
}

#[test]
fn a_write_to_a_broken_stderr_ends_the_program_by_sigpipe() {
    let read = run(shell("echo x >&2; echo after"), b"", LONG);
    assert_eq!((read.stdout.as_str(), read.signal), ("after\n", None));
    // More than once: the pipe is made once and handed to each.
    for _ in 0..3 {
        let command = shell("echo x >&2; echo after");
        let broken = run_with(command, b"", LONG, Stderr::Broken);
        assert_eq!((broken.stdout.as_str(), broken.signal), ("", Some(13)));
    }
}

#[test]
fn a_probe_past_its_limit_starts_nothing_more() {
    let starts = Arc::new(AtomicUsize::new(0));
    let counted = starts.clone();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        bounded("a test", Duration::from_secs(1), move || {
            loop {
                run(shell("sleep 0.2"), b"", LONG);
                counted.fetch_add(1, Ordering::SeqCst);
            }
        });
    }));
    assert!(failed.is_err(), "the probe passed its limit");
    let at_the_end = starts.load(Ordering::SeqCst);
    assert!(at_the_end > 0);
    thread::sleep(Duration::from_secs(1));
    assert_eq!(starts.load(Ordering::SeqCst), at_the_end);
}

#[test]
fn a_signal_that_is_taken_once_is_sent_again() {
    let script = r#"ulimit -c 0; trap 'trap - SEGV' SEGV; echo ready; while :; do sleep 0.1; done"#;
    let mut waiting = Waiting::start(shell(script), b"").expect("ready");
    assert_eq!(waiting.end_by("SEGV"), Some(11));
}

/// Set for the copy of this test program that is to crash: how, and whether a failed
/// `exec` comes first.
const CRASH: &str = "SERAT_TEST_CRASH";

#[inline(never)]
fn recurse(depth: u64) -> u64 {
    let frame = std::hint::black_box([depth; 64]);
    // Never true, which the compiler is not let see.
    if std::hint::black_box(depth) == u64::MAX {
        return 0;
    }
    recurse(depth + 1) + std::hint::black_box(&frame)[0]
}

fn crash(how: &str) {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    setrlimit(Resource::Core, none).expect("no core file");
    if how.starts_with("exec") {
        let failed = Command::new("/nonexistent/serat").exec();
        assert_eq!(failed.kind(), std::io::ErrorKind::NotFound);
    }
    if how.ends_with("alloc") {
        std::hint::black_box(Vec::<u8>::with_capacity(isize::MAX as usize));
    } else {
        std::hint::black_box(recurse(0));
    }
}

/// What ADR-0024 Amendment 10 section 5 rests on, guarded in every `ci` run: after a
/// failed `exec`, Rust leaves `SIGPIPE` at its default, so a worker whose stderr cannot
/// be read is ended by the message of a crash, before it can abort and be reported.
#[test]
fn a_crash_after_a_failed_exec_ends_by_sigpipe_if_stderr_is_broken() {
    const NAME: &str = "a_crash_after_a_failed_exec_ends_by_sigpipe_if_stderr_is_broken";
    const SIGABRT: i32 = 6;
    const SIGPIPE: i32 = 13;
    if let Ok(how) = std::env::var(CRASH) {
        crash(&how);
        return;
    }
    let copy = |how: &str, stderr| {
        let mut command = Command::new(std::env::current_exe().expect("this program"));
        command.args(["--exact", NAME, "--nocapture", "--test-threads=1"]);
        command.env(CRASH, how);
        run_with(command, b"", LONG, stderr)
    };
    for (what, said) in [
        ("alloc", "memory allocation of"),
        ("overflow", "has overflowed its stack"),
    ] {
        let after_exec = format!("exec-{what}");
        let broken = copy(&after_exec, Stderr::Broken);
        assert_eq!(broken.signal, Some(SIGPIPE), "{what}: {}", broken.line());
        // Each half is needed, and the message says the crash was the one asked for.
        for (how, stderr) in [
            (after_exec.as_str(), Stderr::Read),
            (what, Stderr::Broken),
            (what, Stderr::Read),
        ] {
            let readable = stderr == Stderr::Read;
            let out = copy(how, stderr);
            assert_eq!(out.signal, Some(SIGABRT), "{how}: {}", out.line());
            assert!(!readable || out.stderr.contains(said), "{}", out.line());
        }
    }
}
