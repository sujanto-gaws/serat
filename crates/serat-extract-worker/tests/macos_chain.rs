//! The parts of starting a worker that need no Mac (task #445; ADR-0024 Amendment 10
//! sections 1 and 7): the closing step, the broken stderr, and the probes' own time
//! limit and repeated signal. Linux has the bash, the pipes and the signals for them.
#![cfg(target_os = "linux")]

#[path = "macos/chain.rs"]
#[allow(dead_code)]
mod chain;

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
