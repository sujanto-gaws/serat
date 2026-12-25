//! A minimal parent for the sandbox's tests (task #244): it enforces the limits and
//! names how the child ended, without the contract's messages. The real supervisor is
//! `serat-extract`.
#![cfg(target_os = "linux")]
#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Resource, Rlimit, getrlimit, prlimit};
use serat_extract_worker::contract::{EXIT_FAILED, FailureKind, Limits};

/// Why a sandboxed child gave no output.
#[derive(Debug)]
pub enum ExtractError {
    /// The kernel killed the child for a system call outside the allow-list.
    SandboxViolation,
    /// Killed at the wall-clock limit.
    TimedOut,
    /// Ended by another signal or with an unexpected code. A refused allocation aborts,
    /// so passing the memory limit is seen here.
    Crashed {
        /// The signal, if one ended it.
        signal: Option<i32>,
    },
    /// The child wrote more than `max_stream_bytes`.
    StreamTooLong,
    /// The platform or the kernel cannot confine the child. Nothing was extracted.
    ConfinementUnavailable,
    /// The child could not be spawned or waited for.
    Io(std::io::Error),
}

impl ExtractError {
    /// The contract's kind for this error.
    #[must_use]
    pub const fn failure_kind(&self) -> FailureKind {
        match self {
            Self::SandboxViolation => FailureKind::SandboxViolation,
            Self::Crashed { .. } => FailureKind::Crashed,
            Self::TimedOut => FailureKind::TimedOut,
            Self::StreamTooLong => FailureKind::ProtocolViolation,
            Self::ConfinementUnavailable => FailureKind::ConfinementUnavailable,
            Self::Io(_) => FailureKind::Io,
        }
    }
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SandboxViolation => f.write_str("the worker broke its sandbox"),
            Self::TimedOut => f.write_str("the worker passed the time limit"),
            Self::Crashed { signal } => write!(f, "the worker crashed (signal {signal:?})"),
            Self::StreamTooLong => f.write_str("the worker wrote too much"),
            Self::ConfinementUnavailable => f.write_str("the worker cannot be confined"),
            Self::Io(e) => write!(f, "the worker could not be run: {e}"),
        }
    }
}

impl std::error::Error for ExtractError {}

/// Run `worker`, send it `input` on stdin and return its stdout, under `limits`.
///
/// # Errors
///
/// How the child ended, if not by exiting with code 0.
pub fn run(
    worker: &Path,
    args: &[&str],
    mut input: File,
    limits: &Limits,
) -> Result<Vec<u8>, ExtractError> {
    let deadline = Instant::now() + Duration::from_millis(limits.wall_clock_ms);
    let mut child = Command::new(worker)
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(ExtractError::Io)?;

    // The memory limit is on the child before a byte of the input reaches it. A hard
    // limit cannot be raised, and the child's is the one it inherited from us.
    let memory = getrlimit(Resource::As)
        .maximum
        .map_or(limits.memory_bytes, |hard| hard.min(limits.memory_bytes));
    let limited = i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .map(|pid| prlimit(Some(pid), Resource::As, both(memory)));
    if !matches!(limited, Some(Ok(_))) {
        stop(&mut child);
        return Err(ExtractError::ConfinementUnavailable);
    }

    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        stop(&mut child);
        return Err(ExtractError::Io(io::ErrorKind::BrokenPipe.into()));
    };
    // A child that dies early breaks the pipe; its exit status says why.
    let feeder = thread::spawn(move || drop(io::copy(&mut input, &mut stdin)));
    let max = limits.max_stream_bytes;
    let (send, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        let read = stdout.take(max.saturating_add(1)).read_to_end(&mut out);
        let _ = send.send(read.map(|_| out));
    });

    let outcome = match receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(out)) if out.len() as u64 > max => Err(ExtractError::StreamTooLong),
        Ok(Ok(out)) => wait_until(&mut child, deadline).and_then(|status| judge(status, out)),
        Ok(Err(e)) => Err(ExtractError::Io(e)),
        Err(_) => Err(ExtractError::TimedOut),
    };
    // Harmless on a child already reaped. After it both pipes are closed.
    stop(&mut child);
    let _ = (feeder.join(), reader.join());
    outcome
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A child can close stdout and keep running, so the clock covers the exit too.
fn wait_until(child: &mut Child, deadline: Instant) -> Result<ExitStatus, ExtractError> {
    loop {
        if let Some(status) = child.try_wait().map_err(ExtractError::Io)? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(ExtractError::TimedOut);
        }
        thread::sleep(Duration::from_micros(50));
    }
}

fn judge(status: ExitStatus, out: Vec<u8>) -> Result<Vec<u8>, ExtractError> {
    match (status.code(), status.signal()) {
        (Some(0), _) => Ok(out),
        // Spike only: its child exits 2 for this and nothing else. A real worker
        // exits 2 after any `Failed` message, whose kind the supervisor must read.
        (Some(EXIT_FAILED), _) => Err(ExtractError::ConfinementUnavailable),
        (_, Some(libc::SIGSYS)) => Err(ExtractError::SandboxViolation),
        (_, signal) => Err(ExtractError::Crashed { signal }),
    }
}

fn both(value: u64) -> Rlimit {
    Rlimit {
        current: Some(value),
        maximum: Some(value),
    }
}
