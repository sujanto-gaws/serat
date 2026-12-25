//! One link per occurrence inside nested list items (task #251; FR-NAV-01/02,
//! FR-STR-04, ADR-0003).

use serat_core::{Link, LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser::new()
        .parse(&VaultPath::new("note.md").expect("path"), text.as_bytes())
        .expect("parse")
}

/// `(source slice, block ordinal)` of every link, by position.
fn occurrences<'a>(text: &'a str, links: &[Link]) -> Vec<(&'a str, Option<u32>)> {
    let mut links = links.to_vec();
    links.sort_by_key(|link| link.range.start);
    links
        .iter()
        .map(|link| (&text[link.range.start..link.range.end], link.block_ord))
        .collect()
}

#[test]
fn nested_items_yield_one_link_per_occurrence() {
    let text = "- a\n  - [[B]] and [link](c.md)\n    - [[D]] [e](e.md)\n";
    assert_eq!(
        occurrences(text, &parse(text).links),
        vec![
            ("[[B]]", Some(1)),
            ("[link](c.md)", Some(1)),
            ("[[D]]", Some(2)),
            ("[e](e.md)", Some(2)),
        ]
    );
}

#[test]
fn nested_tasks_and_loose_items_yield_one_link_per_occurrence() {
    let text = "- [ ] [a](a.md)\n\n  - [x] [b](b.md)\n\n    - > - [c](c.md)\n\n  [d](d.md)\n";
    let parsed = parse(text);
    let found: Vec<&str> = occurrences(text, &parsed.links)
        .into_iter()
        .map(|(source, _)| source)
        .collect();
    assert_eq!(
        found,
        vec!["[a](a.md)", "[b](b.md)", "[c](c.md)", "[d](d.md)"]
    );
    // Emitted in document order, a paragraph after a nested list included.
    let targets: Vec<&str> = parsed
        .links
        .iter()
        .filter(|link| link.kind == LinkKind::Markdown)
        .map(|link| link.target.note.as_str())
        .collect();
    assert_eq!(targets, vec!["a.md", "b.md", "c.md", "d.md"]);
}

#[test]
fn a_repeated_identical_link_keeps_each_occurrence_and_its_range() {
    let text = "- a\n  - [s](s.md) [s](s.md)\n";
    let mut ranges: Vec<(usize, usize)> = parse(text)
        .links
        .iter()
        .map(|link| (link.range.start, link.range.end))
        .collect();
    ranges.sort_unstable();
    assert_eq!(ranges, vec![(8, 17), (18, 27)]);
}
