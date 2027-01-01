//! Serat extractor contract: the protocol between the extraction supervisor and
//! its child processes, and the record the extraction cache keeps (task #235; input
//! and `SandboxViolation` amended by task #255; document metadata by tasks #284/#287).
//!
//! Serves:  FR-BIN-05, FR-BIN-06, FR-BIN-07, FR-BIN-08, FR-BIN-09, FR-BIN-10,
//!          FR-BIN-19, FR-NAV-08, NFR-SEC-03, NFR-REL-03, NFR-PRF-09
//! Honours: ADR-0004 (extraction in a child process), ADR-0024 (this contract's
//!          decisions: cache, worker placement, orchestration), ADR-0002 and C-02
//!          (the index is disposable and the cache is outside it)
//! Design:  docs/03-design/architecture.md §7; threat-model.md T-03, T-06
//!
//! Where architecture.md and this file disagree, this file is correct.
//!
//! # The two sides
//!
//! - **The supervisor** is `serat-extract`, inside the app process. It owns the
//!   extractor registry, the cache, and spawning, limiting and killing children.
//!   It never parses a binary.
//! - **A worker** is a short-lived child, one binary per format, all built from the
//!   crate `serat-extract-worker`. It handles exactly one file and exits.
//!
//! Both take this file as a module with `#[path]`, as serat-app takes `ipc.rs`.
//! It depends on `serde` and nothing else, and performs no I/O.
//!
//! # One extraction
//!
//! ```text
//! supervisor                                   worker
//!   opens the file read-only
//!   spawn serat-extract-<format>
//!   puts the memory limit on it
//!   one Request line on stdin     ------------>  reads that line, applies its
//!                                                confinement
//!                                 <------------  Hello
//!   the file's bytes, then EOF    ------------>  reads them all, hashes them,
//!                                                compares length and hash
//!                                 <------------  Block, Block, ...
//!                                 <------------  Done or Failed, then exits
//! ```
//!
//! Every message is one JSON object on one line, UTF-8, ended by `\n`. The file's bytes
//! are the one exception: they follow the `Request` line raw, exactly
//! [`Request::input_bytes`] of them. The worker's stream is
//! complete only when a terminal message (`Done`, `Failed`) has arrived, `Done`'s
//! count equals the blocks received, and the process has exited with the matching
//! code. **Anything else yields no blocks at all**, so a partial read is never a
//! partial document.
//!
//! # Rules a type cannot express
//!
//! 1. **The worker is confined before it is sent a byte of the file.** The `Request`
//!    line, which holds nothing from the vault but a hash and a length, is all it reads
//!    before that. What it achieved is stated in `Hello`, and **the supervisor sends the
//!    file only after a `Hello` it accepts**: this protocol, the expected extractor, and
//!    [`Enforcement::Os`]. On Windows only the supervisor can apply the confinement, when
//!    it creates the worker; the worker asks its own token whether it did, and reports
//!    that. On macOS the supervisor starts it through `sandbox-exec` and the worker sets
//!    limits on itself, then tries both (ADR-0024 Amendment 10, proposed, not built). If
//!    a control its platform requires cannot be applied, the
//!    worker reports `ConfinementUnavailable`; a `Hello` with
//!    [`Enforcement::LinkOnly`] is given that verdict by the supervisor. **Until a
//!    `Hello` is accepted, no failure of the worker is the file's**, so none is cached
//!    ([`FailureKind::is_cacheable`]).
//! 2. **The worker never opens a file and is never told a path** (NFR-SEC-03). The
//!    supervisor opens it and streams it, so the confinement can refuse every open. The
//!    supervisor's hash was computed by `serat-vault` through its containment check
//!    (T-07). If the path is swapped for a symlink, or the file is rewritten, before the
//!    supervisor opens it or while it is read, the bytes no longer match and the worker
//!    reports `ContentChanged`, emitting no block. The worker parses the bytes it hashed.
//! 3. **The supervisor opens the file read-only and only if it is a regular file, and
//!    the worker creates no file** (FR-BIN-19). That includes temporary files: a library
//!    that needs one is not usable here.
//! 4. **stdout carries the protocol and nothing else.** A library that prints there
//!    produces a `ProtocolViolation`. stderr is for a developer: the supervisor drains
//!    it, keeps at most [`MAX_STDERR_BYTES`], and never stores it, because it can quote
//!    the document. **On macOS stderr is a pipe that nobody can read,** and a write to it
//!    ends the worker, so that it leaves no crash report (ADR-0024 Amendment 10 §5, not
//!    built). A library that prints there is not usable on macOS.
//! 5. **The supervisor spawns the worker by absolute path from the app's own
//!    installation, never through `PATH`,** with an empty environment and a working
//!    directory that is not inside the vault. **On Windows the environment holds
//!    `SystemRoot` and `LOCALAPPDATA` and nothing else,** because Windows does not create
//!    a process in an AppContainer without them. A worker reads no environment variable,
//!    so rule 7 holds (ADR-0024 Amendment 9). On macOS the program that is started is
//!    `/bin/bash` with a fixed text that closes every descriptor but the first three. It
//!    becomes `/usr/bin/sandbox-exec`, and that becomes the worker, all by absolute path
//!    (Amendment 10, not built).
//! 6. **The supervisor enforces every limit itself.** The worker's own limits are the
//!    second barrier: they are set by the process they are meant to contain. The
//!    supervisor puts the memory limit on the child before it writes the `Request`, so
//!    the limit holds before any input arrives (ADR-0024 decision 5 names the mechanism
//!    per platform; on Windows the child is created inside its limit). The worker allocates nothing of
//!    note until it has read that line. **On macOS no parent can set it,** so the worker
//!    sets it on itself before `Hello`, and so before any byte of the file, and cannot
//!    raise it again (Amendment 10, not built).
//! 7. **Output is deterministic.** The same bytes, extractor version and limits give
//!    the same messages after `Hello`. The cache depends on it, and it is why a cache
//!    entry records its limits ([`CacheHeader::serves`]).
//! 8. **Every block is checked before it is kept.** The supervisor runs [`Block::check`]
//!    on each one and counts [`Block::text_bytes`] and the bytes of the stream itself.
//!    It never trusts the worker's own count, because a worker whose parser was
//!    subverted writes whatever it likes to stdout.
//! 9. **The supervisor writes the file and reads stdout at the same time,** and the
//!    worker sends no `Block` before it has read its input to the end. It sends at most
//!    `input_bytes`, in pieces, and does not hold the file in the app's memory
//!    (NFR-PRF-07). A worker that ends early breaks the pipe. That is not a failure of
//!    its own: the terminal message and the exit status decide. **If the supervisor's
//!    own read fails, its verdict is `Io`,** whatever the worker makes of the short input.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Version of the messages in this file. The supervisor refuses a worker whose
/// `Hello` names another one. It is not part of the cache key: changing how the two
/// sides talk does not change what a document says. It is still 1 after task #255,
/// because no worker had spoken the earlier form.
pub const PROTOCOL_VERSION: u32 = 1;

/// Version of the cache record, and the name of the cache's top directory. A bump
/// must ship a reader for the previous version: the cache is the one derived store
/// that is migrated rather than thrown away (ADR-0002, ADR-0024).
pub const CACHE_RECORD_VERSION: u32 = 1;

/// Longest message line the supervisor reads. A longer one is a `ProtocolViolation`,
/// so a hostile child cannot make the app buffer without bound.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Most stderr the supervisor keeps.
pub const MAX_STDERR_BYTES: usize = 8 * 1024;

/// Longest [`Block::text`]. The worker splits a longer paragraph into several blocks
/// with the same locator.
pub const MAX_BLOCK_TEXT_BYTES: usize = 64 * 1024;

/// Most sheet rows in one block. The first row of the sheet is row 1 of its first
/// block; whether it is a header is the reader's decision, not the extractor's. A
/// worker uses fewer rows, or splits a wide sheet by columns, to stay inside
/// [`MAX_BLOCK_TEXT_BYTES`] and [`MAX_LINE_BYTES`].
pub const MAX_ROWS_PER_BLOCK: usize = 50;

/// Longest [`DocumentMeta::title`], UTF-8 bytes. The three ceilings are constants and
/// not [`Limits`]: the terminal line carries them, and it must fit what the cache reads
/// from an entry's end and what a worker keeps of its stream for it (ADR-0024
/// Amendment 2).
pub const MAX_TITLE_BYTES: usize = 1024;

/// Longest [`DocumentMeta::author`], UTF-8 bytes.
pub const MAX_AUTHOR_BYTES: usize = 512;

/// Longest [`DocumentMeta::created`] and [`DocumentMeta::modified`]: a date-time with
/// its offset.
pub const MAX_DATE_BYTES: usize = 25;

/// A format Serat extracts. The order is the order they are built in (owner decision
/// D6): PDF, then CSV, DOCX, XLSX, PPTX, EPUB, EML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// PDF with a text layer. Without one, the result is `needs_ocr` (FR-BIN-16).
    Pdf,
    /// Comma-separated values.
    Csv,
    /// Word.
    Docx,
    /// Excel.
    Xlsx,
    /// PowerPoint.
    Pptx,
    /// EPUB.
    Epub,
    /// A saved email.
    Eml,
}

impl Format {
    /// Every format, in build order.
    pub const ALL: [Self; 7] = [
        Self::Pdf,
        Self::Csv,
        Self::Docx,
        Self::Xlsx,
        Self::Pptx,
        Self::Epub,
        Self::Eml,
    ];

    /// The lowercase name: the wire value, the `assets.extractor` value, the cache
    /// directory's prefix and the suffix of the worker's file name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Csv => "csv",
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
            Self::Epub => "epub",
            Self::Eml => "eml",
        }
    }

    /// The worker binary's name, without a platform suffix.
    #[must_use]
    pub fn worker_name(self) -> String {
        format!("serat-extract-{}", self.as_str())
    }
}

/// Which extractor, at which version.
///
/// The version is per format and is bumped whenever any input could now give different
/// output, **including through an upgrade of the parsing library or a change to the
/// sandbox's allow-list**. It is not the
/// crate version: a release that changes no output must not re-extract a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExtractorId {
    /// The format.
    pub format: Format,
    /// The extractor's own version, from 1.
    pub version: u32,
}

/// Limits for one extraction. The defaults are provisional until NFR-PRF-09's first
/// measurement; a change to them is a constant, not a contract change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    /// Spawn to exit, milliseconds. Past it the supervisor kills the child.
    pub wall_clock_ms: u64,
    /// Memory the child may use, bytes. It includes the file, which is read whole.
    pub memory_bytes: u64,
    /// Largest file attempted, bytes. The supervisor checks it on the opened file before
    /// spawning, and the worker checks [`Request::input_bytes`] against it.
    pub max_input_bytes: u64,
    /// Most blocks. At the limit the worker stops and sets `Done::truncated`.
    pub max_blocks: u32,
    /// Most text over all blocks, bytes, counted by [`Block::text_bytes`]: text, cells,
    /// heading paths and sheet names. Same rule. This is what bounds a decompression
    /// bomb whose memory use stays low.
    pub max_text_bytes: u64,
    /// Most bytes on stdout, all lines together. Same rule. It bounds what the other
    /// two do not count, such as the JSON around a million empty cells.
    pub max_stream_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            wall_clock_ms: 60_000,
            memory_bytes: 512 * 1024 * 1024,
            max_input_bytes: 128 * 1024 * 1024,
            max_blocks: 100_000,
            max_text_bytes: 64 * 1024 * 1024,
            max_stream_bytes: 256 * 1024 * 1024,
        }
    }
}

/// The first line on the worker's stdin. The file's bytes follow it, once the
/// supervisor has accepted the worker's `Hello`, and then EOF.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// [`PROTOCOL_VERSION`].
    pub protocol: u32,
    /// How many bytes of file follow this line: the size of the file the supervisor
    /// opened. The worker checks it against `max_input_bytes` and allocates its buffer
    /// once. Fewer bytes before EOF, or more, is [`FailureKind::ContentChanged`].
    pub input_bytes: u64,
    /// BLAKE3 of the content to extract, 64 lowercase hex digits. This is `notes.hash`
    /// of the asset's row.
    pub hash: String,
    /// The limits in force.
    pub limits: Limits,
}

/// How a control is enforced on this platform. Reported rather than assumed, so a
/// platform with the weaker form is visible (NFR-SEC-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Enforcement {
    /// The operating system refuses it to this process.
    Os,
    /// Only the absence of code that does it. Memory corruption in a parser defeats
    /// this, so it does not satisfy NFR-SEC-03 on its own.
    LinkOnly,
}

/// What the worker confined before reading its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confinement {
    /// Network access.
    pub network: Enforcement,
}

/// One line on the worker's stdout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Always first, exactly once.
    Hello {
        /// [`PROTOCOL_VERSION`].
        protocol: u32,
        /// Must equal what the registry expected, or the output would be cached under
        /// the wrong version.
        extractor: ExtractorId,
        /// The confinement achieved.
        confinement: Confinement,
    },
    /// One block, in document order.
    Block(Block),
    /// Terminal: the document was read. Exit code [`EXIT_DONE`].
    Done(Done),
    /// Terminal: it was not. Exit code [`EXIT_FAILED`]. Blocks already sent are
    /// discarded.
    Failed {
        /// Why. Only a kind for which [`FailureKind::worker_may_report`] holds.
        kind: FailureKind,
        /// For a log, at most 512 bytes. It must not quote the document.
        detail: String,
    },
}

/// Exit code after [`Message::Done`].
pub const EXIT_DONE: i32 = 0;
/// Exit code after [`Message::Failed`]. Any other code or signal is a
/// [`FailureKind::Crashed`], or a [`FailureKind::SandboxViolation`] if it is the
/// sandbox's own, whatever was on stdout.
pub const EXIT_FAILED: i32 = 2;

/// Summary of a successful extraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// Number of `Block` messages sent.
    pub blocks: u32,
    /// Pages, slides or sheets; `None` where the format has none.
    pub page_count: Option<u32>,
    /// The document has pages and no text layer. Not a failure: OCR is FR-BIN-16.
    pub needs_ocr: bool,
    /// A limit on blocks or text was reached and the rest was not extracted. Stored in
    /// `assets.truncated`, so a search that finds nothing is not read as an absence.
    pub truncated: bool,
    /// What the file says about itself. It is kept in the cache and nowhere else: no
    /// index column, never a note's title or fields, never the sidecar (ADR-0005).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<DocumentMeta>,
}

/// A document's own metadata (ADR-0024 Amendment 2). Each field is what the file says
/// and is left out rather than guessed. Text is one line with no control character
/// ([`char::is_control`]); a date is in one of the forms [`is_date`] accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentMeta {
    /// Title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Author; several joined by `; `.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// When it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    /// When it was last changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
}

/// What is wrong with a [`DocumentMeta`]. From a worker it is a
/// [`FailureKind::ProtocolViolation`]; in a cache entry it is damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadMeta {
    /// A field is present and empty.
    Empty,
    /// A field has a control character.
    Control,
    /// A field is over its ceiling.
    TooLong,
    /// A date is in neither form.
    Date,
}

impl DocumentMeta {
    /// Check everything the types do not guarantee.
    ///
    /// # Errors
    ///
    /// The first [`BadMeta`] found.
    pub fn check(&self) -> Result<(), BadMeta> {
        for (field, ceiling) in [
            (&self.title, MAX_TITLE_BYTES),
            (&self.author, MAX_AUTHOR_BYTES),
            (&self.created, MAX_DATE_BYTES),
            (&self.modified, MAX_DATE_BYTES),
        ] {
            let Some(field) = field else { continue };
            if field.is_empty() {
                return Err(BadMeta::Empty);
            }
            if field.len() > ceiling {
                return Err(BadMeta::TooLong);
            }
            if field.chars().any(char::is_control) {
                return Err(BadMeta::Control);
            }
        }
        let mut dates = [&self.created, &self.modified].into_iter().flatten();
        if !dates.all(|date| is_date(date)) {
            return Err(BadMeta::Date);
        }
        Ok(())
    }
}

/// Whether `text` is an RFC 3339 day, `YYYY-MM-DD`, or a date-time in whole seconds
/// with its offset, `YYYY-MM-DDTHH:MM:SSZ` or `...+HH:MM`, that the calendar has.
#[must_use]
pub fn is_date(text: &str) -> bool {
    // `0` stands for a digit, `+` for a sign, anything else for itself.
    let shaped = |shape: &str| {
        text.len() == shape.len()
            && text.bytes().zip(shape.bytes()).all(|(b, s)| match s {
                b'0' => b.is_ascii_digit(),
                b'+' => b == b'+' || b == b'-',
                _ => b == s,
            })
    };
    let zulu = shaped("0000-00-00T00:00:00Z");
    let offset = shaped("0000-00-00T00:00:00+00:00");
    if !(zulu || offset || shaped("0000-00-00")) {
        return false;
    }
    // Every slice read below is digits, by the shape.
    let number = |from: usize, to: usize| text[from..to].parse().unwrap_or(u32::MAX);
    let (year, month, day) = (number(0, 4), number(5, 7), number(8, 10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return false,
    };
    (1..=days).contains(&day)
        // 60 is RFC 3339's leap second.
        && (!(zulu || offset)
            || (number(11, 13) < 24 && number(14, 16) < 60 && number(17, 19) <= 60))
        && (!offset || (number(20, 22) < 24 && number(23, 25) < 60))
}

impl Done {
    /// Check [`Done::meta`], where there is one.
    ///
    /// # Errors
    ///
    /// The first [`BadMeta`] found.
    pub fn check(&self) -> Result<(), BadMeta> {
        self.meta.as_ref().map_or(Ok(()), DocumentMeta::check)
    }
}

/// One extracted block: a `blocks` row with a locator and no byte range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    /// What kind of block.
    pub kind: BlockKind,
    /// Plain text for full-text search and the snippet. For sheet rows, the cells
    /// joined by a tab and the rows by a newline.
    pub text: String,
    /// Where it is in the file (FR-BIN-06).
    pub locator: Locator,
    /// Enclosing headings, outermost first. Empty where the format has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heading_path: Vec<String>,
    /// The cells, for CSV and XLSX; empty otherwise. Row `n` here is the locator's
    /// first row plus `n`, and trailing empty cells may be left out. Kept so that sheets as data (US-21, FR-BIN-14) can be built
    /// from the cache without re-extracting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Vec<Cell>>,
}

/// What is wrong with a block. Any of these makes the stream a
/// [`FailureKind::ProtocolViolation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadBlock {
    /// The locator is of another format's kind, counts from 0 where it may not, has
    /// its corners inverted, or names an empty sheet.
    Locator,
    /// A heading level outside 1 to 6, which `blocks.heading_level` would refuse.
    HeadingLevel,
    /// `text` is longer than [`MAX_BLOCK_TEXT_BYTES`].
    TextTooLong,
    /// More rows than [`MAX_ROWS_PER_BLOCK`], rows that do not match the locator's
    /// rectangle, or rows on a block that is not from a sheet.
    Rows,
}

impl Block {
    /// Check everything about one block that its type does not guarantee.
    ///
    /// # Errors
    ///
    /// The first [`BadBlock`] found.
    pub fn check(&self, format: Format) -> Result<(), BadBlock> {
        if !self.locator.is_valid_for(format) {
            return Err(BadBlock::Locator);
        }
        if let BlockKind::Heading { level } = self.kind
            && !(1..=6).contains(&level)
        {
            return Err(BadBlock::HeadingLevel);
        }
        if self.text.len() > MAX_BLOCK_TEXT_BYTES {
            return Err(BadBlock::TextTooLong);
        }
        if self.rows.is_empty() {
            return Ok(());
        }
        let Locator::Cells { range, .. } = &self.locator else {
            return Err(BadBlock::Rows);
        };
        // No overflow: a valid range has its corners in order, from 1.
        let height = (range.last_row - range.first_row) as usize + 1;
        let width = (range.last_col - range.first_col) as usize + 1;
        if self.rows.len() > MAX_ROWS_PER_BLOCK
            || self.rows.len() != height
            || self.rows.iter().any(|row| row.len() > width)
        {
            return Err(BadBlock::Rows);
        }
        Ok(())
    }

    /// Bytes this block counts toward [`Limits::max_text_bytes`]: every string in it
    /// that came from the document.
    #[must_use]
    pub fn text_bytes(&self) -> u64 {
        let sheet = match &self.locator {
            Locator::Cells {
                sheet: Some(sheet), ..
            } => sheet.len(),
            _ => 0,
        };
        let headings: usize = self.heading_path.iter().map(String::len).sum();
        let cells: usize = self
            .rows
            .iter()
            .flatten()
            .map(|cell| match cell {
                Cell::Text(text) | Cell::Date(text) => text.len(),
                Cell::Empty | Cell::Number(_) | Cell::Bool(_) => 0,
            })
            .sum();
        (self.text.len() + sheet + headings + cells) as u64
    }
}

/// The block kinds an extractor emits: a subset of `blocks.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum BlockKind {
    /// Running text.
    Para,
    /// A heading, slide title or email subject.
    Heading {
        /// 1 to 6; a deeper level is sent as 6.
        level: u8,
    },
    /// A list item.
    List,
    /// A table, or a group of sheet rows.
    Table,
}

impl BlockKind {
    /// The value for `blocks.kind` in `schema/001_init.sql`.
    #[must_use]
    pub const fn as_index_kind(self) -> &'static str {
        match self {
            Self::Para => "para",
            Self::Heading { .. } => "heading",
            Self::List => "list",
            Self::Table => "table",
        }
    }
}

/// A cell, typed only as far as the file itself types it. CSV has no types, so every
/// CSV cell is `Text`: guessing would be the silent coercion design goal 3 forbids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "snake_case")]
pub enum Cell {
    /// Nothing in the cell.
    Empty,
    /// Text.
    Text(String),
    /// A finite number. A non-finite one is sent as `Text`, since JSON has no form
    /// for it.
    Number(f64),
    /// A boolean.
    Bool(bool),
    /// An ISO-8601 date or date-time.
    Date(String),
}

/// A position inside a binary (FR-BIN-06). All numbers count from 1 unless stated.
///
/// [`fmt::Display`] gives the canonical text stored in `blocks.locator`, and
/// [`FromStr`] reads it back; the wire carries the structured form.
///
/// | Format | Locator | Text |
/// |---|---|---|
/// | PDF | page | `p:12` |
/// | PPTX | slide | `s:7` |
/// | XLSX | sheet and range | `Sales!A1:D50` |
/// | CSV | range | `A1:D50` |
/// | DOCX, EPUB, EML | section | `sec:3` |
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Locator {
    /// Physical page, not the printed page label: it is what a viewer navigates by.
    Page {
        /// Page number.
        page: u32,
    },
    /// Slide in presentation order.
    Slide {
        /// Slide number.
        slide: u32,
    },
    /// A rectangle of cells.
    Cells {
        /// Sheet name, or `None` for CSV.
        sheet: Option<String>,
        /// The rectangle.
        range: CellRange,
    },
    /// DOCX: the nth heading and what follows it, 0 before the first heading, because
    /// a DOCX has no pages until something lays it out. EPUB: the item's position in
    /// the spine; headings inside it are not counted. EML: MIME part, depth
    /// first, the message being 1; containers and unread parts count, and an attached
    /// message is one part with all that is in it.
    Section {
        /// Section number.
        section: u32,
    },
}

/// An inclusive rectangle of cells, 1-based, first corner top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellRange {
    /// First column; 1 is `A`.
    pub first_col: u32,
    /// First row.
    pub first_row: u32,
    /// Last column.
    pub last_col: u32,
    /// Last row.
    pub last_row: u32,
}

impl Locator {
    /// Whether this is a well-formed position in a file of `format`. Deserialising does
    /// not check it: page 0 is a valid `u32`.
    #[must_use]
    pub fn is_valid_for(&self, format: Format) -> bool {
        match (self, format) {
            (Self::Page { page }, Format::Pdf) => *page > 0,
            (Self::Slide { slide }, Format::Pptx) => *slide > 0,
            (Self::Cells { sheet: None, range }, Format::Csv) => range.is_valid(),
            (
                Self::Cells {
                    sheet: Some(sheet),
                    range,
                },
                Format::Xlsx,
            ) => !sheet.is_empty() && range.is_valid(),
            (Self::Section { .. }, Format::Docx) => true,
            (Self::Section { section }, Format::Epub | Format::Eml) => *section > 0,
            _ => false,
        }
    }
}

impl CellRange {
    /// Whether the corners count from 1 and are in order.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.first_col > 0
            && self.first_row > 0
            && self.last_col >= self.first_col
            && self.last_row >= self.first_row
    }
}

/// The text is not a locator this contract defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadLocator;

impl fmt::Display for BadLocator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a locator")
    }
}

impl std::error::Error for BadLocator {}

fn column_name(mut col: u32) -> String {
    let mut letters = Vec::new();
    while col > 0 {
        let digit = (col - 1) % 26;
        letters.push(char::from(b'A' + digit as u8));
        col = (col - 1) / 26;
    }
    letters.iter().rev().collect()
}

fn parse_number(text: &str) -> Result<u32, BadLocator> {
    // `u32::from_str` accepts a leading `+` and leading zeros, which would give one
    // locator several spellings.
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err(BadLocator);
    }
    text.parse().map_err(|_| BadLocator)
}

fn parse_position(text: &str) -> Result<u32, BadLocator> {
    match parse_number(text)? {
        0 => Err(BadLocator),
        n => Ok(n),
    }
}

fn parse_cell(text: &str) -> Result<(u32, u32), BadLocator> {
    let split = text
        .find(|c: char| !c.is_ascii_uppercase())
        .ok_or(BadLocator)?;
    let (letters, row) = text.split_at(split);
    if letters.is_empty() {
        return Err(BadLocator);
    }
    let col = letters.bytes().try_fold(0u32, |col, b| {
        col.checked_mul(26)
            .and_then(|col| col.checked_add(u32::from(b - b'A') + 1))
            .ok_or(BadLocator)
    })?;
    Ok((col, parse_position(row)?))
}

impl fmt::Display for CellRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}:{}{}",
            column_name(self.first_col),
            self.first_row,
            column_name(self.last_col),
            self.last_row
        )
    }
}

impl FromStr for CellRange {
    type Err = BadLocator;

    fn from_str(text: &str) -> Result<Self, BadLocator> {
        let (first, last) = text.split_once(':').ok_or(BadLocator)?;
        let (first_col, first_row) = parse_cell(first)?;
        let (last_col, last_row) = parse_cell(last)?;
        if last_col < first_col || last_row < first_row {
            return Err(BadLocator);
        }
        Ok(Self {
            first_col,
            first_row,
            last_col,
            last_row,
        })
    }
}

impl fmt::Display for Locator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Page { page } => write!(f, "p:{page}"),
            Self::Slide { slide } => write!(f, "s:{slide}"),
            Self::Section { section } => write!(f, "sec:{section}"),
            Self::Cells { sheet: None, range } => write!(f, "{range}"),
            Self::Cells {
                sheet: Some(sheet),
                range,
            } => write!(f, "{sheet}!{range}"),
        }
    }
}

impl FromStr for Locator {
    type Err = BadLocator;

    fn from_str(text: &str) -> Result<Self, BadLocator> {
        // The last `!`, and before any prefix: a range never contains one and a sheet
        // name may, and a sheet may be called `p:1`.
        if let Some((sheet, range)) = text.rsplit_once('!') {
            return Ok(Self::Cells {
                sheet: Some(sheet.to_owned()),
                range: range.parse()?,
            });
        }
        if let Some(page) = text.strip_prefix("p:") {
            return parse_position(page).map(|page| Self::Page { page });
        }
        if let Some(slide) = text.strip_prefix("s:") {
            return parse_position(slide).map(|slide| Self::Slide { slide });
        }
        if let Some(section) = text.strip_prefix("sec:") {
            return parse_number(section).map(|section| Self::Section { section });
        }
        Ok(Self::Cells {
            sheet: None,
            range: text.parse()?,
        })
    }
}

/// Why a file has no extracted text. The snake_case name is what
/// `assets.extract_error` stores.
///
/// "No extractor for this type" and "the worker binary is not installed" are not here:
/// both are the ordinary `unavailable` state (FR-BIN-10), not failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    /// Not a valid file of its format.
    Malformed,
    /// Needs a password.
    Encrypted,
    /// Valid, but uses something this extractor version does not read.
    Unsupported,
    /// Larger than `max_input_bytes`.
    TooLarge,
    /// The bytes received do not have the requested length or hash.
    ContentChanged,
    /// The file could not be opened or read, or the child could not be spawned.
    Io,
    /// A confinement control this platform requires could not be applied.
    ConfinementUnavailable,
    /// Killed at the wall-clock limit.
    TimedOut,
    /// Killed at the memory limit. A child that aborts on a refused allocation can be
    /// seen only as `Crashed`; the two are handled alike.
    MemoryExceeded,
    /// Ended by a signal or with an unexpected code, other than the sandbox's.
    Crashed,
    /// Killed by the operating system for a call the sandbox does not allow: `SIGSYS` on
    /// Linux. Either the file subverted the parser or the parser needs a call the
    /// allow-list lacks, and the kernel does not say which. A platform whose sandbox
    /// refuses a call with an error, rather than a kill, never gives this.
    ///
    /// It is cached, so **a change to the allow-list bumps the version of every extractor
    /// it could affect** ([`ExtractorId::version`]); otherwise the old verdict stands.
    SandboxViolation,
    /// Broke this contract: bad JSON, a line too long, a wrong count, a wrong version,
    /// a message out of order, a block that fails [`Block::check`], or a limit on
    /// blocks, text or the stream ignored.
    ProtocolViolation,
}

impl FailureKind {
    /// Whether a worker may send this kind. The rest are the supervisor's verdict, and
    /// a worker that sends one has committed a `ProtocolViolation`.
    #[must_use]
    pub const fn worker_may_report(self) -> bool {
        matches!(
            self,
            Self::Malformed
                | Self::Encrypted
                | Self::Unsupported
                | Self::TooLarge
                | Self::ContentChanged
                | Self::Io
                | Self::ConfinementUnavailable
        )
    }

    /// Whether the failure is worth remembering against these bytes. `hello_accepted`
    /// is whether the supervisor had accepted the worker's `Hello`, and so begun to send
    /// the file. It is not a count of bytes: an empty file sends none, and its
    /// `Malformed` is as much the file's as any other.
    ///
    /// Before that the worker cannot have failed because of the file: a crash, a sandbox
    /// kill, a timeout or a wrong `Hello` is then a broken installation, and caching it
    /// would mark every asset failed until the extractor's version changed. The exception
    /// is `TooLarge`, which the supervisor reads from the file's size.
    ///
    /// If so it is cached like a success and answered from there, subject to
    /// [`CacheHeader::serves`]: re-running a file that hangs costs the full wall-clock
    /// limit after every rebuild. If not, it says something about the
    /// moment or the machine; it is not cached, and is tried again at the next open.
    #[must_use]
    pub const fn is_cacheable(self, hello_accepted: bool) -> bool {
        match self {
            Self::TooLarge => true,
            Self::ContentChanged | Self::Io | Self::ConfinementUnavailable => false,
            _ => hello_accepted,
        }
    }

    /// Whether other [`Limits`] could have changed the outcome. `Crashed` counts,
    /// because a refused allocation can look like one.
    #[must_use]
    pub const fn is_limit_caused(self) -> bool {
        matches!(
            self,
            Self::TooLarge | Self::TimedOut | Self::MemoryExceeded | Self::Crashed
        )
    }
}

/// First line of a cache entry. The rest of the entry is the worker's own messages
/// after `Hello`, ending in `Done`, or in `Failed` for a cacheable failure. A
/// supervisor verdict is written as `Failed` too.
///
/// An entry that does not parse, does not end in a terminal message, or whose header
/// does not name the key it was looked up by is a miss: it is deleted and extracted
/// again. So is one that no longer [serves](Self::serves).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheHeader {
    /// [`CACHE_RECORD_VERSION`].
    pub record: u32,
    /// The extractor whose output this is.
    pub extractor: ExtractorId,
    /// BLAKE3 of the content, 64 lowercase hex digits.
    pub hash: String,
    /// When the extraction ended, unix seconds: `assets.extracted_at`. Kept here so a
    /// rebuild gives the same rows. It is not part of the key.
    pub extracted_at: i64,
    /// The limits in force. Not part of the key: a result no limit touched stays valid
    /// when they change.
    pub limits: Limits,
    /// How many times these bytes were extracted at this version and these limits,
    /// from 1. An entry that replaces one with other limits starts again at 1.
    pub attempts: u32,
}

impl CacheHeader {
    /// Whether the entry still answers, given its last message and the limits now.
    ///
    /// - A result a limit shaped (`truncated`, or [`FailureKind::is_limit_caused`]) is
    ///   a miss once the limits differ. Raising a limit therefore needs no version bump.
    /// - `TimedOut` is a miss once more even under the same limits: the clock measures
    ///   the machine as well as the file, and a healthy file must not be lost to one
    ///   busy minute. The second timeout stands.
    #[must_use]
    pub fn serves(&self, terminal: &Message, now: &Limits) -> bool {
        match terminal {
            Message::Done(done) => !done.truncated || self.limits == *now,
            Message::Failed { kind, .. } => {
                // An entry exists only for a failure that was cacheable when it ended.
                kind.is_cacheable(true)
                    && (!kind.is_limit_caused() || self.limits == *now)
                    && (*kind != FailureKind::TimedOut || self.attempts > 1)
            }
            Message::Hello { .. } | Message::Block(_) => false,
        }
    }
}

/// Whether `text` is a content hash as this contract writes one.
#[must_use]
pub fn is_content_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where an entry lives, relative to `.serat/extract/` and `/` separated:
/// `v1/pdf-3/ab/abcd….ndjson`.
///
/// `None` unless `hash` is a content hash. The path is made of an enum's name, two
/// integers and hex digits, so nothing in a vault can steer it (T-06).
#[must_use]
pub fn cache_entry_path(extractor: ExtractorId, hash: &str) -> Option<String> {
    is_content_hash(hash).then(|| {
        format!(
            "v{CACHE_RECORD_VERSION}/{}-{}/{}/{hash}.ndjson",
            extractor.format.as_str(),
            extractor.version,
            &hash[..2],
        )
    })
}
