//! Frontmatter values the parser refuses, or reads only in part (FR-STR-01, FR-STR-03,
//! US-09; task #379).
//!
//! serat-parse reports them beside the fields it reads. A key reported here gives no
//! field, no title and no type; the index keeps those a type could declare
//! (`fields_refused`). A null value (`key:`, `~`, `null`) is not a refusal.

use serde::{Deserialize, Serialize};

/// Whether `name` is a key Serat accepts: what a type can declare.
#[must_use]
pub fn is_key(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// Why a key's value, or a list item, was not read as written (architecture.md, open
/// design questions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// A map below its key or as a list item, a list inside a list, or uneven
    /// indentation. A map on the key's own line is read as text.
    Nested,
    /// An unquoted `[[Link]]` as a list item.
    UnquotedLink,
    /// A block text (a YAML block scalar), `|` or `>`.
    BlockText,
    /// A value that continues below its key's line, plain or quoted, or a flow list
    /// left open.
    Continued,
    /// Text after a closing quote, or a quote that never closes.
    Quote,
    /// Another form outside the subset: an anchor, alias or tag in a list item or
    /// below its key, a reserved first character, or a key Serat does not accept.
    Syntax,
}

impl RefusalReason {
    /// Every reason, in declaration order.
    pub const ALL: [Self; 6] = [
        Self::Nested,
        Self::UnquotedLink,
        Self::BlockText,
        Self::Continued,
        Self::Quote,
        Self::Syntax,
    ];

    /// The serialised name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nested => "nested",
            Self::UnquotedLink => "unquoted_link",
            Self::BlockText => "block_text",
            Self::Continued => "continued",
            Self::Quote => "quote",
            Self::Syntax => "syntax",
        }
    }
}

/// Why a key itself gives no field. A quoted key is ruled to be reported as
/// [`RefusalReason::Syntax`]; the others are told apart here so that they can be
/// counted while the owner decides (PRD v1.26, open questions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedKey {
    /// `due date:`
    Space,
    /// `a.b:`
    Dot,
    /// `"due":`
    Quoted,
    /// `a/b:`, `a(b):`: another character, with no space or dot.
    Other,
    /// `due:2026-01-01`: no colon on the line is followed by a space, a tab or its
    /// end, so it is no property.
    NoSpace,
}

/// One frontmatter key whose value was refused or read only in part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedValue {
    /// The key; a quoted one without its quotes.
    pub key: String,
    /// Why: of the value, or of the first refused item of a list. [`RefusalReason::Syntax`]
    /// when the key itself is refused.
    pub reason: RefusalReason,
    /// The reader could take part of what was written, or something other than it;
    /// it is not kept. `false`: it could take nothing.
    pub stored: bool,
    /// For a list with refused items, how many for each reason, in the order first
    /// met. Empty when it is the key's own value.
    pub items: Vec<(RefusalReason, u32)>,
    /// How many of the values or items counted as [`RefusalReason::Continued`] are
    /// quoted ones.
    pub continued_quoted: u32,
    /// Set when the key is refused for how it is written, whatever its value.
    pub bad_key: Option<RefusedKey>,
    /// Lines below this value that look like keys of their own. They are part of the
    /// value and give nothing.
    pub false_keys: u32,
    /// How many of those are `type`, and so set the note's type.
    pub false_types: u32,
}

impl RefusedValue {
    /// The key a type could declare that this is about, if there is one.
    #[must_use]
    pub fn declarable_key(&self) -> Option<&str> {
        is_key(&self.key).then_some(self.key.as_str())
    }

    /// A report of `key`'s own value, with no item and no false key.
    #[must_use]
    pub fn new(key: &str, reason: RefusalReason, stored: bool) -> Self {
        Self {
            key: key.to_owned(),
            reason,
            stored,
            items: Vec::new(),
            continued_quoted: 0,
            bad_key: None,
            false_keys: 0,
            false_types: 0,
        }
    }
}
