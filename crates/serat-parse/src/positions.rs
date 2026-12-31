//! Parsing with inline positions that are right after a link reference definition.
//!
//! comrak 0.54 strips the definitions at the top of a paragraph from its content but
//! keeps the paragraph's start line, so every inline node of what is left is reported
//! that many lines early, at the columns of the wrong lines. The stripped lines are
//! filled with `x`, byte for byte, and the document is parsed again: nothing is
//! stripped, every offset is the file's own, and the filler's nodes are removed.
//!
//! comrak also misplaces a table's rows; [`place_tables`] puts them back.

use std::collections::HashMap;
use std::sync::Arc;

use comrak::nodes::{Node, NodeValue, Sourcepos};
use comrak::options::{BrokenLinkCallback, BrokenLinkReference};
use comrak::{Arena, Options, ResolvedReference, parse_document};
use serat_core::fold_case;

use crate::line_index::lines;
use crate::options;

/// Parse `text`.
pub(crate) fn parse<'a>(arena: &'a Arena<'a>, text: &str) -> Node<'a> {
    placed(arena, text, options())
}

/// Parse `text` with every footnote definition left where it is written, the
/// unreferenced ones too, which [`parse`]'s tree does not hold (#409).
pub(crate) fn parse_keeping_footnotes<'a>(arena: &'a Arena<'a>, text: &str) -> Node<'a> {
    let mut keeping = options();
    keeping.parse.leave_footnote_definitions = true;
    placed(arena, text, keeping)
}

fn placed<'a>(arena: &'a Arena<'a>, text: &str, options: Options<'static>) -> Node<'a> {
    // Properties that comrak would close too late are given to it as empty lines, so
    // every line of the body keeps its number. The caller reads them itself.
    let blanked;
    let text = match early_close(text) {
        Some(close) => {
            blanked = "\n".repeat(close.line) + &text[close.body..];
            blanked.as_str()
        }
        None => text,
    };
    let root = parse_definitions(arena, text, options);
    // Before the tables, whose own nodes are not in a paragraph.
    // No table without a delimiter row, and no delimiter row without a `-`.
    if text.contains('|') || text.contains('-') {
        place_tables(root, text);
    }
    root
}

/// The closing line of a note's properties, where it is not the one comrak takes.
pub(crate) struct EarlyClose {
    /// Its line number, as [`lines`] counts.
    pub(crate) line: usize,
    /// The byte the body starts at.
    body: usize,
}

/// The first line that is exactly `---` closes the properties, whatever its line end,
/// as the front end reads them (`frontmatterSpan`, #424). comrak 0.54 looks for one
/// that ends in CRLF first, over the whole note, and only then for one that ends in LF:
/// with an LF line closing them and a CRLF `---` further down, all that is between was
/// read as properties, so nothing of it was a block, a link or a tag (#426).
///
/// `None` for every note where comrak takes the first, which it then reads as it is.
pub(crate) fn early_close(text: &str) -> Option<EarlyClose> {
    let after_mark = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = after_mark
        .strip_prefix("---\n")
        .or_else(|| after_mark.strip_prefix("---\r\n"))?;
    let lf = rest.find("\n---\n")?;
    if rest.find("\n---\r\n")? < lf {
        return None;
    }
    let body = text.len() - rest.len() + lf + "\n---\n".len();
    Some(EarlyClose {
        line: lines(&text[..body]).count(),
        body,
    })
}

/// One parse of comrak's, with its positions in the lines [`lines`] counts.
fn parse_on_tabs<'a>(arena: &'a Arena<'a>, text: &str, options: &Options<'_>) -> Node<'a> {
    let root = parse_document(arena, text, options);
    count_frontmatter_lines(root);
    if text.contains('\t') {
        place_after_tabs(root, text);
    }
    root
}

/// comrak 0.54 does not count a lone CR in the frontmatter as the end of a line, as it
/// does everywhere else, so every line it reports below one is early: a task then has
/// the range, and the box, of the task above it (#401).
fn count_frontmatter_lines(root: Node<'_>) {
    let missed = match root.first_child().map(|node| node.data().value.clone()) {
        Some(NodeValue::FrontMatter(raw)) => lines(&raw)
            .count()
            .saturating_sub(raw.split_inclusive('\n').count()),
        _ => 0,
    };
    if missed == 0 {
        return;
    }
    for node in root.descendants() {
        let mut data = node.data_mut();
        data.sourcepos.end.line += missed;
        match data.value {
            NodeValue::Document | NodeValue::FrontMatter(_) => continue,
            NodeValue::TaskItem(ref mut task) => {
                task.symbol_sourcepos.start.line += missed;
                task.symbol_sourcepos.end.line += missed;
            }
            _ => {}
        }
        data.sourcepos.start.line += missed;
    }
}

/// comrak 0.54 puts the nodes of a lazy continuation line to the right of where they
/// are when a quote marker or list indentation takes part of a tab on it: it reads the
/// rest of the tab as spaces before the line's text and counts them into every column
/// (`- >a`, then a tab and `[l](u)`). How far is read off the first node after the line
/// break, which starts where the line's text does, or, on the last line of a code span
/// or inline comment, where no break is, off the node that follows it (#401).
fn place_after_tabs(root: Node<'_>, text: &str) {
    let mut split = Vec::new();
    for block in root.descendants() {
        // It ends an HTML block out by the same spaces, and what holds the block with
        // it, into the next line.
        if block.data().value.block() {
            if split.is_empty() {
                split.extend(lines(text).map(|line| line.trim_end_matches(['\r', '\n'])));
            }
            let end = &mut block.data_mut().sourcepos.end;
            if let Some(line) = split.get(end.line.wrapping_sub(1)) {
                end.column = end.column.min(line.len().max(1));
            }
        }
        if !matches!(
            block.data().value,
            NodeValue::Paragraph | NodeValue::Heading(_)
        ) {
            continue;
        }
        let first = block.data().sourcepos.start.line;
        // By line of the block: whether a break ends the line before, and the
        // leftmost column a node starts at.
        let mut lines_of: Vec<(bool, usize)> = Vec::new();
        for node in block.descendants().skip(1) {
            let data = node.data();
            let at = data.sourcepos.start;
            let Some(line) = at.line.checked_sub(first) else {
                continue;
            };
            let broken = matches!(data.value, NodeValue::SoftBreak | NodeValue::LineBreak);
            let index = line + usize::from(broken);
            if lines_of.len() <= index {
                lines_of.resize(index + 1, (false, usize::MAX));
            }
            if broken {
                lines_of[index].0 = true;
            } else {
                lines_of[index].1 = lines_of[index].1.min(at.column);
            }
        }
        if split.is_empty() {
            split.extend(lines(text).map(|line| line.trim_end_matches(['\r', '\n'])));
        }
        let behind: Vec<(usize, usize)> = block
            .descendants()
            .skip(1)
            .filter_map(|node| right_of_span(node, &split))
            .filter_map(|(line, right)| Some((line.checked_sub(first)?, right)))
            .collect();
        if lines_of.len() < 2 && behind.is_empty() {
            continue;
        }
        let mut right: Vec<usize> = lines_of
            .iter()
            .enumerate()
            .map(|(line, &(broken, column))| {
                let own = split.get(first + line - 1).copied().unwrap_or("");
                let before = indent_of(own);
                let right = columns_right(own, before, column);
                // A tab is three columns more than its byte at most.
                if broken && own[..before].contains('\t') && right <= 3 {
                    right
                } else {
                    0
                }
            })
            .collect();
        for (line, by) in behind {
            if right.len() <= line {
                right.resize(line + 1, 0);
            }
            right[line] = by;
        }
        if right.iter().all(|&right| right == 0) {
            continue;
        }
        for node in block.descendants().skip(1) {
            let pos = &mut node.data_mut().sourcepos;
            for end in [&mut pos.start, &mut pos.end] {
                let by = end.line.checked_sub(first).and_then(|line| right.get(line));
                end.column = end.column.saturating_sub(by.copied().unwrap_or(0)).max(1);
            }
        }
    }
}

/// How many bytes of `line` containers and indentation take before its text.
fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t', '>']).len()
}

/// How far right of byte `at` of `line` the node at `column` is put, which is there.
fn columns_right(line: &str, at: usize, column: usize) -> usize {
    // The node of an escaped character starts after its backslash.
    let escape = matches!(
        line.as_bytes().get(at..at + 2),
        Some([b'\\', next]) if next.is_ascii_punctuation()
    );
    column.wrapping_sub(at + 1 + usize::from(escape))
}

/// If `node` is a code span or inline comment that runs onto a lazy line with a tab:
/// that line, and how far right comrak puts what follows the span there. The node
/// after the span starts where the span ends, which the line's bytes say.
fn right_of_span(node: Node<'_>, lines: &[&str]) -> Option<(usize, usize)> {
    let data = node.data();
    // The last thing inside emphasis or a label has no next sibling: the span's own
    // end says where comrak put it.
    let next = node.next_sibling();
    let at = next.map_or(data.sourcepos.end, |next| next.data().sourcepos.start);
    if at.line <= data.sourcepos.start.line {
        return None;
    }
    let own = *lines.get(at.line - 1)?;
    let before = indent_of(own);
    if !own[..before].contains('\t') {
        return None;
    }
    let end = match data.value {
        NodeValue::Code(ref code) => {
            let mut end = 0;
            own.as_bytes()
                .chunk_by(|a, b| (*a == b'`') == (*b == b'`'))
                .find_map(|run| {
                    end += run.len();
                    (run.len() == code.num_backticks && run[0] == b'`').then_some(end)
                })?
        }
        NodeValue::HtmlInline(ref html) => {
            let last = html.rsplit('\n').next()?.trim_start_matches([' ', '\t']);
            own.get(before..)?
                .starts_with(last)
                .then_some(before + last.len())?
        }
        _ => return None,
    };
    let right = match next {
        Some(_) => columns_right(own, end, at.column),
        None => at.column.wrapping_sub(end),
    };
    // A tab is three columns more than its byte at most.
    (1..=3).contains(&right).then_some((at.line, right))
}

/// comrak 0.54 places a table's body rows as if each were indented like its header
/// row, and ends the table short by its container's prefix. A header that is a lazy
/// line above indented rows puts those rows' cells that many bytes to the left, in
/// the middle of a character if one is there. Each body row is moved to where its own
/// line starts, its nodes are kept inside it, and the table ends where its last line
/// does (#400).
fn place_tables(root: Node<'_>, text: &str) {
    // Split once, and only for a note that has a table.
    let mut split = Vec::new();

    for table in root.descendants() {
        if !matches!(table.data().value, NodeValue::Table(_)) {
            continue;
        }
        if split.is_empty() {
            split.extend(lines(text).map(|line| line.trim_end_matches(['\r', '\n'])));
        }
        let line = |number: usize| split.get(number.wrapping_sub(1)).copied().unwrap_or("");
        let quotes = table
            .ancestors()
            .filter(|node| matches!(node.data().value, NodeValue::BlockQuote))
            .count();
        // A line past the quote markers and indentation the table's containers take.
        let content = |number: usize| {
            let mut quoted = quotes;
            line(number).trim_start_matches(|c| match c {
                ' ' | '\t' => true,
                '>' if quoted > 0 => {
                    quoted -= 1;
                    true
                }
                _ => false,
            })
        };
        // comrak splits the lines above the header row off as a paragraph, and
        // takes the same backslashes out of those. It is the paragraph before the
        // table whose last inline is on the line above the header. Not merely the
        // sibling before it: a footnote that stood between them is moved away. And
        // not where the paragraph says it ends, which with CRLF is out by a line or
        // by most of one (#397).
        if let Some(above) = table.previous_sibling()
            && matches!(above.data().value, NodeValue::Paragraph)
        {
            let from = above.data().sourcepos.start;
            let (start, column) = (from.line, from.column.max(1));
            let header = table.data().sourcepos.start.line;
            let last = above
                .last_child()
                .map(|node| node.data().sourcepos.end.line);
            if last == Some(header.saturating_sub(1)) {
                let end = &mut above.data_mut().sourcepos.end;
                (end.line, end.column) = (header - 1, line(header - 1).len());
                let removed: Vec<_> = (start..header)
                    .map(|number| {
                        // Not what the containers put before the paragraph: a
                        // footnote's label may hold `\|` too.
                        let first = if number == start { column } else { 1 };
                        let written = line(number).as_bytes().get(first - 1..);
                        removed_backslashes(written.unwrap_or_default(), first)
                    })
                    .collect();
                for node in above.descendants().skip(1) {
                    let pos = &mut node.data_mut().sourcepos;
                    for end in [&mut pos.start, &mut pos.end] {
                        if let Some(removed) = removed.get(end.line.wrapping_sub(start)) {
                            end.column = in_the_file(end.column, removed);
                        }
                    }
                }
            }
        }
        for row in table.children() {
            let at = row.data().sourcepos;
            let own = line(at.start.line);
            let column = own.len() - content(at.start.line).len() + 1;
            let header = matches!(row.data().value, NodeValue::TableRow(true));
            let shift = |from: usize| (from + column).saturating_sub(at.start.column);
            // The header row starts where its line does.
            for node in row.descendants().filter(|_| !header) {
                let mut data = node.data_mut();
                let pos = &mut data.sourcepos;
                pos.start.column = shift(pos.start.column).min(own.len());
                // The row's own end is already the line's.
                if !matches!(data.value, NodeValue::TableRow(_)) {
                    let pos = &mut data.sourcepos;
                    pos.end.column = shift(pos.end.column).min(own.len());
                }
            }
            // A cell's own ends are right; what is inside it was placed in the
            // cell as comrak read it.
            for cell in row.children() {
                let at = cell.data().sourcepos;
                let written = own
                    .as_bytes()
                    .get(at.start.column.saturating_sub(1)..at.end.column)
                    .unwrap_or_default();
                let removed = removed_backslashes(written, at.start.column);
                if removed.is_empty() {
                    continue;
                }
                for node in cell.descendants().skip(1) {
                    let pos = &mut node.data_mut().sourcepos;
                    pos.start.column = in_the_file(pos.start.column, &removed);
                    pos.end.column = in_the_file(pos.end.column, &removed);
                }
            }
        }
        let mut data = table.data_mut();
        let end = &mut data.sourcepos.end;
        end.column = line(end.line).len();
    }
}

fn parse_definitions<'a>(
    arena: &'a Arena<'a>,
    text: &str,
    mut with_references: Options<'static>,
) -> Node<'a> {
    let root = parse_on_tabs(arena, text, &with_references);
    // Only a paragraph that opens with `[` can have had anything stripped.
    if !text.contains("]:") {
        return root;
    }
    let lines: Vec<&str> = lines(text).collect();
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

    with_references.parse.broken_link_callback =
        Some(references(definitions.iter().map(String::as_str)));
    // Placed while the filled lines and their breaks are still in the tree.
    let root = parse_on_tabs(arena, &filled.concat(), &with_references);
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
pub(crate) fn definitions_at_top(body: &[&str]) -> Vec<usize> {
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

/// The backslashes comrak takes out of `written`, which starts at column
/// `first`: each one that escapes a `|`, inside code too. For each, the column
/// its `|` has once they are all gone, in order.
fn removed_backslashes(written: &[u8], first: usize) -> Vec<usize> {
    let mut removed = Vec::new();
    let mut escaping = false;
    for (at, &byte) in written.iter().enumerate() {
        if escaping && byte == b'|' {
            removed.push(first + at - 1 - removed.len());
        }
        escaping = !escaping && byte == b'\\';
    }
    removed
}

/// A column of the text comrak read, as a column of the file's line.
fn in_the_file(column: usize, removed: &[usize]) -> usize {
    column + removed.partition_point(|&pipe| pipe <= column)
}
