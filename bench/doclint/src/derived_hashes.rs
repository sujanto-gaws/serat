//! A pair of `DERIVED_HASHES` that is on `main` is never edited (architecture §3.1.2,
//! ruling for task #402; ADR-0015, NFR-REL-01, NFR-MNT-02).
//!
//! serat-app's `index_version` test holds the index to the pair of the current
//! `INDEX_VERSION`, so a change in what the index derives needs a new version. That test
//! can be satisfied wrongly: by editing the hash of a pair that is already on `main`, or
//! by changing its notes and that hash together. Then an index built by `main` is taken
//! as current and keeps the old rows. Only a comparison with `main` sees it.
//!
//! Two states pass with nothing to compare, and the report says which: `main` has no
//! such file, or its file does not name `DERIVED_HASHES`. Everything else that stops
//! `main`'s file from being read is a failure, a shallow checkout among them.

use std::path::Path;
use std::process::Command;

/// The file that declares the pairs, from the repository root.
pub const SCHEMA_PATH: &str = "crates/serat-index/src/schema.rs";

const NAME: &str = "DERIVED_HASHES";

/// One `(INDEX_VERSION, hash)` pair.
pub type Pair = (i64, String);

/// The commits to compare with. On `main` that is the first parent, and also the commit
/// `main` was at before the push, which a push of several merges needs. Anywhere else it
/// is `origin/main`.
#[must_use]
pub fn bases(git_ref: Option<&str>, before: Option<&str>) -> Vec<String> {
    if git_ref != Some("refs/heads/main") {
        return vec!["origin/main".to_owned()];
    }
    let mut bases = vec!["HEAD^1".to_owned()];
    // Empty on a manual run, all zeros when the branch is new.
    if let Some(before) = before.filter(|b| b.bytes().any(|c| c != b'0')) {
        bases.push(before.to_owned());
    }
    bases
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

/// Compare the working tree's pairs with those of each commit of `bases`. Returns a
/// line for each comparison.
///
/// # Errors
///
/// The reasons, if a pair was edited or removed or a comparison could not be made.
pub fn check(root: &Path, bases: &[String]) -> Result<Vec<String>, Vec<String>> {
    let head = match std::fs::read_to_string(root.join(SCHEMA_PATH)) {
        Ok(source) => pairs(&source).map_err(|e| vec![format!("here: {e}")])?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(vec![format!("cannot read {SCHEMA_PATH}: {e}")]),
    };
    let mut lines = Vec::new();
    let mut wrong = Vec::new();
    for rev in bases {
        let base = at_revision(root, rev).and_then(|source| match source {
            None => Ok(None),
            Some(source) => pairs(&source).map(Some).map_err(|e| format!("{rev}: {e}")),
        });
        match base {
            Err(e) => wrong.push(e),
            Ok(None) => lines.push(format!(
                "no pair at {rev} yet: it has no {SCHEMA_PATH} ({} here)",
                head.len()
            )),
            Ok(Some(base)) if base.is_empty() => {
                lines.push(format!("no pair at {rev} yet ({} here)", head.len()));
            }
            Ok(Some(base)) => {
                let found = problems(&base, &head);
                if found.is_empty() {
                    lines.push(format!(
                        "all {} pair(s) at {rev} are unchanged ({} here)",
                        base.len(),
                        head.len()
                    ));
                }
                wrong.extend(found.into_iter().map(|p| format!("against {rev}: {p}")));
            }
        }
    }
    if bases.is_empty() {
        wrong.push("nothing to compare with".to_owned());
    }
    if wrong.is_empty() {
        Ok(lines)
    } else {
        Err(wrong)
    }
}
