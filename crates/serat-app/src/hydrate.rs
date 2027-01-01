//! The downloads `hydrate` is running (ADR-0018 brief C; FR-VLT-12, NFR-PRF-02).
//!
//! serat-vault does the read, on a thread of its own. The command's thread waits for
//! it, so a cancel is answered at once even while the read is blocked in the sync
//! client, and reports progress on the way.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serat_core::VaultPath;
use serat_vault::Vault;

use crate::error::from_vault_error;
use crate::ipc::IpcError;

/// The least time between two progress reports.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// A test's look at each chunk, on the reading thread.
pub(crate) type ChunkHook = Arc<dyn Fn(u64) + Send + Sync>;

enum Signal {
    Read(Result<(), IpcError>),
    Cancel,
}

struct Flight {
    path: VaultPath,
    cancelled: AtomicBool,
    bytes: AtomicU64,
    signal: Sender<Signal>,
}

impl Flight {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // Nobody left to tell is fine: the wait is already over.
        let _ = self.signal.send(Signal::Cancel);
    }
}

#[derive(Default)]
struct Registry {
    /// Set by the close: a download registering after it would outlive the vault.
    closed: bool,
    flights: Vec<Arc<Flight>>,
}

/// One open vault's downloads in flight.
#[derive(Default)]
pub(crate) struct Hydrations(Mutex<Registry>);

impl std::fmt::Debug for Hydrations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hydrations")
    }
}

impl Hydrations {
    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Give up on every download of `path`.
    pub(crate) fn cancel(&self, path: &VaultPath) {
        self.registry()
            .flights
            .iter()
            .filter(|flight| flight.path == *path)
            .for_each(|flight| flight.cancel());
    }

    /// Give up on everything, now and from now on: the vault is closing.
    pub(crate) fn cancel_all(&self) {
        let mut registry = self.registry();
        registry.closed = true;
        registry.flights.iter().for_each(|flight| flight.cancel());
    }

    /// Download `path` and wait. `report(bytes_so_far, done)` is called at the start,
    /// then at most every [`PROGRESS_EVERY`], then once with `done`. `ended` runs on
    /// the reading thread when the read is over, cancelled or not: a cancelled read
    /// may end long after this has returned.
    ///
    /// # Errors
    ///
    /// The read's failure, or [`IpcError::NotLocal`] if cancelled or closing.
    pub(crate) fn run(
        &self,
        vault: &Arc<Vault>,
        path: &VaultPath,
        hook: Option<ChunkHook>,
        ended: impl FnOnce() + Send + 'static,
        report: impl Fn(u64, bool),
    ) -> Result<(), IpcError> {
        let (signal, signals) = mpsc::channel();
        let flight = Arc::new(Flight {
            path: path.clone(),
            cancelled: AtomicBool::new(false),
            bytes: AtomicU64::new(0),
            signal,
        });
        {
            let mut registry = self.registry();
            if registry.closed {
                return Err(IpcError::NotLocal {
                    path: path.to_string(),
                });
            }
            registry.flights.push(Arc::clone(&flight));
        }
        report(0, false);
        let outcome = wait(vault, &flight, &signals, hook, ended, &report);
        self.registry()
            .flights
            .retain(|other| !Arc::ptr_eq(other, &flight));
        report(flight.bytes.load(Ordering::SeqCst), true);
        outcome
    }
}

fn wait(
    vault: &Arc<Vault>,
    flight: &Arc<Flight>,
    signals: &mpsc::Receiver<Signal>,
    hook: Option<ChunkHook>,
    ended: impl FnOnce() + Send + 'static,
    report: &impl Fn(u64, bool),
) -> Result<(), IpcError> {
    let failed = |message: String| IpcError::Io {
        path: flight.path.to_string(),
        message,
        cause: None,
    };
    let (vault, reading) = (Arc::clone(vault), Arc::clone(flight));
    let reader = std::thread::Builder::new()
        .name("serat-hydrate".to_owned())
        .spawn(move || {
            let read = vault.hydrate_with(&reading.path, |bytes| {
                reading.bytes.store(bytes, Ordering::SeqCst);
                if let Some(hook) = &hook {
                    hook(bytes);
                }
                if reading.cancelled.load(Ordering::SeqCst) {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            // Before the answer, so a command that succeeds has its path queued.
            ended();
            let _ = reading
                .signal
                .send(Signal::Read(read.map_err(from_vault_error)));
        })
        .map_err(|err| failed(err.to_string()))?;

    let cancelled = || IpcError::NotLocal {
        path: flight.path.to_string(),
    };
    let mut next = Instant::now() + PROGRESS_EVERY;
    loop {
        match signals.recv_timeout(next.saturating_duration_since(Instant::now())) {
            // A cancel that lost the race with the last chunk still wins.
            Ok(Signal::Read(read)) if !flight.cancelled.load(Ordering::SeqCst) => return read,
            Ok(_) => return Err(cancelled()),
            Err(RecvTimeoutError::Timeout) => {
                // The flight holds a sender, so a dead reader never disconnects.
                if reader.is_finished() {
                    return match signals.try_recv() {
                        Ok(Signal::Read(read)) => read,
                        Ok(Signal::Cancel) => Err(cancelled()),
                        Err(_) => Err(failed("the download stopped unexpectedly".to_owned())),
                    };
                }
                report(flight.bytes.load(Ordering::SeqCst), false);
                next = Instant::now() + PROGRESS_EVERY;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(failed("the download stopped unexpectedly".to_owned()));
            }
        }
    }
}
