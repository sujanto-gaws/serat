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

/// Sets the mode through `set` and refuses unless it holds. The call reports no failure
/// and returns the mode that was set before: the second one reads what the first did.
fn apply_mode(set: impl Fn(u32) -> u32) -> Result<(), Unconfined> {
    set(NO_DUMPS);
    (set(NO_DUMPS) == NO_DUMPS).then_some(()).ok_or(Unconfined)
}

pub(super) fn confirm() -> Result<(), Unconfined> {
    confirm_with(set_error_mode, in_container)
}

/// [`confirm`] over the setter and the container check it is given.
fn confirm_with(
    set: impl Fn(u32) -> u32,
    contained: impl FnOnce() -> Result<bool, Unconfined>,
) -> Result<(), Unconfined> {
    // First, so that it holds for everything after it.
    apply_mode(set)?;
    contained()?.then_some(()).ok_or(Unconfined)
}

/// Whether this process is in an AppContainer that has no network capability.
fn in_container() -> Result<bool, Unconfined> {
    let me = Process::open(std::process::id(), ProcessAccess::QueryLimited);
    let me = me.map_err(|_| Unconfined)?;
    Ok(me.is_app_container().map_err(|_| Unconfined)?
        && NETWORK
            .iter()
            .all(|name| matches!(me.has_capability(name), Ok(false))))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A worker is refused when the mode cannot be applied.
    #[test]
    fn a_mode_that_does_not_hold_refuses() {
        for (read_back, applied) in [(0x0, false), (0x1, false), (0x7, false), (0x3, true)] {
            let asked = RefCell::new(Vec::new());
            let got = apply_mode(|mode| {
                asked.borrow_mut().push(mode);
                read_back
            });
            assert_eq!(got.is_ok(), applied, "read back {read_back:#x}");
            assert_eq!(*asked.borrow(), [NO_DUMPS, NO_DUMPS]);
        }
    }

    /// Being in a container does not make up for a mode that does not hold.
    #[test]
    fn a_contained_worker_is_refused_without_the_mode() {
        for (read_back, contained, confirmed) in
            [(0x0, true, false), (0x3, false, false), (0x3, true, true)]
        {
            let got = confirm_with(|_| read_back, || Ok(contained));
            assert_eq!(got.is_ok(), confirmed, "{read_back:#x}, {contained}");
        }
    }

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
