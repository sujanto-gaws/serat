//! What the editor writes as a link is read back as that link (task #436; FR-EDT-03, NFR-CMP-01):
//! `bench/compat/corpus/link-writing.json`, also read by `app/src/editor/linkWriting.test.ts`.

use std::fs;
use std::path::Path;

use serat_core::{LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;
use serde_json::{Value, json};

#[test]
fn the_parser_reads_every_written_link_as_the_shared_list_says() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/compat/corpus/link-writing.json");
    let list: Value = serde_json::from_slice(&fs::read(path).expect("the list")).expect("JSON");
    let cases = list["cases"].as_array().expect("cases");
    assert!(cases.len() > 30);
    let mut wrong = Vec::new();
    for case in cases {
        let Some(written) = case["written"].as_str() else {
            continue;
        };
        let text = if case["table"] == json!(true) {
            format!("| a |\n| - |\n| {written} |")
        } else {
            written.to_owned()
        };
        let note = CommonMarkParser::new()
            .parse(&VaultPath::new("a.md").expect("path"), text.as_bytes())
            .expect("a case never fails the note");
        let read: Vec<Value> = note
            .links
            .into_iter()
            .filter(|l| matches!(l.kind, LinkKind::Wikilink | LinkKind::Embed))
            .map(|l| {
                json!({
                    "embed": l.kind == LinkKind::Embed,
                    "note": l.target.note,
                    "heading": l.target.heading,
                    "block": l.target.block_ref,
                    "alias": l.target.alias,
                })
            })
            .collect();
        if Value::Array(read.clone()) != json!([case["link"]]) {
            wrong.push(format!(
                "{}: {text:?} read {}",
                case["name"],
                Value::Array(read)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
