//! Parsing with inline positions that are right after a link reference definition.
//!
//! comrak 0.54 strips the definitions at the top of a paragraph from its content but
//! keeps the paragraph's start line, so every inline node of what is left is reported
//! that many lines early, at the columns of the wrong lines. The stripped lines are
//! filled with `x`, byte for byte, and the document is parsed again: nothing is
//! stripped, every offset is the file's own, and the filler's nodes are removed.

use std::collections::HashMap;
use std::sync::Arc;

use comrak::nodes::{Node, NodeValue, Sourcepos};
use comrak::options::{BrokenLinkCallback, BrokenLinkReference};
use comrak::{Arena, Options, ResolvedReference, parse_document};
use serat_core::fold_case;

use crate::options;

/// Parse `text`.
pub(crate) fn parse<'a>(arena: &'a Arena<'a>, text: &str) -> Node<'a> {
    let root = parse_document(arena, text, &options());
    // Only a paragraph that opens with `[` can have had anything stripped.
    if !text.contains("]:") {
        return root;
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut filled: Vec<String> = Vec::new();
    // The first line of each affected block, with how many lines were filled.
    let mut affected: Vec<(usize, usize)> = Vec::new();
    let mut definitions = Vec::new();
    for node in root.descendants() {
        let data = node.data();
        let setext = match data.value {
            NodeValue::Paragraph => false,
            NodeValue::Heading(heading) if heading.setext => true,
            _ => continue,
        };
        let Sourcepos { start, end } = data.sourcepos;
        let last = end.line - usize::from(setext);
        let Some(own) = lines.get(start.line - 1..last) else {
            continue;
        };
        let body: Vec<&str> = own
            .iter()
            .enumerate()
            .map(|(at, line)| match at {
                0 => line.get(start.column - 1..).unwrap_or(""),
                _ => line.trim_start_matches([' ', '\t', '>']),
            })
            .collect();
        let lengths = definitions_at_top(&body);
        let stripped: usize = lengths.iter().sum();
        if stripped == 0 {
            continue;
        }
        if filled.is_empty() {
            filled = lines.iter().map(|&line| line.to_owned()).collect();
        }
        for (at, content) in body[..stripped].iter().enumerate() {
            let line = lines[start.line - 1 + at];
            let prefix = line.len() - content.len();
            let filler: String = content
                .bytes()
                .map(|b| match b {
                    b'\r' | b'\n' => char::from(b),
                    _ => 'x',
                })
                .collect();
            filled[start.line - 1 + at] = format!("{}{filler}", &line[..prefix]);
        }
        let mut at = 0;
        for length in lengths {
            definitions.push(body[at..at + length].concat());
            at += length;
        }
        affected.push((start.line, stripped));
    }
    if affected.is_empty() {
        return root;
    }

    let mut with_references = options();
    with_references.parse.broken_link_callback =
        Some(references(definitions.iter().map(String::as_str)));
    let root = parse_document(arena, &filled.concat(), &with_references);
    let mut remove = Vec::new();
    for node in root.descendants() {
        let data = node.data();
        if !matches!(data.value, NodeValue::Paragraph | NodeValue::Heading(_)) {
            continue;
        }
        let first = data.sourcepos.start.line;
        if let Some(&(_, stripped)) = affected.iter().find(|&&(line, _)| line == first) {
            remove.extend(
                node.children()
                    .take_while(|child| child.data().sourcepos.start.line < first + stripped),
            );
        }
    }
    for node in remove {
        node.detach();
    }
    root
}

/// How many lines each definition comrak stripped from the top of a paragraph takes.
/// Definitions are independent and contiguous, so this goes from one to the next and
/// stops at the first line that does not start one: the cost is the definitions'.
fn definitions_at_top(body: &[&str]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut done = 0;
    while let Some(lines) = definition_lines(&body[done..]) {
        found.push(lines);
        done += lines;
    }
    found
}

/// The lines of the definition `rest` starts with, or `None`. comrak says whether a
/// chunk is one: it parses to nothing. The candidates are the line that closes a title,
/// however long, and then the shortest of one to three lines, for a definition without
/// a title, so that a chunk holds one definition.
/// The last line is never stripped from a block that survived.
fn definition_lines(rest: &[&str]) -> Option<usize> {
    if !rest.first().is_some_and(|line| line.starts_with('[')) {
        return None;
    }
    let empty = |lines: usize| {
        let arena = Arena::new();
        parse_document(&arena, &rest[..lines].concat(), &Options::default())
            .first_child()
            .is_none()
    };
    title_end(rest)
        .into_iter()
        .chain([1, 2, 3])
        .find(|&lines| lines < rest.len() && empty(lines))
}

/// The number of lines through the delimiter that closes the title of the definition
/// `rest` starts with, if it has the shape of one with a title.
fn title_end(rest: &[&str]) -> Option<usize> {
    let mut chars = rest
        .iter()
        .enumerate()
        .flat_map(|(line, text)| text.chars().map(move |c| (line, c)))
        .peekable();
    let mut previous = ' ';
    // The label.
    loop {
        let (_, c) = chars.next()?;
        if c == ']' && previous != '\\' {
            break;
        }
        previous = c;
    }
    chars.next_if(|&(_, c)| c == ':')?;
    while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
    // The destination.
    if chars.next_if(|&(_, c)| c == '<').is_some() {
        chars.find(|&(_, c)| c == '>')?;
    } else {
        while chars.next_if(|(_, c)| !c.is_whitespace()).is_some() {}
    }
    while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
    let close = match chars.next()?.1 {
        '"' => '"',
        '\'' => '\'',
        '(' => ')',
        _ => return None,
    };
    let mut escaped = false;
    for (line, c) in chars {
        if c == close && !escaped {
            return Some(line + 1);
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

/// The reference definitions among `candidates`, as a callback that resolves them in a
/// parse that does not have them. comrak reads each one, so a candidate that is not a
/// definition defines nothing.
pub(crate) fn references<'c>(
    candidates: impl Iterator<Item = &'c str>,
) -> Arc<dyn BrokenLinkCallback> {
    let mut found = HashMap::new();
    // Each candidate holds at most one definition.
    for chunk in candidates {
        let Some((label, _)) = chunk.strip_prefix('[').and_then(|c| c.split_once("]:")) else {
            continue;
        };
        let arena = Arena::new();
        let probe = format!("{chunk}\n\n[{label}]\n");
        let root = parse_document(&arena, &probe, &Options::default());
        for node in root.descendants() {
            if let NodeValue::Link(ref link) = node.data().value {
                found
                    .entry(normalise(label))
                    .or_insert_with(|| ResolvedReference {
                        url: link.url.clone(),
                        title: link.title.clone(),
                    });
            }
        }
    }
    Arc::new(References(found))
}

fn normalise(label: &str) -> String {
    fold_case(&label.split_whitespace().collect::<Vec<_>>().join(" "))
}

struct References(HashMap<String, ResolvedReference>);

impl BrokenLinkCallback for References {
    fn resolve(&self, reference: BrokenLinkReference<'_>) -> Option<ResolvedReference> {
        self.0.get(&normalise(reference.original)).cloned()
    }
}
