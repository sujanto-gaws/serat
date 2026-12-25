//! HTML as mail programs write it, read into the EPUB worker's text pass
//! ([`crate::epub::Document`], #323): that pass decides what is text, a line, a heading
//! or a cell. This is only the reader before it, since mail is seldom well-formed XML:
//! void and unclosed elements, unquoted attributes, a bare `&`.
//!
//! As in an EPUB, nothing is declared, expanded from the file, or fetched: a document
//! type declaration is passed over, internal subset and all, and the only references
//! resolved are numeric ones and the fixed WHATWG names ([`crate::entities`]). The
//! content of `script`, `style` and `title` is dropped, and so is every attribute.
//!
//! What never ends is bounded and reported: a comment, a declaration, a CDATA section
//! or a tag with an unclosed quote then ends at its first `>`. A tag with no `>`, and a
//! `script`, `style` or `title` with no end tag, take the rest of the text.
//!
//! Serves: FR-BIN-05, NFR-SEC-03; threat-model.md T-06.

use crate::entities;
use crate::epub::{Document, is_block};

/// Most elements open at once; deeper tags are passed over and their text is kept.
const DEPTH: usize = 256;

/// Longest element name and reference name looked at; the longest reference in the
/// list is 31.
const NAME_BYTES: usize = 32;

struct Tree {
    document: Document,
    open: Vec<Vec<u8>>,
}

impl Tree {
    /// Close the element at `at` and all that opened inside it.
    fn close_from(&mut self, at: usize) {
        while self.open.len() > at {
            if let Some(name) = self.open.pop() {
                self.document.close(&name);
            }
        }
    }

    /// Close the nearest of `names` that no element of `within` stands before.
    fn close_nearest(&mut self, names: &[&[u8]], within: &[&[u8]]) {
        for at in (0..self.open.len()).rev() {
            let open = self.open[at].as_slice();
            if names.contains(&open) {
                return self.close_from(at);
            }
            if within.contains(&open) {
                return;
            }
        }
    }

    fn start(&mut self, name: Vec<u8>, closed: bool) {
        // The pass is given its own: a second would end the body early.
        if matches!(name.as_slice(), b"html" | b"head" | b"body") {
            return;
        }
        // HTML leaves these end tags out.
        match name.as_slice() {
            b"li" => self.close_nearest(&[b"li"], &[b"ul", b"ol", b"table"]),
            b"tr" => self.close_nearest(&[b"tr"], &[b"table"]),
            b"td" | b"th" => self.close_nearest(&[b"td", b"th"], &[b"tr", b"table"]),
            other => {
                let heading = matches!(other, [b'h', b'1'..=b'6']);
                if (heading || is_block(other) || other == b"table")
                    && self.open.last().is_some_and(|last| {
                        last == b"p" || (heading && matches!(last[..], [b'h', b'1'..=b'6']))
                    })
                {
                    self.close_from(self.open.len() - 1);
                }
            }
        }
        let void = matches!(
            name.as_slice(),
            b"area"
                | b"base"
                | b"br"
                | b"col"
                | b"embed"
                | b"hr"
                | b"img"
                | b"input"
                | b"link"
                | b"meta"
                | b"param"
                | b"source"
                | b"track"
                | b"wbr"
        );
        if void || closed {
            self.document.open(&name);
            self.document.close(&name);
        } else if self.open.len() < DEPTH {
            self.document.open(&name);
            self.open.push(name);
        }
    }

    /// A stray end tag is passed over; one does not reach out of its table or cell.
    fn end(&mut self, name: &[u8]) {
        if name == b"br" {
            return self.start(name.to_vec(), true);
        }
        let within: &[&[u8]] = match name {
            b"table" => &[],
            b"tr" | b"td" | b"th" => &[b"table"],
            _ => &[b"table", b"td", b"th"],
        };
        self.close_nearest(&[name], within);
    }

    fn text(&mut self, mut text: &str) {
        while let Some(at) = text.find('&') {
            self.document.text(&text[..at]);
            text = &text[at + 1..];
            match reference(text) {
                Some((resolved, length)) => {
                    self.document.text(&resolved);
                    text = &text[length..];
                }
                None => self.document.text("&"),
            }
        }
        self.document.text(text);
    }
}

/// What the reference after a `&` stands for, and how many bytes it takes.
fn reference(after: &str) -> Option<(String, usize)> {
    let bytes = after.as_bytes();
    let numeric = bytes.first() == Some(&b'#');
    let from = usize::from(numeric);
    let end = bytes[from..]
        .iter()
        .take(NAME_BYTES + 1)
        .position(|b| !b.is_ascii_alphanumeric())
        .map_or((bytes.len()).min(from + NAME_BYTES + 1), |at| from + at);
    let name = &after[from..end];
    let semicolon = bytes.get(end) == Some(&b';');
    let length = end + usize::from(semicolon);
    if numeric {
        let (digits, radix) = match name.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (name, 10),
        };
        let code = u32::from_str_radix(digits, radix).ok()?;
        // HTML reads the C1 range as windows-1252.
        let c = match u8::try_from(code) {
            Ok(byte @ 0x80..=0x9f) => encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(&[byte])
                .0
                .chars()
                .next()?,
            _ => char::from_u32(code).unwrap_or('\u{fffd}'),
        };
        return Some((c.to_string(), length));
    }
    // A few names are honoured without their `;`, as browsers do.
    let legacy = ["amp", "lt", "gt", "quot", "nbsp", "copy", "reg"];
    if !(semicolon || legacy.contains(&name)) {
        return None;
    }
    entities::named(name).map(|value| (value.to_owned(), length))
}

/// Where the tag that starts `rest` ends, after its `>`; and whether it closed itself.
/// `None` if the text ends inside it, or a quote opens that nothing closes: `last`
/// holds how far from the end of the text the last `"` and `\'` stand.
fn tag_end(rest: &[u8], last: [usize; 2]) -> Option<(usize, bool)> {
    let mut quote = None;
    // The last byte was an `=`, but for white space: a quote here opens a value.
    let mut value = false;
    for (at, &b) in rest.iter().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None => match b {
                b'>' => return Some((at + 1, at > 0 && rest[at - 1] == b'/')),
                b'"' | b'\'' if value => {
                    if rest.len() - at <= last[usize::from(b == b'\'')] {
                        return None;
                    }
                    quote = Some(b);
                    value = false;
                }
                b'=' => value = true,
                _ if b.is_ascii_whitespace() => {}
                _ => value = false,
            },
        }
    }
    None
}

/// Where `</name` next stands, in any case.
fn end_tag_at(text: &str, name: &[u8]) -> Option<usize> {
    text.match_indices("</").map(|(at, _)| at).find(|at| {
        text.as_bytes()[at + 2..]
            .get(..name.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(name))
    })
}

/// Read `html` into the text pass, and say whether any of it was passed over for never
/// ending.
pub(crate) fn document(html: &str) -> (Document, bool) {
    let mut cut = false;
    // How far from the end each closer last stands: looked for once, so that openers
    // without one cost no search each.
    let from_end = |closer: &str| html.rfind(closer).map_or(0, |at| html.len() - at);
    let quotes = [from_end("\""), from_end("'")];
    let (comment_end, section_end) = (from_end("-->"), from_end("]>"));
    let mut tree = Tree {
        document: Document::default(),
        open: Vec::new(),
    };
    tree.document.open(b"html");
    tree.document.open(b"body");
    let mut rest = html;
    let mut text_from = 0;
    while let Some(found) = rest[text_from..].find('<') {
        let at = text_from + found;
        let after = &rest[at + 1..];
        let closing = after.starts_with('/');
        let named = &after[usize::from(closing)..];
        if named.starts_with(|c: char| c.is_ascii_alphabetic()) {
            tree.text(&rest[..at]);
            let length = named
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(named.len());
            let name: Vec<u8> = named.as_bytes()[..length.min(NAME_BYTES)].to_ascii_lowercase();
            let tag = &named.as_bytes()[length..];
            let (end, closed) = match tag_end(tag, quotes) {
                Some(end) => end,
                None => {
                    cut = true;
                    let Some(end) = tag.iter().position(|&b| b == b'>') else {
                        rest = "";
                        break;
                    };
                    (end + 1, false)
                }
            };
            rest = &named[length + end..];
            if closing {
                tree.end(&name);
            } else if matches!(name.as_slice(), b"script" | b"style" | b"title") {
                // Its end tag is then a stray one.
                let found = end_tag_at(rest, &name);
                cut |= found.is_none();
                rest = found.map_or("", |at| &rest[at..]);
            } else {
                tree.start(name, closed);
            }
        } else if let Some(comment) = after.strip_prefix("!--") {
            tree.text(&rest[..at]);
            // `<!-->` and `<!--->` are whole comments.
            let empty = [">", "->"].iter().find_map(|e| comment.strip_prefix(e));
            let closed = || {
                // Searched for only if a closer stands somewhere after here.
                let ahead = comment_end > 0 && comment.len() >= comment_end;
                let end = ahead.then(|| comment.find("-->")).flatten()?;
                Some(&comment[end + 3..])
            };
            rest = empty.or_else(closed).unwrap_or_else(|| {
                cut = true;
                comment.find('>').map_or("", |end| &comment[end + 1..])
            });
        } else if closing || after.starts_with(['!', '?']) {
            tree.text(&rest[..at]);
            let mut end = after.find('>').map(|end| end + 1);
            // A document type declaration's internal subset holds `>` of its own.
            if let Some(first) = end
                && after.starts_with('!')
                && after[..first].contains('[')
            {
                if section_end > 0 && after.len() >= section_end {
                    end = after.find("]>").map(|end| end + 2);
                } else {
                    cut = true;
                }
            }
            cut |= end.is_none();
            rest = end.map_or("", |end| &after[end..]);
        } else {
            // A `<` that opens nothing is text.
            text_from = at + 1;
            continue;
        }
        text_from = 0;
    }
    tree.text(rest);
    tree.close_from(0);
    tree.document.close(b"body");
    tree.document.close(b"html");
    tree.document.finish();
    (tree.document, cut)
}
