//! CI entry point: no pair of `DERIVED_HASHES` that is on `main` may be edited or removed
//! (NFR-REL-01, NFR-MNT-02; see `doclint::derived_hashes`).
//!
//! ```text
//! cargo run -p doclint --bin check-derived-hashes
//! ```
//!
//! Needs `origin/main`, so a full clone. On `main` (`GITHUB_REF`) it compares with the
//! first parent, and with `BEFORE_SHA`, the commit `main` was at before the push.

use std::process::ExitCode;

fn main() -> ExitCode {
    let root = match doclint::announce_root() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("FAIL  {e}");
            return ExitCode::FAILURE;
        }
    };
    let env = |name: &str| std::env::var(name).ok();
    let bases =
        doclint::derived_hashes::bases(env("GITHUB_REF").as_deref(), env("BEFORE_SHA").as_deref());
    match doclint::derived_hashes::check(&root, &bases) {
        Ok(lines) => {
            for line in lines {
                println!("PASS  {line}");
            }
            ExitCode::SUCCESS
        }
        Err(problems) => {
            for problem in problems {
                println!("FAIL  {problem}");
            }
            println!(
                "A pair that is on main is never edited: raise INDEX_VERSION and add a pair. \
                 If main gained a pair after this branch left it, merge main."
            );
            ExitCode::FAILURE
        }
    }
}
