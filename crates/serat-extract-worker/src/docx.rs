//! DOCX text: headings, windows of paragraphs and runs of table rows, located by the
//! section they are in (`sec:n`, ADR-0024 Amendment 2 §2). Section n begins at the nth
//! heading paragraph of the body and 0 is what comes before the first. A heading is a
//! paragraph with an outline level, its own or its style's; one inside a table or a
//! text box is text of that table or box and begins no section.
//!
//! Read: `word/document.xml` (or the part the package names as its main document), the
//! styles beside it for heading levels, and `docProps/core.xml` for `Done::meta`. Not
//! read: images and embedded objects, headers, footers, footnotes, comments, list
//! numbers, deleted and moved-away text, and field codes.
//!
//! A part is inflated as it is parsed, and no further than [`PART_BYTES`]; past that the
//! result says so (`truncated`). A package has no document type declaration (OPC
//! forbids one), so one is `Malformed`, and no entity but XML's own five and character
//! references is ever expanded. Only the parts named above are opened, so an archive
//! inside the archive is never entered.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek};

use ::zip::ZipArchive;
use ::zip::result::ZipError;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::contract::{
    Block, BlockKind, DocumentMeta, FailureKind, Locator, MAX_BLOCK_TEXT_BYTES, MAX_ROWS_PER_BLOCK,
    is_date,
};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// Most bytes the main document may inflate to. It is parsed as it inflates, so this
/// bounds time and the longest single piece of XML. A change needs a version bump.
const PART_BYTES: u64 = 64 * 1024 * 1024;

/// The same for the styles, the relationships and the core properties.
const SIDE_PART_BYTES: u64 = 4 * 1024 * 1024;

/// Deepest XML nesting read; a real document nests a few tens.
const DEPTH: usize = 256;

/// Most paragraphs in one block, as many as a sheet block has rows.
const PARAS_PER_BLOCK: usize = MAX_ROWS_PER_BLOCK;

/// Longest entry of a `heading_path`: it is repeated on every block of its section.
const PATH_BYTES: usize = 256;

/// Most styles kept, and how far `basedOn` is followed.
const STYLES: usize = 16 * 1024;
const BASED_ON: usize = 16;

/// Most bytes of one metadata field that are kept. Far over every ceiling.
const META_BYTES: usize = 64 * 1024;

/// The start of an OLE compound file, which is what a password-protected DOCX is.
const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

const DOCTYPE: Failure = Failure(FailureKind::Malformed, "a document type declaration");

const BROKEN_XML: Failure = Failure(FailureKind::Malformed, "not readable XML");

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

/// What of the XML a part's reader is told.
enum Node<'a> {
    /// An element's local name. An empty element is opened and closed.
    Open(&'a [u8], &'a BytesStart<'a>),
    Close(&'a [u8]),
    Text(&'a str),
}

/// At most `left` bytes of `inner`, noting whether there was more.
struct Capped<R> {
    inner: R,
    left: u64,
    cut: bool,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            self.cut = self.cut || self.inner.read(&mut [0])? > 0;
            return Ok(0);
        }
        let most = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buf[..most])?;
        self.left -= read as u64;
        Ok(read)
    }
}

/// Parse one XML part, at most `cap` bytes of it, telling `on` of each node until it
/// says to stop. `true` if the part was longer than `cap`. `None` if there is no such
/// part.
fn walk<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    cap: u64,
    mut on: impl FnMut(Node<'_>) -> bool,
) -> Result<Option<bool>, Failure> {
    let part = match archive.by_name(name) {
        Ok(part) => part,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_failure(&e)),
    };
    let capped = Capped {
        inner: part,
        left: cap,
        cut: false,
    };
    let mut part = BufReader::new(capped);
    // OOXML allows UTF-16, which is not read.
    let start = part.fill_buf().map_err(|_| BROKEN_XML)?;
    if start.starts_with(b"\xff\xfe") || start.starts_with(b"\xfe\xff") {
        return Err(Failure(FailureKind::Unsupported, "UTF-16 is not read"));
    }
    let mut xml = Reader::from_reader(part);
    xml.config_mut().expand_empty_elements = true;
    let mut buf = Vec::new();
    let mut depth = 0usize;
    loop {
        buf.clear();
        let event = match xml.read_event_into(&mut buf) {
            Ok(event) => event,
            // The cap can fall inside a tag.
            Err(_) if xml.get_ref().get_ref().cut => return Ok(Some(true)),
            Err(_) => return Err(BROKEN_XML),
        };
        let go = match event {
            Event::Start(start) => {
                depth += 1;
                if depth > DEPTH {
                    return Err(Failure(FailureKind::Malformed, "XML nested too deeply"));
                }
                on(Node::Open(start.local_name().into_inner(), &start))
            }
            Event::End(end) => {
                depth = depth.checked_sub(1).ok_or(BROKEN_XML)?;
                on(Node::Close(end.local_name().into_inner()))
            }
            Event::Text(text) => on(Node::Text(&text.xml10_content().map_err(|_| BROKEN_XML)?)),
            Event::CData(text) => on(Node::Text(&text.xml10_content().map_err(|_| BROKEN_XML)?)),
            Event::GeneralRef(entity) => {
                let c = match entity.resolve_char_ref().map_err(|_| BROKEN_XML)? {
                    Some(c) => c,
                    None => match &*entity.decode().map_err(|_| BROKEN_XML)? {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "apos" => '\'',
                        "quot" => '"',
                        _ => return Err(Failure(FailureKind::Malformed, "an undeclared entity")),
                    },
                };
                on(Node::Text(c.encode_utf8(&mut [0; 4])))
            }
            Event::DocType(_) => return Err(DOCTYPE),
            Event::Eof => {
                let cut = xml.get_ref().get_ref().cut;
                // A part that stops with elements open was cut short.
                if depth > 0 && !cut {
                    return Err(BROKEN_XML);
                }
                return Ok(Some(cut));
            }
            _ => true,
        };
        if !go {
            return Ok(Some(false));
        }
    }
}

fn zip_failure(error: &ZipError) -> Failure {
    match error {
        ZipError::UnsupportedArchive(what) if *what == ZipError::PASSWORD_REQUIRED => {
            Failure(FailureKind::Encrypted, "needs a password")
        }
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            Failure(FailureKind::Unsupported, "a kind of zip that is not read")
        }
        _ => Failure(FailureKind::Malformed, "not a readable zip"),
    }
}

/// The attribute with this local name, as it is written.
fn attribute(start: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    start
        .attributes()
        .map_while(Result::ok)
        .find(|a| a.key.local_name().into_inner() == name)
        .and_then(|a| String::from_utf8(a.value.into_owned()).ok())
}

/// The package's main document: the target of its `officeDocument` relationship, or
/// where Word puts it; and whether the relationships were past their cap, so that the
/// name may have been missed.
fn main_part(archive: &mut Archive<'_>) -> Result<(String, bool), Failure> {
    let mut target = None;
    let cut = walk(archive, "_rels/.rels", SIDE_PART_BYTES, |node| {
        if let Node::Open(b"Relationship", start) = node
            && attribute(start, b"Type").is_some_and(|t| t.ends_with("/officeDocument"))
        {
            target = attribute(start, b"Target");
        }
        target.is_none()
    })? == Some(true);
    let Some(target) = target else {
        return Ok(("word/document.xml".to_owned(), cut));
    };
    // Relative to the package's root, however that is written.
    let mut path = target.as_str();
    while let Some(rest) = path.strip_prefix('/').or_else(|| path.strip_prefix("./")) {
        path = rest;
    }
    Ok((path.to_owned(), cut))
}

/// An outline level as the file writes it (0 to 8) as a heading level (1 to 6). 9 is
/// body text.
fn outline(value: &str) -> Option<Option<u8>> {
    let level: u8 = value.parse().ok()?;
    Some((level < 9).then(|| (level + 1).min(6)))
}

/// `heading 1`, `Heading1` and the like.
fn named_heading(name: &str) -> Option<u8> {
    let rest = name
        .get(..7)?
        .eq_ignore_ascii_case("heading")
        .then(|| name[7..].trim())?;
    let level: u8 = rest.parse().ok()?;
    (1..=9).contains(&level).then(|| level.min(6))
}

#[derive(Default)]
struct Style {
    based_on: Option<String>,
    /// What the style itself says: a heading level, or that it is body text.
    own: Option<Option<u8>>,
    named: Option<u8>,
}

/// The paragraph styles, by id.
#[derive(Default)]
struct Styles(HashMap<String, Style>);

impl Styles {
    /// The styles beside the main document, none if it has none, and whether some
    /// could not be had: the part is past its cap or holds more than [`STYLES`], or it
    /// cannot be read at all. A heading may then be taken for a paragraph.
    fn read(archive: &mut Archive<'_>, main: &str) -> Result<(Self, bool), Failure> {
        let directory = main.rfind('/').map_or("", |at| &main[..=at]);
        let mut styles = Self::default();
        let mut current: Option<(String, Style)> = None;
        let mut over = false;
        let read = walk(
            archive,
            &format!("{directory}styles.xml"),
            SIDE_PART_BYTES,
            |node| {
                match node {
                    Node::Open(b"style", start) => {
                        current = attribute(start, b"styleId").map(|id| (id, Style::default()));
                    }
                    Node::Open(name, start) => {
                        if let Some((_, style)) = &mut current {
                            let value = || attribute(start, b"val");
                            match name {
                                b"basedOn" => style.based_on = value(),
                                b"name" => style.named = value().and_then(|v| named_heading(&v)),
                                b"outlineLvl" => style.own = value().and_then(|v| outline(&v)),
                                _ => {}
                            }
                        }
                    }
                    Node::Close(b"style") => {
                        if let Some((id, style)) = current.take() {
                            over = styles.0.len() == STYLES;
                            if !over {
                                styles.0.insert(id, style);
                            }
                        }
                    }
                    _ => {}
                }
                !over
            },
        );
        match read {
            Ok(cut) => Ok((styles, over || cut == Some(true))),
            Err(failure)
                if failure != DOCTYPE
                    && matches!(failure.0, FailureKind::Malformed | FailureKind::Unsupported) =>
            {
                Ok((Self::default(), true))
            }
            Err(failure) => Err(failure),
        }
    }

    /// The heading level of a paragraph of this style.
    fn level(&self, id: &str) -> Option<u8> {
        let mut next = id;
        for _ in 0..BASED_ON {
            let Some(style) = self.0.get(next) else {
                // A style the package does not define is known by its id alone.
                return named_heading(next);
            };
            if let Some(own) = style.own {
                return own;
            }
            if style.named.is_some() {
                return style.named;
            }
            next = style.based_on.as_deref()?;
        }
        None
    }
}

/// `text` with no control character but line breaks and tabs, and no white space
/// around it.
fn tidy(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// Lines gathered for one block: paragraphs, or table rows.
#[derive(Default)]
struct Window {
    text: String,
    lines: usize,
}

/// A paragraph being read; a text box puts one inside another.
#[derive(Default)]
struct Paragraph {
    text: String,
    style: Option<String>,
    level: Option<Option<u8>>,
}

/// The main document as it is read.
struct Body<'a> {
    styles: Styles,
    out: &'a mut Emitter,
    /// Elements open inside one whose content is not read.
    skipped: usize,
    paragraphs: Vec<Paragraph>,
    /// Inside `pPr` and `t`.
    in_properties: bool,
    /// Runs open: a text box puts runs inside a run.
    runs: usize,
    in_text: bool,
    text_boxes: usize,
    tables: usize,
    cell: String,
    row: Vec<String>,
    /// Text bytes in `row`.
    row_bytes: usize,
    window: Window,
    section: u32,
    headings: Vec<(u8, String)>,
    /// The emitter takes nothing more.
    full: bool,
}

impl Body<'_> {
    fn emit(&mut self, kind: BlockKind, mut text: &str) {
        let locator = Locator::Section {
            section: self.section,
        };
        let above = match kind {
            BlockKind::Heading { level } => level,
            _ => u8::MAX,
        };
        let heading_path: Vec<String> = self
            .headings
            .iter()
            .filter(|(level, _)| *level < above)
            .map(|(_, text)| text.clone())
            .collect();
        while !text.is_empty() && !self.full {
            let (head, tail) = split_block(text);
            if !head.trim().is_empty() {
                self.full = !self.out.block(Block {
                    kind,
                    text: head.to_owned(),
                    locator: locator.clone(),
                    heading_path: heading_path.clone(),
                    rows: Vec::new(),
                });
            }
            text = tail;
        }
    }

    /// Emit what is gathered: rows inside a table, paragraphs outside.
    fn flush(&mut self, kind: BlockKind) {
        let window = std::mem::take(&mut self.window);
        if !window.text.is_empty() {
            self.emit(kind, &window.text);
        }
    }

    /// Add a line to the window of `kind`, emitting it first if it is full.
    fn line(&mut self, kind: BlockKind, line: &str) {
        if self.window.lines == PARAS_PER_BLOCK
            || self.window.text.len() + 1 + line.len() > MAX_BLOCK_TEXT_BYTES
        {
            self.flush(kind);
        }
        if !self.window.text.is_empty() {
            self.window.text.push('\n');
        }
        self.window.text.push_str(line);
        self.window.lines += 1;
    }

    fn paragraph(&mut self, paragraph: Paragraph) {
        let text = tidy(&paragraph.text);
        if self.tables > 0 {
            if !text.is_empty() {
                if !self.cell.is_empty() {
                    self.cell.push(' ');
                }
                self.cell.extend(text.chars().map(|c| match c {
                    '\n' | '\t' => ' ',
                    c => c,
                }));
            }
            return;
        }
        let level = if self.text_boxes > 0 {
            None
        } else {
            paragraph.level.unwrap_or_else(|| {
                paragraph
                    .style
                    .as_deref()
                    .and_then(|id| self.styles.level(id))
            })
        };
        let Some(level) = level else {
            if !text.is_empty() {
                self.line(BlockKind::Para, &text);
            }
            return;
        };
        self.flush(BlockKind::Para);
        // A heading with no text is counted too.
        self.section = self.section.saturating_add(1);
        self.headings.retain(|(above, _)| *above < level);
        self.emit(BlockKind::Heading { level }, &text);
        if !text.is_empty() {
            let mut end = text.len().min(PATH_BYTES);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            self.headings.push((level, text[..end].to_owned()));
        }
    }

    fn open(&mut self, name: &[u8], start: &BytesStart<'_>) {
        // A fallback repeats its choice; the old properties and the text that was
        // moved away are history.
        if self.skipped > 0 || matches!(name, b"Fallback" | b"pPrChange" | b"del" | b"moveFrom") {
            self.skipped += 1;
            return;
        }
        match name {
            b"p" => self.paragraphs.push(Paragraph::default()),
            b"pPr" => self.in_properties = true,
            b"pStyle" | b"outlineLvl" if self.in_properties => {
                if let Some(paragraph) = self.paragraphs.last_mut() {
                    let value = attribute(start, b"val");
                    if name == b"pStyle" {
                        paragraph.style = value;
                    } else {
                        paragraph.level = value.and_then(|v| outline(&v));
                    }
                }
            }
            b"r" => self.runs += 1,
            b"t" => self.in_text = true,
            // `tab` is also a tab stop in the properties, outside any run.
            b"tab" | b"ptab" if self.runs > 0 => self.push("\t"),
            b"br" | b"cr" if self.runs > 0 => self.push("\n"),
            b"noBreakHyphen" if self.runs > 0 => self.push("-"),
            b"txbxContent" => self.text_boxes += 1,
            b"tbl" => {
                if self.tables == 0 {
                    self.flush(BlockKind::Para);
                }
                self.tables += 1;
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        match name {
            b"p" => {
                if let Some(paragraph) = self.paragraphs.pop() {
                    self.paragraph(paragraph);
                }
            }
            b"pPr" => self.in_properties = false,
            b"r" => self.runs = self.runs.saturating_sub(1),
            b"t" => self.in_text = false,
            b"txbxContent" => self.text_boxes = self.text_boxes.saturating_sub(1),
            // A nested table is text of the cell it is in.
            b"tc" if self.tables == 1 => {
                self.row_bytes += self.cell.len();
                self.row.push(std::mem::take(&mut self.cell));
            }
            b"tr" if self.tables == 1 => {
                let mut row = std::mem::take(&mut self.row);
                self.row_bytes = 0;
                while row.last().is_some_and(String::is_empty) {
                    row.pop();
                }
                if !row.is_empty() {
                    self.line(BlockKind::Table, &row.join("\t"));
                }
            }
            b"tbl" => {
                self.tables = self.tables.saturating_sub(1);
                if self.tables == 0 {
                    self.flush(BlockKind::Table);
                }
            }
            _ => {}
        }
    }

    fn push(&mut self, text: &str) {
        let Some(paragraph) = self.paragraphs.last_mut() else {
            return;
        };
        // Nothing far past what can still be sent is gathered.
        if self.row_bytes + self.cell.len() + paragraph.text.len() > self.out.text_left() {
            self.full = true;
            self.out.truncate();
            return;
        }
        paragraph.text.push_str(text);
    }

    /// What was open when the reading stopped.
    fn finish(&mut self) {
        while let Some(paragraph) = self.paragraphs.pop() {
            self.paragraph(paragraph);
        }
        if self.tables == 0 {
            self.flush(BlockKind::Para);
            return;
        }
        self.row.push(std::mem::take(&mut self.cell));
        let row = self.row.join("\t");
        if !row.trim().is_empty() {
            self.line(BlockKind::Table, &row);
        }
        self.flush(BlockKind::Table);
    }
}

/// Read a whole DOCX file.
///
/// # Errors
///
/// It is not a DOCX this reads: `Encrypted`, `Unsupported` or `Malformed`.
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    if input.starts_with(OLE) {
        return Err(Failure(
            FailureKind::Encrypted,
            "needs a password, or is an old Word file",
        ));
    }
    let mut archive = ZipArchive::new(Cursor::new(input)).map_err(|e| zip_failure(&e))?;
    let (main, rels_cut) = main_part(&mut archive)?;
    let (styles, styles_cut) = Styles::read(&mut archive, &main)?;
    if rels_cut || styles_cut {
        out.truncate();
    }
    let mut body = Body {
        styles,
        out,
        skipped: 0,
        paragraphs: Vec::new(),
        in_properties: false,
        runs: 0,
        in_text: false,
        text_boxes: 0,
        tables: 0,
        cell: String::new(),
        row: Vec::new(),
        row_bytes: 0,
        window: Window::default(),
        section: 0,
        headings: Vec::new(),
        full: false,
    };
    let mut word = false;
    let cut = walk(&mut archive, &main, PART_BYTES, |node| {
        match node {
            Node::Open(name, start) => {
                word |= name == b"body";
                body.open(name, start);
            }
            Node::Close(name) => body.close(name),
            Node::Text(text) if body.in_text && body.skipped == 0 => body.push(text),
            Node::Text(_) => {}
        }
        !body.full
    })?;
    // No main document, or one that is a spreadsheet's or a presentation's.
    let Some(cut) = cut.filter(|&cut| word || cut) else {
        return Err(Failure(FailureKind::Unsupported, "not a Word document"));
    };
    body.finish();
    if cut {
        body.out.truncate();
    }
    Ok(Summary {
        page_count: None,
        needs_ocr: false,
        meta: metadata(&mut archive),
    })
}

/// A W3CDTF date as the contract's: with no offset it is the day alone, and fractions
/// of a second are dropped. `None` for less than a whole day.
fn date(text: &str) -> Option<String> {
    let text = text.trim();
    let whole = match text.split_once('.') {
        Some((start, rest)) => {
            let offset = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{start}{offset}")
        }
        None => text.to_owned(),
    };
    if is_date(&whole) {
        return Some(whole);
    }
    let day = text.get(..10)?;
    (text.as_bytes().get(10) == Some(&b'T') && is_date(day)).then(|| day.to_owned())
}

/// The core properties. What is missing or unreadable is left out.
fn metadata(archive: &mut Archive<'_>) -> DocumentMeta {
    let mut fields: [String; 4] = Default::default();
    let mut current = None;
    // A broken part keeps what was read before the break.
    let _ = walk(archive, "docProps/core.xml", SIDE_PART_BYTES, |node| {
        match node {
            Node::Open(name, _) => {
                let names: [&[u8]; 4] = [b"title", b"creator", b"created", b"modified"];
                current = names.iter().position(|&n| n == name);
                // Several authors are one line.
                if current == Some(1) && !fields[1].is_empty() {
                    fields[1].push_str("; ");
                }
            }
            Node::Close(_) => current = None,
            Node::Text(text) => {
                if let Some(at) = current
                    && fields[at].len() + text.len() <= META_BYTES
                {
                    fields[at].push_str(text);
                }
            }
        }
        true
    });
    let [title, author, created, modified] = fields;
    DocumentMeta {
        title: Some(title),
        author: Some(author),
        created: date(&created),
        modified: date(&modified),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_date_is_rfc_3339_or_nothing() {
        for (written, sent) in [
            ("2026-01-02T03:04:05Z", "2026-01-02T03:04:05Z"),
            (
                "2026-01-02T03:04:05.1234567+07:00",
                "2026-01-02T03:04:05+07:00",
            ),
            (" 2026-01-02 ", "2026-01-02"),
            ("2026-01-02T03:04:05", "2026-01-02"),
            ("2026-01-02T03:04Z", "2026-01-02"),
        ] {
            assert_eq!(date(written).as_deref(), Some(sent), "{written}");
        }
        for bad in ["", "2026", "2026-13-01", "2026-01-0é", "yesterday.5"] {
            assert_eq!(date(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_heading_is_an_outline_level_or_a_heading_style() {
        assert_eq!(named_heading("heading 1"), Some(1));
        assert_eq!(named_heading("Heading9"), Some(6));
        assert_eq!(named_heading("Headings"), None);
        assert_eq!(named_heading("héading 1"), None);
        assert_eq!(outline("0"), Some(Some(1)));
        assert_eq!(outline("9"), Some(None));
        let style = |based_on: Option<&str>, own, named| Style {
            based_on: based_on.map(str::to_owned),
            own,
            named,
        };
        let styles = Styles(HashMap::from([
            ("Judul1".to_owned(), style(None, Some(Some(1)), None)),
            ("Mine".to_owned(), style(Some("Judul1"), None, None)),
            ("Not".to_owned(), style(Some("Judul1"), Some(None), None)),
            ("Loop".to_owned(), style(Some("Loop"), None, None)),
        ]));
        assert_eq!(styles.level("Mine"), Some(1));
        assert_eq!(styles.level("Not"), None);
        assert_eq!(styles.level("Loop"), None);
        assert_eq!(styles.level("Heading2"), Some(2));
    }

    #[test]
    fn a_capped_reader_says_that_there_was_more() {
        for (cap, cut) in [(3, true), (6, false), (9, false)] {
            let mut capped = Capped {
                inner: &b"abcdef"[..],
                left: cap,
                cut: false,
            };
            let mut read = Vec::new();
            capped.read_to_end(&mut read).expect("read");
            assert_eq!(capped.cut, cut, "{cap}");
        }
    }
}
