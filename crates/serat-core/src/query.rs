//! What a compiled query is made of: the statement's parameters, its columns, its
//! cost shape and what it depends on. serat-sq produces it and serat-index runs it;
//! neither depends on the other (architecture §2.1), so the shape lives here.

use crate::ByteRange;

/// A value to bind. The name includes the colon.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    /// A string, a date or a name from the query, or today's date.
    Text(String),
    /// A number literal.
    Num(f64),
    /// A boolean (0 or 1), `:this` or `:cap`.
    Int(i64),
    /// The id `target` resolves to, found by the executor in the snapshot that runs
    /// the statement; NULL, with the warning `unresolved-link`, if it does not.
    Link {
        /// The link's target, without alias or anchor.
        target: String,
        /// Where the link is in the query text.
        span: ByteRange,
    },
}

/// The kind of a selected column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// Text.
    Text,
    /// Number.
    Num,
    /// Date, possibly with a time.
    Date,
    /// 0 or 1.
    Bool,
    /// A JSON array in one cell.
    List,
    /// An undeclared field: the literal as written.
    Any,
}

impl ColumnKind {
    /// The name the grammar files use.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Num => "Num",
            Self::Date => "Date",
            Self::Bool => "Bool",
            Self::List => "List",
            Self::Any => "Any",
        }
    }
}

/// One selected column. The result column is `name`; a column with an anchor also has
/// `name_fid`, `name_raw` and `name_n` (lowering.md §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// `c1`, `c2`, ...
    pub name: String,
    /// The text after `as`, or the expression as written.
    pub heading: String,
    /// What the values are.
    pub kind: ColumnKind,
    /// The cell can be traced to one field row.
    pub anchor: bool,
}

/// How the rows are to be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// The default.
    Table,
    /// `as list`.
    List,
    /// `as board`.
    Board,
    /// `as calendar`.
    Calendar,
    /// `as gallery`.
    Gallery,
}

/// The view, and which extra columns the statement returns for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// The kind.
    pub kind: ViewKind,
    /// The statement has a column `grp`, its first sort key.
    pub grouped: bool,
    /// What `grp` holds, when there is one.
    pub group_kind: Option<ColumnKind>,
    /// The statement has a column `on_date`.
    pub dated: bool,
}

/// What the `from` clause lets SQLite start from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// Notes of declared types.
    Type,
    /// A tag.
    Tag,
    /// A folder.
    Folder,
    /// Backlinks or outlinks.
    Link,
    /// `from tasks`, with or without `in`.
    Tasks,
    /// Every note or every asset.
    All,
    /// A combination with `and`, `or` or `not`.
    Mixed,
}

/// What bounds the number of notes a source selects, so the executor can count them
/// before the statement runs (lowering.md §8).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SourceRows {
    /// Nothing counted: every note.
    #[default]
    All,
    /// The notes of a type.
    Type(String),
    /// The paths in `from <= path < to`.
    Folder {
        /// The first path of the range.
        from: String,
        /// The first path past it.
        to: String,
    },
    /// The links to the note this parameter of the statement names.
    Backlinks(String),
    /// The links from the note this parameter of the statement names.
    Outlinks(String),
    /// At most the smallest of these.
    And(Vec<SourceRows>),
    /// At most the sum of these.
    Or(Vec<SourceRows>),
}

/// One rollup's share of the cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupPlan {
    /// `out` (true) or `in`.
    pub out: bool,
    /// Reads the linked notes' tasks.
    pub tasks: bool,
    /// Field joins inside the subquery.
    pub pivots: usize,
    /// An unfiltered `count`: the subquery reads `links` alone (ADR-0022 Amendment 2).
    pub links_only: bool,
    /// Runs only for the rows shown.
    pub after_limit: bool,
    /// Computed for every row in one grouped pass over the linked notes, not once per
    /// row (ADR-0022 Amendment 3).
    pub grouped: bool,
}

/// The cost of a query before it runs (design goal 4, lowering.md §8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// What rows come from.
    pub source: SourceKind,
    /// How to count the notes the source selects. Unused for `from tasks`.
    pub source_rows: SourceRows,
    /// Tables the statement reads.
    pub tables: Vec<&'static str>,
    /// Indexes the statement's shape offers SQLite. The planner makes the choice.
    pub indexes: Vec<&'static str>,
    /// Nothing narrows the source through an index: every note (or task) is visited.
    pub full_scan: bool,
    /// Field joins made before the limit: the fields that decide the rows.
    pub early_pivots: usize,
    /// Field joins made after the limit, for the rows shown only.
    pub late_pivots: usize,
    /// The early joins are made once for each note with tasks, not once for each task.
    pub per_note: bool,
    /// `EXISTS`, `len` and per-cell counts, E.
    pub probes: usize,
    /// The rollups.
    pub rollups: Vec<RollupPlan>,
    /// Let levels.
    pub stages: usize,
    /// The bound of `:cap`.
    pub row_cap: u64,
}

/// What the kinds were taken from (ADR-0021 decision 5 and Amendment 1 §4). The
/// executor compares it with `types` in the snapshot that runs the statement.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Deps {
    /// Each type consulted with the `spec_hash` seen, or `None` for "not declared".
    pub types: Vec<(String, Option<String>)>,
    /// A field was looked up on an untyped source: a type that appears, or any stale
    /// mark, invalidates the statement.
    pub every_type: bool,
    /// Those fields, with the kind found; `None` for undeclared or conflicting.
    pub fields: Vec<(String, Option<ColumnKind>)>,
}

/// One compiled statement, borrowed from its compiler's result.
#[derive(Debug, Clone, Copy)]
pub struct Statement<'a> {
    /// One `WITH ... SELECT` statement.
    pub sql: &'a str,
    /// Every parameter the statement names, and no other.
    pub params: &'a [(String, Param)],
    /// The selected columns.
    pub columns: &'a [Column],
    /// How to show them, and which extra columns the statement returns for that.
    pub view: View,
    /// What it costs.
    pub plan: &'a Plan,
    /// What it depends on.
    pub deps: &'a Deps,
}
