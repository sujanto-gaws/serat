//! Windows: an AppContainer can only be applied by whoever creates the process
//! (`serat-extract`), so the worker's part is to refuse to run outside one. Its own
//! token answers, so a parent that skipped the confinement gets no `Hello`
//! it could send a file after (#258; NFR-SEC-03).
//!
//! Before that it sets its own error mode, so that Windows saves no dump of a worker
//! that crashes holding document text (ADR-0024 Amendment 9 section 4, *The proposal*).

use win_custody::{Process, ProcessAccess};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};

use super::Unconfined;

const NETWORK: [&str; 3] = [
    "internetClient",
    "internetClientServer",
    "privateNetworkClientServer",
];

/// The error mode that was measured to leave no dump: 0x3.
const NO_DUMPS: u32 = SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX;

/// The one `unsafe` code of the workspace. `tests/unsafe_rule.rs` fails on a second.
#[expect(
    unsafe_code,
    reason = "ADR-0024 Amendment 9: no maintained safe wrapper"
)]
fn set_error_mode(mode: u32) -> u32 {
    // SAFETY: SetErrorMode takes a number and returns a number. It is given no pointer,
    // handle or buffer, has no precondition, and may be called from any thread. Its effect
    // is on this whole process, which is the intent: a worker has no other use for the mode.
    unsafe { SetErrorMode(mode) }
}

pub(super) fn confirm() -> Result<(), Unconfined> {
    // First, so that it holds for everything after it. The call reports no failure and
    // returns the mode that was set before: the second one reads what the first did.
    set_error_mode(NO_DUMPS);
    if set_error_mode(NO_DUMPS) != NO_DUMPS {
        return Err(Unconfined);
    }
    let me = Process::open(std::process::id(), ProcessAccess::QueryLimited);
    let me = me.map_err(|_| Unconfined)?;
    let contained = me.is_app_container().map_err(|_| Unconfined)?
        && NETWORK
            .iter()
            .all(|name| matches!(me.has_capability(name), Ok(false)));
    contained.then_some(()).ok_or(Unconfined)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test process is in no container, so `confirm` refuses it, with the mode set by
    /// then.
    #[test]
    fn confirm_sets_the_mode_that_saves_no_dump() {
        let was = set_error_mode(0);
        let confirmed = confirm();
        let mode = set_error_mode(was);
        assert!(confirmed.is_err(), "a test process is in no container");
        assert_eq!(mode, NO_DUMPS);
    }
}
