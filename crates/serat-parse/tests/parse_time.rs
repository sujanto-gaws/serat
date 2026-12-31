//! A whole parse must cost in proportion to the note, not to its square
//! (NFR-PRF-04, FR-STR-04, FR-NAV-01; #396). A note is parsed on every save, so
//! anything that walks all blocks, items, links or tags once for each of them shows
//! here: the limit is far above a linear parse and far below a quadratic one.

use serat_core::{NoteParser, VaultPath};
use serat_parse::CommonMarkParser;
use std::time::{Duration, Instant};

const BYTES: usize = 1 << 20;
const LIMIT: Duration = Duration::from_secs(50);

#[test]
fn a_note_of_a_megabyte_parses_in_proportion_to_its_size() {
    let shapes = [
        ("tags in paragraphs", "#a\n\n"),
        ("links in paragraphs", "[[a]] ![[b]]\n\n"),
        ("links and tags in list items", "- [[a]] #b [c](d)\n"),
        ("tasks with fields", "- [ ] [[a]] [k:: v] #b\n"),
        ("headings", "# h [[a]] #b\n\ntext\n\n"),
        // Inline HTML is found again by its text (#415): many of them, and over lines.
        (
            "inline html in paragraphs",
            "a <b k=\"v\">[[a]] <!-- x\n  y --> #b\n\n",
        ),
    ];
    // Tasks under a definition, each nested in the one before, whose box is looked for
    // below it (#401).
    let mut nested_tasks = String::new();
    for depth in (0..).map(|n| n % 60) {
        if nested_tasks.len() >= 2 * BYTES {
            break;
        }
        let indent = " ".repeat(2 * depth);
        nested_tasks.push_str(&format!("{indent}- [r]: /u\n{indent}  [x] b\n"));
    }
    let repeated = shapes.map(|(name, unit)| (name, unit.repeat(BYTES / unit.len())));
    // One paragraph, each image inside the last and each with an unclosed `[[`.
    let (open, close) = ("![[x](u)", "](u)");
    let levels = BYTES / (open.len() + close.len());
    let nested = format!("{}{}\n", open.repeat(levels), close.repeat(levels));
    // Footnotes with names of their own, referred to or not, which a note with one is
    // parsed a second time for (#409).
    let mut footnotes = String::new();
    for n in 0.. {
        if footnotes.len() >= BYTES {
            break;
        }
        footnotes.push_str(&format!(
            "a[^{n}] `#c`\n\n[^{n}]: `#d` #e\n\n[^u{n}]: `#f`\n\n"
        ));
    }
    // Code inside footnote definitions that hold one another, as many on a line as comrak
    // opens: collected once for every definition around it, it takes gigabytes (#409).
    // The time limit does not catch that; the guard is the unit test in lib.rs that
    // counts the ranges, `code_in_footnotes_that_hold_one_another_is_collected_once`.
    let inside = "`a` ".repeat(BYTES / 4);
    let held = format!("{}{inside}\n", "[^1]: ".repeat(99));
    // And deeper, each line indented past the definitions of the ones before.
    let deeper: String = (0..30)
        .map(|line| format!("{}{}\n", " ".repeat(4 * 99 * line), "[^1]: ".repeat(99)))
        .chain([format!(
            "{}{}\n",
            " ".repeat(4 * 99 * 30),
            "`a` ".repeat(75_000)
        )])
        .collect();
    let path = VaultPath::new("note.md").expect("path");
    let shaped = [
        ("nested images", nested),
        ("footnotes", footnotes),
        ("nested tasks under definitions", nested_tasks),
    ];
    let coded = [
        ("footnotes in one another", held),
        ("deeper footnotes", deeper),
    ];
    for (name, text) in repeated.into_iter().chain(shaped).chain(coded) {
        let started = Instant::now();
        let parsed = CommonMarkParser::new()
            .parse(&path, text.as_bytes())
            .expect("parse");
        let taken = started.elapsed();
        eprintln!("{name}: {taken:?}, {} blocks", parsed.blocks.len());
        // A footnote is not indexed, so a note that is all footnote has nothing to count.
        let footnote_only = name.ends_with("in one another") || name == "deeper footnotes";
        assert!(
            footnote_only || parsed.blocks.len() + parsed.links.len() > 1_000,
            "{name}"
        );
        assert!(taken < LIMIT, "{name}: {taken:?}");
    }
}
