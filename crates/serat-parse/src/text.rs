//! Collecting a block's plain text from its inline descendants.
//!
//! `Block::text` is documented as "plain text of the block, with inline markup
//! removed" — this is what produces that string. Only the inline node kinds that
//! carry readable text contribute; the rest (emphasis, links, wikilinks and so on)
//! are transparent wrappers walked through for their own text, which is what turns
//! `**bold** and [[a link]]` into `bold and a link` rather than reproducing the
//! markup.

use comrak::nodes::{Node, NodeValue};

/// Collect the readable text of every descendant of `node`, depth-first, in
/// document order.
pub(crate) fn collect<'a>(node: Node<'a>) -> String {
    let mut out = String::new();
    collect_into(node, &mut out);
    out
}

/// As [`collect`], into `out`. No recursion: a note may nest more deeply than any
/// thread's stack holds (task #395).
pub(crate) fn collect_into<'a>(node: Node<'a>, out: &mut String) {
    for node in node.descendants() {
        let value = &node.data().value;
        // The words of two blocks, a paragraph and a table or two cells, stay two.
        if value.block() && !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        match value {
            NodeValue::Text(text) => out.push_str(text),
            NodeValue::Code(code) => push_code(&code.literal, out),
            NodeValue::HtmlInline(html) => out.push_str(html),
            NodeValue::SoftBreak | NodeValue::LineBreak => out.push(' '),
            // Everything else that can appear inline (Emph, Strong, Link, Image,
            // WikiLink, Strikethrough, Superscript, Subscript, Underline, Highlight,
            // Insert, FootnoteReference, Math, Raw, ...) carries no text of its own:
            // its descendants have it.
            _ => {}
        }
    }
}

/// A code span's text, as it reads with LF line endings. comrak 0.54 makes a space
/// of the LF of a CRLF and keeps its CR, and then does not see that the span begins
/// with a space, which it strips along with the one at the end (#397).
fn push_code(literal: &str, out: &mut String) {
    if !literal.contains('\r') {
        out.push_str(literal);
        return;
    }
    let text = literal.replace('\r', "");
    let stripped = literal
        .starts_with('\r')
        .then(|| text.strip_prefix(' ')?.strip_suffix(' '))
        .flatten()
        .filter(|_| text.bytes().any(|byte| byte != b' '));
    out.push_str(stripped.unwrap_or(&text));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::parse;

    #[test]
    fn emphasis_and_links_contribute_only_their_text() {
        let doc = parse("Some **bold** and a [link](https://example.com) here.\n");
        let paragraph = doc.first_child().expect("paragraph");
        assert_eq!(collect(paragraph), "Some bold and a link here.");
    }

    #[test]
    fn a_soft_break_becomes_a_space_rather_than_disappearing() {
        let doc = parse("line one\nline two\n");
        let paragraph = doc.first_child().expect("paragraph");
        assert_eq!(collect(paragraph), "line one line two");
    }
}
