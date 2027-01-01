//! The P1 read paths: four fixed-shape statements, no query language
//! (architecture §4.5; FR-NAV-02, FR-NAV-04, FR-STR-03, FR-BIN-02; C-03, ADR-0010).
//!
//! * **R1** search: `blocks_fts MATCH` over notes and text extracted from binaries, with a
//!   snippet and the block's location (FR-NAV-02, FR-NAV-08).
//! * **R2** backlinks: one entry per distinct (source note, source block).
//! * **R3** property lookup: `[key:value]`, a sidecar hit returned as its asset.
//! * **R4** the `type` filter of R3, which compares **exactly** (not case-folded) so
//!   that `ix_notes_type` stays usable.
//! * **R1 + R3** together.
//!
//! A statement's text is chosen from a closed set in this file; every string the user
//! typed is a bound parameter. Free text becomes an FTS5 query here in Rust, one
//! quoted string per word, so user text can never be FTS5 syntax.
//!
//! A [`Reader`] owns one read-only connection and is used from one thread; a read
//! pool is several `Reader`s (ADR-0001: never a connection behind a mutex). It never
//! waits for the writer, and before the index is `Ready` the caller does not make one
//! (`contracts/ipc.rs` rule 1).
//!
//! # The one exception: [`SearchConn`]
//!
//! Full-text search (R1, R1 + R3) runs on one dedicated read-only connection per open
//! vault, outside the pool, behind a `Mutex` (architecture §2.2 and §4.5). It is the one
//! connection shared between threads, because a newer search has to reach the older
//! one. At most one full-text search is in flight; each new one bumps a generation
//! counter, interrupts the connection, and waits for the lock. Lock rules: no other
//! lock is taken while the search lock is held (only atomics and the interrupt handle
//! are touched beside it), and a poisoned lock is recovered with `into_inner` because
//! the connection is read-only and a panic leaves no half-written state. R2, R3 and R4
//! stay on the pool and are never interrupted.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::in_use::Lease;
use rusqlite::{Connection, ErrorCode, InterruptHandle, OpenFlags, named_params};
use serat_core::{IndexError, UnreadReason, Violation};

use crate::registry::{self, Registry, Staleness, TypeNote};

use crate::schema::sqlite;

/// The most hits a search with free text returns (R1, R1 + R3): `SearchArgs::limit`'s
/// ceiling for the statements that rank.
pub const MAX_LIMIT: u16 = 50;

/// The most hits a property-only `[key:value]` search returns (R3). R3 has no ranking
/// to pay for, so the whole 500 comes back in one statement rather than ten pages
/// (architecture.md §4.5, ruled on task #15's measurement).
pub const MAX_PROPERTY_LIMIT: u16 = 500;

/// How many characters of a block a backlink excerpt keeps.
pub const EXCERPT_CHARS: usize = 300;

/// What a search produced. Degenerate input is an outcome, never an error.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchOutcome {
    /// Hits, best first. Empty is a valid answer.
    Hits(Vec<SearchHit>),
    /// The query tokenised to nothing (or FTS5 still rejected it, which is logged by
    /// the caller from [`Reader::fts_rejections`], never raised).
    NothingToSearch,
    /// More than one `[key:value]` term.
    TooManyPropertyTerms,
    /// An unbalanced `"`. No statement was run.
    UnbalancedQuote,
    /// A newer full-text search superseded this one (architecture §4.5). Not an error.
    Superseded,
}

/// Whether a hit is a note or an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    /// A Markdown note.
    Note,
    /// A binary, reached through its sidecar note.
    Asset,
}

/// Where a block is, as indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockLocation {
    /// `blocks.id`.
    pub block_id: i64,
    /// Position of the block in its note.
    pub ord: u32,
    /// Heading breadcrumb.
    pub heading_path: Option<String>,
    /// Byte range as indexed.
    pub byte_start: u64,
    /// End of that range.
    pub byte_end: u64,
    /// `notes.hash` the range was indexed from.
    pub note_hash: String,
    /// The block is the note's frontmatter values, not text of its body (#380).
    pub in_properties: bool,
}

/// Where a block of extracted text is in its binary (FR-BIN-06).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLocation {
    /// `blocks.id`.
    pub block_id: i64,
    /// Heading breadcrumb, when the format has headings.
    pub heading_path: Option<String>,
    /// `blocks.locator` as stored. Its grammar has one reader, in serat-app
    /// (`contracts/extractor.rs`).
    pub locator: String,
}

/// Where a full-text hit's block is: `blocks` anchors a block by one or the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitLocation {
    /// In a Markdown file: `sidecar_path` if the hit has one, else `path`.
    Note(BlockLocation),
    /// In the binary at `path`.
    Asset(ExtractedLocation),
}

/// One search or property-lookup hit.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// Vault-relative path. For a sidecar hit, the **asset's** path.
    pub path: String,
    /// Title, when known.
    pub title: Option<String>,
    /// Note or asset.
    pub kind: HitKind,
    /// For an asset hit, its MIME type (from the extension).
    pub mime: Option<String>,
    /// For an asset hit, the sidecar note that matched.
    pub sidecar_path: Option<String>,
    /// The matching block for a full-text hit; `None` for a property-only hit.
    pub location: Option<HitLocation>,
    /// Snippet with matches between U+0002 and U+0003. Build text nodes only (T-09).
    pub snippet: Option<String>,
    /// FTS5's BM25 rank (lower is better) for a full-text hit; `None` for a
    /// property-only hit.
    pub rank: Option<f64>,
    /// `notes.mtime` (ms) and `notes.size` of the file the block is in (the note, the
    /// sidecar, or the binary), as indexed:
    /// what a stat is compared with to say a hit may be stale (task #88, architecture
    /// §4.5). `None` for a property-only hit, which has no block and is never stat-ed.
    pub indexed: Option<IndexedStat>,
}

/// `notes.mtime` and `notes.size` as the index holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexedStat {
    /// Milliseconds since the epoch, as serat-vault's walk records it.
    pub mtime_ms: i64,
    /// Bytes.
    pub size: i64,
}

/// One backlink entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    /// Vault-relative path of the linking note.
    pub source_path: String,
    /// Its title, when known.
    pub source_title: Option<String>,
    /// The linking block; `None` when the link is in frontmatter.
    pub block: Option<BlockLocation>,
    /// Block text cut to [`EXCERPT_CHARS`] characters; empty for frontmatter.
    pub excerpt: String,
    /// Distinct frontmatter keys holding the link(s), ordered. `None` means "not
    /// known" (matching the contract): a body group, or a frontmatter link the parser
    /// could not attribute to a key (unquoted `- [[a]]`, nested map, comment line).
    /// Never `Some` of an empty list.
    pub frontmatter_keys: Option<Vec<String>>,
}

/// One attachment, as link insertion needs it (FR-VLT-08; architecture §7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Vault-relative path.
    pub path: String,
    /// MIME type (`assets.mime`, from `serat_core::mime_for_path`).
    pub mime: String,
    /// Size in bytes (`assets.bytes`).
    pub bytes: u64,
    /// Its sidecar note, if one exists (ADR-0005).
    pub sidecar_path: Option<String>,
    /// The shortest text that resolves back to this asset (§9.3), without brackets:
    /// the file name when the resolver would pick this file for it, else the path.
    /// `None` when neither the name nor the path resolves back to this asset.
    pub link_text: Option<String>,
    /// What inserting it writes: `![[text]]` for an image or PDF, `[[text]]` otherwise.
    pub link: Option<String>,
}

/// A search box string, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedQuery {
    /// An unbalanced `"`.
    UnbalancedQuote,
    /// More than one `[key:value]`.
    TooManyPropertyTerms,
    /// What remains: an FTS5 query (words and phrases ANDed, each quoted) and/or one
    /// property term. Both `None` means nothing to search for.
    Terms {
        /// The FTS5 query text, or `None` if there is no free text.
        fts: Option<String>,
        /// The `[key:value]` term.
        property: Option<(String, String)>,
    },
}

fn has_word_char(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// Parse the search box (architecture §4.5 "Search syntax").
///
/// Free words and `"phrases"`, ANDed; at most one `[key:value]`. A word or phrase with
/// no letter or digit in it is dropped; an unbalanced `"` is refused, not repaired.
#[must_use]
pub fn parse_query(input: &str) -> ParsedQuery {
    let chars: Vec<char> = input.chars().collect();
    let mut terms: Vec<String> = Vec::new();
    let mut properties: Vec<(String, String)> = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, terms: &mut Vec<String>| {
        if has_word_char(word) {
            terms.push(format!("\"{}\"", word.replace('"', "\"\"")));
        }
        word.clear();
    };

    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            flush(&mut word, &mut terms);
            let Some(close) = chars[i + 1..].iter().position(|&x| x == '"') else {
                return ParsedQuery::UnbalancedQuote;
            };
            let phrase: String = chars[i + 1..i + 1 + close].iter().collect();
            if has_word_char(&phrase) {
                terms.push(format!("\"{phrase}\""));
            }
            i += close + 2;
        } else if c == '[' {
            let property = chars[i + 1..]
                .iter()
                .position(|&x| x == ']')
                .map(|close| {
                    (
                        close,
                        chars[i + 1..i + 1 + close].iter().collect::<String>(),
                    )
                })
                .and_then(|(close, inner)| {
                    let (key, value) = inner.split_once(':')?;
                    let (key, value) = (key.trim(), value.trim());
                    (!key.is_empty() && !value.is_empty())
                        .then(|| (close, (key.to_owned(), value.to_owned())))
                });
            if let Some((close, pair)) = property {
                flush(&mut word, &mut terms);
                properties.push(pair);
                i += close + 2;
            } else {
                // Not a property term: the bracket is punctuation.
                flush(&mut word, &mut terms);
                i += 1;
            }
        } else if c.is_whitespace() || c == ']' {
            flush(&mut word, &mut terms);
            i += 1;
        } else {
            word.push(c);
            i += 1;
        }
    }
    flush(&mut word, &mut terms);

    if properties.len() > 1 {
        return ParsedQuery::TooManyPropertyTerms;
    }
    ParsedQuery::Terms {
        fts: (!terms.is_empty()).then(|| terms.join(" ")),
        property: properties.pop(),
    }
}

// ---------------------------------------------------------------------------
// The closed set of statements. Composed from fragments at compile time, so each
// final text exists once, is cached per connection, and contains no user string.
// ---------------------------------------------------------------------------

/// R3's filter for `[type:x]` (R4): exact, so `ix_notes_type` serves it.
macro_rules! type_filter {
    () => {
        "n.id IN (SELECT id FROM notes WHERE type = :val)"
    };
}

/// R3's filter for any other key: case-insensitive value, exact key, frontmatter only.
macro_rules! field_filter {
    () => {
        "n.id IN (SELECT note_id FROM fields
                   WHERE key = :key AND val_text = :val COLLATE NOCASE
                     AND source = 'frontmatter')"
    };
}

/// R1 + R3's `[type:x]`: the notes the filter selects and the assets whose sidecar is
/// one of them, so a property reaches a binary's own text (task #363).
macro_rules! r1_type_filter {
    () => {
        " AND fb.note_id IN (SELECT id FROM notes WHERE type = :val
                             UNION ALL
                             SELECT x.id FROM notes m
                               JOIN notes x ON x.sidecar_path = m.path
                              WHERE m.type = :val)"
    };
}

/// R1 + R3's filter for any other key, extended to assets the same way.
macro_rules! r1_field_filter {
    () => {
        " AND fb.note_id IN (SELECT note_id FROM fields
                              WHERE key = :key AND val_text = :val COLLATE NOCASE
                                AND source = 'frontmatter'
                             UNION ALL
                             SELECT x.id FROM fields f
                               JOIN notes m ON m.id = f.note_id
                               JOIN notes x ON x.sidecar_path = m.path
                              WHERE f.key = :key AND f.val_text = :val COLLATE NOCASE
                                AND f.source = 'frontmatter')"
    };
}

/// R1 (architecture §4.5, ruling of task #363). The page is chosen, by id and rank alone,
/// in `h`. `blocks_fts` is then read once more, with the same `MATCH`, and `snippet()`
/// runs for the rows of the page only: made while choosing, it would also run for every
/// row that enters the page and is pushed out later. The second read is one pass with
/// `blocks_fts` leading; a probe of `rowid` for each row instead costs three times as much
/// for two common terms. The block's file, a sidecar's asset (`a`) and an asset's
/// sidecar (`s`, for its title) are joined for the rows of the page only.
macro_rules! r1 {
    ($join:expr, $filter:expr) => {
        concat!(
            "WITH h AS MATERIALIZED (
             SELECT blocks_fts.rowid AS id, blocks_fts.rank AS rank
               FROM blocks_fts",
            $join,
            " WHERE blocks_fts MATCH :fts",
            $filter,
            " ORDER BY blocks_fts.rank, blocks_fts.rowid LIMIT :limit OFFSET :offset)
             SELECT COALESCE(a.path, n.path),
                    CASE WHEN n.kind = 'asset' THEN COALESCE(s.title, n.title)
                         ELSE COALESCE(n.title, a.title) END,
                    n.kind = 'asset' OR a.id IS NOT NULL,
                    CASE WHEN a.id IS NOT NULL THEN n.path END,
                    n.kind = 'asset',
                    b.id, b.ord, b.heading_path, b.byte_start, b.byte_end, b.locator,
                    n.hash,
                    snippet(blocks_fts, 0, char(2), char(3), '…', 16), h.rank,
                    n.mtime, n.size, b.kind = 'frontmatter'
               FROM blocks_fts
              CROSS JOIN h ON h.id = blocks_fts.rowid
              CROSS JOIN blocks b ON b.id = h.id
              CROSS JOIN notes n ON n.id = b.note_id
               LEFT JOIN notes a ON a.sidecar_path = n.path AND n.kind = 'note'
               LEFT JOIN notes s ON s.path = n.sidecar_path AND n.kind = 'asset'
              WHERE blocks_fts MATCH :fts
              ORDER BY h.rank, h.id"
        )
    };
}

macro_rules! r3 {
    ($filter:expr) => {
        concat!(
            "SELECT COALESCE(a.path, n.path), COALESCE(n.title, a.title),
                    a.id IS NOT NULL, CASE WHEN a.id IS NOT NULL THEN n.path END
               FROM notes n
               LEFT JOIN notes a ON a.sidecar_path = n.path
              WHERE n.kind = 'note' AND ",
            $filter,
            " ORDER BY n.path LIMIT :limit OFFSET :offset"
        )
    };
}

const R1: &str = r1!("", "");
const R1_TYPE: &str = r1!(
    " JOIN blocks fb ON fb.id = blocks_fts.rowid",
    r1_type_filter!()
);
const R1_FIELD: &str = r1!(
    " JOIN blocks fb ON fb.id = blocks_fts.rowid",
    r1_field_filter!()
);
const R3_TYPE: &str = r3!(type_filter!());
const R3_FIELD: &str = r3!(field_filter!());

/// R2. `GROUP BY (src_note, src_block)` is the "one entry per distinct source block":
/// two links in one paragraph are one entry, and every frontmatter link of a note
/// (`src_block IS NULL`) is one entry.
const R2: &str = "SELECT s.path, s.title, s.hash, b.id, b.ord, b.heading_path,
                         b.byte_start, b.byte_end, b.text,
                         json_group_array(DISTINCT l.field_key ORDER BY l.field_key)
                    FROM links l
                    JOIN notes s ON s.id = l.src_note
                    LEFT JOIN blocks b ON b.id = l.src_block
                   WHERE l.dst_note = (SELECT id FROM notes WHERE path = :path)
                     AND l.kind IN ('wiki', 'embed', 'md')
                   GROUP BY l.src_note, l.src_block
                   ORDER BY s.path, b.ord";

/// The path the link resolver would choose for the folded target `$t`: the
/// `resolve.rs` rule (path, path + `.md`, file name, file name + `.md`; shortest path,
/// then binary order). `resolve.rs` guards the file-name arms with
/// `instr(dst_fold, '/') = 0`; it is dropped here because a file name never contains
/// '/', so for a target that has one those arms match nothing anyway.
macro_rules! resolver_choice {
    ($t:literal) => {
        concat!(
            "(SELECT c.path FROM (
                SELECT n.path AS path FROM notes n WHERE n.path_fold = ",
            $t,
            "
                UNION ALL
                SELECT n.path FROM notes n WHERE n.path_fold = ",
            $t,
            " || '.md'
                UNION ALL
                SELECT n.path FROM notes n WHERE n.file_name_fold = ",
            $t,
            "
                UNION ALL
                SELECT n.path FROM notes n WHERE n.file_name_fold = ",
            $t,
            " || '.md'
             ) c ORDER BY length(c.path), c.path LIMIT 1)"
        )
    };
}

/// R6, link resolution for the editor (§9.3), one statement for the whole batch: the
/// folded targets arrive as one JSON array (`json_each`, the same JSON1 R2 already
/// uses), and each yields the path the resolver would choose, or NULL. The rule is
/// [`resolver_choice!`]'s, so it cannot drift from `resolve.rs`. Every comparison is a
/// binary `=` on an indexed folded column (`ix_notes_path_fold`, `ix_notes_file_name`).
const R6: &str = concat!(
    "SELECT t.key, ",
    resolver_choice!("t.value"),
    " FROM json_each(:targets) t ORDER BY t.key"
);

/// R6 for Markdown addresses (§9.3, task #459): one statement for the whole batch, each
/// row of the JSON array `[near, plain, name]`, all folded and any of them null. `near`
/// is looked for by path only; only if it finds nothing is `plain` looked for, by path,
/// and by the file name `name`. Null equals no column, so an absent place costs a seek
/// that finds nothing. The order among several is [`resolver_choice!`]'s.
const R6_ADDRESSES: &str = "SELECT t.key, COALESCE(
      (SELECT c.path FROM (
          SELECT n.path AS path FROM notes n WHERE n.path_fold = t.value ->> 0
          UNION ALL
          SELECT n.path FROM notes n WHERE n.path_fold = (t.value ->> 0) || '.md'
       ) c ORDER BY length(c.path), c.path LIMIT 1),
      (SELECT c.path FROM (
          SELECT n.path AS path FROM notes n WHERE n.path_fold = t.value ->> 1
          UNION ALL
          SELECT n.path FROM notes n WHERE n.path_fold = (t.value ->> 1) || '.md'
          UNION ALL
          SELECT n.path FROM notes n WHERE n.file_name_fold = t.value ->> 2
          UNION ALL
          SELECT n.path FROM notes n WHERE n.file_name_fold = (t.value ->> 2) || '.md'
       ) c ORDER BY length(c.path), c.path LIMIT 1))
 FROM json_each(:addresses) t ORDER BY t.key";

/// The longest address that is looked up.
const MAX_ADDRESS_BYTES: usize = 4096;

/// One address as the lookups take it: `near`, `plain`, and the name if `plain` is also
/// looked for by file name, folded. All `None` for an address that names nothing, which
/// one over [`MAX_ADDRESS_BYTES`] does: a note can hold addresses of megabytes, and no
/// file has such a name.
fn folded_places(note: &str, address: &str) -> [Option<String>; 3] {
    if address.len() > MAX_ADDRESS_BYTES {
        return [None, None, None];
    }
    let serat_core::Address::Places(places) = serat_core::read_address(note, address) else {
        return [None, None, None];
    };
    let near = places.near.as_deref().map(serat_core::fold_case);
    let plain = places.plain.as_deref().map(serat_core::fold_case);
    let name = plain.clone().filter(|_| places.by_name);
    [near, plain, name]
}

/// R7, a note's anchors (§9.3): headings and block ids in document order. `LEFT JOIN`
/// from `notes`, so a note with no anchors answers one row of NULLs and a path that is
/// not a note answers no row at all: the two are different answers.
const R7: &str = "SELECT b.kind, b.text, b.block_ref, b.heading_level
                    FROM notes n
                    LEFT JOIN blocks b ON b.note_id = n.id
                         AND (b.kind = 'heading' OR b.block_ref IS NOT NULL)
                   WHERE n.path = :path
                   ORDER BY b.ord";

/// One heading of a note (R7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    /// The heading's text.
    pub text: String,
    /// Its level, 1 to 6.
    pub level: u8,
}

/// A note's headings and block ids, in document order (R7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Anchors {
    /// Headings, text and level together so they cannot drift apart.
    pub headings: Vec<Heading>,
    /// Block ids, without the `^`.
    pub block_ids: Vec<String>,
}

/// The resolver's rule over a list of paths, for the window before the index is `Ready`,
/// when only the tree's paths exist: the pure-Rust form of `resolve.rs`. Exact path, path
/// plus `.md`, then (no `/` in the target) file name, file name plus `.md`; shortest path
/// **by characters** (SQLite's `length()`), then binary order. Every path is folded once,
/// when the resolver is built, so a batch costs O(paths + targets), not their product.
/// `state::tests` pins that it agrees with R6 over one vault, including a multi-byte
/// directory name.
#[derive(Debug, Default)]
pub struct PathResolver {
    by_path: std::collections::HashMap<String, String>,
    by_name: std::collections::HashMap<String, String>,
}

fn shorter(a: &str, b: &str) -> bool {
    (a.chars().count(), a) < (b.chars().count(), b)
}

fn keep_best(map: &mut std::collections::HashMap<String, String>, key: String, path: &str) {
    match map.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut e) => {
            if shorter(path, e.get()) {
                e.insert(path.to_owned());
            }
        }
        std::collections::hash_map::Entry::Vacant(e) => {
            e.insert(path.to_owned());
        }
    }
}

impl PathResolver {
    /// Fold every path once. The resolver owns what it keeps, so it can outlive the
    /// listing it was built from (task #185: one per tree generation).
    pub fn new<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut out = Self::default();
        for path in paths {
            let folded = serat_core::fold_case(path);
            let name = folded.rsplit('/').next().unwrap_or(&folded).to_owned();
            keep_best(&mut out.by_name, name, path);
            keep_best(&mut out.by_path, folded, path);
        }
        out
    }

    /// The path each Markdown `address` written in the note at `note` leads to, as
    /// [`Reader::resolve_addresses`] answers from the index.
    #[must_use]
    pub fn resolve_address(&self, note: &str, address: &str) -> Option<&str> {
        let [near, plain, name] = folded_places(note, address);
        near.and_then(|near| self.at_path(&near)).or_else(|| {
            let plain = plain?;
            match name {
                // A name has no `/`, so this is the rule for a wikilink's target.
                Some(_) => self.resolve(&plain),
                None => self.at_path(&plain),
            }
        })
    }

    /// The choice among the two paths `folded` can be.
    fn at_path(&self, folded: &str) -> Option<&str> {
        let with_md = format!("{folded}.md");
        [self.by_path.get(folded), self.by_path.get(&with_md)]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .reduce(|a, b| if shorter(b, a) { b } else { a })
    }

    /// The path the resolver chooses for `folded_target` (already
    /// [`serat_core::fold_case`]d), or `None`.
    #[must_use]
    pub fn resolve(&self, folded_target: &str) -> Option<&str> {
        let with_md = format!("{folded_target}.md");
        let mut best: Option<&str> = None;
        let by_name = !folded_target.contains('/');
        let candidates = [
            self.by_path.get(folded_target),
            self.by_path.get(&with_md),
            by_name.then(|| self.by_name.get(folded_target)).flatten(),
            by_name.then(|| self.by_name.get(&with_md)).flatten(),
        ];
        for path in candidates.into_iter().flatten() {
            if best.is_none_or(|b| shorter(path, b)) {
                best = Some(path.as_str());
            }
        }
        best
    }
}

/// One-off form of [`PathResolver`].
#[must_use]
pub fn resolve_among_paths<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    folded_target: &str,
) -> Option<String> {
    PathResolver::new(paths)
        .resolve(folded_target)
        .map(str::to_owned)
}

/// Attachments (FR-VLT-08), one statement. The last two columns are what the resolver
/// would choose for the bare file name and for the full path, so the shortest resolving
/// form is the name when that is the asset itself, else the path when that is, else
/// neither (two assets whose names differ only in case on a case-sensitive file system
/// can leave one of them unreachable by any link).
const ATTACHMENTS: &str = concat!(
    "SELECT a.path, x.mime, x.bytes, a.sidecar_path, a.file_name, ",
    resolver_choice!("a.file_name_fold"),
    ", ",
    resolver_choice!("a.path_fold"),
    "
   FROM notes a JOIN assets x ON x.note_id = a.id
  WHERE a.kind = 'asset'
  ORDER BY a.path"
);

/// The statements, for tests that check their plans.
#[doc(hidden)]
pub const STATEMENTS: [(&str, &str); 10] = [
    ("R1", R1),
    ("R1+type", R1_TYPE),
    ("R1+field", R1_FIELD),
    ("R2", R2),
    ("R3 type", R3_TYPE),
    ("R3 field", R3_FIELD),
    ("attachments", ATTACHMENTS),
    ("R6 resolve", R6),
    ("R6 addresses", R6_ADDRESSES),
    ("R7 anchors", R7),
];

/// A read-only connection to the index and the four reads over it.
#[derive(Debug)]
pub struct Reader {
    conn: Connection,
    rejections: Cell<u32>,
    /// The vault's search connection. Free-text searches run there when it is set;
    /// without it (tests, benches) they run on `conn` and cannot be superseded.
    search: Option<Arc<SearchConn>>,
    /// Declared after `conn` (task #389). `None` for a connection handed in.
    _lease: Option<Lease>,
}

/// How many files are listed by path only (ADR-0018 item 10).
const NOT_LOCAL_COUNT: &str = "SELECT count(*) FROM notes WHERE local = 0";
/// One page of them.
const NOT_LOCAL_PAGE: &str =
    "SELECT path, size, kind FROM notes WHERE local = 0 ORDER BY path LIMIT ?1 OFFSET ?2";

/// How many notes Serat could not read (#402, #404).
#[doc(hidden)]
pub const UNREAD_COUNT: &str = "SELECT count(*) FROM notes WHERE unread_reason IS NOT NULL";
/// One page of them.
#[doc(hidden)]
pub const UNREAD_PAGE: &str = "SELECT path, unread_reason FROM notes \
     WHERE unread_reason IS NOT NULL ORDER BY path LIMIT ?1 OFFSET ?2";

/// A note Serat could not read, as the index lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadNote {
    /// Vault-relative path.
    pub path: String,
    /// Why.
    pub reason: UnreadReason,
}

/// [`Reader::unread_notes_page`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadPage {
    /// Every such note, not only this page's.
    pub total: u32,
    /// This page, by path.
    pub notes: Vec<UnreadNote>,
}

/// An online-only file, as the index lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLocalFile {
    /// Vault-relative path.
    pub path: String,
    /// Size from the file's stat.
    pub size: u64,
    /// An asset rather than a note.
    pub asset: bool,
}

/// [`Reader::not_local_page`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLocalPage {
    /// Every online-only file, not only this page's.
    pub total: u32,
    /// This page, by path.
    pub files: Vec<NotLocalFile>,
}

/// How every read connection of the index is opened: read-only, no per-connection mutex.
/// Shared by [`Reader`], the search connection and [`crate::check::quick_check`], so the
/// three cannot drift apart.
pub(crate) const READ_FLAGS: OpenFlags =
    OpenFlags::SQLITE_OPEN_READ_ONLY.union(OpenFlags::SQLITE_OPEN_NO_MUTEX);

/// The pragmas every read connection starts with: it cannot write, and it waits up to five
/// seconds on a lock.
pub(crate) const READ_PRAGMAS: &str = "PRAGMA query_only = ON; PRAGMA busy_timeout = 5000;";

impl Reader {
    /// Open the index database at `db_path` read-only.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if it cannot be opened.
    pub fn open(db_path: &Path) -> Result<Self, IndexError> {
        let lease = Lease::take(db_path)?;
        let conn = Connection::open_with_flags(db_path, READ_FLAGS).map_err(sqlite)?;
        conn.set_prepared_statement_cache_capacity(16);
        conn.execute_batch(READ_PRAGMAS).map_err(sqlite)?;
        Ok(Self {
            conn,
            rejections: Cell::new(0),
            search: None,
            _lease: Some(lease),
        })
    }

    /// Run `f` on this reader's own connection.
    ///
    /// For `bench/budget`'s diagnoses only (task #53: reading pragmas back, counting
    /// statement runs). Not part of any caller's contract; the application never calls it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_connection<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        f(&self.conn)
    }

    /// [`Self::with_connection`] with `&mut`, for diagnoses that register a callback
    /// (rusqlite 0.41 takes `&mut Connection` for `trace_v2`). Bench use only.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_connection_mut<R>(&mut self, f: impl FnOnce(&mut Connection) -> R) -> R {
        f(&mut self.conn)
    }

    /// Route this reader's free-text searches (R1, R1 + R3) to the vault's search
    /// connection. R2, R3 and R4 stay on this reader's own connection.
    #[must_use]
    pub fn with_search(mut self, search: Arc<SearchConn>) -> Self {
        self.search = Some(search);
        self
    }

    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Wrap an existing connection (tests, benches).
    #[must_use]
    pub fn from_connection(conn: Connection) -> Self {
        conn.set_prepared_statement_cache_capacity(16);
        Self {
            conn,
            rejections: Cell::new(0),
            search: None,
            _lease: None,
        }
    }

    /// How many queries FTS5 rejected after Rust had quoted them. Each is a defect to
    /// log; the user saw "nothing to search for".
    #[must_use]
    pub fn fts_rejections(&self) -> u32 {
        self.rejections.get()
    }

    /// Search (R1, R3 or R1 + R3, by what the query contains).
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] for a failure that is not an FTS5 rejection of the query.
    pub fn search(
        &self,
        query: &str,
        offset: u32,
        limit: u16,
    ) -> Result<SearchOutcome, IndexError> {
        let (fts, property) = match parse_query(query) {
            ParsedQuery::UnbalancedQuote => return Ok(SearchOutcome::UnbalancedQuote),
            ParsedQuery::TooManyPropertyTerms => return Ok(SearchOutcome::TooManyPropertyTerms),
            ParsedQuery::Terms {
                fts: None,
                property: None,
            } => {
                return Ok(SearchOutcome::NothingToSearch);
            }
            ParsedQuery::Terms { fts, property } => (fts, property),
        };
        let offset = i64::from(offset);
        // Clamped, never rejected (`SearchArgs::limit`). The ceiling is the statement's:
        // a property-only query is R3 and may ask for 500, anything with free text is
        // ranked and stops at 50. Always bound as `:limit`; the SQL text never varies (C-03).
        let ceiling = if fts.is_none() {
            MAX_PROPERTY_LIMIT
        } else {
            MAX_LIMIT
        };
        let limit = i64::from(limit.min(ceiling));

        let result = match (&fts, &property) {
            (Some(fts), None) => self.run_r1(R1, fts, None, limit, offset),
            (Some(fts), Some((key, value))) => {
                let sql = if key == "type" { R1_TYPE } else { R1_FIELD };
                self.run_r1(sql, fts, Some((key, value)), limit, offset)
            }
            (None, Some((key, value))) => self.run_r3(key, value, limit, offset).map(Some),
            (None, None) => unreachable!("handled above"),
        };
        match result {
            Ok(Some(hits)) => Ok(SearchOutcome::Hits(hits)),
            Ok(None) => Ok(SearchOutcome::Superseded),
            // FTS5 refused a query Rust had already quoted: a defect, surfaced as the
            // same "nothing to search for" and counted, never raised (architecture
            // §4.5).
            Err(error) if fts.is_some() && is_fts_syntax_error(&error) => {
                self.rejections.set(self.rejections.get() + 1);
                Ok(SearchOutcome::NothingToSearch)
            }
            Err(error) => Err(sqlite(error)),
        }
    }

    /// R1 and R1 + R3: on the search connection when one is attached (`None` is
    /// "superseded"), otherwise on this reader's own connection.
    fn run_r1(
        &self,
        sql: &str,
        fts: &str,
        property: Option<(&String, &String)>,
        limit: i64,
        offset: i64,
    ) -> Result<Option<Vec<SearchHit>>, rusqlite::Error> {
        match &self.search {
            Some(search) => {
                search.run(&|conn, hook| r1_on(conn, sql, fts, property, limit, offset, hook))
            }
            None => r1_on(&self.conn, sql, fts, property, limit, offset, &|| {}).map(Some),
        }
    }

    fn run_r3(
        &self,
        key: &str,
        value: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SearchHit>, rusqlite::Error> {
        let mut stmt;
        if key == "type" {
            stmt = self.conn.prepare_cached(R3_TYPE)?;
            bind_all(
                &mut stmt,
                &[
                    (":val", &value as &dyn rusqlite::ToSql),
                    (":limit", &limit),
                    (":offset", &offset),
                ],
            )?;
        } else {
            stmt = self.conn.prepare_cached(R3_FIELD)?;
            bind_all(
                &mut stmt,
                &[
                    (":key", &key as &dyn rusqlite::ToSql),
                    (":val", &value),
                    (":limit", &limit),
                    (":offset", &offset),
                ],
            )?;
        }
        let mut rows = stmt.raw_query();
        let mut hits = Vec::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let is_asset: bool = row.get(2)?;
            hits.push(SearchHit {
                mime: is_asset.then(|| serat_core::mime_for_path(&path).to_owned()),
                path,
                title: row.get(1)?,
                kind: if is_asset {
                    HitKind::Asset
                } else {
                    HitKind::Note
                },
                sidecar_path: row.get(3)?,
                location: None,
                snippet: None,
                rank: None,
                indexed: None,
            });
        }
        Ok(hits)
    }

    /// The declared types as this connection sees them now (ADR-0021 decision 2).
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn types(&self) -> Result<Registry, IndexError> {
        Registry::load(&self.conn)
    }

    /// What the note's type says is wrong with it (FR-STR-01).
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn violations(&self, path: &str) -> Result<Vec<Violation>, IndexError> {
        registry::violations(&self.conn, path)
    }

    /// Every type note with its problems (ADR-0021 decision 1).
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn type_notes(&self) -> Result<Vec<TypeNote>, IndexError> {
        registry::type_notes(&self.conn)
    }

    /// Whether a compiled query may still run (ADR-0021 decision 5). The executor
    /// calls this in the snapshot it then reads from; `every_type` for an untyped
    /// source.
    ///
    /// # Errors
    ///
    /// Whatever SQLite says.
    pub fn check_types(
        &self,
        consulted: &[(String, Option<String>)],
        every_type: bool,
    ) -> Result<Staleness, IndexError> {
        registry::check(&self.conn, consulted, every_type)
    }

    /// Every attachment in the vault, by path, with the link that inserts it
    /// (FR-VLT-08). Unpaged: it is the assets only (~200 on the 20k vault).
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the statement fails.
    pub fn attachments(&self) -> Result<Vec<Attachment>, IndexError> {
        let mut stmt = self.conn.prepare_cached(ATTACHMENTS).map_err(sqlite)?;
        let mut rows = stmt.query([]).map_err(sqlite)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite)? {
            let path: String = row.get(0).map_err(sqlite)?;
            let mime: String = row.get(1).map_err(sqlite)?;
            let file_name: String = row.get(4).map_err(sqlite)?;
            let by_name: Option<String> = row.get(5).map_err(sqlite)?;
            let by_path: Option<String> = row.get(6).map_err(sqlite)?;
            let link_text = if by_name.as_deref() == Some(path.as_str()) {
                Some(file_name)
            } else if by_path.as_deref() == Some(path.as_str()) {
                Some(path.clone())
            } else {
                None
            };
            out.push(Attachment {
                link: link_text
                    .as_deref()
                    .map(|text| serat_core::attachment_link(text, &mime)),
                link_text,
                bytes: row.get::<_, i64>(2).map_err(sqlite)?.max(0) as u64,
                sidecar_path: row.get(3).map_err(sqlite)?,
                path,
                mime,
            });
        }
        Ok(out)
    }

    /// One page of the online-only files, by path, and how many there are in all
    /// (FR-VLT-12, ADR-0018 item 11). Both come from one read transaction, so the
    /// total belongs to the page.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if a statement fails.
    pub fn not_local_page(&self, offset: u32, limit: u32) -> Result<NotLocalPage, IndexError> {
        let txn = self.conn.unchecked_transaction().map_err(sqlite)?;
        let total: i64 = txn
            .query_row(NOT_LOCAL_COUNT, [], |row| row.get(0))
            .map_err(sqlite)?;
        let mut stmt = txn.prepare_cached(NOT_LOCAL_PAGE).map_err(sqlite)?;
        let files = stmt
            .query_map([limit, offset], |row| {
                Ok(NotLocalFile {
                    path: row.get(0)?,
                    size: row.get::<_, i64>(1)?.max(0) as u64,
                    asset: row.get::<_, String>(2)? == "asset",
                })
            })
            .and_then(Iterator::collect)
            .map_err(sqlite)?;
        Ok(NotLocalPage {
            total: u32::try_from(total).unwrap_or(u32::MAX),
            files,
        })
    }

    /// One page of the notes Serat could not read, by path, and how many there are in
    /// all (US-05, FR-NAV-01, FR-VLT-01). Both come from one read transaction, so the
    /// total belongs to the page. It reads the column; no note is opened.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if a statement fails; [`IndexError::Corrupt`] for a
    /// reason this build does not know.
    pub fn unread_notes_page(&self, offset: u32, limit: u32) -> Result<UnreadPage, IndexError> {
        let txn = self.conn.unchecked_transaction().map_err(sqlite)?;
        let total: i64 = txn
            .query_row(UNREAD_COUNT, [], |row| row.get(0))
            .map_err(sqlite)?;
        let mut stmt = txn.prepare_cached(UNREAD_PAGE).map_err(sqlite)?;
        let mut rows = stmt.query([limit, offset]).map_err(sqlite)?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite)? {
            let path: String = row.get(0).map_err(sqlite)?;
            let stored: String = row.get(1).map_err(sqlite)?;
            let reason = UnreadReason::from_stored(&stored).ok_or_else(|| IndexError::Corrupt {
                message: format!("{path}: unknown unread_reason {stored}"),
            })?;
            notes.push(UnreadNote { path, reason });
        }
        Ok(UnreadPage {
            total: u32::try_from(total).unwrap_or(u32::MAX),
            notes,
        })
    }

    /// R6: the path each folded target resolves to, in request order; `None` is a miss.
    /// One statement for the whole batch, however many targets (an empty batch runs
    /// nothing).
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the statement fails.
    pub fn resolve_targets(&self, folded: &[String]) -> Result<Vec<Option<String>>, IndexError> {
        if folded.is_empty() {
            return Ok(Vec::new());
        }
        let json = serde_json::to_string(folded).map_err(|e| IndexError::Sqlite {
            message: format!("R6 targets: {e}"),
            code: None,
        })?;
        let mut stmt = self.conn.prepare_cached(R6).map_err(sqlite)?;
        let mut rows = stmt
            .query(named_params! { ":targets": json })
            .map_err(sqlite)?;
        let mut out = Vec::with_capacity(folded.len());
        while let Some(row) = rows.next().map_err(sqlite)? {
            out.push(row.get(1).map_err(sqlite)?);
        }
        Ok(out)
    }

    /// R6 for Markdown addresses (task #459): the path of the file each address, written
    /// in the note at `note`, leads to, in request order. `None` is an address outside
    /// the vault, one that names nothing, or a miss. Addresses come as the Markdown
    /// reader hands them on: not trimmed, not folded, not decoded. One statement for the
    /// batch; an empty batch runs nothing.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the statement fails.
    pub fn resolve_addresses(
        &self,
        note: &str,
        addresses: &[String],
    ) -> Result<Vec<Option<String>>, IndexError> {
        if addresses.is_empty() {
            return Ok(Vec::new());
        }
        // Each different address once: a note may repeat one, and many files of a name
        // make a lookup slow.
        let mut seen = HashMap::new();
        let mut places = Vec::new();
        let asked: Vec<usize> = addresses
            .iter()
            .map(|address| {
                *seen.entry(address.as_str()).or_insert_with(|| {
                    places.push(folded_places(note, address));
                    places.len() - 1
                })
            })
            .collect();
        let json = serde_json::to_string(&places).map_err(|e| IndexError::Sqlite {
            message: format!("R6 addresses: {e}"),
            code: None,
        })?;
        let mut stmt = self.conn.prepare_cached(R6_ADDRESSES).map_err(sqlite)?;
        let mut rows = stmt
            .query(named_params! { ":addresses": json })
            .map_err(sqlite)?;
        let mut found: Vec<Option<String>> = Vec::with_capacity(places.len());
        while let Some(row) = rows.next().map_err(sqlite)? {
            found.push(row.get(1).map_err(sqlite)?);
        }
        Ok(asked
            .into_iter()
            .map(|at| found.get(at).cloned().flatten())
            .collect())
    }

    /// R7: the anchors of the note at `path`, or `None` when no note has that path.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the statement fails.
    pub fn note_anchors(&self, path: &str) -> Result<Option<Anchors>, IndexError> {
        let mut stmt = self.conn.prepare_cached(R7).map_err(sqlite)?;
        let mut rows = stmt
            .query(named_params! { ":path": path })
            .map_err(sqlite)?;
        let mut found = None;
        while let Some(row) = rows.next().map_err(sqlite)? {
            let anchors: &mut Anchors = found.get_or_insert_with(Anchors::default);
            let kind: Option<String> = row.get(0).map_err(sqlite)?;
            let text: Option<String> = row.get(1).map_err(sqlite)?;
            let block_ref: Option<String> = row.get(2).map_err(sqlite)?;
            let level: Option<i64> = row.get(3).map_err(sqlite)?;
            if kind.as_deref() == Some("heading")
                && let Some(text) = text
            {
                anchors.headings.push(Heading {
                    text,
                    level: level.map_or(1, |l| l.clamp(1, 6) as u8),
                });
            }
            if let Some(id) = block_ref {
                anchors.block_ids.push(id);
            }
        }
        Ok(found)
    }

    /// Backlinks (R2) to the note or asset at `path`: one entry per distinct
    /// (source note, source block), ordered by source path then block.
    ///
    /// Unresolved links never appear (they name no note), and an ambiguous
    /// `[[Meeting]]` is listed only by the note the resolver chose.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if the statement fails.
    pub fn backlinks(&self, path: &str) -> Result<Vec<Backlink>, IndexError> {
        let mut stmt = self.conn.prepare_cached(R2).map_err(sqlite)?;
        let mut rows = stmt
            .query(named_params! { ":path": path })
            .map_err(sqlite)?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(sqlite)? {
            let block_id: Option<i64> = row.get(3).map_err(sqlite)?;
            let block = match block_id {
                None => None,
                Some(block_id) => Some(BlockLocation {
                    block_id,
                    ord: row.get(4).map_err(sqlite)?,
                    heading_path: row.get(5).map_err(sqlite)?,
                    byte_start: row.get::<_, Option<i64>>(6).map_err(sqlite)?.unwrap_or(0) as u64,
                    byte_end: row.get::<_, Option<i64>>(7).map_err(sqlite)?.unwrap_or(0) as u64,
                    note_hash: row.get(2).map_err(sqlite)?,
                    // R2's blocks are body blocks: a frontmatter link names none.
                    in_properties: false,
                }),
            };
            let text: Option<String> = row.get(8).map_err(sqlite)?;
            let keys: String = row.get(9).map_err(sqlite)?;
            // A malformed aggregate is a bug in R2, not "no keys": surface it.
            let keys: Vec<Option<String>> =
                serde_json::from_str(&keys).map_err(|e| IndexError::Sqlite {
                    message: format!("R2 frontmatter_keys aggregate: {e}"),
                    code: None,
                })?;
            let keys: Vec<String> = keys.into_iter().flatten().collect();
            out.push(Backlink {
                frontmatter_keys: (!keys.is_empty()).then_some(keys),
                source_path: row.get(0).map_err(sqlite)?,
                source_title: row.get(1).map_err(sqlite)?,
                block,
                excerpt: text
                    .map(|t| t.chars().take(EXCERPT_CHARS).collect())
                    .unwrap_or_default(),
            });
        }
        Ok(out)
    }
}

/// The vault's one search connection (architecture §2.2, §4.5): read-only, outside the
/// read pool, behind a `Mutex`, shared by every thread that searches. At most one
/// full-text search is in flight; a newer one supersedes the older.
///
/// Why a generation and not just `interrupt()`: `sqlite3_interrupt` only stops a
/// statement that is *running*, so a call that lands before the old statement has
/// started does nothing, and `Mutex` is not FIFO, so with three quick searches the
/// third could run before the second. Each search therefore
///
/// 1. bumps `latest` and keeps the new value as its own;
/// 2. calls `interrupt()` (lock-free, from outside the lock);
/// 3. takes the lock, and returns superseded unrun if `latest` has moved on;
/// 4. publishes its value as `running` and runs. A progress handler on the connection
///    (a callback, not an SQL function: C-03) interrupts the statement whenever
///    `latest != running`, so an interrupt that arrived early is not lost.
///
/// **A new search cannot be the one interrupted.** `interrupt()` is only a hint; the
/// authority is `latest`. If a delayed `interrupt()` from an older search lands on a
/// statement that is still the newest, `run` sees `SQLITE_INTERRUPT` with `latest`
/// still its own and simply runs the statement again, so only a search that has really
/// been superseded ever returns `None`.
pub struct SearchConn {
    latest: Arc<AtomicU64>,
    running: Arc<AtomicU64>,
    interrupt: InterruptHandle,
    conn: Mutex<Connection>,
    /// Declared after `conn` (task #389).
    _lease: Lease,
    /// Test hook: called after the statement is prepared and bound, before its first step.
    #[cfg(any(test, feature = "test-hooks"))]
    after_prepare: Mutex<Option<TestHook>>,
    /// Test hook: how many times the progress handler has been called.
    #[cfg(test)]
    handler_calls: Arc<AtomicU64>,
}

#[cfg(any(test, feature = "test-hooks"))]
type TestHook = Box<dyn Fn() + Send>;

impl std::fmt::Debug for SearchConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchConn").finish_non_exhaustive()
    }
}

/// What `SearchConn::run` runs: the statement on the connection, calling the hook once
/// the statement is prepared and bound (a no-op outside tests).
type Statement<'a> = dyn Fn(&Connection, &dyn Fn()) -> Result<Vec<SearchHit>, rusqlite::Error> + 'a;

/// VM instructions between progress-handler calls: about 0.7 ms of work on the 20k
/// vault. It was 1,000, which cost +8-12 ms on a 50-100 ms search (task #47); the
/// generation needs noticing within about a millisecond, not a microsecond
/// (architecture 4.5, task #51).
const PROGRESS_OPS: i32 = 10_000;

/// The supersession progress handler (a callback, not an SQL function: C-03): stops the
/// running statement whenever `latest != running`. One construction for `open` and the
/// bench toggle.
fn install_handler(
    conn: &mut Connection,
    latest: &Arc<AtomicU64>,
    running: &Arc<AtomicU64>,
    #[cfg(test)] calls: &Arc<AtomicU64>,
) -> Result<(), rusqlite::Error> {
    let (l, r) = (Arc::clone(latest), Arc::clone(running));
    #[cfg(test)]
    let calls = Arc::clone(calls);
    conn.progress_handler(
        PROGRESS_OPS,
        Some(move || {
            #[cfg(test)]
            calls.fetch_add(1, Ordering::SeqCst);
            l.load(Ordering::SeqCst) != r.load(Ordering::SeqCst)
        }),
    )
}

impl SearchConn {
    /// Open the vault's search connection, read-only, configured like a pool member.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if it cannot be opened.
    pub fn open(db_path: &Path) -> Result<Arc<Self>, IndexError> {
        Self::open_with_generation(db_path, Arc::new(AtomicU64::new(0)))
    }

    /// As [`SearchConn::open`], with the generation counter supplied by the caller.
    ///
    /// The counter is what makes "at most one full-text search in flight" (§4.5) true
    /// *across* connections: an owner that reopens the connection (the index file was
    /// replaced) passes the same counter to the new one, so a search on either
    /// supersedes a search on the other. The owner may also bump it to supersede
    /// whatever is in flight before it drops the connection.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`] if it cannot be opened.
    pub fn open_with_generation(
        db_path: &Path,
        latest: Arc<AtomicU64>,
    ) -> Result<Arc<Self>, IndexError> {
        let lease = Lease::take(db_path)?;
        let mut conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(sqlite)?;
        conn.set_prepared_statement_cache_capacity(16);
        // 64 MiB, a ceiling and not an allocation (architecture §2.2, task #56): the
        // only reads whose working set exceeds SQLite's default 2 MiB run here, and
        // under alternation with another connection that default is bistable (#53).
        conn.execute_batch(&format!(
            "PRAGMA query_only = ON; PRAGMA busy_timeout = 5000; PRAGMA cache_size = -{};",
            crate::checkpoint::SEARCH_CACHE_BYTES / 1024
        ))
        .map_err(sqlite)?;
        let running = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let handler_calls = Arc::new(AtomicU64::new(0));
        install_handler(
            &mut conn,
            &latest,
            &running,
            #[cfg(test)]
            &handler_calls,
        )
        .map_err(sqlite)?;
        let interrupt = conn.get_interrupt_handle();
        Ok(Arc::new(Self {
            latest,
            running,
            interrupt,
            conn: Mutex::new(conn),
            _lease: lease,
            #[cfg(any(test, feature = "test-hooks"))]
            after_prepare: Mutex::new(None),
            #[cfg(test)]
            handler_calls,
        }))
    }

    /// Run `f` on the search connection, under its lock. For `bench/budget`'s diagnoses
    /// only (task #53), like [`Self::set_progress_handler`].
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_connection<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        f(&conn)
    }

    /// [`Self::with_connection`] with `&mut`; see [`Reader::with_connection_mut`].
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn with_connection_mut<R>(&self, f: impl FnOnce(&mut Connection) -> R) -> R {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut conn)
    }

    /// Install a hook called once a statement is prepared and bound, before its first
    /// step, so a test can hold a search mid-flight. Not for production use.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_after_prepare(&self, hook: impl Fn() + Send + 'static) {
        *self
            .after_prepare
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    /// Install (`true`) or remove (`false`) the progress handler on this same connection.
    ///
    /// For `bench/budget`'s p1-read-paths only: it measures the handler's overhead on
    /// ONE connection, warmed the same way, because comparing two connections measured
    /// page-cache warmth rather than the handler (task #51). Behind `test-hooks`
    /// because `set_progress_handler(false)` silently disables supersession (§4.5);
    /// the application never enables that feature.
    ///
    /// # Errors
    ///
    /// [`IndexError::Sqlite`].
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_progress_handler(&self, on: bool) -> Result<(), IndexError> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if on {
            install_handler(
                &mut conn,
                &self.latest,
                &self.running,
                #[cfg(test)]
                &self.handler_calls,
            )
        } else {
            conn.progress_handler(0, None::<fn() -> bool>)
        }
        .map_err(sqlite)
    }

    /// Run one full-text search as the newest. `None` means superseded.
    fn run(&self, f: &Statement) -> Result<Option<Vec<SearchHit>>, rusqlite::Error> {
        let own = self.latest.fetch_add(1, Ordering::SeqCst) + 1;
        self.interrupt.interrupt();
        // Only atomics and the interrupt handle are touched beside this lock.
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.latest.load(Ordering::SeqCst) != own {
                return Ok(None);
            }
            self.running.store(own, Ordering::SeqCst);
            let before_step = || {
                #[cfg(any(test, feature = "test-hooks"))]
                if let Some(hook) = self
                    .after_prepare
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                {
                    hook();
                }
            };
            let result = f(&conn, &before_step);
            if self.latest.load(Ordering::SeqCst) != own {
                return Ok(None);
            }
            match result {
                Ok(hits) => return Ok(Some(hits)),
                // Interrupted by a stale, late `interrupt()` while still the newest:
                // run again.
                Err(rusqlite::Error::SqliteFailure(e, _))
                    if e.code == ErrorCode::OperationInterrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

/// R1 and R1 + R3 on `conn`: one fixed statement, user text bound.
fn r1_on(
    conn: &Connection,
    sql: &str,
    fts: &str,
    property: Option<(&String, &String)>,
    limit: i64,
    offset: i64,
    before_step: &dyn Fn(),
) -> Result<Vec<SearchHit>, rusqlite::Error> {
    let mut stmt = conn.prepare_cached(sql)?;
    bind_all(
        &mut stmt,
        &[
            (":fts", &fts as &dyn rusqlite::ToSql),
            (":limit", &limit),
            (":offset", &offset),
        ],
    )?;
    if let Some((key, value)) = property {
        bind_all(
            &mut stmt,
            &[(":key", key as &dyn rusqlite::ToSql), (":val", value)],
        )?;
    }
    before_step();
    let mut rows = stmt.raw_query();
    let mut hits = Vec::new();
    while let Some(row) = rows.next()? {
        let path: String = row.get(0)?;
        let is_asset: bool = row.get(2)?;
        let extracted: bool = row.get(4)?;
        let location = if extracted {
            HitLocation::Asset(ExtractedLocation {
                block_id: row.get(5)?,
                heading_path: row.get(7)?,
                locator: row.get::<_, Option<String>>(10)?.unwrap_or_default(),
            })
        } else {
            HitLocation::Note(BlockLocation {
                block_id: row.get(5)?,
                ord: row.get(6)?,
                heading_path: row.get(7)?,
                byte_start: row.get::<_, Option<i64>>(8)?.unwrap_or(0) as u64,
                byte_end: row.get::<_, Option<i64>>(9)?.unwrap_or(0) as u64,
                note_hash: row.get(11)?,
                in_properties: row.get(16)?,
            })
        };
        hits.push(SearchHit {
            mime: is_asset.then(|| serat_core::mime_for_path(&path).to_owned()),
            path,
            title: row.get(1)?,
            kind: if is_asset {
                HitKind::Asset
            } else {
                HitKind::Note
            },
            sidecar_path: row.get(3)?,
            location: Some(location),
            snippet: row.get(12)?,
            rank: row.get(13)?,
            indexed: Some(IndexedStat {
                mtime_ms: row.get(14)?,
                size: row.get(15)?,
            }),
        });
    }
    Ok(hits)
}

/// Bind named parameters, skipping any the statement does not contain.
fn bind_all(
    stmt: &mut rusqlite::Statement<'_>,
    params: &[(&str, &dyn rusqlite::ToSql)],
) -> Result<(), rusqlite::Error> {
    for (name, value) in params {
        if let Some(index) = stmt.parameter_index(name)? {
            stmt.raw_bind_parameter(index, value)?;
        }
    }
    Ok(())
}

fn is_fts_syntax_error(error: &rusqlite::Error) -> bool {
    error.to_string().contains("fts5")
}

#[cfg(test)]
mod txn_invariant;

#[cfg(test)]
mod tests {
    //! Supersession on the search connection (architecture §4.5; task #47).

    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Instant;

    use super::*;
    use crate::schema;

    /// An index with `blocks` blocks that all contain "commonword".
    fn db_with(blocks: u32) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("index.db");
        let conn = schema::open(&path).expect("open");
        schema::bootstrap(&conn).expect("bootstrap");
        conn.execute(
            "INSERT INTO notes (path, file_name, path_fold, file_name_fold, title, kind, mtime, size, hash)
             VALUES ('a.md', 'a.md', 'a.md', 'a.md', 'A', 'note', 0, 0, 'h')",
            [],
        )
        .expect("note");
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < ?1 - 1)
             INSERT INTO blocks (note_id, ord, kind, text, byte_start, byte_end)
             SELECT 1, i, 'para', 'commonword filler ' || i, 0, 1 FROM n",
            [blocks],
        )
        .expect("blocks");
        (dir, path)
    }

    fn reader_on(path: &Path, sc: &Arc<SearchConn>) -> Reader {
        Reader::open(path).expect("reader").with_search(sc.clone())
    }

    /// Park the first statement after it is prepared until `release` is sent.
    fn park_first(sc: &SearchConn) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (parked_tx, parked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let first = AtomicBool::new(true);
        *sc.after_prepare.lock().unwrap() = Some(Box::new(move || {
            if first.swap(false, Ordering::SeqCst) {
                parked_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv().unwrap();
            }
        }));
        (parked_rx, release_tx)
    }

    fn is_hits(outcome: &SearchOutcome) -> bool {
        matches!(outcome, SearchOutcome::Hits(h) if !h.is_empty())
    }

    #[test]
    fn the_first_of_two_is_superseded_the_second_gets_hits_and_r2_does_not_wait() {
        let (_dir, path) = db_with(4000);
        let sc = SearchConn::open(&path).expect("search conn");
        let (parked, release) = park_first(&sc);
        let pool = Reader::open(&path).expect("pool reader");
        std::thread::scope(|s| {
            let first = s.spawn(|| reader_on(&path, &sc).search("commonword", 0, 50));
            parked.recv().unwrap(); // A holds the search lock, mid-statement.
            // R2 on the pool completes while A is still held: it never waits for it.
            pool.backlinks("a.md").expect("R2");
            let second = s.spawn(|| reader_on(&path, &sc).search("commonword", 0, 50));
            while sc.latest.load(Ordering::SeqCst) < 2 {
                std::thread::yield_now();
            }
            release.send(()).unwrap();
            assert_eq!(first.join().unwrap().unwrap(), SearchOutcome::Superseded);
            assert!(is_hits(&second.join().unwrap().unwrap()));
        });
    }

    #[test]
    fn three_back_to_back_only_the_last_returns_hits() {
        let (_dir, path) = db_with(4000);
        let sc = SearchConn::open(&path).expect("search conn");
        let (parked, release) = park_first(&sc);
        std::thread::scope(|s| {
            let a = s.spawn(|| reader_on(&path, &sc).search("commonword", 0, 50));
            parked.recv().unwrap();
            let b = s.spawn(|| reader_on(&path, &sc).search("commonword", 0, 50));
            while sc.latest.load(Ordering::SeqCst) < 2 {
                std::thread::yield_now();
            }
            let c = s.spawn(|| reader_on(&path, &sc).search("commonword", 0, 50));
            while sc.latest.load(Ordering::SeqCst) < 3 {
                std::thread::yield_now();
            }
            release.send(()).unwrap();
            assert_eq!(a.join().unwrap().unwrap(), SearchOutcome::Superseded);
            assert_eq!(b.join().unwrap().unwrap(), SearchOutcome::Superseded);
            assert!(is_hits(&c.join().unwrap().unwrap()));
        });
    }

    #[test]
    fn a_superseded_statement_stops_within_two_handler_calls() {
        // Deterministic bound (architecture 4.5): once the generation moves, the
        // statement stops within two handler calls, which is at most 20,000 VM steps.
        // Counted through the test hook, so CI load cannot fail it. Wall clock is
        // reported, not asserted (task #107: 140 ms at load 29 after one call). The
        // generation moves after prepare and before the first step, as when an
        // interrupt() "arrived early" and only the generation carries the news: the
        // progress handler must still stop the statement (this subsumes the former
        // a_generation_bumped_after_prepare... test, merged by #107).
        let (_dir, path) = db_with(20_000);
        let sc = SearchConn::open(&path).expect("search conn");
        let reader = reader_on(&path, &sc);
        let before = sc.handler_calls.load(Ordering::SeqCst);
        assert!(is_hits(&reader.search("commonword", 0, 50).unwrap()));
        let full_run_calls = sc.handler_calls.load(Ordering::SeqCst) - before;
        // Enough work that a handler which never stopped it would be called many times.
        assert!(
            full_run_calls > 2,
            "fixture too small: {full_run_calls} calls"
        );

        let latest = sc.latest.clone();
        *sc.after_prepare.lock().unwrap() = Some(Box::new(move || {
            latest.fetch_add(1, Ordering::SeqCst);
        }));
        let before = sc.handler_calls.load(Ordering::SeqCst);
        let t = Instant::now();
        assert_eq!(
            reader.search("commonword", 0, 50).unwrap(),
            SearchOutcome::Superseded
        );
        let wall = t.elapsed();
        let calls = sc.handler_calls.load(Ordering::SeqCst) - before;
        eprintln!(
            "stopped after {calls} handler call(s) in {wall:?}; a full run is {full_run_calls} calls"
        );
        assert!(
            (1..=2).contains(&calls),
            "{calls} handler calls after the generation moved; the bound is 2 (20,000 VM steps)"
        );
    }

    #[test]
    fn a_late_stale_interrupt_does_not_supersede_the_newest_search() {
        let (_dir, path) = db_with(2000);
        let sc = SearchConn::open(&path).expect("search conn");
        let reader = reader_on(&path, &sc);
        // An older search's delayed interrupt() lands, repeatedly, on the newest
        // statement for a while. It is still the newest, so it must run again and win.
        let racer = sc.clone();
        let fired = AtomicBool::new(false);
        *sc.after_prepare.lock().unwrap() = Some(Box::new(move || {
            if !fired.swap(true, Ordering::SeqCst) {
                let racer = racer.clone();
                std::thread::spawn(move || {
                    let end = Instant::now() + std::time::Duration::from_millis(30);
                    while Instant::now() < end {
                        racer.interrupt.interrupt();
                    }
                });
            }
        }));
        assert!(is_hits(&reader.search("commonword", 0, 50).unwrap()));
    }
}
