//! The typed tree between the typechecker and the emitter. SQL fragments in it are
//! chosen from the compiler's constants; `{0}`, `{1}` stand for the arguments.

use serat_core::ByteRange;

/// The kind of one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Text,
    Num,
    Date,
    Bool,
}

/// What an expression is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ty {
    Known(Kind),
    List(Kind),
    /// An undeclared field: nothing has chosen its column yet.
    Open,
    /// Already refused; say nothing more about it.
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    /// A placeholder such as `:p1`.
    Lit(String),
    /// A column of the row scope.
    Col(usize),
    Let(usize),
    Call(String, Vec<T>),
    /// `AND` or `OR`.
    Chain(&'static str, Vec<T>),
    Not(Box<T>),
    Compare(&'static str, Box<T>, Box<T>),
    In(Box<T>, Vec<T>),
    /// NULL counts as false, except where SQL cannot tell the difference.
    Nullable(Box<T>),
    Agg(&'static str, Option<Box<T>>),
    /// A field whose column is not chosen: the key.
    Open {
        key: String,
        this: bool,
    },
    Invalid,
}

/// A field as written, for the functions and operators that act on the field itself.
#[derive(Debug, Clone)]
pub(crate) struct FieldUse {
    pub key: String,
    /// The bound parameter of the key.
    pub param: String,
    pub list: bool,
    /// Written `this.key`: the field of the note holding the query.
    pub this: bool,
    pub values: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub(crate) struct T {
    pub node: Node,
    pub ty: Ty,
    pub span: ByteRange,
    /// Set for a plain reference to a field of the row (not through `this`).
    pub field: Option<FieldUse>,
}

/// Equal meaning, wherever it is written: how `group by` keys are matched.
impl PartialEq for T {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node
    }
}

impl T {
    pub(crate) fn new(node: Node, ty: Ty, span: ByteRange) -> Self {
        Self {
            node,
            ty,
            span,
            field: None,
        }
    }

    pub(crate) fn invalid(span: ByteRange) -> Self {
        Self::new(Node::Invalid, Ty::Error, span)
    }

    pub(crate) fn children(&self) -> Vec<&T> {
        match &self.node {
            Node::Call(_, of) | Node::Chain(_, of) => of.iter().collect(),
            Node::Not(a) | Node::Nullable(a) => vec![a],
            Node::Compare(_, a, b) => vec![a, b],
            Node::In(a, list) => std::iter::once(&**a).chain(list).collect(),
            Node::Agg(_, a) => a.iter().map(|a| &**a).collect(),
            Node::Lit(_) | Node::Col(_) | Node::Let(_) | Node::Open { .. } | Node::Invalid => {
                Vec::new()
            }
        }
    }

    /// Every let the expression reads.
    pub(crate) fn lets(&self, out: &mut Vec<usize>) {
        if let Node::Let(i) = self.node {
            out.push(i);
        }
        for child in self.children() {
            child.lets(out);
        }
    }
}
