//! A pair of `DERIVED_HASHES` that is on `main` is never edited (architecture §3.1.2,
//! ruling for task #402; ADR-0015, NFR-REL-01, NFR-MNT-02).
//!
//! serat-app's `index_version` test holds the index to the pair of the current
//! `INDEX_VERSION`, so a change in what the index derives needs a new version. That test
//! can be satisfied wrongly: by editing the hash of a pair that is already on `main`, or
//! by changing its notes and that hash together. Then an index built by `main` is taken
//! as current and keeps the old rows. Only a comparison with `main` sees it.
//!
//! **The rule.** Each version keeps the first hash it had on any commit of `main`'s
//! first-parent history, and a version that came after a higher one is not counted as one
//! `main` had, so it is red as long as it is listed. So a bad edit
//! stays red on every later run until it is put back, not only on the push that made it.
//!
//! **It errs red in one case.** Git does not record where a push began and ended. A pair
//! that was corrected between two commits of one push (two merges pushed at once, or a
//! fast-forward of a branch) reads like a pair `main` published and then edited. The way
//! out is always the same and costs one version number: put the first hash back and add
//! the new one under a higher `INDEX_VERSION`. The local gate (`--gate`) finds this
//! before the push. Edits inside a branch that is merged with a merge commit are not on
//! the first-parent history and are not seen.
//!
//! In `--gate` and on a push, the commit `main` was at must be on HEAD's first-parent
//! line: after a merge in the wrong direction `main`'s own commits would leave it.
//!
//! Green with nothing compared, and the report says so: `main` has had no pair yet, or
//! the commit is already on `main` (on another ref than `main`). A shallow clone, a
//! commit or file that cannot be read, or an unreadable list at HEAD is a failure. A list
//! that cannot be read on an earlier commit, `main`'s tip included, is skipped with a
//! note, or `main` could not be repaired; a pair only that list held is not seen.

use std::path::Path;
use std::process::Command;

/// The file that declares the pairs, from the repository root.
pub const SCHEMA_PATH: &str = "crates/serat-index/src/schema.rs";

const NAME: &str = "DERIVED_HASHES";

/// One `(INDEX_VERSION, hash)` pair.
pub type Pair = (i64, String);

/// Where the check runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// A branch or a pull request: `main` is `origin/main`.
    Branch,
    /// CI on `main`: `main` is this commit.
    Main {
        /// Whether a push started the run.
        push: bool,
        /// The commit `main` was at before that push.
        before: Option<String>,
    },
    /// The local merge gate: this commit is what is about to be pushed to `main`.
    Gate,
}

impl Mode {
    /// The mode that `--gate` and the variables of a GitHub run mean.
    #[must_use]
    pub fn of(
        gate: bool,
        git_ref: Option<&str>,
        event: Option<&str>,
        before: Option<&str>,
    ) -> Self {
        if gate {
            Mode::Gate
        } else if git_ref == Some("refs/heads/main") {
            Mode::Main {
                push: event == Some("push"),
                before: before.filter(|b| !b.is_empty()).map(str::to_owned),
            }
        } else {
            Mode::Branch
        }
    }
}

/// `source` without its comments. String literals are kept whole.
fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut star = false;
                for c in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
                out.push(' ');
            }
            ('"', _) => {
                out.push('"');
                let mut escaped = false;
                for c in chars.by_ref() {
                    out.push(c);
                    if !escaped && c == '"' {
                        break;
                    }
                    escaped = !escaped && c == '\\';
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// The pairs `source` declares; none if it does not name `DERIVED_HASHES` at all.
///
/// # Errors
///
/// If it names it in any form but one `const` holding a literal list of
/// `(integer, "hash")`. A form this cannot read must not pass as "no pairs".
pub fn pairs(source: &str) -> Result<Vec<Pair>, String> {
    let code = without_comments(source);
    if !code.contains(NAME) {
        return Ok(Vec::new());
    }
    let declaration = format!("const {NAME}:");
    let mut found = code.match_indices(&declaration);
    let (Some((at, _)), None) = (found.next(), found.next()) else {
        return Err(format!(
            "{NAME} is named but there is not exactly one `{declaration}`"
        ));
    };
    let unread = || format!("cannot read the list of {NAME}: it must be `&[(20, \"hash\"), ...];`");
    let rest = &code[at..];
    let rest = &rest[rest.find('=').ok_or_else(unread)? + 1..];
    let mut rest = rest.trim_start();
    let take = |rest: &mut &str, token: char| {
        let next = rest.trim_start().strip_prefix(token);
        if let Some(next) = next {
            *rest = next;
        }
        next.is_some()
    };
    if !(take(&mut rest, '&') && take(&mut rest, '[')) {
        return Err(unread());
    }
    let mut pairs = Vec::new();
    loop {
        if take(&mut rest, ']') {
            break;
        }
        if !take(&mut rest, '(') {
            return Err(unread());
        }
        let (version, after) = rest.split_once(',').ok_or_else(unread)?;
        let version = version
            .trim()
            .replace('_', "")
            .parse()
            .map_err(|_| unread())?;
        rest = after;
        if !take(&mut rest, '"') {
            return Err(unread());
        }
        let (hash, after) = rest.split_once('"').ok_or_else(unread)?;
        if hash.is_empty() || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(unread());
        }
        rest = after;
        take(&mut rest, ',');
        if !take(&mut rest, ')') {
            return Err(unread());
        }
        pairs.push((version, hash.to_owned()));
        if !take(&mut rest, ',') && !rest.trim_start().starts_with(']') {
            return Err(unread());
        }
    }
    if !take(&mut rest, ';') {
        return Err(unread());
    }
    Ok(pairs)
}

/// What is wrong with `head` beside `base`.
#[must_use]
pub fn problems(base: &[Pair], head: &[Pair]) -> Vec<String> {
    let mut problems = Vec::new();
    for (i, (version, _)) in head.iter().enumerate() {
        // The test takes the first pair of a version, so a second one can hide it.
        if head[..i].iter().any(|(v, _)| v == version) {
            problems.push(format!("version {version} is listed twice"));
        }
    }
    for (version, hash) in base {
        match head.iter().find(|(v, _)| v == version) {
            None => problems.push(format!("the pair of version {version} is gone")),
            Some((_, now)) if now != hash => problems.push(format!(
                "the pair of version {version} was edited: {hash} there, {now} here"
            )),
            Some(_) => {}
        }
    }
    if let Some(newest) = base.iter().map(|(v, _)| *v).max() {
        for (version, _) in head {
            if *version < newest && !base.iter().any(|(v, _)| v == version) {
                problems.push(format!(
                    "version {version} is new but below {newest}: an index of that number \
                     already exists"
                ));
            }
        }
    }
    problems
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(format!(
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// The schema file at `rev`, or `None` if that commit has no such file.
fn at_revision(root: &Path, rev: &str) -> Result<Option<String>, String> {
    let commit = format!("{rev}^{{commit}}");
    git(root, &["rev-parse", "--verify", &commit]).map_err(|e| {
        format!("there is no commit {rev} to compare with (a shallow checkout?): {e}")
    })?;
    // Lists nothing, and succeeds, only when the file is not in that commit.
    let listed = git(
        root,
        &[
            "ls-tree",
            "--full-tree",
            "--name-only",
            rev,
            "--",
            SCHEMA_PATH,
        ],
    )?;
    if listed.is_empty() {
        return Ok(None);
    }
    let bytes = git(root, &["cat-file", "blob", &format!("{rev}:{SCHEMA_PATH}")])?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("{SCHEMA_PATH} at {rev} is not UTF-8"))
}

/// Whether `commit` is `of` or one of its ancestors.
fn is_ancestor(root: &Path, commit: &str, of: &str) -> Result<bool, String> {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["merge-base", "--is-ancestor", commit, of])
        .status()
        .map_err(|e| format!("cannot run git: {e}"))?;
    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "cannot tell whether {commit} is in {of}: git {status}"
        )),
    }
}

fn resolve(root: &Path, rev: &str) -> Result<Vec<u8>, String> {
    git(
        root,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )
}

/// What `main` has published, gathered from the first-parent history of its tips.
#[derive(Default)]
struct Published {
    /// The first hash each version had, with the commit that gave it.
    first: Vec<(Pair, String)>,
    commits: usize,
    notes: Vec<String>,
}

impl Published {
    /// Add the history of `tip`, oldest first.
    fn read(&mut self, root: &Path, tip: &str) -> Result<(), String> {
        let commit = format!("{tip}^{{commit}}");
        git(root, &["rev-parse", "--verify", &commit]).map_err(|e| {
            format!("there is no commit {tip} to compare with (main rewritten?): {e}")
        })?;
        let range = [
            "rev-list",
            "--first-parent",
            "--reverse",
            tip,
            "--",
            SCHEMA_PATH,
        ];
        let listed = String::from_utf8_lossy(&git(root, &range)?).into_owned();
        let is_head = resolve(root, tip)? == resolve(root, "HEAD")?;
        let commits: Vec<&str> = listed.lines().collect();
        for (i, commit) in commits.iter().enumerate() {
            let Some(source) = at_revision(root, commit)? else {
                continue;
            };
            let mut found = match pairs(&source) {
                Ok(found) => found,
                // Only HEAD's own list must be readable: one that came before it could
                // not be repaired otherwise.
                Err(e) if i + 1 < commits.len() || !is_head => {
                    self.notes.push(format!("not read, {commit}: {e}"));
                    continue;
                }
                Err(e) => return Err(format!("{commit} of {tip}: {e}")),
            };
            found.sort_by_key(|(version, _)| *version);
            self.commits += 1;
            for pair in found {
                // One below the highest so far is left out, and so is red while listed.
                if self.first.iter().all(|((v, _), _)| *v < pair.0) {
                    self.first.push((pair, (*commit).to_owned()));
                }
            }
        }
        Ok(())
    }
}

/// Compare the working tree's pairs with what `main` has published. Returns the lines
/// of the report.
///
/// # Errors
///
/// The reasons, if a pair was edited or removed or a comparison could not be made.
pub fn check(root: &Path, mode: &Mode) -> Result<Vec<String>, Vec<String>> {
    let one = |e: String| vec![e];
    let file = match std::fs::read_to_string(root.join(SCHEMA_PATH)) {
        Ok(source) => Some(source),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(one(format!("cannot read {SCHEMA_PATH}: {e}"))),
    };
    let head = match &file {
        Some(source) => pairs(source).map_err(|e| one(format!("here: {e}")))?,
        None => Vec::new(),
    };
    let shallow = git(root, &["rev-parse", "--is-shallow-repository"]).map_err(one)?;
    if shallow.starts_with(b"true") {
        return Err(one(
            "a shallow checkout does not hold main's history: run `git fetch --unshallow`"
                .to_owned(),
        ));
    }
    let tips: Vec<&str> = match mode {
        Mode::Branch => {
            // Once merged, main would be compared with itself. Not so while the file
            // differs from the commit's.
            git(root, &["rev-parse", "--verify", "origin/main^{commit}"])
                .map_err(|e| one(format!("there is no origin/main to compare with: {e}")))?;
            if is_ancestor(root, "HEAD", "origin/main").map_err(one)?
                && at_revision(root, "HEAD").map_err(one)? == file
            {
                return Ok(vec![
                    "nothing compared: this commit is already on main".to_owned(),
                ]);
            }
            vec!["origin/main"]
        }
        Mode::Main { push, before } => match before.as_deref() {
            // All zeros: the push created the branch.
            Some(before) if before.bytes().any(|c| c != b'0') => vec![before, "HEAD"],
            Some(_) => vec!["HEAD"],
            None if *push => {
                return Err(one(
                    "a push to main without BEFORE_SHA, the commit main was at".to_owned(),
                ));
            }
            None => vec!["HEAD"],
        },
        Mode::Gate => vec!["origin/main", "HEAD"],
    };
    let mut main = Published::default();
    for &tip in &tips {
        main.read(root, tip).map_err(one)?;
    }
    // With two tips the first is where `main` was.
    if let [was, _] = tips[..] {
        let line = git(root, &["rev-list", "--first-parent", "HEAD"]).map_err(one)?;
        let at = resolve(root, was).map_err(one)?;
        if !line
            .split(|c| *c == b'\n')
            .any(|c| c == at.trim_ascii_end())
        {
            return Err(one(format!(
                "{was} is not on HEAD's first-parent line: merge the branch into main, \
                 not main into the branch (or main was rewritten)"
            )));
        }
    }
    let base: Vec<Pair> = main.first.iter().map(|(pair, _)| pair.clone()).collect();
    let mut wrong = problems(&base, &head);
    if !wrong.is_empty() {
        for ((version, hash), commit) in &main.first {
            if !head.contains(&(*version, hash.clone())) {
                wrong.push(format!("version {version} was first {hash}, at {commit}"));
            }
        }
        return Err(wrong);
    }
    let mut lines = main.notes;
    lines.push(if base.is_empty() {
        format!("no pair on main yet ({} here)", head.len())
    } else {
        format!(
            "all {} pair(s) main has had are unchanged ({} here, {} commit(s) of main read)",
            base.len(),
            head.len(),
            main.commits
        )
    });
    Ok(lines)
}
