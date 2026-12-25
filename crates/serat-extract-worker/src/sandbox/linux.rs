//! Linux: a seccomp allow-list and `RLIMIT_AS`. The parent's half, the memory limit
//! from outside and the clock, is `serat-extract`'s.

use std::collections::BTreeMap;

use rustix::process::{
    DumpableBehavior, Resource, Rlimit, Signal, getpid, getrlimit, set_dumpable_behavior,
    set_parent_process_death_signal, setrlimit,
};
use seccompiler::{
    BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
    SeccompRule, apply_filter_all_threads,
};

use super::Unconfined;

pub(super) fn confine(memory_bytes: u64) -> Result<(), Unconfined> {
    apply(memory_bytes).map_err(|_| Unconfined)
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

// allow-list: begin (pinned by the test below)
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
// allow-list: end

/// The supervisor's version list, for the pin below.
#[cfg(test)]
#[path = "../../../serat-extract/src/versions.rs"]
mod versions;

#[cfg(test)]
mod tests {
    use super::versions;

    /// ADR-0024 Amendment 1 §2: `SandboxViolation` is cached under the extractor's
    /// version, so a changed list needs those versions looked at. When this fails,
    /// bump each version in `versions.rs` whose worker the change can affect, then
    /// pin the new pair here. The digest is of the list's source, comments and
    /// spacing left out, so it is the same on every architecture.
    #[test]
    fn a_changed_allow_list_requires_a_look_at_every_extractor_version() {
        let source = include_str!("linux.rs");
        let list: String = source
            .split_once("// allow-list: begin")
            .and_then(|(_, rest)| rest.split_once("\n// allow-list: end"))
            .expect("the markers")
            .0
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| !line.starts_with("//"))
            .collect();
        let pinned = (
            [1, 1, 1, 1, 1, 1, 1],
            "e8ebb9982e60074a611c10e3b73ebf1b5da0036e2965d605009864b16cf37bdd",
        );
        assert_eq!(
            (
                versions::EXTRACTOR_VERSIONS,
                &*blake3::hash(list.as_bytes()).to_hex()
            ),
            pinned
        );
    }
}
