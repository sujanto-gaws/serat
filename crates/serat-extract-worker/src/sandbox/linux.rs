//! Linux: a seccomp allow-list, `RLIMIT_AS`, and a parent that kills on the clock.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{
    DumpableBehavior, Pid, Resource, Rlimit, Signal, getpid, getrlimit, prlimit,
    set_dumpable_behavior, set_parent_process_death_signal, setrlimit,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, apply_filter_all_threads,
};

use super::ExtractError;
use crate::contract::{EXIT_FAILED, Limits};

pub(super) fn confine(memory_bytes: u64) -> Result<(), ExtractError> {
    apply(memory_bytes).map_err(|_| ExtractError::ConfinementUnavailable)
}

fn apply(memory_bytes: u64) -> Result<(), Box<dyn std::error::Error>> {
    // The app can die without killing us. The signal fires when the *thread* that
    // spawned this process exits, not the app: a supervisor must keep that thread
    // alive for as long as the child.
    set_parent_process_death_signal(Some(Signal::KILL))?;
    // A dump of this process holds the document's text. RLIMIT_CORE alone does not
    // stop a `core_pattern` pipe handler; being non-dumpable does.
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    lower(Resource::Core, 0)?;
    // The second barrier: the supervisor has already set this from outside.
    lower(Resource::As, memory_bytes)?;

    let program: BpfProgram = SeccompFilter::new(
        allow_list()?,
        SeccompAction::KillProcess,
        SeccompAction::Allow,
        std::env::consts::ARCH.try_into()?,
    )?
    .try_into()?;
    // Also sets `no_new_privs`, which an unprivileged filter requires.
    apply_filter_all_threads(&program)?;
    Ok(())
}

/// Lower a limit, soft and hard. Never raises one.
fn lower(resource: Resource, to: u64) -> rustix::io::Result<()> {
    let to = getrlimit(resource).maximum.map_or(to, |hard| hard.min(to));
    setrlimit(resource, both(to))
}

fn both(value: u64) -> Rlimit {
    Rlimit {
        current: Some(value),
        maximum: Some(value),
    }
}

/// The argument has, of the bits in `mask`, exactly those of the compared value.
fn masked(mask: i32) -> SeccompCmpOp {
    SeccompCmpOp::MaskedEq(mask as u64)
}

/// Every system call a worker may make. Everything else, `openat`, `socket`,
/// `connect`, `io_uring_setup`, `execve` and `clone` among them, kills the process.
fn allow_list() -> Result<BTreeMap<i64, Vec<SeccompRule>>, seccompiler::BackendError> {
    let arg = |index, op, value| {
        SeccompCondition::new(index, SeccompCmpArgLen::Dword, op, value)
            .and_then(|condition| SeccompRule::new(vec![condition]))
    };
    // Memory that is not executable.
    let not_executable =
        || SeccompCondition::new(2, SeccompCmpArgLen::Dword, masked(libc::PROT_EXEC), 0);
    // `mmap` of new memory only: mapping a descriptor would read it without `read`.
    let anonymous = SeccompCondition::new(
        3,
        SeccompCmpArgLen::Dword,
        masked(libc::MAP_ANONYMOUS),
        libc::MAP_ANONYMOUS as u64,
    )?;
    let pid = u64::from(getpid().as_raw_nonzero().get().unsigned_abs());

    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = [
        libc::SYS_close,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_brk,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_getrandom,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ]
    .into_iter()
    // No condition: the call is allowed whatever its arguments.
    .map(|call| (call, Vec::new()))
    .collect();

    rules.insert(libc::SYS_read, vec![arg(0, SeccompCmpOp::Eq, 0)?]);
    rules.insert(
        libc::SYS_write,
        vec![arg(0, SeccompCmpOp::Eq, 1)?, arg(0, SeccompCmpOp::Eq, 2)?],
    );
    rules.insert(
        libc::SYS_mmap,
        vec![SeccompRule::new(vec![not_executable()?, anonymous])?],
    );
    rules.insert(
        libc::SYS_mprotect,
        vec![SeccompRule::new(vec![not_executable()?])?],
    );
    // `abort` signals its own process, which is how a refused allocation ends.
    rules.insert(libc::SYS_tgkill, vec![arg(0, SeccompCmpOp::Eq, pid)?]);
    // A debug build of std asks `fcntl(F_GETFD)` before closing a file it owns.
    if cfg!(debug_assertions) {
        let query = libc::F_GETFD as u64;
        rules.insert(libc::SYS_fcntl, vec![arg(1, SeccompCmpOp::Eq, query)?]);
    }
    Ok(rules)
}

pub(super) fn run(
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
