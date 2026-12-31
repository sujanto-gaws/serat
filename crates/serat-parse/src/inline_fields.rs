//! Inline fields: line-form `key:: value` and bracketed `[key:: value]` or
//! `(key:: value)` (FR-STR-04; the grammar is ADR-0021 Amendment 1 §2).
//!
//! Ordinary Markdown (C-01): both render as plain text in every Markdown viewer that
//! does not understand them, so nothing about reading the file depends on Serat.
//!
//! The body is scanned once, line by line, against what comrak's tree says is code,
//! raw HTML, a link or a list item. Scanning each block's range instead would find a
//! nested item's field twice, once in the parent.

use serat_core::{Block, BlockKind, ByteRange, Field, FieldOwner, FieldSource, FieldValue};

use crate::line_index::lines;
use crate::wikilinks::Ranges;

/// A list item anywhere in the tree, and whether it is a checkbox item.
pub(crate) struct Item {
    pub(crate) range: ByteRange,
    pub(crate) task: bool,
}

/// What the scan needs to know about the document.
pub(crate) struct Context<'a> {
    /// In document order, so starts never decrease.
    pub(crate) blocks: &'a [Block],
    /// Sorted by start.
    pub(crate) items: &'a [Item],
    /// Code spans and blocks, HTML blocks and inline HTML: nothing inside is a field.
    pub(crate) code: &'a Ranges,
    /// Links, images and wikilinks: nothing that opens inside one is a field.
    pub(crate) links: &'a Ranges,
}

impl Context<'_> {
    fn blocked(&self, at: usize) -> bool {
        self.code.contains(at) || self.links.contains(at)
    }
}

/// One accepted occurrence, as offsets within its line.
struct Found<'l> {
    start: usize,
    end: usize,
    key: &'l str,
    value: &'l str,
    value_at: usize,
}

/// Every inline field of `text` from byte `from` (the end of the frontmatter) on, in
/// byte order.
pub(crate) fn scan(text: &str, from: usize, context: &Context<'_>) -> Vec<Field> {
    let mut fields = Vec::new();
    // Occurrences come in byte order, so one sweep over each nesting serves them all.
    let mut blocks = Enclosing::new(context.blocks, |block: &Block| block.range);
    let mut items = Enclosing::new(context.items, |item: &Item| item.range);
    let mut line_start = 0;
    for raw in lines(text) {
        let start = line_start;
        line_start += raw.len();
        if start < from || !raw.contains("::") {
            continue;
        }
        let line = raw.trim_end_matches(['\n', '\r']);

        let bracketed = bracketed_fields(line, start, context);
        let line_field = line_field(line, start, &bracketed, context);
        for found in line_field.into_iter().chain(bracketed) {
            fields.extend(to_field(&found, start, &mut blocks, &mut items));
        }
    }
    fields
}

/// The length of the key at the start of `text`: ASCII letters, digits, `_` and `-`,
/// starting with a letter or `_`.
fn key_length(text: &[u8]) -> Option<usize> {
    if !text
        .first()
        .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_')
    {
        return None;
    }
    Some(
        text.iter()
            .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            .count(),
    )
}

/// Whether an odd number of backslashes precedes `at`.
fn escaped(line: &[u8], at: usize) -> bool {
    line[..at].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 1
}

/// The bracketed fields of one line, left to right. They never overlap or nest: the
/// scan resumes after the closer of an accepted field, and at the next character
/// after a refused opener.
///
/// Closers are found in one pass for each kind of bracket, not by searching from
/// each opener, so a line of thousands of openers costs what it weighs.
fn bracketed_fields<'l>(line: &'l str, start: usize, context: &Context<'_>) -> Vec<Found<'l>> {
    let bytes = line.as_bytes();
    let closers = closers(bytes, start, context);
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let accepted = closers.get(at).copied().flatten().and_then(|close| {
            if escaped(bytes, at) || context.blocked(start + at) {
                return None;
            }
            let key_at = at + 1;
            let key_end = key_at + key_length(&bytes[key_at..])?;
            let after = bytes[key_end..].starts_with(b"::").then(|| key_end + 2)?;
            let raw = line.get(after..close)?;
            let value = raw.trim();
            (!value.is_empty()).then(|| Found {
                start: at,
                end: close + 1,
                key: &line[key_at..key_end],
                value,
                value_at: after + raw.len() - raw.trim_start().len(),
            })
        });
        match accepted {
            Some(field) => {
                at = field.end;
                found.push(field);
            }
            None => at += 1,
        }
    }
    found
}

/// For each `[` or `(` of the line, the offset of the closer that balances it on the
/// same line. Brackets of the other kind are ordinary text, and so is one after a
/// backslash or inside code.
fn closers(line: &[u8], start: usize, context: &Context<'_>) -> Vec<Option<usize>> {
    let mut closers = vec![None; line.len()];
    let (mut square, mut round) = (Vec::new(), Vec::new());
    for (at, &byte) in line.iter().enumerate() {
        let (stack, opens) = match byte {
            b'[' => (&mut square, true),
            b']' => (&mut square, false),
            b'(' => (&mut round, true),
            b')' => (&mut round, false),
            _ => continue,
        };
        if escaped(line, at) || context.code.contains(start + at) {
            continue;
        }
        if opens {
            stack.push(at);
        } else if let Some(open) = stack.pop() {
            closers[open] = Some(at);
        }
    }
    closers
}

/// Where the key of a line-form field would start: after indentation and at most one
/// list marker with its checkbox.
fn after_marker(line: &str) -> usize {
    let blank = |c: char| c == ' ' || c == '\t';
    // A byte-order mark is not indentation, but it is not part of a key either.
    let rest = line
        .trim_start_matches('\u{feff}')
        .trim_start_matches(blank);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let marker = if rest.starts_with(['-', '*', '+']) {
        Some(1)
    } else if digits > 0 && rest[digits..].starts_with(['.', ')']) {
        Some(digits + 1)
    } else {
        None
    };
    let body = match marker {
        Some(length) if rest[length..].starts_with(blank) => {
            let body = rest[length..].trim_start_matches(blank);
            let mut chars = body.chars();
            match (chars.next(), chars.next(), chars.next()) {
                (Some('['), Some(_), Some(']')) if chars.as_str().starts_with(blank) => {
                    chars.as_str().trim_start_matches(blank)
                }
                _ => body,
            }
        }
        _ => rest,
    };
    line.len() - body.len()
}

/// `line` without a trailing block reference (` ^id`).
fn without_block_ref(line: &str) -> &str {
    let line = line.trim_end();
    match line.rsplit_once([' ', '\t']) {
        Some((before, last))
            if last.strip_prefix('^').is_some_and(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            }) =>
        {
            before
        }
        _ => line,
    }
}

/// The line-form field of one line. Its value runs to the end of the line, or to the
/// first bracketed field on it, so the two have separate byte ranges (C-04).
fn line_field<'l>(
    line: &'l str,
    start: usize,
    bracketed: &[Found<'l>],
    context: &Context<'_>,
) -> Option<Found<'l>> {
    let bytes = line.as_bytes();
    let key_at = after_marker(line);
    let key_end = key_at + key_length(&bytes[key_at..])?;
    let after = bytes[key_end..].starts_with(b"::").then(|| key_end + 2)?;
    if context.blocked(start + key_at) {
        return None;
    }
    // The block reference is cut from the whole line, before `after` slices it, so
    // that `key:: ^id` is a field with no value.
    let limit = bracketed
        .iter()
        .find(|field| field.start >= after)
        .map_or_else(|| without_block_ref(line).len(), |field| field.start);
    let raw = line.get(after..limit)?;
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let value_at = after + raw.len() - raw.trim_start().len();
    Some(Found {
        start: key_at,
        end: value_at + value.len(),
        key: &line[key_at..key_end],
        value,
        value_at,
    })
}

/// The innermost of a set of properly nested ranges, sorted by start, that contains a
/// range, for queries whose starts never decrease: the open ones are a stack, so the
/// many closed siblings before a parent's own lines are not walked again.
pub(crate) struct Enclosing<'a, T> {
    rest: &'a [T],
    open: Vec<&'a T>,
    range: fn(&T) -> ByteRange,
}

impl<'a, T> Enclosing<'a, T> {
    pub(crate) fn new(all: &'a [T], range: fn(&T) -> ByteRange) -> Self {
        Self {
            rest: all,
            open: Vec::new(),
            range,
        }
    }

    fn close_before(&mut self, at: usize) {
        while self.open.last().is_some_and(|&t| (self.range)(t).end <= at) {
            self.open.pop();
        }
    }

    /// Bring the stack to the ranges still open at `start`.
    fn advance(&mut self, start: usize) {
        while let Some((next, rest)) = self.rest.split_first()
            && (self.range)(next).start <= start
        {
            self.close_before((self.range)(next).start);
            self.open.push(next);
            self.rest = rest;
        }
        self.close_before(start);
    }

    fn innermost(&mut self, range: ByteRange) -> Option<&'a T> {
        self.advance(range.start);
        self.open
            .iter()
            .rev()
            .find(|&&t| (self.range)(t).contains(range))
            .copied()
    }

    /// As [`Self::innermost`], but of several with that same range the first.
    pub(crate) fn outermost_of_smallest(&mut self, range: ByteRange) -> Option<&'a T> {
        self.advance(range.start);
        let of = self.range;
        let mut inward = self
            .open
            .iter()
            .rev()
            .skip_while(|&&t| !of(t).contains(range));
        let smallest = *inward.next()?;
        Some(
            inward
                .take_while(|&&t| of(t) == of(smallest))
                .last()
                .map_or(smallest, |&t| t),
        )
    }
}

/// Attach an occurrence to its innermost block and decide whose it is. `None` when
/// that block gets no row in the index, or there is no block at all (a dropped
/// construct such as a footnote definition).
fn to_field(
    found: &Found<'_>,
    line_start: usize,
    blocks: &mut Enclosing<'_, Block>,
    items: &mut Enclosing<'_, Item>,
) -> Option<Field> {
    let range = ByteRange::new(line_start + found.start, line_start + found.end);
    let block = blocks.innermost(range)?;
    if matches!(
        block.kind,
        BlockKind::Html | BlockKind::Rule | BlockKind::Frontmatter
    ) {
        return None;
    }
    let item = items.innermost(range);
    let owner = match item {
        Some(item) if item.task => {
            if matches!(block.kind, BlockKind::Task { .. }) && block.range == item.range {
                FieldOwner::Task
            } else {
                FieldOwner::UnlistedTask
            }
        }
        _ => FieldOwner::Note,
    };

    let (value, literals) = inline_value(found.value);
    let value_at = line_start + found.value_at;
    Some(Field {
        key: found.key.to_owned(),
        value,
        literals,
        source: FieldSource::Inline,
        range,
        value_range: ByteRange::new(value_at, value_at + found.value.len()),
        block_ord: Some(block.ord),
        owner,
    })
}

/// An inline value: one wholly inside a pair of matching quotes, with no such quote
/// within, loses them and is text. Anything else is read like a frontmatter value.
fn inline_value(raw: &str) -> (FieldValue, Vec<String>) {
    for quote in ['"', '\''] {
        if let Some(inner) = raw
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
            && !inner.contains(quote)
        {
            return (FieldValue::Text(inner.to_owned()), vec![inner.to_owned()]);
        }
    }
    infer_value(raw)
}

/// An unquoted value and its literals: a flow list, or one scalar.
///
/// A value that starts with `[[` is a wikilink or several, and so text: read as a
/// flow list it would lose the link.
pub(crate) fn infer_value(raw: &str) -> (FieldValue, Vec<String>) {
    let raw = raw.trim();
    if !raw.starts_with("[[")
        && let Some(list) = raw
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
    {
        let (values, literals) = split_flow(list)
            .into_iter()
            .map(|item| match crate::frontmatter::item_scalar(item) {
                // Read exactly like a block-list item (quotes removed, quoted
                // means text), so the two YAML shapes give the same rows.
                Some(Some((value, literal, _))) => (value, literal.to_owned()),
                // Anything item_scalar refuses in a block list (`[`, `{`, ...)
                // keeps its literal text here: a flow list has no field to
                // refuse as a whole without losing its other items.
                _ => (serat_core::coerce::infer(item), item.to_owned()),
            })
            .unzip();
        return (FieldValue::List(values), literals);
    }
    (serat_core::coerce::infer(raw), vec![raw.to_owned()])
}

/// Split a flow list's inside on commas that are not within quotes, trimming items and
/// dropping empty ones. A quote only opens at the start of an item, as in YAML.
pub(crate) fn split_flow(list: &str) -> Vec<&str> {
    let bytes = list.as_bytes();
    let mut items = Vec::new();
    let (mut start, mut at) = (0, 0);
    let mut quote = 0u8;
    while at < bytes.len() {
        let b = bytes[at];
        if quote != 0 {
            if b == b'\\' && quote == b'"' {
                at += 1;
            } else if b == quote {
                if quote == b'\'' && bytes.get(at + 1) == Some(&b'\'') {
                    at += 1;
                } else {
                    quote = 0;
                }
            }
        } else if b == b',' {
            items.push(&list[start..at]);
            start = at + 1;
        } else if (b == b'"' || b == b'\'') && list[start..at].trim().is_empty() {
            quote = b;
        }
        at += 1;
    }
    items.push(&list[start..]);
    items
        .into_iter()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect()
}
