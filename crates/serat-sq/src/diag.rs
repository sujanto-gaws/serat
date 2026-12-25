//! Diagnostics: a code, a byte range in the query text and a message (lowering.md §9).

use serat_core::ByteRange;

/// Why a query was refused or what it was warned about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// No token fits.
    LexError,
    /// No production fits.
    SyntaxError,
    /// A date literal that is not a calendar day.
    BadDate,
    /// A type that is not declared.
    UnknownType,
    /// A field or attribute that does not exist there.
    UnknownField,
    /// A function outside the closed list.
    UnknownFunction,
    /// A task status other than open or done; as a warning, a value outside `values`.
    UnknownValue,
    /// Two kinds that do not go together.
    KindMismatch,
    /// An undeclared field where nothing says which column to read.
    KindNeeded,
    /// Too few or too many arguments.
    WrongArity,
    /// A let used above its line.
    LetBeforeDefinition,
    /// A let that takes a name in use.
    DuplicateName,
    /// A plain field after `group by`, or an aggregate without one.
    NotGrouped,
    /// An `and` in the source joins types that exclude each other.
    EmptySource,
    /// `this` where no note holds the query.
    NoThis,
    /// Over one of the limits of lowering.md §8.
    TooLarge,
    /// A consulted type is listed in `types_stale`: its rows are still being
    /// re-coerced (ADR-0021 Amendment 1 §4). Retryable.
    TypesUpdating,
    /// Warning: a field no type declares.
    UndeclaredField,
    /// Warning: a field declared with several kinds.
    KindConflict,
}

impl Code {
    /// The name the grammar files use.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LexError => "lex-error",
            Self::SyntaxError => "syntax-error",
            Self::BadDate => "bad-date",
            Self::UnknownType => "unknown-type",
            Self::UnknownField => "unknown-field",
            Self::UnknownFunction => "unknown-function",
            Self::UnknownValue => "unknown-value",
            Self::KindMismatch => "kind-mismatch",
            Self::KindNeeded => "kind-needed",
            Self::WrongArity => "wrong-arity",
            Self::LetBeforeDefinition => "let-before-definition",
            Self::DuplicateName => "duplicate-name",
            Self::NotGrouped => "not-grouped",
            Self::EmptySource => "empty-source",
            Self::NoThis => "no-this",
            Self::TooLarge => "too-large",
            Self::TypesUpdating => "types-updating",
            Self::UndeclaredField => "undeclared-field",
            Self::KindConflict => "kind-conflict",
        }
    }
}

/// One error or warning, at a byte range of the query text (FR-STR-07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// What kind.
    pub code: Code,
    /// The offending token.
    pub span: ByteRange,
    /// For a person; not normative.
    pub message: String,
}

impl Diagnostic {
    pub(crate) fn new(code: Code, span: ByteRange, message: impl Into<String>) -> Self {
        Self {
            code,
            span,
            message: message.into(),
        }
    }
}
