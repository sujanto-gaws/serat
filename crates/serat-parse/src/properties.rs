//! The words of a note's frontmatter, for full-text search (#380; FR-STR-01, US-09;
//! architecture §4.5): every value as written, in the order of the file, without keys
//! and comments. It takes what [`crate::frontmatter`] refuses or reads in part too.

use serat_core::ByteRange;

use crate::frontmatter::{body_lines, closing_quote, is_item_marker, split_key_value, value_end};
use crate::refusals::{is_block_header, is_indent_header};

/// The values in the frontmatter at `range`, one a line; `None` if there are none.
pub(crate) fn text(bytes: &[u8], range: ByteRange) -> Option<String> {
    let source = std::str::from_utf8(range.slice(bytes)?).ok()?;
    let lines: Vec<&str> = body_lines(source)
        .map(|(_, line)| line.trim_end_matches('\r'))
        .collect();
    // The indent of the keys: a line further in belongs to the value above it.
    let base = lines
        .iter()
        .find(|line| {
            let text = line.trim();
            !text.is_empty() && !text.starts_with('#')
        })
        .map_or(0, |line| indent_of(line));

    let mut out: Vec<String> = Vec::new();
    // A block text goes on while lines are indented more than this.
    let mut block: Option<usize> = None;
    // The quote of a quoted value that has not closed yet.
    let mut quote: Option<char> = None;
    // A flow list or map that has not closed yet.
    let mut flow: Option<Flow> = None;
    for (at, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let indent = indent_of(line);
        if let Some(outer) = block {
            if trimmed.is_empty() {
                continue;
            }
            if indent > outer {
                out.push(trimmed.to_owned());
                continue;
            }
            block = None;
        }
        if let Some(open) = flow.as_mut() {
            // A key at the indent of the keys ends a list nobody closed.
            let next_key =
                open.quote.is_none() && indent == base && split_key_value(line).is_some();
            if !next_key {
                push(&mut out, &trimmed[..open.read(trimmed)]);
                if open.depth == 0 {
                    flow = None;
                }
                continue;
            }
            flow = None;
        }
        if let Some(open) = quote {
            match closing_quote(&format!("{open}{trimmed}")) {
                // `close` counts the quote put in front.
                Some(close) => {
                    let (inside, after) = trimmed.split_at(close.min(trimmed.len()));
                    push(&mut out, &format!("{inside}{}", uncommented(after)));
                    quote = None;
                }
                None => push(&mut out, trimmed),
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let mut body = trimmed;
        while is_item_marker(body) {
            body = body[1..].trim_start();
        }
        let item = body.len() != trimmed.len();
        // A key Serat does not accept leaves the line whole.
        let (key, value) = match split_key_value(body) {
            Some((_, value, at)) => (&body[..at.min(body.len())], value),
            None => ("", body),
        };
        // Below a key, or in a list, the key is part of what the value holds.
        let key = if indent > base || item { key } else { "" };
        if value.starts_with(['|', '>']) {
            let header = value[..value_end(value)].trim_end();
            // The column of the key; of the last `-` in an item without one; or one
            // left of a header alone on its line: its text need not be indented
            // further than that.
            let column = indent + (trimmed.len() - body.len());
            let outer = match trimmed[..trimmed.len() - body.len()].rfind('-') {
                Some(dash) if key.is_empty() => indent + dash,
                None if key.is_empty() && indent > base => column.saturating_sub(1),
                _ => column,
            };
            // With an indent digit, `>5` is a header only if its text is there.
            if is_block_header(header)
                || (is_indent_header(header) && goes_deeper(&lines[at + 1..], outer))
            {
                block = Some(outer);
                push(&mut out, key);
                continue;
            }
        }
        let value = if value.starts_with(['[', '{']) {
            let mut open = Flow::default();
            let end = open.read(value);
            if open.depth > 0 {
                flow = Some(open);
            }
            value[..end].to_owned()
        } else if value.starts_with(['"', '\'']) {
            match closing_quote(value) {
                Some(close) => {
                    let (quoted, after) = value.split_at(close + 1);
                    format!("{quoted}{}", uncommented(after))
                }
                None => {
                    quote = value.chars().next();
                    value.to_owned()
                }
            }
        } else if value.starts_with('#') {
            String::new()
        } else {
            value[..value_end(value)].to_owned()
        };
        push(&mut out, &format!("{key}{value}"));
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// Where a flow list or map stands at the end of a line.
#[derive(Default)]
struct Flow {
    /// How many brackets are open.
    depth: u32,
    /// The quote that is open.
    quote: Option<u8>,
    /// Whether an item has begun: a quote after that is part of its text.
    in_item: bool,
}

impl Flow {
    /// Read one line of it. Returns where its comment starts: at a `#` that follows a
    /// space or tab, or opens the line, and is in no quoted item.
    fn read(&mut self, line: &str) -> usize {
        let bytes = line.as_bytes();
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            if let Some(quote) = self.quote {
                if quote == b'"' && byte == b'\\' {
                    at += 1;
                } else if byte == quote {
                    // `''` is one quote inside a single-quoted item.
                    if quote == b'\'' && bytes.get(at + 1) == Some(&b'\'') {
                        at += 1;
                    } else {
                        self.quote = None;
                    }
                }
                at += 1;
                continue;
            }
            match byte {
                b'"' | b'\'' if !self.in_item => {
                    self.quote = Some(byte);
                    self.in_item = true;
                }
                b'#' if at == 0 || matches!(bytes[at - 1], b' ' | b'\t') => return at,
                b'[' | b'{' => {
                    self.depth += 1;
                    self.in_item = false;
                }
                b']' | b'}' => {
                    self.depth = self.depth.saturating_sub(1);
                    self.in_item = true;
                }
                b',' => self.in_item = false,
                b':' if matches!(bytes.get(at + 1), Some(b' ' | b'\t')) => self.in_item = false,
                b' ' | b'\t' => {}
                _ => self.in_item = true,
            }
            at += 1;
        }
        // A `\` at the end of a line can have stepped past it.
        bytes.len()
    }
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Whether the next line that is not blank is indented more than `indent`. A `#`
/// line counts: in a block text it is text.
fn goes_deeper(lines: &[&str], indent: usize) -> bool {
    lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| indent_of(line) > indent)
}

/// `text`, which follows a value's end, up to its comment.
fn uncommented(text: &str) -> &str {
    let at = text
        .match_indices('#')
        .find(|&(at, _)| text[..at].ends_with([' ', '\t']))
        .map_or(text.len(), |(at, _)| at);
    text[..at].trim_end()
}

fn push(out: &mut Vec<String>, text: &str) {
    let text = text.trim();
    if !text.is_empty() {
        out.push(text.to_owned());
    }
}
