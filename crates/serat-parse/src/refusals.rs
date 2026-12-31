//! Why a frontmatter value was refused, or read only in part (task #379; FR-STR-01,
//! FR-STR-03, US-09). [`crate::frontmatter`] decides what is read; nothing here changes
//! it. An ordinary value costs a look at its first character and at the next line.

use serat_core::{RefusalReason, RefusedKey, RefusedValue};

use crate::frontmatter::{closing_quote, is_item_marker, item_scalar, value_end};
use crate::inline_fields::split_flow;

use RefusalReason::{BlockText, Continued, Nested, Quote, Syntax, UnquotedLink};

/// The line, trimmed, on which a `key:` value at `key_indent` goes on, if it does:
/// the next line that is not blank or a comment, when it is indented deeper.
pub(crate) fn continuation<'a>(lines: &[(usize, &'a str)], key_indent: usize) -> Option<&'a str> {
    let (indent, text) = lines.iter().find_map(|&(_, line)| content(line))?;
    (indent > key_indent).then_some(text)
}

/// The indent and text of a line that is not blank or a comment.
fn content(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_end_matches('\r');
    let text = line.trim_start();
    (!text.is_empty() && !text.starts_with('#')).then(|| (line.len() - text.len(), text.trim_end()))
}

/// Whether `text`, as a plain scalar, is a `key: value` pair.
fn is_pair(text: &str) -> bool {
    let text = text[..value_end(text)].trim_end();
    text.ends_with(':') || text.contains(": ") || text.contains(":\t")
}

fn is_block_header(value: &str) -> bool {
    value.starts_with(['|', '>'])
        && value[1..]
            .chars()
            .all(|c| matches!(c, '+' | '-' | '0'..='9'))
}

/// What is wrong with a value written on the `key:` line, comment already removed.
/// `next` is the line it continues on. The field is read either way.
pub(crate) fn inline(key: &str, value: &str, next: Option<&str>) -> Option<RefusedValue> {
    let whole = |reason| Some(RefusedValue::new(key, reason, true));
    let continued = || next.and_then(|_| whole(Continued));
    let second = value.as_bytes().get(1).copied();
    match value.as_bytes().first()? {
        b'"' | b'\'' => match quote_len(value) {
            // Read whole, as `quoted_scalar` reads it.
            Some(end) if end == value.len() => next.and_then(|_| whole(Quote)),
            // `"a" b`, or `"a" and "b"`.
            Some(_) => whole(Quote),
            None if next.is_some() => whole(Continued).map(|mut found| {
                found.continued_quoted = 1;
                found
            }),
            None => whole(Quote),
        },
        b'|' | b'>' if is_block_header(value) => whole(BlockText),
        b'{' => whole(Nested),
        b'[' if value.starts_with("[[") => {
            // One link, or text with links in it, is read whole.
            if value.starts_with("[[[") {
                whole(UnquotedLink)
            } else if value.ends_with(']') && !value.ends_with("]]") {
                whole(Nested)
            } else {
                continued()
            }
        }
        b'[' if value.ends_with(']') => flow(key, &value[1..value.len() - 1]).or_else(continued),
        // A flow list left open.
        b'[' => whole(Continued),
        b'|' | b'>' | b'&' | b'*' | b'!' | b'%' | b'@' | b'`' => whole(Syntax),
        b'-' | b'?' if matches!(second, None | Some(b' ' | b'\t')) => whole(Syntax),
        _ => continued(),
    }
}

/// The length of the quoted scalar `text` starts with; `None` if it does not close.
fn quote_len(text: &str) -> Option<usize> {
    closing_quote(text).map(|close| close + 1)
}

/// The report of a line read as the field `key` whose first colon YAML would not take
/// as the end of a key: no space, tab or line end follows it.
pub(crate) fn no_space(key: &str, line: &str) -> Option<RefusedValue> {
    let (_, rest) = line.split_once(':')?;
    if rest.is_empty() || rest.starts_with([' ', '\t', '\r']) {
        return None;
    }
    let mut found = RefusedValue::new(key, Syntax, true);
    found.bad_key = Some(RefusedKey::NoSpace);
    Some(found)
}

/// The report of a line that [`split_key_value`](crate::frontmatter::split_key_value)
/// refused because of its key: `due date: x`, `a.b: x`, `a/b: x` or `"due": x`. A key
/// is what a `:` followed by a space, or ending the line, comes after.
pub(crate) fn key(line: &str) -> Option<RefusedValue> {
    let (_, text) = content(line)?;
    // `{`, `[`, `}` and `]` open or close a flow collection, not a key.
    if is_item_marker(text) || text.starts_with(['{', '[', '}', ']']) {
        return None;
    }
    // A mapping's colon is followed by a space, or ends the line.
    let separates = |rest: &str| {
        rest.strip_prefix(':')
            .is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
    };
    let (name, form) = if text.starts_with(['"', '\'']) {
        let end = quote_len(text)?;
        separates(text[end..].trim_start()).then_some(())?;
        (&text[1..end - 1], RefusedKey::Quoted)
    } else {
        let (colon, _) = text
            .match_indices(':')
            .find(|&(at, _)| separates(&text[at..]))?;
        let name = text[..colon].trim_end();
        let form = if name.contains([' ', '\t']) {
            RefusedKey::Space
        } else if name.contains('.') {
            RefusedKey::Dot
        } else if !name.is_empty() {
            RefusedKey::Other
        } else {
            return None;
        };
        (name, form)
    };
    let mut found = RefusedValue::new(name, Syntax, false);
    found.bad_key = Some(form);
    Some(found)
}

/// Why `item_scalar` refuses the list item `body`, or `None` if it does not.
fn item(body: &str) -> Option<RefusalReason> {
    if item_scalar(body).is_some() {
        return None;
    }
    Some(match body.as_bytes().first()? {
        b'[' if body.starts_with("[[") => UnquotedLink,
        b'[' | b'{' => Nested,
        b'-' if is_item_marker(body) => Nested,
        // `"a": b` is a map whose key is quoted.
        b'"' | b'\'' => match quote_len(body) {
            Some(end) if body[end..].trim_start().starts_with(':') => Nested,
            _ => Quote,
        },
        b'|' | b'>' => BlockText,
        b'&' | b'*' | b'!' | b'%' | b'@' | b'`' | b'?' => Syntax,
        _ => Nested,
    })
}

fn count(items: &mut Vec<(RefusalReason, u32)>, reason: RefusalReason) {
    match items.iter_mut().find(|(seen, _)| *seen == reason) {
        Some((_, n)) => *n = n.saturating_add(1),
        None => items.push((reason, 1)),
    }
}

fn list(key: &str, items: Vec<(RefusalReason, u32)>, stored: bool) -> Option<RefusedValue> {
    let &(reason, _) = items.first()?;
    let mut found = RefusedValue::new(key, reason, stored);
    found.items = items;
    Some(found)
}

/// The refused items of a flow list's inside. The list is read all the same, each
/// refused item as the text written.
fn flow(key: &str, inside: &str) -> Option<RefusedValue> {
    // Nothing to refuse in `a, b, 2026-01-09`: not split a second time.
    let suspect = inside.bytes().any(|b| b"[{\"'&*!|>%@`?:".contains(&b))
        || inside.contains("- ")
        || inside.split(',').any(|item| item.trim() == "-");
    if !suspect {
        return None;
    }
    let mut items = Vec::new();
    for body in split_flow(inside) {
        if let Some(reason) = item(body) {
            count(&mut items, reason);
        }
    }
    list(key, items, true)
}

/// Why a value that starts on the line `text`, below its key, is not read, and whether
/// it is a quoted value counted as continued.
fn below(text: &str) -> (RefusalReason, bool) {
    let reason = match text.as_bytes().first() {
        Some(b'"' | b'\'') => match quote_len(text) {
            Some(end) if text[end..].trim_start().starts_with(':') => Nested,
            Some(end) if !text[end..value_end(text).max(end)].trim().is_empty() => Quote,
            _ => return (Continued, true),
        },
        Some(b'[') if text.starts_with("[[") => UnquotedLink,
        Some(b'{') => Nested,
        Some(b'|' | b'>') => BlockText,
        Some(b'&' | b'*' | b'!' | b'%' | b'@' | b'`') => Syntax,
        _ if is_pair(text) => Nested,
        _ => Continued,
    };
    (reason, false)
}

/// The list item before the line in hand.
#[derive(Clone, Copy)]
enum Item {
    /// `-` with nothing on its line.
    Empty,
    Plain,
    Quoted,
    /// A quote not closed on its line.
    Open,
    /// Already counted.
    Refused,
}

/// Why the lines under `key:`, which [`crate::frontmatter`] could not read as a list
/// of scalars, give no field. `None` if they hold no value at all.
pub(crate) fn block(key: &str, lines: &[(usize, &str)]) -> Option<RefusedValue> {
    let mut rest = lines
        .iter()
        .filter_map(|&(_, line)| content(line))
        .peekable();
    let &(marker, first) = rest.peek()?;
    if !is_item_marker(first) {
        let (reason, quoted) = below(first);
        let mut found = RefusedValue::new(key, reason, false);
        found.continued_quoted = u32::from(quoted);
        return Some(found);
    }

    let mut items = Vec::new();
    let mut quoted = 0u32;
    let mut before = Item::Empty;
    for (indent, text) in rest {
        if indent == marker && is_item_marker(text) {
            if matches!(before, Item::Open) {
                count(&mut items, Quote);
            }
            let body = text[1..].trim_start();
            before = if body.is_empty() || body.starts_with('#') {
                Item::Empty
            } else if let Some(reason) = item(body) {
                if reason == Quote && quote_len(body).is_none() {
                    Item::Open
                } else {
                    count(&mut items, reason);
                    Item::Refused
                }
            } else if body.starts_with(['"', '\'']) {
                Item::Quoted
            } else {
                Item::Plain
            };
        } else if indent > marker {
            // The line belongs to the item before it.
            let (reason, is_quoted) = match before {
                Item::Refused => continue,
                Item::Open => (Continued, true),
                Item::Quoted => (Quote, false),
                Item::Empty if is_item_marker(text) => (Nested, false),
                Item::Empty => below(text),
                // An item marker further in is uneven indentation.
                Item::Plain if is_item_marker(text) || is_pair(text) => (Nested, false),
                Item::Plain => (Continued, false),
            };
            count(&mut items, reason);
            quoted += u32::from(is_quoted);
            before = Item::Refused;
        } else {
            // Indented less than the items, or a key among them.
            if matches!(before, Item::Open) {
                count(&mut items, Quote);
            }
            count(&mut items, Nested);
            before = Item::Refused;
        }
    }
    if matches!(before, Item::Open) {
        count(&mut items, Quote);
    }
    let mut found = list(key, items, false)?;
    found.continued_quoted = quoted;
    Some(found)
}
