//! What the editor writes as a link names the file it was written for (task #436; FR-EDT-03, NFR-CMP-01):
//! `bench/compat/corpus/link-writing.json`, also read by `app/src/editor/linkWriting.test.ts`. The resolver's rule
//! here is the one `state::tests` in serat-app holds to the index's own query.

use std::fs;
use std::path::Path;

use serat_index::read::PathResolver;
use serde_json::Value;

#[test]
fn every_written_link_names_its_file() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/compat/corpus/link-writing.json");
    let list: Value = serde_json::from_slice(&fs::read(path).expect("the list")).expect("JSON");
    let cases = list["cases"].as_array().expect("cases");
    assert!(cases.len() > 30);
    let mut wrong = Vec::new();
    for case in cases {
        let Some(note) = case["link"]["note"].as_str() else {
            continue;
        };
        let files = case["files"].as_array().expect("files");
        let resolver = PathResolver::new(files.iter().filter_map(Value::as_str));
        let named = resolver.resolve(&serat_core::fold_case(note));
        if named != case["file"].as_str() {
            wrong.push(format!("{}: {note:?} names {named:?}", case["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
