//! The one nested shape Serat reads from frontmatter: a type note's `fields`, a block
//! list of flat maps whose `values` and `default` may be lists (ADR-0021 decision 1).
//!
//! Used only on notes with `type: type`. It reads structure and leaves every rule
//! about the values to [`serat_core::schema::declare`].

use serat_core::ByteRange;
use serat_core::schema::{RawEntry, RawTypeNote, RawValue};

use crate::frontmatter::{
    body_lines, continuation_end, is_item_marker, quoted_scalar, split_key_value, value_end,
};
use crate::inline_fields::infer_value;

/// Read the frontmatter at `range`.
pub(crate) fn read(bytes: &[u8], range: ByteRange) -> RawTypeNote {
    let mut raw = RawTypeNote::default();
    let Some(Ok(text)) = range.slice(bytes).map(std::str::from_utf8) else {
        return raw;
    };
    let lines: Vec<(usize, &str)> = body_lines(text).collect();
    for (at, (_, line)) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, value, _)) = split_key_value(line) else {
            continue;
        };
        let value = scalar_text(value);
        match key {
            "name" if !value.is_empty() => {
                raw.name = Some(quoted_scalar(value).unwrap_or(value).to_owned());
            }
            "fields" if value == "[]" => raw.fields = Some(Vec::new()),
            "fields" if value.is_empty() => {
                let end = continuation_end(&lines, at + 1, 0);
                raw.fields = entries(&lines[at + 1..end]);
            }
            _ => {}
        }
    }
    raw
}

/// The value of a `key:` line without its comment; empty if there is only a comment.
fn scalar_text(value: &str) -> &str {
    if value.starts_with('#') {
        ""
    } else {
        value[..value_end(value)].trim_end()
    }
}

/// The entries of the block list under `fields:`, or `None` if it is not a list of
/// maps.
fn entries(lines: &[(usize, &str)]) -> Option<Vec<RawEntry>> {
    let mut entries: Vec<RawEntry> = Vec::new();
    // The indent of the entry markers, and the column of the current entry's keys.
    let mut marker = None;
    let mut column = None;
    // Whether the last key had no value, so that `- item` lines are its list.
    let mut open_list = false;
    for (_, line) in lines {
        let line = line.trim_end_matches('\r');
        let mut content = line.trim_start();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let mut indent = line.len() - content.len();
        if is_item_marker(content) && indent == *marker.get_or_insert(indent) {
            entries.push(RawEntry::default());
            column = None;
            open_list = false;
            let rest = content[1..].trim_start();
            indent += content.len() - rest.len();
            content = rest;
            if content.is_empty() {
                continue;
            }
            // `- text` or `- [a]` is not a map.
            split_key_value(content)?;
        }
        let entry = entries.last_mut()?;
        if open_list && is_item_marker(content) && column.is_some_and(|c| indent >= c) {
            let item = scalar_text(content[1..].trim_start());
            if let Some((_, RawValue::List(items))) = entry.keys.last_mut() {
                match quoted_scalar(item) {
                    Some(inner) => items.push(inner.to_owned()),
                    None if item.starts_with(['{', '-', '|', '>', '&', '*'])
                        || item.contains(": ") =>
                    {
                        entry.broken = true;
                    }
                    None if !item.is_empty() => items.push(item.to_owned()),
                    None => {}
                }
            }
            continue;
        }
        match split_key_value(content) {
            Some((key, value, _)) if indent == *column.get_or_insert(indent) => {
                let value = scalar_text(value);
                open_list = value.is_empty();
                let value = if open_list {
                    RawValue::List(Vec::new())
                } else if let Some(inner) = quoted_scalar(value) {
                    RawValue::Scalar(inner.to_owned())
                } else if value.starts_with('[') && value.ends_with(']') {
                    RawValue::List(infer_value(value).1)
                } else {
                    entry.broken |= value.starts_with(['{', '[', '|', '>', '&', '*']);
                    RawValue::Scalar(value.to_owned())
                };
                entry.keys.push((key.to_owned(), value));
            }
            // A nested map, a continuation line, or anything else.
            _ => entry.broken = true,
        }
    }
    (marker.is_some()).then_some(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(yaml: &str) -> RawTypeNote {
        let doc = format!("---\ntype: type\n{yaml}---\n");
        read(doc.as_bytes(), ByteRange::new(0, doc.len()))
    }

    fn keys(entry: &RawEntry) -> Vec<String> {
        entry
            .keys
            .iter()
            .map(|(k, v)| match v {
                RawValue::Scalar(s) => format!("{k}={s}"),
                RawValue::List(l) => format!("{k}=[{}]", l.join("|")),
            })
            .collect()
    }

    #[test]
    fn maps_with_flow_and_block_lists_are_read() {
        let raw = of(
            "name: \"project\" # c\nfields:\n  - name: status # c\n    values: [active, \"a, b\"]\n    default: active\n\n  # c\n  - name: tags\n    type: list\n    default:\n      - x\n      - 'y z' # c\n  -\n    name: due\n    values:\n    - q\n",
        );
        assert_eq!(raw.name.as_deref(), Some("project"));
        let fields = raw.fields.expect("fields");
        assert_eq!(
            fields.iter().map(keys).collect::<Vec<_>>(),
            [
                vec!["name=status", "values=[active|a, b]", "default=active"],
                vec!["name=tags", "type=list", "default=[x|y z]"],
                vec!["name=due", "values=[q]"],
            ]
        );
        assert!(fields.iter().all(|f| !f.broken));
    }

    #[test]
    fn what_is_not_a_list_of_maps_declares_nothing() {
        for yaml in [
            "",
            "fields:\n",
            "fields: x\n",
            "fields: [a]\n",
            "fields:\n  - a\n",
            "fields:\n  name: a\n",
        ] {
            assert_eq!(of(yaml).fields, None, "{yaml:?}");
        }
        assert_eq!(of("fields: []\n").fields, Some(Vec::new()));
    }

    #[test]
    fn a_nested_structure_breaks_only_its_entry() {
        for bad in [
            "  - name: a\n    extra:\n      deep: 1\n",
            "  - name: a\n      continued\n",
            "  - name: {x: 1}\n",
            "  - name: a\n    values:\n      - {x: 1}\n",
        ] {
            let fields = of(&format!("fields:\n{bad}  - name: b\n"))
                .fields
                .expect("fields");
            assert!(fields[0].broken, "{bad:?}");
            assert!(!fields[1].broken, "{bad:?}");
        }
    }
}
