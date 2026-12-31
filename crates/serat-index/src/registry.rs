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

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serat_core::coerce::{self, ScalarKind, Typed};
use serat_core::schema::{self, Declaration, Problem, TYPE_NOTE};
use serat_core::{IndexError, RefusalReason, SchemaProvider, TypeSpec, Violation, fold_case};

use crate::schema::sqlite;

#[derive(Debug, Clone)]
struct Active {
    spec: Arc<TypeSpec>,
    hash: Arc<str>,
}

/// The declaration in force for one name.
pub(crate) const SPEC: &str = "SELECT spec_json FROM types WHERE name = ?1 AND active = 1";
/// The names that have a declaration in force.
pub(crate) const ACTIVE_NAMES: &str = "SELECT name FROM types WHERE active = 1 ORDER BY name";
/// A note's own values of one key.
pub(crate) const NOTE_VALUES: &str =
    "SELECT val_text, val_num IS NULL, val_date IS NULL, val_bool IS NULL
       FROM fields WHERE note_id = ?1 AND key = ?2 AND on_task = 0 ORDER BY id";
/// Why a note's value for a key was not read, if it was not.
pub(crate) const REFUSED: &str =
    "SELECT reason FROM fields_refused WHERE note_id = ?1 AND key = ?2";
/// Whether a type is being re-coerced.
pub(crate) const STALE: &str = "SELECT 1 FROM types_stale WHERE name = ?1";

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

pub(crate) fn json_error(err: serde_json::Error) -> IndexError {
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
    conn.prepare_cached(STALE)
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

/// What the note at `path`'s type says is wrong with it (FR-STR-01), all of it and
/// uncut. Read from `types` and `fields`; task-line fields are not the note's and are
/// not looked at. Nothing is reported for a type that is being re-coerced, or for a type
/// note.
pub(crate) fn violations(conn: &Connection, path: &str) -> Result<Vec<Violation>, IndexError> {
    // One snapshot for every statement: a save between two of them would report a
    // field missing that neither version of the note lacks.
    let tx = conn.unchecked_transaction().map_err(sqlite)?;
    let note: Option<(i64, Option<String>)> = tx
        .prepare_cached("SELECT id, type FROM notes WHERE path = ?1")
        .map_err(sqlite)?
        .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()
        .map_err(sqlite)?;
    let mut found = Found::new(usize::MAX, usize::MAX, usize::MAX);
    if let Some((note_id, written)) = note {
        assess(&tx, note_id, written.as_deref(), &mut found)?;
    }
    Ok(found.kept)
}

/// The flat part of what a warning costs against the byte limit, so that none is free.
const WARNING_COST: usize = 64;

/// What a warning whose strings are `strings` UTF-8 bytes long counts for.
fn warning_cost(strings: usize) -> usize {
    strings.saturating_add(WARNING_COST)
}

/// The violations kept so far, and how many there are. Keeping stops for good at the
/// first that does not fit, so what is kept is a prefix; counting goes on.
pub(crate) struct Found {
    pub(crate) kept: Vec<Violation>,
    pub(crate) total: u64,
    /// How many more may be kept: 0 once stopped.
    slots: usize,
    /// How many more bytes may be kept, by [`warning_cost`].
    bytes: usize,
    /// A value is cut to this many characters. No name is cut.
    value_chars: usize,
}

impl Found {
    pub(crate) fn new(slots: usize, bytes: usize, value_chars: usize) -> Self {
        Self {
            kept: Vec::new(),
            total: 0,
            slots,
            bytes,
            value_chars,
        }
    }

    fn stop(&mut self) {
        self.slots = 0;
    }

    /// Count a warning whose strings are `strings` bytes long, and build and keep it
    /// if it fits.
    fn push(&mut self, strings: usize, violation: impl FnOnce() -> Violation) {
        self.total += 1;
        match (
            self.slots.checked_sub(1),
            self.bytes.checked_sub(warning_cost(strings)),
        ) {
            (Some(slots), Some(bytes)) => {
                (self.slots, self.bytes) = (slots, bytes);
                self.kept.push(violation());
            }
            _ => self.stop(),
        }
    }
}

/// The first `chars` characters of `text`.
pub(crate) fn cut(text: &str, chars: usize) -> &str {
    text.char_indices()
        .nth(chars)
        .map_or(text, |(end, _)| &text[..end])
}

/// Whether, and against what, a note was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assessed {
    /// No `type`, or no declaration of that name in force.
    Undeclared,
    Checked,
    /// The type is being re-coerced: nothing was looked at.
    Updating,
    /// A type note is not checked against a type.
    TypeNote,
}

/// Check the note `note_id`, of type `written`, against the declaration in force. Only
/// that declaration is read. The caller owns the read transaction: these are several
/// statements.
pub(crate) fn assess(
    conn: &Connection,
    note_id: i64,
    written: Option<&str>,
    found: &mut Found,
) -> Result<Assessed, IndexError> {
    let Some(written) = written else {
        // A note whose `type` could not be read is checked against nothing: say why.
        if let Some(reason) = refused(conn, note_id, "type")? {
            found.push("type".len(), || Violation::Unreadable {
                field: "type".to_owned(),
                reason,
            });
        }
        return Ok(Assessed::Undeclared);
    };
    if written == TYPE_NOTE {
        return Ok(Assessed::TypeNote);
    }
    let json: Option<String> = conn
        .prepare_cached(SPEC)
        .map_err(sqlite)?
        .query_row([written], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    let Some(json) = json else {
        let folded = fold_case(written);
        let mut stmt = conn.prepare_cached(ACTIVE_NAMES).map_err(sqlite)?;
        let mut rows = stmt.query([]).map_err(sqlite)?;
        while let Some(row) = rows.next().map_err(sqlite)? {
            let declared: String = row.get(0).map_err(sqlite)?;
            if fold_case(&declared) == folded {
                found.push(written.len() + declared.len(), || Violation::TypeCase {
                    written: written.to_owned(),
                    declared,
                });
                break;
            }
        }
        return Ok(Assessed::Undeclared);
    };
    if stale(conn, written)? {
        return Ok(Assessed::Updating);
    }
    #[cfg(test)]
    pause::at(pause::Point::AfterStaleCheck);
    let spec: TypeSpec = serde_json::from_str(&json).map_err(json_error)?;

    let mut select = conn.prepare_cached(NOTE_VALUES).map_err(sqlite)?;
    for field in &spec.fields {
        // A set: a long enumeration against a long list must not be their product.
        let allowed: Option<HashSet<&str>> = field
            .values
            .as_ref()
            .map(|values| values.iter().map(String::as_str).collect());
        // `SeveralValues` precedes the wrong values and needs the count of rows, so
        // they wait: only the value (cut), and no more of them than could be kept now.
        let mut wrong: Vec<(bool, String)> = Vec::new();
        let mut free = found.bytes;
        let mut full = false;
        let mut wrong_total = 0u64;
        let mut count = 0u32;
        let mut rows = select.query(params![note_id, field.name]).map_err(sqlite)?;
        while let Some(row) = rows.next().map_err(sqlite)? {
            count = count.saturating_add(1);
            let untyped: bool = match field.kind {
                ScalarKind::Text => false,
                ScalarKind::Number => row.get(1).map_err(sqlite)?,
                ScalarKind::Date => row.get(2).map_err(sqlite)?,
                ScalarKind::Boolean => row.get(3).map_err(sqlite)?,
            };
            // Borrowed from SQLite: the literal may be as long as the note.
            let literal = row
                .get_ref(0)
                .map_err(sqlite)?
                .as_str()
                .map_err(|e| sqlite(e.into()))?;
            if !untyped && allowed.as_ref().is_none_or(|a| a.contains(literal)) {
                continue;
            }
            wrong_total += 1;
            if full || wrong.len() >= found.slots {
                continue;
            }
            let value = cut(literal, found.value_chars);
            match free.checked_sub(warning_cost(field.name.len() + value.len())) {
                Some(rest) => {
                    free = rest;
                    wrong.push((untyped, value.to_owned()));
                }
                None => full = true,
            }
        }
        let name = field.name.len();
        // In place of `Missing`: the value is there and cannot be read.
        let unreadable = refused(conn, note_id, &field.name)?;
        if let Some(reason) = unreadable {
            found.push(name, || Violation::Unreadable {
                field: field.name.clone(),
                reason,
            });
        } else if count == 0 && field.required {
            found.push(name, || Violation::Missing {
                field: field.name.clone(),
            });
        }
        if !field.list && count > 1 {
            found.push(name, || Violation::SeveralValues {
                field: field.name.clone(),
                count,
            });
        }
        let unseen = wrong_total - wrong.len() as u64;
        for (untyped, value) in wrong {
            found.push(name + value.len(), || {
                let field_name = field.name.clone();
                if untyped {
                    Violation::NotCoercible {
                        field: field_name,
                        value,
                        expected: field.kind,
                    }
                } else {
                    Violation::NotInValues {
                        field: field_name,
                        value,
                    }
                }
            });
        }
        if unseen > 0 {
            // One of them did not fit, so nothing after it may be kept either.
            found.total += unseen;
            found.stop();
        }
    }
    Ok(Assessed::Checked)
}

fn refused(
    conn: &Connection,
    note_id: i64,
    key: &str,
) -> Result<Option<RefusalReason>, IndexError> {
    let stored: Option<String> = conn
        .prepare_cached(REFUSED)
        .map_err(sqlite)?
        .query_row(params![note_id, key], |row| row.get(0))
        .optional()
        .map_err(sqlite)?;
    stored
        .map(|name| {
            RefusalReason::ALL
                .into_iter()
                .find(|reason| reason.name() == name)
                .ok_or_else(|| IndexError::Corrupt {
                    message: format!("note {note_id} has a refusal reason `{name}`"),
                })
        })
        .transpose()
}

/// Why a type note is not in force although nothing in it was refused. `shadowed`: its
/// declaration is valid and not the active one.
pub(crate) fn derived_problem(name: &str, shadowed: bool) -> Option<String> {
    if name == TYPE_NOTE {
        Some(format!("the name `{TYPE_NOTE}` is reserved"))
    } else if shadowed {
        Some(format!(
            "another type note with a lower path declares `{name}`"
        ))
    } else {
        None
    }
}

/// The words of `types.problems_json`.
pub(crate) fn problem_texts(stored: &str) -> Result<Vec<String>, IndexError> {
    let problems: Vec<Problem> = serde_json::from_str(stored).map_err(json_error)?;
    Ok(problems.into_iter().map(|problem| problem.text).collect())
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
            problems: problem_texts(&problems)?,
        };
        if let Some(problem) = derived_problem(&note.name, row.get(4).map_err(sqlite)?) {
            note.problems.push(problem);
        }
        found.push(note);
    }
    Ok(found)
}

/// A place for a test to commit a change between two statements of one read.
#[cfg(test)]
pub(crate) mod pause {
    use std::cell::RefCell;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Point {
        AfterNoteRead,
        AfterStaleCheck,
    }

    type Armed = Option<(Point, Box<dyn FnOnce()>)>;

    thread_local! {
        static ARMED: RefCell<Armed> = const { RefCell::new(None) };
    }

    /// Run `f` once, when this thread next reaches `point`.
    pub(crate) fn arm(point: Point, f: impl FnOnce() + 'static) {
        ARMED.with(|armed| *armed.borrow_mut() = Some((point, Box::new(f))));
    }

    pub(crate) fn armed() -> bool {
        ARMED.with(|armed| armed.borrow().is_some())
    }

    pub(crate) fn at(point: Point) {
        let run = ARMED.with(|armed| {
            let mut armed = armed.borrow_mut();
            if armed.as_ref().is_some_and(|(p, _)| *p == point) {
                armed.take()
            } else {
                None
            }
        });
        if let Some((_, f)) = run {
            f();
        }
    }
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
            unread: None,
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

    /// TC-226: a stored value that cannot be read is damage.
    #[test]
    fn an_unreadable_stored_declaration_is_damage() {
        let unreadable = serde_json::from_str::<u8>("{").expect_err("not JSON");
        let error = super::json_error(unreadable);
        assert_eq!(error.kind(), serat_core::IndexErrorKind::Damaged);
        assert_eq!(error.cause(), serat_core::IndexCause::Other);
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
        // The operations are committed, which is what a flush and a finished catch-up
        // ask about; only a rebuild's end needs the types settled (#423, TC-217).
        let writer = f.actor.handle();
        writer.flush().expect("flush");
        writer.set_caught_up_from(7).expect("caught up");
        assert!(writer.mark_ready("/vault", 7).is_err());
        // The injected failure is a damaged store's, which is no lock or full disk.
        assert!(writer.status().damaged());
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
