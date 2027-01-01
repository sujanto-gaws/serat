//! The inline-field positions the front end is held to as well (#366; ADR-0021 Amendment 1 §1
//! and §2), so that what the editor marks and what the index holds cannot drift.
//!
//! FR-STR-04, FR-EDT-05, US-10.

use serat_core::{FieldOwner, FieldSource, NoteParser, VaultPath};
use serat_parse::CommonMarkParser;

#[test]
fn the_fields_are_where_the_shared_cases_say() {
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../../../bench/compat/corpus/inline-fields.json"
    ))
    .expect("json");
    let cases = cases["cases"].as_array().expect("cases");
    assert!(cases.len() > 60);
    let mut wrong = Vec::new();
    for case in cases {
        let text = case["text"].as_str().expect("text");
        let parsed = CommonMarkParser::new()
            .parse(&VaultPath::new("note.md").expect("path"), text.as_bytes())
            .expect("parse");
        let found: Vec<serde_json::Value> = parsed
            .fields
            .iter()
            .filter(|field| field.source == FieldSource::Inline)
            .map(|field| {
                serde_json::json!([
                    field.key,
                    &text[field.value_range.start..field.value_range.end],
                    field.owner != FieldOwner::Note,
                ])
            })
            .collect();
        if serde_json::Value::Array(found.clone()) != case["fields"] {
            wrong.push(format!("{}: {text:?} gives {found:?}", case["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
