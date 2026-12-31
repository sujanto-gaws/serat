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
use placeholder::{Class, Placeholders, word_matches};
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
/// in an Obsidian vault, whether by the path as typed or the one it leads to, and
/// with no link inside it.
fn private_folder(out: &Path) -> Result<PathBuf> {
    let real = resolve(out)?;
    let typed = std::path::absolute(out).map_err(|e| io(out, e))?;
    for path in [&typed, &real] {
        if path.ancestors().any(|a| a.join(".git").exists()) {
            return Err("the private folder is inside a git work tree; use one outside".into());
        }
        if path.ancestors().any(|a| a.join(".obsidian").exists()) {
            return Err("the private folder is inside an Obsidian vault; use one outside".into());
        }
    }
    for part in [
        "private",
        "private/originals",
        "private/map.json",
        "copies",
        "judgements.txt",
        "review.txt",
    ] {
        let path = real.join(part);
        if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            return Err(format!(
                "{}: a link inside the private folder. Remove the link itself, not the files it \
                 leads to",
                path.display()
            ));
        }
    }
    Ok(real)
}

fn check_out_folder(vault: &Path, out: &Path) -> Result<(PathBuf, PathBuf)> {
    let typed = |p: &Path| std::path::absolute(p).map_err(|e| io(p, e));
    let linked_from_vault = typed(out)?.starts_with(typed(vault)?);
    let vault = resolve(vault)?;
    let out = private_folder(out)?;
    if linked_from_vault || out.starts_with(&vault) || vault.starts_with(&out) {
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
                Some(("keep", word)) => judged.keep.insert(text::fold(word)),
                Some(("hide", word)) if !dql::is_keyword(word.trim()) => {
                    judged.hide.insert(text::fold(word))
                }
                _ => return Err(format!("judgements.txt: cannot use the line `{line}`")),
            };
        }
        Ok(judged)
    }
}

/// Whether the piece is replaced.
fn replaced(kind: Kind, piece: &str, hide: &BTreeSet<String>, names: &BTreeSet<String>) -> bool {
    let hidden = || forms(piece).iter().any(|form| hide.contains(form));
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

    fn copy(&self, source: Source, original: &str, placeholders: &Placeholders) -> String {
        let (prefix, query) = split_prefix(source, original);
        let body = dql::rewrite(query, &mut |kind, piece, _| {
            let map = match kind {
                Kind::Comment => &placeholders.comments,
                _ => &placeholders.forward,
            };
            map.get(piece)
                .filter(|_| self.replaced(kind, piece))
                .cloned()
        });
        format!("{prefix}{body}")
    }

    /// The original of `copy`: a word of the query's own that only looks like a
    /// placeholder stays.
    fn original(&self, source: Source, copy: &str, reverse: &Reverse<'_>) -> String {
        let (prefix, query) = split_prefix(source, copy);
        let body = dql::rewrite(query, &mut |kind, piece, _| {
            let map = match kind {
                Kind::Comment => &reverse.comments,
                _ => &reverse.forward,
            };
            map.get(piece)
                .filter(|original| self.replaced(kind, original))
                .map(|o| (*o).to_owned())
        });
        format!("{prefix}{body}")
    }
}

/// Placeholder to original.
struct Reverse<'a> {
    forward: BTreeMap<&'a str, &'a str>,
    comments: BTreeMap<&'a str, &'a str>,
}

impl<'a> Reverse<'a> {
    fn new(placeholders: &'a Placeholders) -> Self {
        Self {
            forward: Placeholders::reverse(&placeholders.forward),
            comments: Placeholders::reverse(&placeholders.comments),
        }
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
    // Composed first: a separate accent is not a letter and would split the word.
    for c in text.nfc() {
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
        // The letters as written: the caller folds them.
        .map(|w| w.to_lowercase())
        .filter(|w| w.chars().count() >= if w.is_ascii() { 3 } else { 2 })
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
    dql::rewrite(query, &mut |kind, piece, _| {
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

/// Whether the copies cannot show what a search for `part` does: it matches
/// inside a word or in another case, or a placeholder lost the match.
fn partial(part: &str, placeholders: &Placeholders, names: &BTreeSet<String>) -> bool {
    let shown = placeholders.forward.get(part);
    let lost_mark = !part.is_ascii() && shown.is_some_and(|p| !p.contains('é'));
    let needle = norm(part);
    lost_mark
        || names
            .iter()
            .chain(placeholders.forward.keys())
            .filter(|text| norm(text) != needle && norm(text).contains(&needle))
            .any(|text| {
                word_matches(text, part).is_empty()
                    || placeholders
                        .forward
                        .get(text)
                        .is_some_and(|p| !shown.is_some_and(|s| p.contains(s.as_str())))
            })
}

/// Every pair of placeholders where the copies show that one text holds another,
/// with the queries that hold the longer one.
fn held_in(map: &Map, rules: &Rules) -> BTreeMap<(String, String), BTreeSet<u32>> {
    let forward = &map.placeholders.forward;
    let mut held: BTreeMap<(String, String), BTreeSet<u32>> = BTreeMap::new();
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let (_, query) = split_prefix(entry.source, &entry.original);
        dql::rewrite(query, &mut |kind, piece, _| {
            let shown = forward.get(piece).filter(|_| rules.replaced(kind, piece));
            if let Some(shown) = shown {
                for (other, inner) in forward {
                    if other != piece && inner != shown && shown.contains(inner.as_str()) {
                        held.entry((inner.clone(), shown.clone()))
                            .or_default()
                            .insert(entry.number);
                    }
                }
            }
            None
        });
    }
    held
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
    let mut args = BTreeSet::new();
    let mut together = BTreeSet::new();
    let mut taken: Vec<String> = vault.names.iter().cloned().collect();
    let mut hideable = BTreeSet::new();
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let (_, query) = split_prefix(entry.source, &entry.original);
        let (mut here, mut searched) = (Vec::new(), Vec::new());
        dql::rewrite(query, &mut |kind, piece, arg| {
            if matches!(kind, Kind::Word | Kind::Number | Kind::Literal) {
                hideable.extend(forms(piece));
            }
            if rules.replaced(kind, piece) {
                pieces.insert((Class::from(kind), piece.to_owned()));
                here.push(piece.to_owned());
                if arg {
                    args.insert(piece.to_owned());
                    searched.push(piece.to_owned());
                }
            }
            taken.push(piece.to_owned());
            None
        });
        for part in &searched {
            together.extend(here.iter().map(|text| (part.clone(), text.clone())));
        }
    }
    if let Some(word) = judged.hide.iter().find(|w| !hideable.contains(*w)) {
        return Err(format!(
            "judgements.txt: `hide {word}` matches no word, number or string that stands in \
             clear. Name the whole word as review.txt or the leak check shows it, or remove the line"
        ));
    }
    map.placeholders
        .assign(&pieces, &args, &together, &taken.join("\n").to_lowercase())?;

    // Second walk: the copies, and what stays in clear in them.
    let reverse = Reverse::new(&map.placeholders);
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
    let mut manifest =
        String::from("number\tkind\tfrom\tthis\tname-order\tpartial-match\tsame-as\n");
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
            let _ = writeln!(manifest, "{name}\t{}\t-\t-\t-\t-\t-", source.name());
            continue;
        }
        write(
            &out.join(format!("private/originals/{name}.dql")),
            &entry.original,
        )?;
        let copy = rules.copy(source, &entry.original, &map.placeholders);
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
        let mut searched = BTreeSet::new();
        dql::rewrite(query, &mut |kind, piece, arg| {
            if arg && rules.replaced(kind, piece) {
                searched.insert(piece.to_owned());
            }
            None
        });
        let cannot_show = searched
            .iter()
            .any(|part| partial(part, &map.placeholders, &vault.names));
        if cannot_show {
            asked.insert((
                entry.number,
                "a searched text also matches inside a word or in another case, which the copy cannot show",
            ));
        }
        let _ = writeln!(
            manifest,
            "{name}\t{}\t{}\t{}\t{}\t{}\t{same}",
            source.name(),
            source_kinds(query, &vault),
            yes(dql::reads_this(query)),
            yes(dql::depends_on_order(query)),
            yes(cannot_show),
        );
        inspect(
            &rules,
            entry.number,
            query,
            &reverse.forward,
            &mut clear,
            &mut asked,
        );
    }
    summary.distinct = first.len();

    let vault_words: BTreeSet<String> = vault
        .names
        .iter()
        .flat_map(|n| words(n))
        .map(|w| text::fold(&w))
        .collect();
    let mut review = String::from(
        "What stays in clear in the copies, besides DQL's own keywords, functions and file.*\n\
         attributes, file extensions, an inline prefix of your own, and the operators, classes\n\
         and counts of regular expressions. Read every line. To replace a word or number, add `hide <it>` to\n\
         judgements.txt and run `export` again.\n\n",
    );
    for ((group, piece), numbers) in &clear {
        let places: Vec<String> = numbers.iter().map(|&n| label(n)).collect();
        let flag = if words(piece)
            .iter()
            .any(|w| vault_words.contains(&text::fold(w)))
        {
            "\tSHARES A WORD WITH A VAULT NAME"
        } else {
            ""
        };
        let _ = writeln!(review, "{group}\t{piece}\t{}{flag}", places.join(" "));
    }
    let held = held_in(&map, &rules);
    if !held.is_empty() {
        review.push_str(
            "\nOne placeholder stands inside another, which shows that one text holds the other.\n\
             May that be public? If not, tell the test engineer the query numbers only.\n",
        );
        for ((part, text), numbers) in &held {
            let places: Vec<String> = numbers.iter().map(|&n| label(n)).collect();
            let _ = writeln!(review, "{part}\tin\t{text}\t{}", places.join(" "));
        }
    }
    if !asked.is_empty() {
        review.push_str("\nQuestions for you (tell the test engineer by number, without names):\n");
        for (number, question) in &asked {
            let _ = writeln!(review, "{}\t{question}", label(*number));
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

/// Every file under `path`, each with its path as seen from `name`.
fn files_in(path: &Path, name: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    if !path.is_dir() {
        out.push((name.to_owned(), path.to_owned()));
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(|e| io(path, e))? {
        let entry = entry.map_err(|e| io(path, e))?;
        let child = entry.file_name().to_string_lossy().into_owned();
        let child = if name.is_empty() {
            child
        } else {
            format!("{name}/{child}")
        };
        files_in(&entry.path(), &child, out)?;
    }
    Ok(())
}

fn word_of(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// The names of the vault as it is now, and why they may not be all of them.
fn names_now(map: &Map) -> (BTreeSet<String>, Option<String>) {
    let now = find::read(&map.vault).map(|v| v.names).unwrap_or_default();
    let kept = map.names.iter().filter(|n| now.contains(*n)).count();
    let warning = (now.is_empty() || kept * 2 < map.names.len()).then(|| {
        "the vault is not where it was, or has lost most of its names: newer names are not \
         searched for. Run `export` again on the vault"
            .to_owned()
    });
    (now, warning)
}

/// A text as the check compares it: without accents, and with `ä ö ü å` written
/// out as `ae oe ue aa`. Searching both forms of a name in both forms of a text
/// finds either spelling from the other.
fn forms(text: &str) -> [String; 2] {
    [text::fold(text), text::fold(&text::spelt(text))]
}

/// The names searched for, those that share a spelling in one group, so that they
/// are one finding.
#[derive(Default)]
struct Spellings {
    group_of: BTreeMap<String, usize>,
    groups: BTreeMap<usize, BTreeSet<String>>,
    next: usize,
}

impl Spellings {
    fn add(&mut self, forms: [String; 2]) {
        let mut all = BTreeSet::from(forms);
        let old: BTreeSet<usize> = all
            .iter()
            .filter_map(|form| self.group_of.get(form).copied())
            .collect();
        for group in old {
            all.extend(self.groups.remove(&group).unwrap_or_default());
        }
        self.next += 1;
        for form in &all {
            self.group_of.insert(form.clone(), self.next);
        }
        self.groups.insert(self.next, all);
    }
}

/// Searches for every vault name, every word of one and every replaced original,
/// in the files and in their paths. Texts of three characters or more, and any
/// text that is not ASCII, are found inside longer words too.
fn leaks(map: &Map, judged: &Judgements, files: &[(String, PathBuf)]) -> Result<Checked> {
    // The names as they are now: a note may be newer than the export.
    let (now, warning) = names_now(map);
    // `keep` is applied to each name by itself, before names that share a spelling
    // are grouped: it must not silence another name through the group.
    let mut terms = Spellings::default();
    let mut add = |name: &str| {
        let forms = forms(name);
        if !forms.iter().any(|form| judged.keep.contains(form)) {
            terms.add(forms);
        }
    };
    for name in map.names.iter().chain(&now) {
        add(name);
        for word in words(name) {
            add(&word);
        }
    }
    let originals = map.placeholders.forward.keys();
    for original in originals.chain(map.placeholders.comments.keys()) {
        add(original);
    }
    // A placeholder is not a finding, whatever it happens to contain.
    let mut ours: Vec<String> = map
        .placeholders
        .forward
        .values()
        .chain(map.placeholders.comments.values())
        .map(|p| text::fold(p))
        .collect();
    ours.sort_by_key(|p| std::cmp::Reverse(p.len()));
    let mut texts = Vec::new();
    for (name, path) in files {
        let content = read(path)?;
        // The tool's own counts and table hold its words and no vault text.
        if matches!(
            name.rsplit('/').next(),
            Some("manifest.tsv" | "summary.txt")
        ) && map.published.values().any(|own| *own == content)
        {
            continue;
        }
        let all = format!("{name}\n{content}");
        let decoded = text::unescape(&all);
        let mut folded = [forms(&all), forms(&decoded)].concat().join("\n");
        for placeholder in &ours {
            folded = folded.replace(placeholder, " ");
        }
        texts.push((name.clone(), folded));
    }
    let mut hits = Vec::new();
    for spellings in terms.groups.into_values() {
        let mut hit = Hit {
            name: String::new(),
            files: BTreeSet::new(),
            found_in: BTreeSet::new(),
        };
        for name in spellings.iter().filter(|name| !name.is_empty()) {
            // In scripts written without spaces a short name stands among letters.
            let short = name.chars().count() < 3 && name.is_ascii();
            for (file, content) in &texts {
                for (at, _) in content.match_indices(name.as_str()) {
                    let end = at + name.len();
                    let start = content[..at].rfind(|c| !word_of(c)).map_or(0, |i| {
                        i + content[i..].chars().next().map_or(1, char::len_utf8)
                    });
                    let stop = content[end..]
                        .find(|c| !word_of(c))
                        .map_or(content.len(), |i| end + i);
                    // Short names count as whole words only, and `here` inside
                    // DQL's own `where` is not a name.
                    let inside = start != at || stop != end;
                    if inside && (short || dql::is_own(&content[start..stop])) {
                        continue;
                    }
                    // Shown in the shortest spelling found: the plain one.
                    if hit.name.is_empty() || name.len() < hit.name.len() {
                        hit.name.clone_from(name);
                    }
                    hit.files.insert(file.clone());
                    hit.found_in.insert(content[start..stop].to_owned());
                }
            }
        }
        if !hit.files.is_empty() {
            hits.push(hit);
        }
    }
    hits.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Checked { hits, warning })
}

/// The leak check over any file or folder: the SQ written from the copies, a
/// fixture, a commit message or pull request text saved to a file.
pub fn check(out: &Path, what: &Path) -> Result<Checked> {
    let out = private_folder(out)?;
    let mut files = Vec::new();
    // The folders above `what` are the owner's and are not searched.
    let name = what.file_name().unwrap_or_default().to_string_lossy();
    files_in(what, &name, &mut files)?;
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
    files_in(&copies, "", &mut staged)?;
    for (name, path) in &staged {
        if !map.published.contains_key(name) {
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
    let reverse = Reverse::new(&map.placeholders);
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
        files_in(&target, "dataview", &mut present)?;
    }
    let retired: Vec<String> = present
        .iter()
        .filter_map(|(_, p)| p.file_name())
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
    let reverse = Reverse::new(&map.placeholders);
    // SQ's own words are never a placeholder's original.
    Ok(rules.original(Source::Block, &read(file)?, &reverse))
}
