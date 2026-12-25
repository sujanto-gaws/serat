//! PPTX slides: for each slide of the presentation's list, in its order, the title as
//! a level-1 heading and then one block of everything else, both located by the slide
//! (`s:n`, ADR-0024 Amendment 2 §2). Slides are counted from 1, hidden ones included.
//!
//! A slide's block is the text of its shapes in the order the part lists them, groups
//! included: paragraphs one to a line, table rows one to a line with cells tab-joined,
//! and after a blank line the text of its notes slide.
//!
//! Read: `ppt/presentation.xml` (or the part the package names), its relationships,
//! the slides it lists with their relationships and notes slides, and
//! `docProps/core.xml` for `Done::meta`. A hidden slide (`show="0"`) gives no text,
//! its notes included, and keeps its number. Not read: slides the presentation does
//! not list, masters and layouts, the slide number, date, header and footer
//! placeholders, charts, SmartArt (diagram parts), embedded objects, pictures and
//! other media, alternative text and comments. `page_count` is the number of slides
//! listed.
//!
//! The package and its XML are read by [`crate::ooxml`] under the caps of ADR-0024
//! Amendment 4 §4 and §5; the ceilings below set `truncated`. A change to any of them
//! needs a version bump.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::collections::HashMap;
use std::io::Cursor;

use ::zip::ZipArchive;
use quick_xml::events::BytesStart;

use crate::contract::{Block, BlockKind, FailureKind, Locator};
use crate::ooxml::{
    Archive, Node, OLE, PART_BYTES, Relationship, SIDE_PART_BYTES, main_part, metadata,
    relationships, tidy, value, walk, walk_within, zip_failure,
};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// Most slides read.
const SLIDES: usize = 10_000;

/// Most text of one slide: title, body and notes together.
const SLIDE_BYTES: usize = 1024 * 1024;

/// Most bytes all slides, their relationships and notes together may inflate to: a
/// presentation may name one part as many slides.
const SLIDES_BYTES: u64 = 4 * PART_BYTES;

/// Longest title carried in the body block's `heading_path`, as DOCX cuts its own.
const PATH_BYTES: usize = 256;

/// The longest start of `text` of at most `ceiling` bytes.
fn prefix(text: &str, ceiling: usize) -> &str {
    let mut end = text.len().min(ceiling);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What a slide's parts have given, under one room for text.
struct Text {
    title: String,
    body: String,
    notes: String,
    room: usize,
    cut: bool,
}

/// Append `more` to `to`, after `between` if there is something before it, as far as
/// `room` goes.
fn add(to: &mut String, between: char, more: &str, room: &mut usize, cut: &mut bool) {
    let separator = usize::from(!to.is_empty());
    let take = prefix(more, room.saturating_sub(separator));
    *cut |= take.len() < more.len();
    if take.is_empty() {
        return;
    }
    if separator > 0 {
        to.push(between);
    }
    to.push_str(take);
    *room -= separator + take.len();
}

/// What a shape's placeholder makes of its text.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Shape {
    #[default]
    Other,
    Title,
    /// A slide number, date, header or footer.
    Furniture,
}

/// One slide or notes part as it is read.
struct Part<'a> {
    text: &'a mut Text,
    notes: bool,
    hidden: bool,
    root: bool,
    /// Elements open inside one whose content is not read.
    skipped: usize,
    shape: Shape,
    in_text: bool,
    paragraph: Option<String>,
    tables: usize,
    cell: String,
    row: String,
    /// Cells ended in this row.
    cells: usize,
}

impl<'a> Part<'a> {
    fn new(text: &'a mut Text, notes: bool) -> Self {
        Self {
            text,
            notes,
            hidden: false,
            root: false,
            skipped: 0,
            shape: Shape::Other,
            in_text: false,
            paragraph: None,
            tables: 0,
            cell: String::new(),
            row: String::new(),
            cells: 0,
        }
    }

    fn open(&mut self, name: &[u8], start: &BytesStart<'_>) {
        if !self.root {
            self.root = true;
            self.hidden = !self.notes
                && value(start, b"show").is_some_and(|show| show == "0" || show == "false");
        }
        // A fallback repeats its choice.
        if self.skipped > 0 || name == b"Fallback" {
            self.skipped += 1;
            return;
        }
        match name {
            b"sp" | b"graphicFrame" => self.shape = Shape::Other,
            b"ph" => {
                self.shape = match value(start, b"type").as_deref() {
                    Some("title" | "ctrTitle") if !self.notes => Shape::Title,
                    Some("sldNum" | "dt" | "hdr" | "ftr") => Shape::Furniture,
                    _ => Shape::Other,
                };
            }
            b"p" => self.paragraph = Some(String::new()),
            b"t" => self.in_text = self.paragraph.is_some(),
            b"br" => self.push("\n"),
            b"tbl" => self.tables += 1,
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        if self.skipped > 0 {
            self.skipped -= 1;
            return;
        }
        match name {
            b"sp" | b"graphicFrame" => self.shape = Shape::Other,
            b"p" => self.end_paragraph(),
            b"t" => self.in_text = false,
            b"tc" if self.tables == 1 => self.end_cell(),
            b"tr" if self.tables == 1 => self.end_row(),
            b"tbl" => self.tables = self.tables.saturating_sub(1),
            _ => {}
        }
    }

    fn push(&mut self, more: &str) {
        if self.shape == Shape::Furniture {
            return;
        }
        let Some(paragraph) = &mut self.paragraph else {
            return;
        };
        // No more is gathered than the slide can still take.
        let take = prefix(more, self.text.room.saturating_sub(paragraph.len()));
        self.text.cut |= take.len() < more.len();
        paragraph.push_str(take);
    }

    fn end_paragraph(&mut self) {
        self.in_text = false;
        let Some(paragraph) = self.paragraph.take() else {
            return;
        };
        let text = tidy(&paragraph);
        if text.is_empty() {
            return;
        }
        let Text {
            title,
            body,
            notes,
            room,
            cut,
        } = &mut *self.text;
        if self.tables > 0 {
            // The room is taken when the cell joins its row.
            if !self.cell.is_empty() {
                self.cell.push(' ');
            }
            let fits = prefix(&text, room.saturating_sub(self.cell.len()));
            *cut |= fits.len() < text.len();
            self.cell.extend(fits.chars().map(|c| match c {
                '\n' | '\t' => ' ',
                c => c,
            }));
        } else if self.shape == Shape::Title {
            add(title, ' ', &text.replace('\n', " "), room, cut);
        } else {
            add(
                if self.notes { notes } else { body },
                '\n',
                &text,
                room,
                cut,
            );
        }
    }

    fn end_cell(&mut self) {
        let cell = std::mem::take(&mut self.cell);
        let separator = usize::from(self.cells > 0);
        self.cells += 1;
        if separator > self.text.room {
            self.text.cut = true;
            return;
        }
        if separator > 0 {
            self.row.push('\t');
        }
        let take = prefix(&cell, self.text.room - separator);
        self.text.cut |= take.len() < cell.len();
        self.row.push_str(take);
        self.text.room -= separator + take.len();
    }

    fn end_row(&mut self) {
        let row = std::mem::take(&mut self.row);
        self.cells = 0;
        // Trailing empty cells are left out.
        let row = row.trim_end_matches('\t');
        if row.trim().is_empty() {
            return;
        }
        let to = if self.notes {
            &mut self.text.notes
        } else {
            &mut self.text.body
        };
        // Its own bytes are taken already.
        if !to.is_empty() {
            to.push('\n');
            self.text.room = self.text.room.saturating_sub(1);
        }
        to.push_str(row);
    }

    /// What was open when the reading stopped.
    fn finish(&mut self) {
        self.end_paragraph();
        if self.tables > 0 {
            self.end_cell();
            self.end_row();
        }
    }
}

/// Read one slide or notes part into `text`. `None` if there is no such part;
/// otherwise whether it is hidden and whether it was cut.
fn part(
    archive: &mut Archive<'_>,
    path: &str,
    notes: bool,
    budget: &mut u64,
    text: &mut Text,
) -> Result<Option<(bool, bool)>, Failure> {
    let mut part = Part::new(text, notes);
    let cut = walk_within(archive, path, PART_BYTES, budget, |node| {
        match node {
            Node::Open(name, start) => part.open(name, start),
            Node::Close(name) => part.close(name),
            Node::Text(text) if part.in_text && part.skipped == 0 => part.push(text),
            Node::Text(_) => {}
        }
        // A hidden slide is known by its first element.
        !(part.hidden || part.text.cut && part.text.room == 0)
    })?;
    part.finish();
    Ok(cut.map(|cut| (part.hidden, cut)))
}

/// Emit `text` at `locator`, split if longer than a block may be. `false` once nothing
/// more will be taken.
fn emit(
    out: &mut Emitter,
    kind: BlockKind,
    slide: u32,
    mut text: &str,
    heading_path: &[String],
) -> bool {
    while !text.is_empty() {
        let (head, tail) = split_block(text);
        if !head.trim().is_empty()
            && !out.block(Block {
                kind,
                text: head.to_owned(),
                locator: Locator::Slide { slide },
                heading_path: heading_path.to_vec(),
                rows: Vec::new(),
            })
        {
            return false;
        }
        text = tail;
    }
    true
}

/// The `r:id` of a `sldId`, whose own `id` has no prefix.
fn relationship_id(start: &BytesStart<'_>) -> Option<String> {
    start
        .attributes()
        .map_while(Result::ok)
        .find(|a| a.key.prefix().is_some() && a.key.local_name().into_inner() == b"id")
        .and_then(|a| String::from_utf8(a.value.into_owned()).ok())
}

#[derive(Default)]
struct Presentation {
    /// Relationship ids, in the order of the slide list.
    slides: Vec<String>,
    /// How many it lists, those past [`SLIDES`] included.
    count: u32,
}

fn presentation(
    archive: &mut Archive<'_>,
    main: &str,
    out: &mut Emitter,
) -> Result<Presentation, Failure> {
    let mut found = Presentation::default();
    let mut root = false;
    let mut listed = false;
    let cut = walk(archive, main, SIDE_PART_BYTES, |node| {
        match node {
            Node::Open(b"presentation", _) => root = true,
            Node::Open(b"sldIdLst", _) => listed = true,
            Node::Close(b"sldIdLst") => listed = false,
            Node::Open(b"sldId", start) if listed => {
                found.count = found.count.saturating_add(1);
                if found.slides.len() < SLIDES {
                    found
                        .slides
                        .push(relationship_id(start).unwrap_or_default());
                } else {
                    out.truncate();
                }
            }
            _ => {}
        }
        true
    })?;
    if cut == Some(true) {
        out.truncate();
    }
    // No main part, or one that is a document's or a workbook's.
    if cut.is_none() || !(root || cut == Some(true)) {
        return Err(Failure(
            FailureKind::Unsupported,
            "not a PowerPoint presentation",
        ));
    }
    Ok(found)
}

/// Read a whole PPTX file.
///
/// # Errors
///
/// It is not a PPTX this reads: `Encrypted`, `Unsupported` or `Malformed`.
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    if input.starts_with(OLE) {
        return Err(Failure(
            FailureKind::Encrypted,
            "needs a password, or is an old PowerPoint file",
        ));
    }
    let mut archive = ZipArchive::new(Cursor::new(input)).map_err(|e| zip_failure(&e))?;
    let (main, cut) = main_part(&mut archive, "ppt/presentation.xml")?;
    if cut {
        out.truncate();
    }
    let deck = presentation(&mut archive, &main, out)?;
    let (related, cut) = relationships(&mut archive, &main, &mut { u64::MAX })?;
    if cut {
        out.truncate();
    }
    let by_id: HashMap<&str, &Relationship> = related.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut budget = SLIDES_BYTES;
    for (number, id) in (1u32..).zip(&deck.slides) {
        if budget == 0 {
            out.truncate();
            break;
        }
        let Some(slide) = by_id
            .get(id.as_str())
            .filter(|r| r.kind.ends_with("/slide"))
        else {
            out.truncate();
            continue;
        };
        let mut text = Text {
            title: String::new(),
            body: String::new(),
            notes: String::new(),
            room: SLIDE_BYTES,
            cut: false,
        };
        let Some((hidden, cut)) = part(&mut archive, &slide.path, false, &mut budget, &mut text)?
        else {
            out.truncate();
            continue;
        };
        if hidden {
            continue;
        }
        if cut {
            out.truncate();
        }
        let (own, cut) = relationships(&mut archive, &slide.path, &mut budget)?;
        if cut {
            out.truncate();
        }
        if let Some(notes) = own.iter().find(|r| r.kind.ends_with("/notesSlide")) {
            // Cut short, or named and not there.
            if part(&mut archive, &notes.path, true, &mut budget, &mut text)?
                .is_none_or(|(_, cut)| cut)
            {
                out.truncate();
            }
        }
        if text.cut {
            out.truncate();
        }
        if !text.notes.is_empty() {
            if !text.body.is_empty() {
                text.body.push_str("\n\n");
            }
            text.body.push_str(&text.notes);
        }
        let path: Vec<String> = Some(prefix(&text.title, PATH_BYTES).to_owned())
            .filter(|title| !title.is_empty())
            .into_iter()
            .collect();
        let level = BlockKind::Heading { level: 1 };
        if !emit(out, level, number, &text.title, &[])
            || !emit(out, BlockKind::Para, number, &text.body, &path)
        {
            break;
        }
    }
    Ok(Summary {
        page_count: Some(deck.count),
        needs_ocr: false,
        meta: metadata(&mut archive),
    })
}
