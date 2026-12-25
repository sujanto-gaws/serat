//! CSV and TSV: blocks of consecutive records, located by their rectangle (`A1:D50`,
//! ADR-0024 Amendment 2 §2). Record n is row n, the header included; a line break
//! inside quotes does not start a row and an empty line is not a record.
//!
//! The delimiter is found in the file's first 64 KiB, never taken from its name: the
//! cache is keyed by the bytes. Every cell is text ([`Cell`]). The text of a block is
//! its cells joined by a tab and its rows by a newline, so a header row is the first
//! line of the first block. CSV says nothing about itself: no `Done::meta`.
//!
//! The reader is the `csv` crate, which follows RFC 4180 and reads what strays from it
//! as text: a quote inside an unquoted cell is a character, and a quote never closed
//! takes the rest of the file into its cell.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use ::csv::{ByteRecord, Reader, ReaderBuilder};

use crate::contract::{
    Block, BlockKind, Cell, CellRange, DocumentMeta, FailureKind, Locator, MAX_BLOCK_TEXT_BYTES,
    MAX_ROWS_PER_BLOCK,
};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// The delimiters looked for. The first wins a tie.
const DELIMITERS: [u8; 4] = *b",;\t|";

/// How much of the file is read to find the delimiter.
const SNIFF_BYTES: usize = 64 * 1024;

/// Most cells in one block. An empty cell costs no text but some 14 bytes of JSON, so
/// this keeps a block's line under `MAX_LINE_BYTES`.
const CELLS_PER_BLOCK: usize = 16 * 1024;

fn reader(input: &[u8], delimiter: u8) -> Reader<&[u8]> {
    ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(input)
}

/// How much of the sample `delimiter` splits into one same number of cells, more than
/// one, in millionths of its records; and that number. `None` if it splits nothing.
fn split(sample: &[u8], cut: bool, delimiter: u8) -> Option<(usize, usize)> {
    let mut widths: Vec<usize> = reader(sample, delimiter)
        .byte_records()
        .map_while(Result::ok)
        .map(|record| record.len())
        .collect();
    // The sample's end cuts its last record short.
    if cut && widths.len() > 1 {
        widths.pop();
    }
    let records = widths.len();
    widths.sort_unstable();
    widths
        .chunk_by(|a, b| a == b)
        .filter(|run| run[0] > 1)
        .map(|run| (run.len(), run[0]))
        .max()
        .map(|(same, width)| (same * 1_000_000 / records, width))
}

/// The delimiter that splits the most records of the sample alike; then the one that
/// gives more cells. A comma if none splits.
///
/// But a comma that only ever stands between two digits may be a decimal mark: then
/// another delimiter that splits at least as many records alike is taken instead.
fn sniff(input: &[u8]) -> u8 {
    let sample = &input[..input.len().min(SNIFF_BYTES)];
    let splits = DELIMITERS.map(|d| split(sample, sample.len() < input.len(), d));
    let mut best = (DELIMITERS[0], (0, 0));
    for (delimiter, found) in DELIMITERS.into_iter().zip(splits) {
        if let Some(found) = found
            && found > best.1
        {
            best = (delimiter, found);
        }
    }
    let (delimiter, (share, _)) = best;
    let decimal = || {
        sample
            .windows(3)
            .all(|w| w[1] != b',' || (w[0].is_ascii_digit() && w[2].is_ascii_digit()))
    };
    if delimiter == b',' && decimal() {
        let other = DELIMITERS
            .into_iter()
            .zip(splits)
            .skip(1)
            .find(|(_, found)| found.is_some_and(|(other, _)| other >= share));
        if let Some((other, _)) = other {
            return other;
        }
    }
    delimiter
}

/// A cell as text. Control characters ([`char::is_control`]) become spaces, but for
/// the line breaks and tabs a cell holds; CR LF is one line break.
fn cell_text(bytes: &[u8], lossy: &mut bool) -> String {
    let text = String::from_utf8_lossy(bytes);
    *lossy |= matches!(text, std::borrow::Cow::Owned(_));
    if !text.chars().any(char::is_control) {
        return text.into_owned();
    }
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\r' => '\n',
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// The rows gathered for the next block.
#[derive(Default)]
struct Window {
    first_row: u32,
    width: u32,
    rows: Vec<Vec<Cell>>,
    text: String,
    cells: usize,
}

fn locator(first_row: u32, last_row: u32, width: u32) -> Locator {
    Locator::Cells {
        sheet: None,
        range: CellRange {
            first_col: 1,
            first_row,
            last_col: width,
            last_row,
        },
    }
}

fn table(text: String, locator: Locator, rows: Vec<Vec<Cell>>) -> Block {
    Block {
        kind: BlockKind::Table,
        text,
        locator,
        heading_path: Vec::new(),
        rows,
    }
}

impl Window {
    /// Emit what is gathered, unless it is only white space: its rows are counted and
    /// there is nothing to find in them. `false` once nothing more will be taken.
    fn flush(&mut self, out: &mut Emitter) -> bool {
        let full = std::mem::take(self);
        if full.text.trim().is_empty() {
            return true;
        }
        let last = full.first_row + (full.rows.len() as u32 - 1);
        let locator = locator(full.first_row, last, full.width);
        out.block(table(full.text, locator, full.rows))
    }

    /// Add row `number`. `false` once nothing more will be taken.
    fn row(
        &mut self,
        number: u32,
        record: &ByteRecord,
        lossy: &mut bool,
        out: &mut Emitter,
    ) -> bool {
        let width = u32::try_from(record.len()).unwrap_or(u32::MAX);
        // Trailing empty cells are left out; the locator still counts them.
        let used = record
            .iter()
            .rposition(|cell| !cell.is_empty())
            .map_or(0, |last| last + 1);
        let mut cells = Vec::new();
        let mut line = String::new();
        for (column, bytes) in record.iter().take(used).enumerate() {
            let cell = cell_text(bytes, lossy);
            if column > 0 {
                line.push('\t');
            }
            line.extend(cell.chars().map(|c| match c {
                '\n' | '\t' => ' ',
                c => c,
            }));
            if used <= CELLS_PER_BLOCK && line.len() <= MAX_BLOCK_TEXT_BYTES {
                cells.push(if cell.is_empty() {
                    Cell::Empty
                } else {
                    Cell::Text(cell)
                });
            }
        }

        // A record no block can hold: its text alone, in as many blocks as it takes.
        if used > CELLS_PER_BLOCK || line.len() > MAX_BLOCK_TEXT_BYTES {
            if !self.flush(out) {
                return false;
            }
            let locator = locator(number, number, width);
            let mut text = line.as_str();
            while !text.is_empty() {
                let (head, tail) = split_block(text);
                if !head.trim().is_empty()
                    && !out.block(table(head.to_owned(), locator.clone(), Vec::new()))
                {
                    return false;
                }
                text = tail;
            }
            return true;
        }

        if (self.rows.len() == MAX_ROWS_PER_BLOCK
            || self.text.len() + 1 + line.len() > MAX_BLOCK_TEXT_BYTES
            || self.cells + used > CELLS_PER_BLOCK)
            && !self.flush(out)
        {
            return false;
        }
        if self.rows.is_empty() {
            self.first_row = number;
        } else {
            self.text.push('\n');
        }
        self.text.push_str(&line);
        self.width = self.width.max(width);
        self.cells += used;
        self.rows.push(cells);
        true
    }
}

/// Read a whole CSV or TSV file.
///
/// # Errors
///
/// It is UTF-16 (`Unsupported`), or the reader failed (`Malformed`).
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    if input.starts_with(b"\xff\xfe") || input.starts_with(b"\xfe\xff") {
        return Err(Failure(FailureKind::Unsupported, "UTF-16 is not read"));
    }
    let input = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    let mut records = reader(input, sniff(input));
    let mut record = ByteRecord::new();
    let mut window = Window::default();
    let mut number = 0u32;
    let mut lossy = false;
    while records
        .read_byte_record(&mut record)
        .map_err(|_| Failure(FailureKind::Malformed, "not readable as CSV"))?
    {
        number = number.saturating_add(1);
        if !window.row(number, &record, &mut lossy, out) {
            break;
        }
    }
    window.flush(out);
    // Bytes that were not UTF-8 are not in the text.
    if lossy {
        out.truncate();
    }
    Ok(Summary {
        page_count: None,
        needs_ocr: false,
        meta: DocumentMeta::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delimiter_is_found() {
        for (text, delimiter) in [
            ("a,b,c\n1,2,3\n", b','),
            ("name;price;tax\nx;1,50;0,30\ny;2,00;0,40\n", b';'),
            ("name\tnote\nx\tone, two\ny\tthree\n", b'\t'),
            ("a|b\n1|2\n", b'|'),
            ("a;b\r\n\"x,y,z\";2\r\n", b';'),
            // Decimal commas with no header.
            ("kopi;1,50\nteh;2,00\n", b';'),
            ("1,50;2,00\n3,10;4,20\n", b';'),
            ("1,50\t2,00\n3,10\t4,20\n", b'\t'),
            // Numbers separated by commas stay that.
            ("1,2,3\n4,5,6\n", b','),
            ("one column\nonly\n", b','),
            ("", b','),
        ] {
            assert_eq!(sniff(text.as_bytes()), delimiter, "{text:?}");
        }
    }

    #[test]
    fn a_cell_has_no_control_character_but_line_breaks_and_tabs() {
        let mut lossy = false;
        assert_eq!(
            cell_text(b"a\r\nb\rc\td\x00e\xc2\x9bf", &mut lossy),
            "a\nb\nc\td e f"
        );
        assert!(!lossy);
        assert_eq!(cell_text(b"caf\xe9", &mut lossy), "caf\u{fffd}");
        assert!(lossy);
    }
}
