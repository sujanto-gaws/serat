//! Markdown bytes in, structures out.
//!
//! This crate is pure: it takes bytes and returns
//! [`ParsedNote`](serat_core::ParsedNote), and it opens nothing (architecture §2.1,
//! §3.1 step 4). That is what lets the parse pool run it across cores minus one with
//! no coordination at all, and what makes a parser test a string literal rather than
//! a fixture directory.
//!
//! # Scope (task I3)
//!
//! [`CommonMarkParser`] handles: YAML frontmatter (the flat subset — see
//! [`frontmatter`]); headings, paragraphs, list items and tasks, code blocks, block
//! quotes, tables, thematic breaks and raw HTML, each with a byte range (comrak's
//! own AST, via [`line_index`]); block references (`^anchor`); inline `key:: value`
//! fields (see [`inline_fields`]); wikilinks, embeds and tags (see [`wikilinks`],
//! hand-scanned because none of the three are CommonMark); and ordinary Markdown
//! links, from comrak's own link nodes.
//!
//! Not handled, by deliberate scope rather than oversight: footnotes, math,
//! description lists, alerts, directives and multiline block quotes have no
//! [`BlockKind`](serat_core::BlockKind) to become and are skipped along with
//! whatever they contain — design goal 5 says a note degrades rather than fails, and
//! these are rare enough at P0 that widening `BlockKind` for them is a design
//! question for whoever hits one, not a blocker here.

mod frontmatter;
mod inline_fields;
mod line_index;
mod positions;
mod properties;
mod refusals;
mod text;
mod type_note;
mod wikilinks;

use comrak::nodes::{Node, NodeCode, NodeValue, Sourcepos};
use comrak::{Arena, Options, parse_document};
use std::sync::Arc;

use comrak::options::BrokenLinkCallback;
use serat_core::{
    Block, BlockKind, ByteRange, Link, LinkKind, LinkTarget, NoteParser, ParseError, ParsedNote,
    Properties, Task, VaultPath,
};

use inline_fields::{Enclosing, Item};
use line_index::LineIndex;
use wikilinks::Ranges;

/// Parses plain Markdown, with the Obsidian-compatible extensions C-01 permits
/// (frontmatter, wikilinks, inline fields, tags) because they are ordinary Markdown
/// to every other tool — degrading to plain text rather than erroring, which is
/// exactly what a proprietary syntax could not do.
#[derive(Debug, Default)]
pub struct CommonMarkParser;

impl CommonMarkParser {
    /// A parser with no configuration to hold: the whole crate's scope, listed
    /// above, is fixed rather than tunable.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl NoteParser for CommonMarkParser {
    fn parse(&self, path: &VaultPath, bytes: &[u8]) -> Result<ParsedNote, ParseError> {
        let text = std::str::from_utf8(bytes).map_err(|err| ParseError::NotUtf8 {
            path: path.as_str().to_owned(),
            offset: err.valid_up_to(),
        })?;

        let lines = LineIndex::new(bytes);
        let arena = Arena::new();
        let root = positions::parse(&arena, text);

        let mut walker = Walker {
            bytes,
            lines: &lines,
            blocks: Vec::new(),
            markdown_links: Vec::new(),
            tasks: Vec::new(),
            task_content: Vec::new(),
            heading_stack: Vec::new(),
            excluded: Vec::new(),
        };

        let mut fm_fields = Vec::new();
        let mut fm_range = None;
        let mut title = None;
        let mut note_type = None;
        let mut declaration = None;
        let mut refused = Vec::new();
        let mut properties = None;

        for child in root.children() {
            if !matches!(node_kind(child).0, NodeValue::FrontMatter(_)) {
                walker.walk(child);
            }
        }
        if let Some(sourcepos) = properties_at(root, text) {
            let range = lines.range(bytes, sourcepos);
            walker.excluded.push(range);
            fm_range = Some(range);
            let parsed = frontmatter::parse(bytes, range);
            fm_fields = parsed.fields;
            title = parsed.title;
            note_type = parsed.note_type;
            refused = parsed.refused;
            properties =
                properties::text(bytes, range).map(|text| Box::new(Properties { text, range }));
            if note_type.as_deref() == Some(serat_core::schema::TYPE_NOTE) {
                let raw = type_note::read(bytes, range);
                // A type note's `fields` is read by its own reader.
                if raw.fields.is_some() {
                    refused.retain(|value| value.key != "fields" || value.bad_key.is_some());
                }
                declaration = Some(Box::new(serat_core::schema::declare(&raw, path.stem())));
            }
        }

        let regions = Regions::collect(root, bytes, &lines);
        walker.excluded.extend_from_slice(&regions.code_blocks);
        walker.excluded.extend_from_slice(&regions.code_spans);
        walker.excluded.extend(footnote_code(text, bytes, &lines));

        let mut links = walker.markdown_links;
        links.extend(wikilinks::scan(text, &walker.excluded));
        // F-316: a wikilink in a frontmatter value is a link. `owner: "[[Ada]]"`
        // and an `attendees:` list render as links in Obsidian and appear in its
        // backlinks, so NFR-CMP-01 and FR-NAV-04 both want them; the 20k
        // benchmark vault alone carries 7,989, and without this a note whose only
        // inbound reference is a property is invisible in that note's backlinks.
        //
        // Done as a second scoped pass through the SAME scanner rather than a
        // second scanner, so there stays exactly one definition of what a
        // wikilink is. The scope is inverted: `scan`'s first pass excludes the
        // frontmatter, this one excludes everything else, which is one range
        // because frontmatter can only be the first thing in the file.
        //
        // Tags are dropped rather than scanned for. `#` opens a comment in YAML,
        // and frontmatter tags are declared with a `tags:` key rather than
        // `#tag`, so treating a `#` here as a tag would invent links the file
        // does not contain.
        if let Some(fm) = fm_range {
            let outside_frontmatter = [ByteRange::new(fm.end, bytes.len())];
            links.extend(
                wikilinks::scan(text, &outside_frontmatter)
                    .into_iter()
                    .filter(|link| link.kind != LinkKind::Tag),
            );
        }
        let body_links: Vec<ByteRange> = links
            .iter()
            .filter(|link| matches!(link.kind, LinkKind::Wikilink | LinkKind::Embed))
            .map(|link| link.range)
            .chain(regions.links)
            .collect();
        let mut code = regions.code_blocks;
        code.extend(regions.inline_code);
        let inline = inline_fields::scan(
            text,
            fm_range.map_or(0, |range| range.end),
            &inline_fields::Context {
                blocks: &walker.blocks,
                items: &regions.items,
                code: &Ranges::new(&code),
                links: &Ranges::new(&body_links),
            },
        );
        let mut references = None;
        for (task, content) in walker.tasks.iter_mut().zip(&walker.task_content) {
            if let Some(display) = task_text(text, content, &inline, &mut references) {
                task.text = display;
            }
        }
        let mut fields = fm_fields;
        fields.extend(inline);

        attach_blocks(&walker.blocks, &mut links);

        if title.is_none() {
            title = walker
                .blocks
                .iter()
                .find(|block| matches!(block.kind, BlockKind::Heading { level: 1 }))
                .map(|block| block.text.clone());
        }
        if title.is_none() {
            title = Some(path.stem().to_owned());
        }

        Ok(ParsedNote {
            title,
            note_type,
            blocks: walker.blocks,
            fields,
            links,
            tasks: walker.tasks,
            declaration,
            refused,
            properties,
        })
    }
}

/// comrak's options for this crate's whole scope.
fn options() -> Options<'static> {
    let mut options = Options::default();
    options.extension.front_matter_delimiter = Some("---".to_owned());
    options.extension.table = true;
    options.extension.tasklist = true;
    options.extension.strikethrough = true;
    options.extension.autolink = true;
    // Recognised and then dropped (module doc): without this, "[^1]: text" is not a
    // footnote at all, just an ordinary paragraph that reads as though footnotes
    // were supported by accident. Enabling it is what makes "no BlockKind exists for
    // footnotes" a real, checked scope decision rather than the absence of one.
    options.extension.footnotes = true;
    options.parse.relaxed_tasklist_matching = true;
    // Wikilinks are handled by this crate's own scanner (module doc, wikilinks.rs):
    // comrak's built-in extension has no notion of `![[embed]]` and does not split
    // `Note#Heading`/`Note#^ref` fragments, so leaving it disabled here avoids the
    // two mechanisms disagreeing about what a `[[...]]` occurrence means.
    options
}

/// Where the note's properties are: comrak's node for them, or the lines it would have
/// closed too late, for which there is none (#426).
fn properties_at(root: Node<'_>, text: &str) -> Option<Sourcepos> {
    if let Some(close) = positions::early_close(text) {
        return Some(Sourcepos {
            start: (1, 1).into(),
            end: (close.line, 3).into(),
        });
    }
    let (value, sourcepos) = node_kind(root.first_child()?);
    matches!(value, NodeValue::FrontMatter(_)).then_some(sourcepos)
}

/// A node's value and sourcepos, cloned out from behind its `RefCell` so the borrow
/// does not need to stay alive across a match arm that recurses into the tree.
fn node_kind<'a>(node: Node<'a>) -> (NodeValue, Sourcepos) {
    let ast = node.data();
    (ast.value.clone(), ast.sourcepos)
}

/// Give each wikilink, embed and tag (found by scanning raw text, not the AST) the
/// innermost block whose range contains it, if any, as an inline field is attached.
/// Of several blocks with one range, the first. One sweep in byte order, so the cost
/// does not grow as blocks times links (#396).
fn attach_blocks(blocks: &[Block], links: &mut [Link]) {
    let mut unattached: Vec<&mut Link> = links
        .iter_mut()
        .filter(|link| link.block_ord.is_none())
        .collect();
    unattached.sort_by_key(|link| link.range.start);
    let mut open = Enclosing::new(blocks, |block: &Block| block.range);
    for link in unattached {
        link.block_ord = open
            .outermost_of_smallest(link.range)
            .map(|block| block.ord);
    }
}

/// What the field scan needs from the whole tree, at every depth: the walker only
/// visits the nodes that become blocks, so code inside a list item or a quote is not
/// among them.
#[derive(Default)]
struct Regions {
    /// Code blocks and HTML blocks. Wikilinks and tags skip these too.
    code_blocks: Vec<ByteRange>,
    /// Code spans and inline HTML tags.
    inline_code: Vec<ByteRange>,
    /// Code spans, which wikilinks and tags skip.
    code_spans: Vec<ByteRange>,
    /// Markdown links and images.
    links: Vec<ByteRange>,
    /// Every list item, sorted by start.
    items: Vec<Item>,
}

impl Regions {
    fn collect<'a>(root: Node<'a>, bytes: &[u8], lines: &LineIndex) -> Self {
        let mut regions = Self::default();
        for node in root.descendants() {
            let data = node.data();
            let range = || lines.range(bytes, data.sourcepos);
            match data.value {
                NodeValue::CodeBlock(_) | NodeValue::HtmlBlock(_) => {
                    regions.code_blocks.push(range());
                }
                NodeValue::Code(ref code) => {
                    let found = code_span(bytes, range().start, code);
                    let found = found.unwrap_or_else(range);
                    regions.code_spans.push(found);
                    regions.inline_code.push(found);
                }
                NodeValue::HtmlInline(ref html) => {
                    let found = html_from(bytes, range().start, html);
                    regions.inline_code.extend(found);
                    regions.code_spans.extend(found);
                }
                NodeValue::Link(_) | NodeValue::Image(_) => regions.links.push(range()),
                NodeValue::Item(_) => regions.items.push(Item {
                    range: range(),
                    task: false,
                }),
                NodeValue::TaskItem(_) => regions.items.push(Item {
                    range: range(),
                    task: true,
                }),
                _ => {}
            }
        }
        // comrak moves footnote definitions to the end of the tree.
        regions.items.sort_by_key(|item| item.range.start);
        regions
    }
}

/// The code of a note whose footnote definitions are all kept, which no wikilink or tag
/// is read from. A footnote is not indexed, but the scan for them runs over the whole
/// text, and the parse of the note drops a definition nothing refers to. So a note that
/// may hold one is parsed a second time to find their code (#409).
///
/// The whole tree is walked once: definitions nest, and a walk of each one's own would
/// collect the innermost code once for every definition around it.
fn footnote_code(text: &str, bytes: &[u8], lines: &LineIndex) -> Vec<ByteRange> {
    if !text.contains("[^") {
        return Vec::new();
    }
    let arena = Arena::new();
    positions::parse_keeping_footnotes(&arena, text)
        .descendants()
        .filter_map(|node| {
            let data = node.data();
            let range = || lines.range(bytes, data.sourcepos);
            match data.value {
                NodeValue::Code(ref code) => {
                    let found = code_span(bytes, range().start, code);
                    Some(found.unwrap_or_else(range))
                }
                NodeValue::CodeBlock(_) | NodeValue::HtmlBlock(_) => Some(range()),
                NodeValue::HtmlInline(ref html) => html_from(bytes, range().start, html),
                _ => None,
            }
        })
        .collect()
}

/// The code span `code`, which comrak places at or about `from`: a run of its number
/// of backticks, up to the next run of that length, around its text.
///
/// comrak's end position is out by the indentation of another line when a span runs
/// over lines, short of the closing backticks or past them onto the next line, so it
/// is not taken on trust. Nor is its start: comrak puts it past the opening backtick on
/// some tab-indented lines (`positions` now puts those right that are known), and the
/// next pair from there is the text between two spans. So a pair is taken only if it
/// holds the span's text: of the pair at `from` and the one that opens a run earlier,
/// the first that holds it space for space, or else the first that holds it but for
/// spaces and what containers add. `None` if neither does (#397).
fn code_span(bytes: &[u8], from: usize, code: &NodeCode) -> Option<ByteRange> {
    let ticks = code.num_backticks;
    // How far back a misplaced start is looked behind.
    const BACK: usize = 64;
    let from = from.min(bytes.len());
    let earlier = bytes[from.saturating_sub(BACK)..from]
        .iter()
        .rposition(|&b| b == b'`')
        .map(|at| {
            let mut start = from.saturating_sub(BACK) + at;
            while start > 0 && bytes[start - 1] == b'`' {
                start -= 1;
            }
            start
        });
    let pairs = [Some(from), earlier].map(|at| backtick_pair(bytes, at?, ticks));
    let exactly =
        |at: &ByteRange| bytes[at.start + ticks..at.end - ticks] == *code.literal.as_bytes();
    let pairs = pairs.into_iter().flatten();
    pairs
        .clone()
        .find(exactly)
        .or_else(|| pairs.clone().find(|&at| holds(bytes, at, code)))
}

/// From the first run of `ticks` backticks at or after `from` to the end of the next.
fn backtick_pair(bytes: &[u8], from: usize, ticks: usize) -> Option<ByteRange> {
    let mut runs = bytes
        .get(from..)?
        .chunk_by(|a, b| (*a == b'`') == (*b == b'`'))
        .scan(from, |at, run| {
            let start = *at;
            *at += run.len();
            Some((start, run))
        })
        .filter(|(_, run)| run.len() == ticks && run[0] == b'`');
    let (start, _) = runs.next()?;
    let (close, run) = runs.next()?;
    Some(ByteRange::new(start, close + run.len()))
}

/// Whether what is between the backticks of `span` is the text of `code`, apart from
/// what comrak changes in it: line endings and what containers put after them, the
/// space it strips at each end, the backslash of a table's `\|` and NUL.
fn holds(bytes: &[u8], span: ByteRange, code: &NodeCode) -> bool {
    let kept = |&b: &u8| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'\\' | 0);
    let written = &bytes[span.start + code.num_backticks..span.end - code.num_backticks];
    let literal = code.literal.replace('\u{fffd}', "");
    let written = String::from_utf8_lossy(written).replace('\u{fffd}', "");
    written
        .bytes()
        .filter(|b| kept(b))
        .eq(literal.bytes().filter(|b| kept(b)))
}

/// The inline tag or comment `html` in the file, read from `start`, where comrak
/// places it: its own text byte for byte, so that it ends where that text ends and not
/// where comrak says, which is out when it runs over lines indented unlike each other.
/// At a line ending, spaces, tabs and `>`, which containers put there, are passed over.
///
/// `None` at the first other difference, which is what a `start` that is out, as on some
/// tab-indented lines, gives: then nothing is skipped, and no link, tag or field that
/// is read without the tag is lost (#415).
fn html_from(bytes: &[u8], start: usize, html: &str) -> Option<ByteRange> {
    let indent = |byte: &&u8| matches!(byte, b' ' | b'\t' | b'>');
    let mut at = start;
    for (number, line) in html.split('\n').enumerate() {
        let mut line = line.trim_end_matches('\r').as_bytes();
        if number > 0 {
            at += usize::from(bytes.get(at) == Some(&b'\r'));
            if bytes.get(at) != Some(&b'\n') {
                return None;
            }
            at += 1;
            at += bytes[at..].iter().take_while(indent).count();
            line = &line[line.iter().take_while(indent).count()..];
        }
        if !bytes.get(at..)?.starts_with(line) {
            return None;
        }
        at += line.len();
    }
    Some(ByteRange::new(start, at))
}

/// The box of a task item, on the first line of its own text that is not a reference
/// definition: comrak takes those off a paragraph before it looks for the box. `item`
/// is the item from its marker to the end of its first block. `None` if that line does
/// not start with a box.
fn box_below_definitions(bytes: &[u8], item: ByteRange, marker: char) -> Option<ByteRange> {
    let text = std::str::from_utf8(item.slice(bytes)?).ok()?;
    let body: Vec<&str> = line_index::lines(text)
        .enumerate()
        .map(|(number, line)| {
            // The list marker on the first line, quote markers on the rest.
            let line = match number {
                0 => line.trim_start_matches(|c: char| c.is_ascii_digit() || "-*+.)".contains(c)),
                _ => line,
            };
            line.trim_start_matches([' ', '\t', '>'])
        })
        .skip_while(|line| line.trim_end_matches(['\r', '\n']).is_empty())
        .collect();
    let defined: usize = positions::definitions_at_top(&body).iter().sum();
    let line = body.get(defined)?;
    // `line` is a slice of `text`, and its box is one byte in.
    let start = item.start + (line.as_ptr() as usize - text.as_ptr() as usize) + 1;
    let at = ByteRange::new(start, start + marker.len_utf8());
    Task::is_box(bytes, at, marker).then_some(at)
}

/// A task's display text with the fields the scan found taken out, or `None` if it
/// holds none. `content` is the source of each of the item's own blocks, the first one
/// after its checkbox: every child but a nested list. What is left of them once the
/// fields' bytes are cut is flattened by comrak, so no second pattern decides what a
/// field is.
fn task_text(
    text: &str,
    content: &[ByteRange],
    fields: &[serat_core::Field],
    references: &mut Option<Arc<dyn BrokenLinkCallback>>,
) -> Option<String> {
    // The leading word keeps what is left a paragraph, whatever it now starts with.
    let mut rest = String::from("x ");
    let mut cut = false;
    for (index, segment) in content.iter().enumerate() {
        if index > 0 {
            rest.push_str("\n\n");
        }
        let first = fields.partition_point(|field| field.range.start < segment.start);
        let mut at = segment.start;
        for field in fields[first..]
            .iter()
            .take_while(|field| field.range.end <= segment.end)
        {
            rest.push_str(&text[at..field.range.start]);
            at = field.range.end;
            cut = true;
        }
        rest.push_str(&text[at..segment.end]);
    }
    if !cut {
        return None;
    }

    // The definitions are elsewhere in the note: `[text][label]` stays a link.
    let references = references.get_or_insert_with(|| {
        positions::references(
            line_index::lines(text)
                .map(|line| line.trim_end_matches(['\r', '\n']))
                .map(|line| line.trim_start_matches([' ', '\t', '>']))
                .filter(|line| line.starts_with('[') && line.contains("]:")),
        )
    });
    let mut options = options();
    options.parse.broken_link_callback = Some(Arc::clone(references));
    let arena = Arena::new();
    let mut out = String::new();
    for child in parse_document(&arena, &rest, &options).children() {
        if !matches!(node_kind(child).0, NodeValue::List(_)) {
            text::collect_into(child, &mut out);
            out.push(' ');
        }
    }
    let out = normalise_whitespace(out.strip_prefix('x').unwrap_or(&out));
    Some(strip_block_ref(out).0)
}

/// Walks comrak's block tree, producing [`Block`]s, [`Task`]s and Markdown
/// [`Link`]s in document order.
struct Walker<'b> {
    bytes: &'b [u8],
    lines: &'b LineIndex,
    blocks: Vec<Block>,
    markdown_links: Vec<Link>,
    tasks: Vec<Task>,
    /// For each of `tasks`, the source of its own blocks, past the checkbox.
    task_content: Vec<Vec<ByteRange>>,
    /// Level and text of every open heading, outermost first — popped down to the
    /// level of a new heading before it is pushed, which is what turns a flat
    /// sequence of headings into a path.
    heading_stack: Vec<(u8, String)>,
    /// Frontmatter's range, plus every code/HTML block's and inline code span's range: wikilinks.rs's scan
    /// runs over the whole file's text and needs to know what to skip.
    excluded: Vec<ByteRange>,
}

/// What [`Walker::walk`] still has to do.
enum Step<'a> {
    /// A block, this many lists deep.
    Block(Node<'a>, u8),
    /// A part of a list item that is not a nested list: its links are the item's.
    Links(Node<'a>),
}

impl<'b> Walker<'b> {
    /// Walk one top-level block and everything in it, in document order. The work is
    /// a stack of its own and not the thread's: a note may nest lists more deeply
    /// than that holds (task #395).
    fn walk<'a>(&mut self, node: Node<'a>) {
        let mut steps = vec![Step::Block(node, 0)];
        while let Some(step) = steps.pop() {
            match step {
                Step::Block(node, depth) => self.walk_block(node, depth, &mut steps),
                Step::Links(node) => self.collect_markdown_links(node),
            }
        }
    }

    /// One block, `depth` being how many lists deep it is nested. What is left to do
    /// inside it goes on `steps`.
    fn walk_block<'a>(&mut self, node: Node<'a>, depth: u8, steps: &mut Vec<Step<'a>>) {
        let (value, sourcepos) = node_kind(node);
        let range = self.lines.range(self.bytes, sourcepos);

        match value {
            NodeValue::FrontMatter(_) => {} // only ever a top-level node; handled by the caller
            NodeValue::Heading(heading) => {
                let text = text::collect(node);
                self.heading_stack
                    .retain(|(level, _)| *level < heading.level);
                let heading_path = self.current_heading_path();
                self.heading_stack.push((heading.level, text.clone()));
                self.collect_markdown_links(node);
                self.push_block(
                    BlockKind::Heading {
                        level: heading.level,
                    },
                    range,
                    text,
                    heading_path,
                );
            }
            NodeValue::Paragraph => {
                self.collect_markdown_links(node);
                let (text, block_ref) = strip_block_ref(text::collect(node));
                let heading_path = self.current_heading_path();
                self.push_block(BlockKind::Paragraph, range, text, heading_path)
                    .block_ref = block_ref;
            }
            NodeValue::BlockQuote => {
                self.collect_markdown_links(node);
                let (text, block_ref) = strip_block_ref(text::collect(node));
                let heading_path = self.current_heading_path();
                self.push_block(BlockKind::Quote, range, text, heading_path)
                    .block_ref = block_ref;
            }
            NodeValue::Table(_) => {
                self.collect_markdown_links(node);
                let text = text::collect(node);
                // A `^id` ends a table only if its last cell ends with one after a
                // space: a cell that is only `^2` keeps its text.
                let id_in_last_cell = node
                    .last_child()
                    .and_then(|row| row.last_child())
                    .is_some_and(|cell| {
                        matches!(
                            strip_block_ref(text::collect(cell)),
                            (rest, Some(_)) if !rest.is_empty()
                        )
                    });
                let (text, block_ref) = if id_in_last_cell {
                    strip_block_ref(text)
                } else {
                    (text, None)
                };
                let heading_path = self.current_heading_path();
                self.push_block(BlockKind::Table, range, text, heading_path)
                    .block_ref = block_ref;
            }
            NodeValue::ThematicBreak => {
                let heading_path = self.current_heading_path();
                self.push_block(BlockKind::Rule, range, String::new(), heading_path);
            }
            NodeValue::CodeBlock(code) => {
                self.excluded.push(range);
                let heading_path = self.current_heading_path();
                let language = normalise_language(&code.info);
                self.push_block(
                    BlockKind::Code { language },
                    range,
                    code.literal.trim_end_matches('\n').to_owned(),
                    heading_path,
                );
            }
            NodeValue::HtmlBlock(html) => {
                self.excluded.push(range);
                let heading_path = self.current_heading_path();
                self.push_block(
                    BlockKind::Html,
                    range,
                    html.literal.trim_end_matches('\n').to_owned(),
                    heading_path,
                );
            }
            // Pushed last first, so that they are done first to last.
            NodeValue::List(_) => {
                steps.extend(
                    node.reverse_children()
                        .map(|child| Step::Block(child, depth)),
                );
            }
            NodeValue::Item(_) => {
                let (text, block_ref) = strip_block_ref(self.own_text(node));
                let heading_path = self.current_heading_path();
                self.push_block(BlockKind::ListItem { depth }, range, text, heading_path)
                    .block_ref = block_ref;
                push_item_children(node, depth, steps);
            }
            NodeValue::TaskItem(task) => {
                let (raw_text, block_ref) = strip_block_ref(self.own_text(node));
                let marker = task.symbol.unwrap_or(' ');
                let done = Task::marker_is_done(marker);
                // comrak places the box by the paragraph's start, which is wrong if
                // reference definitions were taken off the top of it. So its place is
                // held to the bytes, and looked for below them if it is not there.
                let marker_range = Some(self.lines.range(self.bytes, task.symbol_sourcepos))
                    .filter(|&at| Task::is_box(self.bytes, at, marker))
                    .or_else(|| {
                        // Looked for in the item's own first block, not in what
                        // nests below it: that would read a nested list once for
                        // every task around it.
                        let first = node.first_child().map(node_kind);
                        let end = first.map_or(range.end, |(value, at)| {
                            let at = self.lines.range(self.bytes, at);
                            match value {
                                NodeValue::List(_) => at.start,
                                _ => at.end,
                            }
                        });
                        let own = ByteRange::new(range.start, end.max(range.start));
                        box_below_definitions(self.bytes, own, marker)
                    });
                let heading_path = self.current_heading_path();
                let block = self.push_block(
                    BlockKind::Task { depth },
                    range,
                    raw_text.clone(),
                    heading_path,
                );
                block.block_ref = block_ref;
                let ord = block.ord;
                self.tasks.push(Task {
                    block_ord: ord,
                    done,
                    marker,
                    text: normalise_whitespace(&raw_text),
                    range,
                    marker_range,
                });
                // Past the marker and its `]`.
                let past_marker = marker_range.map_or(range.start, |at| at.end + 1);
                let content = node
                    .children()
                    .filter(|child| !matches!(node_kind(child).0, NodeValue::List(_)))
                    .map(|child| {
                        let own = self.lines.range(self.bytes, node_kind(child).1);
                        ByteRange::new(own.start.max(past_marker).min(own.end), own.end)
                    })
                    .collect();
                self.task_content.push(content);
                push_item_children(node, depth, steps);
            }
            // No BlockKind exists for these (module doc): dropped along with
            // whatever they contain, rather than guessing at a mapping.
            _ => {}
        }
    }

    /// A list item's own paragraph content, excluding any nested list — a nested
    /// list's items are indexed as their own blocks (at `depth + 1`), not folded
    /// into this item's text.
    fn own_text<'a>(&self, node: Node<'a>) -> String {
        let mut out = String::new();
        for child in node.children() {
            if matches!(node_kind(child).0, NodeValue::List(_)) {
                continue;
            }
            text::collect_into(child, &mut out);
        }
        out
    }

    fn current_heading_path(&self) -> Vec<String> {
        self.heading_stack
            .iter()
            .map(|(_, text)| text.clone())
            .collect()
    }

    fn push_block(
        &mut self,
        kind: BlockKind,
        range: ByteRange,
        text: String,
        heading_path: Vec<String>,
    ) -> &mut Block {
        let ord = self.blocks.len() as u32;
        self.blocks.push(Block {
            ord,
            kind,
            range,
            text: normalise_whitespace(&text),
            heading_path,
            block_ref: None,
        });
        self.blocks.last_mut().expect("just pushed")
    }

    /// Ordinary `[text](url)` links, from comrak's own `Link` nodes — not `Image`,
    /// which architecture treats as an embed-equivalent handled by its own
    /// `![[...]]` scan when written the wikilink way; a Markdown-style `![alt](src)`
    /// naming an external image is not a link between notes and is left as text.
    fn collect_markdown_links<'a>(&mut self, node: Node<'a>) {
        for descendant in node.descendants() {
            let (value, sourcepos) = node_kind(descendant);
            if let NodeValue::Link(link) = value {
                let range = self.lines.range(self.bytes, sourcepos);
                let alias = text::collect(descendant);
                let (note, heading, block_ref) = split_link_target(&link.url);
                self.markdown_links.push(Link {
                    kind: LinkKind::Markdown,
                    target: LinkTarget {
                        note,
                        heading,
                        block_ref,
                        alias: (!alias.is_empty()).then_some(alias),
                    },
                    range,
                    block_ord: None,
                });
            }
        }
    }
}

/// A list item's children in document order: a nested list is walked, and its items
/// collect their own links; the links of anything else are this item's.
fn push_item_children<'a>(node: Node<'a>, depth: u8, steps: &mut Vec<Step<'a>>) {
    steps.extend(node.reverse_children().map(|child| {
        if matches!(node_kind(child).0, NodeValue::List(_)) {
            // Deeper than 255 lists is shown as 255.
            Step::Block(child, depth.saturating_add(1))
        } else {
            Step::Links(child)
        }
    }));
}

fn split_link_target(url: &str) -> (String, Option<String>, Option<String>) {
    match url.split_once('#') {
        Some((note, fragment)) if fragment.starts_with('^') => {
            (note.to_owned(), None, Some(fragment[1..].to_owned()))
        }
        Some((note, fragment)) => (note.to_owned(), Some(fragment.to_owned()), None),
        None => (url.to_owned(), None, None),
    }
}

/// The info string of a fenced code block, lowercased and trimmed to the language
/// name — GFM allows trailing attributes after the first word (`` ```rust,ignore ``
/// in some dialects); only the first word is a language anyone queries on.
fn normalise_language(info: &str) -> Option<String> {
    info.split_whitespace()
        .next()
        .map(|word| word.to_lowercase())
        .filter(|word| !word.is_empty())
}

/// Collapse runs of whitespace (including the newlines `text::collect` leaves from
/// block-level children) to single spaces, and trim the ends. What goes to
/// full-text search is meant to be read, not to preserve the source's line wrapping.
fn normalise_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Detect and strip a trailing `^block-ref` from a block's already-flattened text.
///
/// Working on the flattened string rather than raw bytes because the anchor is
/// meant to trail the block's *content*, and content is what `text::collect` (or
/// `Walker::own_text`) has already assembled — including across soft breaks, which
/// this runs after so a wrapped last line is still recognised.
fn strip_block_ref(text: String) -> (String, Option<String>) {
    let trimmed = text.trim_end();
    if let Some(caret) = trimmed.rfind('^') {
        let candidate = &trimmed[caret + 1..];
        let is_anchor = !candidate.is_empty()
            && candidate
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
        let preceded_by_boundary = caret == 0
            || trimmed[..caret]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        if is_anchor && preceded_by_boundary {
            let before = trimmed[..caret].trim_end().to_owned();
            return (before, Some(candidate.to_owned()));
        }
    }
    (text, None)
}

#[cfg(test)]
pub(crate) mod test_support {
    use comrak::Arena;
    use comrak::nodes::AstNode;

    /// Parse `text` against this crate's own options, in a leaked arena. Only ever
    /// used from tests: leaking is how a `&'static AstNode` can be handed back
    /// without every call site managing an `Arena`'s lifetime itself, and a test
    /// process exits long before the leak would matter.
    pub(crate) fn parse(text: &str) -> &'static AstNode<'static> {
        let arena: &'static Arena<'static> = Box::leak(Box::new(Arena::new()));
        let leaked_text: &'static str = Box::leak(text.to_owned().into_boxed_str());
        comrak::parse_document(arena, leaked_text, &super::options())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases the front end's `frontmatterSpan` is held to as well (#424, #426), so
    /// that the two cannot drift.
    #[test]
    fn the_properties_are_where_the_shared_cases_say() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../bench/compat/corpus/frontmatter-span.json"
        ))
        .expect("json");
        let cases = cases["cases"].as_array().expect("cases");
        assert!(cases.len() > 40);
        for case in cases {
            let text = case["text"].as_str().expect("text");
            let offset = |key: &str| case[key].as_u64().map(|at| at as usize);
            let expected = offset("properties_start").zip(offset("body_start"));
            assert_eq!(starts(text), expected, "{}: {text:?}", case["name"]);
        }
    }

    #[test]
    fn a_long_block_is_closed_by_its_first_closing_line() {
        let head = format!("---\n{}---\n", "key: value\n".repeat(300));
        for tail in ["body\n", "body\n\n---\r\nmore\n"] {
            let text = format!("{head}{tail}");
            assert_eq!(starts(&text), Some((4, head.len())));
        }
    }

    /// Where the properties of `text` and its body start, in bytes. The range comrak
    /// gives ends at the closing line, not at the blank line it may take with it.
    fn starts(text: &str) -> Option<(usize, usize)> {
        let arena = Arena::new();
        let root = positions::parse(&arena, text);
        properties_at(root, text).map(|at| {
            let range = LineIndex::new(text.as_bytes()).range(text.as_bytes(), at);
            let opening = text.find('\n').expect("a line") + 1;
            let line_end = ["\r\n", "\n"]
                .into_iter()
                .find(|end| text[range.end..].starts_with(end));
            (opening, range.end + line_end.map_or(0, str::len))
        })
    }

    /// Given a start past the opening backtick, the pair from there is the text between
    /// two spans. It may equal this span's text but for spaces (#397).
    #[test]
    fn a_code_span_is_the_pair_that_holds_its_text() {
        let code = |literal: &str| NodeCode {
            num_backticks: 1,
            literal: literal.to_owned(),
        };
        let found = |text: &str, from, literal| {
            code_span(text.as_bytes(), from, &code(literal)).map(|at| (at.start, at.end))
        };
        assert_eq!(found("`[[d]]` [[d]] `e`", 1, "[[d]]"), Some((0, 7)));
        // Both pairs hold it but for spaces, the one a run earlier space for space.
        assert_eq!(found("`[[d]]` [[d]] `e`", 2, "[[d]]"), Some((0, 7)));
        assert_eq!(found("`c` and `e`", 1, "c"), Some((0, 3)));
        // No pair space for space: a space at each end is comrak's to strip.
        assert_eq!(found("` c ` x", 0, "c"), Some((0, 5)));
        assert_eq!(found("`a` b", 0, "z"), None);
    }
    use serat_core::{Field, VaultPath};

    fn parse(text: &str) -> ParsedNote {
        let parser = CommonMarkParser::new();
        parser
            .parse(&VaultPath::new("note.md").expect("path"), text.as_bytes())
            .expect("parse")
    }

    #[test]
    fn of_blocks_with_one_range_a_link_takes_the_first() {
        let block = |ord, start, end| Block {
            ord,
            kind: BlockKind::Paragraph,
            range: ByteRange::new(start, end),
            text: String::new(),
            heading_path: Vec::new(),
            block_ref: None,
        };
        let blocks = [block(0, 0, 40), block(1, 2, 20), block(2, 2, 20)];
        let mut open = Enclosing::new(&blocks, |block: &Block| block.range);
        let ord = |found: Option<&Block>| found.map(|block| block.ord);
        assert_eq!(
            ord(open.outermost_of_smallest(ByteRange::new(3, 8))),
            Some(1)
        );
        assert_eq!(
            ord(open.outermost_of_smallest(ByteRange::new(9, 30))),
            Some(0)
        );
        assert_eq!(
            ord(open.outermost_of_smallest(ByteRange::new(38, 41))),
            None
        );
    }

    #[test]
    fn a_link_found_after_one_that_starts_later_still_gets_its_block() {
        // Markdown links are collected first, so the list of links is not in byte order.
        let parsed = parse("[[a]]\n\n[x](u)\n");
        let mut attached: Vec<(&str, Option<u32>)> = parsed
            .links
            .iter()
            .map(|link| (link.target.note.as_str(), link.block_ord))
            .collect();
        attached.sort_unstable();
        assert_eq!(attached, [("a", Some(0)), ("u", Some(1))]);
    }

    /// The search `attach_blocks` replaced: every block for every link.
    fn containing_block(blocks: &[Block], range: ByteRange) -> Option<u32> {
        blocks
            .iter()
            .filter(|block| block.range.contains(range))
            .min_by_key(|block| block.range.len())
            .map(|block| block.ord)
    }

    /// Blocks within `start..end`, a parent before its children: nested, side by
    /// side, sometimes of no length, sometimes with the very range of their parent.
    fn nest(
        start: usize,
        end: usize,
        depth: u8,
        next: &mut impl FnMut(usize) -> usize,
        ranges: &mut Vec<ByteRange>,
    ) {
        let mut from = start;
        while ranges.len() < 40 && from <= end && next(4) != 0 {
            let lo = from + next((end - from).min(3) + 1);
            let hi = lo + next(end - lo + 1);
            ranges.push(ByteRange::new(lo, hi));
            if next(5) == 0 {
                ranges.push(ByteRange::new(lo, hi));
            }
            if depth < 4 {
                nest(lo, hi, depth + 1, next, ranges);
            }
            from = hi;
        }
    }

    #[test]
    fn links_are_attached_as_a_search_of_every_block_would() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for _ in 0..3_000 {
            let mut ranges = Vec::new();
            nest(0, 60, 0, &mut next, &mut ranges);
            let blocks: Vec<Block> = ranges
                .iter()
                .enumerate()
                .map(|(ord, &range)| Block {
                    ord: ord as u32,
                    kind: BlockKind::Paragraph,
                    range,
                    text: String::new(),
                    heading_path: Vec::new(),
                    block_ref: None,
                })
                .collect();
            // In no order, and none of them empty, as no link is.
            let mut links: Vec<Link> = (0..30)
                .map(|_| {
                    let start = next(60);
                    Link {
                        kind: LinkKind::Wikilink,
                        target: LinkTarget {
                            note: String::new(),
                            heading: None,
                            block_ref: None,
                            alias: None,
                        },
                        range: ByteRange::new(start, start + 1 + next(8)),
                        block_ord: None,
                    }
                })
                .collect();
            attach_blocks(&blocks, &mut links);
            for link in &links {
                assert_eq!(
                    link.block_ord,
                    containing_block(&blocks, link.range),
                    "{:?} in {ranges:?}",
                    link.range
                );
            }
        }
    }

    fn field<'a>(parsed: &'a ParsedNote, key: &str) -> &'a Field {
        parsed
            .fields
            .iter()
            .find(|field| field.key == key)
            .unwrap_or_else(|| panic!("no field {key:?} among {:?}", parsed.fields))
    }

    #[test]
    fn a_wikilink_in_a_frontmatter_value_is_a_link() {
        // F-316. `owner:` is a scalar property and `attendees:` a block list;
        // both render as links in Obsidian and both appear in its backlinks, so
        // NFR-CMP-01 and FR-NAV-04 want them indexed. The block-list form matters
        // on its own: those lines are not fields today (the YAML subset skips
        // `-` items), so before this there was no trace of an attendee at all.
        let parsed = parse(
            "---\ntype: meeting\nowner: \"[[Juno Halvorsen]]\"\nattendees:\n  - \"[[Ada Lovelace]]\"\n  - \"[[Alan Turing]]\"\n---\n\n# Title\n\nBody with [[Body Link]].\n",
        );
        let mut targets: Vec<&str> = parsed
            .links
            .iter()
            .map(|l| l.target.note.as_str())
            .collect();
        targets.sort_unstable();
        assert_eq!(
            targets,
            vec!["Ada Lovelace", "Alan Turing", "Body Link", "Juno Halvorsen"],
            "every frontmatter wikilink is a link, alongside the body one"
        );

        // The ranges must be file-absolute, not relative to a frontmatter slice:
        // a link whose range is wrong is worse than one that is absent, because
        // P2's patcher trusts recorded ranges (C-04, ADR-0008).
        let src = "---\ntype: meeting\nowner: \"[[Juno Halvorsen]]\"\nattendees:\n  - \"[[Ada Lovelace]]\"\n  - \"[[Alan Turing]]\"\n---\n\n# Title\n\nBody with [[Body Link]].\n";
        let owner = parsed
            .links
            .iter()
            .find(|l| l.target.note == "Juno Halvorsen")
            .expect("the owner link");
        assert_eq!(
            &src[owner.range.start..owner.range.end],
            "[[Juno Halvorsen]]"
        );
    }

    #[test]
    fn a_hash_in_frontmatter_is_not_a_tag() {
        // `#` opens a comment in YAML, and frontmatter tags are declared with a
        // `tags:` key rather than `#tag`, so scanning frontmatter for tags would
        // invent links the file does not contain. The body's tag still counts.
        let parsed = parse(
            "---\ntitle: Note\n# a comment mentioning #notatag\n---\n\nBody #realtag here.\n",
        );
        let tags: Vec<&str> = parsed
            .links
            .iter()
            .filter(|l| l.kind == LinkKind::Tag)
            .map(|l| l.target.note.as_str())
            .collect();
        assert_eq!(tags, vec!["realtag"], "only the body tag is a tag");
    }

    #[test]
    fn frontmatter_supplies_title_and_type_and_fields() {
        let parsed = parse("---\ntitle: Serat\ntype: project\nstatus: active\n---\n\nBody.\n");
        assert_eq!(parsed.title.as_deref(), Some("Serat"));
        assert_eq!(parsed.note_type.as_deref(), Some("project"));
        assert_eq!(
            field(&parsed, "status").source,
            serat_core::FieldSource::Frontmatter
        );
    }

    #[test]
    fn title_falls_back_to_the_first_h1_then_the_filename() {
        let parsed = parse("# My Title\n\nBody.\n");
        assert_eq!(parsed.title.as_deref(), Some("My Title"));

        let parsed = parse("Just a paragraph, no heading.\n");
        assert_eq!(parsed.title.as_deref(), Some("note"));
    }

    #[test]
    fn headings_build_a_path_for_the_blocks_beneath_them() {
        let parsed = parse("# One\n## Two\nBody under Two.\n# Three\nBody under Three.\n");
        let body_under_two = parsed
            .blocks
            .iter()
            .find(|block| block.text == "Body under Two.")
            .expect("block");
        assert_eq!(body_under_two.heading_path, vec!["One", "Two"]);

        let body_under_three = parsed
            .blocks
            .iter()
            .find(|block| block.text == "Body under Three.")
            .expect("block");
        assert_eq!(body_under_three.heading_path, vec!["Three"]);
    }

    #[test]
    fn byte_ranges_point_at_the_blocks_own_bytes() {
        let source = "# Heading\n\nA paragraph.\n";
        let parsed = parse(source);
        let bytes = source.as_bytes();
        for block in &parsed.blocks {
            let slice = block.range.slice(bytes).expect("range in bounds");
            let text = String::from_utf8_lossy(slice);
            assert!(
                text.contains(block.text.trim()) || block.text.is_empty(),
                "block text {:?} not found in its own byte range {:?}",
                block.text,
                text
            );
        }
    }

    #[test]
    fn a_task_records_done_and_the_marker_character() {
        let parsed = parse("- [x] Ship it\n- [ ] Not yet\n");
        assert_eq!(parsed.tasks.len(), 2);
        assert!(parsed.tasks[0].done);
        assert_eq!(parsed.tasks[0].marker, 'x');
        assert!(!parsed.tasks[1].done);
        assert_eq!(parsed.tasks[1].marker, ' ');
    }

    #[test]
    fn a_task_marker_range_points_at_exactly_the_bracket_character() {
        let source = "- [x] Ship it\n";
        let parsed = CommonMarkParser::new()
            .parse(&VaultPath::new("note.md").expect("path"), source.as_bytes())
            .expect("parse");
        let task = &parsed.tasks[0];
        assert_eq!(
            task.marker_range.and_then(|at| at.slice(source.as_bytes())),
            Some(&b"x"[..])
        );
    }

    #[test]
    fn nested_list_items_get_increasing_depth_and_their_own_blocks() {
        let parsed = parse("- top\n  - nested\n    - double nested\n");
        let depths: Vec<u8> = parsed
            .blocks
            .iter()
            .filter_map(|block| match block.kind {
                BlockKind::ListItem { depth } => Some(depth),
                _ => None,
            })
            .collect();
        assert_eq!(depths, vec![0, 1, 2]);
    }

    #[test]
    fn a_nested_items_text_does_not_duplicate_into_its_parent() {
        let parsed = parse("- top\n  - nested\n");
        let top = parsed
            .blocks
            .iter()
            .find(|block| matches!(block.kind, BlockKind::ListItem { depth: 0 }))
            .expect("top item");
        assert_eq!(top.text, "top");
    }

    #[test]
    fn a_block_reference_is_split_from_the_paragraph_text() {
        let parsed = parse("This is a cited paragraph. ^cite1\n");
        let block = &parsed.blocks[0];
        assert_eq!(block.text, "This is a cited paragraph.");
        assert_eq!(block.block_ref.as_deref(), Some("cite1"));
    }

    #[test]
    fn a_code_block_keeps_its_literal_content_and_language() {
        let parsed = parse("```rust\nfn main() {}\n```\n");
        let block = &parsed.blocks[0];
        assert_eq!(
            block.kind,
            BlockKind::Code {
                language: Some("rust".to_owned())
            }
        );
        assert_eq!(block.text, "fn main() {}");
    }

    #[test]
    fn a_wikilink_and_a_tag_inside_the_body_are_found_and_attached_to_their_block() {
        let parsed = parse("See [[Other Note]] and #important.\n");
        assert_eq!(parsed.links.len(), 2);
        let wiki = parsed
            .links
            .iter()
            .find(|link| link.kind == LinkKind::Wikilink)
            .expect("wikilink");
        assert_eq!(wiki.target.note, "Other Note");
        assert_eq!(wiki.block_ord, Some(0));
    }

    #[test]
    fn a_wikilink_inside_a_fenced_code_block_is_not_extracted() {
        let parsed = parse("```\n[[not a link]]\n```\n");
        assert!(parsed.links.is_empty(), "{:?}", parsed.links);
    }

    /// Every tag and wikilink target `text` yields, in order (task #145).
    fn tags_and_links(text: &str) -> Vec<(LinkKind, String)> {
        parse(text)
            .links
            .into_iter()
            .map(|link| (link.kind, link.target.note))
            .collect()
    }

    #[test]
    fn a_tag_right_after_a_closing_backtick_is_still_a_tag() {
        // The span's range ends at the closing backtick, exclusive: `#b` follows it.
        assert_eq!(
            tags_and_links("`#a`#b\n"),
            vec![(LinkKind::Tag, "b".to_owned())]
        );
    }

    #[test]
    fn a_code_span_at_offset_zero_and_one_ending_at_eof_hold_no_tag() {
        assert!(tags_and_links("`#a` text\n").is_empty());
        assert!(
            tags_and_links("text `#a`").is_empty(),
            "no trailing newline"
        );
        assert!(tags_and_links("`#a`").is_empty(), "the whole file");
        assert!(
            tags_and_links("``#a ` b``\n").is_empty(),
            "a double-backtick span"
        );
    }

    #[test]
    fn an_unterminated_backtick_opens_no_span_so_the_tag_after_it_is_found() {
        assert_eq!(
            tags_and_links("a ` b #c\n"),
            vec![(LinkKind::Tag, "c".to_owned())]
        );
    }

    #[test]
    fn a_code_span_in_a_heading_a_quote_a_list_item_and_a_table_holds_no_tag() {
        for text in [
            "# h `#a`\n",
            "> q `#a`\n",
            "- i `#a`\n",
            "- [ ] t `#a`\n",
            "| h |\n|---|\n| `#a` |\n",
        ] {
            assert!(tags_and_links(text).is_empty(), "{text:?}");
        }
    }

    #[test]
    fn a_markdown_link_is_recorded_with_its_display_text_as_alias() {
        let parsed = parse("See [the docs](https://example.com/docs).\n");
        let link = &parsed.links[0];
        assert_eq!(link.kind, LinkKind::Markdown);
        assert_eq!(link.target.note, "https://example.com/docs");
        assert_eq!(link.target.alias.as_deref(), Some("the docs"));
    }

    #[test]
    fn an_inline_field_on_its_own_line_is_indexed_against_its_block() {
        let parsed = parse("status:: active\n");
        let f = field(&parsed, "status");
        assert_eq!(f.block_ord, Some(0));
    }

    #[test]
    fn a_dropped_construct_does_not_fail_the_whole_note() {
        // Footnotes have no BlockKind (module doc). The note must still index
        // everything around the dropped construct.
        let parsed = parse("Before.\n\n[^1]: A footnote definition.\n\nAfter.\n");
        let texts: Vec<&str> = parsed.blocks.iter().map(|b| b.text.as_str()).collect();
        assert!(texts.contains(&"Before."));
        assert!(texts.contains(&"After."));
    }

    /// Definitions hold one another, and the code inside is still one range and not
    /// one for every definition around it, which takes gigabytes (#409; NFR-REL-01).
    #[test]
    fn code_in_footnotes_that_hold_one_another_is_collected_once() {
        let text = format!("{}`a` `b`\n", "[^1]: ".repeat(99));
        let lines = LineIndex::new(text.as_bytes());
        assert_eq!(footnote_code(&text, text.as_bytes(), &lines).len(), 2);
    }
}
