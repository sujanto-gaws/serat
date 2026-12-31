//! Why a frontmatter value was refused, or read only in part (task #379; FR-STR-01,
//! FR-STR-03, US-09; architecture §4.5). A value that stands whole on its key's line is
//! read; it is refused only if a part of it is missing or would be cut wrongly. An
//! ordinary value costs a look at its first character and at the next line.

use serat_core::{RefusalReason, RefusedKey, RefusedValue};

use crate::frontmatter::{closing_quote, is_item_marker, item_scalar, value_end};
use crate::inline_fields::split_flow;

use RefusalReason::{BlockText, Continued, Nested, Quote, Syntax, UnquotedLink};

/// The line, trimmed, on which a `key:` value at `key_indent` goes on, if it does:
/// the next line that is not blank or a comment, when it is indented deeper, or is a
/// list item at the key's own indent.
pub(crate) fn continuation<'a>(lines: &[(usize, &'a str)], key_indent: usize) -> Option<&'a str> {
    let (indent, text) = lines.iter().find_map(|&(_, line)| content(line))?;
    (indent > key_indent || (indent == key_indent && is_item_marker(text))).then_some(text)
}

/// Whether `line`, which is no key, can have lines of its own below it.
pub(crate) fn holds_lines(line: &str) -> bool {
    content(line).is_some()
}

/// How the bracket a value opens with ends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bracket {
    Open,
    /// It closes at the value's end.
    Whole,
    /// Something follows the closing bracket, or it is a link: text.
    Text,
}

/// Where the bracket `text` starts with is closed. One inside a quoted item is not
/// counted; a quote opens only where an item or a map's value can start.
fn bracket_end(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let (open, close) = match bytes.first()? {
        b'[' => (b'[', b']'),
        _ => (b'{', b'}'),
    };
    let (mut depth, mut at, mut start) = (0usize, 0, true);
    while at < bytes.len() {
        match bytes[at] {
            b'"' | b'\'' if start => {
                if let Some(end) = closing_quote(&text[at..]) {
                    at += end;
                }
                start = false;
            }
            b if b == open => {
                depth += 1;
                start = true;
            }
            b if b == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
                start = false;
            }
            b'[' | b'{' | b',' => start = true,
            b' ' | b'\t' if at > 0 && bytes[at - 1] == b':' => start = true,
            b' ' | b'\t' => {}
            _ => start = false,
        }
        at += 1;
    }
    None
}

/// How the `[` or `{` that `value` starts with ends, its comment aside.
pub(crate) fn bracket(value: &str) -> Bracket {
    let value = value[..value_end(value)].trim_end();
    match bracket_end(value) {
        None => Bracket::Open,
        Some(end) if end + 1 < value.len() => Bracket::Text,
        Some(end) if value.starts_with("[[") && bracket_end(&value[1..]) == Some(end - 2) => {
            Bracket::Text
        }
        Some(_) => Bracket::Whole,
    }
}

/// Whether an unquoted value is read as a flow list.
pub(crate) fn is_list(raw: &str) -> bool {
    raw.starts_with('[')
        && raw.ends_with(']')
        && bracket(raw) == Bracket::Whole
        && (!raw.starts_with("[[")
            || split_flow(&raw[1..raw.len() - 1])
                .into_iter()
                .all(|body| flow_item(body).is_none()))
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

/// `|` or `>`, with `+` or `-` or nothing after it.
pub(crate) fn is_block_header(value: &str) -> bool {
    matches!(value.trim_end(), "|" | ">" | "|-" | "|+" | ">-" | ">+")
}

/// The same with an indent written, `>2`: a block text only if lines are below.
pub(crate) fn is_indent_header(value: &str) -> bool {
    let rest = value.trim_start_matches(['|', '>']);
    let digits = rest.chars().filter(|c| matches!(c, '1'..='9')).count();
    let chomps = rest.chars().filter(|c| matches!(c, '+' | '-')).count();
    value.len() == rest.len() + 1 && digits == 1 && digits + chomps == rest.len() && chomps <= 1
}

/// What is wrong with a value written on the `key:` line, comment already removed.
/// `next` is the line it continues on, `rest` the lines after the key's, at
/// `key_indent`. The field is read either way.
pub(crate) fn inline(
    key: &str,
    value: &str,
    next: Option<&str>,
    rest: &[(usize, &str)],
    key_indent: usize,
) -> Option<RefusedValue> {
    let whole = |reason| Some(RefusedValue::new(key, reason, true));
    let continued = || next.and_then(|_| whole(Continued));
    match value.as_bytes().first()? {
        b'"' | b'\'' => match quote_len(value) {
            Some(end) => continued().map(|mut found| {
                found.continued_quoted = u32::from(end == value.len());
                found
            }),
            None if closes_below(value, rest.iter().map(|&(_, line)| line), key_indent) => {
                whole(Continued).map(|mut found| {
                    found.continued_quoted = 1;
                    found
                })
            }
            None => whole(Quote),
        },
        b'|' | b'>' if is_block_header(value) => whole(BlockText),
        b'|' | b'>' if next.is_some() && is_indent_header(value) => whole(BlockText),
        b'[' | b'{' => match bracket(value) {
            Bracket::Open => whole(Continued),
            Bracket::Whole if value.starts_with('[') => {
                flow(key, &value[1..value.len() - 1]).or_else(continued)
            }
            _ => continued(),
        },
        // Whole on the key's line: the text written.
        _ => continued(),
    }
}

/// Whether `line` closes a quoted scalar opened by `quote` on an earlier line.
fn closes(line: &str, quote: char) -> bool {
    closing_quote(&format!("{quote}{line}")).is_some()
}

/// Whether the quote `opened` starts with is closed on one of the `lines` after it
/// that belong to it: those indented deeper than `indent`, and blank ones.
fn closes_below<'a>(opened: &str, lines: impl Iterator<Item = &'a str>, indent: usize) -> bool {
    let Some(quote) = opened.chars().next() else {
        return false;
    };
    lines
        .take_while(|line| {
            let text = line.trim_start();
            text.trim_end().is_empty() || line.len() - text.len() > indent
        })
        .any(|line| closes(line, quote))
}

/// The length of the quoted scalar `text` starts with; `None` if it does not close.
fn quote_len(text: &str) -> Option<usize> {
    closing_quote(text).map(|close| close + 1)
}

/// The report of a line with no colon that ends a key, when what stands before its
/// first colon could be one: `due:2026-01-01`.
fn no_space(text: &str) -> Option<RefusedValue> {
    let name = text.split_once(':')?.0.trim_end();
    if !serat_core::is_key(name) {
        return None;
    }
    let mut found = RefusedValue::new(name, Syntax, false);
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
        let after = text[end..].trim_start();
        if !separates(after) {
            // `"due":2026-01-01`
            let name = &text[1..end - 1];
            return (after.starts_with(':') && serat_core::is_key(name)).then(|| {
                let mut found = RefusedValue::new(name, Syntax, false);
                found.bad_key = Some(RefusedKey::NoSpace);
                found
            });
        }
        (&text[1..end - 1], RefusedKey::Quoted)
    } else {
        let Some((colon, _)) = text
            .match_indices(':')
            .find(|&(at, _)| separates(&text[at..]))
        else {
            return no_space(text);
        };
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
        b'|' | b'>' if is_block_header(&body[..value_end(body)]) => BlockText,
        _ => Nested,
    })
}

/// The same for an item of a flow list: one with a colon or a `-` is text there.
fn flow_item(body: &str) -> Option<RefusalReason> {
    let reason = item(body)?;
    let text = matches!(body.as_bytes()[0], b'[' | b'{') || matches!(reason, Quote);
    text.then_some(reason)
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
    // Only a bracket or a quote can be refused: `a, b, 2026-01-09` is not split again.
    if !inside.bytes().any(|b| b"[{\"'".contains(&b)) {
        return None;
    }
    let mut items = Vec::new();
    for body in split_flow(inside) {
        if let Some(reason) = flow_item(body) {
            count(&mut items, reason);
        }
    }
    list(key, items, true)
}

/// Why a value that starts on the line `text`, below its key, is not read, and whether
/// it is a quoted value counted as continued. `closed_below`: a quote that `text`
/// opens is closed further down.
fn below(text: &str, closed_below: impl FnOnce() -> bool) -> (RefusalReason, bool) {
    let reason = match text.as_bytes().first() {
        Some(b'"' | b'\'') => match quote_len(text) {
            Some(end) if text[end..].trim_start().starts_with(':') => Nested,
            Some(end) if !text[end..value_end(text).max(end)].trim().is_empty() => Continued,
            None if !closed_below() => Quote,
            _ => return (Continued, true),
        },
        // A flow list, or a link.
        Some(b'[') => Continued,
        Some(b'{') => Nested,
        Some(b'|' | b'>') if is_block_header(&text[..value_end(text)]) => BlockText,
        Some(b'&' | b'*' | b'!') => Syntax,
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
    /// A quote, this character, not closed yet.
    Open(char),
    /// Already counted.
    Refused,
}

/// Why the lines under `key:`, at `key_indent`, which [`crate::frontmatter`] could not
/// read as a list of scalars, give no field. `None` if they hold no value at all.
pub(crate) fn block(key: &str, lines: &[(usize, &str)], key_indent: usize) -> Option<RefusedValue> {
    let mut rest = lines
        .iter()
        .map(|&(_, line)| line)
        .skip_while(|line| content(line).is_none());
    let opening = rest.next()?;
    let (marker, first) = content(opening)?;
    if !is_item_marker(first) {
        let (reason, quoted) = below(first, || closes_below(first, rest, key_indent));
        let mut found = RefusedValue::new(key, reason, false);
        found.continued_quoted = u32::from(quoted);
        return Some(found);
    }

    let mut items = Vec::new();
    let mut quoted = 0u32;
    let mut before = Item::Empty;
    for line in std::iter::once(opening).chain(rest) {
        let Some((indent, text)) = content(line) else {
            // A comment, unless a quote is open: then it is its text.
            if let Item::Open(quote) = before
                && closes(line, quote)
            {
                count(&mut items, Continued);
                quoted += 1;
                before = Item::Refused;
            }
            continue;
        };
        if indent > marker {
            // The line belongs to the item before it.
            let (reason, is_quoted) = match before {
                Item::Refused => continue,
                Item::Open(quote) if closes(text, quote) => (Continued, true),
                Item::Open(_) => continue,
                Item::Quoted => (Continued, true),
                Item::Empty if is_item_marker(text) => (Nested, false),
                Item::Empty if text.starts_with(['"', '\'']) && quote_len(text).is_none() => {
                    before = open(text);
                    continue;
                }
                Item::Empty => below(text, || false),
                // An item marker further in is uneven indentation.
                Item::Plain if is_item_marker(text) || is_pair(text) => (Nested, false),
                Item::Plain => (Continued, false),
            };
            count(&mut items, reason);
            quoted += u32::from(is_quoted);
            before = Item::Refused;
            continue;
        }

        // A quote that is still open here never closes.
        if matches!(before, Item::Open(_)) {
            count(&mut items, Quote);
        }
        if indent == marker && is_item_marker(text) {
            let body = text[1..].trim_start();
            before = if body.is_empty() || body.starts_with('#') {
                Item::Empty
            } else if let Some(reason) = item(body) {
                if reason == Quote && quote_len(body).is_none() {
                    open(body)
                } else {
                    count(&mut items, reason);
                    Item::Refused
                }
            } else if body.starts_with(['"', '\'']) {
                Item::Quoted
            } else {
                Item::Plain
            };
        } else {
            // Indented less than the items, or a key among them.
            count(&mut items, Nested);
            before = Item::Refused;
        }
    }
    if matches!(before, Item::Open(_)) {
        count(&mut items, Quote);
    }
    let mut found = list(key, items, false)?;
    found.continued_quoted = quoted;
    Some(found)
}

/// The open quote `text` starts with.
fn open(text: &str) -> Item {
    text.chars().next().map_or(Item::Refused, Item::Open)
}
