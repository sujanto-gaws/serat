//! What the zipped formats share (DOCX #307, XLSX #314, PPTX #320, EPUB #323): the zip
//! package, its XML parts read under a cap, and the Office core properties.
//!
//! A part is inflated as it is parsed, and no further than its cap. A package has no
//! document type declaration (OPC forbids one), so one is `Malformed`, and no entity
//! but XML's own five and character references is ever expanded. An EPUB's XHTML is the
//! one dialect apart ([`walk_xhtml`]).
//!
//! Serves: FR-BIN-05, FR-BIN-07, NFR-SEC-03; ADR-0024 Amendment 4; threat-model.md T-06.

use std::borrow::Cow;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek};

use ::zip::ZipArchive;
use ::zip::result::ZipError;
use quick_xml::Reader;
use quick_xml::escape::{resolve_html5_entity, resolve_xml_entity};
use quick_xml::events::{BytesStart, Event};

use crate::contract::{DocumentMeta, FailureKind, is_date};
use crate::worker::Failure;

/// Most bytes a main part (a document, a sheet, a slide, the shared strings) may
/// inflate to. It is parsed as it inflates, so this bounds time and the longest single piece of XML. A change needs a version bump.
pub(crate) const PART_BYTES: u64 = 64 * 1024 * 1024;

/// The same for the styles, the relationships, a workbook, a presentation and the core
/// properties.
pub(crate) const SIDE_PART_BYTES: u64 = 4 * 1024 * 1024;

/// Deepest XML nesting read; a real document nests a few tens.
const DEPTH: usize = 256;

/// Most bytes of one metadata field that are kept. Far over every ceiling.
const META_BYTES: usize = 64 * 1024;

/// The start of an OLE compound file, which is what a password-protected DOCX is.
pub(crate) const OLE: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";

pub(crate) const DOCTYPE: Failure = Failure(FailureKind::Malformed, "a document type declaration");

pub(crate) const BROKEN_XML: Failure = Failure(FailureKind::Malformed, "not readable XML");

pub(crate) type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

/// What of the XML a part's reader is told.
pub(crate) enum Node<'a> {
    /// An element's local name. An empty element is opened and closed.
    Open(&'a [u8], &'a BytesStart<'a>),
    Close(&'a [u8]),
    Text(&'a str),
}

/// At most `left` bytes of `inner`, noting whether there was more. What is read is
/// taken from `budget` as it is read, so a part that fails has spent it too.
struct Capped<'a, R> {
    inner: R,
    left: u64,
    budget: &'a mut u64,
    cut: bool,
}

impl<R: Read> Read for Capped<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            self.cut = self.cut || self.inner.read(&mut [0])? > 0;
            return Ok(0);
        }
        let most = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = self.inner.read(&mut buf[..most])?;
        self.left -= read as u64;
        *self.budget -= read as u64;
        Ok(read)
    }
}

/// Parse one XML part, at most `cap` bytes of it, telling `on` of each node until it
/// says to stop. `true` if the part was longer than `cap`. `None` if there is no such
/// part.
pub(crate) fn walk<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    cap: u64,
    on: impl FnMut(Node<'_>) -> bool,
) -> Result<Option<bool>, Failure> {
    walk_within(archive, name, cap, &mut { u64::MAX }, on)
}

/// [`walk`], for parts that also share a `budget`: what this one inflates is taken
/// from it, whether or not the reading ends in an error, and the part is cut where the
/// budget ends.
pub(crate) fn walk_within<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    cap: u64,
    budget: &mut u64,
    on: impl FnMut(Node<'_>) -> bool,
) -> Result<Option<bool>, Failure> {
    parse(archive, name, cap, budget, false, on)
}

/// [`walk_within`] for an EPUB content document. XHTML may open with a document type
/// declaration, which is passed over and never fetched; one with an internal subset,
/// where entities are declared, is `Malformed` all the same. HTML's named entities are
/// known without any declaration.
pub(crate) fn walk_xhtml<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    cap: u64,
    budget: &mut u64,
    on: impl FnMut(Node<'_>) -> bool,
) -> Result<Option<bool>, Failure> {
    parse(archive, name, cap, budget, true, on)
}

fn parse<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    cap: u64,
    budget: &mut u64,
    xhtml: bool,
    mut on: impl FnMut(Node<'_>) -> bool,
) -> Result<Option<bool>, Failure> {
    let part = match archive.by_name(name) {
        Ok(part) => part,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_failure(&e)),
    };
    let capped = Capped {
        inner: part,
        left: cap.min(*budget),
        budget,
        cut: false,
    };
    let mut part = BufReader::new(capped);
    // OOXML allows UTF-16, which is not read.
    let start = part.fill_buf().map_err(|_| BROKEN_XML)?;
    if start.starts_with(b"\xff\xfe") || start.starts_with(b"\xfe\xff") {
        return Err(Failure(FailureKind::Unsupported, "UTF-16 is not read"));
    }
    let mut xml = Reader::from_reader(part);
    xml.config_mut().expand_empty_elements = true;
    let mut buf = Vec::new();
    let mut depth = 0usize;
    loop {
        buf.clear();
        let event = match xml.read_event_into(&mut buf) {
            Ok(event) => event,
            // The cap can fall inside a tag.
            Err(_) if xml.get_ref().get_ref().cut => return Ok(Some(true)),
            Err(_) => return Err(BROKEN_XML),
        };
        let go = match event {
            Event::Start(start) => {
                depth += 1;
                if depth > DEPTH {
                    return Err(Failure(FailureKind::Malformed, "XML nested too deeply"));
                }
                on(Node::Open(start.local_name().into_inner(), &start))
            }
            Event::End(end) => {
                depth = depth.checked_sub(1).ok_or(BROKEN_XML)?;
                on(Node::Close(end.local_name().into_inner()))
            }
            Event::Text(text) => on(Node::Text(&text.xml10_content().map_err(|_| BROKEN_XML)?)),
            Event::CData(text) => on(Node::Text(&text.xml10_content().map_err(|_| BROKEN_XML)?)),
            Event::GeneralRef(entity) => {
                match entity.resolve_char_ref().map_err(|_| BROKEN_XML)? {
                    Some(c) => on(Node::Text(c.encode_utf8(&mut [0; 4]))),
                    None => {
                        let name = entity.decode().map_err(|_| BROKEN_XML)?;
                        let known = if xhtml {
                            resolve_html5_entity(&name)
                        } else {
                            resolve_xml_entity(&name)
                        };
                        on(Node::Text(known.ok_or(Failure(
                            FailureKind::Malformed,
                            "an undeclared entity",
                        ))?))
                    }
                }
            }
            Event::DocType(doctype) if !xhtml || doctype.contains(&b'[') => return Err(DOCTYPE),
            Event::Eof => {
                let cut = xml.get_ref().get_ref().cut;
                // A part that stops with elements open was cut short.
                if depth > 0 && !cut {
                    return Err(BROKEN_XML);
                }
                return Ok(Some(cut));
            }
            _ => true,
        };
        if !go {
            return Ok(Some(false));
        }
    }
}

pub(crate) fn zip_failure(error: &ZipError) -> Failure {
    match error {
        ZipError::UnsupportedArchive(what) if *what == ZipError::PASSWORD_REQUIRED => {
            Failure(FailureKind::Encrypted, "needs a password")
        }
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            Failure(FailureKind::Unsupported, "a kind of zip that is not read")
        }
        _ => Failure(FailureKind::Malformed, "not a readable zip"),
    }
}

/// The attribute with this local name, as it is written.
pub(crate) fn attribute(start: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    start
        .attributes()
        .map_while(Result::ok)
        .find(|a| a.key.local_name().into_inner() == name)
        .and_then(|a| String::from_utf8(a.value.into_owned()).ok())
}

/// The package's main document: the target of its `officeDocument` relationship, or
/// `usual`, where the format's own application puts it; and whether the relationships were past their cap, so that the
/// name may have been missed.
pub(crate) fn main_part(archive: &mut Archive<'_>, usual: &str) -> Result<(String, bool), Failure> {
    let mut target = None;
    let cut = walk(archive, "_rels/.rels", SIDE_PART_BYTES, |node| {
        if let Node::Open(b"Relationship", start) = node
            && attribute(start, b"Type").is_some_and(|t| t.ends_with("/officeDocument"))
        {
            target = attribute(start, b"Target");
        }
        target.is_none()
    })? == Some(true);
    let Some(target) = target else {
        return Ok((usual.to_owned(), cut));
    };
    // Relative to the package's root, however that is written.
    let mut path = target.as_str();
    while let Some(rest) = path.strip_prefix('/').or_else(|| path.strip_prefix("./")) {
        path = rest;
    }
    Ok((path.to_owned(), cut))
}

/// `text` with no control character but line breaks and tabs, and no white space
/// around it.
pub(crate) fn tidy(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// The attribute with this local name, its character references resolved.
pub(crate) fn value(start: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    attribute(start, name).map(|raw| {
        // XML's own only, whatever features quick-xml is built with.
        quick_xml::escape::unescape_with(&raw, resolve_xml_entity)
            .map(Cow::into_owned)
            .unwrap_or(raw)
    })
}

/// One entry of a part's relationships.
pub(crate) struct Relationship {
    pub(crate) id: String,
    pub(crate) kind: String,
    /// The entry it names.
    pub(crate) path: String,
}

/// `target` as an entry name: from the package's root, or beside the part whose
/// directory is `directory`, `.` and `..` resolved. It is only ever looked up.
pub(crate) fn resolve(directory: &str, target: &str) -> String {
    let base = if target.starts_with('/') {
        ""
    } else {
        directory
    };
    let mut segments = Vec::new();
    for segment in base.split('/').chain(target.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            name => segments.push(name),
        }
    }
    segments.join("/")
}

/// The relationships of the part `of`, those to outside the package left out, and
/// whether they were cut. What they inflate is taken from `budget`. No part, none.
pub(crate) fn relationships(
    archive: &mut Archive<'_>,
    of: &str,
    budget: &mut u64,
) -> Result<(Vec<Relationship>, bool), Failure> {
    let (directory, file) = of.split_at(of.rfind('/').map_or(0, |at| at + 1));
    let mut found = Vec::new();
    let name = format!("{directory}_rels/{file}.rels");
    let cut = walk_within(archive, &name, SIDE_PART_BYTES, budget, |node| {
        if let Node::Open(b"Relationship", start) = node
            && value(start, b"TargetMode").is_none_or(|mode| mode != "External")
            && let Some(id) = value(start, b"Id")
            && let Some(kind) = value(start, b"Type")
            && let Some(target) = value(start, b"Target")
        {
            let path = resolve(directory, &target);
            found.push(Relationship { id, kind, path });
        }
        true
    })?;
    Ok((found, cut == Some(true)))
}

/// A W3CDTF date as the contract's: with no offset it is the day alone, and fractions
/// of a second are dropped. `None` for less than a whole day.
pub(crate) fn date(text: &str) -> Option<String> {
    let text = text.trim();
    let whole = match text.split_once('.') {
        Some((start, rest)) => {
            let offset = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            format!("{start}{offset}")
        }
        None => text.to_owned(),
    };
    if is_date(&whole) {
        return Some(whole);
    }
    let day = text.get(..10)?;
    (text.as_bytes().get(10) == Some(&b'T') && is_date(day)).then(|| day.to_owned())
}

/// The core properties. What is missing or unreadable is left out.
pub(crate) fn metadata(archive: &mut Archive<'_>) -> DocumentMeta {
    let mut fields: [String; 4] = Default::default();
    let mut current = None;
    // A broken part keeps what was read before the break.
    let _ = walk(archive, "docProps/core.xml", SIDE_PART_BYTES, |node| {
        match node {
            Node::Open(name, _) => {
                let names: [&[u8]; 4] = [b"title", b"creator", b"created", b"modified"];
                current = names.iter().position(|&n| n == name);
                // Several authors are one line.
                if current == Some(1) && !fields[1].is_empty() {
                    fields[1].push_str("; ");
                }
            }
            Node::Close(_) => current = None,
            Node::Text(text) => {
                if let Some(at) = current
                    && fields[at].len() + text.len() <= META_BYTES
                {
                    fields[at].push_str(text);
                }
            }
        }
        true
    });
    let [title, author, created, modified] = fields;
    DocumentMeta {
        title: Some(title),
        author: Some(author),
        created: date(&created),
        modified: date(&modified),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_core_date_is_rfc_3339_or_nothing() {
        for (written, sent) in [
            ("2026-01-02T03:04:05Z", "2026-01-02T03:04:05Z"),
            (
                "2026-01-02T03:04:05.1234567+07:00",
                "2026-01-02T03:04:05+07:00",
            ),
            (" 2026-01-02 ", "2026-01-02"),
            ("2026-01-02T03:04:05", "2026-01-02"),
            ("2026-01-02T03:04Z", "2026-01-02"),
        ] {
            assert_eq!(date(written).as_deref(), Some(sent), "{written}");
        }
        for bad in ["", "2026", "2026-13-01", "2026-01-0é", "yesterday.5"] {
            assert_eq!(date(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_capped_reader_says_that_there_was_more() {
        for (cap, cut) in [(3, true), (6, false), (9, false)] {
            let mut budget = 100;
            let mut capped = Capped {
                inner: &b"abcdef"[..],
                left: cap,
                budget: &mut budget,
                cut: false,
            };
            let mut read = Vec::new();
            capped.read_to_end(&mut read).expect("read");
            assert_eq!(capped.cut, cut, "{cap}");
            assert_eq!(budget, 100 - read.len() as u64);
        }
    }
}
