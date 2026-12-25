//! Reads `grammar/conformance.md` under its own §1 rules. Every list is read from
//! the document, so a case added there is run without a change here.
//!
//! serat-sq's tests have a reader of the same file (`crates/serat-sq/tests/support`),
//! which is private to that crate and reads less (no fixture, no owed mark, no §4).
//! Merging the two behind a `conformance` feature of serat-sq is left to its owner.

use serat_core::ScalarKind;
use serat_core::schema::{FieldSpec, TypeSpec};

/// A case of §3.1.
#[derive(Debug, Clone)]
pub struct Runs {
    /// The `####` heading.
    pub name: String,
    /// The `sq` block.
    pub query: String,
    /// The path `this` stands for.
    pub this: Option<String>,
    /// The task that makes the rows true (`**Owed: #n.**`).
    pub owed: Option<String>,
    /// A file added to the fixture for this case alone.
    pub extra: Option<(String, String)>,
    /// The `expect` block.
    pub expect: Vec<String>,
}

/// A row of the tables of §3.2 and §3.3.
#[derive(Debug, Clone)]
pub struct Diag {
    /// Case name.
    pub name: String,
    /// The query.
    pub query: String,
    /// `code a..b "token"`.
    pub want: String,
}

/// The whole document.
#[derive(Debug)]
pub struct Doc {
    /// §2.1.
    pub types: Vec<TypeSpec>,
    /// §2.2: path and bytes.
    pub files: Vec<(String, Vec<u8>)>,
    /// §3.1.
    pub runs: Vec<Runs>,
    /// §3.2.
    pub refused: Vec<Diag>,
    /// §3.3.
    pub warnings: Vec<Diag>,
    /// The query of §3.3's closing paragraph, whose link resolves to nothing.
    pub unresolved: String,
    /// §4: name and query. The assertions are prose, implemented in `provenance`.
    pub provenance: Vec<(String, String)>,
}

/// `code a..b "token"`, the form refusals and warnings are compared in.
#[must_use]
pub fn diagnostic(code: &str, start: usize, end: usize, token: &str) -> String {
    format!("{code} {start}..{end} {token:?}")
}

fn section<'a>(text: &'a str, from: &str, to: &str) -> Result<&'a str, String> {
    let at = text.find(from).ok_or_else(|| format!("no `{from}`"))?;
    let rest = &text[at + from.len()..];
    let end = rest.find(to).ok_or_else(|| format!("no `{to}`"))?;
    Ok(&rest[..end])
}

fn fenced<'a>(text: &'a str, language: &str) -> Option<&'a str> {
    let rest = text.split_once(&format!("```{language}\n"))?.1;
    Some(rest.split_once("\n```")?.0)
}

/// The count at the end of a `### ...: N` heading.
fn promised(doc: &str, title: &str) -> Result<usize, String> {
    doc.lines()
        .find(|l| l.starts_with(title))
        .and_then(|l| l.rsplit(": ").next()?.parse().ok())
        .ok_or_else(|| format!("no count in `{title}`"))
}

fn unquote(cell: &str) -> &str {
    let cell = cell.trim().trim_end_matches('|').trim();
    // A token that holds a backquote is fenced with two.
    cell.strip_prefix('`')
        .and_then(|c| c.strip_suffix('`'))
        .unwrap_or(cell)
}

/// The body rows of a table: the lines after its `|---|` line, up to a blank one.
/// Any other line there is a row that would be silently lost.
fn table(text: &str) -> Result<Vec<Vec<&str>>, String> {
    let mut lines = text.lines().skip_while(|l| !l.starts_with("|---")).skip(1);
    lines
        .by_ref()
        .map_while(|l| match l.strip_prefix('|') {
            Some(row) => Some(Ok(row.split(" | ").collect())),
            None if l.trim().is_empty() => None,
            None => Some(Err(format!("not a table row: `{l}`"))),
        })
        .collect()
}

fn diagnostics(text: &str) -> Result<Vec<Diag>, String> {
    table(text)?
        .into_iter()
        .map(|cells| {
            let bad = || format!("bad row: {cells:?}");
            let [name, query, code, at, token] = cells[..] else {
                return Err(bad());
            };
            let (start, end) = at.trim().split_once("..").ok_or_else(bad)?;
            Ok(Diag {
                name: name.trim().to_owned(),
                query: unquote(query).to_owned(),
                want: diagnostic(
                    unquote(code),
                    start.parse().map_err(|_| bad())?,
                    end.parse().map_err(|_| bad())?,
                    unquote(token),
                ),
            })
        })
        .collect()
}

fn types(text: &str) -> Result<Vec<TypeSpec>, String> {
    table(text)?
        .into_iter()
        .map(|cells| {
            let name = cells[0].trim().trim_matches('`').to_owned();
            let fields = cells
                .get(1)
                .ok_or("a type without fields")?
                .trim()
                .trim_end_matches('|')
                .split(';')
                .map(|field| {
                    let bad = || format!("bad field `{field}`");
                    let (key, rest) = field.trim().split_once(' ').ok_or_else(bad)?;
                    let (list, word) = match rest.strip_prefix("list of ") {
                        Some(word) => (true, word),
                        None => (false, rest),
                    };
                    let mut parts = word.trim().split(", one of ");
                    let kind = parts
                        .next()
                        .and_then(ScalarKind::from_declared)
                        .ok_or_else(bad)?;
                    let values = parts.next().map(|v| {
                        v.replace(" or ", ", ")
                            .split(", ")
                            .map(str::to_owned)
                            .collect()
                    });
                    Ok(FieldSpec {
                        name: key.trim_matches('`').to_owned(),
                        kind,
                        list,
                        required: false,
                        values,
                        default: None,
                    })
                })
                .collect::<Result<_, String>>()?;
            Ok(TypeSpec { name, fields })
        })
        .collect()
}

/// §2.2: a line that starts with a path in backquotes, then either `(binary, N
/// bytes)` or a `markdown` block.
fn files(text: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((path, rest)) = line.strip_prefix('`').and_then(|l| l.split_once('`')) else {
            continue;
        };
        let bytes = if let Some(size) = rest.trim().strip_prefix("(binary, ") {
            let size = size.split(' ').next().and_then(|n| n.parse().ok());
            vec![0u8; size.ok_or_else(|| format!("no size for {path}"))?]
        } else {
            if !lines.by_ref().any(|l| l == "```markdown") {
                return Err(format!("no content for {path}"));
            }
            let mut content = String::new();
            for l in lines.by_ref().take_while(|l| *l != "```") {
                content.push_str(l);
                content.push('\n');
            }
            content.into_bytes()
        };
        out.push((path.to_owned(), bytes));
    }
    Ok(out)
}

fn runs(text: &str) -> Result<Vec<Runs>, String> {
    text.split("\n#### ")
        .skip(1)
        .map(|case| {
            let name = case.lines().next().unwrap_or_default().trim().to_owned();
            let missing = |what: &str| format!("case {name}: no {what}");
            let after = |mark: &str, end: char| {
                case.split_once(mark)
                    .and_then(|(_, rest)| rest.split(end).next())
                    .map(str::to_owned)
            };
            let extra = match after("Extra file: `", '`') {
                Some(path) => {
                    let body = fenced(case, "markdown").ok_or_else(|| missing("extra file"))?;
                    Some((path, format!("{body}\n")))
                }
                None => None,
            };
            Ok(Runs {
                query: fenced(case, "sq")
                    .ok_or_else(|| missing("sq block"))?
                    .to_owned(),
                this: after("`this` is `", '`'),
                owed: after("**Owed: ", '.'),
                extra,
                expect: fenced(case, "expect")
                    .ok_or_else(|| missing("expect block"))?
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                name: name.clone(),
            })
        })
        .collect()
}

impl Doc {
    /// Parse the document.
    ///
    /// # Errors
    ///
    /// A missing section, a malformed row, or a heading whose count is not the
    /// number of cases under it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.replace("\r\n", "\n");
        let warned = section(&text, "### 3.3", "\n## 4.")?;
        let doc = Self {
            types: types(section(&text, "### 2.1 Type registry", "### 2.2")?)?,
            files: files(section(&text, "### 2.2 Vault", "\n## 3.")?)?,
            runs: runs(section(&text, "### 3.1 Queries that run", "\n### 3.2")?)?,
            refused: diagnostics(section(&text, "### 3.2", "\n### 3.3")?)?,
            warnings: diagnostics(warned)?,
            unresolved: warned
                .split_once("returns no rows: `")
                .and_then(|(_, rest)| rest.split('`').next())
                .ok_or("§3.3: no unresolved-link query")?
                .to_owned(),
            provenance: table(section(&text, "## 4. Provenance cases", "\n## 5.")?)?
                .into_iter()
                .map(|c| {
                    (
                        c[0].trim().to_owned(),
                        unquote(c.get(1).copied().unwrap_or_default()).to_owned(),
                    )
                })
                .collect(),
        };
        for (title, got) in [
            ("### 3.1 Queries that run", doc.runs.len()),
            ("### 3.2 Queries that are refused", doc.refused.len()),
            ("### 3.3 Queries that warn and run", doc.warnings.len()),
            ("## 4. Provenance cases", doc.provenance.len()),
        ] {
            let want = promised(&text, title)?;
            if want != got {
                return Err(format!("`{title}` promises {want} cases, {got} were read"));
            }
        }
        for (what, empty) in [
            ("types", doc.types.is_empty()),
            ("fixture files", doc.files.is_empty()),
            ("warning cases", doc.warnings.is_empty()),
            ("provenance cases", doc.provenance.is_empty()),
        ] {
            if empty {
                return Err(format!("no {what} were read"));
            }
        }
        Ok(doc)
    }
}
