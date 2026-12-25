//! SQ, composed (FR-STR-06..09, NFR-PRF-05; ADR-0010, ADR-0021 Amendment 1 §4).
//!
//! serat-sq compiles and serat-index runs; neither may depend on the other
//! (architecture §2.1), so they meet here and nowhere else. No rule of the language
//! or of execution lives in this file.
//!
//! A query is compiled and run in one read snapshot, so the types it was checked
//! against are the types its rows were read under. Call it off the webview thread
//! (`offload`), with a pool [`Reader`], never the writer.

use std::sync::{Mutex, MutexGuard, PoisonError};

use serat_core::IndexError;
use serat_index::Reader;
use serat_index::query::{QueryOutcome, QueryRows, ROW_CAP, TableSizes, WARN_WORK};
use serat_sq::{Column, Context, Diagnostic, Plan, View, compile};

/// One query to run.
#[derive(Debug, Clone, Copy)]
pub struct QueryRequest<'a> {
    /// The SQ text.
    pub text: &'a str,
    /// The user's local date, `YYYY-MM-DD`.
    pub today: &'a str,
    /// The path of the note that holds the query, for `this`.
    pub this_path: Option<&'a str>,
}

/// What a query came to.
#[derive(Debug, Clone, PartialEq)]
pub enum QueryAnswer {
    /// It did not compile; nothing ran. `types-updating` is one of these, and is
    /// retried at the next `index.changed`.
    Refused(Vec<Diagnostic>),
    /// Not run: this type is being re-coerced. Retry at the next `index.changed`.
    Updating(String),
    /// Not run: the estimate of its work is over serat-index's `REFUSE_WORK`.
    Expensive {
        /// The estimate.
        work: u64,
    },
    /// It ran.
    Ran(Box<Ran>),
}

/// A query that ran.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    /// The rows, their provenance and the links that resolved to nothing.
    pub rows: QueryRows,
    /// The selected columns.
    pub columns: Vec<Column>,
    /// How to show them.
    pub view: View,
    /// The compiler's warnings.
    pub warnings: Vec<Diagnostic>,
    /// The cost shape.
    pub plan: Plan,
    /// The statement, for the query inspector (ADR-0010).
    pub sql: String,
    /// The estimate of its work.
    pub work: u64,
    /// The estimate is over `WARN_WORK`: warn `expensive` (lowering.md §8).
    pub expensive: bool,
}

/// Runs queries against one vault's index, keeping the table sizes between them.
#[derive(Debug, Default)]
pub struct QueryService {
    cache: Mutex<SizeCache>,
}

#[derive(Debug, Default)]
struct SizeCache {
    /// How many `index.changed` there have been.
    generation: u64,
    sizes: Option<TableSizes>,
}

impl QueryService {
    /// Call on every `index.changed`: the next query counts the tables again.
    pub fn index_changed(&self) {
        let mut cache = self.cache();
        cache.generation += 1;
        cache.sizes = None;
    }

    /// Put `sizes` in the cache, so a test can price a query of a small vault.
    #[doc(hidden)]
    pub fn seed_sizes(&self, sizes: TableSizes) {
        self.cache().sizes = Some(sizes);
    }

    fn cache(&self) -> MutexGuard<'_, SizeCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Compile `request` against the index `reader` sees and run it.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn run(
        &self,
        reader: &Reader,
        request: &QueryRequest<'_>,
    ) -> Result<QueryAnswer, IndexError> {
        // Read before the snapshot: sizes counted in a snapshot that an
        // `index.changed` has overtaken are used once and not kept.
        let generation = self.cache().generation;
        reader.snapshot(|snapshot| {
            let schema = snapshot.types()?;
            let stale = snapshot.stale_types()?;
            let this_note = match request.this_path {
                Some(path) => snapshot.note_id(path)?,
                None => None,
            };
            let context = Context {
                schema: &schema,
                stale: &stale,
                today: request.today,
                this_note,
                row_cap: ROW_CAP,
            };
            let compiled = match compile(request.text, &context) {
                Ok(compiled) => compiled,
                Err(diagnostics) => return Ok(QueryAnswer::Refused(diagnostics)),
            };
            let cached = self.cache().sizes.clone();
            let sizes = match cached {
                Some(sizes) => sizes,
                None => {
                    let sizes = snapshot.table_sizes()?;
                    let mut cache = self.cache();
                    if cache.generation == generation {
                        cache.sizes = Some(sizes.clone());
                    }
                    sizes
                }
            };
            Ok(match snapshot.run(&compiled.statement(), &sizes)? {
                QueryOutcome::Rows { rows, work } => QueryAnswer::Ran(Box::new(Ran {
                    rows,
                    columns: compiled.columns,
                    view: compiled.view,
                    warnings: compiled.warnings,
                    plan: compiled.plan,
                    sql: compiled.sql,
                    work,
                    expensive: work > WARN_WORK,
                })),
                QueryOutcome::Expensive { work } => QueryAnswer::Expensive { work },
                // `Changed` cannot happen: compiled and run in one snapshot.
                QueryOutcome::Updating(name) | QueryOutcome::Changed(name) => {
                    QueryAnswer::Updating(name)
                }
            })
        })
    }
}
