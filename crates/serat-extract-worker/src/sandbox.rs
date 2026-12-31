//! The child's confinement (task #244), applied by every worker before it is sent a
//! byte of its file. The parent's half is `serat-extract`'s.
//!
//! Linux applies it here. On Windows only the parent can, at creation, and this checks
//! that it did. Elsewhere this refuses, so extraction is off rather than unconfined
//! (design goal 5).

use std::fmt;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

/// The platform or the kernel cannot apply the confinement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unconfined;

impl fmt::Display for Unconfined {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the worker cannot be confined")
    }
}

impl std::error::Error for Unconfined {}

/// Confine the calling process, for good. On Linux it can then read fd 0, write fds 1
/// and 2, manage its memory and exit; any other system call kills it. On Windows it
/// succeeds only in an AppContainer with no network capability.
///
/// # Errors
///
/// [`Unconfined`]: the caller must then read nothing.
pub fn confine(memory_bytes: u64) -> Result<(), Unconfined> {
    #[cfg(target_os = "linux")]
    return linux::confine(memory_bytes);
    #[cfg(windows)]
    {
        // The parent's job holds the limit.
        let _ = memory_bytes;
        windows::confirm()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = memory_bytes;
        Err(Unconfined)
    }
}
