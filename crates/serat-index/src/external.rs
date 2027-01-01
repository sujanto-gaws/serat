//! Indexing what changed behind Serat's back (FR-VLT-04, NFR-REL-01, NFR-REL-02).
//!
//! Three entry points, one rule. Each takes the *current state of the disk* (a path
//! list the watcher reported, a directory's walk, the whole walk) and brings the index
//! to agree with it. None of them is told what kind of change it was, because by the
//! time it looks the answer may be different (see `serat_vault::watch`).
//!
//! | Entry point | Fed by | Scope |
//! |---|---|---|
//! | [`Reconciler::index_paths`] | the coalesced work queue (architecture §3.1.2) | these paths |
//! | [`Reconciler::reconcile_dir`] | `VaultEvent::DirChanged` | one directory subtree |
//! | [`Reconciler::catch_up`] | open (ADR-0015 §2), `RescanRequired`, an ignore-file change | the vault |
//!
//! # The hash gate
//!
//! A file is parsed and submitted only if its content hash differs from `notes.hash`
//! (§3.1.2 step 3). Sync tools touch mtimes constantly without changing bytes, and the
//! gate discards those for the price of a read and a hash. [`index_paths`] also asks
//! the caller's echo test first, so a write Serat made itself and has already
//! submitted is not parsed a second time. A match alone is not enough to skip it: the
//! row has to hold those bytes too, since something submitted after the save may have
//! replaced or removed it (architecture §3.2, task #406).
//!
//! # Which side of ADR-0011 each is on
//!
//! All three run on a consumer's own thread, never on the watcher's coalescer and never
//! on the save path, so every submit is `submit_blocking`: a full writer queue makes
//! the consumer wait, and nothing is dropped. The `IndexWriter::submit` that refuses
//! stays what the save path uses.
//!
//! # Unclean shutdown
//!
//! The catch-up always compares mtimes ([`CatchUp`]); the clean-close marker
//! ([`IndexHandle::opened_after_unclean_shutdown`]) no longer selects a cheaper mode.
//! A file whose mtime moved but whose bytes did not has the new mtime written back to
//! its row (`IndexOp::TouchMtime`, bulk side, through the one writer), so it is hashed
//! once, not at every open.
//!
//! [`index_paths`]: Reconciler::index_paths

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound::{Excluded, Included};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::in_use::Leased;
use rusqlite::{Connection, params};
use serat_core::{
    ContentHash, IndexError, IndexOp, IndexWriter, NoteKind, NoteParser, NoteSource, SourceEntry,
    VaultError, VaultPath,
};

use crate::checkpoint::RoundPhase;
use crate::incremental::{IndexHandle, build_op};
use crate::schema::{self, sqlite};
use crate::writer::WriterHandle;

/// Whether a (path, hash) is the echo of our own save; see `EchoSuppressor::take_echo`.
type EchoTest<'a> = &'a dyn Fn(&VaultPath, ContentHash) -> bool;

/// What a comparison of the vault with the index looks at.
///
/// One mode. Every open-time catch-up compares paths and, for a path in both, `mtime`
/// against `notes.mtime`, `size` against `notes.size`, and re-hashes any file whose
/// disk mtime is within 2 s of `index_meta.caught_up_from_ms` (ADR-0015 §2 as amended;
/// the residual is a same-size rewrite outside that window that kept its mtime): the clean-close marker was a
/// heuristic for "the index committed everything", and it cannot see a file edited
/// while Serat was closed. The enum stays, with its one variant, so the call shape
/// `catch_up(.., CatchUp::PathsAndMtime)` that callers already use is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchUp {
    /// Paths, and for a path in both, `mtime` against `notes.mtime`; a path whose
    /// mtime differs goes through the hash gate and is re-indexed if its content
    /// differs, or has its mtime refreshed if it does not. One stat per file the walk
    /// already made, and a hash only where the mtime moved.
    ///
    /// Amended by ADR-0018: locality is tested first. A not-local file is never a
    /// candidate and never hashed, the racy window included; its row is demoted to path-only instead. A local file whose
    /// row has an empty hash (it was never read: it was online only, or the disk refused
    /// it) is a candidate whatever mtime and size say.
    PathsAndMtime,
}

/// What one reconciliation did. Counted from what was submitted, so it says what the
/// writer was asked to do; [`Reconciler`] flushes before returning, so by then it is
/// also what the index holds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    /// Notes and assets parsed (notes only) and submitted.
    pub upserted: usize,
    /// Paths removed from the index.
    pub removed: usize,
    /// Files read and hashed whose content the index already held.
    pub unchanged: usize,
    /// Of those unchanged, how many had a moved mtime that was written back to the row
    /// (`IndexOp::TouchMtime`) so the next comparison does not hash them again.
    pub touched: usize,
    /// Of those upserted, how many the parser refused and are now bare rows (`build_op`).
    pub unparsed: usize,
    /// Files that exist and could not be read (permissions, a sharing violation). A row
    /// with text is kept; a note a walk listed and the index has no text for gets or
    /// keeps a row by name only (#404), counted in `upserted` when it is written.
    pub unreadable: usize,
}

impl Outcome {
    /// Whether the index changed, which is when `index://changed` is owed.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.upserted + self.removed > 0
    }

    /// Fold another outcome into this one.
    pub fn absorb(&mut self, other: Self) {
        self.upserted += other.upserted;
        self.removed += other.removed;
        self.unchanged += other.unchanged;
        self.touched += other.touched;
        self.unparsed += other.unparsed;
        self.unreadable += other.unreadable;
    }
}

/// How far before the start of the last completed catch-up a file's disk mtime may be
/// and still make it a candidate: the coarsest mtime granularity in the field (FAT and
/// exFAT, 2 s), ADR-0015 section 2 as amended.
const WINDOW_MS: i64 = 2000;

/// `index_meta.caught_up_from_ms`: the window start of the last completed catch-up
/// (taken immediately before the watcher was armed) or of the rebuild that built the
/// index (taken before its walk); ADR-0015 section 2.
fn caught_up_from_ms(conn: &Connection) -> Result<i64, IndexError> {
    conn.query_row(
        "SELECT caught_up_from_ms FROM index_meta WHERE id = 1",
        [],
        |row| row.get(0),
    )
    .map_err(sqlite)
}

/// One row of `notes`, as far as a comparison needs it.
#[derive(Debug, Clone)]
struct Row {
    /// Empty when the file was never read: `local` is false, or the disk refused it.
    hash: String,
    local: bool,
    mtime: i64,
    size: i64,
    kind: NoteKind,
}

impl Row {
    fn never_read(&self) -> bool {
        self.hash.is_empty()
    }

    /// Whether this is already the row of a note the disk refused (`not_readable`), with
    /// this size and mtime.
    fn is_not_readable_for(&self, size: u64, mtime_ms: i64) -> bool {
        self.local && self.never_read() && self.size == size_of(size) && self.mtime == mtime_ms
    }

    /// Whether this is already the path-only row those values would write.
    fn is_path_only_for(&self, kind: NoteKind, size: u64, mtime_ms: i64) -> bool {
        !self.local && self.kind == kind && self.size == size_of(size) && self.mtime == mtime_ms
    }
}

fn size_of(size: u64) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

/// Brings the index into agreement with the disk. Cheap to build and to clone: it holds
/// a writer handle and a path, and opens a short-lived read connection per call
/// (ADR-0001: reads never go through the writer).
#[derive(Debug, Clone)]
pub struct Reconciler {
    writer: WriterHandle,
    db: PathBuf,
    health: std::sync::Arc<crate::checkpoint::WalHealth>,
}

impl Reconciler {
    /// A reconciler for an open index.
    #[must_use]
    pub fn new(handle: &IndexHandle) -> Self {
        Self {
            writer: handle.writer(),
            db: crate::index_path(handle.index_dir()),
            health: handle.wal_health(),
        }
    }

    /// The one way the reconciler sends: nothing while a batch is held, so that the
    /// held list does not grow with each round (#423).
    fn send(&self, op: IndexOp) -> Result<(), IndexError> {
        self.stop_if_held()?;
        self.writer.submit_blocking(op)
    }

    fn stop_if_held(&self) -> Result<(), IndexError> {
        if self.writer.holding() {
            return Err(IndexError::Holding);
        }
        Ok(())
    }

    fn reader(&self) -> Result<Leased, IndexError> {
        let conn = Leased::new(&self.db, || schema::open(&self.db))?;
        conn.pragma_update(None, "query_only", true)
            .map_err(sqlite)?;
        Ok(conn)
    }

    /// Index the paths the watcher reported, in one batch.
    ///
    /// Each path is read as it is *now*: gone means remove it (and anything the index
    /// holds beneath it, which is how a deleted or renamed directory leaves);
    /// present means hash it, and parse and submit it only if it is not already what
    /// the index holds. `is_echo` is asked first with the path and the hash, and should
    /// be `|path, hash| vault.echo().take_echo(path, hash)`: it consumes the entry, so
    /// it is asked once per file. A `true` answer says the save path submitted exactly
    /// these bytes at exactly this path; the file is skipped if the row still holds
    /// them, and indexed like any change if not.
    ///
    /// Call it with whatever the queue has accumulated (`WorkQueue::drain`) rather
    /// than once per path. It ends in one `flush`, so when it returns the changes are
    /// committed and the caller may tell the front end (`index://changed`).
    ///
    /// # Errors
    ///
    /// [`IndexError::WriterStopped`] or SQLite's, in which case the batch is partly
    /// submitted and the caller should treat the index as needing a catch-up.
    pub fn index_paths(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        is_echo: EchoTest<'_>,
        paths: &[VaultPath],
    ) -> Result<Outcome, IndexError> {
        let mut outcome = Outcome::default();
        if paths.is_empty() {
            return Ok(outcome);
        }
        // A round in flight: an idle WAL checkpoint does not start under it (task #183).
        // The guard spans the reads and the parse on purpose: it is a counter, not a lock,
        // so it blocks nothing; it only tells the checkpointer to wait. `reconcile_dir`
        // and `catch_up` (bulk paths) take none: they run on the size bound's terms and
        // a catch-up is not an FR-VLT-04 round.
        let _busy = self.health.busy_guard();
        self.health.set_round_phase(RoundPhase::Lookup);
        // Everything the round needs from the index, read and closed before the first
        // file: a read can take seconds, and a rebuild waits for the connection (#389).
        // For each path, its own row and what the index holds beneath it.
        let looked_up = {
            let reader = self.reader()?;
            paths
                .iter()
                .map(|path| Ok((row(&reader, path)?, descendants(&reader, path.as_str())?)))
                .collect::<Result<Vec<_>, IndexError>>()?
        };
        let mut flushed = 0;
        // The files this batch has found so far, and what it has removed.
        let mut found: BTreeMap<&str, &VaultPath> = BTreeMap::new();
        let mut removed: HashSet<VaultPath> = HashSet::new();
        for (path, (known, mut gone)) in paths.iter().zip(looked_up) {
            self.pace(&outcome, &mut flushed)?;
            self.health.set_round_phase(RoundPhase::Lookup);
            // A row this batch has removed is no row: the same bytes back are indexed.
            let known = known.filter(|_| !removed.contains(path));
            // Nor can the row vouch for an echo while that removal may be queued.
            let echo = (!removed.contains(path)).then_some(is_echo);
            match self.submit(source, parser, path, known.as_ref(), echo)? {
                Step::Gone(why @ (Gone::Refused | Gone::Other)) => {
                    // It exists and cannot be read now (permissions, a sharing
                    // violation, a symlink, a directory in its place). That is not a
                    // delete: the row stays, and the next walk decides.
                    outcome.unreadable += 1;
                    // A watcher's path makes no new row (it may be a folder or a
                    // link). A row for an online-only note is not kept as it is,
                    // though: the note is here now, and was refused (#404).
                    if why == Gone::Refused
                        && let Some(row) = known
                            .as_ref()
                            .filter(|row| !row.local && row.kind == NoteKind::Note)
                    {
                        self.not_readable(path, row.size.max(0).unsigned_abs(), row.mtime)?;
                        outcome.upserted += 1;
                    }
                    continue;
                }
                Step::Gone(Gone::NotFound) => {
                    if known.is_some() || found.contains_key(path.as_str()) {
                        gone.push(path.clone());
                    }
                }
                Step::Done(step) => {
                    removed.remove(path);
                    found.insert(path.as_str(), path);
                    outcome.absorb(step);
                }
            }
            // Nothing is beneath a path that is gone, or one that is a file: a directory
            // that was deleted or renamed away arrives as the path of the directory,
            // which the index knows only by its children.
            let (from, to) = (format!("{}/", path.as_str()), format!("{}0", path.as_str()));
            let beneath = (Included(from.as_str()), Excluded(to.as_str()));
            gone.extend(
                found
                    .range::<str, _>(beneath)
                    .map(|(_, &file)| file.clone()),
            );
            // Submitted now, never held back: the writer takes its queue in order, so a
            // removal sent after later reads would undo a save made during them.
            for victim in gone {
                if removed.insert(victim.clone()) {
                    self.pace(&outcome, &mut flushed)?;
                    self.health.set_round_phase(RoundPhase::Submit);
                    self.send(IndexOp::Remove { path: victim })?;
                    outcome.removed += 1;
                }
            }
        }
        self.finish(outcome)
    }

    /// Reconcile one directory subtree with `entries`, which are what
    /// `Vault::walk_dir` found there (nothing, if it is gone).
    ///
    /// Always compares mtimes: a directory event is the platform telling us it does
    /// not know what changed below.
    ///
    /// # Errors
    ///
    /// As [`Reconciler::index_paths`].
    pub fn reconcile_dir(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        dir: &VaultPath,
        entries: &[SourceEntry],
    ) -> Result<Outcome, IndexError> {
        // Closed before the comparison, which holds no connection (task #389).
        let rows = rows_under(&*self.reader()?, Some(dir.as_str()))?;
        let mut scan = Scan::default();
        let outcome = self.compare(
            source,
            parser,
            entries,
            rows,
            CatchUp::PathsAndMtime,
            &mut scan,
        )?;
        self.finish(outcome)
    }

    /// Reconcile the whole vault with `entries`, the authoritative walk (ADR-0015 §2):
    /// every path found that the index lacks is submitted, every path the index holds
    /// that the walk did not find is removed, and with [`CatchUp::PathsAndMtime`] a
    /// path in both whose mtime moved goes through the hash gate.
    ///
    /// Everything it submits is on ADR-0011's bulk side. Run it on a background thread
    /// after the window is usable (architecture §3.4, "after usable").
    ///
    /// # Errors
    ///
    /// As [`Reconciler::index_paths`].
    pub fn catch_up(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        entries: &[SourceEntry],
        mode: CatchUp,
        started_at_ms: Option<i64>,
    ) -> Result<Outcome, IndexError> {
        // Closed before the comparison, which holds no connection (task #389).
        let (rows, stored) = {
            let reader = self.reader()?;
            (rows_under(&reader, None)?, caught_up_from_ms(&reader)?)
        };
        // A stored value ahead of the clock (the clock stepped back) would shrink the
        // window to nothing: treat it as unset, which makes every file a candidate.
        let stored = if stored > crate::rebuild::now_ms() {
            0
        } else {
            stored
        };
        // 0 is "no completed catch-up": no lower bound at all, so even a file stamped
        // before 1970 is a candidate. (A floor of 0 on the written value below reads back
        // as this same state, which is the conservative outcome.)
        let window = if stored == 0 {
            i64::MIN
        } else {
            stored.saturating_sub(WINDOW_MS)
        };
        let mut scan = Scan {
            window: Some(window),
            unread_from: None,
        };
        let outcome = self.compare(source, parser, entries, rows, mode, &mut scan)?;
        let outcome = self.finish(outcome)?;
        // Only here, when every step above succeeded: a catch-up that died part way
        // leaves the window where it was, so the next one looks at the same files again.
        // `None` is a comparison that is not the open's (a rescan): it never writes.
        // A file that was a candidate and could not be read holds the window back to its
        // own mtime, so the next catch-up compares it again; it is the minimum, not a
        // refusal to write, so one permanently unreadable file does not freeze the window.
        if let Some(started) = started_at_ms {
            self.writer
                .set_caught_up_from(scan.unread_from.map_or(started, |m| m.min(started).max(0)))?;
        }
        Ok(outcome)
    }

    /// Keep at most one batch of this caller's work outstanding in the writer's channel.
    ///
    /// A large catch-up submitting freely keeps the 4,096-deep channel full, and the
    /// save path's non-blocking `submit` is then refused and falls back to the watcher
    /// (ADR-0011 item 4: bulk work must not starve the interactive producer). One flush
    /// per `BATCH_SIZE` submits leaves the rest of the depth to saves, at the cost of
    /// a round trip per batch.
    fn pace(&self, outcome: &Outcome, flushed: &mut usize) -> Result<(), IndexError> {
        // Asked before the next file is read, not after it.
        self.stop_if_held()?;
        let submitted = outcome.upserted + outcome.removed + outcome.touched;
        if submitted >= *flushed + crate::writer::BATCH_SIZE {
            self.health.set_round_phase(RoundPhase::Flush);
            self.writer.flush()?;
            *flushed = submitted;
        }
        Ok(())
    }

    fn finish(&self, outcome: Outcome) -> Result<Outcome, IndexError> {
        // One barrier per batch, not per file: the caller learns "committed" once.
        // Touches are not a change to announce, but they are queued work: the
        // contract is that everything submitted is committed on return.
        if outcome.changed() || outcome.touched > 0 {
            self.health.set_round_phase(RoundPhase::Flush);
            self.writer.flush()?;
        }
        Ok(outcome)
    }

    fn compare(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        entries: &[SourceEntry],
        mut rows: HashMap<String, Row>,
        mode: CatchUp,
        scan: &mut Scan,
    ) -> Result<Outcome, IndexError> {
        let mut outcome = Outcome::default();
        let mut flushed = 0;
        for entry in entries {
            self.pace(&outcome, &mut flushed)?;
            let known = rows.remove(entry.path.as_str());
            let CatchUp::PathsAndMtime = mode;
            // Before candidacy (ADR-0018 item 7): a file that is not here is never
            // read, the racy window included. Its row is written from the walk's stat.
            if entry.local == Some(false) {
                let step = self.path_only(
                    &entry.path,
                    known.as_ref(),
                    entry.kind,
                    entry.size,
                    entry.mtime_ms,
                )?;
                outcome.absorb(step);
                continue;
            }
            let candidate = match &known {
                None => true,
                Some(row) => {
                    // A path-only row whose file is back: read it whatever the
                    // stat says.
                    row.never_read()
                        || row.mtime != entry.mtime_ms
                        || row.size != size_of(entry.size)
                        || row.kind != entry.kind
                        || scan.window.is_some_and(|from| entry.mtime_ms >= from)
                }
            };
            if !candidate {
                continue;
            }
            match self.submit(source, parser, &entry.path, known.as_ref(), None)? {
                Step::Gone(gone) => {
                    // Vanished between the walk and the read. A file the walk found
                    // and that exists but cannot be read keeps its row: the walk is
                    // the authority on existence, and a permission error is not a
                    // delete.
                    if gone == Gone::NotFound {
                        if known.is_some() {
                            self.send(IndexOp::Remove {
                                path: entry.path.clone(),
                            })?;
                            outcome.removed += 1;
                        }
                        continue;
                    }
                    outcome.unreadable += 1;
                    // A binary that was online only, is here now and is refused loses
                    // its row, as a rebuild gives it none. Only in a comparison: a
                    // watcher's event comes just after a download, when a virus scan
                    // may hold the file (#404).
                    // Accepted with it: `known` is from the start, so a row the watcher
                    // filled meanwhile goes too, until the next comparison.
                    if gone == Gone::Refused
                        && entry.kind == NoteKind::Asset
                        && known.as_ref().is_some_and(|row| !row.local)
                    {
                        self.send(IndexOp::Remove {
                            path: entry.path.clone(),
                        })?;
                        outcome.removed += 1;
                        continue;
                    }
                    if known.as_ref().is_some_and(|row| !row.never_read()) {
                        // It has older text, which this comparison still owes a look.
                        // A file without any is tried in every comparison whatever the
                        // window, so it does not hold the window back.
                        scan.unread_from = Some(
                            scan.unread_from
                                .map_or(entry.mtime_ms, |m| m.min(entry.mtime_ms)),
                        );
                    } else if gone == Gone::Refused
                        && entry.kind == NoteKind::Note
                        && !known
                            .as_ref()
                            .is_some_and(|row| row.is_not_readable_for(entry.size, entry.mtime_ms))
                    {
                        self.not_readable(&entry.path, entry.size, entry.mtime_ms)?;
                        outcome.upserted += 1;
                    }
                }
                Step::Done(step) => outcome.absorb(step),
            }
        }
        // What is left is in the index and not on disk.
        let mut leftover: Vec<String> = rows.into_keys().collect();
        leftover.sort();
        for path in leftover {
            if let Ok(path) = VaultPath::new(&path) {
                // Paced like the walk: a mass delete would otherwise fill the writer's
                // queue, and a save made meanwhile be refused (#433).
                self.pace(&outcome, &mut flushed)?;
                self.health.set_round_phase(RoundPhase::Submit);
                self.send(IndexOp::Remove { path })?;
                outcome.removed += 1;
            }
        }
        Ok(outcome)
    }

    /// Submit the row by name only of a note the disk refused.
    fn not_readable(&self, path: &VaultPath, size: u64, mtime_ms: i64) -> Result<(), IndexError> {
        self.health.set_round_phase(RoundPhase::Submit);
        self.send(IndexOp::UpsertNotReadable {
            path: path.clone(),
            size,
            mtime_ms,
        })
    }

    /// Submit the path-only row for a file that is not stored locally, unless the index
    /// already holds exactly it.
    fn path_only(
        &self,
        path: &VaultPath,
        known: Option<&Row>,
        kind: NoteKind,
        size: u64,
        mtime_ms: i64,
    ) -> Result<Outcome, IndexError> {
        let mut outcome = Outcome::default();
        if known.is_some_and(|row| row.is_path_only_for(kind, size, mtime_ms)) {
            outcome.unchanged = 1;
        } else {
            self.health.set_round_phase(RoundPhase::Submit);
            self.send(IndexOp::UpsertNotLocal {
                path: path.clone(),
                kind,
                size,
                mtime_ms,
            })?;
            outcome.upserted = 1;
        }
        Ok(outcome)
    }

    /// Whether the row for `path` holds these bytes as this kind. `known`, the row as
    /// the round first read it, answers for most; else the row is read again, and once
    /// more after the writer has applied what is queued (architecture §3.2, task #406).
    fn index_has(
        &self,
        path: &VaultPath,
        known: Option<&Row>,
        hash: &str,
        kind: NoteKind,
    ) -> Result<bool, IndexError> {
        // The kind is compared as the hash gate compares it: a row of the other kind is
        // not what indexing this file would give. No test covers that comparison.
        let holds = |row: Option<&Row>| row.is_some_and(|row| row.hash == hash && row.kind == kind);
        if holds(known) {
            return Ok(true);
        }
        // Each reader is closed at once, before the flush too (#389). The look before
        // it spares a flush for each of many saves made since the round read its rows.
        // No test covers that look: without it the answer is the same, only later.
        let look =
            || -> Result<bool, IndexError> { Ok(holds(row(&*self.reader()?, path)?.as_ref())) };
        if look()? {
            return Ok(true);
        }
        self.health.set_round_phase(RoundPhase::Flush);
        self.writer.flush()?;
        look()
    }

    /// Read one path and submit it if it is not already what the index holds.
    fn submit(
        &self,
        source: &dyn NoteSource,
        parser: &dyn NoteParser,
        path: &VaultPath,
        known: Option<&Row>,
        is_echo: Option<EchoTest<'_>>,
    ) -> Result<Step, IndexError> {
        self.health.set_round_phase(RoundPhase::Read);
        let loaded = match source.load(path) {
            Ok(loaded) => loaded,
            // The race with the walk's answer, or a caller that had only a path: the
            // refusal carries the row (ADR-0018 C4).
            Err(VaultError::NotLocal {
                note_kind,
                size,
                mtime_ms,
                ..
            }) => {
                return Ok(Step::Done(
                    self.path_only(path, known, note_kind, size, mtime_ms)?,
                ));
            }
            Err(error) => {
                return Ok(Step::Gone(match error {
                    VaultError::NotFound { .. } => Gone::NotFound,
                    VaultError::Io { .. } => Gone::Refused,
                    _ => Gone::Other,
                }));
            }
        };
        let hash = loaded.meta.hash;
        let mut outcome = Outcome::default();
        // The echo is keyed by (path, hash): a copy of a just-saved note at another
        // path carries the same hash and does not match.
        if is_echo.is_some_and(|is_echo| is_echo(path, hash))
            && self.index_has(path, known, &hash.to_hex(), loaded.meta.kind)?
        {
            outcome.unchanged = 1;
            return Ok(Step::Done(outcome));
        }
        if let Some(row) =
            known.filter(|row| row.hash == hash.to_hex() && row.kind == loaded.meta.kind)
        {
            outcome.unchanged = 1;
            if row.mtime != loaded.meta.mtime_ms {
                self.health.set_round_phase(RoundPhase::Submit);
                self.send(IndexOp::TouchMtime {
                    path: path.clone(),
                    hash,
                    mtime_ms: loaded.meta.mtime_ms,
                })?;
                outcome.touched = 1;
            }
            return Ok(Step::Done(outcome));
        }
        self.health.set_round_phase(RoundPhase::Parse);
        let (op, _, refused) = build_op(parser, path, loaded);
        self.health.set_round_phase(RoundPhase::Submit);
        self.send(op)?;
        outcome.upserted = 1;
        outcome.unparsed = usize::from(refused);
        Ok(Step::Done(outcome))
    }
}

/// What one comparison is told and what it reports back besides the [`Outcome`].
#[derive(Default)]
struct Scan {
    /// Disk mtimes at or after this make a path a candidate (`None`: no window).
    window: Option<i64>,
    /// The smallest disk mtime of a candidate that exists and could not be read.
    unread_from: Option<i64>,
}

enum Step {
    /// The file could not be read.
    Gone(Gone),
    Done(Outcome),
}

/// Why a file could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    /// It is not there.
    NotFound,
    /// The disk refused: permissions, a lock, an I/O error.
    Refused,
    /// Anything else (a path out of the vault, the vault closing): nothing is concluded.
    Other,
}

fn kind_of(text: &str) -> NoteKind {
    if text == "asset" {
        NoteKind::Asset
    } else {
        NoteKind::Note
    }
}

fn row(conn: &Connection, path: &VaultPath) -> Result<Option<Row>, IndexError> {
    let mut statement = conn
        .prepare_cached("SELECT hash, mtime, kind, size, local FROM notes WHERE path = ?1")
        .map_err(sqlite)?;
    let mut rows = statement.query(params![path.as_str()]).map_err(sqlite)?;
    match rows.next().map_err(sqlite)? {
        Some(found) => Ok(Some(Row {
            hash: found.get(0).map_err(sqlite)?,
            mtime: found.get(1).map_err(sqlite)?,
            kind: kind_of(&found.get::<_, String>(2).map_err(sqlite)?),
            size: found.get(3).map_err(sqlite)?,
            local: found.get(4).map_err(sqlite)?,
        })),
        None => Ok(None),
    }
}

/// Every row at or below `dir`, or every row when `dir` is `None`.
///
/// The directory is a range over the unique index on `path`: `dir + "/"` up to
/// `dir + "0"`, since `'0'` is the character after `'/'`. Not `LIKE`, which would
/// treat `_` and `%` in a folder name as wildcards.
fn rows_under(conn: &Connection, dir: Option<&str>) -> Result<HashMap<String, Row>, IndexError> {
    let map = |found: &rusqlite::Row<'_>| {
        Ok((
            found.get::<_, String>(0)?,
            Row {
                hash: found.get(1)?,
                mtime: found.get(2)?,
                kind: kind_of(&found.get::<_, String>(3)?),
                size: found.get(4)?,
                local: found.get(5)?,
            },
        ))
    };
    let collected = match dir {
        Some(dir) => {
            let mut statement = conn
                .prepare(
                    "SELECT path, hash, mtime, kind, size, local FROM notes \
                 WHERE path >= ?1 AND path < ?2",
                )
                .map_err(sqlite)?;
            statement
                .query_map(params![format!("{dir}/"), format!("{dir}0")], map)
                .map_err(sqlite)?
                .collect::<Result<HashMap<_, _>, _>>()
        }
        None => {
            let mut statement = conn
                .prepare("SELECT path, hash, mtime, kind, size, local FROM notes")
                .map_err(sqlite)?;
            statement
                .query_map([], map)
                .map_err(sqlite)?
                .collect::<Result<HashMap<_, _>, _>>()
        }
    };
    collected.map_err(sqlite)
}

fn descendants(conn: &Connection, dir: &str) -> Result<Vec<VaultPath>, IndexError> {
    let mut statement = conn
        .prepare_cached("SELECT path FROM notes WHERE path >= ?1 AND path < ?2")
        .map_err(sqlite)?;
    let found = statement
        .query_map(params![format!("{dir}/"), format!("{dir}0")], |found| {
            found.get::<_, String>(0)
        })
        .map_err(sqlite)?;
    let mut out = Vec::new();
    for path in found {
        if let Ok(path) = VaultPath::new(&path.map_err(sqlite)?) {
            out.push(path);
        }
    }
    Ok(out)
}

/// The throttle `index://changed` needs (architecture §3.1 step 6): at most one event
/// per interval, never a lost final one. **Leading edge and trailing edge**: the first
/// change after a quiet period emits at once, further changes inside the interval
/// collapse into one emission when it ends.
///
/// Pure state, no clock and no thread: the owner passes `now` and decides when to
/// look. The owner calls [`ChangeSignal::changed`] after every batch that changed the
/// index (the save path's too, not only [`Outcome::changed`]) and
/// [`ChangeSignal::due`] on its tick, sleeping no longer than
/// [`ChangeSignal::next_due`]. The `generation` is the event's payload
/// (`IndexChanged.generation`: monotonic per session, so a response computed against
/// an older one is stale).
#[derive(Debug, Clone)]
pub struct ChangeSignal {
    interval: Duration,
    generation: u64,
    emitted: u64,
    last_emit: Option<Instant>,
}

/// Ten per second.
pub const CHANGE_INTERVAL: Duration = Duration::from_millis(100);

impl Default for ChangeSignal {
    fn default() -> Self {
        Self::new(CHANGE_INTERVAL)
    }
}

impl ChangeSignal {
    /// A throttle emitting at most once per `interval`.
    #[must_use]
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            generation: 0,
            emitted: 0,
            last_emit: None,
        }
    }

    /// The index changed. Returns the generation to emit now, or `None` when the
    /// emission is deferred to [`ChangeSignal::due`].
    pub fn changed(&mut self, now: Instant) -> Option<u64> {
        self.generation += 1;
        self.due(now)
    }

    /// Returns the generation to emit if a change is waiting and the interval has
    /// passed since the last emission.
    pub fn due(&mut self, now: Instant) -> Option<u64> {
        if self.emitted == self.generation {
            return None;
        }
        if self
            .last_emit
            .is_some_and(|last| now.duration_since(last) < self.interval)
        {
            return None;
        }
        self.emitted = self.generation;
        self.last_emit = Some(now);
        Some(self.generation)
    }

    /// When [`ChangeSignal::due`] next has something to say, if a change is waiting.
    #[must_use]
    pub fn next_due(&self) -> Option<Instant> {
        if self.emitted == self.generation {
            return None;
        }
        self.last_emit.map(|last| last + self.interval)
    }

    /// The current generation, for a late subscriber that polls instead of listening.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// The integration tests' stubs, shared (they use `serat_core` and `std::fs` only).
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
pub(crate) mod support;

#[cfg(test)]
mod tests {
    use super::support::{DiskVault, LineParser, SpyEcho};
    use super::*;

    /// Task #66: a catch-up whose final flush fails writes nothing, so the window the
    /// next one uses is the one the last completed catch-up left.
    #[test]
    fn a_catch_up_whose_flush_fails_leaves_the_window_where_it_was() {
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().join("vault");
        let index = dir.path().join("index");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(root.join("a.md"), "# A\n").expect("write");
        let source = DiskVault::new(&root);
        let parser = LineParser::default();
        crate::rebuild::rebuild(&source, &parser, &root, &index).expect("rebuild");
        let handle = IndexHandle::open(&index).expect("open");
        let before = handle.caught_up_from_ms().expect("value");
        assert!(before > 0);

        std::fs::write(root.join("a.md"), "# A, edited, longer\n").expect("edit");
        let entries = source.entries().expect("walk");
        handle.fault_injector().fail_every_commit();
        let failed = Reconciler::new(&handle).catch_up(
            &source,
            &parser,
            &entries,
            CatchUp::PathsAndMtime,
            Some(before + 60_000),
        );
        assert!(failed.is_err(), "the injected commit failure must surface");
        assert_eq!(handle.caught_up_from_ms().expect("value"), before);
        // The writer still holds the batch it could not commit; closing says so.
        let _ = handle.close();
    }

    /// Task #399: over an empty folder in the vault's place, every read says that the
    /// folder is not the vault's. No row goes for that.
    #[test]
    fn reads_over_a_folder_that_is_not_the_vaults_remove_no_row() {
        struct Elsewhere;
        impl NoteSource for Elsewhere {
            fn entries(&self) -> Result<Vec<SourceEntry>, serat_core::VaultError> {
                unreachable!("its walk fails, so nothing asks for it here")
            }

            fn load(
                &self,
                path: &VaultPath,
            ) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
                Err(serat_core::VaultError::VaultFolder {
                    path: path.as_str().to_owned(),
                    problem: serat_core::FolderProblem::NotRecognised,
                })
            }
        }
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().join("vault");
        let index = dir.path().join("index");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(root.join("a.md"), "# A\n").expect("write");
        std::fs::write(root.join("b.png"), "png").expect("write");
        let parser = LineParser::default();
        let disk = DiskVault::new(&root);
        crate::rebuild::rebuild(&disk, &parser, &root, &index).expect("rebuild");
        let handle = IndexHandle::open(&index).expect("open");
        // The row of the binary is that of a file that is online only.
        let mut entries = disk.entries().expect("walk");
        for entry in &mut entries {
            if entry.path.as_str() == "b.png" {
                entry.local = Some(false);
            }
        }
        let reconciler = Reconciler::new(&handle);
        let compare = |source: &dyn NoteSource, entries: &[SourceEntry]| {
            reconciler
                .catch_up(source, &parser, entries, CatchUp::PathsAndMtime, None)
                .expect("a comparison")
        };
        compare(&disk, &entries);
        // It is here now, and its read meets the folder in the vault's place.
        for entry in &mut entries {
            entry.local = None;
        }
        let compared = compare(&Elsewhere, &entries);
        assert_eq!(compared.removed, 0, "{compared:?}");
        assert!(compared.unreadable > 0, "the binary was not read");
        let path = VaultPath::new("a.md").expect("path");
        let outcome = Reconciler::new(&handle)
            .index_paths(
                &Elsewhere,
                &parser,
                &|_, _| false,
                std::slice::from_ref(&path),
            )
            .expect("a round");
        assert_eq!((outcome.removed, outcome.unreadable), (0, 1));
        handle.writer().flush().expect("stored");
        assert_eq!(rows(&dir), 2);
        let _ = handle.close();
    }

    /// A source that counts the loads the catch-up asks for, so a test can tell where
    /// in the walk the catch-up thread is without timing it.
    struct CountingSource {
        inner: DiskVault,
        loads: std::sync::atomic::AtomicUsize,
    }

    impl NoteSource for CountingSource {
        fn entries(&self) -> Result<Vec<SourceEntry>, serat_core::VaultError> {
            self.inner.entries()
        }

        fn load(&self, path: &VaultPath) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.load(path)
        }
    }

    /// TC-240 in this crate alone: rounds started again and again behind a held batch
    /// send nothing, and the list stays as long as one round left it.
    #[test]
    fn rounds_behind_a_held_batch_read_nothing_and_add_nothing() {
        const FILES: usize = 400;
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().join("vault");
        let index = dir.path().join("index");
        std::fs::create_dir_all(&root).expect("mkdir");
        let name = |i| root.join(format!("n{i:03}.md"));
        for i in 0..FILES {
            std::fs::write(name(i), "# A\n").expect("write");
        }
        let source = CountingSource {
            inner: DiskVault::new(&root),
            loads: std::sync::atomic::AtomicUsize::new(0),
        };
        let parser = LineParser::default();
        crate::rebuild::rebuild(&source, &parser, &root, &index).expect("rebuild");
        let applied: std::sync::Arc<std::sync::atomic::AtomicUsize> = std::sync::Arc::default();
        let count = std::sync::Arc::clone(&applied);
        let observer = crate::CommitObserver::new(move |batch| {
            count.fetch_add(batch.ops, std::sync::atomic::Ordering::SeqCst);
        });
        let handle = IndexHandle::open_observed(&index, Some(observer)).expect("open");
        for i in 0..FILES {
            std::fs::write(name(i), "# A, edited, and longer\n").expect("edit");
        }
        let entries = source.entries().expect("walk");
        let reconciler = Reconciler::new(&handle);
        let round =
            || reconciler.catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None);
        let loads = || source.loads.load(std::sync::atomic::Ordering::SeqCst);
        handle.fault_injector().fail_every_commit_with(13);
        assert!(round().is_err());
        let deadline = Instant::now() + Duration::from_secs(30);
        while !handle.writer_status().holding() {
            assert!(Instant::now() < deadline, "not held");
            std::thread::sleep(Duration::from_millis(2));
        }

        let read = loads();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            assert_eq!(round().map(|_| ()), Err(IndexError::Holding));
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(loads(), read, "a held round read a file");
        handle.fault_injector().stop_failing();
        handle.writer().flush().expect("stored");
        let stored = applied.load(std::sync::atomic::Ordering::SeqCst);
        assert!(stored <= FILES, "{stored} operations");
    }

    /// A source whose `load` parks until released, to hold `index_paths` mid-round.
    struct ParkingSource {
        inner: DiskVault,
        entered: std::sync::mpsc::SyncSender<()>,
        release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl NoteSource for ParkingSource {
        fn entries(&self) -> Result<Vec<SourceEntry>, serat_core::VaultError> {
            self.inner.entries()
        }

        fn load(&self, path: &VaultPath) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
            let _ = self.entered.send(());
            let _ = self.release.lock().expect("lock").recv();
            self.inner.load(path)
        }
    }

    /// Poll until no work is in flight (30 s deadline; the writer's turn guard can outlive
    /// the reply it has already sent). No elapsed-time assertion.
    fn wait_idle(health: &crate::checkpoint::WalHealth) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while health.work_in_flight() {
            assert!(Instant::now() < deadline, "a guard outlived its work");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Task #183: `index_paths` is work in flight for the whole call (the checkpointer
    /// yields to it), and not after it returns.
    #[test]
    fn index_paths_is_work_in_flight_while_it_runs_and_not_after() {
        let (dir, inner, handle, _entries) = held_writer_fixture(0);
        let parser = LineParser::default();
        let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let source = ParkingSource {
            inner,
            entered: entered_tx,
            release: std::sync::Mutex::new(release_rx),
        };
        std::fs::write(dir.path().join("vault/b.md"), "# B\n").expect("write");
        let health = handle.wal_health();
        let reconciler = Reconciler::new(&handle);
        wait_idle(&health);
        std::thread::scope(|scope| {
            let round = scope.spawn(|| {
                reconciler.index_paths(
                    &source,
                    &parser,
                    &|_, _| false,
                    &[VaultPath::new("b.md").expect("path")],
                )
            });
            entered_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("the round never reached the source");
            assert!(health.work_in_flight(), "index_paths holds no guard");
            release_tx.send(()).expect("release");
            round.join().expect("join").expect("index_paths");
        });
        // The writer replies to the flush before its own turn guard drops, so poll.
        wait_idle(&health);
        let _ = handle.close();
    }

    /// Task #183: the busy count returns to zero on the error paths, a writer turn whose
    /// commit fails and an `index_paths` that returns `Err`.
    #[test]
    fn the_busy_count_returns_to_zero_when_a_commit_fails_and_when_index_paths_errs() {
        let (dir, source, handle, _entries) = held_writer_fixture(0);
        let parser = LineParser::default();
        std::fs::write(dir.path().join("vault/b.md"), "# B\n").expect("write");
        let health = handle.wal_health();
        handle.fault_injector().fail_every_commit();
        let result = Reconciler::new(&handle).index_paths(
            &source,
            &parser,
            &|_, _| false,
            &[VaultPath::new("b.md").expect("path")],
        );
        assert!(result.is_err(), "the injected commit failure must surface");
        // Both the failed writer turn(s) and the failed round have ended.
        let deadline = Instant::now() + Duration::from_secs(30);
        while health.work_in_flight() {
            assert!(Instant::now() < deadline, "a guard leaked on an error path");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = handle.close();
    }

    const DEPTH: usize = 600;

    /// A vault of `bulk` new notes plus `a.md` (the note the saves rewrite), and an
    /// index with a channel `DEPTH` deep whose writer the test can hold.
    fn held_writer_fixture(
        bulk: usize,
    ) -> (tempfile::TempDir, DiskVault, IndexHandle, Vec<SourceEntry>) {
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().join("vault");
        std::fs::create_dir_all(root.join("bulk")).expect("mkdir");
        std::fs::write(root.join("a.md"), "# A\n").expect("write");
        for i in 0..bulk {
            std::fs::write(root.join(format!("bulk/n{i:04}.md")), "# Bulk\nbody\n").expect("write");
        }
        let source = DiskVault::new(&root);
        let entries = source.entries().expect("walk");
        let handle = IndexHandle::with_queue_depth(&dir.path().join("index"), DEPTH).expect("open");
        (dir, source, handle, entries)
    }

    /// Save `a.md` through the non-blocking path `times` times, or until one is refused;
    /// returns (accepted, refused).
    fn save_a(
        writer: &WriterHandle,
        source: &DiskVault,
        parser: &LineParser,
        times: usize,
    ) -> (usize, usize) {
        let a = VaultPath::new("a.md").expect("path");
        for accepted in 0..times {
            match crate::incremental::apply(writer, source, parser, &SpyEcho::default(), &a) {
                Ok(()) => {}
                Err(IndexError::QueueFull { .. }) => return (accepted, 1),
                Err(other) => panic!("{other}"),
            }
        }
        (times, 0)
    }

    /// Task #67 (ADR-0011 item 4; FR-VLT-04, NFR-REL-02): what pacing guarantees, with
    /// the writer held so that its speed is not a variable. Pacing is the catch-up
    /// stopping at one batch outstanding: with nothing draining, a paced catch-up
    /// parks in its first flush with BATCH_SIZE ops queued and leaves `DEPTH -
    /// BATCH_SIZE` slots for saves; an unpaced one keeps submitting until the channel
    /// is full and every save is refused.
    ///
    /// The catch-up is "parked" when it has loaded BATCH_SIZE notes and no more. That
    /// "no more" cannot be observed without time, so the wait for a load past the
    /// batch is bounded (500 ms) and the paced case always spends it: a bound too
    /// short can only make a broken pacer pass, never a correct one fail.
    #[test]
    fn a_paced_catch_up_leaves_the_channel_to_saves_while_the_writer_is_held() {
        use std::sync::atomic::Ordering::SeqCst;
        let (dir, inner, handle, entries) = held_writer_fixture(1_100);
        let parser = LineParser::default();
        let source = CountingSource {
            inner: DiskVault::new(dir.path().join("vault")),
            loads: std::sync::atomic::AtomicUsize::new(0),
        };
        let held = handle.fault_injector().hold();
        let writer = handle.writer();
        let reconciler = Reconciler::new(&handle);

        let outcome = std::thread::scope(|scope| {
            let catch_up = scope.spawn(|| {
                reconciler.catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
            });

            let deadline = Instant::now() + Duration::from_secs(30);
            while source.loads.load(SeqCst) < crate::writer::BATCH_SIZE {
                assert!(Instant::now() < deadline, "the catch-up never got going");
                std::thread::sleep(Duration::from_millis(1));
            }
            // Give an unpaced catch-up time to run on to a full channel (601 loads:
            // one op in the held writer's hand, 600 queued, the next blocking).
            let bounded = Instant::now() + Duration::from_millis(500);
            while source.loads.load(SeqCst) <= DEPTH && Instant::now() < bounded {
                std::thread::sleep(Duration::from_millis(1));
            }

            // A paced catch-up parks in its first flush at exactly one batch of loads,
            // so a single load more is a broken pacer, whatever the machine's speed.
            assert_eq!(
                source.loads.load(SeqCst),
                crate::writer::BATCH_SIZE,
                "the catch-up loaded past one batch with the writer held: not paced"
            );
            // The assertion: saves are accepted while the writer is held.
            let (accepted, refused) = save_a(&writer, &inner, &parser, 50);
            drop(held);
            let outcome = catch_up.join().expect("the catch-up thread panicked");
            assert_eq!(
                (accepted, refused),
                (50, 0),
                "a save was refused with the writer held: the catch-up is not paced \
                 (loads when the saves began: at least {})",
                crate::writer::BATCH_SIZE
            );
            outcome
        });
        outcome.expect("catch up");
        handle.close().expect("close");
    }

    /// The negative control for the test above: with the writer held and nothing
    /// pacing, the channel does fill and a save is refused. If this stops holding, the
    /// held-writer test pins nothing.
    #[test]
    fn with_the_writer_held_an_unpaced_producer_fills_the_channel_and_a_save_is_refused() {
        let (_dir, source, handle, _entries) = held_writer_fixture(0);
        let parser = LineParser::default();
        let held = handle.fault_injector().hold();
        let writer = handle.writer();

        // At most DEPTH queued plus one in the held writer's hand are ever accepted.
        let (accepted, refused) = save_a(&writer, &source, &parser, DEPTH + 10);
        assert_eq!(refused, 1, "{accepted} saves accepted and none refused");
        assert!(
            (DEPTH - 1..=DEPTH + 1).contains(&accepted),
            "accepted {accepted} saves before the refusal"
        );
        drop(held);
        handle.close().expect("close");
    }

    /// [`held_writer_fixture`], indexed, and then every note but `a.md` deleted outside
    /// Serat. `GONE` is more than the channel holds.
    fn deleted_outside_fixture() -> (tempfile::TempDir, DiskVault, IndexHandle, Vec<SourceEntry>) {
        let (dir, source, handle, entries) = held_writer_fixture(GONE);
        let parser = LineParser::default();
        Reconciler::new(&handle)
            .catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
            .expect("index them");
        std::fs::remove_dir_all(dir.path().join("vault/bulk")).expect("delete");
        let entries = source.entries().expect("walk");
        (dir, source, handle, entries)
    }

    const GONE: usize = 1_100;

    /// Until the round waits for the writer. The bound only ends a test that is going
    /// to fail: an unpaced round blocks on a full channel and never gets there.
    fn until_it_flushes(health: &crate::checkpoint::WalHealth) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !health.last_phase_is_flush() {
            assert!(Instant::now() < deadline, "the removals are not paced");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn rows(dir: &tempfile::TempDir) -> i64 {
        let conn = schema::open(&crate::index_path(&dir.path().join("index"))).expect("open");
        conn.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
            .expect("count")
    }

    /// Task #433 (ADR-0011 item 4): the removals a comparison sends after its walk are
    /// paced too, so a save is accepted however many files are gone.
    #[test]
    fn a_mass_delete_leaves_the_channel_to_saves() {
        let (dir, source, handle, entries) = deleted_outside_fixture();
        let parser = LineParser::default();
        let health = handle.wal_health();
        let held = handle.fault_injector().hold();
        let writer = handle.writer();
        let reconciler = Reconciler::new(&handle);
        // The setup's own catch-up left the phase at `Flush`.
        health.set_round_phase(RoundPhase::Lookup);

        let outcome = std::thread::scope(|scope| {
            let catch_up = scope.spawn(|| {
                reconciler.catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
            });
            until_it_flushes(&health);
            let saved = save_a(&writer, &source, &parser, 50);
            drop(held);
            assert_eq!(saved, (50, 0), "(accepted, refused)");
            catch_up.join().expect("the catch-up thread panicked")
        });
        assert_eq!(outcome.expect("catch up").removed, GONE);
        assert_eq!(rows(&dir), 1);
        handle.close().expect("close");
    }

    /// Task #433: a writer that stops between two rounds of removals loses none of
    /// them. The next comparison finds the rows that are left.
    #[test]
    fn removals_cut_off_by_a_close_are_made_by_the_next_comparison() {
        let (dir, source, handle, entries) = deleted_outside_fixture();
        let parser = LineParser::default();
        let health = handle.wal_health();
        let held = handle.fault_injector().hold();
        let writer = handle.writer();
        let reconciler = Reconciler::new(&handle);
        health.set_round_phase(RoundPhase::Lookup);

        let cut_off = std::thread::scope(|scope| {
            let catch_up = scope.spawn(|| {
                reconciler.catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
            });
            until_it_flushes(&health);
            writer.queue_stop();
            drop(held);
            catch_up.join().expect("the catch-up thread panicked")
        });
        assert!(cut_off.is_err(), "{cut_off:?}");
        drop(handle);
        let left = rows(&dir);
        assert!(
            left > 1,
            "{left} rows: the writer was not stopped in the middle"
        );

        let handle = IndexHandle::open(&dir.path().join("index")).expect("reopen");
        Reconciler::new(&handle)
            .catch_up(&source, &parser, &entries, CatchUp::PathsAndMtime, None)
            .expect("next comparison");
        assert_eq!(rows(&dir), 1);
        handle.close().expect("close");
    }

    /// A source that saves the note it is asked for, as the save path does, and then
    /// reads it.
    struct SavesInLoad {
        vault: DiskVault,
        root: PathBuf,
        writer: WriterHandle,
    }

    impl NoteSource for SavesInLoad {
        fn entries(&self) -> Result<Vec<SourceEntry>, serat_core::VaultError> {
            self.vault.entries()
        }

        fn load(&self, path: &VaultPath) -> Result<serat_core::LoadedNote, serat_core::VaultError> {
            std::fs::write(self.root.join(path.as_str()), "# A, saved\n").expect("save");
            let (parser, echo) = (LineParser::default(), SpyEcho::default());
            crate::incremental::apply(&self.writer, &self.vault, &parser, &echo, path)
                .expect("apply");
            self.vault.load(path)
        }
    }

    /// Task #406: a round that meets the echo of a save the writer has not committed
    /// waits for the commit; it does not index the note a second time.
    #[test]
    fn an_echo_of_an_uncommitted_save_is_waited_for() {
        let dir = tempfile::tempdir().expect("temp");
        let root = dir.path().join("vault");
        let index = dir.path().join("index");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(root.join("a.md"), "# A\n").expect("write");
        let parser = LineParser::default();
        crate::rebuild::rebuild(&DiskVault::new(&root), &parser, &root, &index).expect("rebuild");
        let handle = IndexHandle::open(&index).expect("open");
        let health = handle.wal_health();
        let reconciler = Reconciler::new(&handle);
        let source = SavesInLoad {
            vault: DiskVault::new(&root),
            root: root.clone(),
            writer: handle.writer(),
        };
        // Declared after the handle: a failed assertion releases it before the close.
        let held = handle.commit_gate().hold();
        let round = std::thread::spawn(move || {
            let a = VaultPath::new("a.md").expect("path");
            reconciler.index_paths(&source, &LineParser::default(), &|_, _| true, &[a])
        });

        assert!(
            held.wait_reached(Duration::from_secs(30)),
            "the save's commit"
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while health.activity().round_phase != Some(RoundPhase::Flush) {
            assert!(Instant::now() < deadline, "the round never waited");
            std::thread::sleep(Duration::from_millis(1));
        }
        // The phase is set just before the flush. A round that did not wait there
        // would by now have looked, and found the old row.
        std::thread::sleep(Duration::from_millis(200));
        drop(held);

        let outcome = round.join().expect("join").expect("index_paths");
        assert_eq!(outcome.upserted, 0);
        handle.close().expect("close");
    }
}
