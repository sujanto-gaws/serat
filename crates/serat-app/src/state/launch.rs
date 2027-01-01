//! The open at launch, on a thread of its own, and how it ended (task #468; NFR-PRF-01,
//! FR-VLT-01, NFR-USE-02, US-01; ADR-0014, ADR-0015; architecture §3.4, *When the launch
//! folder does not answer at once*).
//!
//! `setup` waits for the thread for [`LAUNCH_WAIT`] at most. If the folder has not
//! answered by then, the window is built without a vault and asks
//! [`AppState::launch_result`].
//!
//! [`Launch::record`] is a leaf lock: taken under `opening`, never the other way round.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{AppState, Remembered, SeratIndexOpen};
use crate::ipc::{IpcError, LaunchEnd, OpenVaultArgs, VaultOpened};

/// How long `setup` waits for the launch open before it builds the window without it. A
/// chosen number, some forty times an ordinary open. Benchmark runs wait without a limit.
pub const LAUNCH_WAIT: Duration = Duration::from_millis(200);

/// What the launch open left behind, as `setup` found it when it stopped waiting.
#[derive(Debug, Default)]
pub struct LaunchOpen {
    /// The vault launch opened in time.
    pub opened: Option<VaultOpened>,
    /// The remembered folder it left alone: empty or not to be found
    /// (`BootInfo::vault_left`).
    pub vault_left: Option<String>,
    /// The folder it was to open, if it has not answered yet or the open failed
    /// (`BootInfo::opening`).
    pub opening: Option<String>,
    /// The note for `BootInfo::open`. Never with `opening`: there is no vault to read it
    /// from yet, and `launch_result` names it.
    pub note: Option<String>,
}

/// How the launch open ended.
#[derive(Debug, Clone)]
enum Ended {
    Opened {
        opened: VaultOpened,
        note: Option<String>,
    },
    /// The remembered folder, as the settings have it.
    Left(String),
    Failed(IpcError),
    /// Nothing to open, or dropped for another vault or for the window's close.
    Overtaken,
}

#[derive(Debug, Default)]
struct Record {
    /// The id the launch open announced, once it has.
    announced: Option<String>,
    end: Option<Ended>,
}

/// The one open at launch, and whoever waits for its end.
#[derive(Debug, Default)]
pub(super) struct Launch {
    record: Mutex<Record>,
    changed: Condvar,
}

impl Launch {
    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wake the waiters: something an answer depends on has changed.
    pub(super) fn wake(&self) {
        // Taken and dropped so that no waiter is between its look and its wait.
        drop(self.record());
        self.changed.notify_all();
    }

    fn end(&self, end: Ended) {
        self.record().end.get_or_insert(end);
        self.changed.notify_all();
    }
}

/// Ends the launch as failed if its thread leaves without having ended it: a panic.
struct Unended<'a> {
    launch: &'a Launch,
    folder: String,
}

impl Drop for Unended<'_> {
    fn drop(&mut self) {
        self.launch.end(Ended::Failed(IpcError::Io {
            path: std::mem::take(&mut self.folder),
            message: "the open at launch stopped unexpectedly".to_owned(),
        }));
    }
}

impl AppState {
    /// Mint the id of the vault about to be announced, and tell the waiters: an open
    /// that is not the launch's overtakes it.
    pub(super) fn mint_vault_id(&self, by_launch: bool) -> String {
        let mut record = self.launch.record();
        // Both under the record, so that no waiter takes the launch's own id for another.
        let vault_id = format!(
            "v{}",
            self.vaults_opened.fetch_add(1, Ordering::Relaxed) + 1
        );
        if by_launch {
            record.announced = Some(vault_id.clone());
        }
        drop(record);
        self.launch.changed.notify_all();
        vault_id
    }

    /// Open `--vault`, else the remembered vault (task #151), on a thread of its own, and
    /// wait for it: until it has ended, or for [`LAUNCH_WAIT`]. Under a benchmark flag
    /// the wait has no limit. No vault is not an error; a failed open is logged.
    pub fn open_at_launch(self: &Arc<Self>) -> LaunchOpen {
        let mut launch = self.launch_and_wait();
        if launch.opening.is_none() {
            launch.note = self.note_to_open();
        }
        launch
    }

    fn launch_and_wait(self: &Arc<Self>) -> LaunchOpen {
        let benchmark = self.boot.exit_after_ready || self.boot.exit_after_walk;
        // Out of memory: no folder is asked here.
        let folder = match &self.boot.vault {
            Some(path) => Some(path.display().to_string()),
            None if benchmark => None,
            None => (self.lock_settings().last_vault.clone()).filter(|path| !path.is_empty()),
        };
        let Some(folder) = folder else {
            self.launch.end(Ended::Overtaken);
            return LaunchOpen::default();
        };

        let state = Arc::clone(self);
        let named = folder.clone();
        let start = move || {
            std::thread::Builder::new()
                .name("serat-launch-open".to_owned())
                .spawn(move || state.launch_run(named))
        };
        #[cfg(test)]
        let start = || match self.hooks.no_launch_thread {
            true => Err(std::io::Error::other("injected spawn failure")),
            false => start(),
        };
        if let Err(err) = start() {
            eprintln!("serat: the launch open has no thread of its own: {err}");
            self.launch_run(folder.clone());
        }

        let mut record = self.launch.record();
        let limit = (!benchmark).then(|| self.launch_wait());
        record = match limit {
            Some(limit) => {
                self.launch
                    .changed
                    .wait_timeout_while(record, limit, |record| record.end.is_none())
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .launch
                .changed
                .wait_while(record, |record| record.end.is_none())
                .unwrap_or_else(PoisonError::into_inner),
        };
        match &record.end {
            Some(Ended::Opened { opened, .. }) => LaunchOpen {
                opened: Some(opened.clone()),
                ..LaunchOpen::default()
            },
            Some(Ended::Left(left)) => LaunchOpen {
                vault_left: Some(left.clone()),
                ..LaunchOpen::default()
            },
            Some(Ended::Overtaken) => LaunchOpen::default(),
            Some(Ended::Failed(_)) | None => LaunchOpen {
                // Never under a benchmark flag (`BootInfo::opening`).
                opening: (!benchmark).then_some(folder),
                ..LaunchOpen::default()
            },
        }
    }

    fn launch_wait(&self) -> Duration {
        #[cfg(test)]
        if let Some(wait) = self.hooks.launch_wait {
            return wait;
        }
        LAUNCH_WAIT
    }

    /// The body of `serat-launch-open`.
    fn launch_run(&self, folder: String) {
        let unended = Unended {
            launch: &self.launch,
            folder,
        };
        let end = self.launch_end();
        if let Ended::Failed(err) = &end {
            eprintln!("serat: {} could not be opened: {err:?}", unended.folder);
        }
        self.launch.end(end);
    }

    fn launch_end(&self) -> Ended {
        let (path, remembered): (PathBuf, bool) = match &self.boot.vault {
            Some(path) => (path.clone(), false),
            None => match self.remembered_at_launch() {
                Remembered::Opens(path) => (path, true),
                Remembered::Left(left) => return Ended::Left(left),
                Remembered::Nothing => return Ended::Overtaken,
            },
        };
        // Before `opening`: a folder that does not answer holds up no other open, and
        // not the window's close.
        let asked = match self.ask_folder(OpenVaultArgs {
            root: path.display().to_string(),
        }) {
            Ok(asked) => asked,
            // The remembered folder went away between the look and the open.
            Err(IpcError::VaultNotFound { path }) if remembered => return Ended::Left(path),
            Err(err) => return Ended::Failed(err),
        };
        let opening = self.lock_opening();
        // The launch open never switches: a vault announced since the start stays.
        if self.window_closing() || self.vaults_opened.load(Ordering::Relaxed) != 0 {
            return Ended::Overtaken;
        }
        match self.open_vault_guarded(&opening, asked, SeratIndexOpen::default(), true) {
            Ok(opened) => Ended::Opened {
                note: self.note_to_open(),
                opened,
            },
            Err(err) => Ended::Failed(err),
        }
    }

    /// Until the launch open's thread is done with the folder.
    #[cfg(test)]
    pub(super) fn wait_for_launch_end(&self) {
        let record = self.launch.record();
        drop(
            self.launch
                .changed
                .wait_while(record, |record| record.end.is_none())
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// `launch_result` (task #468; NFR-PRF-01, FR-VLT-01, NFR-USE-02, US-01; ADR-0012):
    /// wait until the open at launch has ended and say how. The answer is worked out when
    /// it is given: `overtaken`, at once, once another vault has been announced or the
    /// window is closing. Not for the webview's thread.
    #[must_use]
    pub fn launch_result(&self) -> LaunchEnd {
        let mut record = self.launch.record();
        loop {
            let own = u64::from(record.announced.is_some());
            if self.window_closing() || self.vaults_opened.load(Ordering::Relaxed) > own {
                return LaunchEnd::Overtaken;
            }
            if let Some(end) = &record.end {
                return match end.clone() {
                    Ended::Opened { opened, note } => LaunchEnd::Opened {
                        vault_id: opened.vault_id,
                        open: note,
                    },
                    Ended::Left(_) => LaunchEnd::Left,
                    Ended::Failed(error) => LaunchEnd::Failed {
                        vault_id: record.announced.clone(),
                        error,
                    },
                    Ended::Overtaken => LaunchEnd::Overtaken,
                };
            }
            record = self
                .launch
                .changed
                .wait(record)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}
