//! The workspace forbids `unsafe`, with one exception: the `SetErrorMode` call of the
//! Windows worker (ADR-0024 Amendment 9 section 4; NFR-SEC-03). This reads the
//! repository's Rust files, on every platform, and fails on a second one that is written
//! the usual ways. It is a text search: it cannot stop somebody who hides a block on
//! purpose, which is for review to see.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Spelled in two halves, so that this file does not count itself.
const LINT: &str = concat!("uns", "afe_code");

/// The one crate and file that may allow the lint.
const WORKER: &str = "crates/serat-extract-worker";
const EXCEPTION: &str = "crates/serat-extract-worker/src/sandbox/windows.rs";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The members, as cargo has them: a crate that is only a path dependency is one too.
/// Each as its folder below the root.
fn members() -> Vec<String> {
    let out = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--no-deps",
            "--offline",
            "--format-version",
            "1",
        ])
        .arg("--manifest-path")
        .arg(root().join("Cargo.toml"))
        .output()
        .expect("cargo metadata");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let workspace = metadata["workspace_root"].as_str().expect("the root");
    let members: Vec<String> = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .map(|package| {
            let manifest = package["manifest_path"].as_str().expect("a manifest");
            let folder = Path::new(manifest).parent().expect("a folder");
            let folder = folder.strip_prefix(workspace).expect("below the root");
            folder.to_str().expect("UTF-8").replace('\\', "/")
        })
        .collect();
    assert!(members.len() >= 10, "{members:?}");
    // A path dependency that is no member (under `exclude`) would escape every check here.
    for dependency in metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        .flat_map(|package| package["dependencies"].as_array().expect("dependencies"))
    {
        if let Some(path) = dependency["path"].as_str() {
            let folder = Path::new(path)
                .strip_prefix(workspace)
                .expect("below the root");
            let folder = folder.to_str().expect("UTF-8").replace('\\', "/");
            assert!(members.contains(&folder), "{folder} is no member");
        }
    }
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
        if member == WORKER {
            assert_eq!(lints, copy, "{member}");
        } else {
            assert_eq!(lints, [" workspace = true"], "{member}");
        }
    }
}

/// Every Rust file of the repository, in a member or not: `#[path]`, a target's `path` and
/// `[patch]` can all bring in one from elsewhere.
fn sources() -> Vec<PathBuf> {
    let mut found = Vec::new();
    below(&root(), &mut found);
    found
}

fn below(dir: &Path, found: &mut Vec<PathBuf>) {
    let builds = dir.join("Cargo.toml").exists();
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let entry = entry.expect("an entry");
        let (path, name) = (entry.path(), entry.file_name());
        if path.is_dir() {
            // Cargo's output beside a manifest, npm's packages, and the worktrees at the root.
            let skipped = (builds && name == "target")
                || name == "node_modules"
                || (dir == root() && name.to_string_lossy().starts_with('.'));
            if !skipped {
                below(&path, found);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

/// How often the keyword stands in the lines that are not only a comment, whatever
/// follows it: a comment or a macro's comma may stand before the brace. `r#` before it
/// makes a name of it, and a quote or a hyphen beside it is a content policy's.
fn keywords(path: &Path) -> usize {
    let word = concat!("uns", "afe");
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    read(path)
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(|line| {
            line.match_indices(word)
                .filter(|(at, _)| {
                    !line[..*at].ends_with(|c| part(c) || c == '#' || c == '\'')
                        && !line[at + word.len()..].starts_with(part)
                })
                .count()
        })
        .sum()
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
    for file in sources() {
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
    assert_eq!(lifted, [PathBuf::from(EXCEPTION)]);
    // A compiler flag would lift it with no attribute at all.
    for config in [".cargo/config.toml", ".cargo/config"] {
        let path = root().join(config);
        let text = if path.exists() {
            read(&path)
        } else {
            String::new()
        };
        // `--cap-lints` switches the lint off without naming it.
        assert!(!text.contains(LINT), "{config}");
        assert!(!text.contains("rustflags"), "{config}");
    }
}

/// The attribute stands on the one function, and the whole crate has the one block, in it.
#[test]
fn the_exception_is_one_block_with_the_one_call() {
    let word = concat!("uns", "afe");
    let exception = code(&root().join(EXCEPTION));
    let (_, after) = exception
        .split_once(&format!("#[expect({LINT},reason="))
        .expect("the attribute");
    let (_, item) = after.split_once(")]").expect("its end");
    let function = format!("fnset_error_mode(mode:u32)->u32{{{word}{{SetErrorMode(mode)}}}}");
    assert!(
        item.starts_with(&function),
        "the attribute is not on the function with the one call"
    );

    // Every file and not the worker's alone: a macro exported by another crate brings its
    // block into the worker, and the compiler's lint passes it, `forbid` too.
    let mut blocks = Vec::new();
    for file in sources() {
        let name = file.strip_prefix(root()).expect("under the root");
        blocks.extend(std::iter::repeat_n(name.to_owned(), keywords(&file)));
        // The code of a file that has another ending is not read here.
        let include = concat!("incl", "ude!");
        assert!(!code(&file).contains(include), "{}", name.display());
    }
    // The second is a line of text that a test searches for.
    blocks.retain(|file| file != Path::new("crates/serat-app/tests/no_network.rs"));
    assert_eq!(blocks, [PathBuf::from(EXCEPTION)]);

    // Nor is that of one with another ending that a `path` attribute names.
    let mut files = Vec::new();
    below(&root().join(WORKER).join("src"), &mut files);
    let all: String = files.iter().map(|file| code(file)).collect();
    let taken = |start: &str| all.matches(start).count();
    for file in [
        "../../../contracts/extractor.rs",
        "../../serat-extract/src/versions.rs",
        "spike/protocol.rs",
    ] {
        assert_eq!(taken(&format!("#[path=\"{file}\"]")), 1, "{file}");
    }
    let paths = taken("path=\"") + taken("path=r\"") + taken("path=r#");
    assert_eq!(paths, 3, "another file taken in with `path`");
}

/// `deny` in the library can be lifted again by whoever writes it; `forbid` cannot.
#[test]
fn every_binary_forbids_it() {
    let bins = root().join(WORKER).join("src/bin");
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
    let manifest = read(&root().join(WORKER).join("Cargo.toml"));
    assert!(!manifest.contains("[[bin]]"), "a binary outside src/bin");
}
