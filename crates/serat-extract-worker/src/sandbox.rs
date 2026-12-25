//! The child's confinement (task #244), applied by every worker before it is sent a
//! byte of its file. The parent's half is `serat-extract`'s.
//!
//! Only Linux is implemented. Elsewhere this refuses, so extraction is off rather than
//! unconfined (design goal 5).

use std::fmt;

#[cfg(target_os = "linux")]
mod linux;

/// The platform or the kernel cannot apply the confinement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unconfined;

impl fmt::Display for Unconfined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the worker cannot be confined")
    }
}

impl std::error::Error for Unconfined {}

/// Confine the calling process, for good. After it the process can read fd 0, write
/// fds 1 and 2, manage its memory and exit; any other system call kills it.
///
/// # Errors
///
/// [`Unconfined`]: the caller must then read nothing.
pub fn confine(memory_bytes: u64) -> Result<(), Unconfined> {
    #[cfg(target_os = "linux")]
    return linux::confine(memory_bytes);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = memory_bytes;
        Err(Unconfined)
    }
}
