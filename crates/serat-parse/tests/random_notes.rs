//! Random notes parse, and every range they give is a slice of the note (#400).
//!
//! Seeded, so a failure repeats. `SERAT_RANDOM_NOTES` raises the count.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serat_core::{ByteRange, LinkKind, NoteParser, ParsedNote, Task, VaultPath};
use serat_parse::CommonMarkParser;

const PREFIXES: &[&str] = &[
    "", "", "", " ", "  ", "    ", "\t", "> ", ">", "> > ", "- ", "- [ ] ", "- [x]", "1. ", "* ",
    "  - ", "[^1]: ", "# ",
];

const PIECES: &[&str] = &[
    "a",
    "bc",
    " ",
    "  ",
    "\t",
    "|",
    "|",
    "|",
    "-",
    "-|-",
    "---",
    "`",
    "``",
    "```",
    "[",
    "]",
    "[[",
    "]]",
    "![[",
    "(",
    ")",
    "::",
    "#t",
    " ^id",
    "^",
    "*",
    "_",
    "~~",
    "\\",
    "\\|",
    "<",
    ">",
    "[x]",
    "[r]: /u",
    "[r]",
    "[l](u)",
    "\"",
    ":",
    "=",
    "key:: ",
    "%%",
    "<!--",
    "-->",
    "<div>",
    "&amp;",
    "http://x.y",
    "\u{e9}",
    "\u{65e5}",
    "\u{1f389}",
    "\u{301}",
    "\u{a0}",
    "\u{2003}",
    "\r",
    "\u{0}",
    "\u{feff}",
    "[^1]",
    "`#c`",
    // A table to be in: pieces seldom make one by themselves, and what comrak does to
    // a cell's `\|` shows only there (#413).
    "\n|h|\n|-|\n|",
];

const KEYS: &[&str] = &[
    "k: ",
    "k: [",
    "k: \"",
    "k:",
    "  - ",
    "title: ",
    "tags: ",
    "type: type",
    "fields:",
    "  a: ",
    // A lone CR, which comrak does not count as a line in frontmatter (#401).
    "q: 1\rz: ",
];

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn of<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }

    fn note(&mut self) -> String {
        let newline = self.of(&["\n", "\n", "\n", "\r\n"]);
        let mut note = String::new();
        if self.next().is_multiple_of(20) {
            note.push('\u{feff}');
        }
        if self.next().is_multiple_of(10) {
            note.push_str("---\n");
            for _ in 0..self.next() % 4 {
                note.push_str(self.of(KEYS));
                for _ in 0..self.next() % 5 {
                    note.push_str(self.of(PIECES));
                }
                note.push_str(newline);
            }
            note.push_str("---\n");
        }
        for _ in 0..1 + self.next() % 8 {
            for _ in 0..self.next() % 3 {
                note.push_str(self.of(PREFIXES));
            }
            for _ in 0..self.next() % 7 {
                note.push_str(self.of(PIECES));
            }
            note.push_str(newline);
        }
        note
    }
}

/// Whether a list item opens with a reference definition, after which comrak 0.54
/// misplaces nodes.
fn definition_in_an_item(text: &str) -> bool {
    text.split(['\r', '\n']).any(|line| {
        line.contains("]:")
            && line
                .trim_start_matches(['\u{feff}', ' ', '\t', '>'])
                .starts_with(['-', '*', '1'])
    })
}

/// Whether a line leaves a `(` open, after which comrak 0.54 misplaces nodes.
fn leaves_a_paren_open(text: &str) -> bool {
    text.split(['\r', '\n'])
        .any(|line| line.matches('(').count() > line.matches(')').count())
}

#[test]
fn random_notes_parse_and_their_ranges_are_slices_of_them() {
    let count: u32 = std::env::var("SERAT_RANDOM_NOTES")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(20_000);
    let path = VaultPath::new("n.md").expect("path");
    let mut random = Random(0x5e7a_7000_0000_0400);
    for number in 0..count {
        let text = random.note();
        let parsed = catch_unwind(AssertUnwindSafe(|| {
            CommonMarkParser.parse(&path, text.as_bytes())
        }));
        let Ok(parsed) = parsed else {
            panic!("note {number} panics the parser: {text:?}");
        };
        let note = parsed.expect("text is utf-8");
        let check = |what: &str, range: ByteRange| {
            assert!(
                text.get(range.start..range.end).is_some(),
                "note {number}: {what} {range:?} is no slice of {text:?}"
            );
        };
        for block in &note.blocks {
            check("block", block.range);
        }
        for link in &note.links {
            check("link", link.range);
            // A wikilink's range is the brackets as written, whatever its target
            // drops (an escaped pipe's backslash, #408).
            if matches!(link.kind, LinkKind::Wikilink | LinkKind::Embed) {
                let written = &text[link.range.start..link.range.end];
                assert!(
                    written.trim_start_matches('!').starts_with("[[") && written.ends_with("]]"),
                    "note {number}: {written:?} in {text:?}"
                );
            }
            // comrak 0.54 still misplaces an inline node after a NUL, after a `(` that a
            // line leaves open (`[a](` then an indented `b)`), and after a list item that
            // opens with a reference definition (`* [r]:~` then `[r][l](u)`, where it
            // takes the first `[r]` for a checkbox), so those notes are only held to
            // the check above.
            let is_the_piece = link.kind == LinkKind::Markdown
                && link.target.note == "u"
                && link.target.alias.as_deref() == Some("l");
            if is_the_piece
                && !definition_in_an_item(&text)
                && !text.contains('\0')
                && !leaves_a_paren_open(&text)
            {
                assert_eq!(
                    text.get(link.range.start..link.range.end),
                    Some("[l](u)"),
                    "note {number}: {text:?}"
                );
            }
        }
        for task in &note.tasks {
            check("task", task.range);
            // A box that is stored is a box (#401).
            if let Some(at) = task.marker_range {
                check("marker", at);
                assert!(
                    Task::is_box(text.as_bytes(), at, task.marker),
                    "note {number}: {at:?} in {text:?}"
                );
            }
        }
        for field in &note.fields {
            check("field", field.range);
            check("value", field.value_range);
        }
    }
}

/// What a note says does not depend on how its lines end: written with CRLF it gives
/// the links, tags, fields, tasks and blocks it gives with LF, each as many bytes further on
/// as there are CRLF lines before it (#397; NFR-CMP-01, C-01). Half the notes end every
/// line with CRLF, half some lines only: which `---` closes the properties must not
/// depend on that (#426).
#[test]
fn random_notes_read_the_same_with_crlf_or_mixed_line_ends_as_with_lf() {
    let count: u32 = std::env::var("SERAT_RANDOM_NOTES")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(20_000);
    let path = VaultPath::new("n.md").expect("path");
    let mut random = Random(0x5e7a_7000_0000_0397);
    for number in 0..count {
        // A lone CR is a line ending of its own, so none is left to turn into another.
        // And no NUL from the pieces: after one, comrak misplaces a node,
        // and not alike for the two endings.
        let mut lf = random.note().replace(['\r', '\0'], "");
        // Wikilinks that run over a line, which pieces seldom make.
        if random.next().is_multiple_of(4) {
            let open = random.of(&["[[a", "![[a", "> [[a", "- [[a", "[[a|b", "[[a#h"]);
            let gap = random.of(&["\n", "\n\n", "\n \n", "\n\t\n", "\n>\n", "\n> > \n", "\n> "]);
            lf = format!("{lf}{open}{gap}b]]\n");
        }
        // Frontmatter with a lone CR, which stays one in both.
        if random.next().is_multiple_of(10) && !lf.starts_with("---") {
            lf = format!("---\nq: 1\rz: 1\n---\n{lf}");
        }
        // Properties, and further down a `---` that may end as they do not.
        if random.next().is_multiple_of(5) && !lf.starts_with("---") {
            lf = format!("---\na: 1\n---\n{lf}");
            if random.next().is_multiple_of(2) {
                lf.push_str("\n---\nmore [[m]] #t\n");
            }
        }
        // Where comrak misplaces a node it may do so differently for the two.
        if definition_in_an_item(&lf) || leaves_a_paren_open(&lf) {
            continue;
        }
        let mixed = random.next().is_multiple_of(2);
        // The `\n`s of `lf` that are written `\r\n`.
        let ends: Vec<usize> = lf
            .match_indices('\n')
            .filter(|_| !mixed || random.next().is_multiple_of(2))
            .map(|(at, _)| at)
            .collect();
        let mut crlf = String::with_capacity(lf.len() + ends.len());
        for (at, character) in lf.char_indices() {
            if ends.binary_search(&at).is_ok() {
                crlf.push('\r');
            }
            crlf.push(character);
        }
        let read = |text: &str| {
            CommonMarkParser
                .parse(&path, text.as_bytes())
                .expect("text is utf-8")
        };
        let at = |offset: usize| offset + ends.partition_point(|&end| end < offset);
        let moved = |range: ByteRange| ByteRange::new(at(range.start), at(range.end));
        let mut expected = read(&lf);
        for link in &mut expected.links {
            link.range = moved(link.range);
        }
        for field in &mut expected.fields {
            field.range = moved(field.range);
            field.value_range = moved(field.value_range);
        }
        for block in &mut expected.blocks {
            block.range = moved(block.range);
        }
        for task in &mut expected.tasks {
            task.range = moved(task.range);
            task.marker_range = task.marker_range.map(moved);
        }
        let mut found = read(&crlf);
        // A code span that opens with a space and a line ending: comrak's text of it
        // with CRLF does not show whether it stripped that space, so where the words
        // differ they are compared without their spaces.
        let words = |note: &ParsedNote| {
            let blocks: Vec<&str> = note.blocks.iter().map(|b| b.text.as_str()).collect();
            let tasks: Vec<&str> = note.tasks.iter().map(|t| t.text.as_str()).collect();
            format!("{blocks:?}{tasks:?}")
        };
        if lf.contains("` \n") && words(&found) != words(&expected) {
            for note in [&mut found, &mut expected] {
                note.blocks
                    .iter_mut()
                    .for_each(|b| b.text.retain(|c| c != ' '));
                note.tasks
                    .iter_mut()
                    .for_each(|t| t.text.retain(|c| c != ' '));
            }
        }
        let said = |note: &ParsedNote| {
            format!(
                "{:?}\n{:?}\n{:?}\n{:?}",
                note.links, note.fields, note.tasks, note.blocks
            )
            .replace("\\r\\n", "\\n")
        };
        assert_eq!(said(&found), said(&expected), "note {number}: {crlf:?}");
    }
}

/// A stored box is the box of its own task: another character written there changes
/// that task's state and no other's (#401; ADR-0008, C-04).
#[test]
fn a_stored_box_is_the_box_of_its_task() {
    let count: u32 = std::env::var("SERAT_RANDOM_NOTES")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(20_000);
    let path = VaultPath::new("n.md").expect("path");
    let mut random = Random(0x5e7a_7000_0000_0401);
    let read = |text: &str| {
        CommonMarkParser
            .parse(&path, text.as_bytes())
            .expect("text is utf-8")
            .tasks
    };
    let mut boxes = 0_u32;
    for number in 0..count {
        // Tasks enough for one to be taken for another: a random note, then lines that
        // are tasks, and perhaps frontmatter with a lone CR above them all.
        let mut text = random.note();
        for _ in 0..random.next() % 5 {
            text.push_str(random.of(&["- [ ] a\n", "  - [x] b\n", "> - [/] c\n", "* [-] [r]\n"]));
        }
        if random.next().is_multiple_of(5) && !text.starts_with("---") {
            text = format!("---\nq: 1\rz: 1\n---\n{text}");
        }
        let tasks = read(&text);
        for (index, task) in tasks.iter().enumerate() {
            let Some(at) = task.marker_range else {
                continue;
            };
            boxes += 1;
            let other = if task.marker == '?' { '+' } else { '?' };
            let mut patched = text.clone();
            patched.replace_range(at.start..at.end, other.encode_utf8(&mut [0; 4]));
            let after: Vec<char> = read(&patched).iter().map(|task| task.marker).collect();
            let mut expected: Vec<char> = tasks.iter().map(|task| task.marker).collect();
            expected[index] = other;
            assert_eq!(after, expected, "note {number}, task {index}: {text:?}");
        }
    }
    assert!(boxes > count / 4, "only {boxes} boxes in {count} notes");
}
