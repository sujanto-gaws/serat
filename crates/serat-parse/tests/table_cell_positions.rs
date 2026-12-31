//! Where things are in a table cell that holds `\|` (#413; FR-STR-04, FR-NAV-04,
//! NFR-CMP-01; ADR-0008, C-04). comrak 0.54 parses a cell after taking those
//! backslashes out.

use serat_core::{LinkKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

fn parse(text: &str) -> ParsedNote {
    CommonMarkParser
        .parse(&VaultPath::new("n.md").expect("path"), text.as_bytes())
        .expect("parse")
}

/// The written form of each Markdown link, as its range reads in the file.
fn links(text: &str) -> Vec<&str> {
    parse(text)
        .links
        .iter()
        .filter(|link| link.kind == LinkKind::Markdown)
        .map(|link| &text[link.range.start..link.range.end])
        .collect()
}

fn tags(text: &str) -> Vec<String> {
    parse(text)
        .links
        .into_iter()
        .filter(|link| link.kind == LinkKind::Tag)
        .map(|link| link.target.note)
        .collect()
}

#[test]
fn a_link_after_escaped_pipes_reads_as_written() {
    for cell in [
        r"\| [l](u)",
        r"\|\|\|\| [l](u)",
        r"a\|b \| [l](u) \| c",
        // In code, where comrak takes the backslash out too.
        r"`\|\|\|` [l](u)",
        // An even run keeps its backslashes, an odd one loses one.
        r"\\| [l](u)",
        r"\\\| [l](u)",
        r"\\\\| [l](u)",
        // Other escapes stay.
        r"\* \\ \` [l](u)",
        // A pipe next to the link.
        r"\|[l](u)\|",
        // Wide characters.
        "\u{1f389}\\|\u{e9}\\| [l](u)",
        // A cell that ends in a backslash.
        r"\| [l](u) \",
    ] {
        for (before, after) in [
            ("|h|\n|-|\n|", "|\n"),
            // The header cell itself.
            ("|", "|\n|-|\n"),
            ("|h|\r\n|-|\r\n|", "|\r\n"),
            ("|h|\n|-|\n|  ", "  |\n"),
            // Rows indented under a lazy header (#400).
            ("- x\n|h|\n  |-|\n  |", "|\n"),
            ("> |h|\n> |-|\n> |", "|\n"),
            ("- |h|\n  |-|\n  |", "|\n"),
            ("|h|i|\n|-|-|\n|\\| `c`|", "|\n"),
        ] {
            let text = format!("{before}{cell}{after}");
            assert_eq!(links(&text), ["[l](u)"], "{text:?}");
        }
    }
}

#[test]
fn a_paragraph_split_off_above_a_table_is_read_where_it_is() {
    // comrak takes the same backslashes out of the lines above the header row.
    for text in [
        "a \\| \\| [l](u)\n|h|\n|-|\n",
        "a \\|\nb \\| \\| [l](u)\n|h|\n|-|\n",
        "> a \\| [l](u)\n> |h|\n> |-|\n",
        "- a \\| \\|\n  b \\| [l](u)\n  |h|\n  |-|\n",
    ] {
        assert_eq!(links(text), ["[l](u)"], "{text:?}");
    }
}

#[test]
fn code_after_escaped_pipes_holds_no_tag_or_field() {
    for text in [
        "|a|\n|-|\n|\\|\\|\\| `z`  `[c:: v]` |\n",
        "|a|\n|-|\n|\\|\\|\\| `#c` |\n",
        "|a|\n|-|\n|\\|\\|\\|\\| `x` `#c` |\n",
        "a \\| \\| \\| `#c` `[c:: v]`\n|h|\n|-|\n",
    ] {
        assert_eq!(tags(text), Vec::<String>::new(), "{text:?}");
        assert!(parse(text).fields.is_empty(), "{text:?}");
    }
}

#[test]
fn a_tag_and_a_field_beside_code_are_still_read() {
    let text = "|a|\n|-|\n|\\|\\|\\|\\| #r `#c` [k:: v]|\n";
    assert_eq!(tags(text), ["r"]);
    assert_eq!(parse(text).fields.len(), 1);
}

#[test]
fn a_table_of_very_many_escaped_pipes_and_cells_parses_in_proportion() {
    let escaped = "\\| `c` [l](u) ".repeat(40_000);
    let wide = "\\| [l](u)|".repeat(20_000);
    for text in [
        format!("|a|\n|-|\n|{escaped}|\n"),
        format!(
            "|{}\n|{}\n|{wide}\n",
            "h|".repeat(20_000),
            "-|".repeat(20_000)
        ),
        format!("|a|\n|-|\n{}", "|\\| [l](u)|\n".repeat(40_000)),
        format!("{escaped}\n|h|\n|-|\n"),
    ] {
        let started = std::time::Instant::now();
        let note = parse(&text);
        let taken = started.elapsed();
        assert!(note.links.len() >= 20_000, "{}", note.links.len());
        assert!(taken.as_secs() < 50, "{} bytes: {taken:?}", text.len());
    }
}

/// Which backslashes comrak takes out is decided here by what it does: every
/// short run of backslashes, pipes, backticks and letters in front of a link.
/// One that is dropped or kept wrongly moves the link's range.
#[test]
fn every_short_run_before_a_link_leaves_it_where_it_is() {
    const PARTS: [&str; 5] = ["\\", "|", "a", "`", " "];
    let mut read = 0;
    for length in 0..=6 {
        for which in 0..PARTS.len().pow(length) {
            let run: String = (0..length)
                .map(|at| PARTS[which / PARTS.len().pow(at) % PARTS.len()])
                .collect();
            for text in [
                format!("|h|\n|-|\n|{run} [l](u)|\n"),
                format!("|{run} [l](u)|\n|-|\n"),
                format!("a{run} [l](u)\n|h|\n|-|\n"),
                format!("- x\n|h|\n  |-|\n  |{run} [l](u)\n"),
            ] {
                for link in links(&text) {
                    assert_eq!(link, "[l](u)", "{text:?}");
                    read += 1;
                }
            }
        }
    }
    assert!(read > 20_000, "{read}");
}

#[test]
fn a_link_that_ends_in_an_escaped_pipe_reads_as_written() {
    let text = "|h|\n|-|\n| \\| http://x.y/a\\| b|\n";
    assert_eq!(links(text), [r"http://x.y/a\|"]);
}

/// comrak ends the paragraph it splits off above a table by skipping one byte of the
/// line ending, so with CRLF it ended at the start of its last line (#397).
#[test]
fn a_crlf_paragraph_directly_above_a_table_is_whole() {
    let note = parse("w [k:: v] #t e\r\n|h|\r\n|-|\r\n");
    assert_eq!(note.blocks[0].text, "w [k:: v] #t e");
    assert_eq!(note.fields.len(), 1);
    assert!(note.links.iter().all(|link| link.block_ord == Some(0)));

    let note = parse("- [ ] w [k:: v] e\r\n  | [j:: v] |\r\n  |-|\r\n");
    assert_eq!(note.tasks[0].text, "w e");
    assert_eq!(note.fields.len(), 2);
}

/// A footnote's label is before the paragraph, not in it, and comrak keeps its `\|`.
#[test]
fn an_escaped_pipe_in_a_footnote_label_moves_nothing_after_it() {
    let text = "[^a\\|b]: `x`#t\n    |h|\n    |-|\n";
    assert_eq!(tags(text), ["t"]);
}

/// A paragraph that a footnote stands between it and a table was not split off it,
/// and its backslashes are all there.
#[test]
fn a_paragraph_before_a_footnote_and_a_table_is_read_where_it_is() {
    let text = "\\|http://x.y\\|\n[^1]:\nh\n-|\n";
    assert_eq!(links(text), [r"http://x.y\|"]);
}

/// The words of two blocks of one list item are two words to a search.
#[test]
fn the_blocks_of_an_item_do_not_run_together() {
    for (text, expected) in [
        ("- [ ] e\n  |h|i|\n  |-|-|\n  |j|k|\n", "e h i j k"),
        ("- e\n  |h|\n  |-|\n", "e h"),
        ("- e\n\n  h\n", "e h"),
        ("|h|i|\n|-|-|\n|j|k|\n", "h i j k"),
        ("> e\n>\n> h\n", "e h"),
        // Inside one line nothing is added.
        ("- a**b**c [d](u)e\n", "abc de"),
    ] {
        let note = parse(text);
        assert_eq!(note.blocks[0].text, expected, "{text:?}");
    }
}

/// A table's last cell that is only `^2` is its text, not the table's block id.
#[test]
fn a_tables_last_cell_is_not_taken_for_a_block_id() {
    let note = parse("| a | b |\n|-|-|\n| m | ^2 |\n");
    assert_eq!(note.blocks[0].text, "a b m ^2");
    assert_eq!(note.blocks[0].block_ref, None);
    let note = parse("| a | b |\n|-|-|\n| m | n ^id |\n");
    assert_eq!(note.blocks[0].text, "a b m n");
    assert_eq!(note.blocks[0].block_ref.as_deref(), Some("id"));
}
