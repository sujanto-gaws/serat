//! A saved email: RFC 5322 with MIME (RFC 2045 to 2047, 2231). Each MIME part is
//! numbered from 1, depth first, the message itself being 1, and its blocks are
//! located `sec:n` (ADR-0024 Amendment 2 §2). Containers and parts that are not read
//! are counted. An attached message is one part, whatever is in it.
//!
//! The message's header is at `sec:1`: the subject as a level-1 heading, which is the
//! `heading_path` of all that follows, then `From`, `To`, `Cc`, `Date` and
//! `Message-ID`, one to a line. Of a `multipart/alternative` the plain text is read,
//! or else the HTML, through the EPUB worker's text pass ([`crate::html`]). Every
//! other container is read in order. A message attached to the message is read with
//! its header; one attached to that is not, and sets `truncated`.
//!
//! An attachment is never decoded: one line names it, with its type and size, and so
//! does every other part that has a name. Not
//! read: other headers (`Bcc` among them), preambles and epilogues, parts that are
//! neither plain text nor HTML, and unnamed inline parts. Nothing is decrypted and no
//! signature is checked.
//!
//! The ceilings below set `truncated`. A change to any of them needs a version bump.
//!
//! Serves: FR-BIN-05, FR-BIN-06, FR-BIN-07; threat-model.md T-06.

use std::borrow::Cow;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

use crate::contract::{Block, BlockKind, DocumentMeta, FailureKind, Locator, is_date};
use crate::epub;
use crate::html;
use crate::pptx::{PATH_BYTES, prefix};
use crate::worker::{Emitter, Failure, Summary, split_block};

/// Most MIME parts parsed, those of an attached message included.
const PARTS: u32 = 1_000;

/// Most bytes one part's body may decode to.
const PART_BYTES: usize = 16 * 1024 * 1024;

/// Most bytes all bodies together may decode to.
const TOTAL_BYTES: usize = 64 * 1024 * 1024;

/// Most bytes of one header block that are kept.
const HEADER_BYTES: usize = 1024 * 1024;

/// Longest header line, as it is folded, that is kept whole.
const LINE_BYTES: usize = 64 * 1024;

/// Deepest nesting of containers: a part this deep is read, its children are not.
const DEPTH: usize = 8;

/// Attached messages read: one inside the message, none inside that.
const MESSAGES: usize = 1;

/// Most bytes of an attachment's name that are shown.
const NAME_BYTES: usize = 1024;

/// Most parameters of one header field that are looked at.
const PARAMETERS: usize = 64;

/// The header fields that are read, by name in lower case.
const FIELDS: [&str; 9] = [
    "subject",
    "from",
    "to",
    "cc",
    "date",
    "message-id",
    "content-type",
    "content-transfer-encoding",
    "content-disposition",
];
const SUBJECT: usize = 0;
const FROM: usize = 1;
const DATE: usize = 4;
const CONTENT_TYPE: usize = 6;
const TRANSFER: usize = 7;
const DISPOSITION: usize = 8;

/// The first line of `bytes` without its end, and what follows it.
fn line(bytes: &[u8]) -> (&[u8], &[u8]) {
    let (line, rest) = match bytes.iter().position(|&b| b == b'\n') {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (bytes, &bytes[bytes.len()..]),
    };
    (line.strip_suffix(b"\r").unwrap_or(line), rest)
}

/// The fields of one header block, unfolded, each the first of its name.
#[derive(Default)]
struct Headers {
    fields: [Option<Vec<u8>>; FIELDS.len()],
    /// Lines that are header fields, whether or not they are kept.
    seen: usize,
}

impl Headers {
    /// The header block of `entity` and the body after its empty line.
    fn read<'a>(entity: &'a [u8], out: &mut Emitter) -> (Self, &'a [u8]) {
        let mut headers = Self::default();
        let mut rest = entity;
        let mut kept = 0;
        // The field a folded line continues.
        let mut current = None;
        while !rest.is_empty() {
            let (mut text, tail) = line(rest);
            rest = tail;
            if text.is_empty() {
                break;
            }
            if text.len() > LINE_BYTES {
                text = &text[..whole_characters(&text[..LINE_BYTES])];
                out.truncate();
            }
            let folded = matches!(text[0], b' ' | b'\t');
            let mut value = text;
            if !folded {
                current = None;
                let Some(colon) = text.iter().position(|&b| b == b':') else {
                    continue;
                };
                let name = text[..colon].trim_ascii_end();
                if name.is_empty() || !name.iter().all(u8::is_ascii_graphic) {
                    continue;
                }
                headers.seen += 1;
                current = FIELDS
                    .iter()
                    .position(|field| name.eq_ignore_ascii_case(field.as_bytes()))
                    .filter(|&at| headers.fields[at].is_none());
                value = &text[colon + 1..];
            }
            kept += text.len();
            if kept > HEADER_BYTES {
                out.truncate();
                current = None;
            }
            if let Some(at) = current {
                headers.fields[at]
                    .get_or_insert_default()
                    .extend_from_slice(value);
            }
        }
        (headers, rest)
    }

    fn raw(&self, field: usize) -> &[u8] {
        self.fields[field].as_deref().unwrap_or_default()
    }

    /// A field as one line of text, its encoded words decoded.
    fn text(&self, field: usize, out: &mut Emitter) -> String {
        one_line(&words(self.raw(field), out))
    }

    /// `Content-Type` in lower case, `None` if there is none or it names no type; and
    /// its parameters.
    fn content_type(&self, out: &mut Emitter) -> (Option<String>, Vec<(String, String)>) {
        let (value, parameters) = field(self.raw(CONTENT_TYPE), out);
        let value = value.to_ascii_lowercase();
        (value.contains('/').then_some(value), parameters)
    }
}

/// `text` with each control character a space, and no white space around it.
fn one_line(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().to_owned()
}

/// Bytes that name no charset: UTF-8 if they are that, or else windows-1252.
fn unlabelled(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0,
    }
}

/// `bytes` in the charset `label` names, and whether any of it is lost. An unknown one
/// is read as UTF-8.
fn charset_decoded<'a>(bytes: &'a [u8], label: &str) -> (Cow<'a, str>, bool) {
    // Mail that says ASCII often is not.
    if label.is_empty() || label.eq_ignore_ascii_case("us-ascii") {
        return (unlabelled(bytes), false);
    }
    // UTF-7 and UTF-32 are not decoded, and read as UTF-8 they are wrong with no byte
    // that shows it.
    let label = label.to_ascii_lowercase();
    let never = ["utf-7", "utf7", "utf-32", "utf32"]
        .iter()
        .any(|name| label.contains(name));
    let encoding = Encoding::for_label(label.as_bytes()).unwrap_or(UTF_8);
    let (text, _, replaced) = encoding.decode(bytes);
    (text, replaced || never)
}

/// [`charset_decoded`], with a loss setting `truncated`.
fn decoded<'a>(bytes: &'a [u8], label: &str, out: &mut Emitter) -> Cow<'a, str> {
    let (text, lost) = charset_decoded(bytes, label);
    if lost {
        out.truncate();
    }
    text
}

/// How many of `bytes` are left without a UTF-8 character that a cut split.
fn whole_characters(bytes: &[u8]) -> usize {
    // Only the end matters: a character is at most four bytes.
    let from = bytes.len().saturating_sub(4);
    let tail = &bytes[from..];
    let start = tail.iter().rposition(|&b| !(0x80..0xc0).contains(&b));
    match start.map(|at| (at, std::str::from_utf8(&tail[at..]))) {
        Some((at, Err(error))) if error.error_len().is_none() => from + at,
        _ => bytes.len(),
    }
}

fn is_identity(transfer: &str) -> bool {
    matches!(transfer, "" | "7bit" | "8bit" | "binary")
}

fn is_read(transfer: &str) -> bool {
    is_identity(transfer) || matches!(transfer, "base64" | "quoted-printable")
}

/// A body with its transfer encoding undone, at most `cap` bytes of it, and whether
/// there was more. `None` if the encoding is not one that is read.
fn transfer_decoded<'a>(
    body: &'a [u8],
    transfer: &str,
    cap: usize,
) -> Option<(Cow<'a, [u8]>, bool)> {
    let (mut bytes, cut) = match transfer {
        "base64" => {
            let (bytes, cut) = base64(body, cap);
            (Cow::Owned(bytes), cut)
        }
        "quoted-printable" => {
            let (bytes, cut) = quoted_printable(body, cap);
            (Cow::Owned(bytes), cut)
        }
        _ if is_identity(transfer) => (
            Cow::Borrowed(&body[..body.len().min(cap)]),
            body.len() > cap,
        ),
        _ => return None,
    };
    if cut {
        let whole = whole_characters(&bytes);
        match &mut bytes {
            Cow::Borrowed(slice) => *slice = &slice[..whole],
            Cow::Owned(vec) => vec.truncate(whole),
        }
    }
    Some((bytes, cut))
}

/// How much of a body is looked at first to see whether it is blank.
const GLANCE_BYTES: usize = 64 * 1024;

/// Whether a text part says nothing once decoded. Nothing is charged or flagged here:
/// that is for the reading.
fn blank(body: &[u8], transfer: &str, charset: &str) -> bool {
    let nothing = |cap| {
        transfer_decoded(body, transfer, cap).is_none_or(|(bytes, _)| {
            charset_decoded(&bytes, charset)
                .0
                .chars()
                // Zero-width spaces and joiners, and the byte-order mark, show nothing.
                .all(|c| {
                    c.is_whitespace()
                        || c.is_control()
                        || matches!(c, '\u{200b}'..='\u{200d}' | '\u{feff}')
                })
        })
    };
    nothing(GLANCE_BYTES) && (body.len() <= GLANCE_BYTES || nothing(PART_BYTES))
}

fn hex(byte: Option<&u8>) -> Option<u8> {
    let digit = char::from(*byte?).to_digit(16)?;
    u8::try_from(digit).ok()
}

/// `escape` and two hex digits are one byte; with `underscore`, `_` is a space.
/// Anything else stands for itself.
fn unescaped(text: &[u8], escape: u8, underscore: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == escape
            && let (Some(high), Some(low)) = (hex(text.get(at + 1)), hex(text.get(at + 2)))
        {
            bytes.push(high * 16 + low);
            at += 3;
        } else {
            bytes.push(if underscore && text[at] == b'_' {
                b' '
            } else {
                text[at]
            });
            at += 1;
        }
    }
    bytes
}

/// The encoded word at the start of `text`: its charset, its bytes and its length.
fn word(text: &[u8]) -> Option<(&str, Vec<u8>, usize)> {
    let rest = text.strip_prefix(b"=?")?;
    let charset = &rest[..rest.iter().position(|&b| b == b'?')?];
    let rest = &rest[charset.len() + 1..];
    let (&kind, rest) = rest.split_first()?;
    let rest = rest.strip_prefix(b"?")?;
    let encoded = &rest[..rest.iter().position(|&b| b == b'?')?];
    if rest.get(encoded.len() + 1) != Some(&b'=') {
        return None;
    }
    let length = 2 + charset.len() + 3 + encoded.len() + 2;
    // RFC 2231 adds a language after a `*`.
    let charset = std::str::from_utf8(charset).ok()?.split('*').next()?;
    let bytes = match kind {
        b'B' | b'b' => base64(encoded, usize::MAX).0,
        b'Q' | b'q' => unescaped(encoded, b'=', true),
        _ => return None,
    };
    Some((charset, bytes, length))
}

/// A header value with its encoded words decoded (RFC 2047). White space between two
/// of them is dropped, and those of one charset are decoded together, since mailers
/// split characters between them.
fn words(raw: &[u8], out: &mut Emitter) -> String {
    let mut text = String::new();
    let mut pending: Option<(&str, Vec<u8>)> = None;
    let mut plain = 0;
    let mut at = 0;
    while at < raw.len() {
        let Some((charset, bytes, length)) = word(&raw[at..]) else {
            at += 1;
            continue;
        };
        let between = &raw[plain..at];
        let adjacent = pending.is_some() && between.trim_ascii().is_empty();
        match &mut pending {
            Some((open, held)) if adjacent && open.eq_ignore_ascii_case(charset) => {
                held.extend_from_slice(&bytes);
            }
            _ => {
                if let Some((open, held)) = pending.take() {
                    text.push_str(&decoded(&held, open, out));
                }
                if !adjacent {
                    text.push_str(&unlabelled(between));
                }
                pending = Some((charset, bytes));
            }
        }
        at += length;
        plain = at;
    }
    if let Some((open, held)) = pending {
        text.push_str(&decoded(&held, open, out));
    }
    text.push_str(&unlabelled(&raw[plain..]));
    text
}

/// A structured field: what comes before its parameters, and the parameters by name in
/// lower case, those of RFC 2231 joined and decoded.
fn field(raw: &[u8], out: &mut Emitter) -> (String, Vec<(String, String)>) {
    let mut pieces: Vec<Vec<u8>> = vec![Vec::new()];
    let (mut quoted, mut escaped) = (false, false);
    for &b in raw {
        match b {
            _ if escaped => escaped = false,
            b'\\' if quoted => {
                escaped = true;
                continue;
            }
            b'"' => {
                quoted = !quoted;
                continue;
            }
            b';' if !quoted => {
                if pieces.len() > PARAMETERS {
                    out.truncate();
                    break;
                }
                pieces.push(Vec::new());
                continue;
            }
            _ => {}
        }
        if let Some(piece) = pieces.last_mut() {
            piece.push(b);
        }
    }
    let value = String::from_utf8_lossy(pieces[0].trim_ascii()).into_owned();
    let mut plain = Vec::new();
    // `name*`, `name*0` and `name*0*`: the number of the piece and whether it is
    // percent-encoded.
    let mut extended: Vec<(String, u32, bool, &[u8])> = Vec::new();
    for piece in &pieces[1..] {
        let Some(equals) = piece.iter().position(|&b| b == b'=') else {
            continue;
        };
        let name = String::from_utf8_lossy(piece[..equals].trim_ascii()).to_ascii_lowercase();
        let value = piece[equals + 1..].trim_ascii();
        match name.split_once('*') {
            None => plain.push((name, words(value, out))),
            Some((name, rest)) => {
                let encoded = rest.is_empty() || rest.ends_with('*');
                let number = rest.trim_end_matches('*');
                let Ok(number) = (if number.is_empty() {
                    Ok(0)
                } else {
                    number.parse()
                }) else {
                    continue;
                };
                extended.push((name.to_owned(), number, encoded, value));
            }
        }
    }
    extended.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    let mut joined = Vec::new();
    for run in extended.chunk_by(|a, b| a.0 == b.0) {
        let mut charset = String::new();
        let mut bytes = Vec::new();
        for (n, &(_, _, encoded, mut value)) in run.iter().enumerate() {
            if !encoded {
                bytes.extend_from_slice(value);
                continue;
            }
            // The first names the charset: `utf-8'en'...`.
            if n == 0 {
                let mut split = value.splitn(3, |&b| b == b'\'');
                if let (Some(named), Some(_), Some(rest)) =
                    (split.next(), split.next(), split.next())
                {
                    charset = String::from_utf8_lossy(named).into_owned();
                    value = rest;
                }
            }
            bytes.extend_from_slice(&unescaped(value, b'%', false));
        }
        let text = decoded(&bytes, &charset, out).into_owned();
        joined.push((run[0].0.clone(), text));
    }
    // RFC 2231's form wins over a plain one beside it.
    joined.append(&mut plain);
    (value, joined)
}

fn parameter<'a>(parameters: &'a [(String, String)], name: &str) -> Option<&'a str> {
    parameters
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, value)| value.as_str())
}

/// Base64 as mail writes it, at most `cap` bytes of it, and whether there was more.
/// What is not of the alphabet is passed over; padding ends a group, not the text.
fn base64(text: &[u8], cap: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::with_capacity((text.len() / 4 * 3 + 3).min(cap));
    let (mut bits, mut have) = (0u32, 0u32);
    for &b in text {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                (bits, have) = (0, 0);
                continue;
            }
            _ => continue,
        };
        bits = (bits << 6 | u32::from(value)) & 0x00ff_ffff;
        have += 6;
        if have >= 8 {
            have -= 8;
            if bytes.len() == cap {
                return (bytes, true);
            }
            bytes.push((bits >> have) as u8);
        }
    }
    (bytes, false)
}

/// Quoted-printable, at most `cap` bytes of it, and whether there was more.
fn quoted_printable(text: &[u8], cap: usize) -> (Vec<u8>, bool) {
    let mut bytes = Vec::with_capacity(text.len().min(cap));
    let mut rest = text;
    while !rest.is_empty() {
        let ended = rest.contains(&b'\n');
        let (encoded, tail) = line(rest);
        rest = tail;
        let encoded = encoded.trim_ascii_end();
        let (encoded, soft) = match encoded.strip_suffix(b"=") {
            Some(before) => (before, true),
            None => (encoded, false),
        };
        // A line may be the whole body: no more of it than could be kept.
        let room = cap - bytes.len();
        let kept = encoded.len().min(room.saturating_mul(3).saturating_add(3));
        let mut more = unescaped(&encoded[..kept], b'=', false);
        if ended && !soft {
            more.push(b'\n');
        }
        if more.len() > room || kept < encoded.len() {
            more.truncate(room);
            bytes.append(&mut more);
            return (bytes, true);
        }
        bytes.append(&mut more);
    }
    (bytes, false)
}

/// About how many bytes a body holds once decoded, without decoding it.
fn size(body: &[u8], transfer: &str) -> usize {
    if transfer == "base64" {
        let digits = body
            .iter()
            .filter(|&&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
            .count();
        digits / 4 * 3 + (digits % 4).saturating_sub(1)
    } else {
        body.len()
    }
}

/// The parts between the delimiter lines of `boundary`, at most [`PARTS`] and one of
/// them, and whether the closing delimiter was found.
fn split<'a>(body: &'a [u8], boundary: &str) -> (Vec<&'a [u8]>, bool) {
    let mut parts = Vec::new();
    let mut rest = body;
    let mut start = None;
    while !rest.is_empty() && parts.len() <= PARTS as usize {
        let at = body.len() - rest.len();
        let (text, tail) = line(rest);
        rest = tail;
        let Some(after) = text
            .strip_prefix(b"--")
            .and_then(|t| t.strip_prefix(boundary.as_bytes()))
        else {
            continue;
        };
        let after = after.trim_ascii_end();
        if !(after.is_empty() || after == b"--") {
            continue;
        }
        if let Some(from) = start {
            // The line break before a delimiter is the delimiter's.
            let part = &body[from..at.max(from)];
            let part = part.strip_suffix(b"\n").unwrap_or(part);
            parts.push(part.strip_suffix(b"\r").unwrap_or(part));
        }
        if after == b"--" {
            return (parts, true);
        }
        start = Some(body.len() - rest.len());
    }
    if let Some(from) = start
        && parts.len() <= PARTS as usize
    {
        parts.push(&body[from..]);
    }
    (parts, false)
}

/// What one part is, from its header.
struct Kind {
    /// The content type in lower case.
    mime: String,
    parameters: Vec<(String, String)>,
    transfer: String,
    attached: bool,
    /// The name the part gives itself, if any.
    name: Option<String>,
}

impl Kind {
    fn of(headers: &Headers, default: &str, out: &mut Emitter) -> Self {
        let (mime, parameters) = headers.content_type(out);
        let (disposition, given) = field(headers.raw(DISPOSITION), out);
        let transfer = String::from_utf8_lossy(headers.raw(TRANSFER).trim_ascii());
        let name = parameter(&given, "filename")
            .or_else(|| parameter(&parameters, "name"))
            .map(one_line)
            .filter(|name| !name.is_empty())
            .map(|name| {
                if name.len() > NAME_BYTES {
                    out.truncate();
                }
                prefix(&name, NAME_BYTES).to_owned()
            });
        Self {
            mime: mime.unwrap_or_else(|| default.to_owned()),
            parameters,
            transfer: transfer.to_ascii_lowercase(),
            attached: disposition.eq_ignore_ascii_case("attachment"),
            name,
        }
    }

    /// Text that is the message's own.
    fn is_body(&self) -> bool {
        !self.attached && matches!(self.mime.as_str(), "text/plain" | "text/html")
    }
}

/// Which child of a `multipart/alternative` is wanted: 2 has plain text, 1 HTML.
fn rank(entity: &[u8], depth: usize, out: &mut Emitter) -> u8 {
    let (headers, body) = Headers::read(entity, out);
    let kind = Kind::of(&headers, "text/plain", out);
    if kind.mime.starts_with("multipart/") && depth < DEPTH {
        let Some(boundary) = parameter(&kind.parameters, "boundary") else {
            return 0;
        };
        let children = split(body, boundary).0;
        children
            .into_iter()
            .map(|child| rank(child, depth + 1, out))
            .max()
            .unwrap_or(0)
    } else if !kind.is_body() {
        0
    } else if kind.mime == "text/html" {
        u8::from(!body.trim_ascii().is_empty())
    } else {
        let charset = parameter(&kind.parameters, "charset").unwrap_or_default();
        if blank(body, &kind.transfer, charset) {
            0
        } else {
            2
        }
    }
}

/// Where in the message a part is.
#[derive(Clone)]
struct Place {
    depth: usize,
    /// Attached messages around it.
    messages: usize,
    /// The number of the attached message it is in.
    within: Option<u32>,
    /// The subjects above it.
    path: Vec<String>,
    /// Its text is wanted: it is not another form of what is read elsewhere.
    read: bool,
}

struct Walk<'o> {
    out: &'o mut Emitter,
    /// Parts numbered so far.
    number: u32,
    /// Parts parsed so far.
    parts: u32,
    /// What bodies may still decode to.
    budget: usize,
    /// Nothing more will be taken.
    done: bool,
}

impl Walk<'_> {
    fn block(&mut self, kind: BlockKind, section: u32, path: &[String], mut text: &str) {
        while !self.done && !text.is_empty() {
            let (head, tail) = split_block(text);
            if !head.trim().is_empty() {
                self.done = !self.out.block(Block {
                    kind,
                    text: head.to_owned(),
                    locator: Locator::Section { section },
                    heading_path: path.to_vec(),
                    rows: Vec::new(),
                });
            }
            text = tail;
        }
    }

    /// The subject and the other header lines of a message; `path` gains the subject.
    fn header(&mut self, headers: &Headers, section: u32, level: u8, path: &mut Vec<String>) {
        let subject = headers.text(SUBJECT, self.out);
        if !subject.is_empty() {
            self.block(BlockKind::Heading { level }, section, path, &subject);
            path.push(prefix(&subject, PATH_BYTES).to_owned());
        }
        let mut lines = String::new();
        for (at, label) in ["From", "To", "Cc", "Date", "Message-ID"]
            .iter()
            .enumerate()
        {
            let value = headers.text(FROM + at, self.out);
            if !value.is_empty() {
                if !lines.is_empty() {
                    lines.push('\n');
                }
                lines.push_str(label);
                lines.push_str(": ");
                lines.push_str(&value);
            }
        }
        self.block(BlockKind::Para, section, path, &lines);
    }

    /// A body with its transfer encoding undone, within the ceilings. `None`, and
    /// `truncated`, if the encoding is not read.
    fn body<'a>(&mut self, body: &'a [u8], transfer: &str) -> Option<Cow<'a, [u8]>> {
        let decoded = transfer_decoded(body, transfer, PART_BYTES.min(self.budget));
        let Some((bytes, cut)) = decoded else {
            // Such as `x-uuencode`: not read as if it were text.
            self.out.truncate();
            return None;
        };
        if cut {
            self.out.truncate();
        }
        self.budget = self.budget.saturating_sub(bytes.len());
        Some(bytes)
    }

    fn text(&mut self, kind: &Kind, body: &[u8], section: u32, path: &[String]) {
        let Some(bytes) = self.body(body, &kind.transfer) else {
            return;
        };
        let charset = parameter(&kind.parameters, "charset").unwrap_or_default();
        let text = decoded(&bytes, charset, self.out);
        if kind.mime == "text/html" {
            if !self.done {
                let (document, cut) = html::document(&text);
                if cut {
                    self.out.truncate();
                }
                self.done = !epub::emit(self.out, section, document, path);
            }
        } else {
            let text: String = text
                .chars()
                .filter(|&c| c != '\r')
                .map(|c| match c {
                    '\n' | '\t' => c,
                    c if c.is_control() => ' ',
                    c => c,
                })
                .collect();
            self.block(
                BlockKind::Para,
                section,
                path,
                text.trim_matches('\n').trim_end(),
            );
        }
    }

    /// The line that names an attachment. Its body is not decoded.
    fn attachment(&mut self, kind: &Kind, body: &[u8], section: u32, path: &[String]) {
        let name = kind.name.as_deref().unwrap_or("(no name)");
        let line = format!(
            "Attachment: {name} ({}, {} bytes)",
            prefix(&one_line(&kind.mime), NAME_BYTES),
            size(body, &kind.transfer)
        );
        self.block(BlockKind::Para, section, path, &line);
    }

    fn children(&mut self, kind: &Kind, body: &[u8], place: &Place) {
        if place.depth >= DEPTH {
            self.out.truncate();
            return;
        }
        let Some(boundary) = parameter(&kind.parameters, "boundary").filter(|b| !b.is_empty())
        else {
            self.out.truncate();
            return;
        };
        let (children, closed) = split(body, boundary);
        // A message cut short, or a container with no part in it.
        if !closed {
            self.out.truncate();
        }
        // Encrypted: its parts are counted and not read.
        let locked = kind.mime == "multipart/encrypted";
        if locked {
            self.out.truncate();
        }
        // The last of the best, as RFC 2046 orders them. With none, all are read: there
        // is nothing to double, and what cannot be read is then flagged.
        let chosen = if kind.mime == "multipart/alternative" {
            children
                .iter()
                .enumerate()
                .map(|(at, child)| (rank(child, place.depth + 1, self.out), at))
                .max()
                .filter(|&(rank, _)| rank > 0)
                .map(|(_, at)| at)
        } else {
            None
        };
        let default = if kind.mime == "multipart/digest" {
            "message/rfc822"
        } else {
            "text/plain"
        };
        for (at, child) in children.into_iter().enumerate() {
            let inner = Place {
                depth: place.depth + 1,
                read: place.read && !locked && chosen.is_none_or(|chosen| chosen == at),
                ..place.clone()
            };
            self.entity(child, default, inner);
        }
    }

    /// One part with its header.
    fn entity(&mut self, entity: &[u8], default: &str, place: Place) {
        if let Some(section) = self.count(place.within) {
            let (headers, body) = Headers::read(entity, self.out);
            self.part(&headers, body, default, section, place);
        }
    }

    /// Count a part, and say where it is located. `None` past the ceiling.
    fn count(&mut self, within: Option<u32>) -> Option<u32> {
        if self.done || self.parts >= PARTS {
            self.out.truncate();
            return None;
        }
        self.parts += 1;
        Some(within.unwrap_or_else(|| {
            self.number += 1;
            self.number
        }))
    }

    fn part(&mut self, headers: &Headers, body: &[u8], default: &str, section: u32, place: Place) {
        let kind = Kind::of(headers, default, self.out);
        let container = kind.mime.starts_with("multipart/");
        let message = kind.mime == "message/rfc822";
        // Attached or inline, a message is read.
        let opened = message
            && place.read
            && place.messages < MESSAGES
            && place.depth < DEPTH
            && is_read(&kind.transfer);
        // Every named part is listed, whether or not its text is read; and so is what
        // is attached without a name and not opened.
        if kind.name.is_some() || (kind.attached && !container && !opened) {
            self.attachment(&kind, body, section, &place.path);
        }
        if container {
            self.children(&kind, body, &place);
        } else if opened {
            // Nothing is decoded to open a message that is not encoded, so only its
            // parts spend from the body ceilings.
            let bytes = if is_identity(&kind.transfer) {
                Some(Cow::Borrowed(body))
            } else {
                self.body(body, &kind.transfer)
            };
            let Some(bytes) = bytes else { return };
            let (headers, body) = Headers::read(&bytes, self.out);
            let mut inner = Place {
                depth: place.depth + 1,
                messages: place.messages + 1,
                within: Some(section),
                ..place
            };
            self.header(&headers, section, 2, &mut inner.path);
            if self.count(inner.within).is_some() {
                self.part(&headers, body, "text/plain", section, inner);
            }
        } else if message {
            if place.read {
                self.out.truncate();
            }
        } else if kind.is_body() {
            if place.read {
                self.text(&kind, body, section, &place.path);
            }
        } else if matches!(
            kind.mime.as_str(),
            "application/pkcs7-mime" | "application/x-pkcs7-mime"
        ) {
            // What an S/MIME envelope holds cannot be read here.
            self.out.truncate();
        }
    }
}

/// `+hhmm` as the contract writes an offset.
fn numeric_zone(zone: &str) -> Option<String> {
    let sign = zone.get(..1).filter(|s| matches!(*s, "+" | "-"))?;
    let digits = zone
        .get(1..)
        .filter(|d| d.len() == 4 && d.bytes().all(|b| b.is_ascii_digit()))?;
    Some(format!("{sign}{}:{}", &digits[..2], &digits[2..]))
}

/// An RFC 5322 date as the contract's: with no known offset it is the day alone.
/// `None` if it is not a date.
fn date(text: &str) -> Option<String> {
    // Comments may stand anywhere.
    let mut depth = 0usize;
    let plain: String = text
        .chars()
        .map(|c| match c {
            '(' => {
                depth += 1;
                ' '
            }
            ')' => {
                depth = depth.saturating_sub(1);
                ' '
            }
            _ if depth > 0 => ' ',
            // The day of the week ends in a comma.
            ',' => ' ',
            c => c,
        })
        .collect();
    let mut words = plain.split_ascii_whitespace();
    let mut day = words.next()?;
    if day.starts_with(|c: char| c.is_ascii_alphabetic()) {
        day = words.next()?;
    }
    let number = |text: &str| -> Option<u32> {
        let digits = text.len() <= 4 && text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse().ok()).flatten()
    };
    let day = number(day)?;
    let month = words.next()?.get(..3)?.to_ascii_lowercase();
    let months = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let month = months.iter().position(|&m| m == month)? + 1;
    let year = words.next()?;
    if year.len() < 2 {
        return None;
    }
    let year = number(year)?
        + match year.len() {
            2 if year < "50" => 2000,
            2 | 3 => 1900,
            _ => 0,
        };
    let day = format!("{year:04}-{month:02}-{day:02}");
    let whole = words.next().and_then(|time| {
        let mut clock = time.split(':');
        let hour = number(clock.next()?)?;
        let minute = number(clock.next()?)?;
        let second = clock.next().map_or(Some(0), number)?;
        let zone = words.next()?;
        let offset = match zone.to_ascii_uppercase().as_str() {
            // "No zone is known" (RFC 5322 §3.3).
            "-0000" => return None,
            // Some write `GMT +0700`: the offset is what is meant.
            "GMT" | "UT" | "UTC" | "Z" => words
                .next()
                .and_then(numeric_zone)
                .unwrap_or_else(|| "Z".to_owned()),
            "EDT" => "-04:00".to_owned(),
            "EST" | "CDT" => "-05:00".to_owned(),
            "CST" | "MDT" => "-06:00".to_owned(),
            "MST" | "PDT" => "-07:00".to_owned(),
            "PST" => "-08:00".to_owned(),
            _ => numeric_zone(zone)?,
        };
        Some(format!("{day}T{hour:02}:{minute:02}:{second:02}{offset}"))
    });
    whole
        .filter(|whole| is_date(whole))
        .or_else(|| is_date(&day).then_some(day))
}

/// Read a whole EML file.
///
/// # Errors
///
/// It has no header field, so it is not a message (`Malformed`).
pub fn extract(input: &[u8], out: &mut Emitter) -> Result<Summary, Failure> {
    let mut message = input.strip_prefix(b"\xef\xbb\xbf").unwrap_or(input);
    // The line an mbox puts before a message.
    if message.starts_with(b"From ") {
        message = line(message).1;
    }
    let (headers, body) = Headers::read(message, out);
    if headers.seen == 0 {
        return Err(Failure(FailureKind::Malformed, "not an email"));
    }
    let meta = DocumentMeta {
        title: Some(headers.text(SUBJECT, out)),
        author: Some(headers.text(FROM, out)),
        created: date(&headers.text(DATE, out)),
        modified: None,
    };
    let mut walk = Walk {
        out,
        number: 0,
        parts: 0,
        budget: TOTAL_BYTES,
        done: false,
    };
    let mut place = Place {
        depth: 1,
        messages: 0,
        within: None,
        path: Vec::new(),
        read: true,
    };
    if let Some(section) = walk.count(None) {
        walk.header(&headers, section, 1, &mut place.path);
        walk.part(&headers, body, "text/plain", section, place);
    }
    Ok(Summary {
        page_count: None,
        needs_ocr: false,
        meta,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mail_date_is_rfc_3339_or_nothing() {
        for (written, sent) in [
            (
                "Fri, 25 Dec 2026 16:05:09 +0700",
                "2026-12-25T16:05:09+07:00",
            ),
            ("25 Dec 2026 16:05 -0330", "2026-12-25T16:05:00-03:30"),
            ("Fri,25 Dec 26 16:05:09 GMT", "2026-12-25T16:05:09Z"),
            (
                "1 Jan 99 00:00:00 EST (New York)",
                "1999-01-01T00:00:00-05:00",
            ),
            ("Fri, 25 Dec 2026 16:05:09 -0000", "2026-12-25"),
            ("Fri, 25 Dec 2026 16:05:09", "2026-12-25"),
            ("25 December 2026", "2026-12-25"),
            ("25 Dec 2026 99:00:00 +0000", "2026-12-25"),
            ("25 Dec 2026 16:05 GMT +0700", "2026-12-25T16:05:00+07:00"),
        ] {
            assert_eq!(date(written).as_deref(), Some(sent), "{written}");
        }
        for bad in [
            "",
            "yesterday",
            "32 Dec 2026",
            "25 Foo 2026",
            "25 Dec",
            "é é é é",
            "25 Dec 5",
        ] {
            assert_eq!(date(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_body_is_decoded_no_further_than_the_cap() {
        assert_eq!(base64(b"aGVs\r\nbG8=", 99), (b"hello".to_vec(), false));
        assert_eq!(base64(b"aGVsbG8=", 5), (b"hello".to_vec(), false));
        assert_eq!(base64(b"aGVsbG8=", 4), (b"hell".to_vec(), true));
        // Two encodings run together.
        assert_eq!(base64(b"aGk=aGk=", 99), (b"hihi".to_vec(), false));
        let text = b"a=3Db =\r\nc  \r\nd=ZZ=\n";
        assert_eq!(quoted_printable(text, 99), (b"a=b c\nd=ZZ".to_vec(), false));
        assert_eq!(quoted_printable(text, 3), (b"a=b".to_vec(), true));
        assert_eq!(size(b"aGVs\r\nbG8=", "base64"), 5);
        // A cut does not leave half a character.
        for (text, kept) in [("a\u{e9}", 3), ("a", 1), ("", 0)] {
            assert_eq!(whole_characters(text.as_bytes()), kept);
        }
        assert_eq!(whole_characters(b"a\xf0\x9f\x98"), 1);
        assert_eq!(whole_characters(b"caf\xe9 "), 5);
    }
}
