//! PDF text, one paragraph block per page, located by the physical page (`p:n`).
//!
//! Read: the text operators of each page's content streams and of the form XObjects
//! they draw, mapped to Unicode by the font's `ToUnicode` map or encoding. Text in a
//! font that maps to no Unicode, a composite (`Type0`) font with neither a usable
//! `ToUnicode` map nor a predefined Unicode CMap above all, is left out and the result
//! says so (`truncated`): its codes are glyph numbers, not characters. Not read:
//! images (no OCR), form fields, annotations, the outline and the document
//! information dictionary, for which the contract has no field.
//!
//! Words and lines are inferred from the text operators, not measured from glyph
//! widths, and follow the order of the content stream.
//!
//! The parser is `lopdf` (extraction-sandbox.md §Dependencies). Everything here runs
//! confined, so what it must get right is that a limit it hits is reported
//! (`truncated`) and not read as an absence of text.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::collections::HashMap;

use lopdf::content::{Content, ContentOperations};
use lopdf::{Dictionary, Document, Encoding, Error, LoadOptions, Object, Stream};

use crate::contract::{FailureKind, Locator};
use crate::worker::{Emitter, Failure, Summary};

/// Most bytes one compressed stream may expand to, and most content read for one page.
/// A constant of the extractor: changing it needs a version bump.
const STREAM_BYTES: usize = 64 * 1024 * 1024;

/// How deep form XObjects are followed.
const FORM_DEPTH: u8 = 4;

/// Most forms drawn for one page, so that forms drawing each other run out.
const FORMS_PER_PAGE: u32 = 4096;

/// Most `q` saves of the font that are kept; real pages nest a few deep.
const SAVED_FONTS: usize = 256;

/// A move along the line wider than this, in thousandths of the text size, inside a
/// `TJ` array is a space between words.
const SPACE_KERN: f32 = 100.0;

/// Read a whole PDF.
///
/// # Errors
///
/// It is not a PDF this reads: `Encrypted`, `Unsupported` or `Malformed`.
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    let options = LoadOptions {
        max_decompressed_size: Some(STREAM_BYTES),
        ..LoadOptions::default()
    };
    // An empty user password, which only restricts permissions, is tried by the load.
    let doc = Document::load_mem_with_options(input, options).map_err(|e| failure(&e))?;
    if doc.is_encrypted() {
        return Err(Failure(FailureKind::Encrypted, "needs a password"));
    }
    let pages = doc.get_pages();
    if pages.is_empty() {
        return Err(Failure(FailureKind::Malformed, "no readable page"));
    }
    let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);

    let mut fonts = HashMap::new();
    for (number, id) in pages {
        let mut page = Page {
            doc: &doc,
            fonts: &mut fonts,
            content_left: STREAM_BYTES,
            forms_left: FORMS_PER_PAGE,
            text_cap: out.text_left(),
            text: String::new(),
            cut: false,
            line_y: 0.0,
            scale: 1.0,
            shown_y: 0.0,
            moved: false,
            broke: false,
        };
        let (inline, referred) = doc.get_page_resources(id).unwrap_or_default();
        let resources: Vec<&Dictionary> = inline
            .into_iter()
            .chain(
                referred
                    .into_iter()
                    .filter_map(|id| doc.get_dictionary(id).ok()),
            )
            .collect();
        let mut content = Vec::new();
        for stream in doc
            .get_page_contents(id)
            .into_iter()
            .filter_map(|id| doc.get_object(id).and_then(Object::as_stream).ok())
        {
            page.append(stream, &mut content);
        }
        page.interpret(&content, &resources, None, 0);
        if page.cut {
            out.truncate();
        }
        if !out.paragraph(&Locator::Page { page: number }, &tidy(&page.text)) {
            break;
        }
    }
    Ok(Summary {
        page_count: Some(count),
        // A page with something left out is not known to have no text.
        needs_ocr: out.blocks() == 0 && !out.truncated(),
    })
}

fn failure(error: &Error) -> Failure {
    match error {
        Error::InvalidPassword => Failure(FailureKind::Encrypted, "needs a password"),
        Error::UnsupportedSecurityHandler(_) | Error::Decryption(_) => {
            Failure(FailureKind::Unsupported, "an encryption that is not read")
        }
        Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. }) => Failure(
            FailureKind::Unsupported,
            "a compressed stream past the size read",
        ),
        _ => Failure(FailureKind::Malformed, "not a readable PDF"),
    }
}

/// Fonts already read, by the address of their dictionary in the loaded document.
type Fonts<'a> = HashMap<usize, Option<Encoding<'a>>>;

struct Page<'a, 'f> {
    doc: &'a Document,
    fonts: &'f mut Fonts<'a>,
    content_left: usize,
    forms_left: u32,
    text_cap: usize,
    text: String,
    /// Something was left out.
    cut: bool,
    /// The current text line's height, and the one last written on.
    line_y: f32,
    scale: f32,
    shown_y: f32,
    moved: bool,
    broke: bool,
}

impl<'a> Page<'a, '_> {
    /// Add a stream's decoded bytes, inside what is left for this page.
    fn append(&mut self, stream: &Stream, to: &mut Vec<u8>) {
        match stream.decompressed_content_with_limit(self.content_left) {
            Ok(data) => {
                self.content_left -= data.len().min(self.content_left);
                to.extend_from_slice(&data);
                // Operators do not run across streams without white space.
                to.push(b'\n');
            }
            Err(_) => self.cut = true,
        }
    }

    fn resolve(&self, object: &'a Object) -> Option<&'a Object> {
        self.doc.dereference(object).ok().map(|(_, object)| object)
    }

    /// `/<kind>/<name>` in the first resources that have it.
    fn resource(
        &self,
        resources: &[&'a Dictionary],
        kind: &[u8],
        name: &[u8],
    ) -> Option<&'a Object> {
        resources.iter().find_map(|dict| {
            let dict: &'a Dictionary = dict;
            let entry = self.resolve(dict.get(kind).ok()?)?.as_dict().ok()?;
            self.resolve(entry.get(name).ok()?)
        })
    }

    /// Where the font's encoding is kept, having read it if it is new.
    fn font(&mut self, resources: &[&'a Dictionary], name: &[u8]) -> Option<usize> {
        let font: &'a Dictionary = self.resource(resources, b"Font", name)?.as_dict().ok()?;
        let key = std::ptr::from_ref(font) as usize;
        let doc = self.doc;
        let cut = &mut self.cut;
        self.fonts.entry(key).or_insert_with(|| {
            let encoding = font
                .get_font_encoding_with_limit(doc, STREAM_BYTES)
                .inspect_err(|_| *cut = true)
                .ok()?;
            // For a composite font lopdf falls back to a one-byte encoding when the
            // `ToUnicode` map is missing or unreadable, which gives wrong characters.
            let composite = matches!(font.get(b"Subtype").and_then(Object::as_name), Ok(b"Type0"));
            let one_byte = matches!(
                encoding,
                Encoding::OneByteEncoding(_) | Encoding::Differences(_)
            );
            (!(composite && one_byte)).then_some(encoding)
        });
        Some(key)
    }

    /// `font` is the one in force where the content starts, which a form inherits.
    fn interpret(
        &mut self,
        content: &[u8],
        resources: &[&'a Dictionary],
        mut font: Option<usize>,
        depth: u8,
    ) {
        let mut saved = Vec::new();
        // Operations after one that does not parse are lost, as to any viewer.
        let operations: ContentOperations = <Content>::decode_iter(content);
        for operation in operations.map_while(Result::ok) {
            if self.text.len() > self.text_cap {
                self.cut = true;
                return;
            }
            let operands = &operation.operands;
            let number = |at: usize| {
                operands
                    .get(at)
                    .and_then(|o: &Object| o.as_float().ok())
                    .filter(|n: &f32| n.is_finite())
            };
            match operation.operator.as_str() {
                // The font is part of the graphics state.
                "q" if saved.len() < SAVED_FONTS => saved.push(font),
                "Q" => font = saved.pop().unwrap_or(font),
                "BT" => {
                    (self.line_y, self.scale) = (0.0, 1.0);
                    self.moved = true;
                }
                "Tf" => {
                    font = operands
                        .first()
                        .and_then(|o| o.as_name().ok())
                        .and_then(|name| self.font(resources, name));
                }
                "Td" | "TD" => {
                    self.line_y += number(1).unwrap_or(0.0) * self.scale;
                    self.moved = true;
                }
                "Tm" => {
                    self.scale = number(3).unwrap_or(1.0);
                    self.line_y = number(5).unwrap_or(0.0);
                    self.moved = true;
                }
                "T*" => self.broke = true,
                "Tj" | "TJ" => self.show(font, operands.first()),
                "'" | "\"" => {
                    self.broke = true;
                    self.show(font, operands.last());
                }
                "Do" => {
                    if let Some(name) = operands.first().and_then(|o| o.as_name().ok()) {
                        self.form(resources, name, font, depth);
                    }
                }
                _ => {}
            }
        }
    }

    fn show(&mut self, font: Option<usize>, operand: Option<&Object>) {
        let Some(operand) = operand else { return };
        let Some(Some(encoding)) = font.and_then(|key| self.fonts.get(&key)) else {
            self.cut = true;
            return;
        };
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            if self.broke || (self.line_y - self.shown_y).abs() > 0.5 {
                self.text.push('\n');
            } else if self.moved {
                self.text.push(' ');
            }
        }
        (self.shown_y, self.moved, self.broke) = (self.line_y, false, false);
        let parts = match operand {
            Object::Array(parts) => parts.as_slice(),
            one => std::slice::from_ref(one),
        };
        for part in parts {
            if self.text.len() > self.text_cap {
                self.cut = true;
                return;
            }
            match part {
                // An encoding lopdf does not read fails here.
                Object::String(bytes, _) => {
                    let start = self.text.len();
                    if encoding.write_to_string(bytes, &mut self.text).is_err() {
                        self.cut = true;
                    }
                    // A code a partial map leaves out comes back as U+FFFD.
                    if self.text[start..].contains(char::REPLACEMENT_CHARACTER) {
                        let mapped = self.text.split_off(start);
                        self.text
                            .extend(mapped.chars().filter(|&c| c != char::REPLACEMENT_CHARACTER));
                        self.cut = true;
                    }
                }
                other => {
                    if other.as_float().is_ok_and(|n| n < -SPACE_KERN) {
                        self.text.push(' ');
                    }
                }
            }
        }
    }

    /// Draw a form XObject: its own content, with its own resources if it has them.
    fn form(&mut self, resources: &[&'a Dictionary], name: &[u8], font: Option<usize>, depth: u8) {
        let Some(Ok(form)) = self
            .resource(resources, b"XObject", name)
            .map(Object::as_stream)
        else {
            return;
        };
        if !matches!(
            form.dict.get(b"Subtype").and_then(Object::as_name),
            Ok(b"Form")
        ) {
            return;
        }
        if depth >= FORM_DEPTH || self.forms_left == 0 {
            self.cut = true;
            return;
        }
        self.forms_left -= 1;
        let own = form
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|r| self.resolve(r))
            .and_then(|r| r.as_dict().ok());
        let mut content = Vec::new();
        self.append(form, &mut content);
        self.broke = true;
        match own {
            Some(own) => self.interpret(&content, &[own], font, depth + 1),
            None => self.interpret(&content, resources, font, depth + 1),
        }
        self.broke = true;
    }
}

/// One space between words, one newline between lines, no control characters.
fn tidy(text: &str) -> String {
    let mut tidy = String::with_capacity(text.len());
    for line in text.split('\n') {
        let mut first = true;
        for word in line.split(|c: char| c.is_whitespace() || c.is_control()) {
            if word.is_empty() {
                continue;
            }
            if !tidy.is_empty() {
                tidy.push(if first { '\n' } else { ' ' });
            }
            tidy.push_str(word);
            first = false;
        }
    }
    tidy
}
