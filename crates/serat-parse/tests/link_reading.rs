//! The index's side of the list it shares with the editor (tasks #414, #415; FR-NAV-01,
//! FR-EDT-02, NFR-CMP-01): `bench/compat/corpus/link-reading.json`, also read by
//! `app/src/editor/linkReading.test.ts`.

use std::fs;
use std::path::Path;

use serat_core::{LinkKind, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;
use serde_json::{Value, json};

#[test]
fn the_parser_reads_every_case_as_the_shared_list_says() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bench/compat/corpus/link-reading.json");
    let list: Value = serde_json::from_slice(&fs::read(path).expect("the list")).expect("JSON");
    let cases = list["cases"].as_array().expect("cases");
    assert!(cases.len() > 40);
    let mut wrong = Vec::new();
    for case in cases {
        let text = case["text"].as_str().expect("text");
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
        // The index keeps empty display text; it is none to everyone who reads it.
        let read: Vec<Value> = read
            .into_iter()
            .map(|mut l| {
                if l["alias"] == json!("") {
                    l["alias"] = Value::Null;
                }
                l
            })
            .collect();
        if Value::Array(read.clone()) != case["links"] {
            wrong.push(format!(
                "{}: {text:?} read {}",
                case["name"],
                Value::Array(read)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
