//! The worker's side of `contracts/extractor.rs`, shared by every format: read the
//! request, confine, say `Hello`, read and check the file, then let the format emit its
//! blocks inside the request's limits.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07, NFR-SEC-03, NFR-REL-03.

use std::io::{self, BufRead, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::process::ExitCode;

use crate::contract::{
    Block, BlockKind, Confinement, Done, EXIT_DONE, EXIT_FAILED, Enforcement, ExtractorId,
    FailureKind, Format, Locator, MAX_BLOCK_TEXT_BYTES, Message, PROTOCOL_VERSION, Request,
};
use crate::sandbox::confine;
use crate::versions::EXTRACTOR_VERSIONS;

/// The request is one short line.
const REQUEST_BYTES: u64 = 16 * 1024;

/// Room left on the stream for `Hello` and the terminal message.
const STREAM_RESERVE: u64 = 4 * 1024;

/// Why a file has no text: the kind, and a fixed phrase that quotes nothing from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure(pub FailureKind, pub &'static str);

/// What a format says about a document it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    /// Pages, slides or sheets.
    pub page_count: Option<u32>,
    /// It has pages and no text layer.
    pub needs_ocr: bool,
}

/// Writes blocks to stdout, and stops at the request's limits (`Done::truncated`).
#[derive(Debug)]
pub struct Emitter {
    max_blocks: u32,
    max_text: u64,
    max_stream: u64,
    blocks: u32,
    text: u64,
    stream: u64,
    truncated: bool,
    broken: bool,
}

impl Emitter {
    /// Text bytes the limits still allow.
    #[must_use]
    pub fn text_left(&self) -> usize {
        usize::try_from(self.max_text - self.text).unwrap_or(usize::MAX)
    }

    /// Blocks emitted so far.
    #[must_use]
    pub fn blocks(&self) -> u32 {
        self.blocks
    }

    /// Whether part of the document has been left out.
    #[must_use]
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Say that part of the document is left out.
    pub fn truncate(&mut self) {
        self.truncated = true;
    }

    /// Emit a paragraph at `locator`, split if longer than a block may be. `false`
    /// once nothing more will be taken.
    pub fn paragraph(&mut self, locator: &Locator, mut text: &str) -> bool {
        while !text.is_empty() {
            let (head, tail) = split_block(text);
            if !self.block(Block {
                kind: BlockKind::Para,
                text: head.to_owned(),
                locator: locator.clone(),
                heading_path: Vec::new(),
                rows: Vec::new(),
            }) {
                return false;
            }
            text = tail;
        }
        true
    }

    fn block(&mut self, block: Block) -> bool {
        let text = self.text.saturating_add(block.text_bytes());
        if self.broken || self.blocks >= self.max_blocks || text > self.max_text {
            self.truncated = true;
            return false;
        }
        let Ok(line) = encode(&Message::Block(block)) else {
            self.broken = true;
            return false;
        };
        let stream = self.stream + line.len() as u64;
        if stream > self.max_stream {
            self.truncated = true;
            return false;
        }
        if io::stdout().lock().write_all(&line).is_err() {
            self.broken = true;
            return false;
        }
        self.blocks += 1;
        self.text = text;
        self.stream = stream;
        true
    }
}

/// The first block's worth of `text`, cut at a line or word end where there is one, and
/// the rest.
fn split_block(text: &str) -> (&str, &str) {
    if text.len() <= MAX_BLOCK_TEXT_BYTES {
        return (text, "");
    }
    let mut end = MAX_BLOCK_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = text[..end]
        .rfind('\n')
        .or_else(|| text[..end].rfind(' '))
        .filter(|&at| at > 0);
    match cut {
        // The separator itself is dropped.
        Some(at) => (&text[..at], &text[at + 1..]),
        None => text.split_at(end),
    }
}

fn encode(message: &Message) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    Ok(line)
}

fn say(message: &Message) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(&encode(message)?)?;
    out.flush()
}

fn fail(Failure(kind, detail): Failure) -> io::Result<ExitCode> {
    say(&Message::Failed {
        kind,
        detail: detail.to_owned(),
    })?;
    Ok(ExitCode::from(EXIT_FAILED as u8))
}

/// How a format reads a whole file.
pub type Extract = fn(&[u8], &mut Emitter) -> Result<Summary, Failure>;

/// Run one extraction over stdin and stdout.
#[must_use]
pub fn serve(format: Format, extract: Extract) -> ExitCode {
    // A panic's message can quote the document, and becomes a `Failed` below.
    panic::set_hook(Box::new(|_| {}));
    run(format, extract).unwrap_or(ExitCode::FAILURE)
}

fn run(format: Format, extract: Extract) -> io::Result<ExitCode> {
    let mut request = String::new();
    io::stdin()
        .lock()
        .take(REQUEST_BYTES)
        .read_line(&mut request)?;
    let request: Request = serde_json::from_str(&request)?;
    if request.protocol != PROTOCOL_VERSION {
        return Ok(ExitCode::FAILURE);
    }
    let limits = request.limits;
    if confine(limits.memory_bytes).is_err() {
        return fail(Failure(
            FailureKind::ConfinementUnavailable,
            "the sandbox could not be applied",
        ));
    }
    say(&Message::Hello {
        protocol: PROTOCOL_VERSION,
        extractor: ExtractorId {
            format,
            version: EXTRACTOR_VERSIONS[format as usize],
        },
        confinement: Confinement {
            network: Enforcement::Os,
        },
    })?;
    if request.input_bytes > limits.max_input_bytes {
        return fail(Failure(
            FailureKind::TooLarge,
            "larger than the input limit",
        ));
    }

    // One byte over, to see a file that grew.
    let expected = usize::try_from(request.input_bytes).unwrap_or(usize::MAX);
    let mut input = Vec::with_capacity(expected.saturating_add(1));
    io::stdin()
        .lock()
        .take(request.input_bytes.saturating_add(1))
        .read_to_end(&mut input)?;
    if input.len() != expected || blake3::hash(&input).to_hex().as_str() != request.hash {
        return fail(Failure(
            FailureKind::ContentChanged,
            "not the bytes asked for",
        ));
    }

    let mut emitter = Emitter {
        max_blocks: limits.max_blocks,
        max_text: limits.max_text_bytes,
        max_stream: limits.max_stream_bytes.saturating_sub(STREAM_RESERVE),
        blocks: 0,
        text: 0,
        stream: 0,
        truncated: false,
        broken: false,
    };
    // A parser that panics has met a file it cannot read: the same answer as an error.
    let summary = panic::catch_unwind(AssertUnwindSafe(|| extract(&input, &mut emitter)))
        .unwrap_or(Err(Failure(FailureKind::Malformed, "the parser gave up")));
    if emitter.broken {
        return Ok(ExitCode::FAILURE);
    }
    match summary {
        Ok(summary) => {
            say(&Message::Done(Done {
                blocks: emitter.blocks,
                page_count: summary.page_count,
                needs_ocr: summary.needs_ocr,
                truncated: emitter.truncated,
            }))?;
            Ok(ExitCode::from(EXIT_DONE as u8))
        }
        Err(failure) => fail(failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_split_at_word_ends_and_never_inside_a_character() {
        let words = "word ".repeat(20_000);
        let (head, tail) = split_block(&words);
        assert!(head.len() <= MAX_BLOCK_TEXT_BYTES && head.ends_with("word"));
        assert_eq!(head.len() + 1 + tail.len(), words.len());

        let solid = "é".repeat(MAX_BLOCK_TEXT_BYTES);
        let (head, tail) = split_block(&solid);
        assert!(head.len() <= MAX_BLOCK_TEXT_BYTES);
        assert_eq!(format!("{head}{tail}"), solid);
    }
}
