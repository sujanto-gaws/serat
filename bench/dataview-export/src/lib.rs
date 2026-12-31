//! The D2 export: the owner's Dataview queries, without note names or paths
//! (task #367; FR-STR-06, US-11, ADR-0022, C-03; p2-gate-protocol.md §1.1).
//! Runs on the owner's machine, reads the vault, makes no network request.

mod dql;
pub mod find;
mod placeholder;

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
}

fn io(what: &Path, e: impl std::fmt::Display) -> String {
    format!("{}: {e}", what.display())
}

fn write(path: &Path, text: &str) -> Result<()> {
    fs::write(path, text).map_err(|e| io(path, e))
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| io(path, e))
}

fn label(number: u32) -> String {
    format!("q{number:03}")
}

/// The form in which two texts are the same whatever their case or Unicode
/// normalisation.
fn norm(text: &str) -> String {
    text.to_lowercase().nfc().collect()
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

fn check_out_folder(vault: &Path, out: &Path) -> Result<PathBuf> {
    let vault = resolve(vault)?;
    let out = resolve(out)?;
    if out.starts_with(&vault) || vault.starts_with(&out) {
        return Err("the output folder must be outside the vault, and not contain it".into());
    }
    if out.ancestors().any(|a| a.join(".git").exists()) {
        return Err("the output folder is inside a git work tree; choose one outside".into());
    }
    Ok(out)
}

#[derive(Debug, Default)]
struct Judgements {
    keep: BTreeSet<String>,
    hide: BTreeSet<String>,
}

const JUDGEMENTS_HEADER: &str = "# One judgement a line, then run the command again.\n\
    #   keep WORD   WORD may be public: the leak check no longer stops on it\n\
    #   hide WORD   replace WORD, a field name or number that stands in clear\n\
    #               (then run `export` again)\n";

impl Judgements {
    fn read(out: &Path) -> Result<Self> {
        let path = out.join("judgements.txt");
        if !path.exists() {
            write(&path, JUDGEMENTS_HEADER)?;
        }
        let mut judged = Self::default();
        for line in read(&path)?.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split_once(' ') {
                Some(("keep", word)) => judged.keep.insert(norm(word.trim())),
                Some(("hide", word)) if !dql::is_keyword(word.trim()) => {
                    judged.hide.insert(norm(word.trim()))
                }
                _ => return Err(format!("judgements.txt: cannot use the line `{line}`")),
            };
        }
        Ok(judged)
    }
}

/// Whether the piece is replaced.
fn replaced(kind: Kind, piece: &str, judged: &Judgements, names: &BTreeSet<String>) -> bool {
    let hidden = || judged.hide.contains(&norm(piece));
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

fn substitute(source: Source, text: &str, map: &BTreeMap<&str, &str>) -> String {
    let (prefix, query) = split_prefix(source, text);
    let body = dql::rewrite(query, &mut |_, piece| {
        map.get(piece).map(|p| (*p).to_owned())
    });
    format!("{prefix}{body}")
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
    /// Notes that could not be read.
    pub unreadable: usize,
}

impl Summary {
    /// The text of `summary.txt`.
    pub fn text(&self) -> String {
        format!(
            "dataview blocks: {}\ninline DQL expressions: {}\n\
             dataviewjs blocks (not copied): {}\ninline JavaScript expressions (not copied): {}\n\
             different DQL texts: {}\nbackwards proof: {} of {}\n\
             dataview fence lines by plain text search: {}\nfiles that could not be read: {}\n",
            self.blocks,
            self.inline,
            self.js_blocks,
            self.js_inline,
            self.distinct,
            self.proved,
            self.blocks + self.inline,
            self.raw_fences,
            self.unreadable,
        )
    }
}

fn load_map(out: &Path) -> Result<Map> {
    let path = out.join("private/map.json");
    serde_json::from_str(&read(&path)?).map_err(|e| io(&path, e))
}

/// Keeps the number of every query already exported; a number is never reused.
fn number(map: &mut Map, vault: &Vault) {
    let mut old = std::mem::take(&mut map.entries);
    let mut next = old.iter().map(|e| e.number).max().unwrap_or(0);
    let mut live = Vec::new();
    for found in &vault.queries {
        let same = old.iter().position(|e| {
            e.source == found.source && e.path == found.path && e.original == found.text
                // JavaScript has no text kept, so its line tells two apart.
                && (found.source.is_dql() || e.line == found.line)
        });
        let number = match same {
            Some(at) => old.remove(at).number,
            None => {
                next += 1;
                next
            }
        };
        live.push(Entry {
            number,
            source: found.source,
            path: found.path.clone(),
            line: found.line,
            original: found.text.clone(),
            retired: false,
        });
    }
    for entry in &mut old {
        entry.retired = true;
    }
    live.append(&mut old);
    live.sort_by_key(|e| e.number);
    map.entries = live;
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

fn empty(folder: &Path) -> Result<()> {
    for entry in fs::read_dir(folder).map_err(|e| io(folder, e))? {
        let path = entry.map_err(|e| io(folder, e))?.path();
        fs::remove_file(&path).map_err(|e| io(&path, e))?;
    }
    Ok(())
}

/// The first command: reads the vault and writes originals, map, copies and the
/// review of what stays in clear to `out`.
pub fn export(vault_root: &Path, out: &Path) -> Result<Summary> {
    let out = check_out_folder(vault_root, out)?;
    let out = out.as_path();
    let map_path = out.join("private/map.json");
    let mut map = if map_path.exists() {
        load_map(out)?
    } else {
        if fs::read_dir(out).is_ok_and(|mut d| d.next().is_some()) {
            return Err("the output folder is not empty and holds no earlier export".into());
        }
        Map::default()
    };
    let vault = find::read(vault_root).map_err(|e| io(vault_root, e))?;
    for folder in ["private/originals", "copies"] {
        fs::create_dir_all(out.join(folder)).map_err(|e| io(out, e))?;
    }
    let judged = Judgements::read(out)?;
    number(&mut map, &vault);
    map.names.clone_from(&vault.names);
    let names: BTreeSet<String> = vault.names.iter().map(|n| norm(n)).collect();

    // First walk: what is to be replaced, and what a placeholder must not equal.
    let mut pieces = BTreeSet::new();
    let mut taken: BTreeSet<String> = vault.names.iter().map(|n| n.to_lowercase()).collect();
    taken.extend(dql::reserved().map(str::to_owned));
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let (_, query) = split_prefix(entry.source, &entry.original);
        dql::rewrite(query, &mut |kind, piece| {
            if replaced(kind, piece, &judged, &names) {
                pieces.insert((Class::from(kind), piece.to_owned()));
            } else {
                taken.insert(piece.to_lowercase());
            }
            None
        });
    }
    map.placeholders.assign(&pieces, &taken);

    // Second walk: the copies, and what stays in clear in them.
    let wanted: BTreeSet<&str> = pieces.iter().map(|(_, p)| p.as_str()).collect();
    let forward: BTreeMap<&str, &str> = map
        .placeholders
        .forward
        .iter()
        .filter(|(o, _)| wanted.contains(o.as_str()))
        .map(|(o, p)| (o.as_str(), p.as_str()))
        .collect();
    let reverse = map.placeholders.reverse();
    let mut clear: BTreeMap<(&str, String), BTreeSet<u32>> = BTreeMap::new();
    let mut summary = Summary {
        raw_fences: vault.raw_fences,
        unreadable: vault.unreadable.len(),
        ..Summary::default()
    };
    let mut manifest = String::from("number\tkind\tfrom\tthis\tsame-as\n");
    let mut first: BTreeMap<&str, u32> = BTreeMap::new();
    empty(&out.join("copies"))?;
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
            let _ = writeln!(manifest, "{name}\t{}\t-\t-\t-", source.name());
            continue;
        }
        write(
            &out.join(format!("private/originals/{name}.dql")),
            &entry.original,
        )?;
        let copy = substitute(source, &entry.original, &forward);
        write(&out.join(format!("copies/{name}.dql")), &copy)?;
        if substitute(source, &copy, &reverse) == entry.original {
            summary.proved += 1;
        }
        let same = *first.entry(entry.original.as_str()).or_insert(entry.number);
        let same = if same == entry.number {
            "-".to_owned()
        } else {
            label(same)
        };
        let (_, query) = split_prefix(source, &entry.original);
        let _ = writeln!(
            manifest,
            "{name}\t{}\t{}\t{}\t{same}",
            source.name(),
            source_kinds(query, &vault),
            if dql::reads_this(query) { "yes" } else { "no" },
        );
        dql::rewrite(query, &mut |kind, piece| {
            if !replaced(kind, piece, &judged, &names) {
                let group = match kind {
                    Kind::Word => "word",
                    Kind::Number => "number or date",
                    _ => "string",
                };
                clear
                    .entry((group, piece.to_owned()))
                    .or_default()
                    .insert(entry.number);
            }
            None
        });
    }
    summary.distinct = first.len();

    let mut review = String::from(
        "What stays in clear in the copies, besides DQL's own keywords, functions and file.*\n\
         attributes. Read every line. To replace one, add `hide <it>` to judgements.txt.\n\n",
    );
    for ((group, piece), numbers) in &clear {
        let places: Vec<String> = numbers.iter().map(|&n| label(n)).collect();
        let _ = writeln!(review, "{group}\t{piece}\t{}", places.join(" "));
    }
    let lost = map.placeholders.lost_containments();
    if lost > 0 {
        let _ = writeln!(
            review,
            "\nWARNING: {lost} cases where one original contains another and the placeholders\n\
             do not. Tell the test engineer the number."
        );
    }
    if !vault.unreadable.is_empty() {
        let _ = writeln!(review, "\nFiles that could not be read (private):");
        for path in &vault.unreadable {
            let _ = writeln!(review, "  {path}");
        }
    }
    write(&out.join("review.txt"), &review)?;
    write(&out.join("copies/manifest.tsv"), &manifest)?;
    write(&out.join("copies/summary.txt"), &summary.text())?;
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

/// Whether `name` stands in `text` as a word of its own. Both are normalised.
fn stands_in(text: &str, name: &str) -> bool {
    let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
    text.match_indices(name).any(|(at, _)| {
        edge(text[..at].chars().next_back()) && edge(text[at + name.len()..].chars().next())
    })
}

/// A vault name or replaced original found in a file that may become public.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    /// The text. Private.
    pub name: String,
    /// The files that hold it.
    pub files: Vec<String>,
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

/// Searches for every vault name and every original in the private map.
fn leaks(map: &Map, judged: &Judgements, files: &[PathBuf]) -> Result<Vec<Hit>> {
    let mut texts = Vec::new();
    for path in files {
        let bytes = fs::read(path).map_err(|e| io(path, e))?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        // The file's own name can carry one too.
        let text = format!("{file}\n{}", String::from_utf8_lossy(&bytes));
        texts.push((file.into_owned(), norm(&text)));
    }
    let names: BTreeSet<String> = map
        .names
        .iter()
        .chain(map.placeholders.forward.keys())
        .map(|n| norm(n))
        .collect();
    Ok(names
        .into_iter()
        .filter(|n| !n.is_empty() && !judged.keep.contains(n))
        .filter_map(|name| {
            let files: Vec<String> = texts
                .iter()
                .filter(|(_, text)| stands_in(text, &name))
                .map(|(file, _)| file.clone())
                .collect();
            (!files.is_empty()).then_some(Hit { name, files })
        })
        .collect())
}

/// The leak check over any file or folder: the SQ written from the copies, a
/// fixture, a commit message or pull request text saved to a file.
pub fn check(out: &Path, what: &Path) -> Result<Vec<Hit>> {
    let mut files = Vec::new();
    files_in(what, &mut files)?;
    leaks(&load_map(out)?, &Judgements::read(out)?, &files)
}

/// What the second command did.
#[derive(Debug)]
pub enum Publish {
    /// Nothing copied: these are not yet judged.
    Hits(Vec<Hit>),
    /// Nothing copied: read the review, then pass this code.
    Review {
        /// The text of `review.txt`.
        review: String,
        /// The code that stands for the copies as they are now.
        code: String,
    },
    /// The copies are in the repository; this many files.
    Done(usize),
}

/// FNV-1a: enough to notice that the copies changed after they were reviewed.
fn code_of(files: &[PathBuf], review: &str) -> Result<String> {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(review.as_bytes());
    for path in files {
        feed(&fs::read(path).map_err(|e| io(path, e))?);
    }
    Ok(format!("{:08x}", hash >> 32))
}

/// The second command: the leak check, then the copies into
/// `<repo>/bench/compat/dataview/`.
pub fn publish(out: &Path, repo: &Path, reviewed: Option<&str>) -> Result<Publish> {
    let compat = repo.join("bench/compat");
    if !compat.is_dir() {
        return Err(format!("{}: not the Serat repository", repo.display()));
    }
    let map = load_map(out)?;
    let judged = Judgements::read(out)?;
    let mut staged = Vec::new();
    files_in(&out.join("copies"), &mut staged)?;
    staged.sort();

    // The copies must still be the ones that were proved.
    let reverse = map.placeholders.reverse();
    for entry in map
        .entries
        .iter()
        .filter(|e| !e.retired && e.source.is_dql())
    {
        let copy = read(&out.join(format!("copies/{}.dql", label(entry.number))))?;
        if substitute(entry.source, &copy, &reverse) != entry.original {
            return Err(format!(
                "{} no longer gives back its original; run `export` again",
                label(entry.number)
            ));
        }
    }

    let target = compat.join("dataview");
    let mut checked = staged.clone();
    if target.is_dir() {
        files_in(&target, &mut checked)?;
    }
    let hits = leaks(&map, &judged, &checked)?;
    if !hits.is_empty() {
        return Ok(Publish::Hits(hits));
    }
    let review = read(&out.join("review.txt"))?;
    let code = code_of(&staged, &review)?;
    if reviewed != Some(code.as_str()) {
        return Ok(Publish::Review { review, code });
    }
    fs::create_dir_all(&target).map_err(|e| io(&target, e))?;
    for path in &staged {
        let Some(name) = path.file_name() else {
            continue;
        };
        fs::copy(path, target.join(name)).map_err(|e| io(path, e))?;
    }
    Ok(Publish::Done(staged.len()))
}

/// Puts the real names back into an SQ file written from the copies, so the owner
/// can run it (protocol §2.1 item 6). The result is private.
pub fn unmap(out: &Path, file: &Path) -> Result<String> {
    let map = load_map(out)?;
    let judged = Judgements::read(out)?;
    let reverse = map.placeholders.reverse();
    Ok(dql::rewrite(&read(file)?, &mut |kind, piece| {
        let original = reverse.get(piece)?;
        // A word or number of SQ's own can look like a short placeholder.
        let own = matches!(kind, Kind::Word | Kind::Number);
        (!own || judged.hide.contains(&norm(original))).then(|| (*original).to_owned())
    }))
}
