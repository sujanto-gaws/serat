//! Compile, pin the one statement, bind and run.
//!
//! serat-index has no SQ executor yet (task #276), so the statement runs through
//! rusqlite on the index serat-index built, with the compiled parameters bound here
//! and links resolved by serat-index's own [`PathResolver`]. When the executor
//! lands, [`run`] is what moves onto it. Its `types_stale` and `spec_hash` check,
//! and the warnings `unresolved-link` and `expensive`, are not exercised here.

use rusqlite::Connection;
use rusqlite::types::{Value as Sql, ValueRef};
use serat_core::fold_case;
use serat_index::read::PathResolver;
use serat_sq::{Column, ColumnKind, Compiled, Context, Diagnostic, Param, compile};
use serde_json::{Value, json};

use crate::doc::diagnostic;
use crate::fixture::Fixture;

/// The date every query is compiled on (§1 step 2).
pub const TODAY: &str = "2026-03-01";

/// Compile `query` against the fixture's registry.
///
/// # Errors
///
/// The compiler's diagnostics.
pub fn compiled(
    fixture: &Fixture,
    query: &str,
    this_note: Option<i64>,
    stale: &[String],
) -> Result<Compiled, Vec<Diagnostic>> {
    compile(
        query,
        &Context {
            schema: &fixture.registry,
            stale,
            today: TODAY,
            this_note,
            row_cap: 500,
        },
    )
}

/// `code a..b "token"` for each, sorted.
#[must_use]
pub fn described(query: &str, diagnostics: &[Diagnostic]) -> Vec<String> {
    let mut out: Vec<String> = diagnostics
        .iter()
        .map(|d| {
            let token = query.get(d.span.start..d.span.end).unwrap_or("<bad span>");
            diagnostic(d.code.as_str(), d.span.start, d.span.end, token)
        })
        .collect();
    out.sort();
    out
}

/// How many statements `sql` holds: one, plus one for each `;` outside literals,
/// quoted names and comments that has something after it.
#[must_use]
pub fn statements(sql: &str) -> usize {
    let mut chars = sql.chars().peekable();
    let mut count = 0;
    // Whether the statement being read has any text yet.
    let mut open = false;
    while let Some(c) = chars.next() {
        match c {
            ';' => open = false,
            '-' if chars.peek() == Some(&'-') => while chars.next().is_some_and(|c| c != '\n') {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = ' ';
                for c in chars.by_ref() {
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            c if c.is_whitespace() => {}
            _ => {
                if !open {
                    count += 1;
                    open = true;
                }
                let close = match c {
                    '\'' | '"' | '`' => c,
                    '[' => ']',
                    _ => continue,
                };
                // A doubled quote closes and reopens, which reads the same.
                while chars.next().is_some_and(|c| c != close) {}
            }
        }
    }
    count
}

/// FR-STR-08 (§1 step 3): one statement, counted in the text and accepted by SQLite
/// with no text remaining.
///
/// # Errors
///
/// Which of the two disagreed.
pub fn one_statement(conn: &Connection, sql: &str) -> Result<(), String> {
    let count = statements(sql);
    if count != 1 {
        return Err(format!("{count} statements: {sql}"));
    }
    // rusqlite refuses text after the first statement (`MultipleStatement`).
    conn.prepare(sql)
        .map(drop)
        .map_err(|e| format!("SQLite did not prepare it as one statement: {e}"))
}

/// One result row.
#[derive(Debug)]
pub struct Row {
    /// Every result column by name, provenance included.
    pub cells: Vec<(String, Sql)>,
}

impl Row {
    /// The raw cell `name`.
    ///
    /// # Errors
    ///
    /// The statement has no such column, which is not the same as NULL.
    pub fn get(&self, name: &str) -> Result<Sql, String> {
        self.cells
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
            .ok_or_else(|| format!("the statement has no column `{name}`"))
    }
}

/// A run: the rows, and the link targets that resolved to nothing.
#[derive(Debug)]
pub struct Output {
    /// In the statement's order.
    pub rows: Vec<Row>,
    /// `Param::Link` targets bound as NULL.
    pub unresolved: Vec<String>,
}

/// The id `target` resolves to.
fn resolve(conn: &Connection, target: &str) -> rusqlite::Result<Option<i64>> {
    let paths: Vec<String> = conn
        .prepare("SELECT path FROM notes")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let resolver = PathResolver::new(paths.iter().map(String::as_str));
    match resolver.resolve(&fold_case(target)) {
        Some(path) => conn
            .query_row("SELECT id FROM notes WHERE path = ?1", [path], |r| r.get(0))
            .map(Some),
        None => Ok(None),
    }
}

/// Bind `compiled`'s parameters and read every row.
///
/// # Errors
///
/// A parameter the statement does not name, one left unbound, or SQLite's error.
pub fn run(fixture: &Fixture, compiled: &Compiled) -> Result<Output, String> {
    let fail = |e: rusqlite::Error| format!("SQLite: {e}");
    let conn = &fixture.conn;
    let mut statement = conn.prepare(&compiled.sql).map_err(fail)?;
    if statement.parameter_count() != compiled.params.len() {
        return Err(format!(
            "the statement has {} parameters and {} were given",
            statement.parameter_count(),
            compiled.params.len()
        ));
    }
    let mut unresolved = Vec::new();
    for (name, param) in &compiled.params {
        let at = statement
            .parameter_index(name)
            .map_err(fail)?
            .ok_or_else(|| format!("the statement does not name {name}"))?;
        let value = match param {
            Param::Text(t) => Sql::Text(t.clone()),
            Param::Num(n) => Sql::Real(*n),
            Param::Int(n) => Sql::Integer(*n),
            Param::Link { target, .. } => match resolve(conn, target).map_err(fail)? {
                Some(id) => Sql::Integer(id),
                None => {
                    unresolved.push(target.clone());
                    Sql::Null
                }
            },
        };
        statement.raw_bind_parameter(at, value).map_err(fail)?;
    }
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let mut rows = Vec::new();
    let mut cursor = statement.raw_query();
    while let Some(row) = cursor.next().map_err(fail)? {
        let cells = names
            .iter()
            .enumerate()
            .map(|(i, name)| Ok((name.clone(), row.get::<_, Sql>(i)?)))
            .collect::<rusqlite::Result<_>>()
            .map_err(fail)?;
        rows.push(Row { cells });
    }
    Ok(Output { rows, unresolved })
}

/// A number as JSON compares it: `12` and `12.0` are the same.
#[must_use]
pub fn number(n: f64) -> Value {
    json!(n)
}

/// A cell as §3's JSON rows write it.
#[must_use]
pub fn cell(value: &Sql, kind: Option<ColumnKind>) -> Value {
    match (ValueRef::from(value), kind) {
        (ValueRef::Null, _) => Value::Null,
        (ValueRef::Integer(0), Some(ColumnKind::Bool)) => Value::Bool(false),
        (ValueRef::Integer(1), Some(ColumnKind::Bool)) => Value::Bool(true),
        #[allow(clippy::cast_precision_loss)]
        (ValueRef::Integer(n), _) => number(n as f64),
        (ValueRef::Real(n), _) => number(n),
        (ValueRef::Text(t), kind) => {
            let t = String::from_utf8_lossy(t);
            match kind {
                Some(ColumnKind::List) => {
                    serde_json::from_str(&t).unwrap_or_else(|_| Value::from(t.as_ref()))
                }
                _ => Value::from(t.as_ref()),
            }
        }
        (ValueRef::Blob(_), _) => Value::from("<blob>"),
    }
}

/// The selected cells of one row.
///
/// # Errors
///
/// A column the statement does not return.
pub fn selected(row: &Row, columns: &[Column]) -> Result<Value, String> {
    columns
        .iter()
        .map(|c| Ok(cell(&row.get(&c.name)?, Some(c.kind))))
        .collect::<Result<_, String>>()
        .map(Value::Array)
}
