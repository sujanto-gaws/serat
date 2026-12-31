//! Windows: an AppContainer can only be applied by whoever creates the process
//! (`serat-extract`), so the worker's part is to refuse to run outside one. Its own
//! token answers, so a parent that skipped the confinement gets no `Hello`
//! it could send a file after (#258; NFR-SEC-03).

use win_custody::{Process, ProcessAccess};

use super::Unconfined;

const NETWORK: [&str; 3] = [
    "internetClient",
    "internetClientServer",
    "privateNetworkClientServer",
];

pub(super) fn confirm() -> Result<(), Unconfined> {
    let me = Process::open(std::process::id(), ProcessAccess::QueryLimited);
    let me = me.map_err(|_| Unconfined)?;
    let contained = me.is_app_container().map_err(|_| Unconfined)?
        && NETWORK
            .iter()
            .all(|name| matches!(me.has_capability(name), Ok(false)));
    contained.then_some(()).ok_or(Unconfined)
}
