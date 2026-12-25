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
//! The rule (PRD v1.19, ADR-0022 Amendment 1): every shape is held to the limit except
//! one whose plan has a full scan and a rollup that runs before the limit, with an
//! estimate above the warn tier. Such a shape is reported, and the same query without
//! those rollups is held to the limit in its place. The exemption is read from the
//! `Plan` and the estimate, never from the shape's name.
//!
//! `--assert` makes a miss fail the run. It takes the shapes the budgets gate waits for;
//! `--assert --owed` takes the rows of [`OWED`], breaches already on `main`, which fail
//! in a job outside the gate until their task lands (ADR-0019 amendment of 2026-12-25,
//! task #297). With neither flag every shape is reported.
//!
//! ```text
//! cargo run --release -p budget --bin p2-query -- --assert
//! cargo run --release -p budget --bin p2-query -- --assert --owed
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

/// A row that is red for a breach already on `main`, or a candidate for one: it asserts
/// here until a hosted or determinate sitting settles it.
struct Owed {
    name: &'static str,
    /// The task that fixes it or rules on the requirement.
    task: &'static str,
    /// p50 / p95 ms of the sittings so far, on a shared container at load 12 to 15. Not
    /// gate figures.
    figures: &'static str,
}

const fn owed(name: &'static str, task: &'static str, figures: &'static str) -> Owed {
    Owed {
        name,
        task,
        figures,
    }
}

/// The closed owed list. The owning task's change takes a row out again; no row that
/// was ever green may be put in.
const OWED: &[Owed] = &[
    owed(
        "folder-sort-by-rollup",
        "#297",
        "#242 review 192/304, #297 probe 174/224",
    ),
    owed(
        "folder-sort-by-in-rollup",
        "#297",
        "#297 probe 292/352, #242 fix round 208/258",
    ),
    owed(
        "typed-sort-by-in-rollup",
        "#297",
        "#242 review 168/208, #297 probe 159/214",
    ),
    owed(
        "all-notes-sort-by-field",
        "#297",
        "#242 review 137/163, #297 probe 112/138",
    ),
    owed(
        "open-tasks-sort-by-note-field",
        "#297",
        "#242 review 103/152, #297 probe 103/161",
    ),
];

/// TC-036-ROLL-SUM, -TASKS and -FILTER (PRD v1.20, #298): reported, never asserted,
/// with the remainder asserted in their place. **Interim:** by name, whatever the
/// estimate, until #301 prices a folder or link source by its real row count. #301
/// removes this list; from then such a shape is exempt only above the warn tier, by
/// what its `Plan` says its rollup reads.
const REPORTED_BY_NAME: &[&str] = &[
    "folder-sort-by-sum-rollup",
    "folder-sort-by-task-sum-rollup",
    "folder-sort-by-filtered-count",
];

fn owed_row(name: &str) -> Option<&'static Owed> {
    OWED.iter().find(|o| o.name == name)
}

/// What a run takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Every shape, judged by nothing.
    Report,
    /// The shapes not in [`OWED`], asserted.
    Gated,
    /// The rows of [`OWED`], asserted.
    Owed,
}

impl Mode {
    fn takes(self, name: &str) -> bool {
        match self {
            Mode::Report => true,
            Mode::Gated => owed_row(name).is_none(),
            Mode::Owed => owed_row(name).is_some(),
        }
    }
}

/// ADR-0022 Amendment 1 §1 (a) and (b). Clause (c) is the remainder's own gate.
fn exempt(plan: &Plan, estimate: u64) -> bool {
    plan.full_scan && plan.rollups.iter().any(|r| !r.after_limit) && estimate > WARN_WORK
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
    let exempt = exempt(&last.plan, last.estimate);
    let p95 = samples.percentile(0.95);
    println!(
        "{name:34} p50 {:7.1} ms  p95 {p95:7.1} ms  min {:7.1}  max {:7.1}  determinate {:3}  \
         rows {:3}  estimate {:8}  exempt {:3}  {text}",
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
        if exempt { "yes" } else { "no" },
    );
    Ok((p95, exempt))
}

/// The load averages, which a sitting records with its figures (ADR-0019).
fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .map_or_else(|_| "not reported here".to_owned(), |l| l.trim().to_owned())
}

/// Every shape, then the names that are held to the limit and miss it.
fn measure_all(work: &Path, mode: Mode) -> Result<(), String> {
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

    let mut gated = 0;
    let mut misses = Vec::new();
    let mut judge = |name: String, p95: f64| {
        gated += 1;
        if p95 > LIMIT_MS {
            misses.push(format!("{name} p95 {p95:.1} ms"));
        }
    };
    for shape in SHAPES.iter().filter(|s| mode.takes(s.name)) {
        if let Some(row) = owed_row(shape.name) {
            println!("{}: owed, task {} ({})", row.name, row.task, row.figures);
        }
        let text = shape
            .text
            .replace("{folder}", &folder)
            .replace("{hub}", &hub);
        let (p95, by_plan) = timed(&reader, &sizes, shape.name, &text, shape.rows)?;
        let by_name = REPORTED_BY_NAME.contains(&shape.name);
        if by_name {
            println!("{}: reported by name until #301 (PRD v1.20)", shape.name);
        }
        let exempt = by_plan || by_name;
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

    let set = match mode {
        Mode::Owed => "owed",
        Mode::Report | Mode::Gated => "gated",
    };
    if misses.is_empty() {
        println!("NFR-PRF-05: {gated} {set} shapes, every p95 <= {LIMIT_MS} ms");
        return Ok(());
    }
    let report = format!(
        "NFR-PRF-05: {} of {gated} {set} shapes over {LIMIT_MS} ms: {}",
        misses.len(),
        misses.join("; ")
    );
    if mode == Mode::Report {
        println!("{report} (reported, not asserted: no --assert)");
        Ok(())
    } else {
        Err(report)
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mode = match args.as_slice() {
        [] => Mode::Report,
        ["--assert"] => Mode::Gated,
        ["--assert", "--owed"] => Mode::Owed,
        other => {
            return Err(format!(
                "unknown arguments {other:?}; expected --assert [--owed]"
            ));
        }
    };
    let vault = ensure_vault("20k")?;
    let work = std::env::temp_dir().join(format!("p2-query-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let source = serat_vault::Vault::open(&vault.path).map_err(|e| e.to_string())?;
    rebuild(&source, &CommonMarkParser, &vault.path, &work).map_err(|e| e.to_string())?;

    let measured = measure_all(&work, mode);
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
    fn only_a_full_scan_with_an_early_rollup_over_the_warn_tier_is_exempt() {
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
    }

    /// PRD v1.20: a row reported by name has a remainder to assert, and is not owed.
    #[test]
    fn a_row_reported_by_name_is_gated_through_its_remainder() {
        for name in REPORTED_BY_NAME {
            let found: Vec<_> = SHAPES.iter().filter(|s| s.name == *name).collect();
            assert_eq!(found.len(), 1, "{name}");
            assert!(found[0].remainder.is_some(), "{name}");
            assert!(Mode::Gated.takes(name), "{name}");
        }
    }

    /// ADR-0019 amendment of 2026-12-25: every owed row names a shape and a task, and
    /// the two asserting runs split the shapes between them.
    #[test]
    fn the_owed_list_and_the_gated_set_partition_the_shapes() {
        for row in OWED {
            assert_eq!(
                SHAPES.iter().filter(|s| s.name == row.name).count(),
                1,
                "{}",
                row.name
            );
            assert!(row.task.starts_with('#'), "{}", row.name);
        }
        for shape in SHAPES {
            assert!(Mode::Gated.takes(shape.name) != Mode::Owed.takes(shape.name));
            assert!(
                shape.remainder.is_none() || Mode::Gated.takes(shape.name),
                "{}: an exempt shape is not an owed one",
                shape.name
            );
        }
    }
}
