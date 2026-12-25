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

use crate::contract::{Cell, DocumentMeta, FailureKind};
use crate::grid::{Row, Window, cell_text};
use crate::worker::{Emitter, Failure, Summary};

/// The delimiters looked for. The first wins a tie.
const DELIMITERS: [u8; 4] = *b",;\t|";

/// How much of the file is read to find the delimiter.
const SNIFF_BYTES: usize = 64 * 1024;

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

/// Record `number` as a row. Its trailing empty cells are left out; the locator still
/// counts them.
fn row(
    number: u32,
    record: &ByteRecord,
    lossy: &mut bool,
    window: &mut Window,
    out: &mut Emitter,
) -> bool {
    let width = u32::try_from(record.len()).unwrap_or(u32::MAX);
    let used = record
        .iter()
        .rposition(|cell| !cell.is_empty())
        .map_or(0, |last| last + 1);
    let mut row = Row::default();
    for bytes in record.iter().take(used) {
        let text = cell_text(bytes, lossy);
        if text.is_empty() {
            row.push(Cell::Empty, "");
        } else {
            row.push(Cell::Text(text.clone()), &text);
        }
    }
    window.row(number, width, row, out)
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
        if !row(number, &record, &mut lossy, &mut window, out) {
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
}
