//! A note that nests deeply is read like any other (task #395; NFR-REL-01, FR-VLT-01).
//! A stack overflow aborts the process, so a failure here is the whole test binary
//! dying and not one assertion.

use serat_core::{BlockKind, NoteParser, ParsedNote, VaultPath};
use serat_parse::CommonMarkParser;

/// Less than any thread that parses has: the threads of the application have the 2 MiB
/// of the standard library, and the main thread on Windows 1 MiB.
const STACK: usize = 256 << 10;

fn parse(text: String) -> ParsedNote {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let path = VaultPath::new("deep.md").expect("path");
            CommonMarkParser::new()
                .parse(&path, text.as_bytes())
                .expect("parsed")
        })
        .expect("spawn")
        .join()
        .expect("no panic")
}

/// The words are still there to be searched.
fn found(note: &ParsedNote) -> bool {
    note.blocks
        .iter()
        .any(|block| block.text.contains("wombat"))
}

#[test]
fn deep_block_quotes() {
    let note = parse(format!("{}wombat\n", "> ".repeat(100_000)));
    assert!(found(&note));
}

/// 2,000 levels are 4 MB of indentation; the depth a block records stops at 255.
#[test]
fn deep_indented_lists() {
    let text: String = (0..2_000)
        .map(|level| format!("{}- wombat [a](u)\n", "  ".repeat(level)))
        .collect();
    let note = parse(text);
    assert_eq!(note.blocks.len(), 2_000);
    assert_eq!(note.links.len(), 2_000);
    let deepest = note.blocks.last().expect("blocks");
    assert_eq!(deepest.kind, BlockKind::ListItem { depth: 255 });
}

/// The last depth that is counted, and the first that is not.
#[test]
fn lists_of_256_and_257_levels() {
    for (levels, last_two) in [(256, [254, 255]), (257, [255, 255])] {
        let text: String = (0..levels)
            .map(|level| format!("{}- wombat\n", "  ".repeat(level)))
            .collect();
        let note = parse(text);
        assert_eq!(note.blocks.len(), levels);
        let depths = [levels - 2, levels - 1].map(|at| note.blocks[at].kind.clone());
        assert_eq!(depths, last_two.map(|depth| BlockKind::ListItem { depth }));
    }
}

#[test]
fn deep_emphasis() {
    let note = parse(format!(
        "{}wombat{}\n",
        "**".repeat(100_000),
        "**".repeat(100_000)
    ));
    assert!(found(&note));
}

#[test]
fn deep_images_and_links_in_a_paragraph_a_task_and_a_heading() {
    let nested = format!("{}wombat{}", "![".repeat(50_000), "](u)".repeat(50_000));
    for text in [
        format!("{nested}\n"),
        format!("- [ ] {nested} [due:: 2026-01-01]\n"),
        format!("# {nested}\n"),
        format!("[{nested}](v)\n"),
    ] {
        assert!(found(&parse(text)));
    }
}

/// The same shapes behind a footnote's label, which has the note parsed a second time
/// with the footnote kept (#409). A footnote is not indexed, so the word found is the
/// one before it: this only shows that the parse does not abort.
#[test]
fn deep_shapes_in_a_footnote() {
    let nested = format!("{}wombat{}", "![".repeat(50_000), "](u)".repeat(50_000));
    for inside in [
        format!("{}wombat", "> ".repeat(100_000)),
        format!("{}wombat{}", "**".repeat(100_000), "**".repeat(100_000)),
        nested,
        format!("{}wombat `#c`", "[^1]: ".repeat(99)),
    ] {
        // Referred to and not.
        for before in ["wombat[^1]\n\n", "wombat\n\n"] {
            assert!(found(&parse(format!("{before}[^1]: {inside}\n"))));
        }
    }
}

#[test]
fn deep_yaml_in_frontmatter() {
    let maps: String = (0..2_000)
        .map(|level| format!("{}k:\n", " ".repeat(level)))
        .collect();
    for value in [
        format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)),
        format!("{}{}", "{a: ".repeat(100_000), "}".repeat(100_000)),
        format!("\n{}", "- ".repeat(100_000)),
    ] {
        parse(format!("---\nk: {value}\n---\nwombat\n"));
    }
    let note = parse(format!("---\n{maps}---\nwombat\n"));
    assert!(found(&note));
    let types = format!("---\ntype: type\nfields:\n{maps}---\nwombat\n");
    assert!(found(&parse(types)));
}
