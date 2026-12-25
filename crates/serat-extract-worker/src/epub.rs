//! EPUB 2 and 3 text: the spine's items in its order, each located `sec:n` with `n`
//! its position in the spine from 1 (ADR-0024 Amendment 2 §2). An item that is not
//! read keeps its number, and `linear="no"` ones are read like any other.
//!
//! Each heading (`h1` to `h6`) is a `heading` block; the text up to the next one is a
//! `para` block under it, one paragraph to a line, table rows one to a line with cells
//! tab-joined. `heading_path` starts anew in each item. In an item with no heading it
//! is the item's `<title>`.
//!
//! A damaged item costs that item and not the book (Amendment 7 ruling 6): its text
//! before the damage is kept, `truncated` is set and the next one is read. A book that
//! gives no block because of its items is a failure.
//!
//! Read: `META-INF/container.xml`, the package document it names,
//! `META-INF/encryption.xml`, and the XHTML items of the spine. Not read: `head` but
//! for the title, `script`, `style`, `nav` elements (a navigation document in the spine
//! is read without them), ruby's `rt` and `rp`, soft hyphens, the NCX, `svg`, `math`, attributes such as `alt`, fonts, images, audio, and items
//! the spine does not list. An item that is encrypted, missing or not XHTML sets
//! `truncated`; nothing is ever decrypted.
//!
//! The zip and its XML are read by [`crate::ooxml`] under the caps of ADR-0024
//! Amendment 4 §4 and §5; the ceilings below set `truncated`. A change to any of them
//! needs a version bump.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use ::zip::ZipArchive;

use crate::contract::{Block, BlockKind, DocumentMeta, FailureKind, Locator};
use crate::ooxml::{
    Archive, Node, SIDE_PART_BYTES, date, resolve, value, walk, walk_xhtml, zip_failure,
};
use crate::pptx::{PATH_BYTES, prefix};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// Most spine items read.
const ITEMS: usize = 10_000;

/// Most bytes one XHTML item may inflate to.
const ITEM_BYTES: u64 = 4 * 1024 * 1024;

/// Most bytes all items together may inflate to: a spine may name one item many times.
const BOOK_BYTES: u64 = 64 * ITEM_BYTES;

/// Longest reference looked up, and so longest path of the package document. A
/// longer one names nothing.
const HREF_BYTES: usize = 4 * 1024;

const XHTML: &str = "application/xhtml+xml";

/// `%xx` escapes undone. Anything else stands for itself.
fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let hex = |i: usize| bytes.get(i).and_then(|&b| char::from(b).to_digit(16));
        if bytes[at] == b'%'
            && let (Some(high), Some(low)) = (hex(at + 1), hex(at + 2))
        {
            decoded.push((high * 16 + low) as u8);
            at += 3;
        } else {
            decoded.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The entry a URL reference in the package names, relative to `directory`. It is only
/// ever looked up, so one that climbs out of the archive or names another host finds
/// nothing of the machine's. `None` past [`HREF_BYTES`].
fn entry(directory: &str, href: &str) -> Option<String> {
    let path = href.split(['#', '?']).next().unwrap_or_default();
    (href.len() <= HREF_BYTES).then(|| resolve(directory, &percent_decoded(path)))
}

/// Where the package document is, as the container says.
fn package_path(archive: &mut Archive<'_>, out: &mut Emitter) -> Result<String, Failure> {
    let mut first = None;
    let mut typed = None;
    let cut = walk(archive, "META-INF/container.xml", SIDE_PART_BYTES, |node| {
        if let Node::Open(b"rootfile", start) = node
            && let Some(path) = value(start, b"full-path")
        {
            if value(start, b"media-type").as_deref() == Some("application/oebps-package+xml") {
                typed.get_or_insert(path);
            } else {
                first.get_or_insert(path);
            }
        }
        // To the end, so that a cut is seen.
        true
    })?;
    if cut == Some(true) {
        out.truncate();
    }
    typed
        .or(first)
        .and_then(|path| entry("", &path))
        .ok_or(Failure(FailureKind::Unsupported, "not an EPUB"))
}

/// The entries `META-INF/encryption.xml` lists, fonts that are only obfuscated among
/// them.
fn encrypted(archive: &mut Archive<'_>, out: &mut Emitter) -> Result<HashSet<String>, Failure> {
    let mut listed = HashSet::new();
    let cut = walk(
        archive,
        "META-INF/encryption.xml",
        SIDE_PART_BYTES,
        |node| {
            if let Node::Open(b"CipherReference", start) = node
                && let Some(uri) = value(start, b"URI")
                // Relative to the container's root.
                && let Some(name) = entry("", &uri)
            {
                listed.insert(name);
            }
            true
        },
    )?;
    if cut == Some(true) {
        out.truncate();
    }
    Ok(listed)
}

struct Item {
    /// As written; `None` past [`HREF_BYTES`]. It is resolved when the spine names
    /// it: a resolved name carries the package's directory, and there may be very many
    /// items.
    href: Option<String>,
    media_type: String,
}

#[derive(Default)]
struct Package {
    items: HashMap<String, Item>,
    /// The ids the spine names, in its order.
    spine: Vec<String>,
    meta: DocumentMeta,
}

/// A metadata element whose text is wanted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Creator,
    Date,
    Modified,
}

fn package(archive: &mut Archive<'_>, path: &str, out: &mut Emitter) -> Result<Package, Failure> {
    let mut found = Package::default();
    let mut root = false;
    let mut depth = 0usize;
    let mut section: Vec<u8> = Vec::new();
    let mut field = None;
    let mut text = String::new();
    // The first title and date, and every creator.
    let mut title = None;
    let mut creators: Vec<String> = Vec::new();
    let mut created = None;
    let mut modified = None;
    let cut = walk(archive, path, SIDE_PART_BYTES, |node| {
        match node {
            Node::Open(name, start) => {
                depth += 1;
                if depth == 1 {
                    root = name == b"package";
                } else if depth == 2 {
                    section = name.to_vec();
                }
                match (section.as_slice(), name) {
                    (b"metadata", b"title") => field = Some(Field::Title),
                    (b"metadata", b"creator") => field = Some(Field::Creator),
                    (b"metadata", b"date") => field = Some(Field::Date),
                    (b"metadata", b"meta")
                        if value(start, b"property").as_deref() == Some("dcterms:modified")
                            && value(start, b"refines").is_none() =>
                    {
                        field = Some(Field::Modified);
                    }
                    (b"manifest", b"item") => {
                        if let (Some(id), Some(href)) = (value(start, b"id"), value(start, b"href"))
                        {
                            let media_type = value(start, b"media-type").unwrap_or_default();
                            let href = Some(href).filter(|href| href.len() <= HREF_BYTES);
                            found.items.insert(id, Item { href, media_type });
                        }
                    }
                    (b"spine", b"itemref") => {
                        if found.spine.len() < ITEMS {
                            found.spine.push(value(start, b"idref").unwrap_or_default());
                        } else {
                            out.truncate();
                        }
                    }
                    _ => {}
                }
            }
            Node::Text(more) => {
                if field.is_some() {
                    text.push_str(more);
                }
            }
            Node::Close(_) => {
                if let Some(field) = field.take() {
                    let value = std::mem::take(&mut text);
                    if !value.trim().is_empty() {
                        match field {
                            Field::Title => title = title.take().or(Some(value)),
                            Field::Creator => creators.push(value),
                            Field::Date => created = created.take().or_else(|| date(&value)),
                            Field::Modified => modified = date(&value),
                        }
                    }
                }
                depth = depth.saturating_sub(1);
            }
        }
        true
    })?;
    if cut == Some(true) {
        out.truncate();
    }
    if cut.is_none() || !(root || cut == Some(true)) {
        return Err(Failure(FailureKind::Unsupported, "not an EPUB"));
    }
    found.meta = DocumentMeta {
        title: title.map(|t| t.replace('\u{ad}', "")),
        author: Some(creators.join("; ").replace('\u{ad}', "")),
        created,
        modified,
    };
    Ok(found)
}

/// Whether an element starts a line of its own.
pub(crate) fn is_block(name: &[u8]) -> bool {
    matches!(
        name,
        b"address"
            | b"article"
            | b"aside"
            | b"blockquote"
            | b"body"
            | b"caption"
            | b"center"
            | b"dd"
            | b"details"
            | b"dialog"
            | b"div"
            | b"dl"
            | b"dt"
            | b"fieldset"
            | b"figcaption"
            | b"figure"
            | b"footer"
            | b"form"
            | b"header"
            | b"hgroup"
            | b"hr"
            | b"legend"
            | b"li"
            | b"main"
            | b"ol"
            | b"p"
            | b"pre"
            | b"section"
            | b"summary"
            | b"ul"
    )
}

fn heading_level(name: &[u8]) -> Option<u8> {
    match name {
        [b'h', level @ b'1'..=b'6'] => Some(level - b'0'),
        _ => None,
    }
}

/// Text under HTML's rule for white space: a run of it is one space, and none at
/// either end of a line.
#[derive(Default)]
struct Line {
    text: String,
    space: bool,
}

impl Line {
    fn push(&mut self, more: &str) {
        // A soft hyphen is where a word may break, and would break a search for it.
        for c in more.chars().filter(|&c| c != '\u{ad}') {
            if c.is_ascii_whitespace() || c.is_control() {
                self.space = true;
            } else {
                if self.space && !self.text.is_empty() && !self.text.ends_with('\n') {
                    self.text.push(' ');
                }
                self.space = false;
                self.text.push(c);
            }
        }
    }

    fn separate(&mut self) {
        self.space = true;
    }

    fn new_line(&mut self) {
        self.space = false;
        if !self.text.is_empty() {
            self.text.push('\n');
        }
    }

    fn take(&mut self) -> String {
        self.space = false;
        let mut text = std::mem::take(&mut self.text);
        text.truncate(text.trim_end().len());
        text
    }
}

/// A heading and its level, or a run of other text.
struct Segment {
    level: Option<u8>,
    text: String,
}

/// One content document as it is read.
#[derive(Default)]
pub(crate) struct Document {
    segments: Vec<Segment>,
    title: Line,
    line: Line,
    /// Elements open, to know the root from the rest.
    depth: usize,
    /// The root is `html`.
    html: bool,
    head: bool,
    body: bool,
    in_title: bool,
    /// Elements open inside one whose content is not read.
    skipped: usize,
    heading: Option<u8>,
    preformatted: usize,
    tables: usize,
    cells: usize,
    cell: String,
    row: Vec<String>,
}

impl Document {
    pub(crate) fn open(&mut self, name: &[u8]) {
        self.depth += 1;
        if self.skipped > 0
            || matches!(
                name,
                b"script" | b"style" | b"nav" | b"svg" | b"math" | b"rt" | b"rp"
            )
        {
            self.skipped += 1;
            return;
        }
        if self.depth == 1 {
            self.html = name == b"html";
        }
        match name {
            b"head" => self.head = true,
            b"title" => self.in_title = self.head,
            b"body" => self.body = self.html,
            b"br" if self.heading.is_some() => self.line.separate(),
            b"br" => self.line.new_line(),
            b"table" => {
                self.flush();
                self.tables += 1;
            }
            b"tr" if self.tables == 1 => self.end_row(),
            b"td" | b"th" => {
                self.flush();
                self.cells += 1;
            }
            _ => {
                if let Some(level) = heading_level(name)
                    && self.tables == 0
                    && self.heading.is_none()
                {
                    self.flush();
                    self.heading = Some(level);
                } else if is_block(name) || heading_level(name).is_some() {
                    self.preformatted += usize::from(name == b"pre");
                    self.boundary();
                }
            }
        }
    }

    pub(crate) fn close(&mut self, name: &[u8]) {
        self.depth = self.depth.saturating_sub(1);
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        match name {
            b"head" => self.head = false,
            b"title" => self.in_title = false,
            b"body" => {
                self.flush();
                self.body = false;
            }
            b"table" => {
                self.flush();
                if self.tables == 1 {
                    self.end_row();
                }
                self.tables = self.tables.saturating_sub(1);
            }
            b"tr" if self.tables == 1 => self.end_row(),
            b"td" | b"th" => {
                self.flush();
                self.cells = self.cells.saturating_sub(1);
                if self.tables == 1 && self.cells == 0 {
                    self.row.push(std::mem::take(&mut self.cell));
                }
            }
            _ => {
                if self.heading.is_some() && heading_level(name) == self.heading {
                    self.end_heading();
                } else if is_block(name) || heading_level(name).is_some() {
                    if name == b"pre" {
                        self.preformatted = self.preformatted.saturating_sub(1);
                    }
                    self.boundary();
                }
            }
        }
    }

    pub(crate) fn text(&mut self, text: &str) {
        if self.skipped > 0 {
        } else if self.in_title {
            self.title.push(text);
        } else if self.body {
            if self.preformatted > 0 && self.heading.is_none() {
                for (n, line) in text.split('\n').enumerate() {
                    if n > 0 {
                        self.line.new_line();
                    }
                    self.line.push(line);
                }
            } else {
                self.line.push(text);
            }
        }
    }

    /// The edge of a block element: a heading stays one line, a cell's text one cell.
    fn boundary(&mut self) {
        if self.heading.is_some() || self.cells > 0 {
            self.line.separate();
        } else {
            self.flush();
        }
    }

    /// Put what has gathered where it belongs.
    fn flush(&mut self) {
        if self.heading.is_some() {
            self.line.separate();
            return;
        }
        let text = self.line.take();
        if text.is_empty() {
            return;
        }
        if self.tables > 0 && self.cells > 0 {
            if !self.cell.is_empty() {
                self.cell.push(' ');
            }
            self.cell.extend(text.chars().map(|c| match c {
                '\n' => ' ',
                c => c,
            }));
        } else {
            self.add(text);
        }
    }

    /// One more line of the run of text.
    fn add(&mut self, text: String) {
        match self.segments.last_mut() {
            Some(Segment {
                level: None,
                text: run,
            }) => {
                run.push('\n');
                run.push_str(&text);
            }
            _ => self.segments.push(Segment { level: None, text }),
        }
    }

    fn end_row(&mut self) {
        if !self.cell.is_empty() {
            self.row.push(std::mem::take(&mut self.cell));
        }
        let row = std::mem::take(&mut self.row).join("\t");
        // Trailing empty cells are left out.
        let row = row.trim_end_matches('\t');
        if !row.trim().is_empty() {
            self.add(row.to_owned());
        }
    }

    /// An empty heading is kept: it still ends the headings at its level and below.
    fn end_heading(&mut self) {
        let level = self.heading.take();
        let text = self.line.take();
        self.segments.push(Segment { level, text });
    }

    /// What was open when the reading stopped.
    pub(crate) fn finish(&mut self) {
        if self.heading.is_some() {
            self.end_heading();
        }
        self.flush();
        if self.tables > 0 {
            self.end_row();
        }
    }
}

/// Emit one item's blocks, its headings below those of `outer`. `false` once nothing
/// more will be taken.
pub(crate) fn emit(
    out: &mut Emitter,
    section: u32,
    mut document: Document,
    outer: &[String],
) -> bool {
    let title = document.title.take();
    let untitled = document.segments.iter().all(|s| s.level.is_none());
    let mut headings: Vec<(u8, String)> = Vec::new();
    for segment in &document.segments {
        let kind = match segment.level {
            Some(level) => {
                headings.retain(|(above, _)| *above < level);
                BlockKind::Heading { level }
            }
            None => BlockKind::Para,
        };
        let mut path = outer.to_vec();
        if untitled && !title.is_empty() {
            path.push(prefix(&title, PATH_BYTES).to_owned());
        } else {
            path.extend(headings.iter().map(|(_, text)| text.clone()));
        }
        let mut text = segment.text.as_str();
        while !text.is_empty() {
            let (head, tail) = split_block(text);
            if !head.trim().is_empty()
                && !out.block(Block {
                    kind,
                    text: head.to_owned(),
                    locator: Locator::Section { section },
                    heading_path: path.clone(),
                    rows: Vec::new(),
                })
            {
                return false;
            }
            text = tail;
        }
        if let Some(level) = segment.level
            && !segment.text.is_empty()
        {
            headings.push((level, prefix(&segment.text, PATH_BYTES).to_owned()));
        }
    }
    true
}

/// Read a whole EPUB file.
///
/// # Errors
///
/// It is not an EPUB this reads: `Encrypted`, `Unsupported` or `Malformed`. Or no item
/// of it gives a block and one of them is encrypted or damaged.
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    let mut archive = ZipArchive::new(Cursor::new(input)).map_err(|e| zip_failure(&e))?;
    let path = package_path(&mut archive, out)?;
    let encrypted = encrypted(&mut archive, out)?;
    if encrypted.contains(&path) {
        return Err(Failure(FailureKind::Encrypted, "the package is encrypted"));
    }
    let book = package(&mut archive, &path, out)?;
    let directory = &path[..path.rfind('/').map_or(0, |at| at + 1)];
    let mut budget = BOOK_BYTES;
    // What becomes of a book that gives nothing.
    let mut locked = false;
    let mut damage = None;
    for (section, id) in (1u32..).zip(&book.spine) {
        let Some(item) = book.items.get(id) else {
            out.truncate();
            continue;
        };
        let Some(name) = item.href.as_ref().and_then(|href| entry(directory, href)) else {
            out.truncate();
            continue;
        };
        let listed = encrypted.contains(&name);
        locked |= listed;
        if item.media_type != XHTML || listed {
            out.truncate();
            continue;
        }
        if budget == 0 {
            out.truncate();
            break;
        }
        let mut document = Document::default();
        let read = walk_xhtml(&mut archive, &name, ITEM_BYTES, &mut budget, |node| {
            match node {
                Node::Open(name, _) => document.open(name),
                Node::Close(name) => document.close(name),
                Node::Text(text) => document.text(text),
            }
            true
        });
        match read {
            // Cut, not there, or not a web page at all.
            Ok(cut) => {
                if cut != Some(false) || !document.html {
                    out.truncate();
                }
            }
            // Damaged: what came before is kept.
            Err(failure) => {
                out.truncate();
                locked |= failure.0 == FailureKind::Encrypted;
                damage.get_or_insert(failure);
            }
        }
        document.finish();
        if !emit(out, section, document, &[]) {
            break;
        }
    }
    if out.blocks() == 0 {
        if locked {
            return Err(Failure(FailureKind::Encrypted, "no item can be read"));
        }
        if let Some(failure) = damage {
            return Err(failure);
        }
    }
    Ok(Summary {
        page_count: None,
        needs_ocr: false,
        meta: book.meta,
    })
}
