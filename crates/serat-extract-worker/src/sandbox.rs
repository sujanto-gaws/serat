//! The sandbox spike (task #244): the child's confinement and a minimal parent that
//! enforces the limits and names how the child ended.
//!
//! **This is not the shipping path.** The supervisor belongs to `serat-extract`
//! (ADR-0024); [`run`] is here so the confinement can be tested and measured before
//! that crate exists. It does not speak the contract's messages: the input's bytes go
//! to the child's stdin, and whatever the child writes to stdout comes back.
//!
//! Only Linux is implemented. Elsewhere both sides refuse, so extraction is off
//! rather than unconfined (design goal 5).

use std::fmt;
use std::fs::File;
use std::path::Path;

use crate::contract::{FailureKind, Limits};

#[cfg(target_os = "linux")]
mod linux;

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
    /// The contract's kind for this error. It has none for a sandbox violation, so
    /// that is `Crashed`, its "ended by a signal".
    #[must_use]
    pub const fn failure_kind(&self) -> FailureKind {
        match self {
            Self::SandboxViolation | Self::Crashed { .. } => FailureKind::Crashed,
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

/// Confine the calling process, for good. After it the process can read fd 0, write
/// fds 1 and 2, manage its memory and exit; any other system call kills it.
///
/// # Errors
///
/// [`ExtractError::ConfinementUnavailable`]: the caller must then read nothing.
pub fn confine(memory_bytes: u64) -> Result<(), ExtractError> {
    #[cfg(target_os = "linux")]
    return linux::confine(memory_bytes);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = memory_bytes;
        Err(ExtractError::ConfinementUnavailable)
    }
}

/// Run `worker`, send it `input` on stdin and return its stdout, under `limits`.
///
/// # Errors
///
/// How the child ended, if not by exiting with code 0.
pub fn run(
    worker: &Path,
    args: &[&str],
    input: File,
    limits: &Limits,
) -> Result<Vec<u8>, ExtractError> {
    #[cfg(target_os = "linux")]
    return linux::run(worker, args, input, limits);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (worker, args, input, limits);
        Err(ExtractError::ConfinementUnavailable)
    }
}
