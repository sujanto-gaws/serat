//! Running one compiled SQ statement (FR-STR-06..09, NFR-PRF-05; ADR-0010,
//! ADR-0021 decision 5 and Amendment 1 §4, ADR-0022).
//!
//! This module knows nothing of the language: it takes a [`Statement`] as serat-sq
//! lowered it (the type is serat-core's, so neither crate depends on the other,
//! architecture §2.1), binds it, prices it and runs it. Composing the two is the
//! caller's.
//!
//! Everything happens in one [`Snapshot`], a read transaction on a read-only
//! connection, never the writer's (ADR-0001): the declared types and stale
//! marks the query is compiled against, the link targets it binds and the rows it
//! returns cannot disagree. The transaction ends with [`Reader::snapshot`], so no
//! reader pins the WAL (architecture §2.2).
//!
//! # Cost (design goal 4)
//!
//! [`Snapshot::price`] counts the source and applies lowering.md §8 to the statement's
//! [`Plan`] and the table sizes before anything runs. Above [`WARN_WORK`] the result is marked expensive and still
//! runs; above [`REFUSE_WORK`] it is refused unrun (lowering.md §8). The estimate counts index lookups, at roughly 0.5 µs each on the prototype's
//! figures (lowering.md §8 "Measured, indicative only").

use std::collections::BTreeMap;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, named_params};
use serat_core::query::{Column, ColumnKind, Param, Plan, SourceKind, SourceRows, Statement};
use serat_core::{ByteRange, IndexError, fold_case};

use crate::read::Reader;
use crate::registry::{self, Registry, Staleness};
use crate::schema::sqlite;

/// The engine's row cap, the `row_cap` to compile with (NFR-PRF-05's 500 rows).
pub const ROW_CAP: u32 = 500;

/// Estimated index lookups above which a query is marked expensive: about 100 ms,
/// NFR-PRF-05's figure.
pub const WARN_WORK: u64 = 200_000;

/// Estimated index lookups above which a query is not run: several seconds, and far
/// beyond a sort by a rollup over every note of the 20k vault (estimated at 707,000,
/// about 0.3 s), which warns.
pub const REFUSE_WORK: u64 = 5_000_000;

/// Row counts the estimate is made from. Counting them scans an index of each table,
/// so a caller keeps the value until the next `index.changed`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableSizes {
    /// Rows of `notes`.
    pub notes: u64,
    /// Rows of `fields`.
    pub fields: u64,
    /// Rows of `tasks`.
    pub tasks: u64,
    /// Rows of `links`.
    pub links: u64,
    /// Notes of each type.
    pub by_type: BTreeMap<String, u64>,
}

/// The index lookups a statement needs, at most about (lowering.md §8), where
/// `source_rows` is the count of the notes the source selects:
/// `S x (1 + E) + J x 2P_early + Q x 2P_late + sum over rollups of
/// R x (1 + D x (3 + 2 x pivots + T))`, and `R x (1 + D)` for a rollup that reads links
/// only. S is an upper bound: the tasks for `from tasks`, else
/// `source_rows`, at most every note. J is S, or the smaller of S and the notes when
/// the early fields are joined once per note. Q is `row_cap` (at most S). T, the mean number of tasks per note, is counted
/// only for a rollup that reads tasks.
#[must_use]
pub fn estimate(statement: &Statement<'_>, sizes: &TableSizes, source_rows: u64) -> u64 {
    let plan: &Plan = statement.plan;
    let s = match plan.source {
        SourceKind::Tasks => sizes.tasks,
        _ => source_rows.min(sizes.notes),
    };
    let d = sizes.links.div_ceil(sizes.notes.max(1));
    let t = sizes.tasks.div_ceil(sizes.notes.max(1));
    let shown = s.min(plan.row_cap);
    let joined = if plan.per_note { s.min(sizes.notes) } else { s };
    let main = s
        .saturating_mul(1 + plan.probes as u64)
        .saturating_add(joined.saturating_mul(2 * plan.early_pivots as u64))
        .saturating_add(shown.saturating_mul(2 * plan.late_pivots as u64));
    plan.rollups.iter().fold(main, |work, rollup| {
        let rows = if rollup.after_limit { shown } else { s };
        let tasks = if rollup.tasks { t } else { 0 };
        let per_link = if rollup.links_only {
            1
        } else {
            3 + 2 * rollup.pivots as u64 + tasks
        };
        let each = 1 + d.saturating_mul(per_link);
        work.saturating_add(rows.saturating_mul(each))
    })
}

/// One value of a result.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Missing.
    Null,
    /// Text, or a date as written.
    Text(String),
    /// A number.
    Num(f64),
    /// A boolean.
    Bool(bool),
    /// A list cell.
    List(Vec<Value>),
}

/// The note a row comes from, and so the bytes a write would change (lowering.md §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowSource {
    /// The sidecar's id, for an asset.
    pub note_id: i64,
    /// `notes.hash` when the row was read, for the stale guard (FR-VIW-07).
    pub base_hash: String,
    /// False for an asset with no sidecar, whose bytes are never written (FR-BIN-19).
    pub patchable: bool,
    /// The path to show: the asset's own, where there is one.
    pub path: String,
}

/// The governing field row of a cell. With the row's [`RowSource`] this is the cell's
/// anchor: (note id, field id, base hash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldAnchor {
    /// `fields.id`; `None` if the note does not have the field.
    pub field_id: Option<i64>,
    /// The literal as written: what to show when the value did not coerce.
    pub raw: Option<String>,
    /// How often the note has the key outside task lines. Above 1 the cell is
    /// read-only.
    pub count: u32,
}

/// One cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The value, of the column's kind.
    pub value: Value,
    /// Present exactly when the column has an anchor.
    pub anchor: Option<FieldAnchor>,
}

/// One row.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryRow {
    /// `None` after a `group by` clause: the row has no single source.
    pub source: Option<RowSource>,
    /// On task rows only.
    pub task_id: Option<i64>,
    /// The view's `group by` key, when the statement has one.
    pub group: Option<Value>,
    /// The calendar's date, when the statement has one.
    pub date: Option<Value>,
    /// One per column of the statement.
    pub cells: Vec<Cell>,
}

/// A `[[link]]` of the query that names no note. It is bound as NULL, so matches
/// nothing (lowering.md §2); the caller warns `unresolved-link`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedLink {
    /// The target as written.
    pub target: String,
    /// Where it is in the query text.
    pub span: ByteRange,
}

/// The rows of a statement.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryRows {
    /// At most [`ROW_CAP`] of them.
    pub rows: Vec<QueryRow>,
    /// The engine's cap cut the result.
    pub truncated: bool,
    /// Links that resolved to nothing.
    pub unresolved: Vec<UnresolvedLink>,
}

/// What running a statement came to.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryOutcome {
    /// It ran.
    Rows {
        /// The result.
        rows: QueryRows,
        /// [`estimate`]'s figure.
        work: u64,
    },
    /// Not run: the estimate is above [`REFUSE_WORK`].
    Expensive {
        /// [`estimate`]'s figure.
        work: u64,
    },
    /// Not run: this type is being re-coerced. Retry at the next `index.changed`.
    Updating(String),
    /// Not run: this type's declaration is not the one compiled against. Recompile.
    Changed(String),
}

/// One read transaction on a reader's connection. Every method sees the same index.
#[derive(Debug)]
pub struct Snapshot<'a> {
    reader: &'a Reader,
    txn: Transaction<'a>,
}

impl Reader {
    /// Run `f` in one read transaction, which ends when `f` returns.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says, or `f`'s error.
    pub fn snapshot<T>(
        &self,
        f: impl FnOnce(&Snapshot<'_>) -> Result<T, IndexError>,
    ) -> Result<T, IndexError> {
        // Unchecked only in that rusqlite cannot see that no other transaction is open
        // on this connection: a `Reader` is used from one thread and opens none but
        // this one. Dropping it rolls back, on every path.
        let txn = self.connection().unchecked_transaction().map_err(sqlite)?;
        f(&Snapshot { reader: self, txn })
    }

    /// The types being re-coerced (`types_stale`), which a query must not consult.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn stale_types(&self) -> Result<Vec<String>, IndexError> {
        stale_types(self.connection())
    }
}

fn stale_types(conn: &Connection) -> Result<Vec<String>, IndexError> {
    conn.prepare_cached("SELECT name FROM types_stale ORDER BY name")
        .map_err(sqlite)?
        .query_map([], |row| row.get(0))
        .map_err(sqlite)?
        .collect::<Result<_, _>>()
        .map_err(sqlite)
}

impl Snapshot<'_> {
    /// The declared types, to compile against.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn types(&self) -> Result<Registry, IndexError> {
        self.reader.types()
    }

    /// The types being re-coerced, to compile against.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn stale_types(&self) -> Result<Vec<String>, IndexError> {
        stale_types(&self.txn)
    }

    /// The id of the note at `path`, for `this`.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn note_id(&self, path: &str) -> Result<Option<i64>, IndexError> {
        self.txn
            .prepare_cached("SELECT id FROM notes WHERE path = ?1")
            .map_err(sqlite)?
            .query_row([path], |row| row.get(0))
            .optional()
            .map_err(sqlite)
    }

    /// The counts [`estimate`] needs.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn table_sizes(&self) -> Result<TableSizes, IndexError> {
        let (notes, fields, tasks, links) = self
            .txn
            .query_row(
                "SELECT (SELECT count(*) FROM notes), (SELECT count(*) FROM fields),
                        (SELECT count(*) FROM tasks), (SELECT count(*) FROM links)",
                [],
                |row| {
                    Ok((
                        count(row, 0)?,
                        count(row, 1)?,
                        count(row, 2)?,
                        count(row, 3)?,
                    ))
                },
            )
            .map_err(sqlite)?;
        let by_type = self
            .txn
            .prepare("SELECT type, count(*) FROM notes WHERE type IS NOT NULL GROUP BY type")
            .map_err(sqlite)?
            .query_map([], |row| Ok((row.get(0)?, count(row, 1)?)))
            .map_err(sqlite)?
            .collect::<Result<_, _>>()
            .map_err(sqlite)?;
        Ok(TableSizes {
            notes,
            fields,
            tasks,
            links,
            by_type,
        })
    }

    /// [`estimate`] for `statement`, with its source counted in this snapshot. A folder
    /// is one range count on the path index and a link source one count on a link
    /// index; types come from `sizes`. However many sides the source has, the counts
    /// together read at most as many index entries as there are notes.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn price(&self, statement: &Statement<'_>, sizes: &TableSizes) -> Result<u64, IndexError> {
        let rows = match statement.plan.source {
            SourceKind::Tasks => sizes.tasks,
            _ => {
                let (cap, mut budget) = (sizes.notes, sizes.notes);
                let source = &statement.plan.source_rows;
                self.source_rows(source, statement, sizes, cap, &mut budget)?
            }
        };
        Ok(estimate(statement, sizes, rows))
    }

    /// At most how many notes `source` selects, and no more than `cap`. `budget` is
    /// the index entries the counts may still read; a count it cuts short is `cap`,
    /// which is still an upper bound.
    fn source_rows(
        &self,
        source: &SourceRows,
        statement: &Statement<'_>,
        sizes: &TableSizes,
        cap: u64,
        budget: &mut u64,
    ) -> Result<u64, IndexError> {
        Ok(match source {
            SourceRows::All => cap,
            SourceRows::Type(name) => sizes.by_type.get(name).copied().unwrap_or(0).min(cap),
            SourceRows::Folder { from, to } => counted(cap, budget, |limit| {
                self.txn
                    .prepare_cached(
                        "SELECT count(*) FROM
                             (SELECT 1 FROM notes WHERE path >= ?1 AND path < ?2 LIMIT ?3)",
                    )
                    .map_err(sqlite)?
                    .query_row((from, to, limit), |row| count(row, 0))
                    .map_err(sqlite)
            })?,
            SourceRows::Backlinks(param) => counted(cap, budget, |limit| {
                self.links(
                    "SELECT count(*) FROM (SELECT 1 FROM links WHERE dst_note IN
                         (SELECT id FROM notes WHERE id = ?1
                          UNION SELECT sc.id FROM notes t0
                            JOIN notes sc ON sc.path = t0.sidecar_path WHERE t0.id = ?1)
                         LIMIT ?2)",
                    self.anchor(statement, param)?,
                    limit,
                )
            })?,
            // A tag or an unresolved link leads to no note.
            SourceRows::Outlinks(param) => counted(cap, budget, |limit| {
                self.links(
                    "SELECT count(*) FROM (SELECT 1 FROM links
                         WHERE dst_note IS NOT NULL AND src_note IN
                         (SELECT id FROM notes WHERE id = ?1
                          UNION SELECT sc.id FROM notes t0
                            JOIN notes sc ON sc.path = t0.sidecar_path WHERE t0.id = ?1)
                         LIMIT ?2)",
                    self.anchor(statement, param)?,
                    limit,
                )
            })?,
            SourceRows::And(of) => {
                let mut least = cap;
                for part in of {
                    least = self.source_rows(part, statement, sizes, least, budget)?;
                }
                least
            }
            SourceRows::Or(of) => {
                let mut sum = 0;
                for part in of {
                    if sum >= cap {
                        break;
                    }
                    sum += self.source_rows(part, statement, sizes, cap - sum, budget)?;
                }
                sum
            }
        })
    }

    /// The note the parameter `name` of `statement` binds: `this` or a link.
    fn anchor(&self, statement: &Statement<'_>, name: &str) -> Result<Option<i64>, IndexError> {
        match statement.params.iter().find(|(have, _)| have == name) {
            Some((_, Param::Int(id))) => Ok(Some(*id)),
            Some((_, Param::Link { target, .. })) => self.link_target(target),
            _ => Err(IndexError::Sqlite {
                message: format!("the source's parameter {name} names no note"),
                class: serat_core::SqliteClass::Store,
            }),
        }
    }

    fn links(&self, sql: &str, anchor: Option<i64>, limit: i64) -> Result<u64, IndexError> {
        self.txn
            .prepare_cached(sql)
            .map_err(sqlite)?
            .query_row((anchor, limit), |row| count(row, 0))
            .map_err(sqlite)
    }

    /// Check, price and run `statement`.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn run(
        &self,
        statement: &Statement<'_>,
        sizes: &TableSizes,
    ) -> Result<QueryOutcome, IndexError> {
        match registry::check(&self.txn, &statement.deps.types, statement.deps.every_type)? {
            Staleness::Current => {}
            Staleness::Updating(name) => return Ok(QueryOutcome::Updating(name)),
            Staleness::Changed(name) => return Ok(QueryOutcome::Changed(name)),
        }
        let work = self.price(statement, sizes)?;
        if work > REFUSE_WORK {
            return Ok(QueryOutcome::Expensive { work });
        }

        // Not cached: the text is the user's, and would push the fixed reads out.
        let mut stmt = self.txn.prepare(statement.sql).map_err(sqlite)?;
        if !stmt.readonly() {
            return Err(IndexError::Sqlite {
                message: "the statement would write".to_owned(),
                class: serat_core::SqliteClass::Store,
            });
        }
        let mut unresolved = Vec::new();
        for (name, param) in statement.params {
            let index =
                stmt.parameter_index(name)
                    .map_err(sqlite)?
                    .ok_or_else(|| IndexError::Sqlite {
                        message: format!("the statement has no parameter {name}"),
                        class: serat_core::SqliteClass::Store,
                    })?;
            match param {
                Param::Text(text) => stmt.raw_bind_parameter(index, text),
                Param::Num(number) => stmt.raw_bind_parameter(index, number),
                Param::Int(number) => stmt.raw_bind_parameter(index, number),
                Param::Link { target, span } => {
                    let id = self.link_target(target)?;
                    if id.is_none() {
                        unresolved.push(UnresolvedLink {
                            target: target.clone(),
                            span: *span,
                        });
                    }
                    stmt.raw_bind_parameter(index, id)
                }
            }
            .map_err(sqlite)?;
        }

        let layout = Layout::of(&stmt, statement)?;
        let mut rows = Vec::new();
        let mut truncated = false;
        let mut cursor = stmt.raw_query();
        while let Some(row) = cursor.next().map_err(sqlite)? {
            if rows.len() == ROW_CAP as usize {
                truncated = true;
                break;
            }
            rows.push(layout.read(row, statement).map_err(sqlite)?);
        }
        Ok(QueryOutcome::Rows {
            rows: QueryRows {
                rows,
                truncated,
                unresolved,
            },
            work,
        })
    }

    /// The note a `[[target]]` names, by the resolver backlinks use (architecture
    /// §9.3), so that SQ and the backlinks pane cannot disagree.
    fn link_target(&self, target: &str) -> Result<Option<i64>, IndexError> {
        let path = self.reader.resolve_targets(&[fold_case(target)])?;
        match path.into_iter().next().flatten() {
            Some(path) => self
                .txn
                .prepare_cached("SELECT id FROM notes WHERE path = :path")
                .map_err(sqlite)?
                .query_row(named_params! { ":path": path }, |row| row.get(0))
                .optional()
                .map_err(sqlite),
            None => Ok(None),
        }
    }
}

fn count(row: &Row<'_>, at: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(at).map(|n| u64::try_from(n).unwrap_or(0))
}

/// Run `read`, a count that stops at the limit it is given, within `cap` and `budget`.
fn counted(
    cap: u64,
    budget: &mut u64,
    read: impl FnOnce(i64) -> Result<u64, IndexError>,
) -> Result<u64, IndexError> {
    let limit = cap.min(*budget);
    if limit == 0 {
        return Ok(cap);
    }
    let found = read(i64::try_from(limit).unwrap_or(i64::MAX))?;
    *budget -= found.min(*budget);
    Ok(if found == limit { cap } else { found })
}

/// Where each result column of lowering.md §6 is.
struct Layout {
    note_id: Option<usize>,
    base_hash: Option<usize>,
    patchable: Option<usize>,
    path: Option<usize>,
    task_id: Option<usize>,
    group: Option<usize>,
    date: Option<usize>,
    /// The value, and `_fid`, `_raw`, `_n` for an anchored column.
    cells: Vec<(usize, Option<[usize; 3]>)>,
}

impl Layout {
    fn of(stmt: &rusqlite::Statement<'_>, statement: &Statement<'_>) -> Result<Self, IndexError> {
        let at = |name: &str| stmt.column_index(name).ok();
        let needed = |name: String| stmt.column_index(&name).map_err(sqlite);
        let cells = statement
            .columns
            .iter()
            .map(|column: &Column| {
                let anchor = if column.anchor {
                    Some([
                        needed(format!("{}_fid", column.name))?,
                        needed(format!("{}_raw", column.name))?,
                        needed(format!("{}_n", column.name))?,
                    ])
                } else {
                    None
                };
                Ok((needed(column.name.clone())?, anchor))
            })
            .collect::<Result<_, IndexError>>()?;
        Ok(Self {
            note_id: at("note_id"),
            base_hash: at("base_hash"),
            patchable: at("patchable"),
            path: at("path"),
            task_id: at("task_id"),
            group: statement.view.grouped.then(|| at("grp")).flatten(),
            date: statement.view.dated.then(|| at("on_date")).flatten(),
            cells,
        })
    }

    fn read(&self, row: &Row<'_>, statement: &Statement<'_>) -> rusqlite::Result<QueryRow> {
        let (columns, view) = (statement.columns, statement.view);
        let source = match (self.note_id, self.base_hash, self.patchable, self.path) {
            (Some(note_id), Some(base_hash), Some(patchable), Some(path)) => Some(RowSource {
                note_id: row.get(note_id)?,
                base_hash: row.get(base_hash)?,
                patchable: row.get(patchable)?,
                path: row.get(path)?,
            }),
            _ => None,
        };
        let cells = self
            .cells
            .iter()
            .zip(columns)
            .map(|(&(at, anchor), column)| {
                let anchor = match anchor {
                    Some([field_id, raw, n]) => Some(FieldAnchor {
                        field_id: row.get(field_id)?,
                        raw: row.get(raw)?,
                        count: row.get(n)?,
                    }),
                    None => None,
                };
                Ok(Cell {
                    value: value(row.get_ref(at)?, Some(column.kind))?,
                    anchor,
                })
            })
            .collect::<rusqlite::Result<_>>()?;
        let extra = |at: Option<usize>, kind: Option<ColumnKind>| {
            at.map(|at| value(row.get_ref(at)?, kind)).transpose()
        };
        Ok(QueryRow {
            source,
            task_id: self.task_id.map(|at| row.get(at)).transpose()?,
            group: extra(self.group, view.group_kind)?,
            date: extra(self.date, Some(ColumnKind::Date))?,
            cells,
        })
    }
}

/// A SQLite value as the column's kind says to read it.
#[allow(clippy::cast_precision_loss)]
fn value(raw: ValueRef<'_>, kind: Option<ColumnKind>) -> rusqlite::Result<Value> {
    Ok(match raw {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) if kind == Some(ColumnKind::Bool) => Value::Bool(n != 0),
        ValueRef::Integer(n) => Value::Num(n as f64),
        ValueRef::Real(n) => Value::Num(n),
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            let text = String::from_utf8_lossy(bytes).into_owned();
            if kind == Some(ColumnKind::List) {
                list(&text)
            } else {
                Value::Text(text)
            }
        }
    })
}

/// A list cell arrives as a JSON array (lowering.md §5, pass 7).
fn list(json: &str) -> Value {
    fn item(value: serde_json::Value) -> Value {
        match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => n.as_f64().map_or(Value::Null, Value::Num),
            serde_json::Value::String(s) => Value::Text(s),
            other => Value::Text(other.to_string()),
        }
    }
    match serde_json::from_str::<Vec<serde_json::Value>>(json) {
        Ok(items) => Value::List(items.into_iter().map(item).collect()),
        Err(_) => Value::Text(json.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serat_core::query::{Deps, RollupPlan};

    #[test]
    fn the_estimate_is_lowering_section_8() {
        let sizes = TableSizes {
            notes: 1_000,
            fields: 0,
            tasks: 50,
            links: 2_500,
            by_type: BTreeMap::from([("project".to_owned(), 100)]),
        };
        let mut plan = Plan {
            source: SourceKind::Type,
            source_rows: SourceRows::All,
            tables: Vec::new(),
            indexes: Vec::new(),
            full_scan: false,
            early_pivots: 2,
            late_pivots: 0,
            per_note: false,
            probes: 1,
            rollups: vec![RollupPlan {
                out: true,
                tasks: false,
                pivots: 1,
                links_only: false,
                after_limit: true,
            }],
            stages: 1,
            row_cap: 10,
        };
        let deps = Deps::default();
        let work = |plan: &Plan| {
            estimate(
                &Statement {
                    sql: "",
                    params: &[],
                    columns: &[],
                    view: serat_core::query::View {
                        kind: serat_core::query::ViewKind::Table,
                        grouped: false,
                        group_kind: None,
                        dated: false,
                    },
                    plan,
                    deps: &deps,
                },
                &sizes,
                100,
            )
        };
        // S 100, D 3: 100 x 6 + 10 x (1 + 3 x 5).
        assert_eq!(work(&plan), 600 + 160);
        plan.rollups[0].after_limit = false;
        assert_eq!(work(&plan), 600 + 1_600);
        plan.source = SourceKind::Tasks;
        assert_eq!(work(&plan), 300 + 800);
        // The two joins of the ten rows shown, instead of all hundred.
        plan.source = SourceKind::Type;
        (plan.early_pivots, plan.late_pivots) = (0, 2);
        assert_eq!(work(&plan), 200 + 40 + 1_600);
        // One join early for all hundred, one late for the ten.
        (plan.early_pivots, plan.late_pivots) = (1, 1);
        assert_eq!(work(&plan), 200 + 200 + 20 + 1_600);
        // A link count reads each link once.
        plan.rollups[0].links_only = true;
        assert_eq!(work(&plan), 200 + 200 + 20 + 400);
        // 50 tasks of 1,000 notes: once per note is no more than once per task.
        plan.rollups.clear();
        plan.source = SourceKind::Tasks;
        plan.per_note = true;
        assert_eq!(work(&plan), 100 + 100 + 20);
    }

    /// A rollup over tasks costs the linked notes' tasks too: in a sparsely linked
    /// vault that alone takes it over the warning tier (ADR-0022 Amendment 1).
    #[test]
    fn a_rollup_over_tasks_is_priced_by_the_tasks_per_note() {
        let sizes = TableSizes {
            notes: 20_200,
            fields: 0,
            tasks: 80_000,
            links: 40_400,
            by_type: BTreeMap::new(),
        };
        let mut plan = Plan {
            source: SourceKind::All,
            source_rows: SourceRows::All,
            tables: Vec::new(),
            indexes: Vec::new(),
            full_scan: true,
            early_pivots: 0,
            late_pivots: 0,
            per_note: false,
            probes: 0,
            rollups: vec![RollupPlan {
                out: true,
                tasks: false,
                pivots: 0,
                links_only: false,
                after_limit: false,
            }],
            stages: 1,
            row_cap: 501,
        };
        let deps = Deps::default();
        let work = |plan: &Plan| {
            estimate(
                &Statement {
                    sql: "",
                    params: &[],
                    columns: &[],
                    view: serat_core::query::View {
                        kind: serat_core::query::ViewKind::Table,
                        grouped: false,
                        group_kind: None,
                        dated: false,
                    },
                    plan,
                    deps: &deps,
                },
                &sizes,
                sizes.notes,
            )
        };
        // S 20,200, D 2, T 4.
        assert_eq!(work(&plan), 20_200 + 20_200 * 7);
        assert!(work(&plan) < WARN_WORK);
        plan.rollups[0].tasks = true;
        assert_eq!(work(&plan), 20_200 + 20_200 * 15);
        assert!(work(&plan) > WARN_WORK);
    }
}
