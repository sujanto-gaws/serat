//! grammar/conformance.md, as far as it can be checked without a database: every
//! case that runs compiles to the columns, kinds, grouping and warnings it names,
//! and every refused case is refused with its code at its bytes (FR-STR-07). The
//! rows are the runner's (task #237).

mod support;

use std::collections::BTreeSet;

use serat_sq::{Compiled, Context, Diagnostic, compile};
use support::{Registry, placeholders, statements};

fn context(schema: &Registry) -> Context<'_> {
    Context {
        schema,
        stale: &[],
        today: "2026-03-01",
        this_note: None,
        row_cap: 500,
    }
}

fn doc() -> String {
    support::repo("grammar/conformance.md")
}

fn well_formed(name: &str, compiled: &Compiled) {
    assert_eq!(statements(&compiled.sql), 1, "{name}");
    assert!(compiled.sql.starts_with("WITH "), "{name}");
    let bound: BTreeSet<String> = compiled.params.iter().map(|(n, _)| n.clone()).collect();
    assert_eq!(bound.len(), compiled.params.len(), "{name}");
    assert_eq!(
        placeholders(&compiled.sql),
        bound,
        "{name}: {}",
        compiled.sql
    );
}

/// `code a..b "token"` for each.
fn described(query: &str, diagnostics: &[Diagnostic]) -> Vec<String> {
    let mut out: Vec<String> = diagnostics
        .iter()
        .map(|d| {
            format!(
                "{} {}..{} {:?}",
                d.code.as_str(),
                d.span.start,
                d.span.end,
                &query[d.span.start..d.span.end]
            )
        })
        .collect();
    out.sort();
    out
}

/// The strings of a flat JSON array of strings, as the document writes headings.
fn strings(array: &str) -> Vec<String> {
    let inner = array.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split("\", \"")
        .map(|s| s.trim_matches('"').to_owned())
        .collect()
}

#[test]
fn the_document_holds_the_cases_it_counts() {
    let doc = doc();
    let runs = support::runs(&doc);
    assert_eq!(
        runs.len(),
        support::promised(&doc, "### 3.1 Queries that run")
    );
    let refused = support::rows(&doc, "### 3.2", "`too-large` needs");
    assert_eq!(
        refused.len(),
        support::promised(&doc, "### 3.2 Queries that are refused")
    );
    assert!(!support::rows(&doc, "### 3.3", "A link target").is_empty());
}

#[test]
fn every_query_that_runs_compiles_to_its_shape() {
    let doc = doc();
    let schema = support::registry(&doc);
    let mut failures = Vec::new();
    for case in support::runs(&doc) {
        let mut ctx = context(&schema);
        ctx.this_note = case.this.as_ref().map(|_| 1);
        let compiled = match compile(&case.query, &ctx) {
            Ok(compiled) => compiled,
            Err(errors) => {
                failures.push(format!(
                    "{}: {:?}",
                    case.name,
                    described(&case.query, &errors)
                ));
                continue;
            }
        };
        well_formed(&case.name, &compiled);
        let line = |prefix: &str| {
            case.expect
                .iter()
                .find_map(|l| l.strip_prefix(prefix))
                .map(strings)
                .unwrap_or_default()
        };
        let headings: Vec<String> = compiled.columns.iter().map(|c| c.heading.clone()).collect();
        let kinds: Vec<String> = compiled
            .columns
            .iter()
            .map(|c| c.kind.as_str().to_owned())
            .collect();
        let has = |prefix: &str| case.expect.iter().any(|l| l.starts_with(prefix));
        let mut warnings: Vec<String> = case
            .expect
            .iter()
            .filter_map(|l| l.strip_prefix("warning: "))
            .map(|w| {
                // `code a..b "token"`, the token as written.
                let (head, token) = w.split_once(" \"").unwrap();
                format!("{head} {:?}", token.strip_suffix('"').unwrap())
            })
            .collect();
        warnings.sort();
        for (what, want, got) in [
            ("columns", line("columns: "), headings),
            ("kinds", line("kinds:   "), kinds),
            (
                "warnings",
                warnings,
                described(&case.query, &compiled.warnings),
            ),
            (
                "groups and dates",
                vec![has("group ").to_string(), has("on ").to_string()],
                vec![
                    compiled.view.grouped.to_string(),
                    compiled.view.dated.to_string(),
                ],
            ),
        ] {
            if want != got {
                failures.push(format!("{} {what}: want {want:?}, got {got:?}", case.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_refused_query_is_refused_at_its_token() {
    let doc = doc();
    let schema = support::registry(&doc);
    let mut failures = Vec::new();
    for case in support::rows(&doc, "### 3.2", "`too-large` needs") {
        let want = vec![format!(
            "{} {}..{} {:?}",
            case.code, case.start, case.end, case.token
        )];
        let stale = ["project".to_owned()];
        let mut ctx = context(&schema);
        if case.name == "types-updating" {
            ctx.stale = &stale;
        }
        let got = match compile(&case.query, &ctx) {
            Ok(_) => vec!["compiled".to_owned()],
            Err(errors) => described(&case.query, &errors),
        };
        if want != got {
            failures.push(format!("{}: want {want:?}, got {got:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_warning_case_warns_and_compiles() {
    let doc = doc();
    let schema = support::registry(&doc);
    for case in support::rows(&doc, "### 3.3", "A link target") {
        let compiled = compile(&case.query, &context(&schema))
            .unwrap_or_else(|e| panic!("{}: {e:?}", case.name));
        well_formed(&case.name, &compiled);
        let want = format!(
            "{} {}..{} {:?}",
            case.code, case.start, case.end, case.token
        );
        assert_eq!(
            described(&case.query, &compiled.warnings),
            [want],
            "{}",
            case.name
        );
    }
}

/// §4, at the level of what the statement returns.
#[test]
fn only_scalar_fields_carry_an_anchor() {
    let doc = doc();
    let schema = support::registry(&doc);
    for (query, anchors) in [
        (
            "from type:project where owner = \"Ben\" select status",
            vec![true],
        ),
        ("from type:contract select party", vec![true]),
        (
            "from type:project let n = rollup(out, count) select title, lens, n",
            vec![false, false, false],
        ),
        (
            "from tasks select text, due, note.title",
            vec![false, false, false],
        ),
        ("from type:project group by owner select owner", vec![false]),
    ] {
        let compiled = compile(query, &context(&schema)).expect(query);
        let got: Vec<bool> = compiled.columns.iter().map(|c| c.anchor).collect();
        assert_eq!(got, anchors, "{query}");
        for column in &compiled.columns {
            let fid = format!("AS {}_fid", column.name);
            assert_eq!(compiled.sql.contains(&fid), column.anchor, "{query}");
        }
        assert_eq!(
            compiled.sql.contains("AS task_id"),
            query.starts_with("from tasks")
        );
    }
}
