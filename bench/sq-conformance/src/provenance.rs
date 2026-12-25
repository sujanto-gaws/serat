//! conformance.md §4: what a writable cell carries (lowering.md §6). The table's
//! assertions are prose, so each case is written out here by name; a case the
//! document has and this file does not is a failure.

use rusqlite::types::Value as Sql;

use crate::exec::{self, Row};
use crate::fixture::Fixture;

fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(what.to_owned()) }
}

fn is_text(value: &Sql, want: &str) -> bool {
    matches!(value, Sql::Text(t) if t == want)
}

fn is_int(value: &Sql, want: i64) -> bool {
    *value == Sql::Integer(want)
}

/// `note_id` and `base_hash` of the row are those of the note at `path`, and the
/// hash is that of the file's bytes.
fn belongs_to(fixture: &Fixture, row: &Row, path: &str) -> Result<(), String> {
    let id = fixture.note_id(path)?;
    let indexed: Sql = fixture
        .conn
        .query_row("SELECT hash FROM notes WHERE id = ?1", [id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(fixture.vault.path().join(path)).map_err(|e| e.to_string())?;
    let hash = blake3::hash(&bytes);
    let of_file = match &indexed {
        Sql::Blob(b) => b.as_slice() == hash.as_bytes(),
        Sql::Text(t) => t == hash.to_hex().as_str(),
        _ => false,
    };
    check(is_int(&row.get("note_id")?, id), "note_id")?;
    check(row.get("base_hash")? == indexed, "base_hash")?;
    check(of_file, "notes.hash is not the file's")
}

/// Run one case of §4.
///
/// # Errors
///
/// The first assertion that does not hold.
pub fn run(fixture: &Fixture, name: &str, query: &str) -> Result<(), String> {
    let compiled = exec::compiled(fixture, query, None, &[])
        .map_err(|e| format!("refused: {:?}", exec::described(query, &e)))?;
    exec::one_statement(&fixture.conn, &compiled.sql)?;
    let rows = exec::run(fixture, &compiled)?.rows;
    let first = || rows.first().ok_or_else(|| "no rows".to_owned());
    let one = || {
        check(rows.len() == 1, &format!("{} rows, not one", rows.len()))?;
        first()
    };
    let anchored = compiled.columns.first().is_some_and(|c| c.anchor);
    match name {
        "anchor-present" => {
            let row = one()?;
            check(anchored, "no anchor")?;
            check(is_int(&row.get("patchable")?, 1), "patchable")?;
            belongs_to(fixture, row, "projects/borealis.md")?;
            check(is_int(&row.get("c1_n")?, 1), "c1_n")?;
            let Sql::Integer(fid) = row.get("c1_fid")? else {
                return Err("c1_fid is NULL".to_owned());
            };
            let (note, start, end): (i64, u32, u32) = fixture
                .conn
                .query_row(
                    "SELECT note_id, byte_start, byte_end FROM fields WHERE id = ?1",
                    [fid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|e| e.to_string())?;
            check(row.get("note_id")? == Sql::Integer(note), "c1_fid's note")?;
            let bytes = std::fs::read(fixture.vault.path().join("projects/borealis.md"))
                .map_err(|e| e.to_string())?;
            check(
                bytes.get(start as usize..end as usize) == Some(b"doing".as_slice()),
                "the byte range does not hold `doing`",
            )
        }
        "anchor-absent" => {
            let row = one()?;
            check(anchored, "no anchor")?;
            check(
                is_text(&row.get("path")?, "projects/cygnus.md"),
                "not Cygnus",
            )?;
            check(row.get("c1_fid")? == Sql::Null, "c1_fid")?;
            check(is_int(&row.get("c1_n")?, 0), "c1_n")
        }
        "anchor-repeated" => {
            let row = one()?;
            check(is_text(&row.get("c1")?, "active"), "c1")?;
            check(is_int(&row.get("c1_n")?, 2), "c1_n")
        }
        "anchor-task-rows" => {
            let row = one()?;
            check(
                exec::cell(&row.get("c1")?, None) == exec::number(5.0),
                "c1 is not 5",
            )?;
            check(is_int(&row.get("c1_n")?, 1), "c1_n")
        }
        "anchor-uncoerced" => {
            let row = one()?;
            check(row.get("c1")? == Sql::Null, "c1")?;
            check(is_text(&row.get("c1_raw")?, "soon"), "c1_raw")?;
            check(row.get("c1_fid")? != Sql::Null, "c1_fid")
        }
        "anchor-sidecar" => {
            let row = one()?;
            check(is_text(&row.get("path")?, "files/lease.pdf"), "path")?;
            belongs_to(fixture, row, "files/lease.pdf.md")
        }
        "anchor-bare-asset" => {
            let row = one()?;
            check(is_text(&row.get("path")?, "files/photo.png"), "path")?;
            check(is_int(&row.get("patchable")?, 0), "patchable")
        }
        "anchor-none" => {
            first()?;
            check(compiled.columns.iter().all(|c| !c.anchor), "an anchor")?;
            check(
                rows[0].cells.iter().all(|(n, _)| !n.ends_with("_fid")),
                "a fid column",
            )
        }
        "anchor-task" => {
            first()?;
            check(
                rows.iter()
                    .all(|r| matches!(r.get("task_id"), Ok(Sql::Integer(_)))),
                "task_id",
            )
        }
        _ => Err("conformance.md §4 has a case the runner does not implement".to_owned()),
    }
}
