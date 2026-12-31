//! Who has `index.db` open for reading, so that a rebuild removes it only when nobody
//! does (task #389; ADR-0002, ADR-0015, NFR-REL-01).
//!
//! Windows refuses to remove a file that is open. A rebuild has stopped the writer and
//! the checkpointer by then, but readers are opened by whoever asks, on any thread: a
//! command, a search still running, a reconciliation round, the tree and switcher
//! builds, the index check, the extraction queue. Each connection of theirs holds a
//! [`Lease`] for as long as it is open, and a rebuild takes the [`Removal`] of the file:
//! it refuses new leases and waits for the ones there are, up to [`LIMIT`].
//!
//! Per process, keyed by the database path without Windows' `\\?\` prefix ([`key`]):
//! `canonicalize` yields that spelling and the vault's root does not have it. Another
//! process cannot write the index (the writer lock) and this waits for none.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serat_core::IndexError;
use serat_core::verbatim::strip_verbatim;

/// How long a rebuild waits for the readers. Nobody keeps a connection while reading a
/// vault file, a search is superseded and a query is held to its time budget. The one
/// holder for longer is the FTS probe of a `--bench-save-list` run.
pub(crate) const LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct File {
    readers: usize,
    removing: bool,
}

static FILES: Mutex<BTreeMap<PathBuf, File>> = Mutex::new(BTreeMap::new());
static RELEASED: Condvar = Condvar::new();

fn files() -> MutexGuard<'static, BTreeMap<PathBuf, File>> {
    FILES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(message: String) -> IndexError {
    IndexError::InUse { message }
}

/// What readers and removers of `db` are counted under. It takes off Windows' `\\?\` prefix
/// and nothing else: letter case, short names and slashes are settled when the vault
/// root is canonicalised at open.
pub(crate) fn key(db: &Path) -> PathBuf {
    strip_verbatim(db)
}

/// Held while a connection that reads `db` is open. Take it before opening, and drop it
/// after the connection.
#[derive(Debug)]
pub(crate) struct Lease(PathBuf);

impl Lease {
    /// # Errors
    ///
    /// [`IndexError::InUse`] while a rebuild is removing the file.
    pub(crate) fn take(db: &Path) -> Result<Self, IndexError> {
        let key = key(db);
        {
            let mut files = files();
            let file = files.entry(key.clone()).or_default();
            if file.removing {
                return Err(refused("the index is being rebuilt".to_owned()));
            }
            file.readers += 1;
        }
        let lease = Self(key);
        #[cfg(test)]
        tests::taken(db);
        Ok(lease)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut files = files();
        if let Some(file) = files.get_mut(&self.0) {
            file.readers -= 1;
            if file.readers == 0 && !file.removing {
                files.remove(&self.0);
            }
        }
        RELEASED.notify_all();
    }
}

/// A connection with its lease.
pub(crate) struct Leased {
    // Declared first, so it is closed before the lease is given back.
    conn: Connection,
    _lease: Lease,
}

impl Leased {
    pub(crate) fn new(
        db: &Path,
        open: impl FnOnce() -> Result<Connection, IndexError>,
    ) -> Result<Self, IndexError> {
        let lease = Lease::take(db)?;
        Ok(Self {
            conn: open()?,
            _lease: lease,
        })
    }
}

impl Deref for Leased {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl DerefMut for Leased {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// The right to remove `db`: nobody reads it, and nobody starts to until this drops.
#[derive(Debug)]
pub(crate) struct Removal(PathBuf);

impl Removal {
    /// Wait up to `limit` for the readers of `db` to close it.
    ///
    /// # Errors
    ///
    /// [`IndexError::InUse`] if one is still open then, or another rebuild of it is
    /// removing it. Nothing has been removed.
    pub(crate) fn take(db: &Path, limit: Duration) -> Result<Self, IndexError> {
        let started = Instant::now();
        let key = key(db);
        let mut files = files();
        let file = files.entry(key.clone()).or_default();
        if file.removing {
            return Err(refused("the index is already being rebuilt".to_owned()));
        }
        file.removing = true;
        // From here, dropping it reopens the file to readers.
        let removal = Self(key.clone());
        loop {
            let readers = files.get(&key).map_or(0, |file| file.readers);
            if readers == 0 {
                return Ok(removal);
            }
            let Some(left) = limit.checked_sub(started.elapsed()) else {
                drop(files);
                return Err(refused(format!(
                    "it is still being read ({readers} open) after {} s, so it was not rebuilt",
                    limit.as_secs()
                )));
            };
            files = RELEASED
                .wait_timeout(files, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Drop for Removal {
    fn drop(&mut self) {
        let mut files = files();
        if let Some(file) = files.get_mut(&self.0) {
            file.removing = false;
            if file.readers == 0 {
                files.remove(&self.0);
            }
        }
    }
}

#[cfg(test)]
#[path = "in_use_tests.rs"]
mod tests;
