//! SQ: the query language of Serat (FR-STR-06..10, FR-STR-12, FR-BIN-04).
//!
//! [`compile`] takes a query's text and a [`SchemaProvider`] and returns either
//! diagnostics or exactly one SQL statement with its parameters, columns and cost
//! plan (ADR-0010). It executes nothing and links no database (architecture §2.1).
//!
//! The language is closed (ADR-0022, C-03). `grammar/sq.ebnf` is its syntax,
//! `grammar/lowering.md` its meaning and `grammar/conformance.md` its behaviour.
//! Nothing the user typed enters the SQL text: every literal and name is bound.

mod ast;
mod check;
mod diag;
mod emit;
mod ir;
mod lexer;
mod limits;
mod parser;

use serat_core::{ByteRange, SchemaProvider};

/// Whether the `test-hooks` feature is compiled in. serat-app asserts it is not in a
/// release build, because the feature exposes `compile_general`.
pub const TEST_HOOKS: bool = cfg!(feature = "test-hooks");

pub use diag::{Code, Diagnostic};
pub use serat_core::query::{
    Column, ColumnKind, Deps, Param, Plan, RollupPlan, SourceKind, SourceRows, Statement, View,
    ViewKind,
};

impl Compiled {
    /// The part an executor needs.
    #[must_use]
    pub fn statement(&self) -> Statement<'_> {
        Statement {
            sql: &self.sql,
            params: &self.params,
            columns: &self.columns,
            view: self.view,
            plan: &self.plan,
            deps: &self.deps,
        }
    }
}

/// What a query is compiled against.
pub struct Context<'a> {
    /// The declared types.
    pub schema: &'a dyn SchemaProvider,
    /// The names in `types_stale`: a query that consults one is refused.
    pub stale: &'a [String],
    /// The user's local date, `YYYY-MM-DD`.
    pub today: &'a str,
    /// The id of the note holding the query, for `this`.
    pub this_note: Option<i64>,
    /// The engine's row cap. The statement returns at most one row more, so that a
    /// view can tell the result was cut.
    pub row_cap: u32,
}

impl std::fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("stale", &self.stale)
            .field("today", &self.today)
            .field("this_note", &self.this_note)
            .field("row_cap", &self.row_cap)
            .finish_non_exhaustive()
    }
}

/// A compiled query.
#[derive(Debug, Clone, PartialEq)]
pub struct Compiled {
    /// One `WITH ... SELECT` statement.
    pub sql: String,
    /// Every parameter the statement names, and no other.
    pub params: Vec<(String, Param)>,
    /// The selected columns.
    pub columns: Vec<Column>,
    /// How to show them.
    pub view: View,
    /// Things to tell the user; the query still runs.
    pub warnings: Vec<Diagnostic>,
    /// What it costs.
    pub plan: Plan,
    /// What it depends on.
    pub deps: Deps,
}

/// Compile `text`. Nothing runs.
///
/// # Errors
///
/// Every diagnostic that stops the query (FR-STR-07). A syntax error is reported
/// alone; kind errors may be reported together.
pub fn compile(text: &str, context: &Context<'_>) -> Result<Compiled, Vec<Diagnostic>> {
    compile_as(text, context, false)
}

/// [`compile`] without the lowerings of ADR-0022 Amendments 2 and 3: every rollup is
/// a subquery for each row that reads the linked notes, and fields are joined after
/// the limit only when none decides the rows. For the differential tests, which run
/// both statements and compare the rows.
///
/// # Errors
///
/// As [`compile`].
#[cfg(feature = "test-hooks")]
pub fn compile_general(text: &str, context: &Context<'_>) -> Result<Compiled, Vec<Diagnostic>> {
    compile_as(text, context, true)
}

fn compile_as(
    text: &str,
    context: &Context<'_>,
    general: bool,
) -> Result<Compiled, Vec<Diagnostic>> {
    if text.len() > limits::TEXT {
        let mut start = limits::TEXT;
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        return Err(vec![Diagnostic::new(
            Code::TooLarge,
            ByteRange::new(start, text.len()),
            "the query is longer than 16 KiB",
        )]);
    }
    let query = lexer::lex(text)
        .and_then(|tokens| parser::parse(text, &tokens))
        .map_err(|error| vec![error])?;
    emit::lower(text, &query, context, general)
}
