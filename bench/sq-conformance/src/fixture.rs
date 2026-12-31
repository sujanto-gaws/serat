//! The fixture of conformance.md §2, written to disk and indexed by serat-index
//! (§1 step 1).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags};
use serat_core::SchemaProvider;
use serat_core::schema::TypeSpec;
use serat_index::{Registry, index_path, rebuild};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;
use tempfile::TempDir;

use crate::doc::Doc;

/// 2026-03-01T00:00Z, every file's modification time.
const MTIME: u64 = 1_772_323_200;

/// An indexed copy of the fixture. The directories live as long as this does.
#[derive(Debug)]
pub struct Fixture {
    /// The vault.
    pub vault: TempDir,
    _index: TempDir,
    /// The index, read-only.
    pub conn: Connection,
    /// The registry serat-index loaded from the type notes.
    pub registry: Registry,
}

fn text<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

fn write(root: &Path, path: &str, bytes: &[u8]) -> Result<(), String> {
    let full = root.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).map_err(text(path))?;
    }
    std::fs::write(&full, bytes).map_err(text(path))?;
    // Windows needs a handle with write access to set a time.
    let file: File = OpenOptions::new()
        .write(true)
        .open(&full)
        .map_err(text(path))?;
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(MTIME))
        .map_err(text(path))
}

/// The type note of ADR-0021 decision 1 for `spec`.
fn type_note(spec: &TypeSpec) -> String {
    let mut out = format!("---\ntype: type\nname: {}\nfields:\n", spec.name);
    for field in &spec.fields {
        let kind = field.kind.declared_name();
        let declared = if field.list { "list" } else { kind };
        out.push_str(&format!("  - name: {}\n    type: {declared}\n", field.name));
        if field.list {
            out.push_str(&format!("    items: {kind}\n"));
        }
        if let Some(values) = &field.values {
            out.push_str(&format!("    values: [{}]\n", values.join(", ")));
        }
    }
    out.push_str("---\n");
    out
}

/// The word a type note writes for a kind.
trait Declared {
    fn declared_name(&self) -> &'static str;
}

impl Declared for serat_core::ScalarKind {
    fn declared_name(&self) -> &'static str {
        ["text", "number", "date", "boolean"]
            .into_iter()
            .find(|word| Self::from_declared(word) == Some(*self))
            .unwrap_or("text")
    }
}

impl Fixture {
    /// Write the fixture, plus `extra` if a case gives one, and index it.
    ///
    /// # Errors
    ///
    /// A file or index failure, or a loaded registry that is not the one of §2.1.
    pub fn build(doc: &Doc, extra: Option<&(String, String)>) -> Result<Self, String> {
        let vault = tempfile::tempdir().map_err(text("vault dir"))?;
        let index = tempfile::tempdir().map_err(text("index dir"))?;
        for (path, bytes) in &doc.files {
            write(vault.path(), path, bytes)?;
        }
        for spec in &doc.types {
            let path = format!("_types/{}.md", spec.name);
            write(vault.path(), &path, type_note(spec).as_bytes())?;
        }
        if let Some((path, content)) = extra {
            write(vault.path(), path, content.as_bytes())?;
        }

        let source = Vault::open(vault.path()).map_err(text("open vault"))?;
        let report = rebuild(&source, &CommonMarkParser, vault.path(), index.path())
            .map_err(text("rebuild"))?;
        if report.skipped != 0 {
            return Err(format!("the rebuild skipped {} files", report.skipped));
        }
        let conn =
            Connection::open_with_flags(index_path(index.path()), OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(text("open index"))?;
        // A note with no text would leave the answers short without any error (#402).
        let unread: u32 = conn
            .query_row(
                "SELECT count(*) FROM notes WHERE unread_reason IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .map_err(text("unread notes"))?;
        if unread != 0 {
            return Err(format!("the rebuild could not read {unread} notes"));
        }
        let registry = Registry::load(&conn).map_err(text("registry"))?;

        let loaded: BTreeMap<&str, &TypeSpec> = registry
            .type_specs()
            .into_iter()
            .map(|s| (s.name.as_str(), s))
            .collect();
        let declared: BTreeMap<&str, &TypeSpec> =
            doc.types.iter().map(|s| (s.name.as_str(), s)).collect();
        if loaded != declared {
            return Err(format!(
                "the index's registry is not §2.1's: {loaded:?} != {declared:?}"
            ));
        }
        Ok(Self {
            vault,
            _index: index,
            conn,
            registry,
        })
    }

    /// The id of the note at `path`.
    ///
    /// # Errors
    ///
    /// No such note.
    pub fn note_id(&self, path: &str) -> Result<i64, String> {
        self.conn
            .query_row("SELECT id FROM notes WHERE path = ?1", [path], |r| r.get(0))
            .map_err(text(path))
    }
}
