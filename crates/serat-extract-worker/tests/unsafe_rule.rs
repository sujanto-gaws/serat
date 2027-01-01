//! The workspace forbids `unsafe`, with one exception: the `SetErrorMode` call of the
//! Windows worker (ADR-0024 Amendment 9 section 4; NFR-SEC-03). This reads the
//! workspace, on every platform, and fails on a second one.

use std::path::{Path, PathBuf};

/// Spelled in two halves, so that this file does not count itself.
const LINT: &str = concat!("unsafe", "_code");

/// The one file that may allow the lint.
const EXCEPTION: &str = "crates/serat-extract-worker/src/sandbox/windows.rs";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The members, as the workspace's manifest lists them.
fn members() -> Vec<String> {
    let manifest = read(&root().join("Cargo.toml"));
    let (_, list) = manifest.split_once("members = [").expect("members");
    let (list, _) = list.split_once(']').expect("the end of members");
    let members: Vec<String> = list
        .lines()
        .filter_map(|line| line.trim().strip_prefix('"')?.split_once('"'))
        .map(|(member, _)| member.to_string())
        .collect();
    assert!(members.len() >= 10, "{members:?}");
    members
}

/// The lines of the tables whose name starts with `prefix`, each with its table's name
/// after the prefix, without comments.
fn tables(manifest: &str, prefix: &str) -> Vec<String> {
    let mut table = None;
    let mut lines = Vec::new();
    for line in manifest.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[') {
            let name = name.trim_end_matches(']');
            table = name
                .strip_prefix(prefix)
                .filter(|rest| rest.is_empty() || rest.starts_with('.'));
        } else if let Some(table) = table {
            lines.push(format!("{table} {line}"));
        }
    }
    lines.sort();
    lines
}

#[test]
fn only_the_worker_has_its_own_lints_and_they_differ_in_the_exception_alone() {
    let workspace = tables(&read(&root().join("Cargo.toml")), "workspace.lints");
    let forbid = format!(".rust {LINT} = \"forbid\"");
    assert!(workspace.contains(&forbid), "{workspace:?}");
    let mut copy: Vec<String> = workspace
        .iter()
        .map(|line| line.replace(&forbid, &format!(".rust {LINT} = \"deny\"")))
        .chain(
            [
                "undocumented_unsafe_blocks",
                "multiple_unsafe_ops_per_block",
            ]
            .map(|lint| format!(".clippy {lint} = \"deny\"")),
        )
        .collect();
    copy.sort();
    for member in members() {
        let lints = tables(&read(&root().join(&member).join("Cargo.toml")), "lints");
        if member == "crates/serat-extract-worker" {
            assert_eq!(lints, copy, "{member}");
        } else {
            assert_eq!(lints, [" workspace = true"], "{member}");
        }
    }
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "target") {
                sources(&path, found);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

/// The code of a file: its lines without those that are only a comment, joined, and
/// without blanks, so that a wrapped attribute reads as one.
fn code(path: &Path) -> String {
    read(path)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect()
}

/// `attribute(lint` in any file counts: `allow`, `expect` and `warn` all lift a `deny`.
#[test]
fn the_lint_is_lifted_in_one_place() {
    let mut lifted = Vec::new();
    for member in members() {
        let mut files = Vec::new();
        sources(&root().join(&member), &mut files);
        for file in files {
            let code = code(&file);
            for (at, _) in code.match_indices(LINT) {
                // The attribute's word, before the bracket that holds the lint.
                let before = &code[..at];
                let level = before.rfind('(').map(|open| &before[..open]);
                if level.is_none_or(|level| !level.ends_with("forbid")) {
                    lifted.push(
                        file.strip_prefix(root())
                            .expect("under the root")
                            .to_owned(),
                    );
                }
            }
        }
    }
    assert_eq!(lifted, [PathBuf::from(EXCEPTION)]);
}

/// The attribute covers a function; this holds it to the one call.
#[test]
fn the_exception_is_one_block_with_the_one_call() {
    let code = code(&root().join(EXCEPTION));
    let word = concat!("uns", "afe");
    assert_eq!(code.matches(&format!("{word}{{")).count(), 1);
    assert!(code.contains(&format!("{word}{{SetErrorMode(mode)}}")));
    for other in ["fn", "impl", "extern", "trait"] {
        assert!(!code.contains(&format!("{word}{other}")), "{word} {other}");
    }
}

/// `deny` in the library can be lifted again by whoever writes it; `forbid` cannot.
#[test]
fn every_binary_forbids_it() {
    let bins = root().join("crates/serat-extract-worker/src/bin");
    let mut seen = 0;
    for entry in std::fs::read_dir(&bins).expect("src/bin") {
        let path = entry.expect("an entry").path();
        // A folder here holds modules of a binary: one with a `main.rs` would be another.
        if path.is_dir() {
            assert!(!path.join("main.rs").exists(), "{}", path.display());
            continue;
        }
        seen += 1;
        let forbid = format!("#![forbid({LINT})]");
        assert!(
            read(&path).lines().any(|line| line == forbid),
            "{}",
            path.display()
        );
    }
    assert!(seen >= 8, "{seen}");
    let manifest = read(&root().join("crates/serat-extract-worker/Cargo.toml"));
    assert!(!manifest.contains("[[bin]]"), "a binary outside src/bin");
}
