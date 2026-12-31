//! CI entry point: no pair of `DERIVED_HASHES` that is on `main` may be edited or removed
//! (NFR-REL-01, NFR-MNT-02; see `doclint::derived_hashes`).
//!
//! ```text
//! cargo run -p doclint --bin check-derived-hashes            # a branch, or CI
//! cargo run -p doclint --bin check-derived-hashes -- --gate  # a merge not yet pushed
//! ```
//!
//! Needs a full clone with `origin/main`. In CI the mode follows `GITHUB_REF`; on `main`
//! also `GITHUB_EVENT_NAME` and `BEFORE_SHA`, the commit `main` was at before the push.

use std::process::ExitCode;

use doclint::derived_hashes::Mode;

fn main() -> ExitCode {
    let root = match doclint::announce_root() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("FAIL  {e}");
            return ExitCode::FAILURE;
        }
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a != "--gate") {
        eprintln!("FAIL  the only argument is --gate");
        return ExitCode::FAILURE;
    }
    let env = |name: &str| std::env::var(name).ok();
    let mode = Mode::of(
        !args.is_empty(),
        env("GITHUB_REF").as_deref(),
        env("GITHUB_EVENT_NAME").as_deref(),
        env("BEFORE_SHA").as_deref(),
    );
    match doclint::derived_hashes::check(&root, &mode) {
        Ok(lines) => {
            for line in lines {
                println!("PASS  {line}");
            }
            ExitCode::SUCCESS
        }
        Err(problems) => {
            for problem in &problems {
                println!("FAIL  {problem}");
            }
            // Not for a clone or a commit that could not be read.
            if problems.iter().any(|p| p.contains("version ")) {
                println!(
                    "A pair that main has had is never edited. Put its first hash back and add \
                     yours under a higher INDEX_VERSION. That is also the way out if the edit \
                     was only between two commits of one push. If main gained a pair after this \
                     branch left it, merge main."
                );
            }
            ExitCode::FAILURE
        }
    }
}
