//! Rows of a sheet gathered into blocks, for CSV and XLSX: runs of at most
//! [`MAX_ROWS_PER_BLOCK`] rows from column A, located by their rectangle. The text of a
//! block is its cells joined by a tab and its rows by a newline.
//!
//! Serves: FR-BIN-05, FR-BIN-06; ADR-0024 Amendment 2 §2.

use crate::contract::{
    Block, BlockKind, Cell, CellRange, Locator, MAX_BLOCK_TEXT_BYTES, MAX_ROWS_PER_BLOCK,
};
use crate::worker::{Emitter, split_block};

/// Most cells in one block. An empty cell costs no text but some 14 bytes of JSON, so
/// this keeps a block's line under `MAX_LINE_BYTES`.
pub(crate) const CELLS_PER_BLOCK: usize = 16 * 1024;

/// A cell as text. Control characters ([`char::is_control`]) become spaces, but for
/// the line breaks and tabs a cell holds; CR LF is one line break.
pub(crate) fn cell_text(bytes: &[u8], lossy: &mut bool) -> String {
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

/// One row being read, its cells from column A on.
#[derive(Default)]
pub(crate) struct Row {
    cells: Vec<Cell>,
    line: String,
    /// Cells pushed.
    used: usize,
}

impl Row {
    /// Add the next cell, whose text is `text`.
    pub(crate) fn push(&mut self, cell: Cell, text: &str) {
        if self.used > 0 {
            self.line.push('\t');
        }
        self.line.extend(text.chars().map(|c| match c {
            '\n' | '\t' => ' ',
            c => c,
        }));
        self.used += 1;
        // A row past either bound is sent as text alone.
        if self.used <= CELLS_PER_BLOCK && self.line.len() <= MAX_BLOCK_TEXT_BYTES {
            self.cells.push(cell);
        }
    }
}

/// The rows gathered for the next block.
#[derive(Default)]
pub(crate) struct Window {
    /// `None` for CSV.
    sheet: Option<String>,
    first_row: u32,
    width: u32,
    rows: Vec<Vec<Cell>>,
    text: String,
    cells: usize,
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
    /// A window over the named sheet.
    pub(crate) fn of_sheet(name: &str) -> Self {
        Self {
            sheet: Some(name.to_owned()),
            ..Self::default()
        }
    }

    fn locator(&self, first_row: u32, last_row: u32, width: u32) -> Locator {
        Locator::Cells {
            sheet: self.sheet.clone(),
            range: CellRange {
                first_col: 1,
                first_row,
                last_col: width.max(1),
                last_row,
            },
        }
    }

    /// Emit what is gathered, unless it is only white space: its rows are counted and
    /// there is nothing to find in them. `false` once nothing more will be taken.
    pub(crate) fn flush(&mut self, out: &mut Emitter) -> bool {
        let rows = std::mem::take(&mut self.rows);
        let text = std::mem::take(&mut self.text);
        let width = std::mem::take(&mut self.width);
        self.cells = 0;
        if text.trim().is_empty() {
            return true;
        }
        let last = self.first_row + (rows.len() as u32 - 1);
        let locator = self.locator(self.first_row, last, width);
        out.block(table(text, locator, rows))
    }

    /// Add row `number`, which is after every row added before; rows between are
    /// empty. `width` is how many columns the locator counts for it. `false` once
    /// nothing more will be taken.
    pub(crate) fn row(&mut self, number: u32, width: u32, row: Row, out: &mut Emitter) -> bool {
        let Row { cells, line, used } = row;
        // A row no block can hold: its text alone, in as many blocks as it takes.
        if used > CELLS_PER_BLOCK || line.len() > MAX_BLOCK_TEXT_BYTES {
            if !self.flush(out) {
                return false;
            }
            let locator = self.locator(number, number, width);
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

        if !self.rows.is_empty() {
            let past = (number - self.first_row) as usize >= MAX_ROWS_PER_BLOCK;
            // Each empty row between is a line break too.
            let text = || self.text.len() + (number - self.first_row) as usize - self.rows.len();
            if (past
                || text() + 1 + line.len() > MAX_BLOCK_TEXT_BYTES
                || self.cells + used > CELLS_PER_BLOCK)
                && !self.flush(out)
            {
                return false;
            }
        }
        if self.rows.is_empty() {
            self.first_row = number;
        } else {
            while self.first_row + (self.rows.len() as u32) < number {
                self.rows.push(Vec::new());
                self.text.push('\n');
            }
            self.text.push('\n');
        }
        self.text.push_str(&line);
        self.width = self.width.max(width);
        self.cells += used;
        self.rows.push(cells);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
