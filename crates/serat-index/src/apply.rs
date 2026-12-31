//! Turning an [`IndexOp`] into rows.
//!
//! Every function here runs inside a transaction owned by the writer thread. None of
//! them opens a connection, and none is public: the only way to change the index is
//! to send a message to the one writer (ADR-0001).
//!
//! # Why every statement goes through `prepare_cached`
//!
//! `Transaction::execute` prepares its statement afresh on every call, and these
//! calls sit in per-row loops over blocks, fields, links and tasks. A 20,000-note
//! rebuild re-parsed the same eight SQL strings roughly a million times: measured at
//! **16.0 s of a ~21 s writer**, which was the whole of NFR-PRF-04's bottleneck
//! (F-324). `prepare_cached` keys a per-connection cache on the SQL text, so each is
//! parsed once; the same rebuild's apply phase fell to 6.6 s.
//!
//! So `tx.execute(SQL, params)` reads more simply and is the wrong call here. It is
//! also the exact edit someone makes while tidying, which is why the reason lives at
//! the top of the file rather than beside one of the eight. The cache capacity is
//! pinned in `schema::STATEMENT_CACHE` for the same reason: outgrowing it is silent.

use rusqlite::{OptionalExtension, Transaction, params};
use serat_core::{
    Block, BlockKind, ContentHash, Field, FieldOwner, FieldSource, FieldValue, IndexError, IndexOp,
    Link, LinkKind, NoteKind, NoteMeta, ParsedNote, ScalarKind, Task, UnreadReason, VaultPath,
    fold_case,
};

use crate::extraction::{GROUP_BLOCKS, GROUP_BYTES, Key, Write};
use crate::registry::{self, Registry};
use crate::resolve;
use crate::schema::sqlite;

/// How many rows a batch touched, so the caller can decide about `ANALYZE`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Applied {
    /// Notes inserted or replaced.
    pub notes: usize,
    /// Notes removed.
    pub removed: usize,
}

/// Apply one operation.
///
/// `bulk_load` is `true` only while a rebuild is loading (writer.rs's `commit`, driven
/// by `begin_bulk_load`/`end_bulk_load`). It exists solely to gate the per-row link
/// resolve in `upsert_note`/`upsert_asset` — see F-371 on `upsert_note` for why a
/// rebuild must not pay that cost per row.
pub(crate) fn apply(
    tx: &Transaction<'_>,
    op: &IndexOp,
    bulk_load: bool,
    types: &mut Registry,
) -> Result<Applied, IndexError> {
    match op {
        IndexOp::UpsertNote {
            meta,
            parsed,
            unread,
        } => {
            let state = ReadState::Read(*unread);
            upsert_note(
                tx,
                meta,
                &meta.hash.to_hex(),
                state,
                parsed,
                bulk_load,
                types,
            )?;
            Ok(Applied {
                notes: 1,
                removed: 0,
            })
        }
        IndexOp::UpsertAsset { meta } => {
            upsert_asset(tx, meta, &meta.hash.to_hex(), bulk_load, types)?;
            Ok(Applied {
                notes: 1,
                removed: 0,
            })
        }
        IndexOp::UpsertNotLocal {
            path,
            kind,
            size,
            mtime_ms,
        } => {
            // The hash is unused: a path-only row stores '' (ADR-0018 item 6), which
            // `ContentHash` cannot hold, so it is passed beside the meta.
            let meta = NoteMeta {
                path: path.clone(),
                hash: ContentHash::from_bytes([0; 32]),
                kind: *kind,
                size: *size,
                mtime_ms: *mtime_ms,
            };
            match kind {
                NoteKind::Note => {
                    let parsed = ParsedNote {
                        title: Some(path.stem().to_owned()),
                        ..ParsedNote::default()
                    };
                    let state = ReadState::NotLocal;
                    upsert_note(tx, &meta, NO_HASH, state, &parsed, bulk_load, types)?;
                }
                NoteKind::Asset => upsert_asset(tx, &meta, NO_HASH, bulk_load, types)?,
            }
            Ok(Applied {
                notes: 1,
                removed: 0,
            })
        }
        IndexOp::UpsertNotReadable {
            path,
            size,
            mtime_ms,
        } => {
            // As above, the hash in `meta` is unused: the row stores ''.
            let meta = NoteMeta {
                path: path.clone(),
                hash: ContentHash::from_bytes([0; 32]),
                kind: NoteKind::Note,
                size: *size,
                mtime_ms: *mtime_ms,
            };
            let parsed = ParsedNote {
                title: Some(path.stem().to_owned()),
                ..ParsedNote::default()
            };
            let state = ReadState::Read(Some(UnreadReason::NotReadable));
            upsert_note(tx, &meta, NO_HASH, state, &parsed, bulk_load, types)?;
            Ok(Applied {
                notes: 1,
                removed: 0,
            })
        }
        IndexOp::Remove { path } => {
            let (gone, declared) = remove(tx, path)?;
            if let Some(name) = declared {
                types.recompute(tx, &name, bulk_load)?;
            }
            // B1 (architecture §4.5): `ON DELETE SET NULL` unresolved every inbound link;
            // those whose written target also names a remaining note go back to it.
            // Without this the index differs from a rebuild's, which C-02 forbids.
            if gone && !bulk_load {
                resolve_inbound(tx, path)?;
                unpair_sidecar(tx, path)?;
            }
            Ok(Applied {
                notes: 0,
                removed: usize::from(gone),
            })
        }
        IndexOp::Rename { from, to } => {
            rename(tx, from, to, bulk_load, types)?;
            Ok(Applied::default())
        }
        IndexOp::TouchMtime {
            path,
            hash,
            mtime_ms,
        } => {
            tx.prepare_cached("UPDATE notes SET mtime = ?2 WHERE path = ?1 AND hash = ?3")
                .map_err(sqlite)?
                .execute(params![path.as_str(), mtime_ms, hash.to_hex()])
                .map_err(sqlite)?;
            Ok(Applied::default())
        }
    }
}

/// `notes.hash` of a row whose file was never read: it is not stored locally, or the
/// disk refused it. The schema's CHECK ties it to `local = 0` or `not_readable`.
const NO_HASH: &str = "";

/// What a note's row says of its file: `notes.local` and `notes.unread_reason`.
#[derive(Debug, Clone, Copy)]
enum ReadState {
    /// Stored on this machine, and why its text is not indexed, if it is not.
    Read(Option<UnreadReason>),
    /// Online only, so not tried.
    NotLocal,
}

/// `notes.size` from the walk's size; saturating, since a file past `i64::MAX` bytes is
/// not a case to represent, only to survive.
fn size_column(meta: &NoteMeta) -> i64 {
    i64::try_from(meta.size).unwrap_or(i64::MAX)
}

/// Replace every row for a note.
///
/// Delete-then-insert rather than a diff. Blocks are identified by position, so a
/// partial update would have to work out which block moved where — and re-inserting a
/// note's rows inside a transaction that is open anyway is cheaper than being clever.
/// `ON DELETE CASCADE` takes the blocks, fields, links and tasks with the note row,
/// and the FTS triggers follow the blocks.
///
/// # F-371: `bulk_load` gates the per-row resolve below
///
/// Task #13's `resolve_inbound`/`resolve_outbound` calls are correct and necessary for
/// the path they were written for — one save, one note, an `IN (...)` lookup served by
/// `ix_links_unresolved`. They are also shared code (this function is the rebuild's
/// only way to write a note too — architecture.md §3.1's "two paths", corrected by
/// F-371 to name the third), so a cost added here is paid once by a save and roughly
/// forty thousand times by a rebuild over the 20k vault. Measured: `prf04-full-rebuild`
/// burned over 1,269 CPU-seconds without finishing, against a 30 s budget and the
/// ~21–27 s the same job took before this call existed (F-324's baseline).
///
/// The rebuild already runs one full `resolve_links` pass over the whole table after
/// every note is loaded (`rebuild.rs`, after `end_bulk_load`), so the per-row work is
/// not merely expensive there — it is redundant. `bulk_load` skips it for exactly that
/// caller; the save and watcher paths (`bulk_load == false`) are unaffected and still
/// resolve as task #13 intended.
fn upsert_note(
    tx: &Transaction<'_>,
    meta: &NoteMeta,
    hash: &str,
    state: ReadState,
    parsed: &ParsedNote,
    bulk_load: bool,
    types: &mut Registry,
) -> Result<(), IndexError> {
    let (existed, declared_before) = remove(tx, &meta.path)?;

    let word_count: i64 = parsed
        .blocks
        .iter()
        .map(|block| block.text.split_whitespace().count() as i64)
        .sum();

    tx.prepare_cached(
        "INSERT INTO notes (path, file_name, path_fold, file_name_fold,
                            title, type, kind, mtime, size, hash, word_count, local,
                            unread_reason)
         VALUES (?1, ?2, ?8, ?9, ?3, ?4, 'note', ?5, ?10, ?6, ?7, ?11, ?12)",
    )
    .map_err(sqlite)?
    .execute(params![
        meta.path.as_str(),
        // What a bare `[[wikilink]]` or `![[embed]]` names (F-312).
        // With the extension, so one column serves note links (which omit
        // `.md`) and asset embeds (which carry their own) alike.
        meta.path.file_name(),
        parsed.title.as_deref(),
        parsed.note_type.as_deref(),
        meta.mtime_ms,
        hash,
        word_count,
        // The folded keys link resolution compares by (architecture §4.5).
        fold_case(meta.path.as_str()),
        fold_case(meta.path.file_name()),
        size_column(meta),
        matches!(state, ReadState::Read(_)),
        match state {
            ReadState::Read(unread) => unread.map(UnreadReason::as_str),
            ReadState::NotLocal => None,
        },
    ])
    .map_err(sqlite)?;
    let note_id = tx.last_insert_rowid();

    // ADR-0021 decision 2: indexing a type note is the reload, and every later op of
    // this transaction sees it.
    let mut names: Vec<&str> = declared_before.as_deref().into_iter().collect();
    if let Some(declaration) = &parsed.declaration {
        registry::insert(tx, note_id, declaration)?;
        if declared_before.as_deref() != Some(declaration.name.as_str()) {
            names.push(&declaration.name);
        }
    }
    for name in names {
        types.recompute(tx, name, bulk_load)?;
    }

    // Block ord to block id, so fields, links and tasks can name the block they were
    // found in. The parser refers to blocks by position because it has no ids to use.
    let mut block_ids = Vec::with_capacity(parsed.blocks.len());
    for block in &parsed.blocks {
        block_ids.push(insert_block(tx, note_id, block)?);
    }
    // The frontmatter's values, after the last body block so that no body block's
    // `ord` moves (#380). Fields and links of the frontmatter name no block.
    if let Some(properties) = &parsed.properties {
        let block = Block {
            ord: parsed.blocks.iter().map(|b| b.ord + 1).max().unwrap_or(0),
            kind: BlockKind::Frontmatter,
            range: properties.range,
            text: properties.text.clone(),
            heading_path: Vec::new(),
            block_ref: None,
        };
        insert_block(tx, note_id, &block)?;
    }
    let id_of = |ord: Option<u32>| -> Option<i64> {
        ord.and_then(|ord| block_ids.get(ord as usize).copied().flatten())
    };

    for field in &parsed.fields {
        let block_id = id_of(field.block_ord);
        // The parser emits an inline field only for a block that gets a row. Not
        // relied on: the CHECK on `fields` would fail the whole batch (ADR-0021
        // Amendment 1 §5).
        if field.source == FieldSource::Inline && block_id.is_none() {
            eprintln!(
                "serat: index: {}: inline field {:?} has no block; skipped",
                meta.path.as_str(),
                field.key
            );
            continue;
        }
        // A rebuild loads inferred values and coerces once at the end. A task-line
        // field is the task's, and no declaration applies to it.
        let declared = if bulk_load || field.owner != FieldOwner::Note {
            None
        } else {
            types.kind(parsed.note_type.as_deref(), &field.key)
        };
        insert_field(tx, note_id, block_id, field, declared)?;
    }
    // The keys a type could declare whose values were not read (#379).
    for refusal in &parsed.refused {
        let Some(key) = refusal.declarable_key() else {
            continue;
        };
        tx.prepare_cached(
            "INSERT OR IGNORE INTO fields_refused (note_id, key, reason) VALUES (?1, ?2, ?3)",
        )
        .map_err(sqlite)?
        .execute(params![note_id, key, refusal.reason.name()])
        .map_err(sqlite)?;
    }
    let frontmatter_fields: Vec<&Field> = parsed
        .fields
        .iter()
        .filter(|f| f.source == FieldSource::Frontmatter)
        .collect();
    for link in &parsed.links {
        // The frontmatter field whose byte range contains the link, if any (task #86).
        // Frontmatter links belong to no block, so a block link skips the search.
        let field_key = if link.block_ord.is_some() {
            None
        } else {
            frontmatter_fields
                .iter()
                .find(|f| f.range.start <= link.range.start && link.range.end <= f.range.end)
                .map(|f| f.key.as_str())
        };
        insert_link(tx, note_id, id_of(link.block_ord), link, field_key)?;
    }
    for task in &parsed.tasks {
        if let Some(block_id) = id_of(Some(task.block_ord)) {
            insert_task(tx, note_id, block_id, task, &parsed.fields)?;
        }
    }

    // task #13 (FR-NAV-04). The `remove` above deleted the previous row under this
    // path, if there was one, and `ON DELETE SET NULL` nulled every inbound link the
    // cascade could see -- including links this very save is about to restore, since
    // the note comes back under a new rowid. Without this, only a full rebuild ever
    // repairs a backlink to a note that was saved incrementally even once.
    //
    // Skipped during a bulk load (F-371): see this function's doc comment. The
    // rebuild's own full resolve_links pass at the end covers what this would have
    // done, at a fraction of the cost.
    if !bulk_load {
        resolve_inbound(tx, &meta.path)?;
        // A2 only when the path is new (NFR-PRF-03). A content save of an existing
        // path cannot hand it any link it did not already win: INBOUND above has just
        // re-pointed every inbound link through the same best-note rule, and the
        // links that point at a rival were already resolved with this note present.
        // Re-running RIVALS here rewrote every inbound link a second time (679 rows
        // for the highest in-degree note of the 20k vault).
        if !existed {
            resolve_rivals(tx, &meta.path, note_id)?;
        }
        // The note's own outbound links, inserted unresolved just above: point them at
        // whatever they name that already exists. Symmetric with resolve_inbound, and
        // both are needed -- one fixes what this save broke, the other finishes what it
        // could not have done at insert time (a link's own rows do not yet have a
        // dst_note to compare against until they are in the table).
        resolve_outbound(tx, note_id)?;
        // task #17. This note may be an asset's sidecar. The rebuild's one UPDATE
        // (`writer::pair_sidecars`) covers a bulk load.
        pair_note_as_sidecar(tx, &meta.path)?;
    }

    Ok(())
}

/// If `note` is `<asset path>.md` for an asset that exists, record it as that asset's
/// sidecar (FR-BIN-02; ADR-0005). By name alone and byte for byte: `X.PDF` and
/// `x.pdf.md` are not a pair (ADR-0017). One lookup through `notes.path`'s unique index.
fn pair_note_as_sidecar(tx: &Transaction<'_>, note: &VaultPath) -> Result<(), IndexError> {
    let Some(asset) = note.as_str().strip_suffix(".md") else {
        return Ok(());
    };
    tx.prepare_cached("UPDATE notes SET sidecar_path = ?2 WHERE path = ?1 AND kind = 'asset'")
        .map_err(sqlite)?
        .execute(params![asset, note.as_str()])
        .map_err(sqlite)?;
    Ok(())
}

/// The note at `note` is gone or no longer a sidecar: clear the pairing it held. Served
/// by the partial `ix_notes_sidecar`, so it is a probe of at most ~200 entries.
fn unpair_sidecar(tx: &Transaction<'_>, note: &VaultPath) -> Result<(), IndexError> {
    tx.prepare_cached("UPDATE notes SET sidecar_path = NULL WHERE sidecar_path = ?1")
        .map_err(sqlite)?
        .execute(params![note.as_str()])
        .map_err(sqlite)?;
    Ok(())
}

/// The four folded spellings under which a link can name the note at `path`, then
/// each with `.md` appended: the written targets that can reach it
/// (`resolve::RESOLVE_RIVALS`).
///
/// The first four are `resolve`'s matching rule read in reverse: a link's `dst_fold`
/// names a note `n` when `n.path_fold` equals it, or equals it plus `.md`, or -- when
/// the written target has no `/`, i.e. names a file rather than a path (F-312) --
/// `n.file_name_fold` equals it either way. So what could name *this* note is its
/// path, its path without a trailing `.md`, its file name, and its file name without a
/// trailing `.md`. Always four slots, with a duplicate where a spelling does not apply
/// (an asset's path never ends in `.md`), so the SQL text never varies
/// (`schema::STATEMENT_CACHE`'s whole point). Folded here, in Rust, by the function
/// that folded the stored columns: the statements contain no folding of their own.
fn spellings(path: &VaultPath) -> [String; 8] {
    let whole = path.as_str();
    let name = path.file_name();
    let four = [
        whole,
        whole.strip_suffix(".md").unwrap_or(whole),
        name,
        name.strip_suffix(".md").unwrap_or(name),
    ]
    .map(fold_case);
    let [a, b, c, d] = four;
    let [e, f, g, h] = [&a, &b, &c, &d].map(|s| format!("{s}.md"));
    [a, b, c, d, e, f, g, h]
}

/// Point every currently-unresolved link that could name `path` at the note it now
/// identifies. Architecture §4.5 **A1** (a note appears) and **B1** (a note
/// disappears: its orphaned inbound links, nulled by `ON DELETE SET NULL`, are
/// re-pointed at a remaining same-named note or left unresolved).
///
/// Scoped by `dst_fold`, not a pass over the whole `links` table: an incremental save
/// touches one note, and paying for a full scan on every save is what left this path
/// silently skipping FR-NAV-04 in the first place. `ix_links_unresolved`
/// (schema/001_init.sql) keeps the `IN` lookup cheap rather than a table scan wearing
/// an index's name.
fn resolve_inbound(tx: &Transaction<'_>, path: &VaultPath) -> Result<(), IndexError> {
    let s = spellings(path);
    tx.prepare_cached(resolve::RESOLVE_INBOUND)
        .map_err(sqlite)?
        .execute(params![s[0], s[1], s[2], s[3]])
        .map_err(sqlite)?;
    Ok(())
}

/// Architecture §4.5 **A2**: a note appeared at `path`, so links that already resolve
/// to *another* note under the same spelling may now prefer this one as the shorter
/// path. Re-runs the resolver over exactly those links.
///
/// `new_id` is the note that appeared: links already pointing at it are left alone,
/// since rewriting them to the same value is pure cost.
fn resolve_rivals(tx: &Transaction<'_>, path: &VaultPath, new_id: i64) -> Result<(), IndexError> {
    let s = spellings(path);
    tx.prepare_cached(resolve::RESOLVE_RIVALS)
        .map_err(sqlite)?
        .execute(params![
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], new_id
        ])
        .map_err(sqlite)?;
    Ok(())
}

/// Point `note_id`'s own unresolved outbound links at whatever they name that already
/// exists.
///
/// The mirror of `resolve_inbound`, scoped by `src_note` instead of `dst_path` for
/// the same reason: this note's rows are the only ones this save could have made
/// resolvable, so the general pass over every unresolved link in the vault
/// (`writer::resolve_links`, the rebuild's one full pass) is not needed here.
fn resolve_outbound(tx: &Transaction<'_>, note_id: i64) -> Result<(), IndexError> {
    tx.prepare_cached(resolve::RESOLVE_OUTBOUND)
        .map_err(sqlite)?
        .execute(params![note_id])
        .map_err(sqlite)?;
    Ok(())
}

/// A file that is not Markdown: recorded, not parsed.
///
/// Design goal 5. Until an extractor claims it (P2, architecture §7) it has a row, a
/// path and a hash, so it is linkable and queryable even though nothing can search
/// inside it.
fn upsert_asset(
    tx: &Transaction<'_>,
    meta: &NoteMeta,
    hash: &str,
    bulk_load: bool,
    types: &mut Registry,
) -> Result<(), IndexError> {
    let (existed, declared) = remove(tx, &meta.path)?;
    if let Some(name) = declared {
        types.recompute(tx, &name, bulk_load)?;
    }
    // Assets carry a file_name too: `![[report.pdf]]` names one, and §7.3
    // says an asset stays typed, linkable and queryable. Omitting it here
    // silently drops every embed (F-313).
    tx.prepare_cached(
        "INSERT INTO notes (path, file_name, kind, asset_path, mtime, hash,
                            path_fold, file_name_fold, size, sidecar_path, local)
         VALUES (?1, ?2, 'asset', ?1, ?3, ?4, ?5, ?6, ?7,
                 (SELECT s.path FROM notes s WHERE s.path = ?1 || '.md' AND s.kind = 'note'),
                 ?4 <> '')",
    )
    .map_err(sqlite)?
    .execute(params![
        meta.path.as_str(),
        meta.path.file_name(),
        meta.mtime_ms,
        hash,
        fold_case(meta.path.as_str()),
        fold_case(meta.path.file_name()),
        size_column(meta),
    ])
    .map_err(sqlite)?;
    let asset_id = tx.last_insert_rowid();

    // task #17 (FR-BIN-01): MIME from the extension, size from the walk's stat, in the
    // same call on the rebuild and the incremental path. The sidecar subquery above
    // finds a note already present; one that arrives later pairs in `upsert_note`, and
    // a rebuild pairs both orders with one UPDATE after the load.
    tx.prepare_cached("INSERT INTO assets (note_id, mime, bytes) VALUES (?1, ?2, ?3)")
        .map_err(sqlite)?
        .execute(params![
            asset_id,
            serat_core::mime_for_path(meta.path.as_str()),
            meta.size as i64
        ])
        .map_err(sqlite)?;

    // task #13. The remove() above nulled every inbound link the cascade could see,
    // same as upsert_note -- and F-313 is exactly why an asset needs this call too:
    // an embed can name an asset, so an asset's own inbound backlinks are as real a
    // gap as a note's. Assets have no outbound links, so there is no
    // resolve_outbound counterpart here.
    //
    // Skipped during a bulk load (F-371) -- see upsert_note's doc comment.
    if !bulk_load {
        resolve_inbound(tx, &meta.path)?;
        if !existed {
            resolve_rivals(tx, &meta.path, asset_id)?;
        }
    }

    Ok(())
}

/// Delete a note and everything hanging off it. Returns whether a row was there, and
/// the type name it declared if it was a type note; the caller recomputes that name.
fn remove(tx: &Transaction<'_>, path: &VaultPath) -> Result<(bool, Option<String>), IndexError> {
    let declared = registry::declared_name(tx, path.as_str())?;
    let removed = tx
        .prepare_cached("DELETE FROM notes WHERE path = ?1")
        .map_err(sqlite)?
        .execute(params![path.as_str()])
        .map_err(sqlite)?;
    Ok((removed > 0, declared))
}

/// Move a note, keeping its rows and re-resolving the links the move changes.
///
/// The row keeps its id, so its blocks, fields and outbound links stay. What a move
/// changes is which *written targets* name it, so (architecture §4.5):
///
/// 1. set `path`, `file_name` and their folds;
/// 2. unresolve its inbound links -- a link written `[[old/P]]` must stop pointing at
///    the note now at `Q`;
/// 3. **B1** for the old path: those links go to another same-named note, or stay
///    unresolved;
/// 4. **A1 and A2** for the new path: links whose written target names `Q` resolve
///    back to it, and rivals that now lose to the shorter path are re-pointed.
///
/// `title` is left alone: the op carries no parse, and a title taken from the file
/// name is only corrected by the next `UpsertNote` for the new path.
fn rename(
    tx: &Transaction<'_>,
    from: &VaultPath,
    to: &VaultPath,
    bulk_load: bool,
    types: &mut Registry,
) -> Result<(), IndexError> {
    let id: Option<i64> = tx
        .prepare_cached("SELECT id FROM notes WHERE path = ?1")
        .map_err(sqlite)?
        .query_row(params![from.as_str()], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    let Some(id) = id else {
        return Ok(());
    };
    tx.prepare_cached(
        "UPDATE notes SET path = ?2, file_name = ?3, path_fold = ?4, file_name_fold = ?5
          WHERE id = ?1",
    )
    .map_err(sqlite)?
    .execute(params![
        id,
        to.as_str(),
        to.file_name(),
        fold_case(to.as_str()),
        fold_case(to.file_name())
    ])
    .map_err(sqlite)?;
    // task #17. An asset keeps `asset_path` equal to `path`, its MIME follows its new
    // extension, and its sidecar is whatever `<to>.md` is now; a note that was some
    // asset's sidecar stops being one, and may become another's. All no-ops (0 rows)
    // for the common case.
    tx.prepare_cached(
        "UPDATE notes SET asset_path = ?2,
                sidecar_path = (SELECT s.path FROM notes s WHERE s.path = ?2 || '.md' AND s.kind = 'note')
          WHERE id = ?1 AND kind = 'asset'",
    )
    .map_err(sqlite)?
    .execute(params![id, to.as_str()])
    .map_err(sqlite)?;
    // Text read as one type is not the text of another: an asset whose type changes is
    // extracted again.
    let retyped = tx
        .prepare_cached(
            "UPDATE assets SET mime = ?2, extract_state = 'pending', content_hash = NULL,
                    extractor = NULL, extractor_ver = NULL, extracted_at = NULL,
                    extract_error = NULL, page_count = NULL, needs_ocr = NULL, truncated = NULL
              WHERE note_id = ?1 AND mime <> ?2",
        )
        .map_err(sqlite)?
        .execute(params![id, serat_core::mime_for_path(to.as_str())])
        .map_err(sqlite)?;
    if retyped > 0 {
        delete_blocks(tx, id)?;
    }
    // A type note's name may come from its file, and which of two notes of one name
    // is in force goes by path.
    for name in registry::rename(tx, id, to.stem())? {
        types.recompute(tx, &name, bulk_load)?;
    }
    if bulk_load {
        return Ok(());
    }
    unpair_sidecar(tx, from)?;
    pair_note_as_sidecar(tx, to)?;
    tx.prepare_cached("UPDATE links SET dst_note = NULL WHERE dst_note = ?1 AND kind <> 'tag'")
        .map_err(sqlite)?
        .execute(params![id])
        .map_err(sqlite)?;
    resolve_inbound(tx, from)?;
    resolve_inbound(tx, to)?;
    resolve_rivals(tx, to, id)?;
    Ok(())
}

fn delete_blocks(tx: &Transaction<'_>, note_id: i64) -> Result<(), IndexError> {
    tx.prepare_cached("DELETE FROM blocks WHERE note_id = ?1")
        .map_err(sqlite)?
        .execute(params![note_id])
        .map_err(sqlite)?;
    Ok(())
}

/// Delete the first of a note's blocks, as many as one group of the extraction queue
/// may carry. Returns whether it deleted any.
fn clear_blocks(tx: &Transaction<'_>, note_id: i64) -> Result<bool, IndexError> {
    let mut statement = tx
        .prepare_cached(
            "SELECT ord, octet_length(text) FROM blocks WHERE note_id = ?1 ORDER BY ord",
        )
        .map_err(sqlite)?;
    let mut rows = statement.query(params![note_id]).map_err(sqlite)?;
    let (mut upto, mut count, mut bytes) = (None, 0, 0);
    while count < GROUP_BLOCKS
        && let Some(row) = rows.next().map_err(sqlite)?
    {
        let length: Option<i64> = row.get(1).map_err(sqlite)?;
        bytes += usize::try_from(length.unwrap_or(0)).unwrap_or(0);
        if count > 0 && bytes > GROUP_BYTES {
            break;
        }
        upto = Some(row.get::<_, i64>(0).map_err(sqlite)?);
        count += 1;
    }
    drop(rows);
    let Some(upto) = upto else {
        return Ok(false);
    };
    tx.prepare_cached("DELETE FROM blocks WHERE note_id = ?1 AND ord <= ?2")
        .map_err(sqlite)?
        .execute(params![note_id, upto])
        .map_err(sqlite)?;
    Ok(true)
}

/// The path of the asset a write is for, while its row is still `pending` with the
/// same bytes and type. `None` discards the write (ADR-0024 decision 4 item 6).
fn pending_asset(tx: &Transaction<'_>, key: &Key) -> Result<Option<VaultPath>, IndexError> {
    let path: Option<String> = tx
        .prepare_cached(
            "SELECT n.path FROM notes n JOIN assets a ON a.note_id = n.id
              WHERE n.id = ?1 AND n.hash = ?2 AND a.mime = ?3 AND a.extract_state = 'pending'",
        )
        .map_err(sqlite)?
        .query_row(params![key.note_id, key.hash, key.mime], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    Ok(path.and_then(|path| VaultPath::new(&path).ok()))
}

/// Apply one of the extraction queue's writes. Returns whether it applied, and the
/// asset whose state it changed.
pub(crate) fn extraction(
    tx: &Transaction<'_>,
    write: &Write,
) -> Result<(bool, Option<VaultPath>), IndexError> {
    match write {
        Write::Requeue(rows) => {
            let mut requeue = tx
                .prepare_cached(
                    "UPDATE assets SET extract_state = 'pending', extract_error = NULL
                      WHERE note_id = ?1
                        AND EXISTS (SELECT 1 FROM notes WHERE id = ?1 AND hash = ?2)",
                )
                .map_err(sqlite)?;
            for (note_id, hash) in rows {
                requeue.execute(params![note_id, hash]).map_err(sqlite)?;
            }
            Ok((true, None))
        }
        Write::Clear(key) => {
            if pending_asset(tx, key)?.is_none() {
                return Ok((false, None));
            }
            Ok((clear_blocks(tx, key.note_id)?, None))
        }
        Write::Unavailable(key) => {
            let Some(path) = pending_asset(tx, key)? else {
                return Ok((false, None));
            };
            tx.prepare_cached(
                "UPDATE assets SET extract_state = 'unavailable', content_hash = NULL,
                        extractor = NULL, extractor_ver = NULL, extracted_at = NULL,
                        extract_error = NULL, page_count = NULL, needs_ocr = NULL,
                        truncated = NULL
                  WHERE note_id = ?1",
            )
            .map_err(sqlite)?
            .execute(params![key.note_id])
            .map_err(sqlite)?;
            Ok((true, Some(path)))
        }
        Write::Failed {
            key,
            extractor,
            extracted_at,
            error,
        } => {
            let Some(path) = pending_asset(tx, key)? else {
                return Ok((false, None));
            };
            tx.prepare_cached(
                "UPDATE assets SET extract_state = 'failed', content_hash = ?2, extractor = ?3,
                        extractor_ver = ?4, extracted_at = ?5, extract_error = ?6,
                        page_count = NULL, needs_ocr = NULL, truncated = NULL
                  WHERE note_id = ?1",
            )
            .map_err(sqlite)?
            .execute(params![
                key.note_id,
                key.hash,
                extractor.name,
                extractor.version,
                extracted_at,
                error
            ])
            .map_err(sqlite)?;
            Ok((true, Some(path)))
        }
        Write::Blocks {
            key,
            ord,
            blocks,
            done,
        } => {
            let Some(path) = pending_asset(tx, key)? else {
                return Ok((false, None));
            };
            let mut insert = tx
                .prepare_cached(
                    "INSERT INTO blocks (note_id, ord, kind, heading_path, text, heading_level,
                                         locator)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(sqlite)?;
            for (ord, block) in (*ord..).zip(blocks) {
                insert
                    .execute(params![
                        key.note_id,
                        ord,
                        block.kind,
                        joined(&block.heading_path),
                        block.text,
                        block.heading_level,
                        block.locator,
                    ])
                    .map_err(sqlite)?;
            }
            let Some(done) = done else {
                return Ok((true, None));
            };
            tx.prepare_cached(
                "UPDATE assets SET extract_state = 'extracted', content_hash = ?2,
                        extractor = ?3, extractor_ver = ?4, extracted_at = ?5,
                        extract_error = NULL, page_count = ?6, needs_ocr = ?7, truncated = ?8
                  WHERE note_id = ?1",
            )
            .map_err(sqlite)?
            .execute(params![
                key.note_id,
                key.hash,
                done.extractor.name,
                done.extractor.version,
                done.extracted_at,
                done.page_count,
                done.needs_ocr,
                done.truncated,
            ])
            .map_err(sqlite)?;
            Ok((true, Some(path)))
        }
    }
}

/// `blocks.heading_path`.
fn joined(headings: &[String]) -> Option<String> {
    (!headings.is_empty()).then(|| headings.join(" › "))
}

fn insert_block(
    tx: &Transaction<'_>,
    note_id: i64,
    block: &Block,
) -> Result<Option<i64>, IndexError> {
    let Some(kind) = block_kind(&block.kind) else {
        // No column value exists for this kind yet, so the row is not written. See
        // block_kind for what that currently costs and why it is not silent.
        return Ok(None);
    };

    let heading_path = joined(&block.heading_path);

    let heading_level = match &block.kind {
        BlockKind::Heading { level } => Some(i64::from(*level)),
        _ => None,
    };

    tx.prepare_cached(
        "INSERT INTO blocks (note_id, ord, kind, block_ref, heading_path, text, byte_start, byte_end,
                             heading_level)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .map_err(sqlite)?
    .execute(params![
            note_id,
            block.ord,
            kind,
            block.block_ref.as_deref(),
            heading_path,
            block.text,
            block.range.start as i64,
            block.range.end as i64,
            heading_level,
        ],
    )
    .map_err(sqlite)?;
    Ok(Some(tx.last_insert_rowid()))
}

/// The `blocks.kind` value for a parsed block, if the schema has one.
///
/// `blocks.kind` is a CHECK constraint, and two kinds the parser can produce are not
/// in it: thematic breaks and raw HTML. A rule has no text anyone can search for.
/// The `frontmatter` row is made from [`ParsedNote::properties`] (#380).
///
/// **HTML is a real gap.** A raw HTML block holds text people search for — a pasted
/// table, an embedded callout — and dropping it costs those full-text hits, which
/// design goal 5 says should degrade rather than disappear. It is dropped rather than
/// mislabelled as a paragraph because `blocks.kind` meaning "roughly what this is"
/// would be the more expensive lie. Architect has the question of widening the CHECK;
/// the test below pins the current behaviour so the gap is visible rather than
/// discovered later as missing search results.
fn block_kind(kind: &BlockKind) -> Option<&'static str> {
    match kind {
        BlockKind::Heading { .. } => Some("heading"),
        BlockKind::Paragraph => Some("para"),
        BlockKind::ListItem { .. } => Some("list"),
        BlockKind::Task { .. } => Some("task"),
        BlockKind::Code { .. } => Some("code"),
        BlockKind::Quote => Some("quote"),
        BlockKind::Table => Some("table"),
        BlockKind::Frontmatter => Some("frontmatter"),
        BlockKind::Rule | BlockKind::Html => None,
    }
}

/// Write a field: one row per scalar, so a list is many rows with the same key, which
/// is why a list-valued field is filtered with EXISTS rather than joined
/// (architecture §5.2).
///
/// `val_text` always carries the literal as written; the typed column is what the
/// query compiler plans against (architecture §4.2, ADR-0021 decision 4).
fn insert_field(
    tx: &Transaction<'_>,
    note_id: i64,
    block_id: Option<i64>,
    field: &Field,
    declared: Option<ScalarKind>,
) -> Result<(), IndexError> {
    for (value, literal) in field.scalars() {
        let Some((kind, mut num, mut date, mut boolean)) = columns(value) else {
            continue; // a nested list: the parser produces none
        };
        // A declaration reads the literal, never the inferred value (ADR-0021 §4).
        let coerced = declared.map(|d| registry::columns_for(Some(d), kind, literal));
        if let Some(typed) = &coerced {
            num = typed.num;
            date = typed.date.as_deref();
            boolean = typed.boolean.map(i64::from);
        }
        tx.prepare_cached(
            "INSERT INTO fields
                 (note_id, block_id, key, val_text, lit_kind, val_num, val_date, val_bool,
                  source, on_task, byte_start, byte_end)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .map_err(sqlite)?
        .execute(params![
            note_id,
            block_id,
            field.key,
            literal,
            kind,
            num,
            date,
            boolean,
            source_name(field.source),
            i64::from(field.owner != FieldOwner::Note),
            field.value_range.start as i64,
            field.value_range.end as i64,
        ])
        .map_err(sqlite)?;
    }
    Ok(())
}

/// `lit_kind` and the three typed columns for one scalar.
type Columns<'a> = (&'static str, Option<f64>, Option<&'a str>, Option<i64>);

fn columns(value: &FieldValue) -> Option<Columns<'_>> {
    Some(match value {
        FieldValue::Text(_) => ("text", None, None, None),
        FieldValue::Num(number) => ("num", Some(*number), None, None),
        FieldValue::Date(date) => ("date", None, Some(date), None),
        FieldValue::Bool(flag) => ("bool", None, None, Some(i64::from(*flag))),
        FieldValue::List(_) => return None,
    })
}

/// The text of an inferred scalar, as the roll-up stores it.
fn inferred_text(value: &FieldValue) -> Option<String> {
    match value {
        FieldValue::Text(text) | FieldValue::Date(text) => Some(text.clone()),
        FieldValue::Num(number) => Some(number.to_string()),
        FieldValue::Bool(flag) => Some(flag.to_string()),
        FieldValue::List(_) => None,
    }
}

fn source_name(source: serat_core::FieldSource) -> &'static str {
    match source {
        serat_core::FieldSource::Frontmatter => "frontmatter",
        serat_core::FieldSource::Inline => "inline",
    }
}

/// Insert a link, unresolved.
///
/// `dst_note` is left NULL: resolving "which file does `[[Meeting]]` mean" needs the
/// whole vault, and during a rebuild the target may not be indexed yet. Resolution is
/// a pass over `links` after every note exists.
fn insert_link(
    tx: &Transaction<'_>,
    note_id: i64,
    block_id: Option<i64>,
    link: &Link,
    field_key: Option<&str>,
) -> Result<(), IndexError> {
    let kind = match link.kind {
        LinkKind::Wikilink => "wiki",
        LinkKind::Embed => "embed",
        LinkKind::Markdown => "md",
        LinkKind::Tag => "tag",
    };
    tx.prepare_cached(
        "INSERT INTO links (src_note, src_block, dst_path, dst_fold, dst_block_ref, kind, alias, field_key)
         VALUES (?1, ?2, ?3, ?7, ?4, ?5, ?6, ?8)",
    )
    .map_err(sqlite)?
    .execute(params![
        note_id,
        block_id,
        link.target.note,
        link.target.block_ref.as_deref(),
        kind,
        link.target.alias.as_deref(),
        // Stored folded, in Rust, so resolution is a binary `=` (architecture §4.5).
        fold_case(&link.target.note),
        field_key,
    ])
    .map_err(sqlite)?;
    Ok(())
}

/// Insert a task.
///
/// `status` keeps the author's marker so a vault using `/` for in-progress survives a
/// round trip (C-01); `done` is the binary projection `ix_tasks_open` is partial on.
/// The mapping between them is the parser's, not SQL's.
///
/// `byte_start`/`byte_end` are `task.marker_range` — just the character between the
/// brackets, the smallest possible instance of ADR-0008 (F-237). `due`/`owner`/`est`
/// are rolled up from `fields` here rather than parsed by `serat-parse` (F-253,
/// schema/001_init.sql's comment above `CREATE TABLE tasks`): they are ordinary inline
/// fields on the same block, so serat-index reads them off the rows it is already
/// writing in this transaction and needs no Markdown knowledge to do it.
fn insert_task(
    tx: &Transaction<'_>,
    note_id: i64,
    block_id: i64,
    task: &Task,
    fields: &[Field],
) -> Result<(), IndexError> {
    let (due, owner, est) = task_rollup(fields, task.block_ord);
    tx.prepare_cached(
        "INSERT INTO tasks (note_id, block_id, status, done, text, due, owner, est,
                             byte_start, byte_end)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .map_err(sqlite)?
    .execute(params![
        note_id,
        block_id,
        task.marker.to_string(),
        i64::from(task.done),
        task.text,
        due,
        owner,
        est,
        task.marker_range.map(|range| range.start as i64),
        task.marker_range.map(|range| range.end as i64),
    ])
    .map_err(sqlite)?;
    Ok(())
}

/// `due`, `owner` and `est` for one task, read off the fields already parsed for its
/// block — not queried back from the database.
///
/// Only fields that are the task's own: a plain child bullet's are the note's, and a
/// checkbox in a quote has no task row (ADR-0021 Amendment 1 §1). The first
/// occurrence of a key in the file decides, as for the governing row, even when it
/// yields nothing (a list, a `due` that is not a date, or an `est` that is not a
/// number). `due` takes only an inferred date, so a quoted one is text and does not
/// count (ADR-0021 Amendment 2). These keys do not follow declarations (ADR-0021
/// decision 4).
fn task_rollup(fields: &[Field], block_ord: u32) -> (Option<String>, Option<String>, Option<f64>) {
    let first = |key: &str| {
        fields
            .iter()
            .filter(|f| f.owner == FieldOwner::Task && f.block_ord == Some(block_ord))
            .find(|f| f.key == key)
            .map(|f| &f.value)
    };
    (
        match first("due") {
            Some(FieldValue::Date(date)) => Some(date.clone()),
            _ => None,
        },
        first("owner").and_then(inferred_text),
        match first("est") {
            Some(FieldValue::Num(number)) => Some(*number),
            _ => None,
        },
    )
}

/// Keep `index_meta.note_count` in step, in the same transaction as the change.
///
/// The DDL delegates this invariant to this crate, and the cold-start check compares
/// the two: a lag between them is indistinguishable from a torn transaction, so it
/// must never be updated in a later transaction than the rows it counts.
pub(crate) fn sync_note_count(tx: &Transaction<'_>) -> Result<(), IndexError> {
    tx.execute(
        "UPDATE index_meta SET note_count = (SELECT count(*) FROM notes) WHERE id = 1",
        [],
    )
    .map_err(sqlite)?;
    Ok(())
}

/// Mark the index as usable. Only a completed full rebuild may call this.
///
/// Two of the columns written here are not read by anything (F-134), and the
/// difference between them matters:
///
/// * `built_at` is diagnostic. Nothing claims to depend on it and nothing should.
/// * `indexer_version` is **not** diagnostic, and this is the gap. The DDL describes
///   it as "crate version that built it; a bump rebuilds", and no such check exists —
///   §3.4's open check reads `user_version`, `state`, `vault_root` and `note_count`
///   and never this. So a change to what the indexer *extracts*, without a schema
///   change, leaves every stamp step passing over an index whose content is stale:
///   the vault and the schema agree and only the derivation is out of date.
///
/// Raised as a design question rather than fixed here, because `CARGO_PKG_VERSION` is
/// the wrong granularity for it — see the note in `crate::open`.
pub(crate) fn mark_ready(
    tx: &Transaction<'_>,
    vault_root: &str,
    caught_up_from_ms: i64,
) -> Result<(), IndexError> {
    tx.execute(
        "UPDATE index_meta
            SET state = 'ready', vault_root = ?1, built_at = unixepoch(),
                indexer_version = ?2, schema_version = ?3, clean_close = 1,
                caught_up_from_ms = ?4
          WHERE id = 1",
        params![
            vault_root,
            env!("CARGO_PKG_VERSION"),
            crate::INDEX_VERSION,
            caught_up_from_ms
        ],
    )
    .map_err(sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{bootstrap, open_in_memory};
    use serat_core::{ByteRange, ContentHash, FieldSource, NoteKind};

    /// A note with `block_count` blocks (ord 0 the task's, any others plain
    /// paragraphs), so a field can legitimately attach to a block other than the
    /// task's own.
    fn note_with_blocks(
        block_count: u32,
        fields: Vec<Field>,
        tasks: Vec<Task>,
    ) -> (NoteMeta, ParsedNote) {
        let meta = NoteMeta {
            path: VaultPath::new("note.md").expect("path"),
            hash: ContentHash::from_bytes([1u8; 32]),
            kind: NoteKind::Note,
            size: 0,
            mtime_ms: 0,
        };
        let blocks = (0..block_count)
            .map(|ord| Block {
                ord,
                kind: if ord == 0 {
                    BlockKind::Task { depth: 0 }
                } else {
                    BlockKind::Paragraph
                },
                range: ByteRange::new(0, 20),
                text: if ord == 0 {
                    "- [ ] ship it".to_owned()
                } else {
                    "elsewhere".to_owned()
                },
                heading_path: Vec::new(),
                block_ref: None,
            })
            .collect();
        let parsed = ParsedNote {
            blocks,
            fields,
            tasks,
            ..ParsedNote::default()
        };
        (meta, parsed)
    }

    fn note(fields: Vec<Field>, tasks: Vec<Task>) -> (NoteMeta, ParsedNote) {
        note_with_blocks(1, fields, tasks)
    }

    fn field(key: &str, value: FieldValue, block_ord: u32) -> Field {
        let literal = inferred_text(&value).expect("a scalar");
        Field {
            key: key.to_owned(),
            value,
            literals: vec![literal],
            owner: FieldOwner::Task,
            source: FieldSource::Inline,
            range: ByteRange::new(0, 1),
            value_range: ByteRange::new(0, 1),
            block_ord: Some(block_ord),
        }
    }

    fn task(block_ord: u32, marker_range: ByteRange) -> Task {
        Task {
            block_ord,
            done: false,
            marker: ' ',
            text: "ship it".to_owned(),
            range: ByteRange::new(0, 13),
            marker_range: Some(marker_range),
        }
    }

    fn note_named(path: &str, links: Vec<Link>) -> (NoteMeta, ParsedNote) {
        let meta = NoteMeta {
            path: VaultPath::new(path).expect("path"),
            hash: ContentHash::from_bytes([1u8; 32]),
            kind: NoteKind::Note,
            size: 0,
            mtime_ms: 0,
        };
        let parsed = ParsedNote {
            links,
            ..ParsedNote::default()
        };
        (meta, parsed)
    }

    fn link_to(target: &str) -> Link {
        Link {
            kind: LinkKind::Wikilink,
            target: serat_core::LinkTarget {
                note: target.to_owned(),
                heading: None,
                block_ref: None,
                alias: None,
            },
            range: ByteRange::new(0, 1),
            block_ord: None,
        }
    }

    fn unresolved_link_count(tx: &Transaction<'_>) -> i64 {
        tx.query_row(
            "SELECT count(*) FROM links WHERE dst_note IS NULL AND kind <> 'tag'",
            [],
            |row| row.get(0),
        )
        .expect("count")
    }

    #[test]
    fn a_bulk_load_leaves_the_per_row_resolve_to_the_rebuilds_final_pass() {
        // F-371 / task #77. upsert_note's resolve_inbound/resolve_outbound calls are a
        // per-row cost, and this crate has exactly one caller for whom "per row" means
        // "roughly forty thousand times" (a full rebuild). During a bulk load
        // (bulk_load == true) they must not run at all -- correctness there is the
        // rebuild's own full resolve_links pass at the end, not this function. This
        // test is the guard against silently dropping the `if !bulk_load` gate: with
        // it removed, both links below would resolve immediately and the two
        // assertions after the bulk-load inserts would fail.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let (meta_a, parsed_a) = note_named("a.md", vec![link_to("b")]);
        let (meta_b, parsed_b) = note_named("b.md", vec![link_to("a")]);

        upsert_note(
            &tx,
            &meta_a,
            &meta_a.hash.to_hex(),
            ReadState::Read(None),
            &parsed_a,
            true,
            &mut Registry::default(),
        )
        .expect("upsert a (bulk)");
        upsert_note(
            &tx,
            &meta_b,
            &meta_b.hash.to_hex(),
            ReadState::Read(None),
            &parsed_b,
            true,
            &mut Registry::default(),
        )
        .expect("upsert b (bulk)");
        assert_eq!(
            unresolved_link_count(&tx),
            2,
            "a bulk load resolved links per row instead of leaving that to the \
             rebuild's own full pass"
        );

        // Off bulk load, the same shape resolves immediately, as task #13 intended.
        let (meta_c, parsed_c) = note_named("c.md", vec![link_to("d")]);
        let (meta_d, parsed_d) = note_named("d.md", vec![link_to("c")]);
        upsert_note(
            &tx,
            &meta_c,
            &meta_c.hash.to_hex(),
            ReadState::Read(None),
            &parsed_c,
            false,
            &mut Registry::default(),
        )
        .expect("upsert c (incremental)");
        upsert_note(
            &tx,
            &meta_d,
            &meta_d.hash.to_hex(),
            ReadState::Read(None),
            &parsed_d,
            false,
            &mut Registry::default(),
        )
        .expect("upsert d (incremental)");
        assert_eq!(
            unresolved_link_count(&tx),
            2,
            "expected exactly the two bulk-load links still unresolved; the \
             incremental pair above should have resolved each other"
        );
    }

    #[test]
    fn a_task_records_its_marker_range() {
        // F-237. Task::marker_range exists and is written by nobody until this;
        // tasks had no column to be written to at all.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let (meta, parsed) = note(Vec::new(), vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let (start, end): (i64, i64) = tx
            .query_row(
                "SELECT byte_start, byte_end FROM tasks WHERE note_id = (SELECT id FROM notes WHERE path = 'note.md')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("row");
        assert_eq!((start, end), (6, 7));
    }

    /// A box the parser could not place is stored as no range, not as a guess (#401).
    #[test]
    fn a_task_without_a_marker_range_stores_none() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let mut unplaced = task(0, ByteRange::new(6, 7));
        unplaced.marker_range = None;
        let (meta, parsed) = note(Vec::new(), vec![unplaced]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let range: (Option<i64>, Option<i64>) = tx
            .query_row("SELECT byte_start, byte_end FROM tasks", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .expect("row");
        assert_eq!(range, (None, None));
    }

    #[test]
    fn a_task_rolls_up_due_owner_and_est_from_its_own_block() {
        // F-253. due/owner/est are ordinary inline fields on the task's block,
        // denormalised onto the task row by serat-index rather than parsed as task
        // properties (schema/001_init.sql's comment above CREATE TABLE tasks).
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let fields = vec![
            field("due", FieldValue::Date("2024-01-01".to_owned()), 0),
            field("owner", FieldValue::Text("alex".to_owned()), 0),
            field("est", FieldValue::Num(2.5), 0),
        ];
        let (meta, parsed) = note(fields, vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let (due, owner, est): (String, String, f64) = tx
            .query_row(
                "SELECT due, owner, est FROM tasks WHERE note_id = (SELECT id FROM notes WHERE path = 'note.md')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("row");
        assert_eq!(due, "2024-01-01");
        assert_eq!(owner, "alex");
        assert!((est - 2.5).abs() < f64::EPSILON);
    }

    #[test]
    fn a_field_on_a_different_block_does_not_roll_up() {
        // The rollup must key on the task's own block_ord — a due:: on some other
        // block in the note is not this task's due date.
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let fields = vec![field("due", FieldValue::Date("2024-01-01".to_owned()), 1)];
        let (meta, parsed) = note_with_blocks(2, fields, vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let due: Option<String> = tx
            .query_row(
                "SELECT due FROM tasks WHERE note_id = (SELECT id FROM notes WHERE path = 'note.md')",
                [],
                |row| row.get(0),
            )
            .expect("row");
        assert_eq!(due, None, "a field on a different block rolled up anyway");
    }

    #[test]
    fn a_task_with_no_matching_fields_leaves_due_owner_est_null() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let (meta, parsed) = note(Vec::new(), vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let (due, owner, est): (Option<String>, Option<String>, Option<f64>) = tx
            .query_row(
                "SELECT due, owner, est FROM tasks WHERE note_id = (SELECT id FROM notes WHERE path = 'note.md')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("row");
        assert_eq!((due, owner, est), (None, None, None));
    }

    #[test]
    fn the_task_rollup_takes_the_first_occurrence() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let fields = vec![
            field("due", FieldValue::Date("2024-01-01".to_owned()), 0),
            field("due", FieldValue::Date("2025-05-05".to_owned()), 0),
            field("est", FieldValue::Text("soon".to_owned()), 0),
            field("est", FieldValue::Num(2.0), 0),
        ];
        let (meta, parsed) = note(fields, vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let (due, est): (String, Option<f64>) = tx
            .query_row("SELECT due, est FROM tasks", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .expect("row");
        assert_eq!((due.as_str(), est), ("2024-01-01", None));
    }

    #[test]
    fn a_task_due_that_is_not_a_date_is_null() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        // Each inner slice is one task's `due` values, in file order.
        let inferred = serat_core::coerce::infer;
        let cases = [
            vec![inferred("soon")],
            vec![inferred("true")],
            vec![inferred("2026")],
            // `"2026-01-09"`: the parser drops the quotes and keeps it text.
            vec![FieldValue::Text("2026-01-09".to_owned())],
            vec![FieldValue::List(vec![inferred("2026-01-09")])],
            vec![inferred("soon"), inferred("2026-01-09")],
            vec![inferred("2026-01-09")],
            vec![inferred("2026-01-09 10:00")],
        ];
        let mut fields = Vec::new();
        let mut tasks = Vec::new();
        for (ord, values) in (0..).zip(&cases) {
            for value in values {
                let literals = match value {
                    FieldValue::List(items) => items.iter().filter_map(inferred_text).collect(),
                    scalar => inferred_text(scalar).into_iter().collect(),
                };
                fields.push(Field {
                    literals,
                    value: value.clone(),
                    ..field("due", FieldValue::Bool(false), ord)
                });
            }
            tasks.push(task(ord, ByteRange::new(6, 7)));
        }
        let (meta, parsed) = note_with_blocks(8, fields, tasks);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let texts = |sql: &str| -> Vec<Option<String>> {
            tx.prepare(sql)
                .expect("prepare")
                .query_map([], |row| row.get(0))
                .expect("query")
                .collect::<Result<_, _>>()
                .expect("rows")
        };
        let dated = |text: &str| Some(text.to_owned());
        assert_eq!(
            texts("SELECT due FROM tasks ORDER BY id"),
            [
                None,
                None,
                None,
                None,
                None,
                None,
                dated("2026-01-09"),
                dated("2026-01-09T10:00"),
            ]
        );
        // The column compares by text, which is what made `soon` come after today.
        assert_eq!(
            texts("SELECT due FROM tasks WHERE due > '2026-01-09' ORDER BY id"),
            [dated("2026-01-09T10:00")]
        );
        assert_eq!(
            texts("SELECT due FROM tasks WHERE due < '2026-03-01' ORDER BY id"),
            [dated("2026-01-09"), dated("2026-01-09T10:00")]
        );
    }

    #[test]
    fn only_the_tasks_own_fields_roll_up_and_on_task_marks_both_task_owners() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let owned = |key: &str, owner| Field {
            owner,
            ..field(key, FieldValue::Text("x".to_owned()), 0)
        };
        let fields = vec![
            owned("note", FieldOwner::Note),
            owned("owner", FieldOwner::UnlistedTask),
        ];
        let (meta, parsed) = note(fields, vec![task(0, ByteRange::new(6, 7))]);
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let rows: String = tx
            .query_row(
                "SELECT group_concat(key || '=' || on_task) FROM fields ORDER BY id",
                [],
                |row| row.get(0),
            )
            .expect("fields");
        assert_eq!(rows, "note=0,owner=1");
        let owner: Option<String> = tx
            .query_row("SELECT owner FROM tasks", [], |row| row.get(0))
            .expect("row");
        assert_eq!(owner, None);
    }

    #[test]
    fn a_field_row_keeps_the_literal_its_kind_and_one_typed_column() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        let list = Field {
            value: FieldValue::List(vec![
                FieldValue::Num(7.0),
                FieldValue::Date("2026-01-09T10:00".to_owned()),
                FieldValue::Text("2026".to_owned()),
                FieldValue::Bool(true),
            ]),
            literals: ["007", "2026-01-09 10:00", "2026", "True"]
                .map(str::to_owned)
                .to_vec(),
            owner: FieldOwner::Note,
            ..field("k", FieldValue::Num(0.0), 0)
        };
        let (meta, parsed) = note(vec![list], Vec::new());
        upsert_note(
            &tx,
            &meta,
            &meta.hash.to_hex(),
            ReadState::Read(None),
            &parsed,
            false,
            &mut Registry::default(),
        )
        .expect("upsert");

        let rows: String = tx
            .query_row(
                "SELECT group_concat(val_text || '/' || lit_kind || '/' ||
                        coalesce(val_num, val_date, val_bool, '-'), ';')
                   FROM (SELECT * FROM fields ORDER BY id)",
                [],
                |row| row.get(0),
            )
            .expect("fields");
        assert_eq!(
            rows,
            "007/num/7.0;2026-01-09 10:00/date/2026-01-09T10:00;2026/text/-;True/bool/1"
        );
    }

    #[test]
    fn an_inline_field_without_a_block_is_skipped_and_the_batch_commits() {
        let conn = open_in_memory().expect("open");
        bootstrap(&conn).expect("bootstrap");
        let tx = conn.unchecked_transaction().expect("tx");

        // Ord 9 names no block, as a field in a block that gets no row would.
        let (meta, parsed) = note(
            vec![
                field("lost", FieldValue::Num(1.0), 9),
                field("kept", FieldValue::Num(2.0), 0),
            ],
            Vec::new(),
        );
        for op in [
            IndexOp::UpsertNote {
                meta,
                parsed: Box::new(parsed),
                unread: None,
            },
            IndexOp::UpsertNote {
                meta: note_named("other.md", Vec::new()).0,
                parsed: Box::default(),
                unread: None,
            },
        ] {
            apply(&tx, &op, false, &mut Registry::default()).expect("apply");
        }
        tx.commit().expect("commit");

        let (notes, keys): (i64, String) = conn
            .query_row(
                "SELECT (SELECT count(*) FROM notes), (SELECT group_concat(key) FROM fields)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("row");
        assert_eq!((notes, keys.as_str()), (2, "kept"));
    }
}
