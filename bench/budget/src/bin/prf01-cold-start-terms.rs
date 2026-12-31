//! Task #100's own instrument: ADR-0014's seven-term partition of cold start,
//! at median and p95, plus `S_main`/`S_front` and the unguarded paint-evidence
//! mark reported alongside them.
//!
//! Not a gate job -- it asserts nothing and always exits 0 on a clean run.
//! `prf01-cold-start` (the gate binary) still owns the pass/fail verdict on
//! `window_visible`/`vault_usable`; this exists because that binary reduces
//! straight to those two scalars and discards everything ADR-0014 §Decision 1
//! partitions them into, which task #100 was asked to report in full. Reuses
//! `subject::cold_start_traces` -- the same guarded batch, the same
//! `--exit-after-ready` spawn, the same six-rejection validation in
//! `budget::trace` -- so this is a second read of the same data the gate job
//! takes, not a second measurement method.
//!
//! ```text
//! cargo run --release -p budget --bin prf01-cold-start-terms
//! ```
//!
//! `--split` (task #219, TC-248) takes, in turn, 20 starts of Serat as here, 20 on a copy
//! of the vault with its index built (report only) and 20 of an empty page
//! (`prf01-empty-page`, built beforehand), and also prints what `S_shell` and `S_settle`
//! are made of. The tables above them are of the first kind only. `--split --out <file>` writes one file that holds the whole
//! run, with no path, user name or note name in it. Reported only (ADR-0019).

use std::process::ExitCode;

use budget::split::Context;
use budget::{Samples, ensure_vault, median_duration};
use std::time::Duration;

fn pct(xs: &[f64], q: f64) -> f64 {
    let mut s = Samples::new();
    for &v in xs {
        s.push(Duration::from_secs_f64(v.max(0.0) / 1000.0));
    }
    s.percentile(q)
}

fn med(xs: &[f64]) -> f64 {
    let ds: Vec<Duration> = xs
        .iter()
        .map(|v| Duration::from_secs_f64(v.max(0.0) / 1000.0))
        .collect();
    median_duration(ds).as_secs_f64() * 1000.0
}

fn report_line(name: &str, xs: &[f64]) {
    println!(
        "  {name:<12} median {:>9.1} ms   p95 {:>9.1} ms",
        med(xs),
        pct(xs, 0.95)
    );
}

/// Say why, and end. With `--split` the last line holds no path, so it can be sent on.
fn failed(split_wanted: bool, why: &str) -> ExitCode {
    eprintln!("prf01-cold-start-terms: {why}");
    if split_wanted {
        eprintln!("{}", budget::split::reason_line(why));
    }
    ExitCode::FAILURE
}

/// The series could not be taken. Without `--split`, an application that is not built is
/// exit 3 and no verdict, as for the other jobs that drive it (TC-149).
fn not_taken(split_wanted: bool, why: &str) -> ExitCode {
    if !split_wanted && let Some(code) = budget::subject::absent_app_exit(why) {
        return code;
    }
    failed(split_wanted, why)
}

/// `--split` and `--out <file>`.
fn options(
    mut args: impl Iterator<Item = String>,
) -> Result<(bool, Option<std::path::PathBuf>), String> {
    let (mut split, mut out) = (false, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--split" => split = true,
            "--out" => out = Some(args.next().ok_or("--out needs a file")?.into()),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if out.is_some() && !split {
        return Err("--out is only for --split".to_owned());
    }
    Ok((split, out))
}

fn main() -> ExitCode {
    let (split_wanted, out) = match options(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => return failed(true, &e),
    };
    // A file from an earlier run must not be mistaken for this one's.
    if let Some(out) = &out {
        let _ = std::fs::remove_file(out);
        let _ = std::fs::remove_file(out.with_extension("part"));
    }
    let vault = match ensure_vault("20k") {
        Ok(v) => v,
        Err(e) => return failed(split_wanted, &e),
    };

    let iterations = 20;
    let mut context = split_wanted.then(|| Context::detect("20k", &vault.digest));
    let mut series = budget::split::Series::default();
    let taken = if split_wanted {
        let ready = || {
            if let Some(context) = &mut context {
                context.before = budget::split::environment_now();
            }
        };
        budget::split::run_series(&vault.path, iterations, ready).map(|taken| {
            series = taken;
            series
                .turns
                .iter()
                .filter_map(|t| t.serat.clone())
                .collect()
        })
    } else {
        budget::subject::cold_start_traces(&vault.path, iterations)
    };
    let traces: Vec<_> = match taken {
        Ok(t) => t,
        Err(e) => return not_taken(split_wanted, &e),
    };

    let mut p_load = vec![];
    let mut s_pre = vec![];
    let mut p_builder = vec![];
    let mut s_setup = vec![];
    let mut p_webview = vec![];
    let mut s_shell = vec![];
    let mut s_settle = vec![];
    let mut s_main = vec![];
    let mut s_front = vec![];
    let mut s_total = vec![];
    let mut p_total = vec![];
    let mut window_visible = vec![];
    let mut vault_usable = vec![];
    let mut paint_evidence: Vec<f64> = vec![];
    let mut paint_evidence_missing = 0usize;
    let mut frame_to_paint_gap: Vec<f64> = vec![];
    let mut raw_lines = Vec::with_capacity(traces.len());

    for (run, t) in traces.iter().enumerate() {
        let terms = t.terms();
        p_load.push(terms.p_load_ms);
        s_pre.push(terms.s_pre_ms);
        p_builder.push(terms.p_builder_ms);
        s_setup.push(terms.s_setup_ms);
        p_webview.push(terms.p_webview_ms);
        s_shell.push(terms.s_shell_ms);
        s_settle.push(terms.s_settle_ms);
        s_main.push(terms.s_main_ms());
        s_front.push(terms.s_front_ms());
        s_total.push(terms.serat_term_ms());
        p_total.push(terms.platform_term_ms());
        window_visible.push(t.window_visible_ms);
        vault_usable.push(t.vault_usable_ms);
        match t.paint_evidence_ms {
            Some(v) => paint_evidence.push(v),
            None => paint_evidence_missing += 1,
        }
        if let Some(gap) = t.frame_to_paint_gap_ms() {
            frame_to_paint_gap.push(gap);
        }
        raw_lines.push(format!(
            "{{\"run\":{run},\"p_load_ms\":{:.1},\"s_pre_ms\":{:.1},\"p_builder_ms\":{:.1},\
             \"s_setup_ms\":{:.1},\"p_webview_ms\":{:.1},\"s_shell_ms\":{:.1},\
             \"s_settle_ms\":{:.1},\"s_main_ms\":{:.1},\"s_front_ms\":{:.1},\
             \"serat_term_ms\":{:.1},\"platform_term_ms\":{:.1},\
             \"window_visible_ms\":{:.1},\"vault_usable_ms\":{:.1},\
             \"tree_first_screen_ms\":{},\"paint_evidence_ms\":{},\"raf2_ms\":{},\"frame_to_paint_gap_ms\":{}}}",
            terms.p_load_ms,
            terms.s_pre_ms,
            terms.p_builder_ms,
            terms.s_setup_ms,
            terms.p_webview_ms,
            terms.s_shell_ms,
            terms.s_settle_ms,
            terms.s_main_ms(),
            terms.s_front_ms(),
            terms.serat_term_ms(),
            terms.platform_term_ms(),
            t.window_visible_ms,
            t.vault_usable_ms,
            t.tree_first_screen_ms
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "null".to_string()),
            t.paint_evidence_ms
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "null".to_string()),
            t.raf2_ms
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "null".to_string()),
            t.frame_to_paint_gap_ms()
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "null".to_string()),
        ));
    }

    println!(
        "prf01-cold-start-terms -- {} runs against {}",
        traces.len(),
        vault.path.display()
    );
    println!("ADR-0014 seven-term partition (t0 -> vault_usable):");
    report_line("P_load", &p_load);
    report_line("S_pre", &s_pre);
    report_line("P_builder", &p_builder);
    report_line("S_setup", &s_setup);
    report_line("P_webview", &p_webview);
    report_line("S_shell", &s_shell);
    report_line("S_settle", &s_settle);
    println!("Sub-terms (ADR-0014 Decision 4):");
    report_line("S_main", &s_main);
    report_line("S_front", &s_front);
    println!("Headline totals (ADR-0014 Decision 3):");
    report_line("S (Serat)", &s_total);
    report_line("P (platform)", &p_total);
    println!("Asserted marks (gate job's own scalars, for cross-check):");
    report_line("visible", &window_visible);
    report_line("usable", &vault_usable);
    println!(
        "paint_evidence_ms (F-397: unguarded here -- mark_first_paint's call site is not tested \
         against it by this harness):"
    );
    if paint_evidence.is_empty() {
        println!("  none of {} runs carried a value", traces.len());
    } else {
        report_line("evidence", &paint_evidence);
        println!(
            "  present on {}/{} runs, missing on {}",
            paint_evidence.len(),
            traces.len(),
            paint_evidence_missing
        );
    }
    println!(
        "frame_to_paint_gap_ms = paint_evidence_ms - raf2_ms (F-411: reported, not asserted -- \
         no threshold exists that separates an honest run from the attack F-388 describes \
         without more samples than this run alone can provide):"
    );
    if frame_to_paint_gap.is_empty() {
        println!(
            "  none of {} runs carried both raf2_ms and paint_evidence_ms",
            traces.len()
        );
    } else {
        report_line("gap", &frame_to_paint_gap);
        println!(
            "  present on {}/{} runs",
            frame_to_paint_gap.len(),
            traces.len()
        );
    }

    // The owner's run leaves one file, the one it asks for.
    if !split_wanted {
        let out_path = std::env::temp_dir().join("prf01-cold-start-terms.jsonl");
        let body = raw_lines.join("\n") + "\n";
        match std::fs::write(&out_path, &body) {
            Ok(()) => println!("  raw per-run terms  {}", out_path.display()),
            Err(e) => eprintln!(
                "prf01-cold-start-terms: could not write {}: {e}",
                out_path.display()
            ),
        }
    }

    if let Some(context) = &mut context {
        context.after = budget::split::environment_now();
        print!("{}", budget::split::text(&series));
        if let Some(out) = out {
            let doc = budget::split::document(context, &series);
            let body = serde_json::to_string_pretty(&doc).unwrap_or_else(|_| doc.to_string());
            // Written beside and then renamed: there is a whole file or none.
            let partial = out.with_extension("part");
            if let Err(e) =
                std::fs::write(&partial, body + "\n").and_then(|()| std::fs::rename(&partial, &out))
            {
                let _ = std::fs::remove_file(&partial);
                return failed(true, &format!("the result file could not be written: {e}"));
            }
            println!("the run is in {}", out.display());
        }
        if let Some(why) = &series.stopped {
            eprintln!(
                "The run stopped early. What was measured until then is in the result file. \
                 Send that file and the line below."
            );
            eprintln!("{}", budget::split::reason_line(why));
            return ExitCode::FAILURE;
        }
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc_149_an_application_that_is_not_built_is_exit_3() {
        let absent = format!("{}looked for x", budget::subject::APP_ABSENT_TAG);
        let code = ExitCode::from(budget::subject::EXIT_APP_ABSENT);
        assert_eq!(not_taken(false, &absent), code);
        assert_eq!(not_taken(false, "a run exited"), ExitCode::FAILURE);
        // The owner's run ends with its reason line instead.
        assert_eq!(not_taken(true, &absent), ExitCode::FAILURE);
    }
}
