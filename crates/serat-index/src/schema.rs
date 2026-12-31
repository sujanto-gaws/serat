//! Creating and validating the index database.
//!
//! There is no migration path and there will not be one (ADR-0002). A database whose
//! schema does not match this build is deleted and rebuilt, which is a direct
//! consequence of the index being derived: every row in it can be recomputed from
//! files on disk, so the cheapest correct response to any doubt is to throw it away.

use std::path::Path;

use rusqlite::Connection;
use serat_core::IndexError;

/// The DDL, compiled into the binary.
///
/// `include_str!` rather than a runtime read: the schema is not configuration, and a
/// shipped binary that looked for a `.sql` file beside itself would have a failure
/// mode ("someone deleted the schema file") that cannot exist if the bytes are in the
/// executable. It also means the version test below compares the constant against the
/// exact text this build will execute, not against whatever is on disk.
pub const DDL: &str = include_str!("../../../schema/001_init.sql");

/// The index version this build expects.
///
/// Named `INDEX_VERSION` rather than `SCHEMA_VERSION` (F-134/F-171, ruled at F-134):
/// the stamp is bumped both when the DDL changes *and* when the indexer starts
/// extracting something different from unchanged input — a parser that recognises a
/// new inline field, a block-kind mapping that stops dropping HTML, a different
/// tokenizer. A name that says only "schema" is why that second case went unnoticed
/// for as long as it did. One number covers both; there is no separate
/// derivation-only constant.
///
/// Bumping it is the whole of a change in either category: a database reporting any
/// other value is deleted and rebuilt. It must equal the `PRAGMA user_version` in
/// [`DDL`], which is asserted by a test rather than remembered by two people — under
/// ADR-0002 a silent drift costs every user a full reindex.
pub const INDEX_VERSION: i64 = 20;

/// For each version from 20 on, the hash of what a fixed set of notes derives at that
/// version, with the schema's own definitions. serat-app's `index_version` test compares
/// the index it builds with the pair of [`INDEX_VERSION`] (architecture §3.1.2, ruling
/// for task #402): if it differs, raise the version and add a pair. A pair that is on
/// `main` is never edited.
pub const DERIVED_HASHES: &[(i64, &str)] = &[(
    20,
    "15a6e4ae7981e134879f7f78b098b97a8fb407abca08ae65f5af4e3d3e93c69c",
)];

/// What an existing database turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexState {
    /// Schema matches and the last rebuild completed. Usable as-is.
    Ready,
    /// Nothing there. Build it.
    Absent,
    /// Every check passed, and `index_meta.vault_root` is not the root being opened.
    ///
    /// A value, not a fault (§3.4 step 5, task #120). `notes.path` is vault-relative,
    /// so an index recorded under another root may still describe this tree exactly —
    /// and until F-459 this was classified `Unusable` and bought a full rebuild on the
    /// strength of two strings differing. Deciding what it means needs the vault, which
    /// this function does not have; the caller does.
    RootChanged {
        /// What the index says it was built from, for the report. `None` if the column
        /// is null, which is what an index built before this column was written looks
        /// like.
        recorded: Option<String>,
    },
    /// Present but unusable: wrong version, failed integrity check, or a rebuild that
    /// never finished. Every one of these has the same answer (ADR-0002), which is why
    /// they are one variant with a reason rather than three.
    Unusable {
        /// Why, for the log and for the UI's "rebuilding because…" line.
        reason: UnusableReason,
    },
}

/// Why an index could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnusableReason {
    /// Built by a different index version — the DDL or what the indexer extracts from
    /// unchanged input, or both (F-134).
    IndexVersion,
    /// A row this check needs to read (`index_meta.state`, `.vault_root` or the
    /// `notes`/`index_meta` count pair) could not be read at all.
    ///
    /// Not `PRAGMA integrity_check` (task #61): that ran on this path once, at
    /// 1310ms against NFR-PRF-01's 400ms window — three times the whole budget,
    /// and rejected for exactly that cost in architecture.md §3.4's four-candidate
    /// table before this line was written to run it anyway. C-02 is why the
    /// residual is acceptable here: the corruption this variant no longer catches
    /// degrades to wrong query results until the next rebuild, never to a lost
    /// byte, because the index is disposable and the vault is not. §3.4 still
    /// wants that coverage back — as a background or on-demand `quick_check`, not
    /// on the open path — and #58 has that as a named home with nothing built in
    /// it yet.
    Corrupt,
    /// `state` is still 'building': a rebuild was interrupted.
    RebuildInterrupted,
    /// `note_count` disagrees with `count(*)` on notes.
    ///
    /// The DDL makes this an invariant maintained inside each transaction, so a
    /// mismatch means a transaction was torn — which is corruption that
    /// `integrity_check` cannot see, because the file is structurally fine and
    /// semantically wrong.
    CountMismatch,
    /// The file exists but SQLite will not open it as a database.
    Unopenable,
}

/// Open a connection with the pragmas every connection needs.
///
/// # Errors
///
/// [`IndexError::Sqlite`] if the file cannot be opened or the pragmas rejected.
pub fn open(path: &Path) -> Result<Connection, IndexError> {
    let conn = Connection::open(path).map_err(sqlite)?;
    configure(&conn)?;
    Ok(conn)
}

/// An in-memory database, for tests.
///
/// # Errors
///
/// [`IndexError::Sqlite`] if SQLite refuses.
pub fn open_in_memory() -> Result<Connection, IndexError> {
    let conn = Connection::open_in_memory().map_err(sqlite)?;
    configure(&conn)?;
    Ok(conn)
}

/// How many prepared statements one connection keeps.
///
/// `apply` prepares its inserts through the statement cache, because rusqlite's
/// `execute` re-prepares on every call and those calls sit in per-row loops — a 20k
/// rebuild was re-parsing the same eight SQL strings about a million times, which
/// measured as 16 s of a 21 s writer (F-324).
///
/// Set here rather than left to rusqlite's default of 16, because the failure mode
/// of outgrowing it is silent: the ninth, seventeenth or thirty-third distinct
/// statement does not error, it evicts another one and quietly returns the writer to
/// re-preparing on every call. Eight are cached today; this leaves room to add
/// without the addition being the thing that undoes the fix.
const STATEMENT_CACHE: usize = 32;

/// The ordinary durability level of every connection.
pub(crate) const SYNCHRONOUS_NORMAL: &str = "NORMAL";
/// The level used for the few commits that must be on stable storage when they return.
pub(crate) const SYNCHRONOUS_FULL: &str = "FULL";
/// How long a connection waits on a lock.
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(5000);
/// How long closing waits for a lock: for its last batch, and for a checkpoint that a
/// reader is holding up. Also how long the writer waits when it tries a failed batch
/// again by itself, so that a command arriving then, closing among them, is not held up.
const CLOSE_BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);

/// The pragmas, applied to every connection, writer and reader alike.
fn configure(conn: &Connection) -> Result<(), IndexError> {
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    conn.execute_batch(&format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = {SYNCHRONOUS_NORMAL};
         PRAGMA busy_timeout = {};",
        BUSY_TIMEOUT.as_millis()
    ))
    .map_err(sqlite)
}

/// Create every table, index and trigger.
///
/// # Errors
///
/// [`IndexError::Sqlite`] if any statement fails.
pub fn bootstrap(conn: &Connection) -> Result<(), IndexError> {
    conn.execute_batch(DDL).map_err(sqlite)
}

/// Create the schema if this database is empty.
///
/// Idempotent, so opening an existing index is not a special case for the caller.
///
/// # Errors
///
/// [`IndexError::Sqlite`] if the check or the DDL fails.
pub fn bootstrap_if_empty(conn: &Connection) -> Result<(), IndexError> {
    let has_tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'notes'",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if has_tables == 0 {
        bootstrap(conn)?;
    }
    Ok(())
}

/// Decide whether an existing database can be used.
///
/// Everything that is not `Ready` leads to the same action — delete and rebuild — so
/// this deliberately does not try to repair anything.
///
/// # Errors
///
/// Never returns an error for a bad database; a database it cannot make sense of is
/// [`IndexState::Unusable`], which is a value and not a failure.
pub fn inspect(path: &Path) -> Result<IndexState, IndexError> {
    inspect_for(path, None)
}

/// As [`inspect`], and also compare the recorded identity against `vault_root`.
///
/// §3.4 step 5. `vault_root` is the *canonical* root ([`crate::canonical_root`]), not
/// whatever spelling a caller holds — recording one and comparing the other is F-459.
/// Passing `None` skips the comparison, which is what a caller with no vault in hand —
/// a test, or a tool inspecting a database — actually wants.
///
/// A difference is reported as [`IndexState::RootChanged`] and **is not**
/// [`IndexState::Unusable`]: since task #120 nothing rebuilds on this alone. See
/// [`crate::identity`] for what does.
///
/// # Errors
///
/// As [`inspect`].
pub fn inspect_for(path: &Path, vault_root: Option<&str>) -> Result<IndexState, IndexError> {
    if !path.exists() {
        return Ok(IndexState::Absent);
    }

    let unusable = |reason| Ok(IndexState::Unusable { reason });

    let Ok(conn) = open(path) else {
        return unusable(UnusableReason::Unopenable);
    };

    let version: Result<i64, _> = conn.query_row("PRAGMA user_version", [], |row| row.get(0));
    match version {
        Ok(found) if found == INDEX_VERSION => {}
        Ok(_) => return unusable(UnusableReason::IndexVersion),
        Err(_) => return unusable(UnusableReason::Unopenable),
    }

    let state: Result<String, _> =
        conn.query_row("SELECT state FROM index_meta WHERE id = 1", [], |row| {
            row.get(0)
        });
    match state.as_deref() {
        Ok("ready") => {}
        Ok(_) => return unusable(UnusableReason::RebuildInterrupted),
        Err(_) => return unusable(UnusableReason::Corrupt),
    }

    // §3.4 step 5. Read here and decided last: since task #120 a root that differs is
    // not a fault, so it may not short-circuit the count check below — that one IS a
    // fault, and letting a spelling difference hide a torn transaction would trade one
    // silent failure for a worse one.
    let root_change = match vault_root {
        None => None,
        Some(expected) => {
            let recorded: Result<Option<String>, _> = conn.query_row(
                "SELECT vault_root FROM index_meta WHERE id = 1",
                [],
                |row| row.get(0),
            );
            match recorded {
                Ok(Some(found)) if found == expected => None,
                Ok(recorded) => Some(recorded),
                Err(_) => return unusable(UnusableReason::Corrupt),
            }
        }
    };

    // The invariant the DDL asks serat-index to maintain: note_count is updated in
    // the same transaction as any change to the number of notes. A mismatch is a torn
    // transaction, which integrity_check cannot see because the file is structurally
    // fine and semantically wrong.
    let counts: Result<(i64, i64), _> = conn.query_row(
        "SELECT (SELECT count(*) FROM notes), (SELECT note_count FROM index_meta WHERE id = 1)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    );
    match counts {
        Ok((actual, recorded)) if actual == recorded => match root_change {
            None => Ok(IndexState::Ready),
            Some(recorded) => Ok(IndexState::RootChanged { recorded }),
        },
        Ok(_) => unusable(UnusableReason::CountMismatch),
        Err(_) => unusable(UnusableReason::Corrupt),
    }
}

/// Run one write with `synchronous = FULL`, so its commit has reached stable storage
/// when this returns, then put the connection back to the ordinary `NORMAL`.
fn durably<T>(
    conn: &Connection,
    write: impl FnOnce() -> rusqlite::Result<T>,
) -> Result<T, IndexError> {
    conn.pragma_update(None, "synchronous", SYNCHRONOUS_FULL)
        .map_err(sqlite)?;
    let result = write();
    let restored = conn.pragma_update(None, "synchronous", SYNCHRONOUS_NORMAL);
    let value = result.map_err(sqlite)?;
    restored.map_err(sqlite)?;
    Ok(value)
}

/// Have the next open rebuild this index: it takes any state but `ready` as a reason
/// to (architecture 3.1.2, rule 5). Durable, and `clean_close` is left at 0.
pub(crate) fn mark_for_rebuild(conn: &Connection) -> Result<(), IndexError> {
    durably(conn, || {
        conn.execute(
            "UPDATE index_meta SET state = 'building', clean_close = 0 WHERE id = 1",
            [],
        )
    })?;
    Ok(())
}

/// A session opens the index (task #14, architecture §3.1.1 item 6). Returns whether
/// the previous session closed cleanly, and clears `index_meta.clean_close`.
///
/// **The clear is durable before this returns.** That is the whole of why the marker
/// works: commits are not fsynced (`synchronous = NORMAL`), and SQLite's WAL loses a
/// *suffix* of commits on power loss, never a middle. If the clear could be lost, so
/// could every commit after it, and the next open would find `clean_close = 1` over
/// an index that is behind the disk, with nothing to say the catch-up must look at
/// content. Forcing this one commit to `FULL` fsyncs the WAL up to and including it,
/// so a lost commit can only be one made after the marker said "unclean".
///
/// The crash test (`external_change.rs`) shows the clear is *in the log* that survives a
/// rollback; it cannot show it is durable. That half is the `FULL` level, tested in
/// `durably_forces_full_inside_the_write_and_restores_normal_after`.
///
/// Runs on the connection before the writer actor owns it, like `open_or_rebuild`'s
/// adoption of a changed vault root: ADR-0001's single writer is about the actor
/// being the only writer while it runs.
pub(crate) fn begin_session(conn: &Connection) -> Result<bool, IndexError> {
    let clean: i64 = conn
        .query_row(
            "SELECT clean_close FROM index_meta WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if clean != 0 {
        durably(conn, || {
            conn.execute("UPDATE index_meta SET clean_close = 0 WHERE id = 1", [])
        })?;
    }
    Ok(clean != 0)
}

/// How long `conn` waits on a lock from now: briefly, as closing does and a try that
/// nobody asked for, or as usual.
pub(crate) fn wait_for_locks(conn: &Connection, briefly: bool) -> Result<(), IndexError> {
    let wait = if briefly {
        CLOSE_BUSY_TIMEOUT
    } else {
        BUSY_TIMEOUT
    };
    conn.busy_timeout(wait).map_err(sqlite)
}

/// A session closes the index: checkpoint everything into the database file, and only
/// if that completed, durably set `clean_close`. Returns whether the marker was set.
///
/// `false` is not an error. A reader pinning the WAL makes the `TRUNCATE` checkpoint
/// report busy, and then the honest answer is "unclean": the next open does the extra
/// work and nothing is lost. The order matters the other way round too: the marker is
/// set only after the checkpoint has moved every earlier commit into the file.
pub(crate) fn end_session(conn: &Connection) -> Result<bool, IndexError> {
    // A reader pinning the WAL makes the checkpoint wait; closing must not hang for the
    // connection's usual five seconds on a reader that is not going to leave.
    wait_for_locks(conn, true)?;
    let checkpoint = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(sqlite);
    wait_for_locks(conn, false)?;
    let (busy, log, moved) = checkpoint?;
    if busy != 0 || log != moved {
        return Ok(false);
    }
    durably(conn, || {
        conn.execute("UPDATE index_meta SET clean_close = 1 WHERE id = 1", [])
    })?;
    // Best effort: leave no -wal behind. The marker is already durable.
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    Ok(true)
}

pub(crate) fn sqlite(error: rusqlite::Error) -> IndexError {
    use rusqlite::Error::{FromSqlConversionFailure, InvalidColumnType, Utf8Error};
    // A stored value that is not what it has to be does not mend by waiting.
    if matches!(
        error,
        InvalidColumnType(..) | FromSqlConversionFailure(..) | Utf8Error(..)
    ) {
        return IndexError::Corrupt {
            message: error.to_string(),
        };
    }
    IndexError::Sqlite {
        message: error.to_string(),
        code: error.sqlite_error().map(|found| found.extended_code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serat_core::{IndexCause, IndexErrorKind};

    /// TC-226: each result code to its kind and its cause (architecture 3.1.2, rule 1).
    #[test]
    fn every_result_code_has_the_kind_and_cause_the_tables_give_it() {
        use IndexCause::{DiskFull, Other, ReadOnly};
        use IndexErrorKind::{Damaged, Row, Store};
        use rusqlite::ffi;
        let of = |error: rusqlite::Error| {
            let error = sqlite(error);
            (error.kind(), error.cause())
        };
        let locked = (IndexErrorKind::Locked, IndexCause::Locked);
        for (code, expected) in [
            (ffi::SQLITE_BUSY, locked),
            (ffi::SQLITE_BUSY_SNAPSHOT, locked),
            (ffi::SQLITE_LOCKED, locked),
            (ffi::SQLITE_LOCKED_SHAREDCACHE, locked),
            (ffi::SQLITE_FULL, (Store, DiskFull)),
            (ffi::SQLITE_READONLY, (Store, ReadOnly)),
            (ffi::SQLITE_READONLY_DIRECTORY, (Store, ReadOnly)),
            (ffi::SQLITE_PERM, (Store, ReadOnly)),
            (ffi::SQLITE_READONLY_DBMOVED, (Store, Other)),
            (ffi::SQLITE_IOERR, (Store, Other)),
            (ffi::SQLITE_IOERR_WRITE, (Store, Other)),
            (ffi::SQLITE_CANTOPEN, (Store, Other)),
            (ffi::SQLITE_NOMEM, (Store, Other)),
            // Not named in the table.
            (ffi::SQLITE_ERROR, (Store, Other)),
            (ffi::SQLITE_PROTOCOL, (Store, Other)),
            // No result code of SQLite's.
            (250, (Store, Other)),
            (ffi::SQLITE_CONSTRAINT, (Row, Other)),
            (ffi::SQLITE_CONSTRAINT_TRIGGER, (Row, Other)),
            (ffi::SQLITE_TOOBIG, (Row, Other)),
            (ffi::SQLITE_MISMATCH, (Row, Other)),
            (ffi::SQLITE_CORRUPT, (Damaged, Other)),
            (ffi::SQLITE_CORRUPT_VTAB, (Damaged, Other)),
            (ffi::SQLITE_NOTADB, (Damaged, Other)),
        ] {
            let error = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
            assert_eq!(of(error), expected, "result code {code}");
        }
        // An error with no code.
        assert_eq!(of(rusqlite::Error::InvalidQuery), (Store, Other));
        // A stored value of the wrong type, one that does not convert, and text that
        // is not UTF-8.
        let conn = Connection::open_in_memory().expect("open");
        let read = |sql: &str| {
            let error = conn.query_row(sql, [], |row| row.get::<_, String>(0));
            of(error.expect_err("unreadable"))
        };
        assert_eq!(read("SELECT x'00'"), (Damaged, Other));
        assert_eq!(read("SELECT CAST(x'ff' AS TEXT)"), (Damaged, Other));
        let bytes = vec![0xff_u8];
        let utf8 = std::str::from_utf8(&bytes).expect_err("not UTF-8");
        for error in [
            rusqlite::Error::InvalidColumnType(0, "a".into(), rusqlite::types::Type::Blob),
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(utf8),
            ),
            rusqlite::Error::Utf8Error(0, utf8),
        ] {
            assert_eq!(of(error), (Damaged, Other));
        }
    }

    #[test]
    fn durably_forces_full_inside_the_write_and_restores_normal_after() {
        // S4: the crash test shows the clear is in the log, not that it is durable.
        // This is the half it cannot show: the level is FULL while the write runs
        // (2) and NORMAL again afterwards (1).
        let dir = tempfile::tempdir().expect("temp");
        let conn = open(&dir.path().join("t.db")).expect("open");
        let level = || -> i64 {
            conn.query_row("PRAGMA synchronous", [], |row| row.get(0))
                .expect("pragma")
        };
        assert_eq!(level(), 1);
        let inside = durably(&conn, || Ok(level())).expect("durably");
        assert_eq!(inside, 2, "not FULL while the write runs");
        assert_eq!(level(), 1, "not restored to NORMAL");
    }

    #[test]
    fn the_ddl_runs_as_delivered() {
        // architecture.md §4 claims "the full DDL is schema/001_init.sql and runs as
        // delivered". Until this test existed that was an assertion in a document.
        // The system sqlite3 CLI cannot run it — the one on PATH here is the Android
        // platform-tools build, which has no fts5 — so this proves the only thing
        // that matters: it runs against the SQLite this binary links.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("the delivered DDL must run with no statement failing");
    }

    #[test]
    fn the_constant_and_the_ddl_agree_on_the_index_version() {
        // Under ADR-0002 a drift between these costs every user a full reindex, and
        // it would be discovered at runtime by the rebuild firing for no reason.
        let declared = DDL
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("PRAGMA user_version = ")?
                    .trim_end_matches(';')
                    .trim()
                    .parse::<i64>()
                    .ok()
            })
            .expect("schema/001_init.sql must set PRAGMA user_version");

        assert_eq!(
            declared, INDEX_VERSION,
            "schema/001_init.sql sets user_version = {declared} but INDEX_VERSION is \
             {INDEX_VERSION}. Bump both in the same commit (ADR-0002)."
        );

        // And the value the DDL actually leaves behind, not just the text of it.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let applied: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(applied, INDEX_VERSION);
    }

    /// ADR-0018 item 6 (FR-VLT-12): an online-only row has no hash, and a row with no hash
    /// cannot claim to be local, which is what leaving `local` out would do.
    #[test]
    fn a_row_has_an_empty_hash_exactly_when_it_is_not_local() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let insert = |path: &str, columns: &str, values: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO notes (path, kind, mtime, size, {columns})
                     VALUES ('{path}', 'note', 0, 0, {values})"
                ),
                [],
            )
        };
        insert("a.md", "hash", "'h'").expect("local by default");
        insert("b.md", "hash, local", "'', 0").expect("online-only");
        assert!(insert("c.md", "hash", "''").is_err());
        assert!(insert("d.md", "hash, local", "'h', 0").is_err());
        assert!(insert("e.md", "hash, local", "'', 2").is_err());
    }

    #[test]
    fn the_bundled_sqlite_has_fts5() {
        // FR-NAV-02 (note bodies) and, in P2, FR-NAV-08 (the "phrase inside a PDF
        // findable from the note search box" gate) both sit on this. The bundled
        // build is not the host's SQLite, so this asserts a property of what we ship.
        let conn = open_in_memory().expect("open");
        conn.execute_batch("CREATE VIRTUAL TABLE probe USING fts5(body);")
            .expect("the bundled SQLite must have FTS5 compiled in");
    }

    #[test]
    fn foreign_keys_are_on_for_every_connection() {
        // Our bundled libsqlite3-sys happens to compile with DEFAULT_FOREIGN_KEYS, so
        // this is already 1 before we ask. We set it anyway and assert it here,
        // because depending on a vendored build flag is exactly what changes silently
        // at a version bump — and with it off, every ON DELETE CASCADE in the schema
        // becomes decoration and the FTS delete triggers never fire.
        let conn = open_in_memory().expect("open");
        let enabled: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("pragma");
        assert_eq!(enabled, 1);
    }

    #[test]
    fn the_fts_delete_path_keeps_the_index_in_step() {
        // architecture.md §4.4 flags this as the case that breaks quietly: an
        // external-content FTS table keeps returning hits for deleted rows unless the
        // delete trigger fires. The hard version is deleting the PARENT note and
        // letting ON DELETE CASCADE remove the block, because then the trigger only
        // runs if the cascade does.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");

        conn.execute(
            "INSERT INTO notes (id, path, kind, mtime, size, hash) \
             VALUES (1, '10-projects/a.md', 'note', 0, 0, 'h')",
            [],
        )
        .expect("insert note");
        conn.execute(
            "INSERT INTO blocks (id, note_id, ord, kind, text) \
             VALUES (1, 1, 0, 'para', 'the reconciler is idempotent')",
            [],
        )
        .expect("insert block");

        assert_eq!(
            fts_hits(&conn, "reconciler"),
            1,
            "insert trigger did not fire"
        );

        conn.execute("DELETE FROM notes WHERE id = 1", [])
            .expect("delete note");

        let blocks: i64 = conn
            .query_row("SELECT count(*) FROM blocks", [], |row| row.get(0))
            .expect("count");
        assert_eq!(blocks, 0, "ON DELETE CASCADE did not remove the block");
        assert_eq!(
            fts_hits(&conn, "reconciler"),
            0,
            "blocks_fts still matches text whose row no longer exists"
        );

        // Structural check as well as behavioural: an external-content index can
        // disagree with its content table without either looking wrong on its own.
        conn.execute_batch("INSERT INTO blocks_fts(blocks_fts) VALUES ('integrity-check');")
            .expect("fts index must be internally consistent");
    }

    #[test]
    fn an_update_replaces_the_fts_row_rather_than_adding_one() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        conn.execute(
            "INSERT INTO notes (id, path, kind, mtime, size, hash) VALUES (1, 'a.md', 'note', 0, 0, 'h')",
            [],
        )
        .expect("note");
        conn.execute(
            "INSERT INTO blocks (id, note_id, ord, kind, text) VALUES (1, 1, 0, 'para', 'before')",
            [],
        )
        .expect("block");
        conn.execute("UPDATE blocks SET text = 'after' WHERE id = 1", [])
            .expect("update");

        assert_eq!(fts_hits(&conn, "before"), 0, "the old text still matches");
        assert_eq!(fts_hits(&conn, "after"), 1, "the new text does not match");
        conn.execute_batch("INSERT INTO blocks_fts(blocks_fts) VALUES ('integrity-check');")
            .expect("consistent");
    }

    #[test]
    fn an_absent_index_is_absent_rather_than_an_error() {
        let dir = tempfile::tempdir().expect("temp");
        assert_eq!(
            inspect(&dir.path().join("index.db")).expect("inspect"),
            IndexState::Absent
        );
    }

    #[test]
    fn the_version_14_constraints_hold() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        conn.execute_batch(
            "INSERT INTO notes (id, path, kind, mtime, size, hash)
                  VALUES (1, 'a.md', 'note', 0, 0, 'h'), (2, 'b.md', 'note', 0, 0, 'h');
             INSERT INTO types (note_id, name, name_src, spec_json, spec_hash, active)
                  VALUES (1, 'project', 'key', '{}', 'h', 1);
             INSERT INTO types_stale (name) VALUES ('project');",
        )
        .expect("valid rows");
        for refused in [
            // A second active declaration, and an active note that declares nothing.
            "INSERT INTO types (note_id, name, name_src, spec_json, spec_hash, active)
                  VALUES (2, 'project', 'file', '{}', 'h', 1)",
            "INSERT INTO types (note_id, name, name_src, active) VALUES (2, 'x', 'file', 1)",
            // A frontmatter field is never a task's; neither new column has a default.
            "INSERT INTO fields (note_id, key, lit_kind, source, on_task)
                  VALUES (1, 'k', 'text', 'frontmatter', 1)",
            "INSERT INTO fields (note_id, key, lit_kind, source) VALUES (1, 'k', 'text', 'frontmatter')",
            "INSERT INTO fields (note_id, key, source, on_task) VALUES (1, 'k', 'frontmatter', 0)",
        ] {
            assert!(conn.execute(refused, []).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_wrong_index_version_is_unusable() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        {
            let conn = open(&path).expect("open");
            bootstrap(&conn).expect("bootstrap");
            conn.execute_batch("UPDATE index_meta SET state = 'ready'; PRAGMA user_version = 99;")
                .expect("meddle");
        }
        assert_eq!(
            inspect(&path).expect("inspect"),
            IndexState::Unusable {
                reason: UnusableReason::IndexVersion
            }
        );
    }

    #[test]
    fn an_interrupted_rebuild_is_unusable() {
        // state stays 'building' until the first full rebuild commits, so a process
        // killed mid-rebuild leaves a database that must not be trusted.
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        {
            let conn = open(&path).expect("open");
            bootstrap(&conn).expect("bootstrap");
        }
        assert_eq!(
            inspect(&path).expect("inspect"),
            IndexState::Unusable {
                reason: UnusableReason::RebuildInterrupted
            }
        );
    }

    #[test]
    fn a_note_count_that_disagrees_with_the_notes_table_is_unusable() {
        // The invariant the DDL delegates to this crate. A mismatch is a torn
        // transaction: integrity_check passes, because the file is structurally fine
        // and semantically wrong.
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        {
            let conn = open(&path).expect("open");
            bootstrap(&conn).expect("bootstrap");
            conn.execute_batch(
                "INSERT INTO notes (id, path, kind, mtime, size, hash) \
                     VALUES (1, 'a.md', 'note', 0, 0, 'h');
                 UPDATE index_meta SET state = 'ready', note_count = 7;",
            )
            .expect("meddle");
        }
        assert_eq!(
            inspect(&path).expect("inspect"),
            IndexState::Unusable {
                reason: UnusableReason::CountMismatch
            }
        );
    }

    #[test]
    fn a_file_that_is_not_a_database_is_unusable_rather_than_a_panic() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        std::fs::write(&path, b"this is not a database, it is a text file").expect("write");
        assert!(matches!(
            inspect(&path).expect("inspect"),
            IndexState::Unusable { .. }
        ));
    }

    fn fts_hits(conn: &Connection, needle: &str) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM blocks_fts WHERE blocks_fts MATCH ?1",
            [needle],
            |row| row.get(0),
        )
        .expect("fts query")
    }
}
