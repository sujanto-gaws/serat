//! When a `#` opens a tag, and the space before a link's `#` (task #402; FR-STR-06,
//! FR-NAV-03, FR-NAV-04, NFR-CMP-01, US-03; architecture §9.3). Each row has its whole
//! list of tags.

use serat_core::{Link, LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

fn read(text: &str) -> Vec<Link> {
    CommonMarkParser::new()
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
        .links
}

fn tags(text: &str) -> Vec<String> {
    let mut found = read(text);
    found.retain(|link| link.kind == LinkKind::Tag);
    found.sort_by_key(|link| link.range.start);
    found.into_iter().map(|link| link.target.note).collect()
}

fn check(rows: &[&str], expected: &[&str]) {
    for text in rows {
        assert_eq!(tags(text), expected, "{text:?}");
    }
}

#[test]
fn a_tag_opens_where_nothing_joins_it_to_what_is_before() {
    check(
        &[
            "#tag",
            "a #tag",
            "a\n#tag",
            "##tag",
            "(#tag)",
            "[#tag]",
            "\"#tag\"",
            "*#tag*",
            "**#tag**",
            "a,#tag",
            "a:#tag",
            "a-#tag",
            "a_#tag",
            ">#tag",
            "é#tag",
            "会议#tag",
            "，#tag",
            "😀#tag",
            "[[a]]#tag",
            "`c`#tag",
            "<b>#tag</b>",
            "[see #tag](b.md#sec)",
        ],
        &["tag"],
    );
    check(&["#a#b", "#a #b"], &["a", "b"]);
    check(&["#a/#b"], &["a/", "b"]);
}

#[test]
fn a_hash_joined_to_a_word_or_in_an_address_opens_none() {
    check(
        &[
            "foo#bar",
            "foo#bar#baz",
            "C#sharp",
            "1#one",
            "and/#or",
            "&#x27;",
            "\\#tag",
            "https://x/y#sec",
            "https://x/#sec",
            "https://x/#/a#b",
            "<https://x/y#sec>",
            "www.x.org/y#sec",
            "[t](b.md#sec)",
            "[t](#sec)",
            "[t](<my b.md#sec>)",
            "![t](p.png#sec)",
            "[t]\n\n[t]: b.md#sec",
        ],
        &[],
    );
}

#[test]
fn the_same_rule_holds_by_place() {
    check(&["# H #tag", "k:: #tag"], &["tag"]);
    check(&["# a#b"], &[]);
    check(&["|h|i|\n|-|-|\n|#tag|a#b|"], &["tag"]);
    check(&["a[^1]\n\n[^1]: #foot"], &["foot"]);
}

/// Left as they were, pinned so that a change is seen.
#[test]
fn the_false_tags_that_stay() {
    check(
        &[
            "[t]: #sec",
            "[t](<#sec>)",
            "[t](Café#sec)",
            "https://x/A_(b)#sec",
        ],
        &["sec"],
    );
}

#[test]
fn a_space_before_the_hash_is_no_part_of_the_note_name() {
    for (text, note, heading, block_ref) in [
        ("[[a #H]]", "a", Some("H"), None),
        ("[[a #H|t]]", "a", Some("H"), None),
        ("[[a\t# H]]", "a", Some(" H"), None),
        ("[[a #^b1]]", "a", None, Some("b1")),
        ("![[a #H]]", "a", Some("H"), None),
        ("![[a #^b1|t]]", "a", None, Some("b1")),
        ("[[ #H]]", "", Some("H"), None),
    ] {
        let links = read(text);
        assert_eq!(links.len(), 1, "{text:?}: {links:?}");
        let target = &links[0].target;
        assert_eq!(
            (
                target.note.as_str(),
                target.heading.as_deref(),
                target.block_ref.as_deref()
            ),
            (note, heading, block_ref),
            "{text:?}"
        );
    }
}
