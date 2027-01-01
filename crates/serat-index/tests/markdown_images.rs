//! Where a Markdown address leads (task #459; FR-EDT-02, NFR-SEC-06, NFR-CMP-01): the
//! shared list `bench/compat/corpus/markdown-images.json`, against the index and against
//! the tree's paths, and the two against each other on random small vaults.

use std::path::Path;

use serat_core::{ContentHash, IndexOp, IndexWriter, NoteKind, NoteMeta, VaultPath};
use serat_index::read::{PathResolver, Reader};
use serat_index::{IndexHandle, index_path};

/// What the index answers for `addresses` of the note at `note`, over a vault of `files`,
/// and what the tree does.
fn answers(
    note: &str,
    files: &[String],
    addresses: &[String],
) -> (Vec<Option<String>>, Vec<Option<String>>) {
    let dir = tempfile::tempdir().expect("temp");
    let handle = IndexHandle::open(dir.path()).expect("open");
    for path in files {
        let meta = NoteMeta {
            path: VaultPath::new(path).expect("path"),
            kind: NoteKind::Asset,
            size: 0,
            mtime_ms: 0,
            hash: ContentHash::from_bytes([1; 32]),
        };
        handle
            .writer()
            .submit_blocking(IndexOp::UpsertAsset { meta })
            .expect("submit");
    }
    handle.writer().flush().expect("flush");
    let reader = Reader::open(&index_path(dir.path())).expect("reader");
    let index = reader.resolve_addresses(note, addresses).expect("lookup");
    let tree = PathResolver::new(files.iter().map(String::as_str));
    let tree = addresses
        .iter()
        .map(|address| tree.resolve_address(note, address).map(str::to_owned))
        .collect();
    (index, tree)
}

#[test]
fn the_shared_list_holds_for_the_index_and_for_the_tree() {
    let list = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../bench/compat/corpus/markdown-images.json");
    let list: serde_json::Value =
        serde_json::from_slice(&std::fs::read(list).expect("list")).expect("JSON");
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let cases = list["cases"].as_array().expect("cases");
    assert!(cases.len() >= 30, "{} cases", cases.len());
    for case in cases {
        let note = text(&case["note"]).or_else(|| text(&list["note"]));
        let note = note.expect("note");
        let address = text(&case["address"]).expect("address");
        let files: Vec<String> = case["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|file| text(file).expect("file"))
            .collect();
        let finds = text(&case["finds"]);
        let (index, tree) = answers(&note, &files, std::slice::from_ref(&address));
        assert_eq!(index, std::slice::from_ref(&finds), "index: {case}");
        assert_eq!(tree, [finds], "tree: {case}");
        let outside = serat_core::read_address(&note, &address) == serat_core::Address::Outside;
        let marked_outside = matches!(case["mark"].as_str(), Some("web" | "other"));
        assert_eq!(outside, marked_outside, "{case}");
    }
}

#[test]
fn a_batch_is_answered_in_order() {
    let files = ["p/a.png".to_owned(), "b.png".to_owned()];
    let asked = ["b.png", "https://x/a.png", "", "a.png", "gone.png", "b.png"];
    let asked = asked.map(str::to_owned);
    let (index, tree) = answers("p/n.md", &files, &asked);
    let expected = [
        Some("b.png"),
        None,
        None,
        Some("p/a.png"),
        None,
        Some("b.png"),
    ];
    let expected = expected.map(|path| path.map(str::to_owned));
    assert_eq!(index, expected);
    assert_eq!(tree, expected);
}

#[test]
fn an_address_over_4096_bytes_names_nothing() {
    let files = ["a.png".to_owned()];
    let of_length = |bytes: usize| format!("a.png#{}", "x".repeat(bytes - "a.png#".len()));
    let asked = [of_length(4096), of_length(4097)];
    let (index, tree) = answers("n.md", &files, &asked);
    let expected = [Some("a.png".to_owned()), None];
    assert_eq!(index, expected);
    assert_eq!(tree, expected);
}

/// The statement and the tree's form choose the same file.
#[test]
fn the_index_and_the_tree_agree_on_random_vaults() {
    let mut state = 0x459_u64;
    let mut pick = |from: &[&str]| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        from[usize::try_from(state >> 33).expect("fits") % from.len()].to_owned()
    };
    let folders = ["", "p/", "p/q/", "img/", "p/img/", "Ärger/", "z/"];
    let names = [
        "a.png", "A.PNG", "a.png.md", "b.png", "é.png", "n2.md", "n2",
    ];
    let stems = ["", "./", "../", "/", "img/", "p/", "x/../", "ärger/"];
    let asked = ["a.png", "a.PNG", "b.png", "%C3%89.png", "n2", "img/a.png"];
    for round in 0..150 {
        let mut files: Vec<String> = Vec::new();
        for _ in 0..6 {
            let file = pick(&folders) + &pick(&names);
            // One path to a name, as on every disk: capitals apart too.
            let folded = serat_core::fold_case(&file);
            if !files.iter().any(|f| serat_core::fold_case(f) == folded) {
                files.push(file);
            }
        }
        let note = pick(&folders) + "note.md";
        let addresses: Vec<String> = (0..24).map(|_| pick(&stems) + &pick(&asked)).collect();
        let (index, tree) = answers(&note, &files, &addresses);
        assert_eq!(
            index, tree,
            "round {round}: {note}, {files:?}, {addresses:?}"
        );
    }
}
