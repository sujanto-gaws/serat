//! The words of every frontmatter value are found by search (#380; FR-STR-01, US-09;
//! architecture §4.5). Here because the real parser and the index meet here.

#![allow(clippy::disallowed_methods)] // A test writes its own fixtures.

use std::fs;

use serat_index::read::{HitLocation, SearchHit, SearchOutcome};
use serat_index::{Reader, index_path, rebuild};
use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// Path, whether the block is the properties, and the sidecar that matched.
fn found(reader: &Reader, query: &str) -> Vec<(String, bool, Option<String>)> {
    let SearchOutcome::Hits(hits) = reader.search(query, 0, 50).expect("search") else {
        panic!("{query}: not a search");
    };
    let mut rows: Vec<_> = hits
        .into_iter()
        .map(|hit: SearchHit| {
            let Some(HitLocation::Note(block)) = hit.location else {
                panic!("{query}: no note block");
            };
            if block.in_properties {
                assert_eq!((block.heading_path, block.byte_start), (None, 0));
            }
            (hit.path, block.in_properties, hit.sidecar_path)
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn a_word_of_a_property_value_is_found_and_a_key_is_not() {
    let vault = tempfile::tempdir().expect("vault");
    let index = tempfile::tempdir().expect("index");
    let write = |path: &str, text: &str| fs::write(vault.path().join(path), text).expect("write");
    write(
        "a.md",
        "---\ntype: project\ndue: soon\nnested:\n  owner: zyxel\n---\n# A\n\nsoon enough\n",
    );
    write("b.md", "due: nothing in a body\n");
    write("x.pdf", "%PDF");
    write("x.pdf.md", "---\nstatus: quux\n---\n");
    let source = Vault::open(vault.path()).expect("open");
    rebuild(&source, &CommonMarkParser, vault.path(), index.path()).expect("rebuild");
    let reader = Reader::open(&index_path(index.path())).expect("reader");

    let a = |in_properties| ("a.md".to_owned(), in_properties, None);
    // Once for the properties and once for the body block.
    assert_eq!(found(&reader, "soon"), [a(false), a(true)]);
    assert_eq!(found(&reader, "zyxel"), [a(true)]);
    assert_eq!(
        found(&reader, "due"),
        [("b.md".to_owned(), false, None)],
        "a key is not searched"
    );
    // All words in one block.
    assert_eq!(found(&reader, "zyxel project"), [a(true)]);
    assert_eq!(found(&reader, "zyxel enough"), []);
    assert_eq!(found(&reader, "[type:project] zyxel"), [a(true)]);
    assert_eq!(
        found(&reader, "quux"),
        [("x.pdf".to_owned(), true, Some("x.pdf.md".to_owned()))]
    );
}
