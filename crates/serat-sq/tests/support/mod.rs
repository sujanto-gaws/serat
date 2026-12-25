//! The type registry of conformance.md §2.1 and a reader of the file's cases.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serat_core::schema::{FieldSpec, TypeSpec};
use serat_core::{ScalarKind, SchemaProvider};

/// The path of a file in the repository.
pub fn repo(path: &str) -> String {
    let full = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
}

/// An in-memory [`SchemaProvider`].
#[derive(Default)]
pub struct Registry(pub BTreeMap<String, TypeSpec>);

impl SchemaProvider for Registry {
    fn type_spec(&self, name: &str) -> Option<&TypeSpec> {
        self.0.get(name)
    }

    fn spec_hash(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|spec| spec.name.as_str())
    }

    fn type_specs(&self) -> Vec<&TypeSpec> {
        self.0.values().collect()
    }
}

/// The table of §2.1, read from the document so that the two cannot drift.
pub fn registry(doc: &str) -> Registry {
    let table = doc
        .split("### 2.1 Type registry")
        .nth(1)
        .and_then(|rest| rest.split("### 2.2").next())
        .expect("§2.1");
    let mut registry = Registry::default();
    for line in table.lines().filter(|l| l.starts_with("| `")) {
        let mut cells = line.split('|').map(str::trim).skip(1);
        let name = cells.next().expect("type").trim_matches('`').to_owned();
        let fields = cells
            .next()
            .expect("fields")
            .split(';')
            .map(|field| {
                let mut words = field.trim().splitn(2, ' ');
                let key = words.next().expect("name").trim_matches('`');
                let rest = words.next().expect("kind");
                let (list, word) = match rest.strip_prefix("list of ") {
                    Some(word) => (true, word),
                    None => (false, rest),
                };
                let mut parts = word.split(", one of ");
                let kind = ScalarKind::from_declared(parts.next().expect("kind")).expect(word);
                let values = parts.next().map(|v| {
                    v.replace(" or ", ", ")
                        .split(", ")
                        .map(str::to_owned)
                        .collect()
                });
                FieldSpec {
                    name: key.to_owned(),
                    kind,
                    list,
                    required: false,
                    values,
                    default: None,
                }
            })
            .collect();
        registry.0.insert(name.clone(), TypeSpec { name, fields });
    }
    registry
}

/// A case of §3.1.
pub struct Runs {
    pub name: String,
    pub query: String,
    /// The path `this` stands for.
    pub this: Option<String>,
    pub expect: Vec<String>,
}

/// A row of the tables of §3.2 and §3.3.
pub struct Row {
    pub name: String,
    pub query: String,
    pub code: String,
    pub start: usize,
    pub end: usize,
    pub token: String,
}

fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    text.split(from)
        .nth(1)
        .and_then(|rest| rest.split(to).next())
        .unwrap_or_else(|| panic!("no section {from}"))
}

/// The number the heading `title` promises.
pub fn promised(doc: &str, title: &str) -> usize {
    let line = doc
        .lines()
        .find(|l| l.starts_with(title))
        .unwrap_or_else(|| panic!("no heading {title}"));
    line.rsplit(": ").next().unwrap().parse().expect("a count")
}

pub fn runs(doc: &str) -> Vec<Runs> {
    between(doc, "### 3.1 Queries that run", "### 3.2")
        .split("\n#### ")
        .skip(1)
        .map(|case| Runs {
            name: case.lines().next().unwrap().trim().to_owned(),
            query: between(case, "```sq\n", "\n```").to_owned(),
            this: case
                .split_once("`this` is `")
                .map(|(_, rest)| rest.split('`').next().unwrap().to_owned()),
            expect: between(case, "```expect\n", "\n```")
                .lines()
                .map(str::to_owned)
                .collect(),
        })
        .collect()
}

pub fn rows(doc: &str, from: &str, to: &str) -> Vec<Row> {
    between(doc, from, to)
        .lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| Case") && l.contains('`'))
        .map(|line| {
            let cells: Vec<&str> = line.split(" | ").collect();
            let unquote = |s: &str| {
                let s = s.trim().trim_end_matches('|').trim();
                s.strip_prefix('`')
                    .and_then(|s| s.strip_suffix('`'))
                    .unwrap_or(s)
                    .to_owned()
            };
            let (start, end) = cells[3].trim().split_once("..").expect("a range");
            // A token that holds a backquote is fenced with two.
            let token = unquote(cells[4]);
            Row {
                name: cells[0].trim_start_matches('|').trim().to_owned(),
                query: unquote(cells[1]),
                code: unquote(cells[2]),
                start: start.parse().unwrap(),
                end: end.parse().unwrap(),
                token,
            }
        })
        .collect()
}

/// The `;` outside string literals and comments, and whether any literal is open.
pub fn statements(sql: &str) -> usize {
    let mut quote = None;
    let mut count = 1;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' | '`' => quote = Some(c),
                ';' => count += 1,
                '-' if chars.peek() == Some(&'-') => panic!("a comment in the SQL"),
                _ => {}
            },
        }
    }
    assert_eq!(quote, None, "an open literal: {sql}");
    count
}

/// Every `:name` in `sql`, outside string literals.
pub fn placeholders(sql: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut quoted = false;
    for (at, c) in sql.char_indices() {
        if c == '\'' {
            quoted = !quoted;
        } else if c == ':' && !quoted {
            let name: String = sql[at + 1..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            out.insert(format!(":{name}"));
        }
    }
    out
}
