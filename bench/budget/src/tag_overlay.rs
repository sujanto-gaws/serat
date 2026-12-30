//! A second variant of the 20k vault for tag and unresolved-link queries (task #347;
//! NFR-PRF-05, NFR-MNT-01, NFR-MNT-02, FR-STR-06; ADR-0019, C-06).
//!
//! The canonical vault has frontmatter tags only, no `#tag` in a body and no link
//! without a target, so a tag query never reads a tag row of `links`. This overlay
//! adds both as the rebuild reads each note. No file is written, so the canonical vault
//! and its digest do not change, and the added text goes through the real parser and
//! index writer.
//!
//! What is added to a Markdown note outside `_types/`, from a generator seeded by the
//! vault seed and the note's path alone:
//!
//! * **Inline tags.** Half the notes have them, 1 to 12 each (mean about 3.5), so
//!   under two a note over the vault. Names are drawn with a long tail from
//!   [`VOCABULARY`] names: the frontmatter tags of the vault first (`permanent` the
//!   commonest), then `x-n`, `topic/x-n` and `project/x/y-n`. One occurrence in five
//!   repeats a tag the note already has, one in twenty is capitalised, and about one
//!   in four sits on an existing task line.
//! * **Unresolved links.** In four notes of five, as many again, over [`GHOSTS`] names
//!   with a long tail, none of which is a file.
//!
//! The densities above are a judgement about a tagged, part-written vault, not a
//! survey. On top of them are the planted cases of ADR-0022 Amendment 5 ("Before
//! merge"), which are a stress and not a likeness:
//!
//! * `#hot` in 55 % of notes (one in ten of those writes it twice), `#seldom` in about
//!   500 notes, and no `#absent` anywhere.
//! * The edges of the subtag range: `hot/sub`, `hot/sub/x`, `hot-x`, `hotel`, `hot0`,
//!   and `#Hot` beside `#hot`.
//! * `hot` added to one in ten frontmatter `tags` lists.
//! * Not tags: `[[hot]]` and `[[hot/sub]]` (unresolved here; the resolved `[[hot]]`
//!   is in `tests/lowering_diff.rs`), and `#hot` in code.
//! * Two added notes under `overlay/`, with 50 and with 200 inline tags.
//!
//! Sidecars are notes, so they get all of the above.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use serat_core::{
    ContentHash, LoadedNote, NoteKind, NoteMeta, NoteSource, SourceEntry, VaultError, VaultPath,
};
use serat_parse::CommonMarkParser;
use vaultgen::hash::{Sha256, hex};
use vaultgen::plan::slug;
use vaultgen::rng::{Rng, Zipf, stream_seed};
use vaultgen::words::{DOMAIN_NOUNS, MODIFIERS, TAGS};

/// Distinct inline tag names.
pub const VOCABULARY: usize = 600;
/// Distinct names of notes that do not exist.
pub const GHOSTS: usize = 8_000;
/// The stream of this overlay, apart from vaultgen's own.
const STREAM: u64 = 347;
/// The added notes and how many inline tags each has.
const ADDED: [(&str, usize); 2] = [("overlay/fifty.md", 50), ("overlay/two-hundred.md", 200)];
/// Tags that begin like `hot`, inside its subtag range and outside it.
const NEAR_HOT: [&str; 5] = ["hot/sub", "hot/sub/x", "hot-x", "hotel", "hot0"];

/// [`Overlaid::digest`] after a rebuild of the 20k vault. A change to the overlay
/// changes it, and every figure taken on the variant with it (NFR-MNT-02).
pub const DIGEST_20K: &str = "04530e36ca5d988e4c4a40fbfda6f2b976524eb58f506cd691544686d3cb3337";

/// The tag name at `rank`, commonest first.
fn tag_name(rank: usize) -> String {
    let head =
        std::iter::once("permanent").chain(TAGS.iter().copied().filter(|t| *t != "permanent"));
    if let Some(tag) = head.clone().nth(rank) {
        return tag.to_owned();
    }
    let noun = slug(DOMAIN_NOUNS[rank % DOMAIN_NOUNS.len()]);
    match rank % 3 {
        0 => format!("{noun}-{rank}"),
        1 => format!("topic/{noun}-{rank}"),
        _ => {
            let area = slug(MODIFIERS[rank % MODIFIERS.len()]);
            format!("project/{area}/{noun}-{rank}")
        }
    }
}

/// How many a note that has any gets: 1 to 12.
fn how_many(rng: &mut Rng) -> usize {
    let mut n = 1;
    while n < 12 && rng.chance(0.72) {
        n += 1;
    }
    n
}

/// A line that is a task, without its ending.
fn is_task(line: &str) -> bool {
    line.starts_with("- [ ] ") || line.starts_with("- [x] ")
}

struct Draws {
    tags: Zipf,
    ghosts: Zipf,
}

impl Draws {
    fn new() -> Draws {
        Draws {
            tags: Zipf::new(VOCABULARY, 1.2, 2.0),
            ghosts: Zipf::new(GHOSTS, 1.0, 10.0),
        }
    }

    /// The bytes of the note at `path` with the overlay added.
    fn apply(&self, path: &str, bytes: &[u8]) -> Vec<u8> {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return bytes.to_vec();
        };
        let digest = Sha256::digest(path.as_bytes());
        let ordinal = digest
            .iter()
            .take(8)
            .fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let mut rng = Rng::new(stream_seed(vaultgen::DEFAULT_SEED, STREAM, ordinal));
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
        let tasks: Vec<usize> = (0..lines.len()).filter(|&i| is_task(&lines[i])).collect();

        // The tags to write, and the chance that each goes on a task line.
        let mut written: Vec<(String, f64)> = Vec::new();
        if rng.chance(0.5) {
            let mut held: Vec<String> = Vec::new();
            for _ in 0..how_many(&mut rng) {
                let mut tag = if !held.is_empty() && rng.chance(0.2) {
                    held[rng.below(held.len() as u64) as usize].clone()
                } else {
                    let tag = tag_name(self.tags.sample(&mut rng));
                    held.push(tag.clone());
                    tag
                };
                if rng.chance(0.05) {
                    tag[..1].make_ascii_uppercase();
                }
                // Two in five of the draws in a note that has tasks.
                written.push((tag, 0.4));
            }
        }
        if rng.chance(0.55) {
            written.push(("hot".to_owned(), 0.2));
            if rng.chance(0.1) {
                written.push(("hot".to_owned(), 0.2));
            }
        }
        if rng.chance(0.025) {
            written.push(("seldom".to_owned(), 0.2));
        }
        for tag in NEAR_HOT {
            if rng.chance(0.01) {
                written.push((tag.to_owned(), 0.2));
            }
        }
        if rng.chance(0.02) {
            written.push(("Hot".to_owned(), 0.0));
            written.push(("hot".to_owned(), 0.0));
        }

        let mut prose: Vec<String> = Vec::new();
        for (tag, on_task) in written {
            if !tasks.is_empty() && rng.chance(on_task) {
                let line = &mut lines[tasks[rng.below(tasks.len() as u64) as usize]];
                let at = line.trim_end_matches(['\r', '\n']).len();
                line.insert_str(at, &format!(" #{tag}"));
            } else {
                prose.push(format!("#{tag}"));
            }
        }
        if rng.chance(0.1) {
            add_to_frontmatter(&mut lines, "hot", eol);
        }

        let mut links: Vec<String> = Vec::new();
        if rng.chance(0.8) {
            for _ in 0..how_many(&mut rng) {
                links.push(format!("[[Unwritten {}]]", self.ghosts.sample(&mut rng)));
            }
        }
        for link in ["[[hot]]", "[[hot/sub]]"] {
            if rng.chance(0.03) {
                links.push(link.to_owned());
            }
        }

        let mut out = lines.concat();
        let mut add = |line: String| {
            if !out.ends_with('\n') {
                out.push_str(eol);
            }
            out.push_str(eol);
            out.push_str(&line);
            out.push_str(eol);
        };
        if !prose.is_empty() {
            add(format!("Filed under {}", prose.join(" ")));
        }
        if !links.is_empty() {
            add(format!("Still to write: {}", links.join(" ")));
        }
        if rng.chance(0.05) {
            add(format!(
                "Write `#hot` for it.{eol}{eol}```{eol}#hot{eol}```"
            ));
        }
        out.into_bytes()
    }
}

/// Append `tag` to the frontmatter's `tags` list, in either of the vault's two shapes.
fn add_to_frontmatter(lines: &mut Vec<String>, tag: &str, eol: &str) {
    let opens = lines
        .first()
        .is_some_and(|l| l.trim_start_matches('\u{feff}').trim_end() == "---");
    if !opens {
        return;
    }
    for at in 1..lines.len() {
        let line = lines[at].trim_end();
        if line == "---" {
            return;
        }
        if line == "tags:" {
            lines.insert(at + 1, format!("  - {tag}{eol}"));
            return;
        }
        if line.starts_with("tags: [") && line.ends_with(']') {
            let close = line.len() - 1;
            lines[at].insert_str(close, &format!(", {tag}"));
            return;
        }
    }
}

/// The bytes of an added note with `tags` inline tags.
fn added_note(tags: usize) -> Vec<u8> {
    let names: Vec<String> = (0..tags)
        .map(|rank| format!("#{}", tag_name(rank)))
        .collect();
    format!("# {tags} tags\n\n{}\n", names.join(" ")).into_bytes()
}

/// A vault read with the overlay applied.
pub struct Overlaid<'a> {
    inner: &'a dyn NoteSource,
    draws: Draws,
    /// What each Markdown note read as, by path.
    read: Mutex<BTreeMap<String, [u8; 32]>>,
}

impl std::fmt::Debug for Overlaid<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overlaid").finish_non_exhaustive()
    }
}

impl<'a> Overlaid<'a> {
    /// The overlay over `inner`.
    #[must_use]
    pub fn new(inner: &'a dyn NoteSource) -> Overlaid<'a> {
        Overlaid {
            inner,
            draws: Draws::new(),
            read: Mutex::new(BTreeMap::new()),
        }
    }

    /// SHA-256 over every Markdown note read so far, path and content, in path order.
    #[must_use]
    pub fn digest(&self) -> String {
        let mut all = Sha256::new();
        for (path, hash) in self.read.lock().expect("not poisoned").iter() {
            all.update(path.as_bytes());
            all.update(b"\0");
            all.update(hash);
            all.update(b"\n");
        }
        hex(&all.finish())
    }
}

impl NoteSource for Overlaid<'_> {
    fn entries(&self) -> Result<Vec<SourceEntry>, VaultError> {
        let mut entries = self.inner.entries()?;
        for (path, tags) in ADDED {
            entries.push(SourceEntry {
                path: VaultPath::new(path)?,
                kind: NoteKind::Note,
                size: added_note(tags).len() as u64,
                mtime_ms: 0,
                local: None,
            });
        }
        Ok(entries)
    }

    fn load(&self, path: &VaultPath) -> Result<LoadedNote, VaultError> {
        let added = ADDED.iter().find(|(p, _)| *p == path.as_str());
        let mut note = match added {
            Some((_, tags)) => {
                let bytes = added_note(*tags);
                LoadedNote {
                    meta: NoteMeta {
                        path: path.clone(),
                        hash: ContentHash::from_bytes(*blake3::hash(&bytes).as_bytes()),
                        kind: NoteKind::Note,
                        size: bytes.len() as u64,
                        mtime_ms: 0,
                    },
                    bytes,
                }
            }
            None => self.inner.load(path)?,
        };
        if note.meta.kind != NoteKind::Note {
            return Ok(note);
        }
        if added.is_none() && !path.as_str().starts_with("_types/") {
            note.bytes = self.draws.apply(path.as_str(), &note.bytes);
            note.meta.size = note.bytes.len() as u64;
            note.meta.hash = ContentHash::from_bytes(*blake3::hash(&note.bytes).as_bytes());
        }
        self.read
            .lock()
            .expect("not poisoned")
            .insert(path.as_str().to_owned(), Sha256::digest(&note.bytes));
        Ok(note)
    }
}

/// Index the 20k vault at `vault` with the overlay into `index`, and check that the
/// variant is the pinned one.
///
/// # Errors
///
/// A vault or index failure, or a digest that is not [`DIGEST_20K`].
pub fn rebuild_20k(vault: &Path, index: &Path) -> Result<(), String> {
    let source = serat_vault::Vault::open(vault).map_err(|e| e.to_string())?;
    let overlaid = Overlaid::new(&source);
    serat_index::rebuild(&overlaid, &CommonMarkParser, vault, index).map_err(|e| e.to_string())?;
    let digest = overlaid.digest();
    if digest != DIGEST_20K {
        return Err(format!(
            "the tagged variant has digest {digest}, expected {DIGEST_20K}: the overlay, \
             the vault or the walk changed, so earlier figures on it do not compare"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serat_core::{LinkKind, NoteParser};

    use super::*;

    /// NFR-MNT-02: the same note reads the same, the original text stays, tags and
    /// links are what the parser sees, and no task is added or lost.
    #[test]
    fn the_overlay_is_deterministic_and_the_parser_sees_it() {
        let draws = Draws::new();
        let original = "---\r\ntags: [area]\r\n---\r\n\r\nText.\r\n- [ ] one\r\n- [x] two\r\n";
        let (mut tagged, mut on_task, mut ghosts, mut repeated) = (0, 0, 0, 0);
        for i in 0..200 {
            let path = format!("notes/{i}.md");
            let out = draws.apply(&path, original.as_bytes());
            assert_eq!(out, draws.apply(&path, original.as_bytes()));
            let path = VaultPath::new(&path).expect("path");
            let parsed = CommonMarkParser.parse(&path, &out).expect("parse");
            assert_eq!(parsed.tasks.len(), 2);
            let mut names: Vec<String> = parsed
                .links
                .iter()
                .filter(|l| l.kind == LinkKind::Tag)
                .map(|l| l.target.note.to_lowercase())
                .collect();
            let count = names.len();
            names.sort();
            names.dedup();
            tagged += usize::from(count > 0);
            repeated += usize::from(names.len() < count);
            on_task += usize::from(parsed.tasks.iter().any(|t| t.text.contains('#')));
            ghosts += parsed.links.len() - count;
            let text = String::from_utf8(out).expect("utf-8");
            assert!(!text.replace("\r\n", "").contains('\n'), "{text:?}");
        }
        assert!((140..200).contains(&tagged), "{tagged}");
        assert!(on_task > 20 && repeated > 10 && ghosts > 300);
    }

    /// Both shapes of a frontmatter list gain the tag, and nothing else is touched.
    #[test]
    fn a_frontmatter_list_gains_the_tag() {
        for (before, after) in [
            (
                "---\ntags: [a, b]\n---\nx\n",
                "---\ntags: [a, b, hot]\n---\nx\n",
            ),
            (
                "---\ntags:\n  - a\n---\n",
                "---\ntags:\n  - hot\n  - a\n---\n",
            ),
            ("---\nk: v\n---\ntags: [a]\n", "---\nk: v\n---\ntags: [a]\n"),
        ] {
            let mut lines: Vec<String> = before.split_inclusive('\n').map(str::to_owned).collect();
            add_to_frontmatter(&mut lines, "hot", "\n");
            assert_eq!(lines.concat(), after);
        }
    }

    /// Every name is one the scanner reads whole.
    #[test]
    fn every_tag_name_is_a_tag() {
        for rank in 0..VOCABULARY {
            let name = tag_name(rank);
            assert!(
                name.starts_with(|c: char| c.is_ascii_alphabetic()),
                "{name}"
            );
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-/".contains(c)),
                "{name}"
            );
        }
    }
}
