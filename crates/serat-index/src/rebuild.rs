//! Building the whole index from the vault.
//!
//! ADR-0002 makes this the answer to every schema change and every doubt about the
//! index's contents, so it has to stay fast (NFR-PRF-04: 20,000 notes under 30 s) and
//! it has to be the only path — a repair that produced a different result from a
//! rebuild would be a second implementation of the truth.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::in_use::Removal;
use serat_core::{
    IndexError, IndexOp, IndexWriter, NoteKind, NoteParser, NoteSource, SourceEntry, VaultError,
    VaultPath,
};

use crate::schema;
use crate::writer::{DEFAULT_QUEUE_DEPTH, IndexActor, WriterHandle};

/// What to build an index from, and where.
pub(crate) struct Build<'a> {
    pub(crate) source: &'a dyn NoteSource,
    pub(crate) parser: &'a dyn NoteParser,
    pub(crate) vault_root: &'a Path,
    pub(crate) index_dir: &'a Path,
    pub(crate) queue_depth: usize,
    /// [`crate::OpenAsks::confirm`], asked after each read that the disk refused: one
    /// note's fault and a drive that refuses everything look alike from here (#455).
    pub(crate) confirm: &'a dyn Fn() -> Result<(), IndexError>,
}

/// What a rebuild produced.
///
/// Counted from the database after the writer has drained, not accumulated as we go:
/// a report that counted what it *sent* would be unable to notice the writer dropping
/// something, which is exactly the failure a benchmark's wall-clock number cannot see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RebuildReport {
    /// Rows in `notes`, both notes and assets.
    pub notes: usize,
    /// Rows in `blocks`.
    pub blocks: usize,
    /// Rows in `fields`.
    pub fields: usize,
    /// Rows in `links`.
    pub links: usize,
    /// Rows in `tasks`.
    pub tasks: usize,
    /// Links that point at a note, out of `links`.
    ///
    /// Counted from the database, like every other field here, rather than from
    /// `writer::resolve_links`'s return value: since task #13 that pass is one of
    /// two ways a link resolves, not the only one, and its own delta only sees what
    /// it personally changed.
    pub links_resolved: usize,
    /// How long enumerating the vault took.
    ///
    /// The four phases exist because a single wall-clock number cannot settle open
    /// design question 1 — does the parse pool or the index writer dominate a rebuild
    /// — which architecture §1.2 says the P0 benchmark answers. Reported as one figure,
    /// "the writer dominates" and "reading 39 MiB off disk dominates" are
    /// indistinguishable while implying completely different fixes (F-10).
    pub walk: Duration,
    /// How long reading and hashing files took.
    pub read_hash: Duration,
    /// How long parsing took.
    pub parse: Duration,
    /// How long the producer was blocked waiting for the writer, not what the writer
    /// cost. Measured around `submit_blocking` in `index_one`, plus the barrier at the
    /// end — everything submitted but not yet applied when the last file was parsed.
    ///
    /// The reading is the opposite of the obvious one: near zero means the writer
    /// **kept up**, not that writing is cheap; large means the writer **is** the
    /// bottleneck, because the only way this grows is the queue being full. Named for
    /// what it measures (F-10) — a field called `write` holding a small value would
    /// answer open design question 1 backwards.
    pub producer_wait: Duration,
    /// Building `blocks_fts` with the FTS5 `rebuild` command after the bulk load
    /// ([`crate::writer::WriterHandle::end_bulk_load`]), plus the final `ANALYZE`
    /// ([`crate::writer::WriterHandle::analyze`]). Unlike `producer_wait` this is real
    /// writer-side work, and it is split out because it has a different fix: F-32
    /// measured loading through the live FTS triggers at about 6x on this phase, and a
    /// regression back to that shape must be visible here rather than absorbed into a
    /// combined figure where it would read as an improvement (F-38).
    ///
    /// Was not timed at all before this field existed — real time attributed to
    /// nothing, and the gap this split closes.
    ///
    /// None of the five phases above will sum to the wall clock, and that gap is a
    /// finding rather than a defect — it is the producer and the writer overlapping,
    /// which is the whole point of the actor, plus the untimed bootstrap and
    /// bulk-load-open steps around them.
    pub write_fts: Duration,
    /// Files that got no row because the source would not give them: a binary it could
    /// not read, or any file gone since the walk (a note the disk refuses gets a row,
    /// task #404). Not a failure: a file deleted while the
    /// rebuild was walking is ordinary, and one unreadable file must not stop a vault
    /// indexing (design goal 5).
    pub skipped: usize,
}

/// Rebuild the index at `index_dir` from `source`, parsing with `parser`.
///
/// Returns only after the writer has drained and `ANALYZE` has run, so wall-clock
/// around this call is the whole cost — if it returned while the actor still had a
/// queue, any number taken from it would be fiction.
///
/// # Why the dependencies arrive as arguments
///
/// A rebuild must walk and read (serat-vault), parse (serat-parse) and write
/// (serat-index), and no crate may depend on two of those (architecture §2.1). So the
/// caller constructs both and hands them in as trait objects declared in serat-core.
/// It is also what lets this be tested with a stub source and a stub parser, with no
/// filesystem and no Markdown anywhere in the test.
///
/// # Errors
///
/// [`IndexError`] if the database cannot be created or a write fails. An individual
/// file that cannot be read is counted in [`RebuildReport::skipped`], not
/// returned as an error.
pub fn rebuild(
    source: &dyn NoteSource,
    parser: &dyn NoteParser,
    vault_root: &Path,
    index_dir: &Path,
) -> Result<RebuildReport, IndexError> {
    rebuild_with_queue_depth(source, parser, vault_root, index_dir, DEFAULT_QUEUE_DEPTH)
}

/// A rebuild whose writer queue holds at most `queue_depth` operations.
///
/// [`rebuild`] is this with the default depth, and that is what callers want. This
/// exists because at the default depth a test would have to submit more than 4,096
/// operations before the queue ever fills — so a smaller rebuild cannot tell a
/// blocking producer from a dropping one, and the regression test for F-19 did not in
/// fact test F-19 (F-35). With a small depth here, the rebuild's own choice of a
/// blocking submit is observable.
///
/// # Errors
///
/// As [`rebuild`].
pub fn rebuild_with_queue_depth(
    source: &dyn NoteSource,
    parser: &dyn NoteParser,
    vault_root: &Path,
    index_dir: &Path,
    queue_depth: usize,
) -> Result<RebuildReport, IndexError> {
    // Task #154: the writer lock first, before any file is touched, so a rebuild can
    // never delete the files a writer in another process has mapped.
    let lock = crate::lock::IndexLock::acquire(index_dir)?;
    let removal = Removal::take(&index_path(index_dir), crate::in_use::LIMIT)?;
    rebuild_locked(
        &Build {
            source,
            parser,
            vault_root,
            index_dir,
            queue_depth,
            // No caller of this form has a folder to ask about.
            confirm: &|| Ok(()),
        },
        &lock,
        removal, // Nothing closes a rebuild that has no handle.
        &|| false,
    )
}

/// [`rebuild_with_queue_depth`] for a caller that already holds the index's writer lock
/// (`open_or_rebuild`, `IndexHandle::rebuild_in_place`), which keeps it across the
/// rebuild and the open of the handle that follows.
pub(crate) fn rebuild_locked(
    build: &Build<'_>,
    _lock: &crate::lock::IndexLock,
    removal: Removal,
    closing: &dyn Fn() -> bool,
) -> Result<RebuildReport, IndexError> {
    remove_index(&index_path(build.index_dir)).map_err(|failed| failed.error)?;
    build_locked(build, removal, closing)
}

/// How long one rebuild keeps trying to remove files another program holds open. It is
/// for a scanner or a backup that reads a file the moment the writer closes it; the
/// length is a guess, not a measurement. Saves and closing do not wait on it: the
/// handle is out of the application's slot while it runs.
const REMOVE_LIMIT: Duration = Duration::from_secs(2);

const REMOVE_EVERY: Duration = Duration::from_millis(50);

/// How long a rebuild waits for a batch the writer holds before it fails (#423).
const HOLD_WAIT: Duration = Duration::from_secs(30);

/// [`remove_index`] failed.
pub(crate) struct NotRemoved {
    pub(crate) error: IndexError,
    /// `index.db` is still there, and whole: nothing that holds a commit has gone.
    pub(crate) db_left: bool,
}

/// ADR-0002: there is no repair, so an existing index is removed rather than
/// reconciled. The WAL and shared-memory files too, because leaving them beside a new
/// database is how a rebuild inherits the state it was meant to discard.
///
/// With no `-wal`, or an empty one, as a writer that closed cleanly leaves, `index.db`
/// holds everything and goes last: whichever file cannot be removed, the index still
/// opens. A `-wal` with commits in it belongs to `index.db`, which then goes first.
///
/// The caller has stopped the writer and holds the [`Removal`] (task #389).
pub(crate) fn remove_index(path: &Path) -> Result<(), NotRemoved> {
    let started = Instant::now();
    let order = match std::fs::metadata(path.with_file_name("index.db-wal")) {
        Ok(wal) if wal.len() == 0 => ["-shm", "-wal", ""],
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ["-shm", "-wal", ""],
        _ => ["", "-wal", "-shm"],
    };
    let mut db_left = true;
    for suffix in order {
        let victim = path.with_file_name(format!("index.db{suffix}"));
        loop {
            match remove_once(&victim) {
                Ok(()) => break,
                Err(IndexError::InUse { .. }) if started.elapsed() < REMOVE_LIMIT => {
                    std::thread::sleep(REMOVE_EVERY);
                }
                Err(error) => return Err(NotRemoved { error, db_left }),
            }
        }
        db_left &= !suffix.is_empty();
    }
    Ok(())
}

fn remove_once(victim: &Path) -> Result<(), IndexError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if hold::is_held(victim) {
        return Err(IndexError::InUse {
            message: format!("could not remove {}: held by a test", victim.display()),
        });
    }
    if !victim.exists() {
        return Ok(());
    }
    std::fs::remove_file(victim).map_err(|err| not_removed(victim, &err))
}

#[cfg(any(test, feature = "test-hooks"))]
pub use hold::{Held, hold_against_removal, refuse_builds};

/// What a program outside this process does on Windows by holding a file open, on every
/// platform.
#[cfg(any(test, feature = "test-hooks"))]
mod hold {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use crate::in_use::key;

    static HELD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    fn held() -> MutexGuard<'static, BTreeSet<PathBuf>> {
        HELD.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn is_held(file: &Path) -> bool {
        held().contains(&key(file))
    }

    /// `file` cannot be removed until this drops.
    #[derive(Debug)]
    pub struct Held(PathBuf);

    impl Drop for Held {
        fn drop(&mut self) {
            held().remove(&self.0);
        }
    }

    /// See [`Held`].
    #[must_use]
    pub fn hold_against_removal(file: &Path) -> Held {
        held().insert(key(file));
        Held(key(file))
    }

    /// Stands for a build that fails: no database can be made at `db` until this drops
    /// (task #394).
    #[must_use]
    pub fn refuse_builds(db: &Path) -> Held {
        hold_against_removal(&db.with_file_name("build.refused"))
    }
}

/// [`rebuild_locked`] once the old files are gone.
pub(crate) fn build_locked(
    build: &Build<'_>,
    removal: Removal,
    closing: &dyn Fn() -> bool,
) -> Result<RebuildReport, IndexError> {
    build_waiting(build, removal, HOLD_WAIT, closing)
}

/// [`build_locked`], with how long it waits for a held batch.
fn build_waiting(
    build: &Build<'_>,
    removal: Removal,
    hold_wait: Duration,
    closing: &dyn Fn() -> bool,
) -> Result<RebuildReport, IndexError> {
    let &Build {
        source,
        parser,
        vault_root,
        index_dir,
        queue_depth,
        confirm,
    } = build;
    let path = index_path(index_dir);
    // Gone since the question: the folder may have gone with it, and `.serat/` made in
    // the one in its place would pass for the vault's (#399).
    if !index_dir.is_dir() {
        confirm()?;
    }
    crate::lock::create_index_dir(index_dir)?;

    #[cfg(any(test, feature = "test-hooks"))]
    if hold::is_held(&path.with_file_name("build.refused")) {
        return Err(IndexError::Corrupt {
            message: "a test refuses this build".to_owned(),
        });
    }

    let conn = schema::open(&path)?;
    schema::bootstrap_if_empty(&conn)?;
    // Readers are let in once there is a database for them.
    drop(removal);
    let actor = IndexActor::with_capacity(conn, queue_depth);
    let writer = actor.handle();

    // Step 2 of the sequence in schema/001_init.sql: the triggers come off before any
    // row is loaded. Loading 26,000 blocks through them costs about 6x — 2.1 s live
    // against 0.32 s dropped-and-rebuilt, reproduced independently at 5.8x — and the
    // resulting search index is identical, which
    // the_bulk_load_and_the_trigger_path_produce_the_same_search_index asserts.
    let triggers = writer.begin_bulk_load()?;

    // ADR-0015 section 2 (task #66): the catch-up window starts where this walk starts.
    // Taken before the walk so a file rewritten while it runs is inside the next
    // catch-up's window.
    let caught_up_from_ms = now_ms();
    let started = Instant::now();
    let entries = source.entries().map_err(|err| match err {
        VaultError::VaultFolder { problem, .. } => IndexError::VaultFolder { problem },
        err => IndexError::Vault {
            message: err.to_string(),
        },
    })?;
    let walk = started.elapsed();

    let mut timing = Phases::default();
    let mut skipped = 0usize;
    for entry in entries {
        // F-29b: entries() now carries kind, size and mtime as well as the path, so
        // the rebuild no longer re-derives what the walk already knew. index_one still
        // takes the path because load() is what supplies the hash, and the hash is
        // what the index stores.
        //
        // Nothing is read or sent while a batch is held, or the whole vault would be
        // in memory behind a full disk (#423).
        wait_for_held_batch(&writer, hold_wait, closing)?;
        match index_one(source, parser, confirm, &writer, &entry, &mut timing) {
            Ok(()) => {}
            Err(Unindexed::Skip) => skipped += 1,
            // The folder is not the vault's, or cannot be looked at: every later note
            // would be skipped or refused too, and the index marked ready without
            // their text.
            Err(Unindexed::Lost(error)) => return Err(error),
        }
    }

    // The barrier. Everything above is asynchronous; nothing below may observe a
    // partial index. What it costs is the writer's backlog — the work the producer
    // did not have to wait for — which is the honest reading of producer_wait.
    let drain = Instant::now();
    if let Err(error) = writer.flush() {
        if !writer.holding() {
            return Err(error);
        }
        wait_for_held_batch(&writer, hold_wait, closing)?;
        writer.flush()?;
    }
    let producer_wait = timing.producer_wait + drain.elapsed();

    // Steps 4 and 5: build the FTS index in one pass, then put the triggers back so
    // the incremental path keeps working. Timed — F-38 needs write_fts to move when a
    // regression makes the rebuild load through the live triggers again, and a
    // combined figure would absorb that 6x rather than show it.
    let fts_started = Instant::now();
    writer.end_bulk_load(triggers)?;
    let end_bulk_load = fts_started.elapsed();

    // The safety-net pass. Every note upserted during this rebuild already resolved
    // its own inbound and outbound links as it was inserted (task #13,
    // apply::upsert_note/upsert_asset), so this should ordinarily have nothing left
    // to do -- it stays as defense in depth rather than being removed, because
    // IndexOp::Rename (unused today, but a defined op nothing prevents a future
    // caller from producing) does not call the scoped resolve, and a bug in the
    // scoped calls would otherwise go unnoticed by anything but a rebuild-equivalence
    // check. It is small enough relative to the other phases that it is left in the
    // untimed remainder rather than given a sixth field nobody has asked to see split
    // out yet. Its own return value is not the report's links_resolved (see that
    // field's doc comment) -- discarded here, `?` kept for the error.
    writer.resolve_links()?;

    // Step 6, and only after everything above has committed: marking the index ready
    // is what makes a crash mid-rebuild recoverable, because a rebuild that died
    // between dropping the triggers and restoring them leaves the state building.
    let analyze_started = Instant::now();
    writer.analyze()?;
    let write_fts = end_bulk_load + analyze_started.elapsed();

    // The resolved directory, not the bytes of the argument: `schema/001_init.sql`
    // documents this column as "canonical vault path this index was built from" and the
    // code recorded whatever spelling the caller held, so the same vault reached twice
    // by two names was two vaults and the second paid for a rebuild (F-458, F-459).
    writer.mark_ready(
        &crate::identity::canonical_root(vault_root),
        caught_up_from_ms,
    )?;
    actor.shutdown()?;
    truncate_wal(&path);

    let mut report = count(&path, skipped)?;
    report.walk = walk;
    report.read_hash = timing.read_hash;
    report.parse = timing.parse;
    report.producer_wait = producer_wait;
    report.write_fts = write_fts;
    Ok(report)
}

/// Return once the writer holds no batch, or with the batch's error after `limit`.
fn wait_for_held_batch(
    writer: &WriterHandle,
    limit: Duration,
    closing: &dyn Fn() -> bool,
) -> Result<(), IndexError> {
    let started = Instant::now();
    while writer.holding() {
        // Another try would keep the close waiting: dropping the writer makes one.
        if closing() {
            return Err(writer.held_error());
        }
        if started.elapsed() >= limit {
            // One more try, which answers for the batch.
            return writer.flush();
        }
        std::thread::sleep(REMOVE_EVERY);
    }
    Ok(())
}

/// Wall-clock milliseconds since the epoch; the unit of `notes.mtime`.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A file that could not be read or parsed. Counted, not propagated.
/// The rebuild's own `wal_checkpoint(TRUNCATE)` at the end (architecture §2.2, §4.4):
/// the finished index is one file, whatever the checkpointer left behind. Nothing else
/// has the file open by now, so it cannot be held back; if it fails anyway the index is
/// still correct, and the last connection to close checkpoints it.
fn truncate_wal(db: &Path) {
    if let Ok(conn) = schema::open(db) {
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }
}

/// Why a walked file got no row.
enum Unindexed {
    /// This file: it is counted, and the build goes on.
    Skip,
    /// The vault's folder: the build ends.
    Lost(IndexError),
}

/// Time spent in each phase, accumulated across files.
#[derive(Debug, Default)]
struct Phases {
    read_hash: Duration,
    parse: Duration,
    producer_wait: Duration,
}

/// A sharing violation says that someone holds the file open, not that anything is wrong
/// with it. This process's readers were waited for, so it is most likely another program.
fn not_removed(victim: &Path, err: &std::io::Error) -> IndexError {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let message = format!("could not remove {}: {err}", victim.display());
    if cfg!(windows) && err.raw_os_error() == Some(ERROR_SHARING_VIOLATION) {
        IndexError::InUse { message }
    } else {
        IndexError::Io { message }
    }
}

fn index_one(
    source: &dyn NoteSource,
    parser: &dyn NoteParser,
    confirm: &dyn Fn() -> Result<(), IndexError>,
    writer: &WriterHandle,
    entry: &SourceEntry,
    timing: &mut Phases,
) -> Result<(), Unindexed> {
    let path = &entry.path;
    // Not stored locally: listed by path, never loaded (ADR-0018 item 6, C5). Not a
    // skipped file.
    let (op, parse) = if entry.local == Some(false) {
        (
            path_only(path, entry.kind, entry.size, entry.mtime_ms),
            Duration::ZERO,
        )
    } else {
        let reading = Instant::now();
        let loaded = source.load(path);
        timing.read_hash += reading.elapsed();
        match loaded {
            Ok(loaded) => {
                let (op, parse, _) = crate::incremental::build_op(parser, path, loaded);
                (op, parse)
            }
            // Freed between the walk and the read.
            Err(VaultError::NotLocal {
                note_kind,
                size,
                mtime_ms,
                ..
            }) => (path_only(path, note_kind, size, mtime_ms), Duration::ZERO),
            // The disk refused a file the walk listed. In the vault's folder the fault
            // is the file's: a note gets a row by name only, so that the vault's
            // account of itself holds it (#404), and a binary stays without.
            Err(VaultError::Io { .. }) => {
                confirm().map_err(Unindexed::Lost)?;
                if entry.kind != NoteKind::Note {
                    return Err(Unindexed::Skip);
                }
                let op = IndexOp::UpsertNotReadable {
                    path: path.clone(),
                    size: entry.size,
                    mtime_ms: entry.mtime_ms,
                };
                (op, Duration::ZERO)
            }
            // The folder's own sentence, as the question's answer has it (#455): the
            // file that happened to be read says nothing to the user.
            Err(VaultError::VaultFolder { problem, .. }) => {
                return Err(Unindexed::Lost(IndexError::VaultFolder { problem }));
            }
            Err(_) => return Err(Unindexed::Skip),
        }
    };
    timing.parse += parse;

    // Blocking submit, deliberately, and this is the one place it is right.
    //
    // IndexWriter::submit refuses when the queue is full, because on the watcher path
    // backpressure means "drop it and rescan" (a dropped path is rediscovered by the
    // walk). During a rebuild nothing will ever tell us about this file again, so
    // dropping it would mean quietly indexing part of the vault — the failure a
    // wall-clock benchmark number cannot see. Here the producer waits for the writer.
    // Only the waiting counts as producer_wait here: the writer's own work happens on
    // its thread and is charged at the barrier. What this measures is the producer
    // being held up, which is the number that says the writer is the bottleneck.
    let submitting = Instant::now();
    let result = writer.submit_blocking(op).map_err(|_| Unindexed::Skip);
    timing.producer_wait += submitting.elapsed();
    result
}

fn path_only(path: &VaultPath, kind: NoteKind, size: u64, mtime_ms: i64) -> IndexOp {
    IndexOp::UpsertNotLocal {
        path: path.clone(),
        kind,
        size,
        mtime_ms,
    }
}

/// Count what actually landed.
fn count(path: &Path, skipped: usize) -> Result<RebuildReport, IndexError> {
    let conn = schema::open(path)?;
    let one = |sql: &str| -> Result<usize, IndexError> {
        conn.query_row(sql, [], |row| row.get::<_, i64>(0))
            .map(|count| count as usize)
            .map_err(schema::sqlite)
    };

    Ok(RebuildReport {
        notes: one("SELECT count(*) FROM notes")?,
        blocks: one("SELECT count(*) FROM blocks")?,
        fields: one("SELECT count(*) FROM fields")?,
        links: one("SELECT count(*) FROM links")?,
        // Not writer.resolve_links()'s return value (task #13): apply::upsert_note
        // and upsert_asset now resolve a link the moment both ends exist, as part of
        // the same commit that inserts them, so by the time the explicit pass at the
        // end of a rebuild runs, most links are already resolved and its delta
        // undercounts what actually happened -- the same anti-pattern this struct's
        // own doc comment rules out for every other field ("counted from the
        // database after the writer has drained, not accumulated as we go").
        links_resolved: one(
            "SELECT count(*) FROM links WHERE dst_note IS NOT NULL AND kind <> 'tag'",
        )?,
        tasks: one("SELECT count(*) FROM tasks")?,
        skipped,
        ..RebuildReport::default()
    })
}

/// The database file inside an index directory.
#[must_use]
pub fn index_path(index_dir: &Path) -> std::path::PathBuf {
    index_dir.join("index.db")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serat_core::{IndexCause, IndexErrorKind, LoadedNote, NoteMeta, ParsedNote};

    use super::*;

    const NOTES: usize = 6000;

    /// A vault of `NOTES` notes, which takes the index's write lock at the tenth read,
    /// and lets go after `let_go_after`, or when told to.
    struct Locking {
        index: PathBuf,
        reads: AtomicUsize,
        lock_at: usize,
        let_go_after: Option<Duration>,
        holder: Mutex<Option<std::thread::JoinHandle<()>>>,
        release: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    }

    impl Locking {
        fn new(dir: &Path, let_go_after: Option<Duration>) -> Self {
            Self {
                index: index_path(dir),
                reads: AtomicUsize::new(0),
                lock_at: 9,
                let_go_after,
                holder: Mutex::new(None),
                release: Mutex::new(None),
            }
        }

        fn take_the_lock(&self) {
            let other = schema::open(&self.index).expect("second connection");
            let (locked_tx, locked_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let after = self.let_go_after;
            let holder = std::thread::spawn(move || {
                other.execute_batch("BEGIN IMMEDIATE").expect("lock");
                locked_tx.send(()).expect("send");
                match after {
                    Some(after) => std::thread::sleep(after),
                    None => drop(release_rx.recv()),
                }
                other.execute_batch("ROLLBACK").expect("unlock");
            });
            locked_rx.recv().expect("locked");
            *self.holder.lock().expect("holder") = Some(holder);
            *self.release.lock().expect("release") = Some(release_tx);
        }

        fn let_go(&self) {
            self.release.lock().expect("release").take();
            if let Some(holder) = self.holder.lock().expect("holder").take() {
                holder.join().expect("join");
            }
        }
    }

    impl NoteSource for Locking {
        fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
            (0..NOTES)
                .map(|n| {
                    Ok(SourceEntry {
                        path: VaultPath::new(format!("{n:05}.md"))?,
                        kind: NoteKind::Note,
                        size: 1,
                        mtime_ms: 0,
                        local: None,
                    })
                })
                .collect()
        }

        fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
            if self.reads.fetch_add(1, Ordering::SeqCst) == self.lock_at {
                self.take_the_lock();
            }
            Ok(LoadedNote {
                meta: NoteMeta {
                    path: path.clone(),
                    kind: NoteKind::Note,
                    size: 1,
                    mtime_ms: 0,
                    hash: serat_core::ContentHash::from_bytes([1; 32]),
                },
                bytes: b"x".to_vec(),
            })
        }
    }

    struct Plain;

    impl NoteParser for Plain {
        fn parse(&self, _: &VaultPath, _: &[u8]) -> Result<ParsedNote, serat_core::ParseError> {
            Ok(ParsedNote::default())
        }
    }

    fn rebuild_waiting_for(
        source: &dyn NoteSource,
        dir: &Path,
        index_dir: &Path,
        wait: Duration,
    ) -> Result<usize, IndexError> {
        rebuild_closing(source, dir, index_dir, wait, &|| false)
    }

    fn rebuild_closing(
        source: &dyn NoteSource,
        dir: &Path,
        index_dir: &Path,
        wait: Duration,
        closing: &dyn Fn() -> bool,
    ) -> Result<usize, IndexError> {
        let removal = Removal::take(&index_path(dir), crate::in_use::LIMIT)?;
        let depth = DEFAULT_QUEUE_DEPTH;
        build_waiting(
            &Build {
                source,
                parser: &Plain,
                vault_root: dir,
                index_dir,
                queue_depth: depth,
                confirm: &|| Ok(()),
            },
            removal,
            wait,
            closing,
        )
        .map(|report| report.notes)
    }

    /// TC-245: a rebuild whose batch is held reads no further and fails after its wait.
    #[test]
    fn a_rebuild_behind_a_held_batch_stops_reading_and_fails_after_the_wait() {
        let dir = tempfile::tempdir().expect("temp");
        let source = Locking::new(dir.path(), None);
        let wait = Duration::from_secs(1);
        let outcome = rebuild_waiting_for(&source, dir.path(), dir.path(), wait);
        source.let_go();
        assert_eq!(outcome.expect_err("failed").cause(), IndexCause::Locked);
        // The queue, one batch, and no more.
        let most = DEFAULT_QUEUE_DEPTH + crate::BATCH_SIZE + 10;
        let reads = source.reads.load(Ordering::SeqCst);
        assert!(reads <= most, "{reads} files read");
    }

    #[test]
    fn a_rebuild_goes_on_once_the_held_batch_is_stored() {
        let dir = tempfile::tempdir().expect("temp");
        // Past the writer's busy timeout, so that the batch is held.
        let source = Locking::new(dir.path(), Some(Duration::from_millis(5600)));
        let wait = Duration::from_secs(30);
        let outcome = rebuild_waiting_for(&source, dir.path(), dir.path(), wait);
        source.let_go();
        assert_eq!(outcome, Ok(NOTES));
    }

    /// TC-245: a close ends the wait with the batch's error.
    #[test]
    fn a_close_ends_the_wait_for_a_held_batch() {
        let dir = tempfile::tempdir().expect("temp");
        let source = Locking::new(dir.path(), None);
        // Closing 300 ms after the wait first asks.
        let asked = std::cell::Cell::new(None::<Instant>);
        let closed = std::cell::Cell::new(None::<Instant>);
        let closing = || {
            let first = asked.get().unwrap_or_else(Instant::now);
            asked.set(Some(first));
            let closes = first.elapsed() >= Duration::from_millis(300);
            if closes && closed.get().is_none() {
                closed.set(Some(Instant::now()));
            }
            closes
        };
        let wait = Duration::from_secs(30);
        let outcome = rebuild_closing(&source, dir.path(), dir.path(), wait, &closing);
        let ended = closed.get().expect("closed").elapsed();
        source.let_go();
        assert_eq!(outcome.expect_err("failed").cause(), IndexCause::Locked);
        assert!(ended < Duration::from_millis(500), "{ended:?}");
        let conn = schema::open(&index_path(dir.path())).expect("open");
        let state: String = conn
            .query_row("SELECT state FROM index_meta", [], |row| row.get(0))
            .expect("state");
        assert_eq!(state, "building");
    }

    /// TC-245: a rebuild that is not held runs to its end.
    #[test]
    fn a_close_does_not_stop_a_rebuild_that_is_not_held() {
        let dir = tempfile::tempdir().expect("temp");
        let mut source = Locking::new(dir.path(), None);
        source.lock_at = usize::MAX;
        let outcome = rebuild_closing(&source, dir.path(), dir.path(), HOLD_WAIT, &|| true);
        assert_eq!(outcome, Ok(NOTES));
    }

    /// TC-226: what is not wrong inside `index.db` is not damage.
    #[test]
    fn a_file_not_removed_and_a_folder_not_made_are_not_damage() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join("a file");
        std::fs::write(&file, "x").expect("write");
        let source = Locking::new(dir.path(), None);
        let no_folder = file.join("index");
        let not_made = rebuild_waiting_for(&source, dir.path(), &no_folder, Duration::ZERO)
            .expect_err("no folder");
        for error in [not_removed(&file, &denied), not_made] {
            assert!(matches!(error, IndexError::Io { .. }), "{error:?}");
            let text = error.to_string();
            assert!(
                text.starts_with("the index's files could not be used"),
                "{text}"
            );
            assert_eq!(error.kind(), IndexErrorKind::Store);
            assert_eq!(error.cause(), IndexCause::Other);
        }
    }

    /// Thirty notes and a binary after them. Every read past the tenth is refused by
    /// the disk, if `refusing`.
    struct Failing {
        refusing: bool,
        reads: AtomicUsize,
    }

    impl NoteSource for Failing {
        fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
            Ok((0..30)
                .map(|i| format!("n{i}.md"))
                .chain(["b.png".to_owned()])
                .map(|name| SourceEntry {
                    kind: if name.ends_with(".md") {
                        serat_core::NoteKind::Note
                    } else {
                        serat_core::NoteKind::Asset
                    },
                    path: VaultPath::new(name).expect("path"),
                    size: 1,
                    mtime_ms: 1,
                    local: None,
                })
                .collect())
        }

        fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
            let read = self.reads.fetch_add(1, Ordering::SeqCst);
            if self.refusing && read >= 10 {
                return Err(VaultError::Io {
                    path: path.as_str().to_owned(),
                    message: "the drive is gone".to_owned(),
                });
            }
            Ok(LoadedNote {
                meta: NoteMeta {
                    path: path.clone(),
                    kind: serat_core::NoteKind::Note,
                    size: 1,
                    mtime_ms: 1,
                    hash: serat_core::ContentHash::from_bytes([1; 32]),
                },
                bytes: b"x".to_vec(),
            })
        }
    }

    struct Empty;

    impl NoteSource for Empty {
        fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
            Ok(Vec::new())
        }

        fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
            unreachable!("no entry names {}", path.as_str())
        }
    }

    /// An open and a rebuild in use over [`Failing`], with a question that says yes
    /// before the reading and then as `answers`. The rows that landed, and how often
    /// it was asked.
    fn built_over(refusing: bool, answers: bool) -> [(Result<usize, IndexError>, usize); 2] {
        [false, true].map(|in_use| {
            let dir = tempfile::tempdir().expect("temp");
            let index = dir.path().join("index");
            // Before the reading: before the lock and under it at an open, and before
            // the writer stops in use.
            let before = if in_use { 1 } else { 2 };
            let asked = std::cell::Cell::new(0);
            let confirm = || {
                asked.set(asked.get() + 1);
                if asked.get() <= before || answers {
                    Ok(())
                } else {
                    Err(IndexError::Vault {
                        message: "not looked at".to_owned(),
                    })
                }
            };
            let asks = crate::OpenAsks {
                confirm: &confirm,
                closing: &|| false,
            };
            let source = Failing {
                refusing,
                reads: AtomicUsize::new(0),
            };
            let built = if in_use {
                rebuild(&Empty, &Plain, dir.path(), &index).expect("an index to replace");
                let handle = crate::IndexHandle::open(&index).expect("open");
                handle
                    .rebuild_in_place(&|| {}, &source, &Plain, dir.path(), &asks)
                    .map(|(handle, report)| {
                        handle.close().expect("close");
                        report.notes
                    })
                    .map_err(|failed| {
                        assert!(failed.kept.is_none(), "the old index is gone");
                        failed.error
                    })
            } else {
                crate::open_or_rebuild_confirmed(
                    dir.path(),
                    &index,
                    &source,
                    &Plain,
                    &|_| {},
                    None,
                    &asks,
                )
                .map(|(handle, report)| {
                    handle.close().expect("close");
                    report.expect("built").notes
                })
            };
            (built, asked.get() - before)
        })
    }

    #[test]
    fn a_drive_that_refuses_every_read_ends_the_build() {
        for (built, asked) in built_over(true, false) {
            assert!(
                matches!(&built, Err(IndexError::Vault { message }) if message == "not looked at"),
                "{built:?}"
            );
            assert_eq!(asked, 1);
        }
    }

    #[test]
    fn a_refused_file_in_the_vaults_folder_is_named_and_the_build_goes_on() {
        for (built, asked) in built_over(true, true) {
            // Ten read, twenty by name only; the binary has no row.
            assert_eq!(built.expect("ready"), 30);
            assert_eq!(asked, 21);
        }
        for (built, asked) in built_over(false, false) {
            assert_eq!(built.expect("ready"), 31);
            assert_eq!(asked, 0, "asked of a file that was read");
        }
    }

    /// Task #455: the folder goes while the notes are read.
    #[test]
    fn a_folder_lost_while_the_notes_are_read_ends_the_build() {
        use crate::external::support::LineParser;

        struct Lost {
            reads: AtomicUsize,
        }
        impl NoteSource for Lost {
            fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
                Ok((0..30)
                    .map(|i| SourceEntry {
                        path: VaultPath::new(format!("n{i}.md")).expect("path"),
                        kind: serat_core::NoteKind::Note,
                        size: 1,
                        mtime_ms: 1,
                        local: None,
                    })
                    .collect())
            }

            fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
                let read = self.reads.fetch_add(1, Ordering::SeqCst);
                let path = path.as_str().to_owned();
                if read < 10 {
                    // One unreadable file in a folder that is there is only skipped.
                    return Err(VaultError::NotFound { path });
                }
                Err(VaultError::VaultFolder {
                    path,
                    problem: serat_core::FolderProblem::NotRecognised,
                })
            }
        }
        let dir = tempfile::tempdir().expect("temp");
        let source = Lost {
            reads: AtomicUsize::new(0),
        };
        let error = rebuild(
            &source,
            &LineParser::default(),
            dir.path(),
            &dir.path().join("index"),
        )
        .expect_err("not ready without its notes");
        let is_the_sentence = |error: &IndexError| {
            matches!(
                error,
                IndexError::VaultFolder {
                    problem: serat_core::FolderProblem::NotRecognised
                }
            ) && error.to_string() == serat_core::FolderProblem::NotRecognised.to_string()
        };
        assert!(is_the_sentence(&error), "{error:?}");
        assert_eq!(source.reads.load(Ordering::SeqCst), 11);

        // In use, where the old index is gone and no handle is left to say more.
        let index = dir.path().join("in-use");
        rebuild(&Empty, &Plain, dir.path(), &index).expect("an index to replace");
        let handle = crate::IndexHandle::open(&index).expect("open");
        let source = Lost {
            reads: AtomicUsize::new(0),
        };
        let asks = crate::OpenAsks {
            confirm: &|| Ok(()),
            closing: &|| false,
        };
        let failed = handle
            .rebuild_in_place(&|| {}, &source, &LineParser::default(), dir.path(), &asks)
            .map(|_| ())
            .expect_err("not ready without its notes");
        assert!(failed.kept.is_none(), "the old index is gone");
        assert!(is_the_sentence(&failed.error), "{:?}", failed.error);
    }

    #[test]
    fn a_walk_that_fails_is_not_damage() {
        struct Unlisted;
        impl NoteSource for Unlisted {
            fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
                Err(VaultError::NotFound {
                    path: "gone".to_owned(),
                })
            }

            fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
                Err(VaultError::NotFound {
                    path: path.as_str().to_owned(),
                })
            }
        }
        let dir = tempfile::tempdir().expect("temp");
        let error = rebuild(&Unlisted, &Plain, dir.path(), dir.path())
            .map(|report| report.notes)
            .expect_err("no list");
        assert!(matches!(error, IndexError::Vault { .. }), "{error:?}");
        let text = error.to_string();
        assert!(text.starts_with("the vault could not be listed"), "{text}");
        assert_eq!(error.kind(), IndexErrorKind::Store);
        assert_eq!(error.cause(), IndexCause::Other);
    }
}
