//! NFR-PRF-05: a query returning 500 rows over the 20k vault, under 100 ms at p95
//! (TC-036, tasks #276 and #242; FR-STR-06, US-11, C-06; ADR-0010, ADR-0019, ADR-0022
//! Amendment 1).
//!
//! At least one query for each shape class of the lowering, the slowest bound ones found
//! included. The list is a floor: a bound shape found slower is added to it. Each query's
//! row count is pinned, so an empty or short result cannot pass. The clock covers what serat-app's
//! `QueryService` does with cached table sizes, on a warm read connection: snapshot,
//! compile against the live registry, bind, run and read every row with its
//! provenance. It composes the two crates itself, because a bench may not link
//! serat-app.
//!
//! The rule (PRD v1.20, ADR-0022 Amendments 1 and 2): every shape is held to the limit
//! except one kind, which is reported while the same query without the rollup is held
//! in its place. It has a rollup that runs before the limit, either a full scan or a
//! rollup that reads more than links, and an estimate above the warn tier; that is read
//! from the `Plan` and the estimate. The [`RANGE`] rows are reported too: PRD v1.20
//! binds them, and ADR-0022 Amendment 3 (task #332) computes them in one grouped pass.
//! They are asserted only after a hosted run of both rows on ubuntu-latest and
//! windows-latest; until then they count as misses at the gate.
//!
//! The estimate's own cost (task #301: one count for a folder or link source) is
//! reported for those sources and is part of every shape's figure.
//!
//! `--assert` makes a miss fail the run; without it the figures are reported. No row is
//! owed (ADR-0019 amendment of 2026-12-25): every asserted shape is in the gated job.
//!
//! ```text
//! cargo run --release -p budget --bin p2-query -- --assert
//! ```

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use budget::{Samples, ensure_vault};
use serat_core::IndexError;
use serat_index::query::{QueryOutcome, ROW_CAP, TableSizes, WARN_WORK};
use serat_index::{Reader, index_path, rebuild, schema};
use serat_parse::CommonMarkParser;
use serat_sq::{Context, Plan, compile};

/// NFR-PRF-05, in milliseconds.
const LIMIT_MS: f64 = 100.0;
const WARMUPS: usize = 3;
const ITERATIONS: usize = 50;

struct Shape {
    name: &'static str,
    text: &'static str,
    /// Rows the query returns on the 20k vault.
    rows: usize,
    /// The query without its early rollups, for a shape that may be exempt.
    remainder: Option<&'static str>,
}

const fn shape(name: &'static str, text: &'static str) -> Shape {
    Shape {
        name,
        text,
        rows: 500,
        remainder: None,
    }
}

const SHAPES: &[Shape] = &[
    shape(
        "typed-range",
        "from type:project where due >= 2000-01-01 select title, due sort due",
    ),
    shape(
        "typed-fields",
        "from type:project select title, status, owner, due, est",
    ),
    shape(
        "all-notes-paged",
        "from notes select title, status, due, owner",
    ),
    shape(
        "all-notes-filtered",
        "from notes where status = \"active\" select title, status sort title",
    ),
    shape("tag", "from #permanent select title, status"),
    shape("folder", "from folder:\"{folder}\" select title, status"),
    shape(
        "open-tasks",
        "from tasks where not done select text, due, note.title sort due",
    ),
    Shape {
        name: "group-by",
        text: "from notes group by status select status, count()",
        rows: 7,
        remainder: None,
    },
    shape(
        "group-by-two-keys",
        "from notes group by status, owner select status, owner, count()",
    ),
    shape(
        "all-notes-sort-by-field",
        "from notes select title, status, due sort due",
    ),
    shape(
        "open-tasks-sort-by-note-field",
        "from tasks where not done select text, note.title, note.status sort note.status",
    ),
    shape(
        "link-source",
        "from backlinks([[{hub}]]) select title, status",
    ),
    shape(
        "folder-sort-by-rollup",
        "from folder:\"{folder}\" let n = rollup(out, count) select title, n sort n desc",
    ),
    shape(
        "folder-sort-by-in-rollup",
        "from folder:\"{folder}\" let n = rollup(in, count) select title, n sort n desc",
    ),
    Shape {
        name: "folder-sort-by-sum-rollup",
        text: "from folder:\"{folder}\" let n = rollup(out.est, sum) select title, n sort n desc",
        rows: 500,
        remainder: Some("from folder:\"{folder}\" select title"),
    },
    Shape {
        name: "folder-sort-by-task-sum-rollup",
        text: "from folder:\"{folder}\" let n = rollup(out.tasks[status != \"done\"].est, sum) \
         select title, n sort n desc",
        rows: 500,
        remainder: Some("from folder:\"{folder}\" select title"),
    },
    Shape {
        name: "folder-sort-by-filtered-count",
        text: "from folder:\"{folder}\" let n = rollup(out[type = \"meeting\"], count) \
         select title, n sort n desc",
        rows: 500,
        remainder: Some("from folder:\"{folder}\" select title"),
    },
    shape(
        "typed-sort-by-in-rollup",
        "from type:project let n = rollup(in, count) select title, n sort n desc",
    ),
    shape(
        "board-rollup-after-limit",
        "from type:project let n = rollup(out, count) select title, n sort title \
         as board group by status",
    ),
    shape(
        "typed-sort-by-rollup",
        "from type:project let n = rollup(out, count) select title, n sort n desc",
    ),
    shape(
        "all-notes-shown-rollup",
        "from notes let n = rollup(out, count) select title, n sort title",
    ),
    Shape {
        name: "all-notes-sort-by-rollup",
        text: "from notes let n = rollup(out, count) select title, n sort n desc",
        rows: 500,
        remainder: Some("from notes select title"),
    },
];

/// A sorted sum rollup over folders of about 1,800 and 2,800 notes: under the warn
/// tier, so bound (PRD v1.20), and measured over the limit in review of #301. Reported,
/// not asserted, until a hosted run of the grouped pass is on record (ADR-0022
/// Amendment 3, *Budget it must meet*).
const RANGE: &[(&str, &str)] = &[
    (
        "range-sum-rollup-meetings",
        "from folder:\"meetings\" let n = rollup(out.est, sum) select title, n sort n desc",
    ),
    (
        "range-sum-rollup-inbox",
        "from folder:\"inbox\" let n = rollup(out.est, sum) select title, n sort n desc",
    ),
];

/// The `in` direction of a grouped rollup: two folders, and a source of a few notes, where
/// a plan that starts from a value index reads far more than it needs (review of #332).
/// Bound, so asserted (ADR-0019 §2). `{few}` is a note that [`FEW`] notes link to.
const INWARD: &[(&str, &str, usize)] = &[
    (
        "range-sum-rollup-meetings-in",
        "from folder:\"meetings\" let n = rollup(in.est, sum) select title, n sort n desc",
        500,
    ),
    (
        "range-sum-rollup-inbox-in",
        "from folder:\"inbox\" let n = rollup(in.est, sum) select title, n sort n desc",
        500,
    ),
    (
        "range-sum-rollup-backlinks-in",
        "from backlinks([[{few}]]) let n = rollup(in.est, sum) select title, n sort n desc",
        FEW,
    ),
];

/// The notes that link to the target of the small `in` row.
const FEW: usize = 5;

/// ADR-0022 Amendment 1 §1 (a), as the note of #298 reads it, and (b). Clause (c) is
/// the remainder's own gate.
fn exempt(plan: &Plan, estimate: u64) -> bool {
    plan.rollups
        .iter()
        .any(|r| !r.after_limit && (plan.full_scan || !r.links_only))
        && estimate > WARN_WORK
}

struct Ran {
    rows: usize,
    estimate: u64,
    plan: Plan,
}

fn once(reader: &Reader, sizes: &TableSizes, text: &str) -> Result<Ran, IndexError> {
    reader.snapshot(|snapshot| {
        let types = snapshot.types()?;
        let stale = snapshot.stale_types()?;
        let context = Context {
            schema: &types,
            stale: &stale,
            today: "2026-03-01",
            this_note: None,
            row_cap: ROW_CAP,
        };
        let failed = |message: String| IndexError::Sqlite { message };
        let compiled = compile(text, &context).map_err(|e| failed(format!("{text}: {e:?}")))?;
        match snapshot.run(&compiled.statement(), sizes)? {
            QueryOutcome::Rows { rows, work } => Ok(Ran {
                rows: rows.rows.len(),
                estimate: work,
                plan: compiled.plan.clone(),
            }),
            other => Err(failed(format!("{text}: {other:?}"))),
        }
    })
}

/// Time one shape and print its line. Returns the p95 and whether it is exempt.
fn timed(
    reader: &Reader,
    sizes: &TableSizes,
    name: &str,
    text: &str,
    rows: usize,
) -> Result<(f64, bool), String> {
    let run = || once(reader, sizes, text).map_err(|e| e.to_string());
    for _ in 0..WARMUPS {
        run()?;
    }
    let mut samples = Samples::new();
    let mut last = run()?;
    for _ in 0..ITERATIONS {
        let started = Instant::now();
        last = run()?;
        samples.push(started.elapsed());
    }
    if last.rows != rows {
        return Err(format!(
            "{name} returned {} rows, expected {rows}: {text}",
            last.rows
        ));
    }
    let exempted = exempt(&last.plan, last.estimate);
    let p95 = samples.percentile(0.95);
    println!(
        "{name:34} p50 {:7.1} ms  p95 {p95:7.1} ms  min {:7.1}  max {:7.1}  determinate {:3}  \
         rows {:3}  estimate {:8}  exempt {:4}  {text}",
        samples.percentile(0.5),
        samples.min(),
        samples.max(),
        if samples.determinate(LIMIT_MS) {
            "yes"
        } else {
            "no"
        },
        last.rows,
        last.estimate,
        if exempted { "yes" } else { "no" },
    );
    Ok((p95, exempted))
}

/// Time the estimate alone, its source count included, and print the line.
fn price_cost(
    reader: &Reader,
    sizes: &TableSizes,
    name: &str,
    text: &str,
) -> Result<(), IndexError> {
    reader.snapshot(|snapshot| {
        let types = snapshot.types()?;
        let context = Context {
            schema: &types,
            stale: &[],
            today: "2026-03-01",
            this_note: None,
            row_cap: ROW_CAP,
        };
        let compiled = compile(text, &context).map_err(|e| IndexError::Sqlite {
            message: format!("{text}: {e:?}"),
        })?;
        let statement = compiled.statement();
        let mut work = snapshot.price(&statement, sizes)?;
        let mut samples = Samples::new();
        for _ in 0..ITERATIONS {
            let started = Instant::now();
            work = snapshot.price(&statement, sizes)?;
            samples.push(started.elapsed());
        }
        println!(
            "estimate alone, {name}: p50 {:.3} ms, p95 {:.3} ms, {work} lookups",
            samples.percentile(0.5),
            samples.percentile(0.95)
        );
        Ok(())
    })
}

/// The load averages, which a sitting records with its figures (ADR-0019).
fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .map_or_else(|_| "not reported here".to_owned(), |l| l.trim().to_owned())
}

/// Every shape, then the names that are held to the limit and miss it.
fn measure_all(work: &Path, assert: bool) -> Result<(), String> {
    let conn = schema::open(&index_path(work)).map_err(|e| e.to_string())?;
    let folder: String = conn
        .query_row(
            "SELECT substr(path, 1, instr(path, '/') - 1) FROM notes
              WHERE instr(path, '/') > 1 GROUP BY 1 ORDER BY count(*) DESC, 1 LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    // The most linked-to note, by path so that the link names one file.
    let hub: String = conn
        .query_row(
            "SELECT substr(n.path, 1, length(n.path) - 3) FROM links l
               JOIN notes n ON n.id = l.dst_note WHERE n.path LIKE '%.md'
              GROUP BY n.id ORDER BY count(DISTINCT l.src_note) DESC, n.path LIMIT 1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let few: String = conn
        .query_row(
            "SELECT substr(n.path, 1, length(n.path) - 3) FROM links l
               JOIN notes n ON n.id = l.dst_note WHERE n.path LIKE '%.md'
              GROUP BY n.id HAVING count(DISTINCT l.src_note) = ?1 ORDER BY n.path LIMIT 1",
            [FEW as i64],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    drop(conn);
    let reader = Reader::open(&index_path(work)).map_err(|e| e.to_string())?;
    let sizes = reader
        .snapshot(|s| s.table_sizes())
        .map_err(|e| e.to_string())?;
    println!(
        "notes {}, fields {}, tasks {}, links {}",
        sizes.notes, sizes.fields, sizes.tasks, sizes.links
    );
    println!("load before the shapes: {}", load());
    let mut counting = Samples::new();
    for _ in 0..ITERATIONS {
        let started = Instant::now();
        reader
            .snapshot(|s| s.table_sizes())
            .map_err(|e| e.to_string())?;
        counting.push(started.elapsed());
    }
    println!(
        "table sizes (cached by the caller, not in the figures below): p50 {:.1} ms, p95 {:.1} ms",
        counting.percentile(0.5),
        counting.percentile(0.95)
    );

    for (name, text) in [
        ("folder", "from folder:\"{folder}\" select title"),
        ("link-source", "from backlinks([[{hub}]]) select title"),
    ] {
        let text = text.replace("{folder}", &folder).replace("{hub}", &hub);
        price_cost(&reader, &sizes, name, &text).map_err(|e| e.to_string())?;
    }
    // The most sides a source can usefully have: the counting stays bounded.
    for (name, op) in [("190-and", " and "), ("190-or", " or ")] {
        let side = format!("folder:\"{folder}\"");
        let text = format!("from {} select title", vec![side; 190].join(op));
        price_cost(&reader, &sizes, name, &text).map_err(|e| e.to_string())?;
    }
    for (name, text) in RANGE {
        timed(&reader, &sizes, name, text, 500)?;
    }

    let mut gated = 0;
    let mut misses = Vec::new();
    let mut judge = |name: String, p95: f64| {
        gated += 1;
        if p95 > LIMIT_MS {
            misses.push(format!("{name} p95 {p95:.1} ms"));
        }
    };
    for (name, text, rows) in INWARD {
        let text = text.replace("{few}", &few);
        let (p95, exempt) = timed(&reader, &sizes, name, &text, *rows)?;
        if exempt {
            return Err(format!("{name} is exempt, so nothing gates it"));
        }
        judge((*name).to_owned(), p95);
    }
    for shape in SHAPES {
        let text = shape
            .text
            .replace("{folder}", &folder)
            .replace("{hub}", &hub);
        let (p95, exempt) = timed(&reader, &sizes, shape.name, &text, shape.rows)?;
        if !exempt {
            judge(shape.name.to_owned(), p95);
        }
        match shape.remainder {
            Some(rest) => {
                let rest = rest.replace("{folder}", &folder);
                let name = format!("{}-remainder", shape.name);
                let (p95, still) = timed(&reader, &sizes, &name, &rest, shape.rows)?;
                if still {
                    return Err(format!("{name} is itself exempt, so nothing gates it"));
                }
                judge(name, p95);
            }
            None if exempt => {
                return Err(format!(
                    "{} is exempt and has no remainder to gate (ADR-0022 Amendment 1 (c))",
                    shape.name
                ));
            }
            None => {}
        }
    }

    println!("load after the shapes: {}", load());

    if misses.is_empty() {
        println!("NFR-PRF-05: {gated} gated shapes, every p95 <= {LIMIT_MS} ms");
        return Ok(());
    }
    let report = format!(
        "NFR-PRF-05: {} of {gated} gated shapes over {LIMIT_MS} ms: {}",
        misses.len(),
        misses.join("; ")
    );
    if assert {
        Err(report)
    } else {
        println!("{report} (reported, not asserted: no --assert)");
        Ok(())
    }
}

fn run() -> Result<(), String> {
    let assert = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--assert" => true,
        other => return Err(format!("unknown arguments {other:?}; expected --assert")),
    };
    let vault = ensure_vault("20k")?;
    let work = std::env::temp_dir().join(format!("p2-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let source = serat_vault::Vault::open(&vault.path).map_err(|e| e.to_string())?;
    rebuild(&source, &CommonMarkParser, &vault.path, &work).map_err(|e| e.to_string())?;

    let measured = measure_all(&work, assert);
    let _ = std::fs::remove_dir_all(&work);
    measured
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("p2-query: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use serat_core::{SchemaProvider, TypeSpec};
    use serat_sq::{Context, compile};

    use super::*;

    struct NoTypes;

    impl SchemaProvider for NoTypes {
        fn type_spec(&self, _: &str) -> Option<&TypeSpec> {
            None
        }
        fn spec_hash(&self, _: &str) -> Option<&str> {
            None
        }
        fn type_specs(&self) -> Vec<&TypeSpec> {
            Vec::new()
        }
    }

    /// NFR-PRF-05, ADR-0022 Amendment 1: the warning alone never exempts, and nor
    /// does a full scan whose rollup runs after the limit.
    #[test]
    fn only_an_early_rollup_over_the_warn_tier_may_be_exempt() {
        let plan = |text: &str| {
            compile(
                text,
                &Context {
                    schema: &NoTypes,
                    stale: &[],
                    today: "2026-03-01",
                    this_note: None,
                    row_cap: ROW_CAP,
                },
            )
            .expect(text)
            .plan
        };
        let early = plan("from notes let n = rollup(out, count) select title, n sort n desc");
        assert!(exempt(&early, WARN_WORK + 1));
        assert!(!exempt(&early, WARN_WORK));
        let shown = plan("from notes let n = rollup(out, count) select title, n sort title");
        assert!(!exempt(&shown, WARN_WORK + 1));
        assert!(!exempt(&plan("from notes select title"), WARN_WORK + 1));
        let narrowed =
            plan("from folder:\"a\" let n = rollup(out, count) select title, n sort n desc");
        assert!(!exempt(&narrowed, WARN_WORK + 1));
        // PRD v1.20: narrowed, a rollup that reads more than links is exempt too.
        let filtered = plan(
            "from folder:\"a\" let n = rollup(out[status = \"x\"], count) select title, n sort n desc",
        );
        assert!(exempt(&filtered, WARN_WORK + 1));
        assert!(!exempt(&filtered, WARN_WORK));
    }
}
