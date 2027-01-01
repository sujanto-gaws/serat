//! One bad operation is set aside and the rest of its batch is committed (task #423,
//! architecture 3.1.2 rule 2; FR-VLT-04, NFR-REL-01; ADR-0015).
//!
//! The writer comes here only after a batch has failed: with *Row*, or with an error the
//! table of kinds does not name, once the batch has stood for [`UNNAMED_AFTER`].

use std::time::Duration;

use rusqlite::{Connection, Transaction};
use serat_core::{
    Block, BlockKind, ByteRange, ContentHash, Field, FieldOwner, FieldSource, FieldValue,
    IndexError, IndexErrorKind, IndexOp, Link, LinkKind, LinkTarget, NoteKind, NoteMeta,
    ParsedNote, UnreadReason, VaultPath,
};

use crate::apply;
use crate::registry::Registry;
use crate::schema::sqlite;
use crate::writer::{FaultInjector, write_transaction};

/// How long a batch is held before an error the table does not name is looked at as an
/// operation's. Less than the ten seconds after which the user is told.
pub(crate) const UNNAMED_AFTER: Duration = Duration::from_secs(5);

/// `notes.hash` of a note's row by name that stands for an operation set aside: no file
/// has it, so every comparison tries the note again.
pub(crate) const SET_ASIDE_HASH: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// What became of a batch that committed.
#[derive(Default)]
pub(crate) struct Stored {
    pub(crate) touched: usize,
    pub(crate) types: Registry,
    /// The places in the batch of the operations that did not write what they came to
    /// write, nor a row by name in its stead.
    pub(crate) left_out: Vec<usize>,
    /// The places in the batch of the notes' operations for which not even the row by
    /// name could be stored, in order.
    pub(crate) unstored: Vec<usize>,
    /// A row stayed that may look up to date: the window must not move.
    pub(crate) gap: bool,
    /// How many operations were set aside, and the first of their result codes.
    pub(crate) set_aside: usize,
    pub(crate) code: Option<i32>,
}

/// Whether `error` is taken for the fault of the operation that met it.
pub(crate) fn operations_fault(error: &IndexError, unnamed_too: bool) -> bool {
    error.kind() == IndexErrorKind::Row || (unnamed_too && error.unnamed())
}

/// The batch again, in one transaction with a savepoint around each operation.
///
/// # Errors
///
/// Whatever ends the pass, with nothing of it stored: an error that is no operation's,
/// one after which SQLite has rolled the transaction back, and in a rebuild an operation
/// that cannot even be replaced.
pub(crate) fn second_pass(
    conn: &Connection,
    batch: &[IndexOp],
    types: Option<&Registry>,
    unnamed_too: bool,
    bulk_load: bool,
    reopen: bool,
    fault: &FaultInjector,
) -> Result<Stored, IndexError> {
    fault.before_second_pass();
    let tx = write_transaction(conn)?;
    let mut stored = Stored {
        types: match types {
            Some(types) => types.clone(),
            None => Registry::load(&tx)?,
        },
        ..Stored::default()
    };
    if unnamed_too {
        try_the_test_note(&tx, bulk_load, &stored.types, fault)?;
    }
    for (place, op) in batch.iter().enumerate() {
        let error = match alone(&tx, op, unnamed_too, bulk_load, &mut stored.types, fault)? {
            Ok(touched) => {
                stored.touched += touched;
                fault.after_second_pass_operation()?;
                continue;
            }
            Err(error) => error,
        };
        stored.set_aside += 1;
        if let IndexError::Sqlite { code, .. } = &error {
            stored.code = stored.code.or(*code);
        }
        let (instead, note) = match op {
            IndexOp::UpsertNote { meta, .. } => (Some(row_by_name(meta)), true),
            // It is the row by name already.
            IndexOp::UpsertNotReadable { .. } => (None, true),
            // A binary without a row is tried in every comparison.
            IndexOp::UpsertAsset { meta } => {
                let path = meta.path.clone();
                (Some(IndexOp::Remove { path }), false)
            }
            // The row at the new path is what the rename most likely fails on.
            IndexOp::Rename { to, .. } => (Some(IndexOp::Remove { path: to.clone() }), false),
            // The row, or its absence, differs from the disk: the comparison finds it.
            IndexOp::Remove { .. }
            | IndexOp::UpsertNotLocal { .. }
            | IndexOp::TouchMtime { .. } => {
                stored.left_out.push(place);
                continue;
            }
        };
        let replaced = match &instead {
            Some(instead) => {
                let replaced = alone(
                    &tx,
                    instead,
                    unnamed_too,
                    bulk_load,
                    &mut stored.types,
                    fault,
                )?;
                replaced.map(|touched| stored.touched += touched).is_ok()
            }
            None => false,
        };
        if !replaced && bulk_load {
            return Err(error);
        }
        // A `Rename` is not what was asked for, whatever became of the row at `to`.
        if !replaced || matches!(op, IndexOp::Rename { .. } | IndexOp::UpsertAsset { .. }) {
            stored.left_out.push(place);
        }
        if !replaced {
            stored.gap = true;
            if note {
                stored.unstored.push(place);
            }
        }
    }
    // From here on no error names an operation, so *Row* counts as *Store*.
    (|| {
        apply::sync_note_count(&tx)?;
        if reopen {
            tx.execute("UPDATE index_meta SET clean_close = 0 WHERE id = 1", [])
                .map_err(sqlite)?;
        }
        fault.before_second_commit()?;
        tx.commit().map_err(sqlite)
    })()
    .map_err(no_operations)?;
    Ok(stored)
}

fn no_operations(error: IndexError) -> IndexError {
    match &error {
        IndexError::Sqlite { message, .. } if error.kind() == IndexErrorKind::Row => {
            IndexError::Sqlite {
                message: message.clone(),
                code: None,
            }
        }
        _ => error,
    }
}

/// `op` in a savepoint of its own. The inner error is `op`'s, and it has been rolled back
/// alone, the registry with it; the outer one ends the pass.
fn alone(
    tx: &Transaction<'_>,
    op: &IndexOp,
    unnamed_too: bool,
    bulk_load: bool,
    types: &mut Registry,
    fault: &FaultInjector,
) -> Result<Result<usize, IndexError>, IndexError> {
    // The writer's copy goes back with the savepoint; a mark an earlier operation set
    // is in the copy that comes back.
    let before = types.clone();
    tx.execute_batch("SAVEPOINT operation").map_err(sqlite)?;
    let applied = fault
        .operation(Some(op))
        .and_then(|()| apply::apply(tx, op, bulk_load, types));
    match applied {
        Ok(applied) => {
            tx.execute_batch("RELEASE operation").map_err(sqlite)?;
            Ok(Ok(applied.notes + applied.removed))
        }
        // SQLite may have rolled the whole transaction back by itself.
        Err(error) if operations_fault(&error, unnamed_too) && !tx.is_autocommit() => {
            tx.execute_batch("ROLLBACK TO operation; RELEASE operation")
                .map_err(sqlite)?;
            *types = before;
            Ok(Err(error))
        }
        Err(error) => Err(error),
    }
}

/// The bare row of a note Serat could not read (#402): the name, and nothing the note
/// says.
fn row_by_name(meta: &NoteMeta) -> IndexOp {
    IndexOp::UpsertNote {
        meta: NoteMeta {
            hash: ContentHash::from_bytes([0; 32]),
            ..meta.clone()
        },
        parsed: Box::new(ParsedNote {
            title: Some(meta.path.stem().to_owned()),
            ..ParsedNote::default()
        }),
        unread: Some(UnreadReason::ParserFailed),
    }
}

/// Store a small note of the index's own, with a heading, a link and a field, as any
/// note is stored, and take it back. Where that fails, the fault is the store's or the
/// schema's, and there is nothing to set aside.
fn try_the_test_note(
    tx: &Transaction<'_>,
    bulk_load: bool,
    types: &Registry,
    fault: &FaultInjector,
) -> Result<(), IndexError> {
    let range = ByteRange::new(0, 1);
    let path = VaultPath::new("serat-test-note.md").map_err(|error| IndexError::Io {
        message: error.to_string(),
    })?;
    let note = IndexOp::UpsertNote {
        meta: NoteMeta {
            path,
            hash: ContentHash::from_bytes([1; 32]),
            kind: NoteKind::Note,
            size: 1,
            mtime_ms: 0,
        },
        parsed: Box::new(ParsedNote {
            title: Some("serat-test-note".to_owned()),
            blocks: vec![Block {
                ord: 0,
                kind: BlockKind::Heading { level: 1 },
                range,
                text: "serattestnote".to_owned(),
                heading_path: Vec::new(),
                block_ref: None,
            }],
            fields: vec![Field {
                key: "serat-test".to_owned(),
                value: FieldValue::Text("x".to_owned()),
                literals: vec!["x".to_owned()],
                source: FieldSource::Inline,
                range,
                value_range: range,
                block_ord: Some(0),
                owner: FieldOwner::Note,
            }],
            links: vec![Link {
                kind: LinkKind::Wikilink,
                target: LinkTarget::note("serat-test-note"),
                range,
                block_ord: Some(0),
            }],
            ..ParsedNote::default()
        }),
        unread: None,
    };
    tx.execute_batch("SAVEPOINT test_note").map_err(sqlite)?;
    fault
        .operation(None)
        .and_then(|()| apply::apply(tx, &note, bulk_load, &mut types.clone()))?;
    tx.execute_batch("ROLLBACK TO test_note; RELEASE test_note")
        .map_err(sqlite)
}
