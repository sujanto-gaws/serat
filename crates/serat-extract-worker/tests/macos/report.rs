//! The search of a macOS crash report for the marker (ADR-0024 Amendment 10 section 7,
//! probe 8). A hit is 4 bytes in a row in a register value, or 8 in a row anywhere else:
//! in text, or in a number, decimal or hexadecimal, in both byte orders. It runs on every
//! system, so it is tested without a Mac; the job proves it again on a real report.
//!
//! The marker is letters and digits, so JSON escapes none of it.

use std::collections::BTreeSet;

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub field: String,
    pub len: usize,
}

/// The longest run of bytes of `piece` that the marker holds too.
fn longest(piece: &[u8], marker: &[u8]) -> usize {
    (1..=piece.len())
        .rev()
        .find(|&len| {
            piece
                .windows(len)
                .any(|run| marker.windows(len).any(|m| m == run))
        })
        .unwrap_or(0)
}

/// The better of the two byte orders.
fn number(value: u64, marker: &[u8]) -> usize {
    longest(&value.to_le_bytes(), marker).max(longest(&value.to_be_bytes(), marker))
}

/// Every `threadState`'s register values. An `.ips` file is a line of header and then one
/// JSON document.
fn registers(path: &str, value: &Value, inside: bool, marker: &[u8], hits: &mut Vec<Hit>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let path = format!("{path}.{key}");
                let value = child.as_u64().or_else(|| child.as_i64().map(|n| n as u64));
                match value {
                    Some(n) if inside && key == "value" => {
                        let len = number(n, marker);
                        if len >= 4 {
                            let field = format!("register{path}");
                            hits.push(Hit { field, len });
                        }
                    }
                    _ => registers(&path, child, inside || key == "threadState", marker, hits),
                }
            }
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                registers(&format!("{path}[{i}]"), child, inside, marker, hits);
            }
        }
        _ => {}
    }
}

/// The body of an `.ips` report.
pub fn body(report: &str) -> Option<Value> {
    let (_, body) = report.split_once('\n')?;
    serde_json::from_str(body).ok()
}

pub fn search(report: &str, marker: &[u8]) -> Vec<Hit> {
    let mut hits = Vec::new();
    match body(report) {
        Some(body) => registers("", &body, false, marker, &mut hits),
        None => hits.push(Hit {
            field: "the report is not the JSON the search knows".to_owned(),
            len: 0,
        }),
    }
    text_hits(report, marker, &mut hits);
    hits
}

/// The part of the search that reads text: pieces of the marker in it, and numbers
/// written in it that hold one.
fn text_hits(report: &str, marker: &[u8], hits: &mut Vec<Hit>) {
    // Text, as it is and reversed.
    let backwards: Vec<u8> = marker.iter().rev().copied().collect();
    for (name, needle) in [("text", marker), ("text reversed", &backwards[..])] {
        let text = report.as_bytes();
        let found = needle
            .windows(8)
            .any(|run| text.windows(8).any(|t| t == run));
        if found {
            let field = name.to_owned();
            hits.push(Hit { field, len: 8 });
        }
    }

    // Numbers: runs of hexadecimal digits, after `0x` or longer than one number, and runs
    // of decimal digits.
    for token in report.split(|c: char| !c.is_ascii_alphanumeric()) {
        let prefixed = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"));
        let (digits, hex) = match prefixed {
            Some(rest) => (rest, true),
            // Sixteen digits without it can hold eight bytes of the marker.
            None => (token, token.len() >= 16),
        };
        if hex && digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            let bytes: Vec<u8> = digits
                .as_bytes()
                .chunks_exact(2)
                .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
                .collect();
            let found = match u64::from_str_radix(digits, 16) {
                Ok(n) => number(n, marker),
                Err(_) => longest(&bytes, marker).max(longest(
                    &bytes.iter().rev().copied().collect::<Vec<_>>(),
                    marker,
                )),
            };
            if found >= 8 {
                let field = format!("hexadecimal {token}");
                hits.push(Hit { field, len: found });
            }
        }
        // A long run of digits is read both ways.
        if token.len() >= 10
            && let Ok(n) = token.parse::<u64>()
            && number(n, marker) >= 8
        {
            let field = format!("decimal {token}");
            hits.push(Hit { field, len: 8 });
        }
    }
}

/// What one field is, and how long: never what it holds. For an array also the names of
/// the fields of its items.
fn kind(value: &Value) -> String {
    match value {
        Value::Null => "nothing".to_owned(),
        Value::Bool(_) => "a truth value".to_owned(),
        Value::Number(_) => "a number".to_owned(),
        Value::String(text) => format!("text of {} bytes", text.len()),
        Value::Array(items) => {
            let mut names: Vec<&str> = items
                .iter()
                .filter_map(Value::as_object)
                .flat_map(|item| item.keys().map(String::as_str))
                .collect();
            names.sort_unstable();
            names.dedup();
            format!("{} items, with {names:?}", items.len())
        }
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .map(|(name, value)| format!("{name}: {}", kind(value)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

/// The names of the fields under the crashed thread's `threadState`, each with its kind
/// and length, so that it shows whether a report lists vector registers. No value.
pub fn thread_state(report: &str) -> Option<Vec<String>> {
    let body = body(report)?;
    let threads = body["threads"].as_array()?;
    let crashed = threads
        .iter()
        .find(|thread| thread["triggered"] == true)
        .or_else(|| threads.get(usize::try_from(body["faultingThread"].as_u64()?).ok()?))?;
    let state = crashed["threadState"].as_object()?;
    Some(
        state
            .iter()
            .map(|(name, value)| format!("{name}: {}", kind(value)))
            .collect(),
    )
}

/// The names of the fields that hold a piece of the marker, the register values under
/// `threadState` apart, which `search` names. An array's items count as one field.
pub fn holders(report: &str, marker: &[u8]) -> BTreeSet<String> {
    fn walk(path: &str, value: &Value, inside: bool, marker: &[u8], found: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    // A key that holds a piece is not printed.
                    let mut in_key = Vec::new();
                    text_hits(key, marker, &mut in_key);
                    let key = if in_key.is_empty() {
                        key.as_str()
                    } else {
                        found.insert(format!("{path}: the name of a field"));
                        "(such a name)"
                    };
                    let register = inside && key == "value" && child.is_number();
                    if !register {
                        let path = format!("{path}.{key}");
                        walk(&path, child, inside || key == "threadState", marker, found);
                    }
                }
            }
            Value::Array(items) => {
                for child in items {
                    walk(&format!("{path}[]"), child, inside, marker, found);
                }
            }
            Value::String(text) => {
                let mut hits = Vec::new();
                text_hits(text, marker, &mut hits);
                if !hits.is_empty() {
                    found.insert(path.to_owned());
                }
            }
            Value::Number(n) => {
                let n = n.as_u64().or_else(|| n.as_i64().map(|n| n as u64));
                if n.is_some_and(|n| number(n, marker) >= 8) {
                    found.insert(path.to_owned());
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }
    let mut found = BTreeSet::new();
    let (header, _) = report.split_once('\n').unwrap_or((report, ""));
    let mut in_header = Vec::new();
    text_hits(header, marker, &mut in_header);
    if !in_header.is_empty() {
        found.insert("the first line".to_owned());
    }
    if let Some(body) = body(report) {
        walk("", &body, false, marker, &mut found);
    }
    found
}

/// A copy of `report` with `value` written into the first register, to prove the search.
pub fn plant(report: &str, value: u64) -> Option<String> {
    fn first(value: &mut Value, inside: bool, plant: u64) -> bool {
        match value {
            Value::Object(map) => map.iter_mut().any(|(key, child)| {
                if inside && key == "value" && child.is_number() {
                    *child = plant.into();
                    true
                } else {
                    first(child, inside || key == "threadState", plant)
                }
            }),
            Value::Array(items) => items.iter_mut().any(|child| first(child, inside, plant)),
            _ => false,
        }
    }
    let (header, _) = report.split_once('\n')?;
    let mut body = body(report)?;
    first(&mut body, false, value).then(|| format!("{header}\n{body}"))
}

/// The search finds what is planted: eight marker bytes in a register in either byte
/// order, and a piece as text. `Err` says which it missed.
pub fn prove(report: &str, marker: &[u8]) -> Result<(), String> {
    let piece: [u8; 8] = marker
        .get(8..16)
        .and_then(|p| p.try_into().ok())
        .ok_or("the marker is too short")?;
    if !search(report, marker).is_empty() {
        return Err("the report holds the marker before anything is planted".to_owned());
    }
    for (order, value) in [
        ("little-endian", u64::from_le_bytes(piece)),
        ("big-endian", u64::from_be_bytes(piece)),
    ] {
        let planted = plant(report, value).ok_or("no register to plant in")?;
        let found = search(&planted, marker)
            .iter()
            .any(|h| h.field.starts_with("register") && h.len == 8);
        if !found {
            return Err(format!("the {order} register value was not found"));
        }
    }
    let text = format!("{report}\n{}", String::from_utf8_lossy(&piece));
    if !search(&text, marker).iter().any(|h| h.field == "text") {
        return Err("the text was not found".to_owned());
    }
    Ok(())
}
