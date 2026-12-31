//! Random notes with inline tags and comments, held against comrak's own HTML: no
//! link that HTML shows is lost, and hardly one inside a tag is read (#415;
//! FR-NAV-01, NFR-CMP-01; ADR-0021).

use comrak::nodes::NodeValue;
use comrak::{Arena, Options, format_html, parse_document};
use serat_core::{LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

/// `@` is a link of its own number.
const PIECES: [&str; 16] = [
    "a ",
    "<b>",
    "</b> ",
    "<!-- ",
    " -->",
    " -->",
    "<!-- @ -->",
    "<a t=\"@\">",
    "<a t=\"@",
    "\"> ",
    "@ ",
    "@ ",
    "@ ",
    "`c` ",
    "é ",
    "\t",
];

/// `html` without its tags and comments.
fn visible(html: &str) -> String {
    let mut shown = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        shown.push_str(&rest[..open]);
        let tag = &rest[open..];
        let end = if tag.starts_with("<!--") {
            tag.find("-->").map(|end| end + 3)
        } else {
            // A `>` in a quoted value does not close the tag.
            let mut quoted = false;
            tag.char_indices()
                .find(|&(_, c)| {
                    quoted ^= c == '"';
                    c == '>' && !quoted
                })
                .map(|(end, _)| end + 1)
        };
        rest = &tag[end.unwrap_or(1)..];
    }
    shown.push_str(rest);
    shown
}

fn hold(prefixes: &[&str]) {
    let path = VaultPath::new("n.md").expect("path");
    let mut state = 0x5e7a_7000_0000_0415_u64;
    let mut next = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    let mut options = Options::default();
    options.render.r#unsafe = true;
    let (mut held, mut still_read) = (0_u32, 0_u32);
    for number in 0..60_000 {
        let mut text = String::new();
        let mut links = 0;
        for _ in 0..1 + next(5) {
            for _ in 0..next(3) {
                text.push_str(prefixes[next(prefixes.len())]);
            }
            for _ in 0..next(7) {
                let piece = PIECES[next(PIECES.len())];
                if piece.contains('@') {
                    text.push_str(&piece.replace('@', &format!("[[d{links}]]")));
                    links += 1;
                } else {
                    text.push_str(piece);
                }
            }
            text.push('\n');
        }
        if next(2) == 0 {
            text = text.replace('\n', "\r\n");
        }
        let arena = Arena::new();
        let root = parse_document(&arena, &text, &options);
        // Blocks of HTML and code are not the question here.
        let has = |wanted: fn(&NodeValue) -> bool| {
            root.descendants().any(|node| wanted(&node.data().value))
        };
        if has(|v| matches!(v, NodeValue::HtmlBlock(_) | NodeValue::CodeBlock(_)))
            || !has(|v| matches!(v, NodeValue::HtmlInline(_)))
        {
            continue;
        }
        held += 1;
        let mut html = String::new();
        format_html(root, &options, &mut html).expect("html");
        let shown = visible(&html);
        let read: Vec<String> = CommonMarkParser
            .parse(&path, text.as_bytes())
            .expect("parse")
            .links
            .into_iter()
            .filter(|link| link.kind != LinkKind::Markdown)
            .map(|link| link.target.note)
            .collect();
        let mut leaked = false;
        for link in 0..links {
            let written = format!("[[d{link}]]");
            let found = read.iter().any(|note| *note == format!("d{link}"));
            if shown.contains(&written) {
                assert!(found, "note {number}: {written} is lost in {text:?}");
            } else if html.contains(&written) {
                leaked |= found;
            }
        }
        still_read += u32::from(leaked);
    }
    assert!(held > 1_000, "only {held} notes were held");
    // The limit the ruling names: where comrak's start of a tag is out, it is read.
    assert!(
        still_read * 100 <= held,
        "the content of a tag is read in {still_read} of {held} notes"
    );
}

#[test]
fn spaces_and_quotes_lose_no_link() {
    hold(&["", "  ", "> ", ">", "- ", "   ", "1. ", "    "]);
}

#[test]
fn tabs_lose_no_link() {
    hold(&[
        "", "- ", "\t", "\t\t", "  ", "> ", ">", "\t- ", "1. ", "\t> ", "  \t", "- - ",
    ]);
}
