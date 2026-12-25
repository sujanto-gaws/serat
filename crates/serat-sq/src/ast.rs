//! The parsed query. One type per production of sq.ebnf; every node keeps its bytes.

use serat_core::ByteRange;

#[derive(Debug, Clone)]
pub(crate) struct Query {
    /// `from tasks`.
    pub tasks: bool,
    /// `None` only for `from tasks` without `in`.
    pub source: Option<Source>,
    /// `where` and `let` in the order written.
    pub body: Vec<Clause>,
    pub group: Vec<Expr>,
    pub select: Vec<SelectItem>,
    pub sort: Vec<SortKey>,
    pub limit: Option<u64>,
    pub view: Option<View>,
}

#[derive(Debug, Clone)]
pub(crate) enum Clause {
    Where(Expr),
    Let {
        name: String,
        span: ByteRange,
        value: LetValue,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum LetValue {
    Expr(Expr),
    Rollup(Box<Rollup>),
}

#[derive(Debug, Clone)]
pub(crate) enum Source {
    Type {
        name: String,
        name_span: ByteRange,
        span: ByteRange,
    },
    Tag(String),
    Folder(String),
    Notes,
    Assets,
    Backlinks(Target),
    Outlinks(Target),
    Not(Box<Source>),
    And(Vec<Source>),
    Or(Vec<Source>),
}

#[derive(Debug, Clone)]
pub(crate) struct Target {
    /// The inside of `[[..]]`; `None` for `this`.
    pub link: Option<String>,
    pub span: ByteRange,
}

#[derive(Debug, Clone)]
pub(crate) struct Rollup {
    pub out: bool,
    pub tasks: bool,
    pub filter: Option<Expr>,
    pub field: Option<FieldRef>,
    pub agg: String,
    pub span: ByteRange,
}

/// `[note.][file.]name`, or `this.[file.]name`.
#[derive(Debug, Clone)]
pub(crate) struct FieldRef {
    pub note: bool,
    pub file: bool,
    pub this: bool,
    pub name: String,
    pub span: ByteRange,
}

#[derive(Debug, Clone)]
pub(crate) struct Expr {
    pub kind: ExprKind,
    pub span: ByteRange,
    /// How deep the tree under it is, a flat chain counting each operand.
    pub depth: usize,
}

#[derive(Debug, Clone)]
pub(crate) enum ExprKind {
    Str(String),
    Num(f64),
    Date(String),
    Bool(bool),
    Tag(String),
    Link(String),
    This,
    Ref(FieldRef),
    Call {
        name: String,
        name_span: ByteRange,
        args: Vec<Expr>,
    },
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Not(Box<Expr>),
    Compare(Box<Expr>, &'static str, Box<Expr>),
    Has(Box<Expr>, Box<Expr>),
    In(Box<Expr>, Vec<Expr>),
    /// `+ -` chain; a duration term is a [`ExprKind::Duration`].
    Sum(Box<Expr>, Vec<(&'static str, Expr)>),
    /// `* /` chain.
    Product(Box<Expr>, Vec<(&'static str, Expr)>),
    Neg(Box<Expr>),
    Duration(u32, &'static str),
}

#[derive(Debug, Clone)]
pub(crate) struct SelectItem {
    pub expr: Expr,
    pub heading: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct SortKey {
    pub expr: Expr,
    pub desc: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct View {
    pub kind: String,
    pub span: ByteRange,
    pub on: Option<Expr>,
    pub group: Option<Expr>,
}

impl Expr {
    pub(crate) fn new(kind: ExprKind, span: ByteRange) -> Self {
        use ExprKind as E;
        let depth = match &kind {
            E::Or(of) | E::And(of) => of.len() + deepest(of),
            E::Sum(first, rest) | E::Product(first, rest) => {
                let below = rest.iter().map(|(_, e)| e.depth).max().unwrap_or(0);
                rest.len() + 1 + below.max(first.depth)
            }
            E::Call { args, .. } => 1 + deepest(args),
            E::Not(a) | E::Neg(a) => 1 + a.depth,
            E::Compare(a, _, b) | E::Has(a, b) => 1 + a.depth.max(b.depth),
            E::In(a, list) => 1 + a.depth.max(deepest(list)),
            _ => 1,
        };
        Self { kind, span, depth }
    }
}

fn deepest(of: &[Expr]) -> usize {
    of.iter().map(|e| e.depth).max().unwrap_or(0)
}
