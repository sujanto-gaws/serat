//! The SQ conformance runner (task #278): `grammar/conformance.md`, run against
//! serat-sq on an index serat-index built from the file's fixture.
//!
//! FR-STR-06..09, NFR-MNT-01; ADR-0010 (exactly one statement), ADR-0022, C-03.

pub mod doc;
pub mod exec;
pub mod fixture;
pub mod limits;
pub mod provenance;
mod report;

use serat_sq::Compiled;
use serde_json::{Value, json};

use doc::{Diag, Doc, Runs};
use exec::{described, one_statement};
use fixture::Fixture;

pub use report::{Outcome, Report, Section, Verdict};

/// What differed from an `expect` block. An owed case excuses the rows and nothing
/// else.
#[derive(Default)]
struct Differences {
    shape: Vec<String>,
    rows: Option<String>,
}

/// Headings, kinds, warnings and grouping, then the rows in order.
fn expectations(
    case: &Runs,
    compiled: &Compiled,
    output: &exec::Output,
) -> Result<Differences, String> {
    let mut differences = Differences::default();
    let mut compare = |what: &str, want: Value, got: Value| {
        if want != got {
            differences
                .shape
                .push(format!("{what}: want {want}, got {got}"));
        }
    };
    let mut warnings = Vec::new();
    let mut rows = Vec::new();
    let (mut columns, mut kinds) = (None, None);
    let (mut grouped, mut dated) = (false, false);
    let mut empty = false;
    for line in &case.expect {
        let bad = || format!("unreadable expect line `{line}`");
        let array = |text: &str| serde_json::from_str::<Value>(text.trim()).map_err(|_| bad());
        // `group K: [..]` and `on D: [..]`: a JSON value, a colon, the row.
        let keyed = |text: &str| -> Result<(Value, Value), String> {
            let mut stream = serde_json::Deserializer::from_str(text).into_iter::<Value>();
            let key = stream.next().ok_or_else(bad)?.map_err(|_| bad())?;
            let rest = text[stream.byte_offset()..]
                .strip_prefix(':')
                .ok_or_else(bad)?;
            Ok((key, array(rest)?))
        };
        if let Some(rest) = line.strip_prefix("columns:") {
            columns = Some(array(rest)?);
        } else if let Some(rest) = line.strip_prefix("kinds:") {
            kinds = Some(array(rest)?);
        } else if let Some(rest) = line.strip_prefix("row: ") {
            rows.push(json!([null, null, normalised(array(rest)?)]));
        } else if let Some(rest) = line.strip_prefix("group ") {
            grouped = true;
            let (key, row) = keyed(rest)?;
            rows.push(json!([normalised(key), null, normalised(row)]));
        } else if let Some(rest) = line.strip_prefix("on ") {
            dated = true;
            let (key, row) = keyed(rest)?;
            rows.push(json!([null, normalised(key), normalised(row)]));
        } else if let Some(rest) = line.strip_prefix("warning: ") {
            let (head, token) = rest.split_once(" \"").ok_or_else(bad)?;
            let token = token.strip_suffix('"').ok_or_else(bad)?;
            warnings.push(format!("{head} {token:?}"));
        } else if line == "no rows" {
            empty = true;
        } else {
            return Err(bad());
        }
    }
    if empty != rows.is_empty() {
        return Err("an expect block has either rows or `no rows`".to_owned());
    }
    warnings.sort();
    let headings: Vec<&str> = compiled
        .columns
        .iter()
        .map(|c| c.heading.as_str())
        .collect();
    let got_kinds: Vec<&str> = compiled.columns.iter().map(|c| c.kind.as_str()).collect();
    compare(
        "columns",
        columns.ok_or("no columns line")?,
        json!(headings),
    );
    compare("kinds", kinds.ok_or("no kinds line")?, json!(got_kinds));
    compare(
        "warnings",
        json!(warnings),
        json!(described(&case.query, &compiled.warnings)),
    );
    // An empty result shows no group key to check the view against.
    if !rows.is_empty() {
        compare(
            "grouped, dated",
            json!([grouped, dated]),
            json!([compiled.view.grouped, compiled.view.dated]),
        );
    }
    // The view's extra columns may be absent only when the view has none.
    let got_rows: Vec<Value> = output
        .rows
        .iter()
        .map(|row| {
            let extra = |has: bool, name: &str| {
                if has {
                    row.get(name).map(|v| exec::cell(&v, None))
                } else {
                    Ok(Value::Null)
                }
            };
            Ok(json!([
                extra(compiled.view.grouped, "grp")?,
                extra(compiled.view.dated, "on_date")?,
                exec::selected(row, &compiled.columns)?
            ]))
        })
        .collect::<Result<_, String>>()?;
    let (want, got) = (json!(rows), json!(got_rows));
    if want != got {
        differences.rows = Some(format!("rows [group, date, cells]: want {want}, got {got}"));
    }
    Ok(differences)
}

/// Numbers as [`exec::number`] writes them.
fn normalised(value: Value) -> Value {
    match value {
        Value::Number(n) => n.as_f64().map_or(Value::Null, exec::number),
        Value::Array(of) => Value::Array(of.into_iter().map(normalised).collect()),
        other => other,
    }
}

/// A case of §3.1. A failure before the rows (refused, two statements) fails it
/// even when the rows are owed: an owed case compiles today.
fn run_case(document: &Doc, shared: &Fixture, case: &Runs) -> Verdict {
    let attempt = || -> Result<Differences, String> {
        let own;
        let fixture = match &case.extra {
            Some(extra) => {
                own = Fixture::build(document, Some(extra))?;
                &own
            }
            None => shared,
        };
        let this = case
            .this
            .as_deref()
            .map(|path| fixture.note_id(path))
            .transpose()?;
        let compiled = exec::compiled(fixture, &case.query, this, &[])
            .map_err(|e| format!("refused: {:?}", described(&case.query, &e)))?;
        one_statement(&fixture.conn, &compiled.sql)?;
        let output = exec::run(fixture, &compiled)?;
        expectations(case, &compiled, &output)
    };
    let differences = match attempt() {
        Ok(differences) => differences,
        Err(why) => return Verdict::Fail(why),
    };
    let Differences { mut shape, rows } = differences;
    match (&case.owed, rows) {
        (Some(task), Some(rows)) if shape.is_empty() => Verdict::Owed(format!("{task}: {rows}")),
        (Some(task), None) if shape.is_empty() => Verdict::Fail(format!(
            "owed to {task} but passes: remove the mark from conformance.md"
        )),
        (_, rows) => {
            shape.extend(rows);
            if shape.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Fail(shape.join("; "))
            }
        }
    }
}

/// A row of §3.2. Nothing runs: there is no statement.
fn run_refused(fixture: &Fixture, case: &Diag) -> Result<(), String> {
    let stale = if case.name == "types-updating" {
        vec!["project".to_owned()]
    } else {
        Vec::new()
    };
    let got = match exec::compiled(fixture, &case.query, None, &stale) {
        Ok(_) => vec!["compiled".to_owned()],
        Err(errors) => described(&case.query, &errors),
    };
    if got == [case.want.as_str()] {
        Ok(())
    } else {
        Err(format!("want {}, got {got:?}", case.want))
    }
}

/// A row of §3.3: warns, and runs.
fn run_warning(fixture: &Fixture, case: &Diag) -> Result<(), String> {
    let compiled = exec::compiled(fixture, &case.query, None, &[])
        .map_err(|e| format!("refused: {:?}", described(&case.query, &e)))?;
    one_statement(&fixture.conn, &compiled.sql)?;
    exec::run(fixture, &compiled)?;
    let got = described(&case.query, &compiled.warnings);
    if got == [case.want.as_str()] {
        Ok(())
    } else {
        Err(format!("want {}, got {got:?}", case.want))
    }
}

/// The link of §3.3's closing paragraph: no rows. The warning is the executor's
/// (task #276); what is checked is that the target is the one left unresolved.
fn run_unresolved(fixture: &Fixture, query: &str) -> Result<(), String> {
    let compiled = exec::compiled(fixture, query, None, &[])
        .map_err(|e| format!("refused: {:?}", described(query, &e)))?;
    one_statement(&fixture.conn, &compiled.sql)?;
    let output = exec::run(fixture, &compiled)?;
    if output.rows.is_empty() && output.unresolved.len() == 1 {
        Ok(())
    } else {
        Err(format!(
            "{} rows, unresolved {:?}",
            output.rows.len(),
            output.unresolved
        ))
    }
}

fn verdict(result: Result<(), String>) -> Verdict {
    match result {
        Ok(()) => Verdict::Pass,
        Err(why) => Verdict::Fail(why),
    }
}

/// Run every case of the document `text`.
///
/// # Errors
///
/// The document could not be read or its fixture could not be indexed: nothing ran.
pub fn run_all(text: &str) -> Result<Report, String> {
    let document = Doc::parse(text)?;
    let fixture = Fixture::build(&document, None)?;
    let mut outcomes = Vec::new();
    let mut push = |section, name: &str, verdict| {
        outcomes.push(Outcome {
            section,
            name: name.to_owned(),
            verdict,
        });
    };
    for case in &document.runs {
        push(
            Section::Runs,
            &case.name,
            run_case(&document, &fixture, case),
        );
    }
    for case in &document.refused {
        push(
            Section::Refused,
            &case.name,
            verdict(run_refused(&fixture, case)),
        );
    }
    for case in &document.warnings {
        push(
            Section::Warnings,
            &case.name,
            verdict(run_warning(&fixture, case)),
        );
    }
    push(
        Section::Warnings,
        "unresolved-link",
        verdict(run_unresolved(&fixture, &document.unresolved)),
    );
    for (name, query) in &document.provenance {
        push(
            Section::Provenance,
            name,
            verdict(provenance::run(&fixture, name, query)),
        );
    }
    for pair in limits::pairs(&fixture)? {
        push(
            Section::Limits,
            pair.name,
            verdict(limits::run(&fixture, &pair)),
        );
    }
    Ok(Report { outcomes })
}

/// `grammar/conformance.md` of the checkout this is running against.
///
/// # Errors
///
/// No repository root, or no such file.
pub fn document() -> Result<String, String> {
    let compiled = reporoot::compiled_root(env!("CARGO_MANIFEST_DIR"));
    let root = reporoot::from_process(&compiled)?;
    let path = root.path.join("grammar/conformance.md");
    std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
}
