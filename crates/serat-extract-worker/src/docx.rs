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
//! The package and its XML are read by [`crate::ooxml`]; past a part's cap the result
//! says so (`truncated`). Only the parts named above are opened, so an archive inside
//! the archive is never entered.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::collections::HashMap;
use std::io::Cursor;

use ::zip::ZipArchive;
use quick_xml::events::BytesStart;

use crate::contract::{
    Block, BlockKind, FailureKind, Locator, MAX_BLOCK_TEXT_BYTES, MAX_ROWS_PER_BLOCK,
};
use crate::ooxml::{
    Archive, DOCTYPE, Node, OLE, PART_BYTES, SIDE_PART_BYTES, attribute, main_part, metadata, walk,
    zip_failure,
};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// Most paragraphs in one block, as many as a sheet block has rows.
const PARAS_PER_BLOCK: usize = MAX_ROWS_PER_BLOCK;

/// Longest entry of a `heading_path`: it is repeated on every block of its section.
const PATH_BYTES: usize = 256;

/// Most styles kept, and how far `basedOn` is followed.
const STYLES: usize = 16 * 1024;
const BASED_ON: usize = 16;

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
    let (main, rels_cut) = main_part(&mut archive, "word/document.xml")?;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
