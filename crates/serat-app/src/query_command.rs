//! The `query` command (FR-STR-06..09, FR-VIW-01, NFR-PRF-05; US-11, US-12;
//! ADR-0010, ADR-0022): the mapping between the contract and [`crate::query`], and
//! nothing else.
//!
//! Never waits for the index and never touches the writer: a read-only [`Reader`]
//! per call, on the blocking pool (ADR-0002, design goal 2). The answer is capped
//! at 500 rows, so it is returned whole and not streamed.
//!
//! [`Reader`]: serat_index::Reader

use std::sync::{Arc, Once};

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use serat_core::query::{ColumnKind, ViewKind};
use serat_index::query::Value;
use serat_sq::{Code, Diagnostic};

use crate::ipc::{
    CellAnchor, IndexRead, IpcError, QueryAnswer, QueryArgs, QueryCell, QueryColumn,
    QueryColumnKind, QueryDiagnostic, QueryRow, QueryRowSource, QueryValue, QueryView,
    QueryViewKind, QueryWarning, Span,
};
use crate::offload;
use crate::query::{self, QueryRequest, Ran};
use crate::state::AppState;

impl AppState {
    /// `query`. Compile and run one statement against the open vault's index.
    ///
    /// # Errors
    ///
    /// As [`QueryArgs`] lists them.
    pub fn query(&self, args: &QueryArgs) -> Result<QueryAnswer, IpcError> {
        let this_path = args
            .this_path
            .as_deref()
            .map(Self::vault_path)
            .transpose()?;
        let (root, state, service) = self.query_context()?;
        let today = match &args.today {
            Some(today) if is_day(today) => today.clone(),
            Some(_) => return Err(bad_today()),
            None => day_of(&Timestamp::now().to_zoned(system_zone())),
        };
        let request = QueryRequest {
            text: &args.text,
            today: &today,
            this_path: this_path.as_ref().map(serat_core::VaultPath::as_str),
        };
        match crate::reads::read_when_ready(state, &root, None, |reader| {
            service.run(reader, &request)
        }) {
            IndexRead::Ready { value } => answer(&args.text, value),
            IndexRead::NotReady { state } => Err(IpcError::IndexUnavailable { state }),
        }
    }

    /// [`AppState::query`] on the blocking pool.
    ///
    /// # Errors
    ///
    /// As [`AppState::query`].
    pub async fn query_off_thread(
        self: &Arc<Self>,
        args: QueryArgs,
    ) -> Result<QueryAnswer, IpcError> {
        let state = Arc::clone(self);
        offload::blocking(move || state.query(&args)).await
    }
}

/// The user's time zone, or UTC where the system's cannot be read (lowering.md
/// §2), which is said once.
fn system_zone() -> TimeZone {
    static SAID: Once = Once::new();
    TimeZone::try_system().unwrap_or_else(|err| {
        SAID.call_once(|| eprintln!("serat: no local time zone, `today` is UTC's day: {err}"));
        TimeZone::UTC
    })
}

/// The calendar day in `now`'s own time zone, never UTC's (lowering.md §2).
fn day_of(now: &Zoned) -> String {
    now.date().to_string()
}

/// A calendar day written `YYYY-MM-DD`, and none of the other forms jiff parses.
fn is_day(text: &str) -> bool {
    // The length refuses jiff's six-digit signed years, which round-trip too.
    text.len() == 10
        && text
            .parse::<Date>()
            .is_ok_and(|day| day.to_string() == text)
}

/// The override is not in the query text, so the range is empty.
fn bad_today() -> IpcError {
    IpcError::SqCompile {
        diagnostics: vec![QueryDiagnostic {
            code: Code::BadDate.as_str().to_owned(),
            message: "`today` is not a date written YYYY-MM-DD".to_owned(),
            byte_start: 0,
            byte_end: 0,
            span: Span { start: 0, end: 0 },
        }],
    }
}

fn answer(text: &str, answer: query::QueryAnswer) -> Result<QueryAnswer, IpcError> {
    match answer {
        query::QueryAnswer::Ran(ran) => Ok(rows(text, *ran)),
        query::QueryAnswer::Refused(found) => Err(refused(text, &found)),
        query::QueryAnswer::Updating(name) => Err(IpcError::TypesUpdating {
            message: format!("the type {name} is being updated"),
        }),
        query::QueryAnswer::Expensive { work } => Err(IpcError::Expensive { estimate: work }),
    }
}

/// `types-updating` is retried, so it is its own error unless something else is
/// wrong too, which retrying would not mend.
fn refused(text: &str, found: &[Diagnostic]) -> IpcError {
    match found.first() {
        Some(first) if found.iter().all(|d| d.code == Code::TypesUpdating) => {
            IpcError::TypesUpdating {
                message: first.message.clone(),
            }
        }
        _ => IpcError::SqCompile {
            diagnostics: found.iter().map(|d| diagnostic(text, d)).collect(),
        },
    }
}

fn diagnostic(text: &str, found: &Diagnostic) -> QueryDiagnostic {
    let utf16 = |byte: usize| {
        let units = text
            .char_indices()
            .take_while(|(at, _)| *at < byte)
            .map(|(_, c)| c.len_utf16())
            .sum::<usize>();
        saturate(units)
    };
    QueryDiagnostic {
        code: found.code.as_str().to_owned(),
        message: found.message.clone(),
        byte_start: saturate(found.span.start),
        byte_end: saturate(found.span.end),
        span: Span {
            start: utf16(found.span.start),
            end: utf16(found.span.end),
        },
    }
}

fn saturate(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn rows(text: &str, ran: Ran) -> QueryAnswer {
    let mut warnings = Vec::new();
    if ran.expensive {
        warnings.push(QueryWarning::Expensive { estimate: ran.work });
    }
    if !ran.rows.unresolved.is_empty() {
        warnings.push(QueryWarning::UnresolvedLink {
            targets: ran.rows.unresolved.into_iter().map(|l| l.target).collect(),
        });
    }
    warnings.extend(ran.warnings.iter().map(|w| QueryWarning::Compiler {
        diagnostic: diagnostic(text, w),
    }));
    let rows =
        ran.rows
            .rows
            .into_iter()
            .map(|row| {
                let source = row.source;
                let cells =
                    row.cells
                        .into_iter()
                        .map(|cell| QueryCell {
                            value: value(cell.value),
                            anchor: cell.anchor.zip(source.as_ref()).map(|(field, note)| {
                                CellAnchor {
                                    note_id: note.note_id,
                                    base_hash: note.base_hash.clone(),
                                    field_id: field.field_id,
                                    raw: field.raw,
                                    count: field.count,
                                }
                            }),
                        })
                        .collect();
                QueryRow {
                    source: source.map(|note| QueryRowSource {
                        path: note.path,
                        patchable: note.patchable,
                    }),
                    task_id: row.task_id,
                    group: row.group.map_or(QueryValue::Null, value),
                    date: row.date.map_or(QueryValue::Null, value),
                    cells,
                }
            })
            .collect();
    QueryAnswer {
        columns: ran
            .columns
            .into_iter()
            .map(|column| QueryColumn {
                name: column.heading,
                kind: column_kind(column.kind),
            })
            .collect(),
        rows,
        view: QueryView {
            kind: view_kind(ran.view.kind),
            grouped: ran.view.grouped,
            dated: ran.view.dated,
        },
        truncated: ran.rows.truncated,
        warnings,
    }
}

fn value(from: Value) -> QueryValue {
    match from {
        Value::Null => QueryValue::Null,
        Value::Text(s) => QueryValue::Text(s),
        Value::Num(n) => QueryValue::Num(n),
        Value::Bool(b) => QueryValue::Bool(b),
        Value::List(items) => QueryValue::List(items.into_iter().map(value).collect()),
    }
}

fn column_kind(kind: ColumnKind) -> QueryColumnKind {
    match kind {
        ColumnKind::Text => QueryColumnKind::Text,
        ColumnKind::Num => QueryColumnKind::Num,
        ColumnKind::Date => QueryColumnKind::Date,
        ColumnKind::Bool => QueryColumnKind::Bool,
        ColumnKind::List => QueryColumnKind::List,
        ColumnKind::Any => QueryColumnKind::Any,
    }
}

fn view_kind(kind: ViewKind) -> QueryViewKind {
    match kind {
        ViewKind::Table => QueryViewKind::Table,
        ViewKind::List => QueryViewKind::List,
        ViewKind::Board => QueryViewKind::Board,
        ViewKind::Calendar => QueryViewKind::Calendar,
        ViewKind::Gallery => QueryViewKind::Gallery,
    }
}

#[cfg(test)]
mod tests;
