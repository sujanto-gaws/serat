//! The D2 export: the owner's Dataview queries, without note names or paths
//! (task #367; FR-STR-06, US-11, ADR-0022, C-03; p2-gate-protocol.md §1.1).
//! Runs on the owner's machine, reads the vault, makes no network request.

mod dql;
pub mod find;
mod placeholder;
mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use dql::Kind;
use find::{Source, Vault};
use placeholder::{Class, Placeholders};
use unicode_normalization::UnicodeNormalization as _;

/// A failure, in words for the owner.
pub type Result<T> = std::result::Result<T, String>;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Entry {
    number: u32,
    source: Source,
    path: String,
    line: usize,
    original: String,
    retired: bool,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Map {
    entries: Vec<Entry>,
    placeholders: Placeholders,
    /// The vault's names, for the leak check.
    names: BTreeSet<String>,
    /// The vault, so the leak check can read its names again.
    vault: PathBuf,
    /// The words and numbers the owner had hidden at the export.
    hidden: BTreeSet<String>,
    /// The files that may be published, by name.
    published: BTreeMap<String, String>,
    /// What stays in clear in them.
    review: String,
}

fn io(what: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", what.display())
}

fn write(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text).map_err(|e| io(path, e))
}

fn read(path: &Path) -> Result<String> {
    let bytes = fs::read(path).map_err(|e| io(path, e))?;
    text::decode(&bytes).map_err(|e| io(path, e))
}

fn label(number: u32) -> String {
    format!("q{number:03}")
}

/// The form in which two texts are the same whatever their case, Unicode
/// normalisation or white space.
fn norm(text: &str) -> String {
    let lower: String = text
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
            )
        })
        .collect::<String>()
        .to_lowercase()
        .nfc()
        .collect();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The real path of `path`, which need not exist yet.
fn resolve(path: &Path) -> Result<PathBuf> {
    let full = std::path::absolute(path).map_err(|e| io(path, e))?;
    if full
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(format!("{}: give the path without `..`", path.display()));
    }
    let mut head = full.as_path();
    let mut tail = Vec::new();
    while !head.exists() {
        let (Some(name), Some(parent)) = (head.file_name(), head.parent()) else {
            return Err(format!("{}: no such drive or folder", path.display()));
        };
        tail.push(name.to_owned());
        head = parent;
    }
    let mut real = fs::canonicalize(head).map_err(|e| io(head, e))?;
    real.extend(tail.iter().rev());
    Ok(real)
}

/// The private folder, checked by every command: not in a git work tree and not
/// in an Obsidian vault.
fn private_folder(out: &Path) -> Result<PathBuf> {
    let out = resolve(out)?;
    if out.ancestors().any(|a| a.join(".git").exists()) {
        return Err("the private folder is inside a git work tree; use one outside".into());
    }
    if out.ancestors().any(|a| a.join(".obsidian").exists()) {
        return Err("the private folder is inside an Obsidian vault; use one outside".into());
    }
    Ok(out)
}

fn check_out_folder(vault: &Path, out: &Path) -> Result<(PathBuf, PathBuf)> {
    let vault = resolve(vault)?;
    let out = private_folder(out)?;
    if out.starts_with(&vault) || vault.starts_with(&out) {
        return Err("the private folder must be outside the vault, and not contain it".into());
    }
    if !vault.join(".obsidian").exists() && vault.ancestors().any(|a| a.join(".obsidian").exists())
    {
        return Err("give the vault's top folder, the one that holds .obsidian".into());
    }
    Ok((vault, out))
}

#[derive(Debug, Default)]
struct Judgements {
    keep: BTreeSet<String>,
    hide: BTreeSet<String>,
}

const JUDGEMENTS_HEADER: &str = "# One judgement a line, then run the command again.\n\
    #   keep TEXT   TEXT may be public: the leak check no longer stops on it\n\
    #   hide WORD   replace WORD, a whole field name or number that review.txt\n\
    #               shows in clear (then run `export` again)\n";

impl Judgements {
    fn read(out: &Path) -> Result<Self> {
        let path = out.join("judgements.txt");
        if !path.exists() {
            write(&path, JUDGEMENTS_HEADER)?;
        }
        let mut judged = Self::default();
        for line in read(&path)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split_once(' ') {
                Some(("keep", word)) => judged.keep.insert(norm(word)),
                Some(("hide", word)) if !dql::is_keyword(word.trim()) => {
                    judged.hide.insert(norm(word))
                }
                _ => return Err(format!("judgements.txt: cannot use the line `{line}`")),
            };
        }
        Ok(judged)
    }
}

/// Whether the piece is replaced.
fn replaced(kind: Kind, piece: &str, hide: &BTreeSet<String>, names: &BTreeSet<String>) -> bool {
    let hidden = || hide.contains(&norm(piece));
    match kind {
        Kind::Text | Kind::Tag | Kind::Comment => true,
        Kind::Word | Kind::Number => hidden(),
        Kind::Literal => hidden() || names.contains(&norm(piece)),
    }
}

/// The inline prefix is Dataview's, not part of the expression.
fn split_prefix(source: Source, text: &str) -> (&str, &str) {
    match source {
        Source::Inline => text.split_at(text.find(' ').map_or(0, |i| i + 1)),
        _ => ("", text),
    }
}

/// What decides which pieces of a query are replaced.
struct Rules {
    hide: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl Rules {
    fn new(map: &Map) -> Self {
        Self {
            hide: map.hidden.clone(),
            names: map.names.iter().map(|n| norm(n)).collect(),
        }
    }

    fn replaced(&self, kind: Kind, piece: &str) -> bool {
        replaced(kind, piece, &self.hide, &self.names)
    }

    fn copy(&self, source: Source, original: &str, forward: &BTreeMap<String, String>) -> String {
        let (prefix, query) = split_prefix(source, original);
        let body = dql::rewrite(query, &mut |kind, piece| {
            forward
                .get(piece)
                .filter(|_| self.replaced(kind, piece))
                .cloned()
        });
        format!("{prefix}{body}")
    }

    /// The original of `copy`: a word of the query's own that only looks like a
    /// placeholder stays.
    fn original(&self, source: Source, copy: &str, reverse: &BTreeMap<&str, &str>) -> String {
        let (prefix, query) = split_prefix(source, copy);
        let body = dql::rewrite(query, &mut |kind, piece| {
            reverse
                .get(piece)
                .filter(|original| self.replaced(kind, original))
                .map(|o| (*o).to_owned())
        });
        format!("{prefix}{body}")
    }
}

/// The counts of one export. No vault text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// `dataview` blocks.
    pub blocks: usize,
    /// Inline DQL expressions.
    pub inline: usize,
    /// `dataviewjs` blocks, not copied.
    pub js_blocks: usize,
    /// Inline JavaScript expressions, not copied.
    pub js_inline: usize,
    /// Different query texts among the DQL entries.
    pub distinct: usize,
    /// Entries whose copy gives back the original.
    pub proved: usize,
    /// `dataview` fence lines a plain text search finds.
    pub raw_fences: usize,
    /// Inline DQL a plain text search finds.
    pub raw_inline: usize,
    /// Notes that could not be read.
    pub unreadable: usize,
    /// Linked folders, not read.
    pub linked: usize,
    /// Files only in iCloud, not read.
    pub not_local: usize,
}

impl Summary {
    /// The text of `summary.txt`.
    pub fn text(&self) -> String {
        format!(
            "dataview blocks: {}\ninline DQL expressions: {}\n\
             dataviewjs blocks (not copied): {}\ninline JavaScript expressions (not copied): {}\n\
             different DQL texts: {}\nbackwards proof: {} of {}\n\
             dataview fence lines by plain text search: {}\n\
             inline DQL by plain text search: {}\nfiles that could not be read: {}\n\
             linked folders not read: {}\nfiles only in iCloud, not read: {}\n",
            self.blocks,
            self.inline,
            self.js_blocks,
            self.js_inline,
            self.distinct,
            self.proved,
            self.blocks + self.inline,
            self.raw_fences,
            self.raw_inline,
            self.unreadable,
            self.linked,
            self.not_local,
        )
    }
}

fn load_map(out: &Path) -> Result<Map> {
    let path = out.join("private/map.json");
    serde_json::from_str(&read(&path)?).map_err(|e| io(&path, e))
}

/// Keeps the number of every query already exported; a number is never reused.
/// New ones are numbered in random order, so a number says nothing about its note.
fn number(map: &mut Map, vault: &Vault) -> Result<()> {
    let mut old = std::mem::take(&mut map.entries);
    let mut next = old.iter().map(|e| e.number).max().unwrap_or(0);
    let mut live = Vec::new();
    let mut new = Vec::new();
    for found in &vault.queries {
        let same = old.iter().position(|e| {
            e.source == found.source && e.path == found.path && e.original == found.text
                // JavaScript has no text kept, so its line tells two apart.
                && (found.source.is_dql() || e.line == found.line)
        });
        let entry = |number| Entry {
            number,
            source: found.source,
            path: found.path.clone(),
            line: found.line,
            original: found.text.clone(),
            retired: false,
        };
        match same {
            Some(at) => live.push(entry(old.remove(at).number)),
            None => new.push(entry(0)),
        }
    }
    for mut entry in placeholder::shuffled(new)? {
        next += 1;
        entry.number = next;
        live.push(entry);
    }
    for entry in &mut old {
        entry.retired = true;
    }
    live.append(&mut old);
    live.sort_by_key(|e| e.number);
    map.entries = live;
    Ok(())
}

/// What each quoted `FROM` source names in the vault.
fn source_kinds(query: &str, vault: &Vault) -> String {
    let holds = |set: &BTreeSet<String>, path: &str| set.iter().any(|p| norm(p) == path);
    let kinds: Vec<&str> = dql::sources(query)
        .iter()
        .map(|s| {
            let s = norm(s.trim_matches('/'));
            if s.is_empty() {
                "everything"
            } else if holds(&vault.folders, &s) {
                "folder"
            } else if holds(&vault.files, &s) || holds(&vault.files, &format!("{s}.md")) {
                "file"
            } else {
                "nothing"
            }
        })
        .collect();
    if kinds.is_empty() {
        "-".into()
    } else {
        kinds.join(",")
    }
}

/// The words of a name or identifier: split at punctuation and at `aB`.
fn words(text: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut lower = false;
    for c in text.chars() {
        if !c.is_alphanumeric() || (lower && c.is_uppercase()) {
            words.push(String::new());
        }
        lower = c.is_lowercase();
        if let (true, Some(word)) = (c.is_alphanumeric(), words.last_mut()) {
            word.push(c);
        }
    }
    words
        .iter()
        .map(|w| norm(w))
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

fn empty(folder: &Path) -> Result<()> {
    for entry in fs::read_dir(folder).map_err(|e| io(folder, e))? {
        let path = entry.map_err(|e| io(folder, e))?.path();
        fs::remove_file(&path).map_err(|e| io(&path, e))?;
    }
    Ok(())
}

/// What stays in clear in one entry, and what its owner is asked about.
fn inspect(
    rules: &Rules,
    number: u32,
    query: &str,
    placeholders: &BTreeMap<&str, &str>,
    clear: &mut BTreeMap<(&'static str, String), BTreeSet<u32>>,
    asked: &mut BTreeSet<(u32, &'static str)>,
) {
    let (mut kept_date, mut hidden_date) = (false, false);
    dql::rewrite(query, &mut |kind, piece| {
        let dated =
            piece.len() >= 7 && piece.as_bytes()[0].is_ascii_digit() && piece.as_bytes()[4] == b'-';
        let gone = rules.replaced(kind, piece);
        if matches!(kind, Kind::Literal | Kind::Number) && dated {
            hidden_date |= gone;
            kept_date |= !gone;
        }
        if kind == Kind::Literal && gone {
            asked.insert((
                number,
                "a date, symbol or Dataview value is also a vault name and was replaced",
            ));
        }
        if !gone {
            let group = match kind {
                Kind::Word => "word",
                Kind::Number => "number or date",
                _ => "string",
            };
            clear
                .entry((group, piece.to_owned()))
                .or_default()
                .insert(number);
            if placeholders.contains_key(piece) {
                asked.insert((number, "a readable word looks like a placeholder"));
            }
        }
        None
    });
    if kept_date && hidden_date {
        asked.insert((
            number,
            "some dates were replaced and others not, so their order is lost",
        ));
    }
    if query.contains("regex") {
        asked.insert((
            number,
            "a pattern had letters replaced and may no longer match the same way",
        ));
    }
}

/// The first command: reads the vault and writes originals, map, copies and the
/// review of what stays in clear to `out`.
pub fn export(vault_root: &Path, out: &Path) -> Result<Summary> {
    let (vault_root, out) = check_out_folder(vault_root, out)?;
    let (vault_root, out) = (vault_root.as_path(), out.as_path());
    let map_path = out.join("private/map.json");
    let mut map = if map_path.exists() {
        load_map(out)?
    } else {
        if fs::read_dir(out).is_ok_and(|mut d| d.next().is_some()) {
            return Err("the private folder is not empty and holds no earlier export".into());
        }
        Map::default()
    };
    let vault = find::read(vault_root).map_err(|e| io(vault_root, e))?;
    if !vault.broken.is_empty() {
        return Err(format!(
            "these query blocks never close, or hold another fence, so text after them would be \
             taken for the query. Close them and run again (private):\n  {}",
            vault.broken.join("\n  ")
        ));
    }
    for folder in ["private/originals", "copies"] {
        fs::create_dir_all(out.join(folder)).map_err(|e| io(out, e))?;
    }
    let judged = Judgements::read(out)?;
    number(&mut map, &vault)?;
    map.names.clone_from(&vault.names);
    vault_root.clone_into(&mut map.vault);
    map.hidden.clone_from(&judged.hide);
    let rules = Rules::new(&map);

    // First walk: what is to be replaced, and what a placeholder must not repeat.
    let mut pieces = BTreeSet::new();
    let mut taken: Vec<String> = vault.names.iter().cloned().collect();
    let mut hideable = BTreeSet::new();
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let (_, query) = split_prefix(entry.source, &entry.original);
        dql::rewrite(query, &mut |kind, piece| {
            if matches!(kind, Kind::Word | Kind::Number | Kind::Literal) {
                hideable.insert(norm(piece));
            }
            if rules.replaced(kind, piece) {
                pieces.insert((Class::from(kind), piece.to_owned()));
            }
            taken.push(piece.to_owned());
            None
        });
    }
    if let Some(word) = judged.hide.iter().find(|w| !hideable.contains(*w)) {
        return Err(format!(
            "judgements.txt: `hide {word}` matches no word, number or string that stands in \
             clear. Name the whole word as review.txt or the leak check shows it, or remove the line"
        ));
    }
    map.placeholders
        .assign(&pieces, &taken.join("\n").to_lowercase())?;

    // Second walk: the copies, and what stays in clear in them.
    let reverse = map.placeholders.reverse();
    let mut clear = BTreeMap::new();
    let mut asked = BTreeSet::new();
    let mut summary = Summary {
        raw_fences: vault.raw_fences,
        raw_inline: vault.raw_inline,
        unreadable: vault.unreadable.len(),
        linked: vault.linked.len(),
        not_local: vault.not_local.len(),
        ..Summary::default()
    };
    let mut published = BTreeMap::new();
    let mut manifest = String::from("number\tkind\tfrom\tthis\tname-order\tsame-as\n");
    let mut first: BTreeMap<&str, u32> = BTreeMap::new();
    empty(&out.join("private/originals"))?;
    for entry in map.entries.iter().filter(|e| !e.retired) {
        let source = entry.source;
        let name = label(entry.number);
        match source {
            Source::Block => summary.blocks += 1,
            Source::Inline => summary.inline += 1,
            Source::JsBlock => summary.js_blocks += 1,
            Source::JsInline => summary.js_inline += 1,
        }
        if !source.is_dql() {
            let _ = writeln!(manifest, "{name}\t{}\t-\t-\t-\t-", source.name());
            continue;
        }
        write(
            &out.join(format!("private/originals/{name}.dql")),
            &entry.original,
        )?;
        let copy = rules.copy(source, &entry.original, &map.placeholders.forward);
        if rules.original(source, &copy, &reverse) == entry.original {
            summary.proved += 1;
        }
        published.insert(format!("{name}.dql"), copy);
        let same = *first.entry(entry.original.as_str()).or_insert(entry.number);
        let same = if same == entry.number {
            "-".to_owned()
        } else {
            label(same)
        };
        let (_, query) = split_prefix(source, &entry.original);
        let yes = |b| if b { "yes" } else { "no" };
        let _ = writeln!(
            manifest,
            "{name}\t{}\t{}\t{}\t{}\t{same}",
            source.name(),
            source_kinds(query, &vault),
            yes(dql::reads_this(query)),
            yes(dql::depends_on_order(query)),
        );
        inspect(
            &rules,
            entry.number,
            query,
            &reverse,
            &mut clear,
            &mut asked,
        );
    }
    summary.distinct = first.len();

    let vault_words: BTreeSet<String> = vault.names.iter().flat_map(|n| words(n)).collect();
    let mut review = String::from(
        "What stays in clear in the copies, besides DQL's own keywords, functions and file.*\n\
         attributes. Read every line. To replace a word or number, add `hide <it>` to\n\
         judgements.txt and run `export` again.\n\n",
    );
    for ((group, piece), numbers) in &clear {
        let places: Vec<String> = numbers.iter().map(|&n| label(n)).collect();
        let flag = if words(piece).iter().any(|w| vault_words.contains(w)) {
            "\tSHARES A WORD WITH A VAULT NAME"
        } else {
            ""
        };
        let _ = writeln!(review, "{group}\t{piece}\t{}{flag}", places.join(" "));
    }
    let wrong = map.placeholders.wrong_containments();
    if !asked.is_empty() || wrong > 0 {
        review.push_str("\nQuestions for you (tell the test engineer by number, without names):\n");
        for (number, question) in &asked {
            let _ = writeln!(review, "{}\t{question}", label(*number));
        }
        if wrong > 0 {
            let _ = writeln!(
                review,
                "{wrong} pairs of placeholders contain each other differently from their originals"
            );
        }
    }
    published.insert("manifest.tsv".to_owned(), manifest);
    published.insert("summary.txt".to_owned(), summary.text());
    empty(&out.join("copies"))?;
    for (name, content) in &published {
        write(&out.join("copies").join(name), content)?;
    }
    let mut private = String::new();
    for (title, list) in [
        ("Files that could not be read", &vault.unreadable),
        ("Linked folders, not read", &vault.linked),
        ("Files only in iCloud, not read", &vault.not_local),
    ] {
        if !list.is_empty() {
            let _ = writeln!(private, "\n{title} (private):\n  {}", list.join("\n  "));
        }
    }
    write(&out.join("review.txt"), &format!("{review}{private}"))?;
    map.published = published;
    map.review = review;
    let json = serde_json::to_string_pretty(&map).map_err(|e| e.to_string())?;
    write(&map_path, &json)?;

    if summary.proved != summary.blocks + summary.inline {
        return Err(format!(
            "the backwards proof failed: {} of {}. Do not publish; report the two numbers",
            summary.proved,
            summary.blocks + summary.inline
        ));
    }
    Ok(summary)
}

/// A vault name, or part of one, or a replaced original, found in a file that may
/// become public.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    /// The text. Private.
    pub name: String,
    /// The files that hold it.
    pub files: BTreeSet<String>,
    /// The whole words it was found in.
    pub found_in: BTreeSet<String>,
}

/// The result of a leak check.
#[derive(Debug)]
pub struct Checked {
    /// What is not yet judged.
    pub hits: Vec<Hit>,
    /// Set when the vault could not be read again.
    pub warning: Option<String>,
}

fn files_in(path: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !path.is_dir() {
        out.push(path.to_owned());
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(|e| io(path, e))? {
        files_in(&entry.map_err(|e| io(path, e))?.path(), out)?;
    }
    Ok(())
}

fn word_of(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Searches for every vault name, every word of one and every replaced original.
/// Texts of three characters or more are found inside longer words too.
fn leaks(map: &Map, judged: &Judgements, files: &[PathBuf]) -> Result<Checked> {
    // The names as they are now: a note may be newer than the export.
    let (now, warning) = match find::read(&map.vault) {
        Ok(vault) => (vault.names, None),
        Err(_) => (
            BTreeSet::new(),
            Some("the vault could not be read: names are those of the last export".to_owned()),
        ),
    };
    let mut terms = BTreeSet::new();
    for name in map.names.iter().chain(&now) {
        terms.insert(norm(name));
        terms.extend(words(name));
    }
    terms.extend(map.placeholders.forward.keys().map(|n| norm(n)));
    // A placeholder is not a finding, whatever it happens to contain.
    let mut ours: Vec<String> = map.placeholders.forward.values().map(|p| norm(p)).collect();
    ours.sort_by_key(|p| std::cmp::Reverse(p.len()));
    let mut texts = Vec::new();
    for path in files {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        // The tool's own counts and table hold its words and no vault text.
        if matches!(file.as_ref(), "manifest.tsv" | "summary.txt")
            && map.published.get(file.as_ref()) == Some(&read(path)?)
        {
            continue;
        }
        // The file's own name can carry one too.
        let mut text = norm(&format!("{file}\n{}", read(path)?));
        for placeholder in &ours {
            text = text.replace(placeholder, " ");
        }
        texts.push((file.into_owned(), text));
    }
    let mut hits = Vec::new();
    for name in terms {
        if name.is_empty() || judged.keep.contains(&name) {
            continue;
        }
        let short = name.chars().count() < 3;
        let mut hit = Hit {
            name,
            files: BTreeSet::new(),
            found_in: BTreeSet::new(),
        };
        for (file, text) in &texts {
            for (at, _) in text.match_indices(&hit.name) {
                let end = at + hit.name.len();
                let start = text[..at].rfind(|c| !word_of(c)).map_or(0, |i| {
                    i + text[i..].chars().next().map_or(1, char::len_utf8)
                });
                let stop = text[end..]
                    .find(|c| !word_of(c))
                    .map_or(text.len(), |i| end + i);
                // Short names count as whole words only, and `here` inside DQL's
                // own `where` is not a name.
                let inside = start != at || stop != end;
                if inside && (short || dql::is_own(&text[start..stop])) {
                    continue;
                }
                hit.files.insert(file.clone());
                hit.found_in.insert(text[start..stop].to_owned());
            }
        }
        if !hit.files.is_empty() {
            hits.push(hit);
        }
    }
    Ok(Checked { hits, warning })
}

/// The leak check over any file or folder: the SQ written from the copies, a
/// fixture, a commit message or pull request text saved to a file.
pub fn check(out: &Path, what: &Path) -> Result<Checked> {
    let out = private_folder(out)?;
    let mut files = Vec::new();
    files_in(what, &mut files)?;
    leaks(&load_map(&out)?, &Judgements::read(&out)?, &files)
}

/// What the second command did.
#[derive(Debug)]
pub enum Publish {
    /// Nothing copied: these are not yet judged.
    Hits(Checked),
    /// Nothing copied: the repository holds copies of queries that are gone.
    Retired(Vec<String>),
    /// Nothing copied: read the review, then pass this code.
    Review {
        /// What stays in clear.
        review: String,
        /// The code that stands for this review and these copies.
        code: String,
        /// Set when the vault could not be read again.
        warning: Option<String>,
    },
    /// The copies are in the repository; this many files.
    Done(usize),
}

/// FNV-1a: enough to notice that what was reviewed has changed.
fn code_of(published: &BTreeMap<String, String>, review: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let parts = published.iter().flat_map(|(n, c)| [n.as_str(), c.as_str()]);
    for part in parts.chain([review]) {
        for &b in part.as_bytes().iter().chain(&[0]) {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{:08x}", hash >> 32)
}

/// `q012` of `q012.dql` or `q012.sq`.
fn copy_number(name: &str) -> Option<&str> {
    let (stem, _) = name.split_once('.')?;
    let digits = stem.strip_prefix('q')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(stem)
}

/// The second command: the leak check, then the copies into
/// `<repo>/bench/compat/dataview/`. What is written comes from the private map,
/// and the staged copies must still be the same.
pub fn publish(out: &Path, repo: &Path, reviewed: Option<&str>) -> Result<Publish> {
    let out = private_folder(out)?;
    let compat = repo.join("bench/compat");
    if !compat.is_dir() {
        return Err(format!("{}: not the Serat repository", repo.display()));
    }
    let map = load_map(&out)?;
    let judged = Judgements::read(&out)?;
    if judged.hide != map.hidden {
        return Err("judgements.txt hides something new; run `export` again".into());
    }
    let copies = out.join("copies");
    let mut staged = Vec::new();
    files_in(&copies, &mut staged)?;
    for path in &staged {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !map.published.contains_key(name.as_ref()) {
            return Err(format!(
                "{}: not part of the export; remove it",
                path.display()
            ));
        }
    }
    for (name, content) in &map.published {
        if read(&copies.join(name))? != *content {
            return Err(format!(
                "{name} has changed since the export; run `export` again"
            ));
        }
    }
    let rules = Rules::new(&map);
    let reverse = map.placeholders.reverse();
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let name = format!("{}.dql", label(entry.number));
        let proved = map
            .published
            .get(&name)
            .is_some_and(|c| rules.original(entry.source, c, &reverse) == entry.original);
        if !proved {
            return Err(format!(
                "{name} does not give back its original; do not publish"
            ));
        }
    }

    let target = compat.join("dataview");
    let mut present = Vec::new();
    if target.is_dir() {
        files_in(&target, &mut present)?;
    }
    let retired: Vec<String> = present
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        // A copy, or a file written from it, of a query that is gone.
        .filter(|n| {
            copy_number(n).is_some_and(|q| !map.published.contains_key(&format!("{q}.dql")))
        })
        .collect();
    if !retired.is_empty() {
        return Ok(Publish::Retired(retired));
    }
    staged.extend(present);
    let checked = leaks(&map, &judged, &staged)?;
    if !checked.hits.is_empty() {
        return Ok(Publish::Hits(checked));
    }
    let code = code_of(&map.published, &map.review);
    if reviewed != Some(code.as_str()) {
        return Ok(Publish::Review {
            review: map.review,
            code,
            warning: checked.warning,
        });
    }
    fs::create_dir_all(&target).map_err(|e| io(&target, e))?;
    for (name, content) in &map.published {
        write(&target.join(name), content)?;
    }
    Ok(Publish::Done(map.published.len()))
}

/// Puts the real names back into an SQ file written from the copies, so the owner
/// can run it (protocol §2.1 item 6). The result is private.
pub fn unmap(out: &Path, file: &Path) -> Result<String> {
    let out = private_folder(out)?;
    let map = load_map(&out)?;
    let rules = Rules::new(&map);
    let reverse = map.placeholders.reverse();
    // SQ's own words are never a placeholder's original.
    Ok(rules.original(Source::Block, &read(file)?, &reverse))
}
