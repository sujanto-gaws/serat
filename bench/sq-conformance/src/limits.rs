//! `too-large` (conformance.md §3.2, closing paragraph): one query just inside and
//! one just outside each limit of lowering.md §8. The one inside must also run,
//! which shows that the limit is below SQLite's.

use serat_sq::Code;

use crate::exec;
use crate::fixture::Fixture;

/// One limit's two queries.
#[derive(Debug)]
pub struct Pair {
    /// Which limit.
    pub name: &'static str,
    /// Accepted, and runs.
    pub inside: String,
    /// Refused with `too-large`.
    pub outside: String,
    /// For the emitted-SQL limit: the query one level below `inside`.
    pub below: Option<String>,
}

/// lowering.md §8: emitted SQL, 256 KiB.
const SQL_CAP: usize = 256 * 1024;

fn repeat(n: usize, part: &str, separator: &str) -> String {
    vec![part; n].join(separator)
}

fn each(n: usize, part: impl Fn(usize) -> String, separator: &str) -> String {
    (0..n).map(part).collect::<Vec<_>>().join(separator)
}

/// The depth pair exactly as conformance.md words it: a `+` chain of 200 operands
/// whose last is a parenthesised `+` chain of `n` more, every operand `budget`.
/// 201 + n deep by lowering.md §8, so 199 is the last accepted.
#[must_use]
pub fn depth_query(n: usize) -> String {
    format!(
        "from type:project select {} + ({})",
        repeat(199, "budget", " + "),
        repeat(n, "budget", " + ")
    )
}

fn text_query(bytes: usize) -> String {
    let head = "from notes //";
    format!("{head}{}", "x".repeat(bytes - head.len()))
}

/// `ends_with` writes its first argument twice, so each level doubles the SQL.
fn sql_query(levels: usize) -> String {
    let mut text = "owner".to_owned();
    for _ in 0..levels {
        text = format!("if(ends_with({text}, \"a\"), \"b\", \"c\")");
    }
    format!("from type:project select {text}")
}

/// Every pair. The last size accepted is written here from lowering.md §8, not
/// read from the crate.
///
/// # Errors
///
/// No nesting of `ends_with` reached the SQL size limit.
pub fn pairs(fixture: &Fixture) -> Result<Vec<Pair>, String> {
    let pair = |name, query: &dyn Fn(usize) -> String, last: usize| Pair {
        name,
        inside: query(last),
        outside: query(last + 1),
        below: None,
    };
    let nested = |open: &'static str, close: &'static str| {
        move |n: usize| {
            format!(
                "from type:project select {}budget{}",
                open.repeat(n),
                close.repeat(n)
            )
        }
    };
    // The SQL limit is in bytes of output, which no query hits exactly: the pair is
    // the deepest nesting accepted and the next one.
    let levels = (1..=40)
        .find(|&n| exec::compiled(fixture, &sql_query(n), None, &[]).is_err())
        .ok_or("the emitted-SQL limit was never reached")?;
    Ok(vec![
        pair("query text, 16 KiB", &text_query, 16 * 1024),
        pair(
            "field keys, 40",
            &|n| {
                format!(
                    "from notes where {}",
                    each(n, |i| format!("k{i} = 1"), " or ")
                )
            },
            40,
        ),
        pair(
            "select columns, 100",
            &|n| format!("from notes select {}", repeat(n, "title", ", ")),
            100,
        ),
        pair(
            "sort keys, 16",
            &|n| format!("from notes sort {}", repeat(n, "title", ", ")),
            16,
        ),
        pair(
            "group by keys, 16",
            &|n| {
                format!(
                    "from notes group by {} select count()",
                    repeat(n, "title", ", ")
                )
            },
            16,
        ),
        pair(
            "rollups, 8",
            &|n| {
                format!(
                    "from notes {}",
                    each(n, |i| format!("let r{i} = rollup(out, count)"), " ")
                )
            },
            8,
        ),
        pair(
            "lets, 32",
            &|n| format!("from notes {}", each(n, |i| format!("let l{i} = {i}"), " ")),
            32,
        ),
        pair("nested parentheses, 64", &nested("(", ")"), 64),
        pair("nested calls, 64", &nested("abs(", ")"), 64),
        pair("nested unary -, 64", &nested("-", ""), 64),
        pair(
            "nested not, 64",
            &|n| format!("from notes where {}true", "not ".repeat(n)),
            64,
        ),
        pair(
            "and chain, 200",
            &|n| format!("from notes where {}", repeat(n, "title = \"a\"", " and ")),
            // The source counts as one condition.
            199,
        ),
        pair(
            "or chain, 200",
            &|n| format!("from notes where {}", repeat(n, "title = \"a\"", " or ")),
            200,
        ),
        pair(
            "+ chain, 200",
            &|n| format!("from type:project select {}", repeat(n, "budget", " + ")),
            200,
        ),
        pair(
            "* chain, 200",
            &|n| format!("from type:project select {}", repeat(n, "budget", " * ")),
            200,
        ),
        pair(
            "concat, 200",
            &|n| format!("from notes select concat({})", repeat(n, "title", ", ")),
            200,
        ),
        pair("tree depth, 400", &depth_query, 199),
        Pair {
            below: Some(sql_query(levels - 2)),
            ..pair("emitted SQL, 256 KiB", &sql_query, levels - 1)
        },
    ])
}

/// Run one pair.
///
/// # Errors
///
/// The inside query did not compile or run as one statement, or the outside one
/// was not refused as `too-large`.
pub fn run(fixture: &Fixture, pair: &Pair) -> Result<(), String> {
    let compiled = exec::compiled(fixture, &pair.inside, None, &[]).map_err(|e| {
        format!(
            "inside: refused: {:?}",
            e.iter().map(|d| d.code.as_str()).collect::<Vec<_>>()
        )
    })?;
    exec::one_statement(&fixture.conn, &compiled.sql).map_err(|e| format!("inside: {e:.200}"))?;
    exec::run(fixture, &compiled).map_err(|e| format!("inside: {e}"))?;
    if let Some(below) = &pair.below {
        // No query hits a byte limit exactly, and the pair was found by asking the
        // compiler. So check the size: each level doubles the SQL, so the next
        // one is predicted from the last two, and the cap must lie between.
        let below =
            exec::compiled(fixture, below, None, &[]).map_err(|_| "below: refused".to_owned())?;
        let (under, at) = (below.sql.len(), compiled.sql.len());
        let next = at + 2 * at.saturating_sub(under);
        if at > SQL_CAP || next <= SQL_CAP {
            return Err(format!(
                "the SQL limit is not 256 KiB: {at} bytes accepted, about {next} refused"
            ));
        }
    }
    match exec::compiled(fixture, &pair.outside, None, &[]) {
        Ok(_) => Err("outside: compiled".to_owned()),
        Err(e) if e.iter().all(|d| d.code == Code::TooLarge) => Ok(()),
        Err(e) => Err(format!(
            "outside: {:?}",
            e.iter().map(|d| d.code.as_str()).collect::<Vec<_>>()
        )),
    }
}
