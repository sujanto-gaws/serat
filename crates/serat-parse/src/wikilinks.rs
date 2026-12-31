//! Wikilinks (`[[Note]]`), embeds (`![[Note]]`) and tags (`#tag`).
//!
//! None of these three are CommonMark, and comrak's own wikilink extension does not
//! cover the shape Obsidian actually writes: it has no notion of `![[embed]]`, and
//! it does not split `Note#Heading` or `Note#^block-ref` into a target and a
//! fragment — the whole bracket content becomes one opaque URL. So all three are
//! found here, by scanning the raw bytes directly, which is also what lets one
//! scanner produce byte-accurate `range`s for all of them without a second pass
//! through comrak's inline tree to re-locate what it already saw.
//!
//! Scoped deliberately: `exclude` keeps this out of frontmatter, out of fenced code /
//! HTML blocks and out of *inline* code spans (`` `#not a tag` ``), whose ranges the
//! caller takes from comrak's inline tree (task #145; Obsidian indexes nothing inside
//! a code span). The exclusion applies at a match's *start*: `[[a `b` c]]` still links,
//! with the span inside the link text, because the link begins outside any span.

use std::borrow::Cow;

use serat_core::{ByteRange, Link, LinkKind, LinkTarget};

/// A set of byte ranges, asked whether it covers an offset.
pub(crate) struct Ranges(Vec<ByteRange>);

impl Ranges {
    pub(crate) fn new(ranges: &[ByteRange]) -> Self {
        Self(merged(ranges))
    }

    pub(crate) fn contains(&self, offset: usize) -> bool {
        excluded(&self.0, offset)
    }
}

/// Every wikilink, embed and tag in `text`, outside of `exclude`d ranges.
pub(crate) fn scan(text: &str, exclude: &[ByteRange]) -> Vec<Link> {
    let exclude = &merged(exclude);
    let bytes = text.as_bytes();
    let mut links = Vec::new();
    let mut i = 0;
    // Where the last tag ended: a `#` there opens the next one.
    let mut tag_end = 0;
    while i < bytes.len() {
        if excluded(exclude, i) {
            i += 1;
            continue;
        }
        // An escaped character opens nothing.
        if bytes[i] == b'\\' && bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) {
            i += 2;
            continue;
        }
        if bytes[i] == b'#'
            && (i == tag_end || may_open_tag(&bytes[..i]))
            && let Some((tag, end)) = tag_at(bytes, i)
        {
            links.push(Link {
                kind: LinkKind::Tag,
                target: LinkTarget::note(tag),
                range: ByteRange::new(i, end),
                block_ord: None,
            });
            i = end;
            tag_end = end;
            continue;
        }
        if bytes[i] == b'['
            && bytes.get(i + 1) == Some(&b'[')
            && let Some((link, end)) = bracket_link(text, i, false)
        {
            links.push(link);
            i = end;
            continue;
        }
        if bytes[i] == b'!'
            && bytes.get(i + 1) == Some(&b'[')
            && bytes.get(i + 2) == Some(&b'[')
            && let Some((link, end)) = bracket_link(text, i + 1, true)
        {
            links.push(Link {
                range: ByteRange::new(i, link.range.end),
                ..link
            });
            i = end;
            continue;
        }
        i += 1;
    }
    links
}

fn excluded(exclude: &[ByteRange], offset: usize) -> bool {
    // `exclude` is sorted and disjoint (see `merged`): the only candidate is the last
    // range starting at or before `offset`.
    let after = exclude.partition_point(|range| range.start <= offset);
    after > 0 && offset < exclude[after - 1].end
}

/// `exclude` sorted by start with overlapping or touching ranges joined, so
/// [`excluded`] is a binary search rather than a scan of every range per byte (a note
/// with thousands of code spans would otherwise be quadratic).
fn merged(exclude: &[ByteRange]) -> Vec<ByteRange> {
    let mut sorted = exclude.to_vec();
    sorted.sort_by_key(|range| range.start);
    let mut out: Vec<ByteRange> = Vec::with_capacity(sorted.len());
    for range in sorted {
        match out.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => out.push(range),
        }
    }
    out
}

/// Whether a `#` after `before` can open a tag (architecture §9.3, ruling for task
/// #402). Not after an ASCII letter or digit, `/`, `&` or `](`, which is where the
/// part after `#` in an address stands. A letter outside ASCII does not count: Chinese
/// and Japanese are written without spaces.
fn may_open_tag(before: &[u8]) -> bool {
    let joined = before
        .last()
        .is_some_and(|&byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'&'));
    !joined && !before.ends_with(b"](")
}

/// A tag starting at `text[start]` (which is `#`), or `None` if what follows is not
/// tag-shaped — most commonly an ATX heading (`# Heading`, a literal space right
/// after `#`) or a bare `#` followed by a digit (Obsidian tags may not be entirely
/// numeric; requiring a leading letter or underscore is the simple version of that
/// rule).
fn tag_at(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let first = *bytes.get(start + 1)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut end = start + 1;
    while let Some(&byte) = bytes.get(end) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'/') {
            end += 1;
        } else {
            break;
        }
    }
    let tag = std::str::from_utf8(&bytes[start + 1..end]).ok()?.to_owned();
    Some((tag, end))
}

/// A `[[...]]` occurrence starting at `text[start]` (the first `[`), or `None` if no
/// `]]` comes before the next `[`, the next blank line or the end of `text`. It may
/// run over a single line break.
fn bracket_link(text: &str, start: usize, embed: bool) -> Option<(Link, usize)> {
    let bytes = text.as_bytes();
    let inner_start = start + 2;
    let close = find_close(bytes, inner_start)?;
    // A link written over a line break says the same with CRLF as with LF.
    let inner = &text[inner_start..close];
    let inner = if inner.contains('\r') {
        Cow::Owned(inner.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(inner)
    };
    if inner.is_empty() {
        // An empty [[]] names nothing.
        return None;
    }

    let (target_part, alias) = match inner.split_once('|') {
        // A table cell writes the pipe as `\|`, and that backslash is not part of the
        // target. Outside a table it is read the same, so that moving a link in or
        // out of one does not change what it names. The range stays the file's bytes.
        Some((target, alias)) => (
            target.strip_suffix('\\').unwrap_or(target),
            Some(alias.trim().to_owned()),
        ),
        None => (&*inner, None),
    };

    let (note, heading, block_ref) = split_target(target_part.trim());

    let end = close + 2;
    Some((
        Link {
            kind: if embed {
                LinkKind::Embed
            } else {
                LinkKind::Wikilink
            },
            target: LinkTarget {
                note,
                heading,
                block_ref,
                alias,
            },
            range: ByteRange::new(start, end),
            block_ord: None,
        },
        end,
    ))
}

/// The byte offset of the `]]` closing a wikilink opened at `inner_start`, if one
/// exists before the text ends. Does not cross a blank line, which ends a wikilink
/// search as it ends a paragraph, so an unrelated `[[` early in a file cannot swallow
/// everything after it looking for a `]]` that was never meant to close it. A line
/// ends with LF, CRLF or a lone CR, and is blank if it holds nothing but spaces, tabs
/// and the `>` of a quote (#397).
///
/// A `[` before the `]]` also ends the search: that was not a wikilink (most often two
/// adjacent single-bracket links, "[a][[b]]", which are comrak's). Ending there, and
/// not rejecting what was found, keeps [`scan`] linear: no byte is searched from two
/// openers that have another `[` between them (task #387).
fn find_close(bytes: &[u8], inner_start: usize) -> Option<usize> {
    let mut i = inner_start;
    // Whether the line so far is blank. The one the link opens on is not.
    let mut blank = false;
    while i + 1 < bytes.len() {
        #[cfg(test)]
        tests::SEARCHED.with(|n| n.set(n.get() + 1));
        match bytes[i] {
            b'[' => return None,
            b']' if bytes[i + 1] == b']' => return Some(i),
            // The LF after it ends the line.
            b'\r' if bytes[i + 1] == b'\n' => {}
            b'\n' | b'\r' => {
                if blank {
                    return None;
                }
                blank = true;
            }
            b' ' | b'\t' | b'>' => {}
            _ => blank = false,
        }
        i += 1;
    }
    None
}

/// Split `Note#Heading` or `Note#^block-ref` into their parts. A bare `#^` with
/// nothing before it names the current note, which is written here as an empty
/// `note` — `serat-index`'s resolution is unaffected either way, since an empty
/// path resolves to nothing today (self-references are a later phase).
fn split_target(target: &str) -> (String, Option<String>, Option<String>) {
    match target.split_once('#') {
        Some((note, fragment)) if fragment.starts_with('^') => (
            note.trim_end().to_owned(),
            None,
            Some(fragment[1..].to_owned()),
        ),
        Some((note, fragment)) => (note.trim_end().to_owned(), Some(fragment.to_owned()), None),
        None => match target.split_once('^') {
            Some((note, id)) => (note.trim_end().to_owned(), None, Some(id.to_owned())),
            None => (target.to_owned(), None, None),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Bytes [`find_close`] has looked at on this thread.
        pub(super) static SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The bytes searched for a `]]` while `text` is scanned.
    fn searched(text: &str) -> usize {
        SEARCHED.set(0);
        scan(text, &[]);
        SEARCHED.get()
    }

    /// Task #387 (NFR-REL-01, NFR-PRF-04): 200 KB of `[` took 9 s. Work is counted, not
    /// time: at most two looks at a byte, at any size.
    #[test]
    fn the_search_for_a_close_is_linear_in_the_text() {
        type Shape = fn(usize) -> String;
        let shapes: [Shape; 6] = [
            |n| "[".repeat(n),
            |n| "[[".repeat(n / 2),
            |n| "![[".repeat(n / 3),
            |n| format!("{}{}", "[".repeat(n / 2), "]".repeat(n / 2)),
            |n| "[[a ".repeat(n / 4),
            |n| format!("[[{}", "a ".repeat(n / 2)),
        ];
        for (nth, shape) in shapes.iter().enumerate() {
            for n in [1_000, 100_000] {
                let text = shape(n);
                let work = searched(&text);
                // Above zero: the count is of the search that runs, not of one left
                // unused.
                assert!(
                    work > 0 && work <= 2 * text.len(),
                    "shape {nth}, {n} bytes: {work}"
                );
            }
        }
    }

    /// The count above sees only [`find_close`]'s own loop, so one look at the clock
    /// too: 2 MB of `[[` is milliseconds when linear and minutes when not, whatever
    /// does the searching.
    #[test]
    fn two_megabytes_of_openers_are_scanned_in_seconds() {
        let text = "[[".repeat(1 << 20);
        let started = std::time::Instant::now();
        assert!(scan(&text, &[]).is_empty());
        let taken = started.elapsed();
        assert!(taken < std::time::Duration::from_secs(20), "{taken:?}");
    }

    #[test]
    fn a_bare_wikilink_names_a_note() {
        let links = scan("See [[Meeting Notes]] for details.", &[]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Wikilink);
        assert_eq!(links[0].target.note, "Meeting Notes");
        assert_eq!(links[0].target.alias, None);
    }

    #[test]
    fn an_embed_is_distinguished_from_a_wikilink() {
        let links = scan("![[diagram.png]]", &[]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, LinkKind::Embed);
        assert_eq!(links[0].target.note, "diagram.png");
        // The range covers the leading "!" too, and "![[diagram.png]]" is 16 bytes.
        assert_eq!(links[0].range, ByteRange::new(0, 16));
    }

    #[test]
    fn an_alias_is_split_from_the_target() {
        let links = scan("[[Meeting Notes|last week's meeting]]", &[]);
        assert_eq!(links[0].target.note, "Meeting Notes");
        assert_eq!(
            links[0].target.alias.as_deref(),
            Some("last week's meeting")
        );
    }

    /// Task #408: a table cell writes the alias's pipe as `\|`, and the backslash is no
    /// part of the name. It is read so wherever the link stands.
    #[test]
    fn the_backslash_of_an_escaped_pipe_is_not_part_of_the_target() {
        for (text, note, heading, block_ref, alias) in [
            (r"[[Note\|name]]", "Note", None, None, Some("name")),
            (r"![[x.png\|100]]", "x.png", None, None, Some("100")),
            (r"[[N#H\|al]]", "N", Some("H"), None, Some("al")),
            (r"[[N#^id\|al]]", "N", None, Some("id"), Some("al")),
            (r"[[Note \|name]]", "Note", None, None, Some("name")),
            // Only the one that escapes the pipe: the other belongs to the name.
            (r"[[Note\\|name]]", r"Note\", None, None, Some("name")),
            // With no alias no pipe is escaped, so a name may end in one.
            (r"[[Note\]]", r"Note\", None, None, None),
            // A backslash that does not stand before the pipe stays.
            (r"[[Note\ |name]]", r"Note\", None, None, Some("name")),
        ] {
            let links = scan(text, &[]);
            let target = &links[0].target;
            assert_eq!(
                (
                    target.note.as_str(),
                    target.heading.as_deref(),
                    target.block_ref.as_deref(),
                    target.alias.as_deref(),
                ),
                (note, heading, block_ref, alias),
                "{text}"
            );
            assert_eq!(links[0].range, ByteRange::new(0, text.len()), "{text}");
        }
    }

    #[test]
    fn a_heading_fragment_is_split_from_the_note() {
        let links = scan("[[Project#Status]]", &[]);
        assert_eq!(links[0].target.note, "Project");
        assert_eq!(links[0].target.heading.as_deref(), Some("Status"));
        assert_eq!(links[0].target.block_ref, None);
    }

    #[test]
    fn a_block_ref_fragment_is_split_from_the_note() {
        let links = scan("[[Project#^abc123]]", &[]);
        assert_eq!(links[0].target.note, "Project");
        assert_eq!(links[0].target.block_ref.as_deref(), Some("abc123"));
        assert_eq!(links[0].target.heading, None);
    }

    #[test]
    fn a_tag_is_found() {
        let links = scan("This is #important and #project/serat work.", &[]);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].kind, LinkKind::Tag);
        assert_eq!(links[0].target.note, "important");
        assert_eq!(links[1].target.note, "project/serat");
    }

    #[test]
    fn an_atx_heading_marker_is_not_a_tag() {
        let links = scan("# Heading\n## Another\ncontent #real-tag\n", &[]);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target.note, "real-tag");
    }

    #[test]
    fn a_purely_numeric_hash_is_not_a_tag() {
        let links = scan("issue #1234 needs a #fix\n", &[]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target.note, "fix");
    }

    fn range(start: usize, end: usize) -> ByteRange {
        ByteRange::new(start, end)
    }

    #[test]
    fn merged_sorts_and_joins_touching_and_overlapping_ranges_and_keeps_empty_ones_harmless() {
        let out = merged(&[
            range(20, 25),
            range(0, 5),
            range(5, 8),   // touches the first
            range(22, 30), // overlaps the 20..25
            range(40, 40), // zero-length
            range(2, 3),   // inside the first
        ]);
        assert_eq!(out, vec![range(0, 8), range(20, 30), range(40, 40)]);
        assert!(excluded(&out, 0) && excluded(&out, 7) && !excluded(&out, 8));
        assert!(excluded(&out, 29) && !excluded(&out, 30));
        assert!(!excluded(&out, 40), "a zero-length range excludes nothing");
        assert!(merged(&[]).is_empty() && !excluded(&[], 0));
    }

    #[test]
    fn a_wikilink_whose_text_holds_a_code_span_still_links() {
        // The span excludes only matches that *start* inside it.
        let links = scan("[[a `b` c]]", &[range(4, 7)]);
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(links[0].target.note, "a `b` c");
    }

    #[test]
    fn an_excluded_range_is_skipped() {
        let text = "```\n#not-a-tag [[not a link]]\n```\n#real-tag";
        let excluded = ByteRange::new(0, 34); // the fenced block, roughly
        let links = scan(text, &[excluded]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target.note, "real-tag");
    }

    #[test]
    fn an_unclosed_wikilink_is_not_reported() {
        let links = scan("Some [[unfinished", &[]);
        assert!(links.is_empty());
    }

    #[test]
    fn a_wikilink_does_not_search_across_a_blank_line() {
        let links = scan("[[note\n\nmore text]] and [[a real one]]", &[]);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target.note, "a real one");
    }

    /// Each row of the ruling of task #415: what is written, and the links and tags
    /// read from it as `note#heading^block`.
    #[test]
    fn an_escaped_bang_leaves_a_link_not_an_embed() {
        assert_eq!(scan(r"\![[a]]", &[])[0].kind, LinkKind::Wikilink);
    }

    #[test]
    fn escapes_block_ids_and_open_brackets_read_as_ruled() {
        let rows: [(&str, &[&str]); 16] = [
            (r"\[[a]]", &[]),
            (r"\![[a]]", &["a"]),
            (r"!\[[a]]", &[]),
            (r"\#t", &[]),
            (r"\\[[a]]", &["a"]),
            (r"\\#t", &["t"]),
            (r"| x\|[[a]] |", &["a"]),
            (r"\\\[[a]]", &[]),
            ("[[a^x]]", &["a^x"]),
            ("[[a ^x]]", &["a^x"]),
            ("[[a^x|al]]", &["a^x"]),
            ("[[^x]]", &["^x"]),
            ("[[a#b^x]]", &["a#b^x"]),
            ("[[a^x#b]]", &["a^x#b"]),
            ("[[a#^x]]", &["a^x"]),
            ("[[a [[b]]", &["b"]),
        ];
        for (text, expected) in rows {
            let read: Vec<String> = scan(text, &[])
                .into_iter()
                .map(|link| {
                    let target = link.target;
                    let mut read = target.note;
                    if let Some(heading) = target.heading {
                        read = format!("{read}#{heading}");
                    }
                    if let Some(block) = target.block_ref {
                        read = format!("{read}^{block}");
                    }
                    read
                })
                .collect();
            assert_eq!(read, expected, "{text:?}");
        }
    }
}
