//! `check-derived-hashes` against made-up repositories (NFR-REL-01, NFR-MNT-02).

use std::path::Path;
use std::process::Command;

use doclint::derived_hashes::{SCHEMA_PATH, bases, check, pairs, problems};
use tempfile::TempDir;

const A: &str = "1c0247d44262dccf99b600b83a6802592b8b0fded241941797bbdf1d3982f8dd";
const B: &str = "ffff47d44262dccf99b600b83a6802592b8b0fded241941797bbdf1d3982f8dd";

fn schema(list: &str) -> String {
    format!(
        "pub const INDEX_VERSION: i64 = 20;\n\n/// Pairs, see [`INDEX_VERSION`].\n\
         pub const DERIVED_HASHES: &[(i64, &str)] = &[{list}];\n"
    )
}

fn one(hash: &str) -> String {
    schema(&format!("(\n    20,\n    \"{hash}\",\n)"))
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(file, text).expect("write");
}

fn commit(dir: &Path, path: &str, text: &str) -> String {
    write(dir, path, text);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "c"]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A repository whose first commit holds `main`'s schema file.
fn repo(main: Option<&str>) -> TempDir {
    let dir = tempfile::tempdir().expect("dir");
    git(dir.path(), &["init", "-q"]);
    match main {
        Some(text) => commit(dir.path(), SCHEMA_PATH, text),
        None => commit(dir.path(), "README", "r"),
    };
    git(dir.path(), &["branch", "-f", "base"]);
    dir
}

/// The verdict on a branch holding `head`, against `main`.
fn run(main: Option<&str>, head: &str) -> Result<Vec<String>, Vec<String>> {
    let dir = repo(main);
    write(dir.path(), SCHEMA_PATH, head);
    check(dir.path(), &["base".to_owned()])
}

fn fails_with(result: Result<Vec<String>, Vec<String>>, words: &str) {
    let problems = result.expect_err("should fail");
    assert!(problems.iter().any(|p| p.contains(words)), "{problems:?}");
}

#[test]
fn an_unchanged_pair_passes_and_so_does_a_new_one_after_it() {
    let lines = run(Some(&one(A)), &one(A)).expect("unchanged");
    assert!(lines[0].contains("1 pair(s)"), "{lines:?}");
    let two = schema(&format!("(20, \"{A}\"), (21, \"{B}\")"));
    run(Some(&one(A)), &two).expect("added");
}

#[test]
fn an_edited_pair_fails() {
    fails_with(run(Some(&one(A)), &one(B)), "was edited");
}

#[test]
fn a_removed_pair_fails_however_it_goes() {
    let other = schema(&format!("(21, \"{B}\")"));
    fails_with(run(Some(&one(A)), &other), "is gone");
    fails_with(run(Some(&one(A)), &schema("")), "is gone");
    fails_with(
        run(Some(&one(A)), "pub const INDEX_VERSION: i64 = 20;\n"),
        "is gone",
    );
    let commented = schema(&format!("// (20, \"{A}\"),\n/* (20, \"{A}\") */"));
    fails_with(run(Some(&one(A)), &commented), "is gone");
    let dir = repo(Some(&one(A)));
    std::fs::remove_file(dir.path().join(SCHEMA_PATH)).expect("remove");
    fails_with(check(dir.path(), &["base".to_owned()]), "is gone");
}

#[test]
fn a_second_pair_cannot_hide_the_first_and_an_old_number_cannot_come_back() {
    let hidden = schema(&format!("(20, \"{B}\"), (20, \"{A}\")"));
    fails_with(run(Some(&one(A)), &hidden), "listed twice");
    let older = schema(&format!("(20, \"{A}\"), (19, \"{B}\")"));
    fails_with(run(Some(&one(A)), &older), "below 20");
}

#[test]
fn no_pair_on_main_passes_and_says_so() {
    for main in [None, Some("pub const INDEX_VERSION: i64 = 19;\n")] {
        let lines = run(main, &one(A)).expect("nothing to compare");
        assert!(lines[0].starts_with("no pair at base yet"), "{lines:?}");
    }
}

#[test]
fn a_form_that_cannot_be_read_fails_on_either_side() {
    for text in [
        schema("(INDEX_VERSION, \"aa\")"),
        schema("(20, OTHER)"),
        "pub use other::DERIVED_HASHES;\n".to_owned(),
        format!("{}{}", one(A), one(B)),
    ] {
        fails_with(run(Some(&one(A)), &text), "here:");
        fails_with(run(Some(&text), &one(A)), "base:");
    }
}

#[test]
fn a_commit_that_cannot_be_read_fails() {
    let dir = repo(Some(&one(A)));
    fails_with(
        check(dir.path(), &["origin/main".to_owned()]),
        "there is no commit",
    );
    fails_with(check(dir.path(), &[]), "nothing to compare with");
    // The commit and its tree are there; the file's own object is not.
    let blob = git(dir.path(), &["rev-parse", &format!("base:{SCHEMA_PATH}")]);
    let object = dir
        .path()
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    // Moved, not removed: Windows may refuse to delete git's read-only files.
    std::fs::rename(object, dir.path().join("moved-object")).expect("move the object");
    fails_with(check(dir.path(), &["base".to_owned()]), "cat-file");
}

#[test]
fn a_shallow_checkout_of_main_fails_and_a_full_one_compares_with_the_first_parent() {
    let dir = repo(Some(&one(A)));
    commit(dir.path(), SCHEMA_PATH, &one(B));
    let main = bases(Some("refs/heads/main"), None);
    fails_with(check(dir.path(), &main), "against HEAD^1");

    let shallow = tempfile::tempdir().expect("dir");
    let url = format!(
        "file://{}",
        dir.path().display().to_string().replace('\\', "/")
    );
    git(shallow.path(), &["clone", "-q", "--depth", "1", &url, "c"]);
    fails_with(check(&shallow.path().join("c"), &main), "shallow");
}

#[test]
fn an_edit_below_the_head_of_a_push_is_seen_against_what_main_was_before() {
    let dir = repo(Some(&one(A)));
    let before = git(dir.path(), &["rev-parse", "HEAD"]);
    commit(dir.path(), SCHEMA_PATH, &one(B));
    commit(dir.path(), "README", "later");
    check(dir.path(), &bases(Some("refs/heads/main"), None)).expect("the parent has B too");
    let both = bases(Some("refs/heads/main"), Some(&before));
    fails_with(check(dir.path(), &both), "was edited");
}

#[test]
fn what_is_compared_with_depends_on_the_ref() {
    assert_eq!(bases(None, None), ["origin/main"]);
    assert_eq!(
        bases(Some("refs/pull/1/merge"), Some("abc")),
        ["origin/main"]
    );
    assert_eq!(bases(Some("refs/heads/main"), Some("")), ["HEAD^1"]);
    assert_eq!(bases(Some("refs/heads/main"), Some("0000")), ["HEAD^1"]);
    assert_eq!(
        bases(Some("refs/heads/main"), Some("ab0")),
        ["HEAD^1", "ab0"]
    );
}

#[test]
fn the_parser_takes_the_usual_layouts() {
    let text = schema(&format!(
        "\n    (20, \"{A}\"), // first\n    (2_1, \"{B}\")\n"
    ));
    let read = pairs(&text).expect("read");
    assert_eq!(read, [(20, A.to_owned()), (21, B.to_owned())]);
    assert!(problems(&read, &read).is_empty());
}

/// A file that moved would leave the check comparing nothing, and passing.
#[test]
fn the_schema_file_is_where_the_check_looks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(root.join(SCHEMA_PATH).is_file());
}
