//! No link or tag is read from inside an inline HTML tag or comment (#415;
//! FR-NAV-01, NFR-CMP-01; ADR-0021).

use serat_core::{LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

/// The wikilinks and tags of `text`, as written.
fn written(text: &str) -> Vec<&str> {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
        .links
        .iter()
        .filter(|link| link.kind != LinkKind::Markdown)
        .map(|link| &text[link.range.start..link.range.end])
        .collect()
}

#[test]
fn a_link_or_tag_in_inline_html_is_not_one_and_one_behind_it_is() {
    for lines in [
        "p <!-- [[q]] #q --> [[b]] #t\n",
        "p <a href=\"x#q\" title=\"[[q]]\"> [[b]] #t\n",
        "|h|\n|-|\n|p <!-- [[q]] #q --> [[b]] #t|\n",
        "[^1]: p <!-- [[q]] #q --> [[b]] #t\n",
        "p[^1]\n\n[^1]: p <!-- [[q]] #q --> [[b]] #t\n",
        "p <!-- [[q]]\n#q --> [[b]] #t\n",
        // Over lines indented unlike each other, where comrak's end of it is out.
        "> p <!-- [[q]]\n> #q --> #t [[b]]\n",
        "> p <!-- [[q]]\n#q --> #t [[b]]\n",
        "- x\n  p <!-- [[q]]\n#q --> #t [[b]]\n",
        "p\nq <!-- x\n  [[q]] #q --> #t [[b]]\n",
        "  x\nx <!-- [[q]]\n-->\n#t [[b]]\n",
        "  p <span\nx=\"#q\"> #t [[b]]\n",
    ] {
        for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
            let mut read = written(&text);
            read.sort_unstable();
            assert_eq!(read, ["#t", "[[b]]"], "{text:?}");
        }
    }
}

#[test]
fn text_between_tags_and_an_unclosed_comment_are_still_read() {
    assert_eq!(written("<b>[[a]]</b>\n"), ["[[a]]"]);
    assert_eq!(written("p <!-- [[a]]\n"), ["[[a]]"]);
}

/// On these tab-indented lines comrak's range for a tag is out. It is not the tag's
/// text, so nothing is skipped and what follows is read.
#[test]
fn a_tag_that_comrak_misplaces_hides_nothing() {
    assert_eq!(written("- item\n\t- a\n\tb <b>[[d]]</b>\n"), ["[[d]]"]);
    assert_eq!(
        written("- item\n\t- a\n\tb <b>x</b> [[d]] #t\n"),
        ["[[d]]", "#t"]
    );
}

/// Inline fields skip the same ranges: none is read from inside a tag or comment, and
/// one behind it is, where comrak's own end of the tag is past it.
#[test]
fn an_inline_field_behind_inline_html_is_read_and_one_inside_is_not() {
    for lines in [
        "p <!-- [a:: 1] --> [k:: v]\n",
        "p <b title=\"[a:: 1]\"> [k:: v]\n",
        "  p\nq <!-- [a:: 1]\n-->\n[k:: v]\n",
        "  x\nx <!--\n-->\n[k:: v]\n",
        "> x\n> y <!-- [a:: 1]\nz --> [k:: v]\n",
        "- x\n\ty <!-- [a:: 1]\n--> [k:: v]\n",
    ] {
        for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
            let keys: Vec<String> = CommonMarkParser
                .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
                .expect("parse")
                .fields
                .into_iter()
                .map(|field| field.key)
                .collect();
            assert_eq!(keys, ["k"], "{text:?}");
        }
    }
}

/// A footnote nothing refers to is only seen by the second parse, which finds the end
/// of its tags the same way: comrak's own takes in the link behind this one.
#[test]
fn a_link_behind_a_tag_over_lines_in_a_footnote_is_read() {
    for lines in [
        "p\n\n[^1]: a\n    b <!-- x\n  [[q]] --> [[b]]\n",
        "[^1]: a\n    b <!-- x\n[[q]] --> [[b]]\n",
    ] {
        for text in [lines.to_owned(), lines.replace('\n', "\r\n")] {
            assert_eq!(written(&text), ["[[b]]"], "{text:?}");
        }
    }
}
