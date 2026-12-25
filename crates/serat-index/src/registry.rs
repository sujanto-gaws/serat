//! The schema registry (FR-STR-01, FR-STR-02; ADR-0021 decisions 2 and 5).
//!
//! The `types` table is a cache of the type notes. [`Registry`] is the active rows of
//! it in memory: the writer keeps one, works on a clone of it inside each transaction
//! and keeps the clone only if the transaction commits, and every reader loads its own
//! from its own snapshot.
//!
//! Declaring, redeclaring or removing a type marks it in `types_stale`; the writer then
//! re-coerces its notes in id order in short transactions ([`step`]), serving saves in
//! between, and the transaction that reaches the last note removes the mark (ADR-0021
//! Amendment 1 §4, the fallback: one transaction for the whole of the benchmark
//! vault's largest type held a queued save past NFR-PRF-03). The mark is on disk, so an
//! interrupted re-coercion is finished by the next writer.

use std::collections::BTreeMap;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serat_core::coerce::{self, ScalarKind, Typed};
use serat_core::schema::{self, Declaration, TYPE_NOTE};
use serat_core::{IndexError, SchemaProvider, TypeSpec, Violation, fold_case};

use crate::schema::sqlite;

#[derive(Debug, Clone)]
struct Active {
    spec: Arc<TypeSpec>,
    hash: Arc<str>,
}

/// How many notes one re-coercion transaction covers.
pub(crate) const STEP_NOTES: usize = 512;

/// The active declarations.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    active: BTreeMap<String, Active>,
    /// A type was marked in `types_stale` by the writer's current transaction.
    pub(crate) marked: bool,
}

impl SchemaProvider for Registry {
    fn type_spec(&self, name: &str) -> Option<&TypeSpec> {
        self.active.get(name).map(|a| a.spec.as_ref())
    }

    fn spec_hash(&self, name: &str) -> Option<&str> {
        self.active.get(name).map(|a| a.hash.as_ref())
    }

    fn type_specs(&self) -> Vec<&TypeSpec> {
        self.active.values().map(|a| a.spec.as_ref()).collect()
    }
}

/// Whether the types a query was compiled against are still the types in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Staleness {
    /// Run it.
    Current,
    /// This type's declaration is not the one compiled against: recompile once.
    Changed(String),
    /// This type is being re-coerced: retryable, and recompiling does not help.
    Updating(String),
}

/// One type note, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeNote {
    /// Its path.
    pub path: String,
    /// The name it declares.
    pub name: String,
    /// Its declaration is the one in force.
    pub active: bool,
    /// Refused entries and notices.
    pub problems: Vec<String>,
}

fn json_error(err: serde_json::Error) -> IndexError {
    IndexError::Corrupt {
        message: format!("a stored declaration could not be read: {err}"),
    }
}

/// `spec_json` and `spec_hash`.
fn canonical(spec: &TypeSpec) -> Result<(String, String), IndexError> {
    let json = serde_json::to_string(spec).map_err(json_error)?;
    let hash = blake3::hash(json.as_bytes()).to_hex().to_string();
    Ok((json, hash))
}

impl Registry {
    /// The active rows of `types`.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says, or [`IndexError::Corrupt`] on an unreadable row.
    pub fn load(conn: &Connection) -> Result<Self, IndexError> {
        let mut stmt = conn
            .prepare_cached("SELECT name, spec_json, spec_hash FROM types WHERE active = 1")
            .map_err(sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(sqlite)?;
        let mut active = BTreeMap::new();
        for row in rows {
            let (name, json, hash) = row.map_err(sqlite)?;
            let spec: TypeSpec = serde_json::from_str(&json).map_err(json_error)?;
            active.insert(
                name,
                Active {
                    spec: Arc::new(spec),
                    hash: hash.into(),
                },
            );
        }
        Ok(Self {
            active,
            marked: false,
        })
    }

    /// The kind that governs `key` on a note of type `note_type`, if it is declared.
    pub(crate) fn kind(&self, note_type: Option<&str>, key: &str) -> Option<ScalarKind> {
        Some(self.type_spec(note_type?)?.field(key)?.kind)
    }

    /// Choose the declaration in force for `name` again (the lowest path among the
    /// valid ones) and, unless a rebuild is loading, mark the type if that changes how
    /// any field is coerced.
    pub(crate) fn recompute(
        &mut self,
        conn: &Connection,
        name: &str,
        bulk_load: bool,
    ) -> Result<(), IndexError> {
        conn.prepare_cached("UPDATE types SET active = 0 WHERE name = ?1 AND active = 1")
            .map_err(sqlite)?
            .execute([name])
            .map_err(sqlite)?;
        let pick: Option<(i64, String, String)> = conn
            .prepare_cached(
                "SELECT t.note_id, t.spec_json, t.spec_hash
                   FROM types t JOIN notes n ON n.id = t.note_id
                  WHERE t.name = ?1 AND t.name <> ?2 AND t.spec_json IS NOT NULL
                  ORDER BY n.path LIMIT 1",
            )
            .map_err(sqlite)?
            .query_row([name, TYPE_NOTE], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
            .map_err(sqlite)?;
        let new = match pick {
            Some((note_id, json, hash)) => {
                conn.prepare_cached("UPDATE types SET active = 1 WHERE note_id = ?1")
                    .map_err(sqlite)?
                    .execute([note_id])
                    .map_err(sqlite)?;
                Some(Active {
                    spec: Arc::new(serde_json::from_str(&json).map_err(json_error)?),
                    hash: hash.into(),
                })
            }
            None => None,
        };
        let old = match &new {
            Some(new) => self.active.insert(name.to_owned(), new.clone()),
            None => self.active.remove(name),
        };
        if bulk_load {
            return Ok(());
        }
        if kinds(old.as_ref()) != kinds(new.as_ref()) {
            conn.prepare_cached(
                "INSERT INTO types_stale (name) VALUES (?1)
                 ON CONFLICT(name) DO UPDATE SET after_note = 0",
            )
            .map_err(sqlite)?
            .execute([name])
            .map_err(sqlite)?;
            self.marked = true;
        }
        Ok(())
    }

    /// The coercion pass of a full rebuild: rows were loaded with their inferred
    /// values; apply every active declaration to them. Nothing is left stale.
    pub(crate) fn coerce_all(&self, conn: &Connection) -> Result<(), IndexError> {
        for (name, active) in &self.active {
            recoerce(conn, name, 0, i64::MAX, &kinds(Some(active)))?;
        }
        conn.execute("DELETE FROM types_stale", [])
            .map_err(sqlite)?;
        Ok(())
    }
}

/// How each declared field of a type is coerced.
fn kinds(active: Option<&Active>) -> BTreeMap<String, ScalarKind> {
    active
        .iter()
        .flat_map(|a| a.spec.fields.iter().map(|f| (f.name.clone(), f.kind)))
        .collect()
}

/// What one re-coercion transaction did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// No type is marked.
    Idle,
    /// More of a type remains.
    More,
    /// This type is done and its mark is gone.
    Finished(String),
}

/// Re-coerce the next [`STEP_NOTES`] notes of a marked type. The caller owns the
/// transaction.
pub(crate) fn step(conn: &Connection, types: &Registry) -> Result<Step, IndexError> {
    let mark: Option<(String, i64)> = conn
        .prepare_cached("SELECT name, after_note FROM types_stale LIMIT 1")
        .map_err(sqlite)?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(sqlite)?;
    let Some((name, after)) = mark else {
        return Ok(Step::Idle);
    };
    let ids: Vec<i64> = conn
        .prepare_cached("SELECT id FROM notes WHERE type = ?1 AND id > ?2 ORDER BY id LIMIT ?3")
        .map_err(sqlite)?
        .query_map(params![name, after, STEP_NOTES as i64], |row| row.get(0))
        .map_err(sqlite)?
        .collect::<Result<_, _>>()
        .map_err(sqlite)?;
    let upto = ids.last().copied().unwrap_or(after);
    recoerce(conn, &name, after, upto, &kinds(types.active.get(&name)))?;
    if ids.len() < STEP_NOTES {
        conn.prepare_cached("DELETE FROM types_stale WHERE name = ?1")
            .map_err(sqlite)?
            .execute([&name])
            .map_err(sqlite)?;
        return Ok(Step::Finished(name));
    }
    conn.prepare_cached("UPDATE types_stale SET after_note = ?2 WHERE name = ?1")
        .map_err(sqlite)?
        .execute(params![name, upto])
        .map_err(sqlite)?;
    Ok(Step::More)
}

/// The typed columns of a row: by the declared kind, else by the inferred one. Both
/// read the literal (`val_text`), never the previous typed value.
pub(crate) fn columns_for(declared: Option<ScalarKind>, lit_kind: &str, literal: &str) -> Typed {
    let inferred = match lit_kind {
        "num" => ScalarKind::Number,
        "date" => ScalarKind::Date,
        "bool" => ScalarKind::Boolean,
        _ => ScalarKind::Text,
    };
    coerce::typed(declared.unwrap_or(inferred), literal)
}

/// Rewrite the typed columns of the notes of type `name` with an id in
/// `(after, upto]`: each row by the declared kind of its key, else by its inferred one,
/// so running it twice changes nothing. Task rows are never coerced by a declaration.
fn recoerce(
    conn: &Connection,
    name: &str,
    after: i64,
    upto: i64,
    declared: &BTreeMap<String, ScalarKind>,
) -> Result<(), IndexError> {
    let mut updates = Vec::new();
    {
        // CROSS JOIN: a rebuild runs this before ANALYZE, and the order matters.
        let mut select = conn
            .prepare_cached(
                "SELECT f.id, f.key, f.val_text, f.lit_kind, f.val_num, f.val_date, f.val_bool
                   FROM notes n CROSS JOIN fields f ON f.note_id = n.id
                  WHERE n.type = ?1 AND n.id > ?2 AND n.id <= ?3 AND f.on_task = 0",
            )
            .map_err(sqlite)?;
        let mut rows = select.query(params![name, after, upto]).map_err(sqlite)?;
        while let Some(row) = rows.next().map_err(sqlite)? {
            let key: String = row.get(1).map_err(sqlite)?;
            let literal: String = row.get(2).map_err(sqlite)?;
            let lit_kind: String = row.get(3).map_err(sqlite)?;
            let new = columns_for(declared.get(&key).copied(), &lit_kind, &literal);
            let old = Typed {
                num: row.get(4).map_err(sqlite)?,
                date: row.get(5).map_err(sqlite)?,
                boolean: row.get(6).map_err(sqlite)?,
            };
            if new != old {
                updates.push((row.get::<_, i64>(0).map_err(sqlite)?, new));
            }
        }
    }
    let mut update = conn
        .prepare_cached(
            "UPDATE fields SET val_num = ?2, val_date = ?3, val_bool = ?4 WHERE id = ?1",
        )
        .map_err(sqlite)?;
    for (id, typed) in updates {
        update
            .execute(params![id, typed.num, typed.date, typed.boolean])
            .map_err(sqlite)?;
    }
    Ok(())
}

/// The path of the type note in force for `name`, if there is one.
pub(crate) fn active_path(conn: &Connection, name: &str) -> Result<Option<String>, IndexError> {
    conn.prepare_cached(
        "SELECT n.path FROM types t JOIN notes n ON n.id = t.note_id
          WHERE t.name = ?1 AND t.active = 1",
    )
    .map_err(sqlite)?
    .query_row([name], |row| row.get(0))
    .optional()
    .map_err(sqlite)
}

/// The name the type note at `path` declares, if `path` is a type note.
pub(crate) fn declared_name(conn: &Connection, path: &str) -> Result<Option<String>, IndexError> {
    conn.prepare_cached(
        "SELECT t.name FROM notes n CROSS JOIN types t ON t.note_id = n.id WHERE n.path = ?1",
    )
    .map_err(sqlite)?
    .query_row([path], |row| row.get(0))
    .optional()
    .map_err(sqlite)
}

/// Store a type note's row. [`Registry::recompute`] decides whether it is in force.
pub(crate) fn insert(
    conn: &Connection,
    note_id: i64,
    declaration: &Declaration,
) -> Result<(), IndexError> {
    let (json, hash) = declaration
        .spec
        .as_ref()
        .map(canonical)
        .transpose()?
        .unzip();
    conn.prepare_cached(
        "INSERT INTO types (note_id, name, name_src, spec_json, spec_hash, problems_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .map_err(sqlite)?
    .execute(params![
        note_id,
        declaration.name,
        if declaration.name_from_file {
            "file"
        } else {
            "key"
        },
        json,
        hash,
        serde_json::to_string(&declaration.problems).map_err(json_error)?,
    ])
    .map_err(sqlite)?;
    Ok(())
}

/// A type note was renamed to a file called `stem`. Returns its old and new names.
pub(crate) fn rename(
    conn: &Connection,
    note_id: i64,
    stem: &str,
) -> Result<Vec<String>, IndexError> {
    let row: Option<(String, String, Option<String>)> = conn
        .prepare_cached("SELECT name, name_src, spec_json FROM types WHERE note_id = ?1")
        .map_err(sqlite)?
        .query_row([note_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(sqlite)?;
    let Some((old, source, json)) = row else {
        return Ok(Vec::new());
    };
    let new = if source == "file" {
        schema::name_from_stem(stem)
    } else {
        old.clone()
    };
    if new != old {
        let spec = json
            .map(|json| serde_json::from_str::<TypeSpec>(&json).map_err(json_error))
            .transpose()?
            .map(|mut spec| {
                spec.name.clone_from(&new);
                canonical(&spec)
            })
            .transpose()?;
        let (json, hash) = spec.unzip();
        // Deactivated here: the unique index allows one active row per name.
        conn.prepare_cached(
            "UPDATE types SET name = ?2, spec_json = ?3, spec_hash = ?4, active = 0
              WHERE note_id = ?1",
        )
        .map_err(sqlite)?
        .execute(params![note_id, new, json, hash])
        .map_err(sqlite)?;
    }
    Ok(if new == old {
        vec![old]
    } else {
        vec![old, new]
    })
}

fn stale(conn: &Connection, name: &str) -> Result<bool, IndexError> {
    conn.prepare_cached("SELECT 1 FROM types_stale WHERE name = ?1")
        .map_err(sqlite)?
        .exists([name])
        .map_err(sqlite)
}

/// The check the executor makes inside its read snapshot (ADR-0021 decision 5 and
/// Amendment 1 §4). `consulted` is every type the compiled query asked about, with the
/// hash it saw or `None` for "not declared". `every_type` is a query on an untyped
/// source, which also depends on no type having appeared.
pub(crate) fn check(
    conn: &Connection,
    consulted: &[(String, Option<String>)],
    every_type: bool,
) -> Result<Staleness, IndexError> {
    let now = Registry::load(conn)?;
    for (name, hash) in consulted {
        if stale(conn, name)? {
            return Ok(Staleness::Updating(name.clone()));
        }
        if now.spec_hash(name) != hash.as_deref() {
            return Ok(Staleness::Changed(name.clone()));
        }
    }
    if every_type {
        let marked: Option<String> = conn
            .prepare_cached("SELECT name FROM types_stale LIMIT 1")
            .map_err(sqlite)?
            .query_row([], |row| row.get(0))
            .optional()
            .map_err(sqlite)?;
        if let Some(name) = marked {
            return Ok(Staleness::Updating(name));
        }
        for name in now.active.keys() {
            if !consulted.iter().any(|(seen, _)| seen == name) {
                return Ok(Staleness::Changed(name.clone()));
            }
        }
    }
    Ok(Staleness::Current)
}

/// What the note at `path`'s type says is wrong with it (FR-STR-01). Read from `types`
/// and `fields`; task-line fields are not the note's and are not looked at. Nothing is
/// reported for a type that is being re-coerced.
pub(crate) fn violations(conn: &Connection, path: &str) -> Result<Vec<Violation>, IndexError> {
    // One snapshot for every statement: a save between two of them would report a
    // field missing that neither version of the note lacks.
    let tx = conn.unchecked_transaction().map_err(sqlite)?;
    violations_in(&tx, path)
}

fn violations_in(conn: &Connection, path: &str) -> Result<Vec<Violation>, IndexError> {
    let note: Option<(i64, Option<String>)> = conn
        .prepare_cached("SELECT id, type FROM notes WHERE path = ?1")
        .map_err(sqlite)?
        .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(sqlite)?;
    let Some((note_id, Some(written))) = note else {
        return Ok(Vec::new());
    };
    let registry = Registry::load(conn)?;
    let Some(spec) = registry.type_spec(&written) else {
        let folded = fold_case(&written);
        return Ok(registry
            .active
            .keys()
            .find(|name| fold_case(name) == folded)
            .map(|declared| Violation::TypeCase {
                written: written.clone(),
                declared: declared.clone(),
            })
            .into_iter()
            .collect());
    };
    if stale(conn, &written)? {
        return Ok(Vec::new());
    }

    let mut select = conn
        .prepare_cached(
            "SELECT val_text, val_num IS NULL, val_date IS NULL, val_bool IS NULL
               FROM fields WHERE note_id = ?1 AND key = ?2 AND on_task = 0 ORDER BY id",
        )
        .map_err(sqlite)?;
    let mut found = Vec::new();
    for field in &spec.fields {
        let rows = select
            .query_map(params![note_id, field.name], |row| {
                let untyped = match field.kind {
                    ScalarKind::Text => false,
                    ScalarKind::Number => row.get(1)?,
                    ScalarKind::Date => row.get(2)?,
                    ScalarKind::Boolean => row.get(3)?,
                };
                Ok((row.get::<_, String>(0)?, untyped))
            })
            .map_err(sqlite)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite)?;
        let name = || field.name.clone();
        if rows.is_empty() && field.required {
            found.push(Violation::Missing { field: name() });
        }
        if !field.list && rows.len() > 1 {
            found.push(Violation::SeveralValues {
                field: name(),
                count: u32::try_from(rows.len()).unwrap_or(u32::MAX),
            });
        }
        for (value, untyped) in rows {
            if untyped {
                found.push(Violation::NotCoercible {
                    field: name(),
                    value,
                    expected: field.kind,
                });
            } else if field.values.as_ref().is_some_and(|v| !v.contains(&value)) {
                found.push(Violation::NotInValues {
                    field: name(),
                    value,
                });
            }
        }
    }
    Ok(found)
}

/// Every type note, by path, with its problems. A valid declaration that is not in
/// force because another note has its name says so.
pub(crate) fn type_notes(conn: &Connection) -> Result<Vec<TypeNote>, IndexError> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT n.path, t.name, t.active, t.problems_json,
                    t.spec_json IS NOT NULL AND t.active = 0
               FROM types t JOIN notes n ON n.id = t.note_id ORDER BY n.path",
        )
        .map_err(sqlite)?;
    let mut rows = stmt.query([]).map_err(sqlite)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().map_err(sqlite)? {
        let problems: String = row.get(3).map_err(sqlite)?;
        let mut note = TypeNote {
            path: row.get(0).map_err(sqlite)?,
            name: row.get(1).map_err(sqlite)?,
            active: row.get(2).map_err(sqlite)?,
            problems: serde_json::from_str(&problems).map_err(json_error)?,
        };
        if note.name == TYPE_NOTE {
            note.problems
                .push(format!("the name `{TYPE_NOTE}` is reserved"));
        } else if row.get(4).map_err(sqlite)? {
            note.problems.push(format!(
                "another type note with a lower path declares `{}`",
                note.name
            ));
        }
        found.push(note);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serat_core::schema::{RawEntry, RawTypeNote, RawValue, declare};
    use serat_core::{
        ContentHash, Field, FieldOwner, FieldSource, FieldValue, IndexOp, IndexWriter, NoteKind,
        NoteMeta, ParsedNote, VaultPath,
    };

    use crate::writer::{ActorOptions, CommitObserver, IndexActor};

    fn upsert(path: &str, parsed: ParsedNote) -> IndexOp {
        IndexOp::UpsertNote {
            meta: NoteMeta {
                path: VaultPath::new(path).expect("path"),
                kind: NoteKind::Note,
                size: 1,
                mtime_ms: 0,
                hash: ContentHash::from_bytes([0; 32]),
            },
            parsed: Box::new(parsed),
        }
    }

    /// The type note of `p`, declaring `k` of `kind`.
    fn declares(kind: &str) -> IndexOp {
        let keys = [("name", "k"), ("type", kind)]
            .map(|(k, v)| (k.to_owned(), RawValue::Scalar(v.to_owned())));
        let raw = RawTypeNote {
            name: Some("p".to_owned()),
            fields: Some(vec![RawEntry {
                keys: keys.to_vec(),
                broken: false,
            }]),
        };
        upsert(
            "t.md",
            ParsedNote {
                note_type: Some("type".to_owned()),
                declaration: Some(Box::new(declare(&raw, "t"))),
                ..ParsedNote::default()
            },
        )
    }

    fn note(path: &str) -> IndexOp {
        upsert(
            path,
            ParsedNote {
                note_type: Some("p".to_owned()),
                fields: vec![Field {
                    key: "k".to_owned(),
                    value: FieldValue::Text("7".to_owned()),
                    literals: vec!["7".to_owned()],
                    source: FieldSource::Frontmatter,
                    range: serat_core::ByteRange::new(0, 1),
                    value_range: serat_core::ByteRange::new(0, 1),
                    block_ord: None,
                    owner: FieldOwner::Note,
                }],
                ..ParsedNote::default()
            },
        )
    }

    struct Fixture {
        actor: IndexActor,
        batches: Arc<Mutex<Vec<usize>>>,
        db: std::path::PathBuf,
        _dir: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("dir");
        let db = dir.path().join("index.db");
        let conn = crate::schema::open(&db).expect("open");
        crate::schema::bootstrap_if_empty(&conn).expect("bootstrap");
        let batches = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&batches);
        let actor = IndexActor::with_options(
            conn,
            ActorOptions {
                commit_observer: Some(CommitObserver::new(move |batch| {
                    seen.lock().expect("lock").push(batch.ops);
                })),
                ..ActorOptions::default()
            },
        );
        Fixture {
            actor,
            batches,
            db,
            _dir: dir,
        }
    }

    impl Fixture {
        fn send(&self, ops: impl IntoIterator<Item = IndexOp>) {
            let writer = self.actor.handle();
            for op in ops {
                writer.submit(op).expect("submit");
            }
        }

        /// `val_num` of the note's `k`.
        fn num(&self, path: &str) -> Option<f64> {
            crate::schema::open(&self.db)
                .expect("open")
                .query_row(
                    "SELECT f.val_num FROM fields f JOIN notes n ON n.id = f.note_id
                      WHERE n.path = ?1",
                    [path],
                    |row| row.get(0),
                )
                .expect("row")
        }
    }

    #[test]
    fn a_note_after_its_type_note_in_one_batch_uses_the_new_declaration() {
        for (note_first, kind, expected) in [
            (false, "number", Some(7.0)),
            (true, "number", Some(7.0)),
            (false, "text", None),
            (true, "text", None),
        ] {
            let f = fixture();
            let old = if kind == "number" { "text" } else { "number" };
            f.send([declares(old)]);
            f.actor.handle().flush().expect("flush");
            let held = f.actor.fault_injector().hold();
            if note_first {
                f.send([note("n.md"), declares(kind)]);
            } else {
                f.send([declares(kind), note("n.md")]);
            }
            drop(held);
            f.actor.handle().flush().expect("flush");
            assert!(f.batches.lock().expect("lock").contains(&2), "one batch");
            assert_eq!(f.num("n.md"), expected, "{kind}, note first: {note_first}");
        }
    }

    #[test]
    fn a_rolled_back_batch_leaves_the_old_declaration_in_the_writer() {
        let f = fixture();
        f.send([declares("text"), note("n.md")]);
        f.actor.handle().flush().expect("flush");

        // The change to number rolls back; the batch stays in hand and is applied by
        // the next commit, which must still see a change and re-coerce.
        f.actor.fault_injector().fail_next_inside_transaction();
        f.send([declares("number")]);
        let _ = f.actor.handle().flush();
        f.actor.handle().flush().expect("flush");
        assert_eq!(f.num("n.md"), Some(7.0));

        f.send([declares("text"), note("m.md")]);
        f.actor.handle().flush().expect("flush");
        assert_eq!((f.num("n.md"), f.num("m.md")), (None, None));
    }

    #[test]
    fn recoercion_resumes_after_a_crash() {
        let f = fixture();
        let notes = super::STEP_NOTES * 2 + 3;
        let paths: Vec<String> = (0..notes).map(|i| format!("n{i:05}.md")).collect();
        f.send([declares("text")]);
        f.send(paths.iter().map(|p| note(p)));
        f.actor.handle().flush().expect("flush");

        // One transaction of three, then the process is gone.
        f.actor.fault_injector().stop_recoercion_after(1);
        f.send([declares("number")]);
        f.actor.handle().flush().expect("flush");
        let Fixture {
            actor, db, _dir, ..
        } = f;
        drop(actor);
        let count = |sql: &str| -> i64 {
            crate::schema::open(&db)
                .expect("open")
                .query_row(sql, [], |row| row.get(0))
                .expect("count")
        };
        let coerced = "SELECT count(*) FROM fields WHERE val_num = 7";
        assert_eq!(count(coerced), super::STEP_NOTES as i64);
        assert_eq!(
            count("SELECT count(*) FROM types_stale WHERE after_note > 0"),
            1
        );

        let actor = IndexActor::with_options(
            crate::schema::open(&db).expect("open"),
            ActorOptions::default(),
        );
        actor.handle().flush().expect("flush");
        assert_eq!(count(coerced), notes as i64);
        assert_eq!(count("SELECT count(*) FROM types_stale"), 0);
    }

    #[test]
    fn the_end_of_a_recoercion_is_announced_when_the_type_is_gone() {
        let f = fixture();
        f.send([declares("number"), note("n.md")]);
        f.actor.handle().flush().expect("flush");
        let before = f.batches.lock().expect("lock").len();
        f.send([IndexOp::Remove {
            path: VaultPath::new("t.md").expect("path"),
        }]);
        f.actor.handle().flush().expect("flush");
        // The commit that removed the type note, then the end of the re-coercion.
        assert_eq!(f.batches.lock().expect("lock").len(), before + 2);
        assert_eq!(f.num("n.md"), None);
    }

    #[test]
    fn a_failed_recoercion_keeps_its_mark_until_one_succeeds() {
        let f = fixture();
        f.send([declares("text"), note("n.md")]);
        f.actor.handle().flush().expect("flush");
        let fault = f.actor.fault_injector();
        let marked = || -> i64 {
            crate::schema::open(&f.db)
                .expect("open")
                .query_row("SELECT count(*) FROM types_stale", [], |row| row.get(0))
                .expect("count")
        };

        fault.fail_recoercion(true);
        f.send([declares("number")]);
        assert!(f.actor.handle().flush().is_err());
        assert!(f.actor.handle().flush().is_err(), "a barrier retries");
        assert_eq!(marked(), 1);

        // With no caller, the writer retries by itself.
        fault.fail_recoercion(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while marked() == 1 {
            assert!(std::time::Instant::now() < deadline, "never retried");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(f.num("n.md"), Some(7.0));
    }
}
