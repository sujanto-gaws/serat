//! The parser and the index together: they meet here (task #402; FR-NAV-02).

use std::fs;

use serat_parse::CommonMarkParser;
use serat_vault::Vault;

/// A space before the `#` is no part of the note's name.
#[test]
fn a_link_with_a_space_before_its_heading_is_a_backlink() {
    let vault = tempfile::tempdir().expect("vault");
    fs::write(vault.path().join("a.md"), "# H\n").expect("write");
    fs::write(vault.path().join("b.md"), "see [[a #H]]\n").expect("write");
    let dir = tempfile::tempdir().expect("index");
    let source = Vault::open(vault.path()).expect("open");
    serat_index::rebuild(&source, &CommonMarkParser, vault.path(), dir.path()).expect("rebuild");
    let reader = serat_index::Reader::open(&serat_index::index_path(dir.path())).expect("read");
    let found = reader.backlinks("a.md").expect("backlinks");
    assert_eq!(found.len(), 1, "{found:?}");
}
