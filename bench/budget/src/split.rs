//! What `S_shell` and `S_settle` are made of (task #219, architecture §3.4; ADR-0014,
//! ADR-0019). TC-246 and TC-248.
//!
//! **Serves NFR-PRF-01, NFR-PRF-08, US-35, RISK-016.** Everything here is reported. No
//! part is a budget, nothing here decides a verdict, and `prf01-serat-term` does not read
//! any of it. The seven marks and terms of `trace` stay as they are.
//!
//! The new trace fields are optional. Each part of a term is taken between the same two
//! marks as the term itself, so the parts add up to it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value, json};

use crate::subject::ColdStartVaultGuard;
use crate::trace::StartupTrace;

/// How far a point may lie before the one ahead of it (two clocks, and WebKit rounds
/// page times to 1 ms).
pub const STEP_BACK_TOLERANCE_MS: f64 = 2.0;

/// The page and Rust points of one start, each `t0_to_<name>_ms` in the trace.
pub const POINT_NAMES: [&str; 12] = [
    "navigation",
    "entry_served",
    "entry_run",
    "modules_run",
    "mounted",
    "frame_1",
    "frame_2",
    "paint_sent",
    "tree_asked",
    "root_sent",
    "root_applied",
    "tree_sent",
];
/// The first eight points cut `S_shell`; the rest cut `S_settle`.
const SHELL_POINTS: usize = 8;

/// The nine parts of `S_shell`, `window_created` to `window_visible`.
pub const SHELL_PARTS: [&str; 9] = [
    "shell_process",
    "shell_document",
    "shell_load",
    "shell_evaluate",
    "shell_mount",
    "shell_frame",
    "shell_paint",
    "shell_evidence",
    "shell_delivery",
];
/// The five parts of `S_settle`, `window_visible` to `vault_usable`. Each is named after
/// the point it ends at; `settle_rest` ends at `vault_usable`.
pub const SETTLE_PARTS: [&str; 5] = [
    "settle_tree_asked",
    "settle_root_sent",
    "settle_root_applied",
    "settle_tree_sent",
    "settle_rest",
];

/// The optional trace fields of task #219.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Points {
    /// In the order of [`POINT_NAMES`], ms since `t0`.
    pub ms: [Option<f64>; 12],
    /// `index` or `walk`: where the root listing came from.
    pub root_source: Option<String>,
    /// The web view's version, as the program reports it.
    pub webview_version: Option<String>,
}

impl Points {
    /// Read the optional fields from one trace line. Anything absent or `null` is `None`.
    #[must_use]
    pub fn parse(line: &str) -> Points {
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
            return Points::default();
        };
        let mut ms = [None; 12];
        for (slot, name) in ms.iter_mut().zip(POINT_NAMES) {
            *slot = map.get(&format!("t0_to_{name}_ms")).and_then(Value::as_f64);
        }
        Points {
            ms,
            root_source: map
                .get("root_source")
                .and_then(Value::as_str)
                .filter(|s| matches!(*s, "index" | "walk"))
                .map(str::to_owned),
            webview_version: map
                .get("webview_version")
                .and_then(Value::as_str)
                .filter(|s| is_version(s))
                .map(str::to_owned),
        }
    }
}

fn is_version(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// The parts of one start.
#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    /// In the order of [`SHELL_PARTS`].
    pub shell: [f64; 9],
    /// In the order of [`SETTLE_PARTS`].
    pub settle: [f64; 5],
}

/// Cut `lo..hi` at the points. A point before the one ahead of it gives a part of 0, and
/// nothing reaches past `hi`, so the parts always add up to `hi - lo`.
fn cut<const N: usize>(lo: f64, points: &[f64], hi: f64) -> [f64; N] {
    let mut out = [0.0; N];
    let mut prev = lo;
    for (slot, point) in out.iter_mut().zip(points.iter().copied().chain([hi])) {
        let at = point.max(prev).min(hi);
        *slot = at - prev;
        prev = at;
    }
    out
}

fn in_order(chain: &[(&str, f64)]) -> Result<(), String> {
    for pair in chain.windows(2) {
        if pair[1].1 < pair[0].1 - STEP_BACK_TOLERANCE_MS {
            return Err(format!(
                "{} is {:.1} ms before {}",
                pair[1].0,
                pair[0].1 - pair[1].1,
                pair[0].0
            ));
        }
    }
    Ok(())
}

/// The parts whose two points stand the other way round, with the difference as measured.
/// [`split`] shows each as 0: up to the tolerance it is rounding, and before a mark
/// (`navigation` before `window_created`, tree points before the paint) it is how the two
/// run side by side.
#[must_use]
pub fn below_zero(trace: &StartupTrace) -> Vec<(&'static str, f64)> {
    let at = trace.points.ms;
    let mut out = Vec::new();
    let mut cut_raw = |names: &[&'static str], lo: f64, points: &[Option<f64>], hi: f64| {
        let ends = points.iter().copied().chain([Some(hi)]);
        let mut prev = Some(lo);
        for (name, end) in names.iter().zip(ends) {
            if let (Some(a), Some(b)) = (prev, end)
                && b < a
            {
                out.push((*name, b - a));
            }
            prev = end;
        }
    };
    cut_raw(
        &SHELL_PARTS,
        trace.window_created_ms,
        &at[..SHELL_POINTS],
        trace.window_visible_ms,
    );
    cut_raw(
        &SETTLE_PARTS,
        trace.window_visible_ms,
        &at[SHELL_POINTS..],
        trace.vault_usable_ms,
    );
    out
}

/// The split of one start, or why it has none. The terms are untouched either way.
///
/// `navigation` may lie before `window_created`, and tree points before the paint: the
/// part is then 0.
///
/// # Errors
/// A point is missing, or one lies more than [`STEP_BACK_TOLERANCE_MS`] before the point
/// ahead of it.
pub fn split(trace: &StartupTrace) -> Result<Split, String> {
    let mut at = [0.0; 12];
    let missing: Vec<&str> = POINT_NAMES
        .iter()
        .zip(trace.points.ms)
        .filter(|(_, v)| v.is_none())
        .map(|(n, _)| *n)
        .collect();
    if !missing.is_empty() {
        return Err(format!("the trace has no {}", missing.join(", ")));
    }
    for (slot, value) in at.iter_mut().zip(trace.points.ms) {
        *slot = value.unwrap_or_default();
    }
    let named = |range: std::ops::Range<usize>| -> Vec<(&str, f64)> {
        range.map(|i| (POINT_NAMES[i], at[i])).collect()
    };
    let mut shell_chain = named(0..SHELL_POINTS);
    shell_chain.push(("window_visible", trace.window_visible_ms));
    in_order(&shell_chain)?;
    let mut tree_chain = named(SHELL_POINTS..POINT_NAMES.len());
    if let Some(first_screen) = trace.tree_first_screen_ms {
        tree_chain.push(("tree_first_screen", first_screen));
    }
    in_order(&tree_chain)?;

    Ok(Split {
        shell: cut(
            trace.window_created_ms,
            &at[..SHELL_POINTS],
            trace.window_visible_ms,
        ),
        settle: cut(
            trace.window_visible_ms,
            &at[SHELL_POINTS..],
            trace.vault_usable_ms,
        ),
    })
}

/// One start of the empty page (`prf01-empty-page`): what a start costs with no code of
/// ours.
#[derive(Clone, Debug, PartialEq)]
pub struct EmptyPage {
    /// The window builder returned.
    pub window_created_ms: f64,
    /// The page's `performance.timeOrigin`.
    pub navigation_ms: f64,
    /// Inside the first `requestAnimationFrame` callback.
    pub frame_1_ms: f64,
    /// Inside the second.
    pub frame_2_ms: f64,
    /// The page's report reached Rust.
    pub received_ms: f64,
    /// The web view's version.
    pub webview_version: Option<String>,
}

impl EmptyPage {
    /// Parse the one line the program writes.
    ///
    /// # Errors
    /// A field is missing, or the build is not a release build.
    pub fn parse(line: &str) -> Result<EmptyPage, String> {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| format!("the empty page wrote no readable line: {e}"))?;
        let num = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .ok_or_else(|| format!("the empty page reported no {key}"))
        };
        if value.get("profile").and_then(Value::as_str) != Some("release") {
            return Err("the empty page program is not a release build".to_owned());
        }
        Ok(EmptyPage {
            window_created_ms: num("t0_to_window_created_ms")?,
            navigation_ms: num("t0_to_navigation_ms")?,
            frame_1_ms: num("t0_to_frame_1_ms")?,
            frame_2_ms: num("t0_to_frame_2_ms")?,
            received_ms: num("t0_to_received_ms")?,
            webview_version: value
                .get("webview_version")
                .and_then(Value::as_str)
                .filter(|s| is_version(s))
                .map(str::to_owned),
        })
    }

    /// Parts named to stand beside Serat's: `empty_process` beside `shell_process`,
    /// `empty_paint` beside `shell_paint`, `empty_to_frame_1` beside everything from
    /// `shell_document` to `shell_frame`.
    #[must_use]
    pub fn parts(&self) -> [(&'static str, f64); 4] {
        let d = |a: f64, b: f64| (b - a).max(0.0);
        [
            (
                "empty_process",
                d(self.window_created_ms, self.navigation_ms),
            ),
            ("empty_to_frame_1", d(self.navigation_ms, self.frame_1_ms)),
            ("empty_paint", d(self.frame_1_ms, self.frame_2_ms)),
            ("empty_delivery", d(self.frame_2_ms, self.received_ms)),
        ]
    }
}

/// One turn: the three kinds of start, in this order.
#[derive(Clone, Debug, Default)]
pub struct Turn {
    /// Serat as the gate starts it (no built index). `None` when that start gave nothing.
    pub serat: Option<StartupTrace>,
    /// Serat on a copy of the vault whose index is built. Report only.
    pub indexed: Option<StartupTrace>,
    /// The empty page.
    pub empty: Option<EmptyPage>,
    /// The kinds whose start failed, with a word of [`failure_word`].
    pub failed: Vec<(&'static str, &'static str)>,
}

/// A start that is not in its turn, and so in no figure of the summary.
#[derive(Clone, Debug)]
pub struct LeftOut {
    /// `serat`, `indexed` or `empty_page`.
    pub kind: &'static str,
    /// The turn, from 1.
    pub start: usize,
    /// `late_window` or `missing_split`.
    pub reason: &'static str,
    /// The reason in words.
    pub why: String,
    /// Whether the same start was then taken again. `false`: the run ended with it.
    pub taken_again: bool,
    /// What it measured, for a start of Serat.
    pub trace: Option<StartupTrace>,
    /// What it measured, for the empty page.
    pub page: Option<EmptyPage>,
}

/// A fixed word for why a start failed. The message itself can hold a path.
#[must_use]
pub fn failure_word(message: &str) -> &'static str {
    if message.starts_with("spawning") || message.starts_with(crate::subject::APP_ABSENT_TAG) {
        "did_not_start"
    } else if message.starts_with("reading")
        || message.contains("exited with")
        || message.contains("did not come up")
    {
        "no_trace"
    } else {
        "refused_trace"
    }
}

/// The one line the owner is asked for after a failure: the reason up to the first path.
#[must_use]
pub fn reason_line(why: &str) -> String {
    let flat = why.split_whitespace().collect::<Vec<_>>().join(" ");
    let safe = match flat.find(['/', '\\']) {
        Some(at) => {
            let before = &flat[..at];
            let whole_words = before.rfind(' ').map_or("", |end| &before[..end]);
            format!("{whole_words} (the rest names a folder and is left out)")
        }
        None => flat,
    };
    let short: String = safe.chars().take(600).collect();
    format!("Reason (safe to send): {short}")
}

/// A whole series.
#[derive(Clone, Debug, Default)]
pub struct Series {
    /// The turns.
    pub turns: Vec<Turn>,
    /// Every start left out: taken again, or the late one the run ended with.
    pub left_out: Vec<LeftOut>,
    /// Why the series ended before all its turns. What was measured is kept.
    pub stopped: Option<String>,
}

/// After this many failed starts the series stops: something is wrong with the machine.
const MAX_FAILED_STARTS: usize = 3;
/// How often one start without a split is taken again.
pub const MAX_REPEATS: usize = 3;

/// A window that is made later than this did not measure Serat. In the owner's November
/// figures the whole platform part was about half a second at p95. A desktop portal that
/// does not answer costs 5 s in the window builder, and about 25 s more before it.
pub const SLOW_WINDOW_MS: f64 = 4000.0;

/// What to tell whoever ran it, when a window came only after seconds.
#[must_use]
pub fn slow_window(program: &str, window_created_ms: f64) -> String {
    format!(
        "the window of {program} was made only after {:.0} s, so the start measures a wait \
         on this computer and not Serat. The usual reason on Linux is that the desktop's \
         portal service (xdg-desktop-portal) does not answer. Restart the computer, or log \
         out and in again, then run the command once more. If it happens again, send this \
         message.",
        window_created_ms / 1000.0
    )
}

/// Start Serat until the start has a split and no late window, at most [`MAX_REPEATS`]
/// further times. The last trace is returned whether it has a split or not; a window that
/// is late in the first turn, or stays late, is an error. Every trace not returned is
/// listed in `left_out`.
fn until_split(
    kind: &'static str,
    n: usize,
    start: &mut impl FnMut(usize) -> Result<StartupTrace, String>,
    left_out: &mut Vec<LeftOut>,
) -> Result<StartupTrace, String> {
    let mut left = MAX_REPEATS;
    loop {
        let trace = start(n)?;
        let (reason, why) = if trace.window_created_ms > SLOW_WINDOW_MS {
            ("late_window", slow_window("Serat", trace.window_created_ms))
        } else {
            match split(&trace) {
                Err(why) if left > 0 => ("missing_split", why),
                _ => return Ok(trace),
            }
        };
        let again = left > 0 && !(reason == "late_window" && n == 0);
        left_out.push(LeftOut {
            kind,
            start: n + 1,
            reason,
            why: why.clone(),
            taken_again: again,
            trace: Some(trace),
            page: None,
        });
        if !again {
            return Err(why);
        }
        left -= 1;
        eprintln!("start {} ({kind}) is taken again: {why}", n + 1);
    }
}

/// A failed start is counted and said; its turn goes without it.
fn counted<T>(
    n: usize,
    kind: &'static str,
    got: Result<T, String>,
    failed: &mut usize,
    turn: &mut Vec<(&'static str, &'static str)>,
) -> Option<T> {
    got.map_err(|e| {
        *failed += 1;
        turn.push((kind, failure_word(&e)));
        eprintln!("start {}: {e}", n + 1);
    })
    .ok()
}

/// Run `turns` turns of Serat, Serat with a built index, and the empty page.
///
/// A start of Serat without a split, or with a window after [`SLOW_WINDOW_MS`], is taken
/// again, up to [`MAX_REPEATS`] times. In the first turn every start must succeed, no
/// window may be late and Serat's must have a split, or nothing is measured: a program or
/// computer that cannot answer is refused before a series is spent on it. Later, a window
/// that stays late, or more than [`MAX_FAILED_STARTS`] failed starts, ends the series and
/// keeps what was measured, with the reason in [`Series::stopped`].
///
/// # Errors
/// The first turn cannot be taken.
pub fn series(
    turns: usize,
    mut serat: impl FnMut(usize) -> Result<StartupTrace, String>,
    mut indexed: impl FnMut(usize) -> Result<StartupTrace, String>,
    mut empty: impl FnMut(usize) -> Result<EmptyPage, String>,
) -> Result<Series, String> {
    let mut out = Series::default();
    let mut failed = 0usize;
    // `until_split` refuses a late window with this text.
    let late = |got: &Result<StartupTrace, String>| {
        got.as_ref()
            .err()
            .filter(|e| e.starts_with("the window of"))
            .cloned()
    };
    let first_must_split = |kind: &str, n: usize, got: &Result<StartupTrace, String>| {
        if n > 0 {
            return Ok(());
        }
        let trace = got
            .as_ref()
            .map_err(|e| format!("the first start ({kind}) failed: {e}"))?;
        split(trace).map(|_| ()).map_err(|why| {
            format!(
                "the first start ({kind}) has no split ({why}), also after {MAX_REPEATS} \
                 repeats. Build the program and the front end beside it from the same commit."
            )
        })
    };
    for n in 0..turns {
        let mut turn = Turn::default();
        let stop = 'turn: {
            let plain = until_split("serat", n, &mut serat, &mut out.left_out);
            if let Some(why) = late(&plain) {
                break 'turn Some(why);
            }
            first_must_split("serat", n, &plain)?;
            turn.serat = counted(n, "serat", plain, &mut failed, &mut turn.failed);
            let built = until_split("indexed", n, &mut indexed, &mut out.left_out);
            if let Some(why) = late(&built) {
                break 'turn Some(why);
            }
            first_must_split("indexed", n, &built)?;
            turn.indexed = counted(n, "indexed", built, &mut failed, &mut turn.failed);
            let page = empty(n);
            match &page {
                Err(e) if n == 0 => {
                    return Err(format!("the first start of the empty page failed: {e}"));
                }
                Ok(p) if p.window_created_ms > SLOW_WINDOW_MS => {
                    let why = slow_window("the empty page", p.window_created_ms);
                    out.left_out.push(LeftOut {
                        kind: "empty_page",
                        start: n + 1,
                        reason: "late_window",
                        why: why.clone(),
                        taken_again: false,
                        trace: None,
                        page: Some(p.clone()),
                    });
                    break 'turn Some(why);
                }
                _ => {}
            }
            turn.empty = counted(n, "empty_page", page, &mut failed, &mut turn.failed);
            (failed > MAX_FAILED_STARTS)
                .then(|| format!("{failed} starts failed, more than {MAX_FAILED_STARTS}"))
        };
        if n == 0
            && let Some(why) = stop
        {
            return Err(why);
        }
        out.turns.push(turn);
        if stop.is_some() {
            out.stopped = stop;
            break;
        }
    }
    Ok(out)
}

/// The empty-page program: `SERAT_EMPTY_PAGE_BIN`, else beside Serat's release build.
///
/// # Errors
/// It is not built.
pub fn empty_page_binary() -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "prf01-empty-page.exe"
    } else {
        "prf01-empty-page"
    };
    let path = std::env::var_os("SERAT_EMPTY_PAGE_BIN").map_or_else(
        || crate::repo_root().join("target/release").join(name),
        PathBuf::from,
    );
    if path.is_file() {
        Ok(path)
    } else {
        Err(
            "the empty-page program is not built; build it with `cargo build --release \
             -p budget --features empty-page --bin prf01-empty-page`"
                .to_owned(),
        )
    }
}

/// One start of the empty page. `t0` is stamped before `spawn()`, as for Serat.
///
/// # Errors
/// It does not start, exits non-zero or writes no usable line.
pub fn empty_page_once(binary: &Path, run: usize) -> Result<EmptyPage, String> {
    let out = std::env::temp_dir().join(format!("serat-empty-{}-{run}.json", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("the system clock is before the epoch: {e}"))?
        .as_nanos();
    let status = Command::new(binary)
        .env("SERAT_STARTUP_TRACE", &out)
        .env("SERAT_STARTUP_T0_UNIX_NANOS", t0.to_string())
        .status()
        .map_err(|e| format!("spawning the empty page: {e}"))?;
    if !status.success() {
        return Err(format!(
            "the empty page, a window with nothing of Serat's in it, did not come up \
             ({status}). The usual reason on Linux is that the desktop's portal service \
             (xdg-desktop-portal) does not answer; restart the computer and run again."
        ));
    }
    let line = std::fs::read_to_string(&out).map_err(|e| format!("reading its line: {e}"))?;
    let _ = std::fs::remove_file(&out);
    EmptyPage::parse(line.trim())
}

/// Removes the indexed copy of the vault, on every way out.
struct Copy(PathBuf);

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Copy the vault's files, without an index.
fn copy_vault(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_name() == ".serat" {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_vault(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// How long the machine is left alone between the last heavy work (build, vault, copy,
/// index) and the first start.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(120);

/// Remove the `.serat/` an interrupted run may have left in the generated vault, so that
/// "no built index" is true. Only a vault under `vaults`, the made-up ones, is touched.
fn remove_left_index(vault: &Path, vaults: &Path) -> Result<(), String> {
    let index = vault.join(".serat");
    if !index.exists() {
        return Ok(());
    }
    if !vault.starts_with(vaults) {
        return Err(
            "the vault is not a generated one under bench, so its index is left".to_owned(),
        );
    }
    std::fs::remove_dir_all(&index).map_err(|e| format!("removing an index left behind: {e}"))
}

/// The series as the owner's run takes it, on the given vault: as the gate starts it, on
/// a copy of it with the index built (beside it, removed afterwards), and the empty page.
///
/// # Errors
/// As [`series`], the copy or its index cannot be made, or a program is missing or older
/// than the front end beside it. `ready` is called after the wait, just before the first
/// start.
pub fn run_series(vault: &Path, turns: usize, ready: impl FnOnce()) -> Result<Series, String> {
    let app = crate::subject::app_binary()?;
    let empty = empty_page_binary()?;
    refuse_stale(&app, &front_end_dir().join("boot.js"))?;
    let mut name = vault.file_name().unwrap_or_default().to_owned();
    name.push("-indexed");
    let copy = Copy(vault.with_file_name(name));
    let _ = std::fs::remove_dir_all(&copy.0);
    copy_vault(vault, &copy.0).map_err(|e| format!("copying the vault: {e}"))?;
    remove_left_index(vault, &crate::repo_root().join("bench/vaults"))?;
    crate::subject::prewarm_index(&copy.0)?;
    eprintln!(
        "Ready. Waiting {} s so that the preparation is not in the measurement. Leave the \
         computer alone until the windows have stopped opening.",
        SETTLE.as_secs()
    );
    std::thread::sleep(SETTLE);
    ready();
    // F-401: `.serat/` is removed after the batch, never between starts.
    let _guard = ColdStartVaultGuard::watch(vault);
    series(
        turns,
        |n| crate::subject::cold_start_once(vault, n),
        |n| crate::subject::cold_start_once(&copy.0, n),
        |n| empty_page_once(&empty, n),
    )
}

/// Refuse a program built before the front end that stands beside it.
///
/// # Errors
/// The program is older than `front_end`, or either cannot be read.
pub fn refuse_stale(program: &Path, front_end: &Path) -> Result<(), String> {
    let modified = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .map_err(|e| format!("reading the build time of {}: {e}", p.display()))
    };
    if modified(program)? < modified(front_end)? {
        return Err(
            "Serat was built before the front end beside it: run `cargo build --release \
             -p serat-app` again"
                .to_owned(),
        );
    }
    Ok(())
}

fn front_end_dir() -> PathBuf {
    crate::repo_root().join("crates/serat-app/webview")
}

/// Median and p95, nearest rank, as `Samples::percentile`.
fn stats(mut xs: Vec<f64>) -> Value {
    if xs.is_empty() {
        return Value::Null;
    }
    xs.sort_by(f64::total_cmp);
    let rank = |q: f64| xs[((q * xs.len() as f64).ceil().max(1.0) as usize).min(xs.len()) - 1];
    json!({ "median": round(rank(0.5)), "p95": round(rank(0.95)), "n": xs.len() })
}

fn round(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// The figures of one start of Serat, by name.
fn serat_figures(trace: &StartupTrace) -> Vec<(&'static str, f64)> {
    let terms = trace.terms();
    let mut out = vec![
        ("serat_term", terms.serat_term_ms()),
        ("window_visible", trace.window_visible_ms),
        ("vault_usable", trace.vault_usable_ms),
        ("S_shell", terms.s_shell_ms),
        ("S_settle", terms.s_settle_ms),
    ];
    if let Ok(split) = split(trace) {
        out.extend(SHELL_PARTS.iter().copied().zip(split.shell));
        out.extend(SETTLE_PARTS.iter().copied().zip(split.settle));
    }
    out
}

/// Every figure of one turn. Those of the built-index start begin with `indexed_`.
fn figures(turn: &Turn) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for (prefix, trace) in [("", &turn.serat), ("indexed_", &turn.indexed)] {
        if let Some(trace) = trace {
            out.extend(
                serat_figures(trace)
                    .into_iter()
                    .map(|(name, v)| (format!("{prefix}{name}"), v)),
            );
        }
    }
    if let Some(empty) = &turn.empty {
        out.extend(empty.parts().map(|(name, v)| (name.to_owned(), v)));
    }
    out
}

/// The order figures are printed and summed up in.
fn figure_names() -> Vec<String> {
    let mut serat = vec![
        "serat_term",
        "window_visible",
        "vault_usable",
        "S_shell",
        "S_settle",
    ];
    serat.extend(SHELL_PARTS);
    serat.extend(SETTLE_PARTS);
    let mut names: Vec<String> = serat.iter().map(|n| (*n).to_owned()).collect();
    names.extend(serat.iter().map(|n| format!("indexed_{n}")));
    names.extend(
        [
            "empty_process",
            "empty_to_frame_1",
            "empty_paint",
            "empty_delivery",
        ]
        .map(str::to_owned),
    );
    names
}

fn summary(turns: &[Turn]) -> Vec<(String, Value)> {
    let mut by_name: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for turn in turns {
        for (name, value) in figures(turn) {
            by_name.entry(name).or_default().push(value);
        }
    }
    figure_names()
        .into_iter()
        .map(|name| {
            let values = by_name.remove(&name).unwrap_or_default();
            (name, stats(values))
        })
        .collect()
}

/// Per kind of start, what is not in the summary, late windows and missing splits apart.
fn left_out_counts(series: &Series) -> Value {
    let of = |kind: &str| {
        let left = |reason: &str| {
            series
                .left_out
                .iter()
                .filter(|l| l.kind == kind && l.reason == reason)
                .count()
        };
        let failed = series
            .turns
            .iter()
            .flat_map(|t| &t.failed)
            .filter(|(k, _)| *k == kind)
            .count();
        json!({
            "late_windows": left("late_window"),
            "missing_splits": left("missing_split"),
            "failed_starts": failed,
        })
    };
    json!({
        "serat": of("serat"),
        "indexed": of("indexed"),
        "empty_page": of("empty_page"),
    })
}

/// Starts without a split that are kept: they are in the summary's terms, counted in their
/// `n`, and in none of its parts. Not starts left out.
fn without_a_split(series: &Series) -> Value {
    let of = |pick: fn(&Turn) -> Option<&StartupTrace>| {
        series
            .turns
            .iter()
            .filter_map(pick)
            .filter(|t| split(t).is_err())
            .count()
    };
    json!({
        "serat": of(|t| t.serat.as_ref()),
        "indexed": of(|t| t.indexed.as_ref()),
    })
}

/// The report for the terminal: every start's parts, then median and p95.
#[must_use]
pub fn text(series: &Series) -> String {
    use std::fmt::Write as _;
    let turns = &series.turns;
    let mut out = String::from(
        "parts of S_shell and S_settle per start (ms), reported only; `indexed` is the vault \
         with its index built\n",
    );
    for (n, turn) in turns.iter().enumerate() {
        let first = if n == 0 { " (first)" } else { "" };
        for (kind, trace) in [("serat", &turn.serat), ("indexed", &turn.indexed)] {
            let _ = write!(out, "start {}{first} {kind}:", n + 1);
            match trace {
                None => out.push_str(" failed"),
                Some(trace) => match split(trace) {
                    Err(why) => {
                        let _ = write!(out, " no split: {why}");
                    }
                    Ok(split) => {
                        for (name, v) in SHELL_PARTS.iter().zip(split.shell) {
                            let _ = write!(out, " {name}={v:.1}");
                        }
                        for (name, v) in SETTLE_PARTS.iter().zip(split.settle) {
                            let _ = write!(out, " {name}={v:.1}");
                        }
                        let source = trace.points.root_source.as_deref().unwrap_or("unknown");
                        let _ = write!(out, " root_source={source}");
                    }
                },
            }
            out.push('\n');
        }
        if let Some(empty) = &turn.empty {
            let _ = write!(out, "start {}{first} empty:", n + 1);
            for (name, v) in empty.parts() {
                let _ = write!(out, " {name}={v:.1}");
            }
            out.push('\n');
        }
    }
    let _ = writeln!(out, "left out of the summary: {}", left_out_counts(series));
    let _ = writeln!(
        out,
        "in its terms but not its parts: {}",
        without_a_split(series)
    );
    if let Some(why) = &series.stopped {
        let _ = writeln!(out, "the run stopped early: {why}");
    }
    let _ = writeln!(out, "over all {} turns:", turns.len());
    for (name, v) in summary(turns) {
        if let (Some(median), Some(p95), Some(n)) =
            (v["median"].as_f64(), v["p95"].as_f64(), v["n"].as_u64())
        {
            let _ = writeln!(
                out,
                "  {name:<28} median {median:>8.1}   p95 {p95:>8.1}   n {n}"
            );
        }
    }
    out
}

/// What the file says about the machine and the build. It holds no path, user name, host
/// name or note name.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// The commit, and whether tracked files differ from it.
    pub commit: Option<String>,
    /// `true` when the tree had changes.
    pub changed: Option<bool>,
    /// The vault preset and its digest.
    pub vault_preset: String,
    /// The digest of the generated vault.
    pub vault_digest: String,
    /// The distribution's name, from `/etc/os-release`.
    pub distribution: Option<String>,
    /// `x11`, `wayland` or `unknown`.
    pub session: String,
    /// `GDK_BACKEND` and `WEBKIT_*`, values reduced by [`safe_setting`].
    pub settings: BTreeMap<String, String>,
    /// Size of `boot.js`.
    pub boot_js_bytes: Option<u64>,
    /// Size of `shell.css`.
    pub shell_css_bytes: Option<u64>,
    /// `environment` and the load average before the series.
    pub before: Value,
    /// The same after it.
    pub after: Value,
    /// Set by the hosted job, whose session bus has no desktop portal.
    pub no_desktop_portal: bool,
}

/// A setting's value if it is a short word, else only that it is set: a value may be a
/// path or an address.
#[must_use]
pub fn safe_setting(value: &str) -> String {
    let plain = value.len() <= 16
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ',' || c == '_');
    if plain {
        value.to_owned()
    } else {
        "(set, value left out)".to_owned()
    }
}

/// The settings whose value is written. Any other is only named as set.
const SHOWN_SETTINGS: [&str; 7] = [
    "GDK_BACKEND",
    "WEBKIT_DISABLE_COMPOSITING_MODE",
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DMABUF_RENDERER_FORCE_SHM",
    "WEBKIT_FORCE_COMPOSITING_MODE",
    "WEBKIT_FORCE_SANDBOX",
    "WEBKIT_SKIA_ENABLE_CPU_RENDERING",
];

fn setting(name: &str, value: &str) -> String {
    if SHOWN_SETTINGS.contains(&name) {
        safe_setting(value)
    } else {
        "(set, value left out)".to_owned()
    }
}

fn os_release_name(text: &str) -> Option<String> {
    let line = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    let name = line.trim().trim_matches('"');
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || " .()_-".contains(c))
        .then(|| name.to_owned())
}

/// The environment now: what `environment` prints, and the load average.
#[must_use]
pub fn environment_now() -> Value {
    let env = crate::env::Environment::detect_uncached();
    let load = std::fs::read_to_string("/proc/loadavg").ok().map(|s| {
        s.split_whitespace()
            .take(3)
            .filter_map(|v| v.parse::<f64>().ok())
            .collect::<Vec<_>>()
    });
    json!({
        "summary": env.summary(),
        "cores": env.cores,
        "gate_eligible": env.gate_eligible(),
        "load_average_1_5_15": load,
    })
}

impl Context {
    /// Everything but `after`, which the caller takes once the series is done.
    #[must_use]
    pub fn detect(vault_preset: &str, vault_digest: &str) -> Context {
        let root = crate::repo_root();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        let session = match std::env::var("XDG_SESSION_TYPE").as_deref() {
            Ok(s @ ("x11" | "wayland")) => s.to_owned(),
            _ if std::env::var_os("WAYLAND_DISPLAY").is_some() => "wayland".to_owned(),
            _ if std::env::var_os("DISPLAY").is_some() => "x11".to_owned(),
            _ => "unknown".to_owned(),
        };
        let settings = std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned())))
            .filter(|(k, _)| k == "GDK_BACKEND" || k.starts_with("WEBKIT_"))
            .map(|(k, v)| {
                let shown = setting(&k, &v);
                (k, shown)
            })
            .collect();
        let size = |name: &str| {
            std::fs::metadata(front_end_dir().join(name))
                .ok()
                .map(|m| m.len())
        };
        Context {
            commit: git(&["rev-parse", "HEAD"]),
            changed: git(&["status", "--porcelain", "--untracked-files=no"]).map(|s| !s.is_empty()),
            vault_preset: vault_preset.to_owned(),
            vault_digest: vault_digest.to_owned(),
            distribution: std::fs::read_to_string("/etc/os-release")
                .ok()
                .and_then(|s| os_release_name(&s)),
            session,
            settings,
            boot_js_bytes: size("boot.js"),
            shell_css_bytes: size("shell.css"),
            before: environment_now(),
            after: Value::Null,
            no_desktop_portal: std::env::var_os("SERAT_BENCH_NO_DESKTOP_PORTAL").is_some(),
        }
    }
}

fn serat_value(t: &StartupTrace) -> Value {
    // Field by field: the trace also names the vault and the open note.
    let mut points = Map::new();
    for (name, v) in POINT_NAMES.iter().zip(t.points.ms) {
        points.insert((*name).to_owned(), json!(v));
    }
    let terms = t.terms();
    let split = split(t);
    json!({
        "marks_ms": {
            "main": t.main_ms,
            "state_ready": t.state_ready_ms,
            "runtime_ready": t.runtime_ready_ms,
            "setup_done": t.setup_done_ms,
            "window_created": t.window_created_ms,
            "window_visible": t.window_visible_ms,
            "vault_usable": t.vault_usable_ms,
            "tree_first_screen": t.tree_first_screen_ms,
        },
        "points_ms": points,
        "terms_ms": {
            "P_load": round(terms.p_load_ms),
            "S_pre": round(terms.s_pre_ms),
            "P_builder": round(terms.p_builder_ms),
            "S_setup": round(terms.s_setup_ms),
            "P_webview": round(terms.p_webview_ms),
            "S_shell": round(terms.s_shell_ms),
            "S_settle": round(terms.s_settle_ms),
        },
        "parts_ms": split.as_ref().ok().map(|s| {
            SHELL_PARTS.iter().zip(s.shell).chain(SETTLE_PARTS.iter().zip(s.settle))
                .map(|(k, v)| ((*k).to_owned(), json!(round(v))))
                .collect::<Map<_, _>>()
        }),
        "no_split": split.err(),
        "below_zero_ms": below_zero(t).into_iter()
            .map(|(k, v)| (k.to_owned(), json!(round(v))))
            .collect::<Map<_, _>>(),
        "root_source": t.points.root_source,
        "paint_evidence_ms": t.paint_evidence_ms,
    })
}

fn start_value(n: usize, turn: &Turn) -> Value {
    let failed = |kind: &str| {
        turn.failed
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, word)| json!({ "failed": word }))
    };
    let serat = turn
        .serat
        .as_ref()
        .map(serat_value)
        .or_else(|| failed("serat"));
    let indexed = turn
        .indexed
        .as_ref()
        .map(serat_value)
        .or_else(|| failed("indexed"));
    let empty = turn
        .empty
        .as_ref()
        .map(empty_value)
        .or_else(|| failed("empty_page"));
    json!({
        "start": n + 1,
        "serat": serat,
        "serat_with_built_index_report_only": indexed,
        "empty_page": empty,
    })
}

fn empty_value(e: &EmptyPage) -> Value {
    json!({
        "points_ms": {
            "window_created": e.window_created_ms,
            "navigation": e.navigation_ms,
            "frame_1": e.frame_1_ms,
            "frame_2": e.frame_2_ms,
            "received": e.received_ms,
        },
        "parts_ms": e.parts().into_iter()
            .map(|(k, v)| (k.to_owned(), json!(round(v))))
            .collect::<Map<_, _>>(),
    })
}

/// The one file of a run.
#[must_use]
pub fn document(context: &Context, series: &Series) -> Value {
    let turns = &series.turns;
    let table = |turns: &[Turn]| -> Map<String, Value> { summary(turns).into_iter().collect() };
    let webview = |pick: fn(&Turn) -> Option<&String>| turns.iter().find_map(pick).cloned();
    let starts: Vec<Value> = turns
        .iter()
        .enumerate()
        .map(|(n, t)| start_value(n, t))
        .collect();
    json!({
        "format": 4,
        "task": "#219 NFR-PRF-01 split of S_shell and S_settle, reported only",
        "commit": context.commit,
        "tracked_files_changed": context.changed,
        "vault": { "preset": context.vault_preset, "digest": context.vault_digest },
        "distribution": context.distribution,
        "session": context.session,
        "settings": context.settings,
        "webkitgtk_version": {
            "serat": webview(|t| t.serat.as_ref()?.points.webview_version.as_ref()),
            "empty_page": webview(|t| t.empty.as_ref()?.webview_version.as_ref()),
        },
        "front_end_bytes": {
            "boot_js": context.boot_js_bytes,
            "shell_css": context.shell_css_bytes,
        },
        "environment_before": context.before,
        "environment_after": context.after,
        "kinds_of_start": {
            "serat": "as the gate starts it, no built index, comparable with earlier runs",
            "serat_with_built_index_report_only": "a copy of the vault with its index built, as a user has it",
            "empty_page": "a window with no code of Serat's",
        },
        "stopped_early": series.stopped,
        "starts_left_out": series.left_out.iter().map(|l| json!({
            "kind": l.kind,
            "start": l.start,
            "reason": l.reason,
            "why": l.why,
            "taken_again": l.taken_again,
            "measured": l.trace.as_ref().map(serat_value)
                .or_else(|| l.page.as_ref().map(empty_value)),
        })).collect::<Vec<_>>(),
        "left_out_of_summary_ms": left_out_counts(series),
        "kept_in_terms_without_a_split": without_a_split(series),
        "desktop_portal": if context.no_desktop_portal {
            "none: a hosted run on a session bus of its own. Its figures hold nothing of what \
             a desktop portal costs, and it is no desktop's file"
        } else {
            "whatever this desktop has"
        },
        "first_start": starts.first(),
        "later_starts": starts.get(1..),
        "summary_ms": {
            "all_starts": table(turns),
            "without_the_first": table(turns.get(1..).unwrap_or_default()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TC-246, written sample: the seven marks of a Linux-shaped start.
    fn marks() -> Vec<(&'static str, f64)> {
        vec![
            ("t0_to_main_ms", 5.0),
            ("t0_to_state_ready_ms", 6.0),
            ("t0_to_runtime_ready_ms", 120.0),
            ("t0_to_setup_done_ms", 121.0),
            ("t0_to_window_created_ms", 200.0),
            ("t0_to_window_visible_ms", 1085.0),
            ("t0_to_vault_usable_ms", 1313.0),
            ("t0_to_tree_first_screen_ms", 1300.0),
        ]
    }

    const AT: [f64; 12] = [
        420.0, 450.0, 600.0, 800.0, 900.0, 920.0, 1000.0, 1070.0, // shell
        1100.0, 1150.0, 1250.0, 1290.0, // tree
    ];

    fn line(points: Option<&[Option<f64>; 12]>) -> String {
        let mut map = Map::new();
        for (k, v) in marks() {
            map.insert(k.to_owned(), json!(v));
        }
        for (k, v) in [
            ("t0_source", "harness"),
            ("profile", "release"),
            ("vault", "/home/somebody/bench/vaults/vault-20k"),
            ("last_open", "private/diary.md"),
        ] {
            map.insert(k.to_owned(), json!(v));
        }
        map.insert("tree".to_owned(), json!(true));
        if let Some(points) = points {
            for (name, v) in POINT_NAMES.iter().zip(points) {
                map.insert(format!("t0_to_{name}_ms"), json!(v));
            }
            map.insert("root_source".to_owned(), json!("walk"));
            map.insert("webview_version".to_owned(), json!("2.52.6"));
        }
        Value::Object(map).to_string()
    }

    fn trace(points: Option<&[Option<f64>; 12]>) -> StartupTrace {
        StartupTrace::parse_requiring_tree(&line(points)).unwrap()
    }

    fn all() -> [Option<f64>; 12] {
        AT.map(Some)
    }

    fn with(index: usize, value: Option<f64>) -> StartupTrace {
        let mut points = all();
        points[index] = value;
        trace(Some(&points))
    }

    fn empty() -> EmptyPage {
        EmptyPage {
            window_created_ms: 190.0,
            navigation_ms: 400.0,
            frame_1_ms: 430.0,
            frame_2_ms: 440.0,
            received_ms: 445.0,
            webview_version: Some("2.52.6".to_owned()),
        }
    }

    #[test]
    fn tc_246_the_parts_add_up_to_their_terms() {
        let t = trace(Some(&all()));
        let s = split(&t).unwrap();
        assert_eq!(
            s.shell,
            [220.0, 30.0, 150.0, 200.0, 100.0, 20.0, 80.0, 70.0, 15.0]
        );
        assert_eq!(s.settle, [15.0, 50.0, 100.0, 40.0, 23.0]);
        assert!((s.shell.iter().sum::<f64>() - t.terms().s_shell_ms).abs() < 1e-9);
        assert!((s.settle.iter().sum::<f64>() - t.terms().s_settle_ms).abs() < 1e-9);
        assert_eq!(t.points.root_source.as_deref(), Some("walk"));
    }

    #[test]
    fn tc_246_the_new_fields_change_no_term() {
        let old = trace(None);
        let new = trace(Some(&all()));
        assert_eq!(old.terms(), new.terms());
        assert_eq!(old.terms().serat_term_ms(), new.terms().serat_term_ms());
        assert!(split(&old).unwrap_err().contains("navigation"));
    }

    #[test]
    fn tc_246_a_step_back_of_3_ms_drops_the_split_and_2_ms_does_not() {
        // entry_run (index 2) before entry_served (450).
        assert!(split(&with(2, Some(448.0))).is_ok());
        let why = split(&with(2, Some(447.0))).unwrap_err();
        assert!(why.contains("entry_run"), "{why}");
        // paint_sent after window_visible (1085), and a tree point out of order.
        assert!(split(&with(7, Some(1087.0))).is_ok());
        assert!(split(&with(7, Some(1088.0))).is_err());
        assert!(split(&with(10, Some(1147.0))).is_err());
        assert!(split(&with(11, Some(1303.0))).is_err());
        // The terms stay either way.
        assert_eq!(with(2, Some(447.0)).terms(), trace(None).terms());
    }

    #[test]
    fn tc_246_one_missing_point_drops_the_split() {
        for (i, name) in POINT_NAMES.iter().enumerate() {
            let why = split(&with(i, None)).unwrap_err();
            assert!(why.contains(name), "{why}");
        }
    }

    #[test]
    fn tc_246_a_point_before_the_earlier_mark_gives_a_part_of_0() {
        let early = split(&with(0, Some(150.0))).unwrap();
        assert_eq!(early.shell[0], 0.0);
        assert_eq!(early.shell[1], 250.0);
        let mut points = all();
        (points[8], points[9]) = (Some(300.0), Some(500.0));
        let tree = split(&trace(Some(&points))).unwrap();
        assert_eq!(tree.settle[..2], [0.0, 0.0]);
        assert!((tree.settle.iter().sum::<f64>() - 228.0).abs() < 1e-9);
    }

    fn indexed_points() -> [Option<f64>; 12] {
        all()
    }

    #[test]
    fn tc_248_a_build_without_the_points_stops_at_the_first_turn() {
        let mut serat_starts = 0;
        let mut other_starts = 0;
        let out = series(
            20,
            |_| {
                serat_starts += 1;
                Ok(trace(None))
            },
            |_| unreachable!("the indexed arm is not reached"),
            |_| {
                other_starts += 1;
                Ok(empty())
            },
        );
        assert!(out.unwrap_err().contains("no split"));
        assert_eq!((serat_starts, other_starts), (1 + MAX_REPEATS, 0));
    }

    fn slow() -> StartupTrace {
        let mut t = trace(Some(&all()));
        t.window_created_ms = 25_900.0;
        t
    }

    #[test]
    fn tc_248_a_first_window_after_seconds_stops_the_run_in_plain_words() {
        let mut starts = 0;
        let why = series(
            20,
            |_| {
                starts += 1;
                Ok(slow())
            },
            |_| unreachable!(),
            |_| unreachable!(),
        )
        .unwrap_err();
        assert_eq!(starts, 1);
        assert!(
            why.contains("26 s") && why.contains("xdg-desktop-portal"),
            "{why}"
        );
    }

    #[test]
    fn tc_248_a_later_late_window_is_not_counted() {
        let ok = || Ok(trace(Some(&all())));
        // Once late: taken again, and listed.
        let mut calls = 0;
        let got = series(
            2,
            |_| {
                calls += 1;
                if calls == 2 { Ok(slow()) } else { ok() }
            },
            |_| ok(),
            |_| Ok(empty()),
        )
        .unwrap();
        assert_eq!(got.left_out.len(), 1);
        assert!(got.left_out[0].taken_again && got.left_out[0].reason == "late_window");
        assert!(got.turns[1].serat.as_ref().unwrap().window_created_ms < SLOW_WINDOW_MS);
        // Late every time: the run ends, and what was measured stays.
        let got = series(
            3,
            |n| if n == 1 { Ok(slow()) } else { ok() },
            |_| ok(),
            |_| Ok(empty()),
        )
        .unwrap();
        let why = got.stopped.clone().unwrap();
        assert!(why.starts_with("the window of Serat"), "{why}");
        assert_eq!(got.turns.len(), 2);
        assert!(got.turns[0].serat.is_some() && got.turns[1].serat.is_none());
        // Every late start is listed with its figures, the last one too.
        let doc = document(&Context::default(), &got);
        let listed = doc["starts_left_out"].as_array().unwrap();
        assert_eq!(listed.len(), 1 + MAX_REPEATS);
        assert_eq!(listed[MAX_REPEATS]["taken_again"], false);
        assert_eq!(
            listed[MAX_REPEATS]["measured"]["marks_ms"]["window_created"],
            25_900.0
        );
        assert_eq!(doc["left_out_of_summary_ms"]["serat"]["late_windows"], 4);
        assert_eq!(doc["left_out_of_summary_ms"]["serat"]["missing_splits"], 0);
        assert_eq!(document(&Context::default(), &got)["stopped_early"], why);
        // The empty page too, and in the first turn nothing is kept.
        let why = series(
            2,
            |_| ok(),
            |_| ok(),
            |_| {
                Ok(EmptyPage {
                    window_created_ms: 5_100.0,
                    ..empty()
                })
            },
        )
        .unwrap_err();
        assert!(why.starts_with("the window of the empty page"), "{why}");
    }

    #[test]
    fn tc_248_a_late_empty_page_keeps_its_figures() {
        let got = series(
            3,
            |_| Ok(trace(Some(&all()))),
            |_| Ok(trace(Some(&all()))),
            |n| {
                Ok(EmptyPage {
                    window_created_ms: if n == 1 { 5_100.0 } else { 190.0 },
                    ..empty()
                })
            },
        )
        .unwrap();
        let doc = document(&Context::default(), &got);
        assert_eq!(
            doc["starts_left_out"][0]["measured"]["points_ms"]["window_created"],
            5_100.0
        );
        assert_eq!(
            doc["left_out_of_summary_ms"]["empty_page"]["late_windows"],
            1
        );
    }

    #[test]
    fn tc_248_a_fourth_failed_start_keeps_what_was_measured() {
        let got = series(
            20,
            |n| {
                if n == 0 {
                    Ok(trace(Some(&all())))
                } else {
                    Err("x".to_owned())
                }
            },
            |_| Ok(trace(Some(&all()))),
            |_| Ok(empty()),
        )
        .unwrap();
        assert_eq!(got.turns.len(), 5);
        assert!(got.stopped.as_ref().unwrap().starts_with("4 starts failed"));
        assert!(text(&got).contains("stopped early"));
    }

    #[test]
    fn tc_248_only_a_generated_vault_loses_a_left_index() {
        let dir = tempfile::tempdir().unwrap();
        let vaults = dir.path().join("bench/vaults");
        let made = vaults.join("vault-20k");
        let other = dir.path().join("mine");
        for v in [&made, &other] {
            std::fs::create_dir_all(v.join(".serat")).unwrap();
        }
        remove_left_index(&made, &vaults).unwrap();
        assert!(!made.join(".serat").exists() && made.exists());
        assert!(remove_left_index(&other, &vaults).is_err());
        assert!(other.join(".serat").exists());
    }

    #[test]
    fn tc_248_only_listed_settings_show_their_value() {
        assert_eq!(setting("WEBKIT_DISABLE_DMABUF_RENDERER", "1"), "1");
        assert_eq!(
            setting("WEBKIT_SOMETHING", "alicepc"),
            "(set, value left out)"
        );
    }

    #[test]
    fn tc_248_a_start_without_a_split_is_taken_again_and_counted() {
        let mut calls = 0;
        let got = series(
            3,
            |_| {
                calls += 1;
                // The first attempt of turns 1 and 2 loses its split.
                Ok(if calls == 1 || calls == 3 {
                    with(10, None)
                } else {
                    trace(Some(&all()))
                })
            },
            |n| {
                // Turn 3 never gets one: the run goes on.
                Ok(if n == 2 {
                    with(10, None)
                } else {
                    trace(Some(&indexed_points()))
                })
            },
            |_| Ok(empty()),
        )
        .unwrap();
        assert_eq!(got.turns.len(), 3);
        let kinds: Vec<_> = got.left_out.iter().map(|r| (r.kind, r.start)).collect();
        assert_eq!(
            kinds,
            [
                ("serat", 1),
                ("serat", 2),
                ("indexed", 3),
                ("indexed", 3),
                ("indexed", 3)
            ]
        );
        assert!(split(got.turns[2].indexed.as_ref().unwrap()).is_err());
        let doc = document(&Context::default(), &got);
        assert_eq!(doc["starts_left_out"].as_array().unwrap().len(), 5);
        let counts = &doc["left_out_of_summary_ms"];
        assert_eq!(counts["serat"]["missing_splits"], 2);
        assert_eq!(counts["indexed"]["missing_splits"], 3);
        assert_eq!(doc["kept_in_terms_without_a_split"]["indexed"], 1);
        assert_eq!(doc["summary_ms"]["all_starts"]["shell_paint"]["n"], 3);
        assert_eq!(
            doc["summary_ms"]["all_starts"]["indexed_shell_paint"]["n"],
            2
        );
    }

    #[test]
    fn tc_248_the_three_kinds_are_taken_in_turn_and_a_failure_is_kept() {
        let order = std::cell::RefCell::new(Vec::new());
        let ok = |kind: char, n: usize| {
            order.borrow_mut().push((kind, n));
            Ok(trace(Some(&all())))
        };
        let got = series(
            2,
            |n| {
                let t = ok('a', n);
                if n == 1 { Err("x".to_owned()) } else { t }
            },
            |n| ok('b', n),
            |n| {
                order.borrow_mut().push(('c', n));
                Ok(empty())
            },
        )
        .unwrap();
        assert_eq!(
            *order.borrow(),
            [('a', 0), ('b', 0), ('c', 0), ('a', 1), ('b', 1), ('c', 1)]
        );
        assert!(got.turns[1].serat.is_none());
        assert!(text(&got).contains("start 2 serat: failed"));
        let doc = document(&Context::default(), &got);
        assert_eq!(doc["later_starts"][0]["serat"]["failed"], "refused_trace");
    }

    #[test]
    fn tc_246_a_part_below_zero_is_shown_as_0_and_its_value_kept() {
        // entry_run 2 ms before entry_served.
        let t = with(2, Some(448.0));
        assert_eq!(split(&t).unwrap().shell[2], 0.0);
        assert_eq!(below_zero(&t), [("shell_load", -2.0)]);
        assert!(below_zero(&trace(Some(&all()))).is_empty());
    }

    #[test]
    fn tc_248_the_copy_of_the_vault_has_the_notes_and_no_index() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("vault");
        std::fs::create_dir_all(from.join("a/.serat")).unwrap();
        std::fs::create_dir_all(from.join(".serat")).unwrap();
        std::fs::write(from.join("a/n.md"), "n").unwrap();
        std::fs::write(from.join(".serat/index.db"), "x").unwrap();
        let to = dir.path().join("vault-indexed");
        copy_vault(&from, &to).unwrap();
        assert!(to.join("a/n.md").is_file());
        assert!(!to.join(".serat").exists());
    }

    #[test]
    fn tc_248_the_file_holds_the_answers_and_no_path_or_name() {
        let got = Series {
            turns: vec![
                Turn {
                    serat: Some(trace(Some(&all()))),
                    indexed: Some(trace(Some(&indexed_points()))),
                    empty: Some(empty()),
                    failed: Vec::new(),
                },
                Turn {
                    serat: Some(with(2, Some(100.0))),
                    indexed: None,
                    empty: Some(empty()),
                    failed: vec![("indexed", "no_trace")],
                },
            ],
            left_out: Vec::new(),
            stopped: None,
        };
        let context = Context {
            settings: BTreeMap::from([(
                "WEBKIT_EXEC_PATH".to_owned(),
                safe_setting("/home/somebody/webkit"),
            )]),
            ..Context::default()
        };
        let doc = document(&context, &got);
        let text = doc.to_string();
        for forbidden in ["/", "\\\\", "somebody", "diary", "private"] {
            assert!(!text.contains(forbidden), "{forbidden} is in {text}");
        }
        let summary = &doc["summary_ms"]["all_starts"];
        for name in SHELL_PARTS.iter().chain(&SETTLE_PARTS) {
            assert_eq!(summary[name]["n"], 1, "{name}");
        }
        assert_eq!(summary["empty_paint"]["median"], 10.0);
        assert_eq!(summary["S_shell"]["n"], 2);
        assert_eq!(summary["indexed_S_shell"]["n"], 1);
        assert_eq!(
            doc["first_start"]["serat"]["points_ms"]["navigation"],
            420.0
        );
        assert_eq!(doc["first_start"]["serat"]["root_source"], "walk");
        assert!(
            doc["later_starts"][0]["serat"]["no_split"]
                .as_str()
                .unwrap()
                .contains("entry_run")
        );
    }

    #[test]
    fn tc_248_the_reason_line_holds_no_path() {
        let line = reason_line("looked for /home/John Smith/serat\n then more");
        assert_eq!(
            line,
            "Reason (safe to send): looked for (the rest names a folder and is left out)"
        );
        assert!(!reason_line("C:\\Users\\anna").contains("anna"));
        assert_eq!(reason_line("too slow"), "Reason (safe to send): too slow");
    }

    #[test]
    fn tc_248_a_failed_start_has_a_fixed_word() {
        for (message, word) in [
            ("spawning /x/serat: denied", "did_not_start"),
            ("run 3 exited with exit status: 1", "no_trace"),
            ("serat-app binary absent: looked for /x", "did_not_start"),
            ("reading /tmp/t.json: missing", "no_trace"),
            ("run 3: the startup trace has no profile", "refused_trace"),
        ] {
            assert_eq!(failure_word(message), word);
        }
    }

    #[test]
    fn tc_248_a_debug_empty_page_is_refused() {
        let line = r#"{"profile":"debug","t0_to_window_created_ms":1.0}"#;
        assert!(EmptyPage::parse(line).unwrap_err().contains("release"));
    }

    #[test]
    fn tc_248_a_program_older_than_its_front_end_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("serat");
        let new = dir.path().join("boot.js");
        std::fs::write(&old, "x").unwrap();
        let file = std::fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        std::fs::write(&new, "y").unwrap();
        assert!(refuse_stale(&old, &new).is_err());
        assert!(refuse_stale(&new, &old).is_ok());
    }
}
