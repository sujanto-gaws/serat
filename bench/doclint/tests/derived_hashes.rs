//! `check-derived-hashes` against made-up repositories (NFR-REL-01, NFR-MNT-02).

use std::path::Path;
use std::process::Command;

use doclint::derived_hashes::{Mode, SCHEMA_PATH, check, pairs, problems};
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

/// A repository whose first commit holds `main`'s schema file, with a branch checked out
/// one commit ahead of `origin/main`.
fn repo(main: Option<&str>) -> TempDir {
    let dir = tempfile::tempdir().expect("dir");
    git(dir.path(), &["init", "-q"]);
    match main {
        Some(text) => commit(dir.path(), SCHEMA_PATH, text),
        None => commit(dir.path(), "README", "r"),
    };
    publish(dir.path());
    commit(dir.path(), "branch", "b");
    dir
}

/// Make `origin/main` this commit.
fn publish(dir: &Path) {
    git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
}

/// The verdict on a branch holding `head`, against `main`.
fn run(main: Option<&str>, head: &str) -> Result<Vec<String>, Vec<String>> {
    let dir = repo(main);
    write(dir.path(), SCHEMA_PATH, head);
    check(dir.path(), &Mode::Branch)
}

fn fails_with(result: Result<Vec<String>, Vec<String>>, words: &str) {
    let problems = result.expect_err("should fail");
    assert!(problems.iter().any(|p| p.contains(words)), "{problems:?}");
}

fn says(result: Result<Vec<String>, Vec<String>>, words: &str) {
    let lines = result.expect("should pass");
    assert!(lines.iter().any(|l| l.contains(words)), "{lines:?}");
}

fn push_after(before: &str) -> Mode {
    Mode::Main {
        push: true,
        before: Some(before.to_owned()),
    }
}

const DISPATCHED: Mode = Mode::Main {
    push: false,
    before: None,
};

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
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
    fails_with(check(dir.path(), &Mode::Branch), "is gone");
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
        assert!(lines[0].starts_with("no pair on main yet"), "{lines:?}");
    }
}

#[test]
fn a_form_that_cannot_be_read_fails_here_and_is_noted_on_main() {
    for text in [
        schema("(INDEX_VERSION, \"aa\")"),
        schema("(20, OTHER)"),
        "pub use other::DERIVED_HASHES;\n".to_owned(),
        format!("{}{}", one(A), one(B)),
    ] {
        fails_with(run(Some(&one(A)), &text), "here:");
        says(run(Some(&text), &one(A)), "not read");
    }
}

#[test]
fn a_commit_or_a_file_that_cannot_be_read_fails() {
    let dir = repo(Some(&one(A)));
    git(
        dir.path(),
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    fails_with(check(dir.path(), &Mode::Branch), "no origin/main");
    let dir = repo(Some(&one(A)));
    fails_with(
        check(
            dir.path(),
            &push_after("0123456789012345678901234567890123456789"),
        ),
        "there is no commit",
    );
    // The commit and its tree are there; the file's own object is not.
    let blob = git(dir.path(), &["rev-parse", &format!("HEAD:{SCHEMA_PATH}")]);
    let object = dir
        .path()
        .join(".git/objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    // Moved, not removed: Windows may refuse to delete git's read-only files.
    std::fs::rename(object, dir.path().join("moved-object")).expect("move the object");
    fails_with(check(dir.path(), &Mode::Branch), "cat-file");
}

#[test]
fn a_shallow_clone_and_a_push_without_before_fail() {
    let dir = repo(Some(&one(A)));
    let no_before = Mode::Main {
        push: true,
        before: None,
    };
    fails_with(check(dir.path(), &no_before), "without BEFORE_SHA");
    // All zeros: the push that created main.
    says(check(dir.path(), &push_after("0000")), "unchanged");

    let shallow = tempfile::tempdir().expect("dir");
    let url = format!(
        "file://{}",
        dir.path().display().to_string().replace('\\', "/")
    );
    git(shallow.path(), &["clone", "-q", "--depth", "1", &url, "c"]);
    for mode in [Mode::Branch, DISPATCHED, Mode::Gate] {
        fails_with(check(&shallow.path().join("c"), &mode), "shallow");
    }
}

#[test]
fn a_bad_edit_stays_red_until_it_is_repaired_and_the_repair_is_green() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    let good = head(dir);
    commit(dir, SCHEMA_PATH, &one(B));
    fails_with(check(dir, &push_after(&good)), "was edited");
    // The next push touches something else; the one after it, nothing of this either.
    let bad = head(dir);
    commit(dir, "README", "later");
    publish(dir);
    fails_with(check(dir, &push_after(&bad)), "was edited");
    fails_with(check(dir, &DISPATCHED), "was edited");
    fails_with(check(dir, &DISPATCHED), "was first 1c0247d4");
    // The repair, as a branch, in the gate, as a push and dispatched.
    let broken = head(dir);
    commit(dir, SCHEMA_PATH, &one(A));
    says(check(dir, &Mode::Branch), "unchanged");
    says(check(dir, &Mode::Gate), "unchanged");
    says(check(dir, &push_after(&broken)), "unchanged");
    publish(dir);
    says(check(dir, &DISPATCHED), "unchanged");
}

#[test]
fn a_commit_already_on_main_is_not_compared_with_itself() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    let branch = head(dir);
    // Merged, and main has moved on with a new pair.
    let two = schema(&format!("(20, \"{A}\"), (21, \"{B}\")"));
    commit(dir, SCHEMA_PATH, &two);
    publish(dir);
    says(check(dir, &Mode::Branch), "already on main");
    git(dir, &["checkout", "-q", &branch]);
    says(check(dir, &Mode::Branch), "already on main");
    // A change that is not committed is still compared.
    write(dir, SCHEMA_PATH, &one(B));
    fails_with(check(dir, &Mode::Branch), "was edited");
}

/// `main` with a merge commit that brings the branch `name` in.
fn merge(dir: &Path, name: &str, list: &str) {
    let main = git(dir, &["symbolic-ref", "--short", "HEAD"]);
    git(dir, &["checkout", "-q", "-b", name]);
    commit(dir, SCHEMA_PATH, list);
    git(dir, &["checkout", "-q", &main]);
    git(dir, &["merge", "-q", "--no-ff", "-m", name, name]);
}

#[test]
fn a_correction_inside_a_merged_branch_is_green_and_one_between_two_merges_is_red() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    let before = head(dir);
    let new = |hash: &str| schema(&format!("(20, \"{A}\"), (21, \"{hash}\")"));
    let (wrong, right) = ("aaaa", "bbbb");
    // Two commits of one branch, then its merge: main's first-parent history has the
    // second only.
    git(dir, &["checkout", "-q", "-b", "one"]);
    commit(dir, SCHEMA_PATH, &new(wrong));
    commit(dir, SCHEMA_PATH, &new(right));
    git(dir, &["checkout", "-q", "-"]);
    git(dir, &["merge", "-q", "--no-ff", "-m", "one", "one"]);
    says(check(dir, &push_after(&before)), "unchanged");
    says(check(dir, &Mode::Gate), "unchanged");
    // A second merge of the same push that changes the new pair: red, before the push.
    merge(dir, "two", &new("cccc"));
    fails_with(check(dir, &Mode::Gate), "version 21 was first bbbb");
    fails_with(check(dir, &push_after(&before)), "was edited");
    // The way out that the message gives.
    let out = schema(&format!("(20, \"{A}\"), (21, \"bbbb\"), (22, \"cccc\")"));
    commit(dir, SCHEMA_PATH, &out);
    says(check(dir, &Mode::Gate), "unchanged");
}

#[test]
fn an_older_commit_that_cannot_be_read_does_not_keep_main_red() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    commit(dir, SCHEMA_PATH, &schema("(20, OTHER)"));
    fails_with(check(dir, &DISPATCHED), "cannot read the list");
    commit(dir, SCHEMA_PATH, &one(A));
    says(check(dir, &DISPATCHED), "not read");
}

#[test]
fn a_new_version_below_the_highest_is_red_in_the_gate_and_on_main() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    publish(dir);
    let before = head(dir);
    let below = schema(&format!("(20, \"{A}\"), (19, \"{B}\")"));
    commit(dir, SCHEMA_PATH, &below);
    fails_with(check(dir, &Mode::Gate), "below 20");
    fails_with(check(dir, &push_after(&before)), "below 20");
    fails_with(check(dir, &DISPATCHED), "below 20");
    publish(dir);
    commit(dir, SCHEMA_PATH, &one(A));
    says(check(dir, &Mode::Gate), "unchanged");
    publish(dir);
    says(check(dir, &DISPATCHED), "unchanged");
}

#[test]
fn an_unreadable_list_on_main_can_be_repaired() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    let good = head(dir);
    commit(dir, SCHEMA_PATH, &schema("(20, OTHER)"));
    // Pushed as it is: HEAD's own list, red.
    fails_with(check(dir, &push_after(&good)), "cannot read the list");
    publish(dir);
    let broken = head(dir);
    commit(dir, SCHEMA_PATH, &one(A));
    says(check(dir, &Mode::Branch), "not read");
    says(check(dir, &Mode::Gate), "not read");
    says(check(dir, &push_after(&broken)), "not read");
}

#[test]
fn a_merge_in_the_wrong_direction_is_red_in_the_gate_and_on_the_push() {
    let dir = repo(Some(&one(A)));
    let dir = dir.path();
    git(dir, &["checkout", "-q", "-b", "work"]);
    commit(dir, "work", "w");
    git(dir, &["checkout", "-q", "-b", "main-moves", "origin/main"]);
    commit(dir, "other", "o");
    publish(dir);
    let before = head(dir);
    git(dir, &["checkout", "-q", "work"]);
    git(dir, &["merge", "-q", "--no-ff", "-m", "main", "main-moves"]);
    fails_with(check(dir, &Mode::Gate), "first-parent line");
    fails_with(check(dir, &push_after(&before)), "first-parent line");
}

#[test]
fn the_mode_follows_the_flag_and_the_ref() {
    let main = Some("refs/heads/main");
    assert_eq!(Mode::of(true, main, Some("push"), Some("a")), Mode::Gate);
    assert_eq!(Mode::of(false, None, None, None), Mode::Branch);
    assert_eq!(
        Mode::of(false, Some("refs/pull/1/merge"), None, None),
        Mode::Branch
    );
    assert_eq!(
        Mode::of(false, main, Some("push"), Some("a")),
        push_after("a")
    );
    assert_eq!(
        Mode::of(false, main, Some("workflow_dispatch"), Some("")),
        DISPATCHED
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
