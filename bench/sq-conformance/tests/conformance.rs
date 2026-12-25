//! FR-STR-06..09, NFR-MNT-01 (TC-187..TC-190): grammar/conformance.md holds, and
//! the runner can tell when it does not.

use serat_sq::{Compiled, Context, compile, compile_general};
use sq_conformance::doc::Doc;
use sq_conformance::exec::{TODAY, one_statement, run as run_sql, statements};
use sq_conformance::fixture::Fixture;
use sq_conformance::{Report, Section, document, run_all};

fn run(text: &str) -> Report {
    run_all(text).expect("the document and its fixture")
}

/// TC-187: every case of the document.
#[test]
fn tc_187_every_conformance_case_holds() {
    let report = run(&document().expect("conformance.md"));
    println!("{}", report.markdown());
    assert!(
        report.failures().is_empty(),
        "{}",
        report.failures().join("\n")
    );
}

/// TC-188: FR-STR-08, ADR-0010. The pin sees a second statement.
#[test]
fn tc_188_the_one_statement_pin_counts_outside_literals() {
    for one in [
        "SELECT ';', \";\", 1 AS `;`, 2 AS [;]",
        "SELECT 'it''s; fine'",
        "SELECT 1 -- ; SELECT 2\n",
        "SELECT /* ; */ 1;",
    ] {
        assert_eq!(statements(one), 1, "{one}");
    }
    for two in ["SELECT 1; SELECT 2", "SELECT ';'; DROP TABLE notes"] {
        assert_eq!(statements(two), 2, "{two}");
    }
    let conn = rusqlite::Connection::open_in_memory().expect("memory");
    assert!(one_statement(&conn, "SELECT 1").is_ok());
    // SQLite's own answer, without the count.
    assert!(conn.prepare("SELECT 1; SELECT 2").is_err());
}

/// The document with the first `from` after `at` replaced by `to`.
fn mutated(text: &str, at: &str, from: &str, to: &str) -> String {
    let start = text.find(at).expect(at);
    let found = start + text[start..].find(from).expect(from);
    format!("{}{to}{}", &text[..found], &text[found + from.len()..])
}

fn failed(report: &Report) -> Vec<&str> {
    report
        .outcomes
        .iter()
        .filter(|o| matches!(o.verdict, sq_conformance::Verdict::Fail(_)))
        .map(|o| o.name.as_str())
        .collect()
}

/// TC-189: a wrong row, position, order or owed mark turns its own case red.
#[test]
fn tc_189_a_wrong_expectation_fails_its_case() {
    let text = document().expect("conformance.md").replace("\r\n", "\n");
    let wrong = mutated(&text, "#### from-type", "[\"Lease\"]", "[\"Leas\"]");
    let wrong = mutated(&wrong, "#### from-tag\n", "[\"Saturday\"]", "[\"Sunday\"]");
    let wrong = mutated(&wrong, "| unknown-type |", "10..16", "10..15");
    let wrong = mutated(&wrong, "#### limit", "```sq", "**Owed: #0.**\n\n```sq");
    assert_eq!(
        failed(&run(&wrong)),
        ["from-type", "from-tag", "limit", "unknown-type"]
    );
}

/// TC-189: a §4 case nobody wrote an assertion for is a failure, not a skip.
#[test]
fn tc_189_an_unimplemented_provenance_case_fails() {
    let text = document().expect("conformance.md").replace("\r\n", "\n");
    let renamed = mutated(
        &text,
        "## 4. Provenance",
        "| anchor-none |",
        "| anchor-new |",
    );
    assert_eq!(failed(&run(&renamed)), ["anchor-new"]);
}

/// TC-189: a table row that lost its leading `|`, or a blank line that cuts a
/// table short, is an error and not fewer cases.
#[test]
fn tc_189_a_broken_table_is_not_read_as_a_shorter_one() {
    let text = document().expect("conformance.md").replace("\r\n", "\n");
    for (row, broken) in [
        ("\n| anchor-absent |", "\n anchor-absent |"),
        ("\n| undeclared-field |", "\n undeclared-field |"),
        ("\n| anchor-absent |", "\n\n| anchor-absent |"),
        ("\n| undeclared-field |", "\n\n| undeclared-field |"),
    ] {
        assert!(text.contains(row), "{row}");
        assert!(run_all(&text.replacen(row, broken, 1)).is_err(), "{broken}");
    }
}

/// TC-189: an empty expectation is not an empty result, and an owed mark excuses
/// the rows alone.
#[test]
fn tc_189_expect_blocks_and_owed_marks_are_strict() {
    let text = document().expect("conformance.md").replace("\r\n", "\n");
    // `injection` returns nothing, so without `no rows` it would pass as empty.
    let wrong = mutated(&text, "#### injection\n", "no rows\n", "");
    // Rows are owed; a wrong heading in the same case is not.
    let wrong = mutated(
        &wrong,
        "#### task-due-only-dates",
        "\"has due\"]",
        "\"due?\"]",
    );
    assert_eq!(failed(&run(&wrong)), ["injection", "task-due-only-dates"]);
}

/// TC-190: the depth pair of lowering.md §8 is among the limit pairs, which pass.
#[test]
fn tc_190_the_depth_cap_pair() {
    use sq_conformance::limits::depth_query;
    assert_eq!(depth_query(199).matches("budget").count(), 199 + 199);
    let report = run(&document().expect("conformance.md"));
    let depth = report
        .outcomes
        .iter()
        .find(|o| o.name == "tree depth, 400")
        .expect("the pair");
    assert_eq!(depth.verdict, sq_conformance::Verdict::Pass);
    assert_eq!(report.counts(Section::Limits).1, 0);
}

/// ADR-0022 Amendment 3, task #332: every case with a rollup that runs before the
/// limit returns the same rows, in the same order, as the statement that reads it once
/// for each row. Reals are compared bit for bit.
#[test]
fn the_grouped_pass_returns_the_rows_of_the_correlated_form() {
    let doc = Doc::parse(&document().expect("conformance.md")).expect("the document");
    let mut compared = 0;
    for case in &doc.runs {
        let fixture = Fixture::build(&doc, case.extra.as_ref()).expect("fixture");
        let this_note = case.this.as_ref().map(|path| {
            fixture
                .conn
                .query_row("SELECT id FROM notes WHERE path = ?1", [path], |r| r.get(0))
                .expect("this")
        });
        let context = Context {
            schema: &fixture.registry,
            stale: &[],
            today: TODAY,
            this_note,
            row_cap: 500,
        };
        let lowered = compile(&case.query, &context).expect("compiles");
        if !lowered.plan.rollups.iter().any(|r| r.grouped) {
            continue;
        }
        let general = compile_general(&case.query, &context).expect("compiles");
        let cells = |compiled: &Compiled| -> Vec<Vec<String>> {
            run_sql(&fixture, compiled)
                .expect("runs")
                .rows
                .iter()
                // `Debug` writes a real with every digit that tells it from another.
                .map(|row| row.cells.iter().map(|c| format!("{c:?}")).collect())
                .collect()
        };
        assert_eq!(cells(&lowered), cells(&general), "{}", case.name);
        compared += 1;
    }
    println!("{compared} conformance queries have a grouped pass");
    assert!(compared > 0);
}
