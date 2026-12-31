//! XLSX cells: each sheet's rows in runs of at most 50, located by sheet and rectangle
//! (`Sales!A1:D50`, ADR-0024 Amendment 2 §2), from column A, empty rows and columns
//! counted. As with CSV, whether row 1 is a header is the reader's decision.
//!
//! A cell is what the file stores: a shared or inline string, a number as written, a
//! boolean, an error's text. A formula is never evaluated: its cached value is the cell,
//! and with none the cell is empty. A number whose format is a date is sent as ISO 8601,
//! one whose format is a time of day as `HH:MM:SS` text; no other format is applied.
//!
//! Read: the workbook (`xl/workbook.xml`, or the part the package names), its
//! relationships, the worksheets, the shared strings, the number formats and
//! `docProps/core.xml` for `Done::meta`. Hidden sheets are read like any other. Not
//! read: chart sheets, comments, headers, footers, defined names, pivot caches, images
//! and formulas. `page_count` is the number of sheets.
//!
//! A locator names a sheet by its name alone, so no two sheets are given the same one
//! (ADR-0024 Amendment 5, ruling 6).
//!
//! The package and its XML are read by [`crate::ooxml`] under the caps of ADR-0024
//! Amendment 4 §4 and §5; the ceilings below set `truncated`. A change to any of them
//! needs a version bump.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use ::zip::ZipArchive;
use quick_xml::events::BytesStart;

use crate::contract::{Cell, FailureKind, is_date};
use crate::grid::{Row, Window, cell_text};
use crate::ooxml::{
    Archive, DOCTYPE, Node, OLE, PART_BYTES, Relationship, SIDE_PART_BYTES, main_part, metadata,
    relationships, value, walk, walk_within, zip_failure,
};
use crate::worker::{Emitter, Failure, Summary};

/// Most sheets read.
const SHEETS: usize = 1024;

/// Excel's own last row and column; a cell past either is left out.
const LAST_ROW: u32 = 1_048_576;
const LAST_COL: u32 = 16_384;

/// Most shared strings kept. Their bytes are bounded by [`PART_BYTES`].
const STRINGS: usize = 1 << 20;

/// Most bytes of one cell: Excel allows 32,767 characters.
const CELL_BYTES: usize = 128 * 1024;

/// Most bytes of cell text in one row. One shared string may be referred to any number
/// of times.
const ROW_BYTES: usize = 1024 * 1024;

/// Most bytes all the sheets together may inflate to: a workbook may name one part as
/// many sheets.
const SHEETS_BYTES: u64 = 4 * PART_BYTES;

/// Most bytes of a sheet's name, which every block of the sheet repeats. Excel allows
/// 31 characters.
const NAME_BYTES: usize = 255;

/// Most cell formats kept.
const FORMATS: usize = 64 * 1024;

/// A cell's own copy of a shared string. Every one is made here, so that a test can
/// count them: a string may be referred to any number of times (NFR-SEC-03).
fn copy_shared(shared: &str) -> String {
    #[cfg(test)]
    tests::COPIED.with(|copied| copied.set(copied.get() + shared.len()));
    shared.to_owned()
}

/// `text` cut to at most `ceiling` bytes at a character boundary; whether it was.
fn cut_to(text: &mut String, ceiling: usize) -> bool {
    if text.len() <= ceiling {
        return false;
    }
    let mut end = ceiling;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

/// Add `more` to `text`, which is kept under [`CELL_BYTES`]; `false` if it was cut.
fn gather(text: &mut String, more: &str) -> bool {
    if text.len() > CELL_BYTES {
        return false;
    }
    text.push_str(more);
    !cut_to(text, CELL_BYTES)
}

/// OOXML writes a character XML cannot hold, a carriage return above all, as `_xHHHH_`.
fn unescape_ooxml(text: &str) -> Cow<'_, str> {
    if !text.contains("_x") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        out.push_str(&rest[..at]);
        let code = rest
            .get(at + 2..at + 7)
            .and_then(|tail| tail.strip_suffix('_'))
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| char::from_u32(u32::from_str_radix(hex, 16).ok()?));
        if let Some(c) = code {
            out.push(c);
            rest = &rest[at + 7..];
        } else {
            out.push('_');
            rest = &rest[at + 1..];
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// A string of the document as a cell holds it.
fn clean(text: &str) -> String {
    cell_text(unescape_ooxml(text).as_bytes(), &mut false)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Shows {
    #[default]
    Number,
    Date,
    Time,
}

/// Give every sheet of `sheets`, whose names are cleaned and cut, its own name: one
/// that an earlier sheet has gets `~2`, else `~3` and so on, the first that no sheet
/// of the workbook has, cut before the suffix to stay within [`NAME_BYTES`].
fn distinct_names(sheets: &mut [(String, String)]) {
    // The names the file gives: a made one must not take one from a later sheet.
    let written: HashSet<String> = sheets.iter().map(|(name, _)| name.clone()).collect();
    let mut taken = HashSet::with_capacity(sheets.len());
    for (name, _) in sheets {
        if taken.insert(name.clone()) {
            continue;
        }
        for n in 2_u32.. {
            let suffix = format!("~{n}");
            let mut made = name.clone();
            cut_to(&mut made, NAME_BYTES - suffix.len());
            made.push_str(&suffix);
            if !written.contains(&made) && taken.insert(made.clone()) {
                *name = made;
                break;
            }
        }
    }
}

/// What a built-in number format shows.
fn builtin(id: u32) -> Shows {
    match id {
        14..=17 | 22 => Shows::Date,
        18..=21 | 45..=47 => Shows::Time,
        _ => Shows::Number,
    }
}

/// What a format code shows: a date if it has a year, month or day, a time if it has
/// only hours or seconds. Literals, colours and conditions are not looked at.
fn custom(code: &str) -> Shows {
    let (mut day, mut month, mut time) = (false, false, false);
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c.to_ascii_lowercase() {
            '"' => {
                chars.find(|&c| c == '"');
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            // `[h]` is elapsed time; `[Red]` and `[$-409]` are not a day.
            '[' => {
                let inside: String = chars.by_ref().take_while(|&c| c != ']').collect();
                time |= !inside.is_empty() && inside.chars().all(|c| "hmsHMS".contains(c));
            }
            // The sections after the first are for negative numbers, zero and text.
            ';' => break,
            'y' | 'd' => day = true,
            'm' => month = true,
            'h' | 's' => time = true,
            _ => {}
        }
    }
    if day || (month && !time) {
        Shows::Date
    } else if time {
        Shows::Time
    } else {
        Shows::Number
    }
}

/// Whether the whole of `text` is an ISO 8601 date, or a date-time with or without a
/// fraction and an offset.
fn is_iso(text: &str) -> bool {
    let Some((day, time)) = text.split_once('T') else {
        return text.len() == 10 && is_date(text);
    };
    let zone = time.find(['Z', '+', '-']).unwrap_or(time.len());
    let (clock, zone) = time.split_at(zone);
    let clock = match clock.split_once('.') {
        Some((whole, part)) if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => {
            whole
        }
        Some(_) => return false,
        None => clock,
    };
    let zone = if zone.is_empty() { "Z" } else { zone };
    // The contract's check of a date-time, which wants an offset.
    day.len() == 10 && is_date(&format!("{day}T{clock}{zone}"))
}

/// Year, month and day of the day `days` after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`), for days from 1899 on.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// A serial number as the date or time its format shows; `None` where it is neither,
/// and stays a number. In the 1900 system day 60 is the 29 February 1900 that never was.
fn serial(number: f64, shows: Shows, from_1904: bool) -> Option<Cell> {
    if shows == Shows::Number || !(0.0..2_958_466.0).contains(&number) {
        return None;
    }
    let seconds = (number * 86_400.0).round() as i64;
    let (days, seconds) = (seconds / 86_400, seconds % 86_400);
    let clock = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if shows == Shows::Time {
        // A day or more is a length of time, or a date whose day is not shown.
        return (days == 0).then_some(Cell::Text(clock));
    }
    // Days from 1970-01-01 to day 0 of the system.
    let epoch = match (from_1904, days) {
        (true, _) => -24_107,
        (false, 0 | 60) => return None,
        (false, 1..60) => -25_568,
        (false, _) => -25_569,
    };
    let (year, month, day) = civil(epoch + days);
    if year > 9999 {
        return None;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    Some(Cell::Date(if seconds == 0 {
        date
    } else {
        format!("{date}T{clock}")
    }))
}

#[derive(Default)]
struct Workbook {
    /// Name and relationship id, in the workbook's order.
    sheets: Vec<(String, String)>,
    /// How many sheets it names, those past [`SHEETS`] included.
    count: u32,
    from_1904: bool,
}

/// The workbook part: its sheets and its date system.
fn workbook(archive: &mut Archive<'_>, main: &str, out: &mut Emitter) -> Result<Workbook, Failure> {
    let mut book = Workbook::default();
    let mut root = false;
    let cut = walk(archive, main, SIDE_PART_BYTES, |node| {
        if let Node::Open(name, start) = node {
            match name {
                b"workbook" => root = true,
                b"workbookPr" => {
                    book.from_1904 =
                        value(start, b"date1904").is_some_and(|v| v == "1" || v == "true");
                }
                b"sheet" => {
                    book.count = book.count.saturating_add(1);
                    if book.sheets.len() < SHEETS {
                        let mut name = clean(&value(start, b"name").unwrap_or_default())
                            .replace(['\n', '\t'], " ");
                        if cut_to(&mut name, NAME_BYTES) {
                            out.truncate();
                        }
                        if name.is_empty() {
                            name = format!("Sheet{}", book.count);
                        }
                        let id = value(start, b"id").unwrap_or_default();
                        book.sheets.push((name, id));
                    } else {
                        out.truncate();
                    }
                }
                _ => {}
            }
        }
        true
    })?;
    if cut == Some(true) {
        out.truncate();
    }
    distinct_names(&mut book.sheets);
    // No main part, or one that is a document's or a presentation's.
    if cut.is_none() || !(root || cut == Some(true)) {
        return Err(Failure(FailureKind::Unsupported, "not an Excel workbook"));
    }
    Ok(book)
}

/// The shared strings, end to end.
#[derive(Default)]
struct Strings {
    text: String,
    ends: Vec<usize>,
}

impl Strings {
    fn get(&self, at: usize) -> Option<&str> {
        let end = *self.ends.get(at)?;
        let start = at.checked_sub(1).map_or(0, |before| self.ends[before]);
        Some(&self.text[start..end])
    }

    fn read(archive: &mut Archive<'_>, path: &str, out: &mut Emitter) -> Result<Self, Failure> {
        let mut strings = Self::default();
        let mut item = String::new();
        let (mut in_text, mut phonetic) = (false, false);
        let cut = walk(archive, path, PART_BYTES, |node| {
            match node {
                Node::Open(b"si", _) => item.clear(),
                Node::Open(b"rPh", _) => phonetic = true,
                Node::Open(b"t", _) => in_text = !phonetic,
                Node::Close(b"rPh") => phonetic = false,
                Node::Close(b"t") => in_text = false,
                Node::Close(b"si") => {
                    if strings.ends.len() == STRINGS {
                        out.truncate();
                        return false;
                    }
                    // White space alone is an empty cell, and is kept as nothing,
                    // so that referring to it costs no copy.
                    let shared = clean(&item);
                    if !shared.trim().is_empty() {
                        strings.text.push_str(&shared);
                    }
                    strings.ends.push(strings.text.len());
                }
                Node::Text(text) if in_text => {
                    if !gather(&mut item, text) {
                        out.truncate();
                    }
                }
                _ => {}
            }
            true
        })?;
        // A reference to a string that was not had truncates where it is met.
        if cut == Some(true) {
            out.truncate();
        }
        Ok(strings)
    }
}

/// What each cell format (`s`) shows. Styles that cannot all be had leave dates as
/// numbers, and the result is `truncated`.
fn formats(
    archive: &mut Archive<'_>,
    path: &str,
    out: &mut Emitter,
) -> Result<Vec<Shows>, Failure> {
    let mut codes = HashMap::new();
    let mut cells = Vec::new();
    // A `numFmt` elsewhere, in a conditional format's `dxf` above all, has ids of its
    // own and styles no cell.
    let (mut in_codes, mut in_cells, mut over) = (false, false, false);
    // A custom format was left out; the cell formats after it are still read.
    let mut codes_cut = false;
    let read = walk(archive, path, SIDE_PART_BYTES, |node| {
        match node {
            Node::Open(b"numFmts", _) => in_codes = true,
            Node::Close(b"numFmts") => in_codes = false,
            Node::Open(b"numFmt", start) if in_codes => {
                let id = value(start, b"numFmtId").and_then(|v| v.parse::<u32>().ok());
                if let (Some(id), Some(code)) = (id, value(start, b"formatCode")) {
                    if codes.len() < FORMATS || codes.contains_key(&id) {
                        codes.insert(id, custom(&code));
                    } else {
                        codes_cut = true;
                    }
                }
            }
            Node::Open(b"cellXfs", _) => in_cells = true,
            Node::Close(b"cellXfs") => in_cells = false,
            Node::Open(b"xf", start) if in_cells => {
                over = cells.len() == FORMATS;
                if !over {
                    let id = value(start, b"numFmtId").and_then(|v| v.parse::<u32>().ok());
                    cells.push(id.unwrap_or(0));
                }
            }
            _ => {}
        }
        !over
    });
    match read {
        // Named and not there, or not all of it.
        Ok(cut) => {
            if over || codes_cut || cut != Some(false) {
                out.truncate();
            }
        }
        Err(failure)
            if failure != DOCTYPE
                && matches!(failure.0, FailureKind::Malformed | FailureKind::Unsupported) =>
        {
            out.truncate();
        }
        Err(failure) => return Err(failure),
    }
    Ok(cells
        .into_iter()
        .map(|id| codes.get(&id).copied().unwrap_or_else(|| builtin(id)))
        .collect())
}

/// The column of a reference such as `AB12`, from 1.
fn column(reference: &str) -> Option<u32> {
    let letters = reference.bytes().take_while(u8::is_ascii_uppercase);
    let column = letters.fold(0u32, |column, b| {
        column
            .saturating_mul(26)
            .saturating_add(u32::from(b - b'A') + 1)
    });
    (column > 0).then_some(column)
}

/// A `c` element being read.
#[derive(Default)]
struct Open {
    column: u32,
    kind: String,
    format: usize,
    /// The text of `v`, or of an inline string.
    value: String,
}

/// One worksheet as it is read.
struct Sheet<'a> {
    strings: &'a Strings,
    formats: &'a [Shows],
    from_1904: bool,
    out: &'a mut Emitter,
    window: Window,
    in_data: bool,
    /// The row open, or the last one; 0 before the first.
    row: u32,
    /// No row is open, or its number is out of order or out of range: no cell is kept.
    dropped: bool,
    cells: Vec<(u32, Cell, String)>,
    /// Text bytes in `cells`.
    row_bytes: usize,
    /// The column of the last cell of the row.
    column: u32,
    cell: Option<Open>,
    in_value: bool,
    in_inline: bool,
    phonetic: bool,
    /// The emitter takes nothing more.
    full: bool,
}

impl Sheet<'_> {
    fn open(&mut self, name: &[u8], start: &BytesStart<'_>) {
        match name {
            b"sheetData" => self.in_data = true,
            b"row" if self.in_data => {
                self.end_row();
                let number = match value(start, b"r") {
                    Some(r) => r.parse().unwrap_or(0),
                    None => self.row.saturating_add(1),
                };
                self.dropped = number <= self.row || number > LAST_ROW;
                if self.dropped {
                    self.out.truncate();
                } else {
                    self.row = number;
                }
                self.column = 0;
            }
            b"c" if self.in_data => {
                let column = match value(start, b"r") {
                    Some(r) => column(&r).unwrap_or(u32::MAX),
                    None => self.column.saturating_add(1),
                };
                self.column = column;
                self.cell = Some(Open {
                    column,
                    kind: value(start, b"t").unwrap_or_default(),
                    format: value(start, b"s").and_then(|s| s.parse().ok()).unwrap_or(0),
                    value: String::new(),
                });
            }
            b"v" => self.in_value = true,
            b"is" => self.in_inline = true,
            b"rPh" => self.phonetic = true,
            b"t" if self.in_inline => self.in_value = !self.phonetic,
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        match name {
            b"sheetData" => {
                self.end_row();
                self.in_data = false;
            }
            b"row" => {
                self.end_row();
                // A cell outside a row has no row number.
                self.dropped = true;
            }
            b"c" => self.end_cell(),
            b"v" | b"t" => self.in_value = false,
            b"is" => self.in_inline = false,
            b"rPh" => self.phonetic = false,
            _ => {}
        }
    }

    fn text(&mut self, text: &str) {
        if self.in_value
            && let Some(cell) = &mut self.cell
            && !gather(&mut cell.value, text)
        {
            self.out.truncate();
        }
    }

    fn end_cell(&mut self) {
        let Some(open) = self.cell.take() else {
            return;
        };
        // No value: an empty cell, or a formula never calculated.
        if open.value.is_empty() {
            return;
        }
        if self.dropped {
            self.out.truncate();
            return;
        }
        // Before a string is copied for it.
        if open.column > LAST_COL || self.cells.len() == LAST_COL as usize {
            self.out.truncate();
            return;
        }
        let stored = open.value.as_str();
        let text = |text: String| Some((Cell::Text(text.clone()), text));
        // What the row can still take.
        let room = ROW_BYTES - self.row_bytes;
        let found = match open.kind.as_str() {
            "s" => {
                let shared = stored
                    .trim()
                    .parse()
                    .ok()
                    .and_then(|at| self.strings.get(at));
                if shared.is_none() {
                    self.out.truncate();
                }
                // Looked at before it is copied: a long string may be referred to
                // any number of times.
                if shared.is_some_and(|s| s.len() > room) {
                    self.out.truncate();
                    return;
                }
                shared.and_then(|s| text(copy_shared(s)))
            }
            "b" => match stored.trim() {
                "1" | "true" => Some((Cell::Bool(true), "TRUE".to_owned())),
                "0" | "false" => Some((Cell::Bool(false), "FALSE".to_owned())),
                _ => text(clean(stored)),
            },
            // ISO 8601 as written; anything else it holds is text.
            "d" if is_iso(stored.trim()) => {
                let date = stored.trim().to_owned();
                Some((Cell::Date(date.clone()), date))
            }
            "" | "n" => match stored.trim().parse::<f64>() {
                Ok(number) if number.is_finite() => {
                    let shows = self.formats.get(open.format).copied().unwrap_or_default();
                    Some(match serial(number, shows, self.from_1904) {
                        Some(Cell::Date(date)) => (Cell::Date(date.clone()), date),
                        Some(Cell::Text(time)) => (Cell::Text(time.clone()), time),
                        // As the file writes it.
                        _ => (Cell::Number(number), stored.trim().to_owned()),
                    })
                }
                _ => text(clean(stored)),
            },
            // `str`, `inlineStr`, `e`.
            _ => text(clean(stored)),
        };
        // A cell of white space alone is as good as empty, and costs no columns.
        let Some((cell, shown)) = found.filter(|(_, shown)| !shown.trim().is_empty()) else {
            return;
        };
        if shown.len() > room {
            self.out.truncate();
            return;
        }
        self.row_bytes += shown.len();
        self.cells.push((open.column, cell, shown));
    }

    /// Hand the row's cells to the window, in column order, the last of a column
    /// written twice winning. A cell still open was cut short, and is not kept: half
    /// an index names another string.
    fn end_row(&mut self) {
        self.cell = None;
        let mut cells = std::mem::take(&mut self.cells);
        self.row_bytes = 0;
        if cells.is_empty() || self.full {
            return;
        }
        // Stable, so the later of two stays later.
        cells.sort_by_key(|&(column, ..)| column);
        let width = cells.last().map_or(0, |&(column, ..)| column);
        let mut row = Row::default();
        let mut next = 1;
        let mut cells = cells.into_iter().peekable();
        while let Some((column, cell, shown)) = cells.next() {
            if cells.peek().is_some_and(|&(after, ..)| after == column) {
                continue;
            }
            for _ in next..column {
                row.push(Cell::Empty, "");
            }
            row.push(cell, &shown);
            next = column + 1;
        }
        self.full = !self.window.row(self.row, width, row, self.out);
    }

    /// What was open when the reading stopped.
    fn finish(&mut self) {
        self.end_row();
        if !self.full {
            self.full = !self.window.flush(self.out);
        }
    }
}

/// Read a whole XLSX file.
///
/// # Errors
///
/// It is not an XLSX this reads: `Encrypted`, `Unsupported` or `Malformed`.
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    if input.starts_with(OLE) {
        return Err(Failure(
            FailureKind::Encrypted,
            "needs a password, or is an old Excel file",
        ));
    }
    let mut archive = ZipArchive::new(Cursor::new(input)).map_err(|e| zip_failure(&e))?;
    let (main, cut) = main_part(&mut archive, "xl/workbook.xml")?;
    if cut {
        out.truncate();
    }
    // XLSB keeps the same package with binary parts.
    if main.ends_with(".bin") {
        return Err(Failure(FailureKind::Unsupported, "a binary workbook"));
    }
    let book = workbook(&mut archive, &main, out)?;
    let (related, cut) = relationships(&mut archive, &main, &mut { u64::MAX })?;
    if cut {
        out.truncate();
    }
    let of_kind = |kind: &str| {
        related
            .iter()
            .find(|r| r.kind.ends_with(kind))
            .map(|r| r.path.as_str())
    };
    let strings = match of_kind("/sharedStrings") {
        Some(path) => Strings::read(&mut archive, path, out)?,
        None => Strings::default(),
    };
    let formats = match of_kind("/styles") {
        Some(path) => formats(&mut archive, path, out)?,
        None => Vec::new(),
    };
    let by_id: HashMap<&str, &Relationship> = related.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut budget = SHEETS_BYTES;
    for (name, id) in &book.sheets {
        let Some(part) = by_id.get(id.as_str()) else {
            out.truncate();
            continue;
        };
        // A chart sheet has no cells.
        if !part.kind.ends_with("/worksheet") {
            continue;
        }
        let mut sheet = Sheet {
            strings: &strings,
            formats: &formats,
            from_1904: book.from_1904,
            out: &mut *out,
            window: Window::of_sheet(name),
            in_data: false,
            row: 0,
            dropped: true,
            cells: Vec::new(),
            row_bytes: 0,
            column: 0,
            cell: None,
            in_value: false,
            in_inline: false,
            phonetic: false,
            full: false,
        };
        let cut = walk_within(&mut archive, &part.path, PART_BYTES, &mut budget, |node| {
            match node {
                Node::Open(name, start) => sheet.open(name, start),
                Node::Close(name) => sheet.close(name),
                Node::Text(text) => sheet.text(text),
            }
            !sheet.full
        })?;
        sheet.finish();
        let full = sheet.full;
        // Cut short, or named and not there.
        if cut != Some(false) {
            out.truncate();
        }
        if full {
            break;
        }
    }
    Ok(Summary {
        page_count: Some(book.count),
        needs_ocr: false,
        meta: metadata(&mut archive),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Bytes [`copy_shared`] has copied on this thread.
        pub(super) static COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A long string referred to by every cell of a row is copied only as far as the
    /// row has room: otherwise the copies of one row are 2 GB here (NFR-SEC-03).
    #[test]
    fn a_shared_string_is_not_copied_for_every_cell_that_refers_to_it() {
        const CELLS: u32 = 16_000;
        let long = "a".repeat(CELL_BYTES);
        let strings = Strings {
            ends: vec![long.len()],
            text: long,
        };
        let mut out = Emitter::for_test();
        let mut sheet = Sheet {
            strings: &strings,
            formats: &[],
            from_1904: false,
            out: &mut out,
            window: Window::of_sheet("S"),
            in_data: true,
            row: 1,
            dropped: false,
            cells: Vec::new(),
            row_bytes: 0,
            column: 0,
            cell: None,
            in_value: false,
            in_inline: false,
            phonetic: false,
            full: false,
        };
        COPIED.set(0);
        for column in 1..=CELLS {
            sheet.cell = Some(Open {
                column,
                kind: "s".into(),
                format: 0,
                value: "0".to_owned(),
            });
            sheet.end_cell();
        }
        assert_eq!(COPIED.get(), ROW_BYTES);
    }

    fn named(names: &[&str]) -> Vec<String> {
        let mut sheets: Vec<(String, String)> = names
            .iter()
            .map(|name| ((*name).to_owned(), String::new()))
            .collect();
        distinct_names(&mut sheets);
        sheets.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn no_two_sheets_get_one_name() {
        assert_eq!(named(&["a", "b", "A"]), ["a", "b", "A"]);
        assert_eq!(named(&["a", "a", "a"]), ["a", "a~2", "a~3"]);
        // A sheet really called `a~2`, before or after the repeat, keeps its name.
        assert_eq!(named(&["a~2", "a", "a"]), ["a~2", "a", "a~3"]);
        assert_eq!(named(&["a", "a", "a~2"]), ["a", "a~3", "a~2"]);
        assert_eq!(named(&["a~2", "a~2"]), ["a~2", "a~2~2"]);

        let full = "x".repeat(NAME_BYTES);
        let stem = "x".repeat(NAME_BYTES - 2);
        assert_eq!(
            named(&[&full, &full, &full]),
            [full.clone(), format!("{stem}~2"), format!("{stem}~3")]
        );

        // 85 characters of three bytes: the suffix takes a whole character's room.
        let wide = "\u{20ac}".repeat(85);
        assert_eq!(wide.len(), NAME_BYTES);
        let made = &named(&[&wide, &wide])[1];
        assert_eq!(*made, format!("{}~2", "\u{20ac}".repeat(84)));

        // Every sheet read, all of one name: a longer number leaves less of it.
        let names = named(&vec![full.as_str(); SHEETS]);
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), SHEETS);
        assert!(names.iter().all(|name| name.len() <= NAME_BYTES));
        assert!(names[SHEETS - 1].ends_with(&format!("~{SHEETS}")));
    }

    #[test]
    fn a_format_shows_a_date_a_time_or_a_number() {
        for (code, shows) in [
            ("yyyy-mm-dd", Shows::Date),
            ("d/m/yy h:mm", Shows::Date),
            ("mmm yyyy", Shows::Date),
            ("mm", Shows::Date),
            ("[$-409]dd\\ mmmm;@", Shows::Date),
            ("hh:mm:ss", Shows::Time),
            ("[h]:mm", Shows::Time),
            ("[mm]", Shows::Time),
            ("mm:ss.0", Shows::Time),
            ("General", Shows::Number),
            ("#,##0.00;[Red]-#,##0.00", Shows::Number),
            ("0 \"days\"", Shows::Number),
            ("0\\d_d*y", Shows::Number),
            ("0.00E+00", Shows::Number),
        ] {
            assert_eq!(custom(code), shows, "{code}");
        }
        for id in [14, 15, 16, 17, 18, 19, 20, 21, 22, 45, 46, 47] {
            assert_ne!(builtin(id), Shows::Number, "{id}");
        }
        // The East Asian ids among them (ADR-0024 Amendment 5 §5).
        for id in [0, 1, 13, 23, 44, 48, 49]
            .into_iter()
            .chain(27..=36)
            .chain(50..=58)
        {
            assert_eq!(builtin(id), Shows::Number, "{id}");
        }
    }

    #[test]
    fn a_serial_number_is_the_date_excel_shows() {
        let date = |d: &str| Some(Cell::Date(d.to_owned()));
        for (number, from_1904, shown) in [
            (1.0, false, date("1900-01-01")),
            (59.0, false, date("1900-02-28")),
            (60.0, false, None),
            (61.0, false, date("1900-03-01")),
            (45_292.0, false, date("2024-01-01")),
            (45_351.5, false, date("2024-02-29T12:00:00")),
            (45_291.999_999_999, false, date("2024-01-01")),
            (2_958_465.0, false, date("9999-12-31")),
            (0.0, true, date("1904-01-01")),
            (43_830.0, true, date("2024-01-01")),
            (2_958_465.0, true, None),
            (0.0, false, None),
            (-1.0, false, None),
            (3e9, false, None),
        ] {
            assert_eq!(serial(number, Shows::Date, from_1904), shown, "{number}");
        }
        assert_eq!(
            serial(0.75, Shows::Time, false),
            Some(Cell::Text("18:00:00".to_owned()))
        );
        assert_eq!(serial(1.25, Shows::Time, false), None);
        // Under a day until it is rounded to a second.
        assert_eq!(serial(0.999_999, Shows::Time, false), None);
        assert_eq!(serial(45_292.0, Shows::Number, false), None);
    }

    #[test]
    fn an_iso_date_is_the_whole_value() {
        for good in [
            "2026-01-02",
            "2026-01-02T03:04:05",
            "2026-01-02T03:04:05.125",
            "2026-01-02T03:04:05Z",
            "2026-01-02T03:04:05+07:00",
        ] {
            assert!(is_iso(good), "{good}");
        }
        for bad in [
            "2026-01-02 junk text",
            "2026-01-02Tjunk",
            "2026-01-02T03:04:05.Z",
            "2026-01-02T03:04:05 junk",
            "2026-13-02",
            "2026-01-02T25:00:00",
            "é026-01-02",
        ] {
            assert!(!is_iso(bad), "{bad}");
        }
    }

    #[test]
    fn strings_and_references_are_read() {
        assert_eq!(unescape_ooxml("a_x000D_b_x005F_x0041_"), "a\rb_x0041_");
        assert_eq!(unescape_ooxml("_x_x12_xZZZZ_é_x"), "_x_x12_xZZZZ_é_x");
        assert_eq!(column("A1"), Some(1));
        assert_eq!(column("AA10"), Some(27));
        assert_eq!(column("XFD1"), Some(LAST_COL));
        assert_eq!(column("12"), None);
        assert_eq!(column(&"Z".repeat(100)), Some(u32::MAX));
    }
}
